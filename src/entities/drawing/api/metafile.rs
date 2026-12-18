//! Windows metafile (EMF / WMF) rasterizer.
//!
//! OLE objects pasted into drawings (OLE2FRAME) often carry their only
//! picture as a cached metafile presentation: CF_METAFILEPICT (a WMF) or
//! CF_ENHMETAFILE (an EMF). This module plays the GDI records of such a
//! metafile into an RGBA image: paths are filled/stroked with tiny-skia,
//! text is drawn with real glyph outlines from the Windows fonts and
//! DIBs are decoded with `image`. EMF+ records (GDI+ drawing inside GDI
//! comments) are played when the file is "EMF+ only"; "EMF+ dual" files are
//! drawn from their EMF fallback records, which GDI+ wrote to match.
//!
//! Robustness first: every read is bounds-checked, record counts,
//! allocations and the output size are capped, unknown records are
//! skipped and malformed data stops playback instead of panicking.


use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use tiny_skia as sk;

const MAX_OUT_PX: u32 = 4096;
const MAX_RECORDS: usize = 2_000_000;
const MAX_SAVE_DEPTH: usize = 512;
const MAX_WMF_OBJECTS: usize = 65_535;
const MAX_DIB_PIXELS: u64 = 16_000_000;
const COORD_LIMIT: f64 = 1.0e7;
/// Metafiles nested as EMF+ images: how deep playback may recurse.
const MAX_NESTING: u32 = 3;

thread_local! {
    static NESTING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Counts one level of metafile playback on this thread; None when nested
/// too deeply (a metafile image containing itself).
struct NestGuard;

impl NestGuard {
    fn enter() -> Option<NestGuard> {
        NESTING.with(|n| {
            if n.get() >= MAX_NESTING {
                None
            } else {
                n.set(n.get() + 1);
                Some(NestGuard)
            }
        })
    }
}

impl Drop for NestGuard {
    fn drop(&mut self) {
        NESTING.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

/// An EMF (starts with EMR_HEADER, type 1, " EMF" signature at offset 40)
/// drawn into an image whose longest side is at most `max_px` pixels
/// (aspect from the header's frame/bounds).
pub fn render_emf(data: &[u8], max_px: u32) -> Option<image::RgbaImage> {
    if data.len() < 88 || rd_u32(data, 0)? != 1 || rd_u32(data, 40)? != 0x464D_4520 {
        return None;
    }
    let _nest = NestGuard::enter()?;
    let hsize = rd_u32(data, 4)? as usize;
    let bounds = rd_rect(data, 8)?;
    let frame = rd_rect(data, 24)?;
    let dev = (rd_i32(data, 72)? as f64, rd_i32(data, 76)? as f64);
    let mm = (rd_i32(data, 80)? as f64, rd_i32(data, 84)? as f64);
    let um = if hsize >= 108 {
        (
            rd_i32(data, 100).unwrap_or(0) as f64,
            rd_i32(data, 104).unwrap_or(0) as f64,
        )
    } else {
        (0.0, 0.0)
    };
    let ppmm = |d: f64, mm: f64, um: f64| {
        if d > 0.0 && um > 0.0 {
            d / (um / 1000.0)
        } else if d > 0.0 && mm > 0.0 {
            d / mm
        } else {
            96.0 / 25.4
        }
    };
    let ppmm = (ppmm(dev.0, mm.0, um.0), ppmm(dev.1, mm.1, um.1));
    // The picture rectangle in reference-device pixels.
    let (l, t, r, b) = if frame[2] > frame[0] && frame[3] > frame[1] {
        (
            frame[0] * ppmm.0 / 100.0,
            frame[1] * ppmm.1 / 100.0,
            frame[2] * ppmm.0 / 100.0,
            frame[3] * ppmm.1 / 100.0,
        )
    } else if bounds[2] >= bounds[0] && bounds[3] >= bounds[1] {
        (bounds[0], bounds[1], bounds[2] + 1.0, bounds[3] + 1.0)
    } else {
        return None;
    };
    let (w, h) = (r - l, b - t);
    let (ow, oh) = out_size(w, h, max_px)?;
    let dev_to_out = Aff {
        a: ow as f64 / w,
        b: 0.0,
        c: 0.0,
        d: oh as f64 / h,
        e: -l * ow as f64 / w,
        f: -t * oh as f64 / h,
    };
    let mut rr = Renderer::new(ow, oh, dev_to_out, ppmm)?;
    // EMF+ only: play the GDI+ records; GDI records only after GetDC.
    if let Some(h) = emfplus_header(data).filter(|h| !h.dual) {
        rr.plus = Some(Box::new(Plus::new(&h)));
    }
    let mut off = 0usize;
    let mut count = 0usize;
    while off + 8 <= data.len() && count < MAX_RECORDS {
        count += 1;
        let ty = rd_u32(data, off)?;
        let size = rd_u32(data, off + 4)? as usize;
        if size < 8 || size > data.len() - off {
            break;
        }
        let rec = &data[off..off + size];
        if ty == 14 {
            break; // EMR_EOF
        }
        match &rr.plus {
            None => rr.emf_record(ty, rec),
            Some(_) if ty == 70 && rd_u32(rec, 12) == Some(EMFPLUS_SIG) => rr.plus_comment(rec),
            Some(p) if p.gdi => rr.emf_record(ty, rec),
            Some(_) => {}
        }
        off += size;
    }
    Some(rr.finish())
}

/// A WMF: either placeable (starts 0x9AC6CDD7) or bare (META header).
/// `size_hint`: the picture's extent in HIMETRIC (0.01 mm) from the
/// METAFILEPICT header when known (x, y), else None — then the window
/// extent records are used. Longest side at most `max_px`.
pub fn render_wmf(
    data: &[u8],
    size_hint: Option<(i32, i32)>,
    max_px: u32,
) -> Option<image::RgbaImage> {
    let _nest = NestGuard::enter()?;
    let mut off = 0usize;
    let mut bbox: Option<[f64; 4]> = None;
    if rd_u32(data, 0)? == 0x9AC6_CDD7 {
        let l = rd_i16(data, 6)? as f64;
        let t = rd_i16(data, 8)? as f64;
        let r = rd_i16(data, 10)? as f64;
        let b = rd_i16(data, 12)? as f64;
        if r != l && b != t {
            bbox = Some([l, t, r, b]);
        }
        off = 22;
    }
    let mtype = rd_u16(data, off)?;
    let hwords = rd_u16(data, off + 2)? as usize;
    if !(mtype == 1 || mtype == 2) || hwords != 9 {
        return None;
    }
    let rec_start = off + 18;
    // Prescan the first window origin / extent.
    let mut first_org: Option<(f64, f64)> = None;
    let mut first_ext: Option<(f64, f64)> = None;
    for_each_wmf_record(data, rec_start, |func, rec| {
        match func {
            0x020B if first_org.is_none() => {
                if let (Some(y), Some(x)) = (rd_i16(rec, 6), rd_i16(rec, 8)) {
                    first_org = Some((x as f64, y as f64));
                }
            }
            0x020C if first_ext.is_none() => {
                if let (Some(y), Some(x)) = (rd_i16(rec, 6), rd_i16(rec, 8))
                    && x != 0
                    && y != 0
                {
                    first_ext = Some((x as f64, y as f64));
                }
            }
            _ => {}
        }
        first_org.is_none() || first_ext.is_none()
    });
    let hint = size_hint
        .map(|(x, y)| (x.unsigned_abs() as f64, y.unsigned_abs() as f64))
        .filter(|&(x, y)| x > 0.0 && y > 0.0);
    let (win_org, win_ext) = if let Some(bb) = bbox {
        ((bb[0], bb[1]), (bb[2] - bb[0], bb[3] - bb[1]))
    } else if let Some(ext) = first_ext {
        (first_org.unwrap_or((0.0, 0.0)), ext)
    } else if let Some((x, y)) = hint {
        // No window: assume MM_TEXT pixels at 96 dpi.
        (first_org.unwrap_or((0.0, 0.0)), (x * 96.0 / 2540.0, y * 96.0 / 2540.0))
    } else {
        ((0.0, 0.0), (1000.0, 1000.0))
    };
    let (aw, ah) = hint.unwrap_or((win_ext.0.abs(), win_ext.1.abs()));
    let (ow, oh) = out_size(aw, ah, max_px)?;
    let mut rr = Renderer::new(ow, oh, Aff::ID, (96.0 / 25.4, 96.0 / 25.4))?;
    rr.wmf = true;
    rr.dc.map_mode = MM_ANISOTROPIC;
    rr.dc.win_org = win_org;
    rr.dc.win_ext = win_ext;
    rr.dc.vp_org = (0.0, 0.0);
    rr.dc.vp_ext = (ow as f64, oh as f64);
    for_each_wmf_record(data, rec_start, |func, rec| rr.wmf_record(func, rec));
    Some(rr.finish())
}

fn for_each_wmf_record(data: &[u8], start: usize, mut f: impl FnMut(u16, &[u8]) -> bool) {
    let mut off = start;
    let mut count = 0usize;
    while off + 6 <= data.len() && count < MAX_RECORDS {
        count += 1;
        let Some(words) = rd_u32(data, off) else { break };
        let Some(func) = rd_u16(data, off + 4) else { break };
        let size = (words as usize).saturating_mul(2);
        if size < 6 || size > data.len() - off {
            break;
        }
        if func == 0 {
            break; // META_EOF
        }
        if !f(func, &data[off..off + size]) {
            break;
        }
        off += size;
    }
}

fn out_size(w: f64, h: f64, max_px: u32) -> Option<(u32, u32)> {
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let m = max_px.clamp(1, MAX_OUT_PX) as f64;
    let s = m / w.max(h);
    let ow = ((w * s).round() as u32).clamp(1, MAX_OUT_PX);
    let oh = ((h * s).round() as u32).clamp(1, MAX_OUT_PX);
    Some((ow, oh))
}

// ---------------------------------------------------------------------------
// Byte readers

fn rd_u8(d: &[u8], o: usize) -> Option<u8> {
    d.get(o).copied()
}
fn rd_u16(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o.checked_add(2)?)?.try_into().ok()?))
}
fn rd_i16(d: &[u8], o: usize) -> Option<i16> {
    rd_u16(d, o).map(|v| v as i16)
}
fn rd_u32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o.checked_add(4)?)?.try_into().ok()?))
}
fn rd_i32(d: &[u8], o: usize) -> Option<i32> {
    rd_u32(d, o).map(|v| v as i32)
}
fn rd_f32(d: &[u8], o: usize) -> Option<f32> {
    rd_u32(d, o).map(f32::from_bits)
}
/// A RECTL (left, top, right, bottom) as f64.
fn rd_rect(d: &[u8], o: usize) -> Option<[f64; 4]> {
    Some([
        rd_i32(d, o)? as f64,
        rd_i32(d, o + 4)? as f64,
        rd_i32(d, o + 8)? as f64,
        rd_i32(d, o + 12)? as f64,
    ])
}
fn slice(d: &[u8], off: usize, len: usize) -> Option<&[u8]> {
    d.get(off..off.checked_add(len)?)
}

// ---------------------------------------------------------------------------
// Geometry

/// Affine map: x' = a*x + c*y + e, y' = b*x + d*y + f.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Aff {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Aff {
    const ID: Aff = Aff { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
    fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }
    fn vec(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }
    /// `self` first, then `o`.
    fn then(&self, o: &Aff) -> Aff {
        Aff {
            a: o.a * self.a + o.c * self.b,
            b: o.b * self.a + o.d * self.b,
            c: o.a * self.c + o.c * self.d,
            d: o.b * self.c + o.d * self.d,
            e: o.a * self.e + o.c * self.f + o.e,
            f: o.b * self.e + o.d * self.f + o.f,
        }
    }
    fn det(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    fn finite(&self) -> bool {
        [self.a, self.b, self.c, self.d, self.e, self.f].iter().all(|v| v.is_finite())
    }
    fn axis_aligned(&self) -> bool {
        self.b.abs() < 1e-12 && self.c.abs() < 1e-12
    }
    fn to_sk(self) -> sk::Transform {
        sk::Transform::from_row(
            self.a as f32,
            self.b as f32,
            self.c as f32,
            self.d as f32,
            self.e as f32,
            self.f as f32,
        )
    }
}

fn clampc(v: f64) -> f32 {
    if v.is_finite() { v.clamp(-COORD_LIMIT, COORD_LIMIT) as f32 } else { 0.0 }
}

fn spt(p: (f64, f64)) -> sk::Point {
    sk::Point::from_xy(clampc(p.0), clampc(p.1))
}

fn poly_path(pts: &[sk::Point], close: bool) -> Option<sk::Path> {
    let first = pts.first()?;
    let mut pb = sk::PathBuilder::new();
    pb.move_to(first.x, first.y);
    for p in &pts[1..] {
        pb.line_to(p.x, p.y);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

/// Points on an ellipse arc in output space (angles in y-down screen
/// radians), including both end points.
fn arc_points(c: (f64, f64), r: (f64, f64), a0: f64, sweep: f64, out: &mut Vec<sk::Point>) {
    let rmax = r.0.abs().max(r.1.abs());
    let per_turn = (4.0 * rmax.sqrt()).clamp(32.0, 1024.0);
    let n = ((sweep.abs() / std::f64::consts::TAU) * per_turn).ceil().clamp(2.0, 1024.0) as usize;
    for i in 0..=n {
        let a = a0 + sweep * i as f64 / n as f64;
        out.push(spt((c.0 + r.0 * a.cos(), c.1 + r.1 * a.sin())));
    }
}

// ---------------------------------------------------------------------------
// GDI state

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Rgb(u8, u8, u8);

fn colorref(v: u32) -> Rgb {
    Rgb(v as u8, (v >> 8) as u8, (v >> 16) as u8)
}

const BLACK: Rgb = Rgb(0, 0, 0);
const WHITE: Rgb = Rgb(255, 255, 255);

#[derive(Clone, Debug)]
struct Pen {
    null: bool,
    /// Logical width; 0 = cosmetic one pixel.
    width: f64,
    cosmetic: bool,
    color: Rgb,
    style: u32,
    user_dash: Vec<f64>,
}

impl Pen {
    fn solid(color: Rgb) -> Pen {
        Pen { null: false, width: 0.0, cosmetic: true, color, style: 0, user_dash: Vec::new() }
    }
    fn null() -> Pen {
        Pen { null: true, ..Pen::solid(BLACK) }
    }
}

#[derive(Clone)]
enum Brush {
    Null,
    Solid(Rgb),
    Hatch(Rgb, u32),
    Pattern(Rc<sk::Pixmap>),
}

#[derive(Clone, Debug)]
struct LogFont {
    height: f64,
    width: f64,
    escapement: f64,
    weight: i32,
    italic: bool,
    underline: bool,
    strike: bool,
    charset: u8,
    face: String,
}

impl LogFont {
    fn default_font() -> LogFont {
        LogFont {
            height: 16.0,
            width: 0.0,
            escapement: 0.0,
            weight: 400,
            italic: false,
            underline: false,
            strike: false,
            charset: 1,
            face: "굴림".into(),
        }
    }
}

#[derive(Clone)]
enum Obj {
    Pen(Pen),
    Brush(Brush),
    Font(LogFont),
    /// Region rectangles in logical units (WMF).
    Region(Vec<[f64; 4]>),
    Other,
}

/// Clip state in output pixels.
#[derive(Clone)]
enum Clip {
    All,
    /// [left, top, right, bottom), pixel-snapped.
    Rect([i32; 4]),
    Mask(Rc<sk::Mask>),
}

const MM_TEXT: u32 = 1;
const MM_ISOTROPIC: u32 = 7;
const MM_ANISOTROPIC: u32 = 8;

const RGN_AND: u32 = 1;
const RGN_OR: u32 = 2;
const RGN_XOR: u32 = 3;
const RGN_DIFF: u32 = 4;
const RGN_COPY: u32 = 5;
/// Not a GDI mode: the new region minus the current one (EMF+ Complement).
const RGN_COMPLEMENT: u32 = 6;

const R2_COPYPEN: u32 = 13;

#[derive(Clone)]
struct Dc {
    map_mode: u32,
    win_org: (f64, f64),
    win_ext: (f64, f64),
    vp_org: (f64, f64),
    vp_ext: (f64, f64),
    world: Aff,
    pen: Pen,
    brush: Brush,
    font: LogFont,
    text_color: Rgb,
    bk_color: Rgb,
    bk_opaque: bool,
    text_align: u32,
    winding: bool,
    arc_ccw: bool,
    rop2: u32,
    clip: Clip,
    cur: (f64, f64),
}

impl Dc {
    fn new() -> Dc {
        Dc {
            map_mode: MM_TEXT,
            win_org: (0.0, 0.0),
            win_ext: (1.0, 1.0),
            vp_org: (0.0, 0.0),
            vp_ext: (1.0, 1.0),
            world: Aff::ID,
            pen: Pen::solid(BLACK),
            brush: Brush::Solid(WHITE),
            font: LogFont::default_font(),
            text_color: BLACK,
            bk_color: WHITE,
            bk_opaque: true,
            text_align: 0,
            winding: false,
            arc_ccw: true,
            rop2: R2_COPYPEN,
            clip: Clip::All,
            cur: (0.0, 0.0),
        }
    }
}

enum Seg {
    Line(sk::Point),
    Cubic(sk::Point, sk::Point, sk::Point),
}

struct Renderer {
    pix: sk::Pixmap,
    w: u32,
    h: u32,
    dc: Dc,
    stack: Vec<Dc>,
    dev_to_out: Aff,
    ppmm: (f64, f64),
    emf_objs: HashMap<u32, Obj>,
    wmf_objs: Vec<Option<Obj>>,
    path: Option<sk::PathBuilder>,
    in_path: bool,
    fig_open: bool,
    mask_cache: Option<([i32; 4], Rc<sk::Mask>)>,
    /// Playing a WMF (GM_COMPATIBLE: arcs always counter-clockwise on screen).
    wmf: bool,
    /// EMF+ playback state for "EMF+ only" files.
    plus: Option<Box<Plus>>,
}

impl Renderer {
    fn new(w: u32, h: u32, dev_to_out: Aff, ppmm: (f64, f64)) -> Option<Renderer> {
        let mut pix = sk::Pixmap::new(w, h)?;
        pix.fill(sk::Color::WHITE);
        Some(Renderer {
            pix,
            w,
            h,
            dc: Dc::new(),
            stack: Vec::new(),
            dev_to_out,
            ppmm,
            emf_objs: HashMap::new(),
            wmf_objs: Vec::new(),
            path: None,
            in_path: false,
            fig_open: false,
            mask_cache: None,
            wmf: false,
            plus: None,
        })
    }

    fn finish(self) -> image::RgbaImage {
        let (w, h) = (self.w, self.h);
        let data = self.pix.take_demultiplied();
        image::RgbaImage::from_raw(w, h, data).unwrap_or_else(|| image::RgbaImage::new(w, h))
    }

    // ----- transforms

    fn page(&self) -> Aff {
        let dc = &self.dc;
        let nz = |v: f64| if v == 0.0 || !v.is_finite() { 1.0 } else { v };
        let (sx, sy) = match dc.map_mode {
            2 => (self.ppmm.0 * 0.1, -self.ppmm.1 * 0.1),
            3 => (self.ppmm.0 * 0.01, -self.ppmm.1 * 0.01),
            4 => (self.ppmm.0 * 0.254, -self.ppmm.1 * 0.254),
            5 => (self.ppmm.0 * 0.0254, -self.ppmm.1 * 0.0254),
            6 => (self.ppmm.0 * 25.4 / 1440.0, -self.ppmm.1 * 25.4 / 1440.0),
            MM_ISOTROPIC | MM_ANISOTROPIC => {
                let sx = nz(dc.vp_ext.0) / nz(dc.win_ext.0);
                let sy = nz(dc.vp_ext.1) / nz(dc.win_ext.1);
                if dc.map_mode == MM_ISOTROPIC {
                    let m = sx.abs().min(sy.abs());
                    (m * sx.signum(), m * sy.signum())
                } else {
                    (sx, sy)
                }
            }
            _ => (1.0, 1.0),
        };
        Aff {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            e: dc.vp_org.0 - dc.win_org.0 * sx,
            f: dc.vp_org.1 - dc.win_org.1 * sy,
        }
    }

    /// Logical → output pixels.
    fn total(&self) -> Aff {
        let t = self.dc.world.then(&self.page()).then(&self.dev_to_out);
        if t.finite() { t } else { Aff::ID }
    }

    fn line_scale(&self, t: &Aff) -> f64 {
        t.det().abs().sqrt()
    }

    // ----- clipping

    fn clip_mask(&mut self) -> Option<Rc<sk::Mask>> {
        match &self.dc.clip {
            Clip::All => None,
            Clip::Mask(m) => Some(m.clone()),
            Clip::Rect(r) => {
                if let Some((cr, m)) = &self.mask_cache
                    && cr == r
                {
                    return Some(m.clone());
                }
                let m = Rc::new(rect_mask(self.w, self.h, *r)?);
                self.mask_cache = Some((*r, m.clone()));
                Some(m)
            }
        }
    }

    fn snap_rect(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> [i32; 4] {
        let f = |v: f64| v.round().clamp(-1.0, MAX_OUT_PX as f64 + 1.0) as i32;
        [f(x0.min(x1)), f(y0.min(y1)), f(x0.max(x1)), f(y0.max(y1))]
    }

    /// A logical rectangle as a clip region in output space.
    fn logical_rect_region(&self, r: [f64; 4]) -> Clip {
        let t = self.total();
        if t.axis_aligned() {
            let (x0, y0) = t.apply(r[0], r[1]);
            let (x1, y1) = t.apply(r[2], r[3]);
            Clip::Rect(self.snap_rect(x0, y0, x1, y1))
        } else {
            let pts = [
                spt(t.apply(r[0], r[1])),
                spt(t.apply(r[2], r[1])),
                spt(t.apply(r[2], r[3])),
                spt(t.apply(r[0], r[3])),
            ];
            self.path_region(poly_path(&pts, true), false)
        }
    }

    fn path_region(&self, path: Option<sk::Path>, winding: bool) -> Clip {
        let Some(mut m) = sk::Mask::new(self.w, self.h) else { return Clip::All };
        if let Some(p) = path {
            let rule = if winding { sk::FillRule::Winding } else { sk::FillRule::EvenOdd };
            m.fill_path(&p, rule, false, sk::Transform::identity());
        }
        Clip::Mask(Rc::new(m))
    }

    fn rects_region(&self, rects: &[[i32; 4]]) -> Clip {
        if rects.len() == 1 {
            return Clip::Rect(rects[0]);
        }
        let Some(mut m) = sk::Mask::new(self.w, self.h) else { return Clip::All };
        for r in rects {
            paint_mask_rect(&mut m, *r, 255);
        }
        Clip::Mask(Rc::new(m))
    }

    fn combine_clip(&mut self, region: Clip, mode: u32) {
        let (w, h) = (self.w, self.h);
        let to_mask = |c: &Clip| -> Option<sk::Mask> {
            match c {
                Clip::All => {
                    let mut m = sk::Mask::new(w, h)?;
                    m.data_mut().fill(255);
                    Some(m)
                }
                Clip::Rect(r) => rect_mask(w, h, *r),
                Clip::Mask(m) => Some((**m).clone()),
            }
        };
        let cur = self.dc.clip.clone();
        let new = match mode {
            RGN_COPY => region,
            RGN_AND => match (&cur, &region) {
                (Clip::All, _) => region,
                (_, Clip::All) => cur,
                (Clip::Rect(a), Clip::Rect(b)) => Clip::Rect([
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                    a[2].min(b[2]).max(a[0].max(b[0])),
                    a[3].min(b[3]).max(a[1].max(b[1])),
                ]),
                _ => match (to_mask(&cur), to_mask(&region)) {
                    (Some(mut a), Some(b)) => {
                        mask_op(&mut a, &b, |x, y| ((x as u32 * y as u32 + 127) / 255) as u8);
                        Clip::Mask(Rc::new(a))
                    }
                    _ => cur,
                },
            },
            RGN_OR => match &cur {
                Clip::All => Clip::All,
                _ => match (to_mask(&cur), to_mask(&region)) {
                    (Some(mut a), Some(b)) => {
                        mask_op(&mut a, &b, |x, y| x.max(y));
                        Clip::Mask(Rc::new(a))
                    }
                    _ => cur,
                },
            },
            RGN_XOR | RGN_DIFF | RGN_COMPLEMENT => match (to_mask(&cur), to_mask(&region)) {
                (Some(mut a), Some(b)) => {
                    match mode {
                        RGN_XOR => mask_op(&mut a, &b, |x, y| x.abs_diff(y)),
                        RGN_DIFF => mask_op(&mut a, &b, |x, y| ((x as u32 * (255 - y as u32) + 127) / 255) as u8),
                        _ => mask_op(&mut a, &b, |x, y| ((y as u32 * (255 - x as u32) + 127) / 255) as u8),
                    }
                    Clip::Mask(Rc::new(a))
                }
                _ => cur,
            },
            _ => cur,
        };
        self.dc.clip = new;
    }

    // ----- drawing primitives (output space)

    /// Shape interior with the current brush and ROP2 mode.
    fn fill(&mut self, path: &sk::Path) {
        let brush = self.dc.brush.clone();
        let winding = self.dc.winding;
        match (&brush, self.dc.rop2) {
            (_, R2_COPYPEN) | (Brush::Null, _) => self.fill_with(path, &brush, winding),
            (Brush::Solid(c), rop) => {
                let Some((c, blend)) = rop2_paint(rop, *c) else { return };
                let rule = if winding { sk::FillRule::Winding } else { sk::FillRule::EvenOdd };
                let mask = self.clip_mask();
                let mut paint = sk::Paint { blend_mode: blend, ..Default::default() };
                paint.set_color_rgba8(c.0, c.1, c.2, 255);
                self.pix.fill_path(path, &paint, rule, sk::Transform::identity(), mask.as_deref());
            }
            (_, rop) => {
                if rop2_paint(rop, BLACK).is_some() {
                    self.fill_with(path, &brush, winding);
                }
            }
        }
    }

    fn fill_with(&mut self, path: &sk::Path, brush: &Brush, winding: bool) {
        let mask = self.clip_mask();
        self.fill_with_mask(path, brush, winding, mask.as_deref());
    }

    fn fill_with_mask(&mut self, path: &sk::Path, brush: &Brush, winding: bool, mask: Option<&sk::Mask>) {
        let rule = if winding { sk::FillRule::Winding } else { sk::FillRule::EvenOdd };
        let mut paint = sk::Paint::default();
        match brush {
            Brush::Null => {}
            Brush::Solid(c) => {
                paint.set_color_rgba8(c.0, c.1, c.2, 255);
                self.pix.fill_path(path, &paint, rule, sk::Transform::identity(), mask);
            }
            Brush::Hatch(c, style) => {
                let bk = if self.dc.bk_opaque { Some(self.dc.bk_color) } else { None };
                if let Some(pm) = hatch_pixmap(*style, *c, bk) {
                    paint.shader = sk::Pattern::new(
                        pm.as_ref(),
                        sk::SpreadMode::Repeat,
                        sk::FilterQuality::Nearest,
                        1.0,
                        sk::Transform::identity(),
                    );
                    self.pix.fill_path(path, &paint, rule, sk::Transform::identity(), mask);
                }
            }
            Brush::Pattern(pm) => {
                paint.shader = sk::Pattern::new(
                    pm.as_ref().as_ref(),
                    sk::SpreadMode::Repeat,
                    sk::FilterQuality::Nearest,
                    1.0,
                    sk::Transform::identity(),
                );
                self.pix.fill_path(path, &paint, rule, sk::Transform::identity(), mask);
            }
        }
    }

    fn fill_color(&mut self, path: &sk::Path, c: Rgb) {
        self.fill_with(path, &Brush::Solid(c), true);
    }

    fn stroke(&mut self, path: &sk::Path) {
        let pen = self.dc.pen.clone();
        let kind = pen.style & 0xF;
        if pen.null || kind == 5 {
            return;
        }
        let t = self.total();
        let scale = self.line_scale(&t);
        let w = if pen.cosmetic || pen.width <= 0.0 { 1.0 } else { (pen.width * scale).max(1.0) };
        let w = w.min(1.0e5) as f32;
        let mut stroke = sk::Stroke { width: w, ..Default::default() };
        if !pen.cosmetic && w > 1.5 {
            stroke.line_cap = match pen.style & 0xF00 {
                0x100 => sk::LineCap::Square,
                0x200 => sk::LineCap::Butt,
                _ => sk::LineCap::Round,
            };
            stroke.line_join = match pen.style & 0xF000 {
                0x1000 => sk::LineJoin::Bevel,
                0x2000 => sk::LineJoin::Miter,
                _ => sk::LineJoin::Round,
            };
        }
        let u = w.max(1.0);
        let dash: Vec<f32> = match kind {
            1 => vec![6.0 * u, 2.0 * u],
            2 => vec![u, u],
            3 => vec![6.0 * u, 2.0 * u, u, 2.0 * u],
            4 => vec![6.0 * u, 2.0 * u, u, 2.0 * u, u, 2.0 * u],
            7 if !pen.user_dash.is_empty() => {
                let k = if pen.cosmetic { 1.0 } else { scale };
                let v: Vec<f32> =
                    pen.user_dash.iter().map(|d| ((d * k) as f32).clamp(0.5, 1.0e5)).collect();
                if v.len() % 2 == 1 { v.iter().chain(v.iter()).copied().collect() } else { v }
            }
            _ => Vec::new(),
        };
        if dash.len() >= 2 {
            stroke.dash = sk::StrokeDash::new(dash, 0.0);
        }
        let Some((color, blend)) = rop2_paint(self.dc.rop2, pen.color) else { return };
        let mask = self.clip_mask();
        let mut paint = sk::Paint { blend_mode: blend, ..Default::default() };
        paint.set_color_rgba8(color.0, color.1, color.2, 255);
        self.pix.stroke_path(path, &paint, &stroke, sk::Transform::identity(), mask.as_deref());
    }

    /// A finished shape: appended to the open path bracket, or filled
    /// and/or stroked.
    fn emit(&mut self, path: Option<sk::Path>, fill: bool, stroke: bool) {
        let Some(path) = path else { return };
        if self.in_path {
            if let Some(pb) = self.path.as_mut() {
                pb.push_path(&path);
            }
            self.fig_open = false;
            return;
        }
        if fill {
            self.fill(&path);
        }
        if stroke {
            self.stroke(&path);
        }
    }

    /// Segments continuing from the current position (LINETO & co.).
    fn continue_to(&mut self, segs: &[Seg], new_cur: (f64, f64)) {
        let t = self.total();
        let start = spt(t.apply(self.dc.cur.0, self.dc.cur.1));
        self.dc.cur = new_cur;
        if segs.is_empty() {
            return;
        }
        let add = |pb: &mut sk::PathBuilder| {
            for s in segs {
                match s {
                    Seg::Line(p) => pb.line_to(p.x, p.y),
                    Seg::Cubic(a, b, c) => pb.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y),
                }
            }
        };
        if self.in_path {
            let open = self.fig_open;
            if let Some(pb) = self.path.as_mut() {
                if !open {
                    pb.move_to(start.x, start.y);
                }
                add(pb);
                self.fig_open = true;
            }
        } else {
            let mut pb = sk::PathBuilder::new();
            pb.move_to(start.x, start.y);
            add(&mut pb);
            if let Some(p) = pb.finish() {
                self.stroke(&p);
            }
        }
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.dc.cur = (x, y);
        self.fig_open = false;
    }

    fn polyline(&mut self, pts: &[(f64, f64)], close: bool, fill: bool) {
        if pts.is_empty() {
            return;
        }
        let t = self.total();
        let v: Vec<sk::Point> = pts.iter().map(|p| spt(t.apply(p.0, p.1))).collect();
        if v.len() == 1 && !self.in_path {
            return;
        }
        self.emit(poly_path(&v, close), fill, true);
    }

    fn polypoly(&mut self, polys: &[Vec<(f64, f64)>], close: bool) {
        let t = self.total();
        let mut pb = sk::PathBuilder::new();
        for poly in polys {
            let Some(f) = poly.first() else { continue };
            let p = spt(t.apply(f.0, f.1));
            pb.move_to(p.x, p.y);
            for q in &poly[1..] {
                let p = spt(t.apply(q.0, q.1));
                pb.line_to(p.x, p.y);
            }
            if close {
                pb.close();
            }
        }
        self.emit(pb.finish(), close, true);
    }

    fn polybezier(&mut self, pts: &[(f64, f64)]) {
        if pts.len() < 4 {
            return;
        }
        let t = self.total();
        let v: Vec<sk::Point> = pts.iter().map(|p| spt(t.apply(p.0, p.1))).collect();
        let mut pb = sk::PathBuilder::new();
        pb.move_to(v[0].x, v[0].y);
        for c in v[1..].as_chunks::<3>().0 {
            pb.cubic_to(c[0].x, c[0].y, c[1].x, c[1].y, c[2].x, c[2].y);
        }
        self.emit(pb.finish(), false, true);
    }

    fn polybezier_to(&mut self, pts: &[(f64, f64)]) {
        let t = self.total();
        let v: Vec<sk::Point> = pts.iter().map(|p| spt(t.apply(p.0, p.1))).collect();
        let segs: Vec<Seg> = v.as_chunks::<3>().0.iter().map(|c| Seg::Cubic(c[0], c[1], c[2])).collect();
        let n = segs.len() * 3;
        if n == 0 {
            return;
        }
        self.continue_to(&segs, pts[n - 1]);
    }

    fn polyline_to(&mut self, pts: &[(f64, f64)]) {
        let Some(&last) = pts.last() else { return };
        let t = self.total();
        let segs: Vec<Seg> = pts.iter().map(|p| Seg::Line(spt(t.apply(p.0, p.1)))).collect();
        self.continue_to(&segs, last);
    }

    fn polydraw(&mut self, pts: &[(f64, f64)], types: &[u8]) {
        let t = self.total();
        let mut i = 0;
        let n = pts.len().min(types.len());
        while i < n {
            let ty = types[i];
            let p = pts[i];
            match ty & !1 {
                6 => {
                    if self.in_path {
                        self.fig_open = false;
                    }
                    self.move_to(p.0, p.1);
                    i += 1;
                }
                4 if i + 2 < n => {
                    let segs = [Seg::Cubic(
                        spt(t.apply(p.0, p.1)),
                        spt(t.apply(pts[i + 1].0, pts[i + 1].1)),
                        spt(t.apply(pts[i + 2].0, pts[i + 2].1)),
                    )];
                    self.continue_to(&segs, pts[i + 2]);
                    i += 3;
                    if types[i - 1] & 1 != 0 {
                        self.close_figure();
                    }
                    continue;
                }
                _ => {
                    self.continue_to(&[Seg::Line(spt(t.apply(p.0, p.1)))], p);
                    i += 1;
                }
            }
            if ty & 1 != 0 && ty & !1 != 6 {
                self.close_figure();
            }
        }
    }

    fn close_figure(&mut self) {
        if self.in_path
            && let Some(pb) = self.path.as_mut()
        {
            pb.close();
            self.fig_open = false;
        }
    }

    fn rect_points(&self, r: [f64; 4]) -> [sk::Point; 4] {
        let t = self.total();
        [
            spt(t.apply(r[0], r[1])),
            spt(t.apply(r[2], r[1])),
            spt(t.apply(r[2], r[3])),
            spt(t.apply(r[0], r[3])),
        ]
    }

    fn rectangle(&mut self, r: [f64; 4]) {
        let pts = self.rect_points(r);
        self.emit(poly_path(&pts, true), true, true);
    }

    /// Output-space ellipse frame of a logical box: center and radii.
    fn ellipse_frame(&self, r: [f64; 4]) -> ((f64, f64), (f64, f64)) {
        let t = self.total();
        let (x0, y0) = t.apply(r[0], r[1]);
        let (x1, y1) = t.apply(r[2], r[3]);
        (((x0 + x1) / 2.0, (y0 + y1) / 2.0), (((x1 - x0) / 2.0).abs(), ((y1 - y0) / 2.0).abs()))
    }

    fn ellipse(&mut self, r: [f64; 4]) {
        let (c, rad) = self.ellipse_frame(r);
        let mut pts = Vec::new();
        arc_points(c, rad, 0.0, std::f64::consts::TAU, &mut pts);
        self.emit(poly_path(&pts, true), true, true);
    }

    fn round_rect(&mut self, r: [f64; 4], cw: f64, ch: f64) {
        let t = self.total();
        let (x0, y0) = t.apply(r[0], r[1]);
        let (x1, y1) = t.apply(r[2], r[3]);
        let (l, rr, tp, b) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
        let (sx, sy) = (t.vec(cw, 0.0), t.vec(0.0, ch));
        let rx = ((sx.0.hypot(sx.1)) / 2.0).min((rr - l) / 2.0);
        let ry = ((sy.0.hypot(sy.1)) / 2.0).min((b - tp) / 2.0);
        use std::f64::consts::{FRAC_PI_2, PI};
        let mut pts = Vec::new();
        arc_points((rr - rx, tp + ry), (rx, ry), -FRAC_PI_2, FRAC_PI_2, &mut pts);
        arc_points((rr - rx, b - ry), (rx, ry), 0.0, FRAC_PI_2, &mut pts);
        arc_points((l + rx, b - ry), (rx, ry), FRAC_PI_2, FRAC_PI_2, &mut pts);
        arc_points((l + rx, tp + ry), (rx, ry), PI, FRAC_PI_2, &mut pts);
        self.emit(poly_path(&pts, true), true, true);
    }

    /// Arc points for ARC/CHORD/PIE/ARCTO (box, radial start/end).
    fn arc_pts(&self, r: [f64; 4], s: (f64, f64), e: (f64, f64)) -> (Vec<sk::Point>, (f64, f64)) {
        let t = self.total();
        let (c, rad) = self.ellipse_frame(r);
        let ang = |p: (f64, f64)| {
            let q = t.apply(p.0, p.1);
            let rx = if rad.0 > 0.0 { rad.0 } else { 1.0 };
            let ry = if rad.1 > 0.0 { rad.1 } else { 1.0 };
            ((q.1 - c.1) / ry).atan2((q.0 - c.0) / rx)
        };
        let (a0, a1) = (ang(s), ang(e));
        let mut sweep = a1 - a0;
        // EMF arcs follow the arc direction in logical space (playback is
        // GM_ADVANCED), so a mapping that flips one axis reverses it on
        // screen; WMF arcs (GM_COMPATIBLE) always go counter-clockwise.
        let flipped = self.dc.world.then(&self.page()).det() < 0.0;
        let ccw = self.wmf || self.dc.arc_ccw != flipped;
        if ccw {
            if sweep >= -1e-12 {
                sweep -= std::f64::consts::TAU;
            }
        } else if sweep <= 1e-12 {
            sweep += std::f64::consts::TAU;
        }
        let mut pts = Vec::new();
        arc_points(c, rad, a0, sweep, &mut pts);
        (pts, c)
    }

    /// kind: 0 arc, 1 chord, 2 pie.
    fn arc(&mut self, kind: u8, r: [f64; 4], s: (f64, f64), e: (f64, f64)) {
        let (mut pts, c) = self.arc_pts(r, s, e);
        match kind {
            0 => self.emit(poly_path(&pts, false), false, true),
            1 => self.emit(poly_path(&pts, true), true, true),
            _ => {
                pts.push(spt(c));
                self.emit(poly_path(&pts, true), true, true);
            }
        }
    }

    fn arc_to(&mut self, r: [f64; 4], s: (f64, f64), e: (f64, f64)) {
        let (pts, _) = self.arc_pts(r, s, e);
        let t = self.total();
        let inv = invert(&t);
        let end = pts.last().map(|p| inv.apply(p.x as f64, p.y as f64)).unwrap_or(self.dc.cur);
        let segs: Vec<Seg> = pts.into_iter().map(Seg::Line).collect();
        self.continue_to(&segs, end);
    }

    // ----- bitmaps

    /// Draws `img` (source rect in image pixels, top-down) into the
    /// logical destination rectangle.
    fn draw_image(
        &mut self,
        img: &image::RgbaImage,
        src: (i64, i64, i64, i64),
        dst: (f64, f64, f64, f64),
        blend: sk::BlendMode,
    ) {
        let (iw, ih) = (img.width() as i64, img.height() as i64);
        let (mut sx, mut sy, mut sw, mut sh) = src;
        if sw == 0 || sh == 0 {
            return;
        }
        // Negative source extents mirror; fold into the destination.
        let (mut dx, mut dy, mut dw, mut dh) = dst;
        if sw < 0 {
            sx += sw;
            sw = -sw;
            dx += dw;
            dw = -dw;
        }
        if sh < 0 {
            sy += sh;
            sh = -sh;
            dy += dh;
            dh = -dh;
        }
        if sx < 0 || sy < 0 || sx + sw > iw || sy + sh > ih {
            // Out of range: fall back to the whole image.
            if sw > iw || sh > ih || sx < 0 || sy < 0 {
                sx = 0;
                sy = 0;
                sw = sw.min(iw);
                sh = sh.min(ih);
            } else {
                sx = sx.min(iw - sw);
                sy = sy.min(ih - sh);
            }
        }
        if sw <= 0 || sh <= 0 {
            return;
        }
        let Some(pm) = rgba_pixmap(img, (sx as u32, sy as u32, sw as u32, sh as u32)) else { return };
        let place = Aff { a: dw / sw as f64, b: 0.0, c: 0.0, d: dh / sh as f64, e: dx, f: dy };
        self.blit(&pm, place, blend);
    }

    /// Draws a pixmap whose pixel space `place` maps to logical units.
    fn blit(&mut self, pm: &sk::Pixmap, place: Aff, blend: sk::BlendMode) {
        let (sw, sh) = (pm.width(), pm.height());
        let ts = place.then(&self.total());
        if !ts.finite() || ts.det().abs() < 1e-12 {
            return;
        }
        let quality = if ts.a.abs().max(ts.d.abs()) > 2.0 && ts.axis_aligned() {
            sk::FilterQuality::Nearest
        } else {
            sk::FilterQuality::Bilinear
        };
        let mask = self.clip_mask();
        // Draw as a rectangle filled with the image pattern (exact edges).
        let fill = sk::Paint {
            blend_mode: blend,
            shader: sk::Pattern::new(pm.as_ref(), sk::SpreadMode::Pad, quality, 1.0, ts.to_sk()),
            ..Default::default()
        };
        let corners = [
            spt(ts.apply(0.0, 0.0)),
            spt(ts.apply(sw as f64, 0.0)),
            spt(ts.apply(sw as f64, sh as f64)),
            spt(ts.apply(0.0, sh as f64)),
        ];
        if let Some(p) = poly_path(&corners, true) {
            self.pix.fill_path(&p, &fill, sk::FillRule::Winding, sk::Transform::identity(), mask.as_deref());
        }
    }

    /// PATBLT-style raster operation on a logical rectangle.
    fn pat_blt(&mut self, x: f64, y: f64, w: f64, h: f64, rop: u32) {
        let pts = self.rect_points([x, y, x + w, y + h]);
        let Some(path) = poly_path(&pts, true) else { return };
        match rop {
            0x00F0_0021 => {
                let b = self.dc.brush.clone();
                self.fill_with(&path, &b, true);
            }
            0x0000_0042 => self.fill_color(&path, BLACK),
            0x00FF_0062 => self.fill_color(&path, WHITE),
            0x0055_0009 | 0x005A_0049 => {
                let c = match (&self.dc.brush, rop) {
                    (Brush::Solid(c), 0x005A_0049) => *c,
                    (_, 0x005A_0049) => return,
                    _ => WHITE,
                };
                let mask = self.clip_mask();
                let mut paint = sk::Paint::default();
                paint.set_color_rgba8(c.0, c.1, c.2, 255);
                paint.blend_mode = sk::BlendMode::Difference;
                self.pix.fill_path(&path, &paint, sk::FillRule::Winding, sk::Transform::identity(), mask.as_deref());
            }
            _ => {}
        }
    }

    // ----- objects

    fn select(&mut self, o: Obj) {
        match o {
            Obj::Pen(p) => self.dc.pen = p,
            Obj::Brush(b) => self.dc.brush = b,
            Obj::Font(f) => self.dc.font = f,
            Obj::Region(rects) => {
                let rs: Vec<[i32; 4]> = rects
                    .iter()
                    .filter_map(|r| match self.logical_rect_region(*r) {
                        Clip::Rect(r) => Some(r),
                        _ => None,
                    })
                    .collect();
                if rs.is_empty() {
                    self.dc.clip = Clip::All;
                } else {
                    let reg = self.rects_region(&rs);
                    self.combine_clip(reg, RGN_COPY);
                }
            }
            Obj::Other => {}
        }
    }

    fn stock_object(&self, n: u32) -> Option<Obj> {
        let fixed = || LogFont { face: "굴림체".into(), ..LogFont::default_font() };
        Some(match n {
            0 => Obj::Brush(Brush::Solid(WHITE)),
            1 => Obj::Brush(Brush::Solid(Rgb(0xC0, 0xC0, 0xC0))),
            2 => Obj::Brush(Brush::Solid(Rgb(0x80, 0x80, 0x80))),
            3 => Obj::Brush(Brush::Solid(Rgb(0x40, 0x40, 0x40))),
            4 => Obj::Brush(Brush::Solid(BLACK)),
            5 => Obj::Brush(Brush::Null),
            6 => Obj::Pen(Pen::solid(WHITE)),
            7 => Obj::Pen(Pen::solid(BLACK)),
            8 => Obj::Pen(Pen::null()),
            10 | 11 | 16 => Obj::Font(fixed()),
            12 | 13 | 14 | 17 => Obj::Font(LogFont::default_font()),
            18 => Obj::Brush(Brush::Solid(WHITE)),
            19 => Obj::Pen(Pen::solid(BLACK)),
            _ => return None,
        })
    }

    fn save_dc(&mut self) {
        if self.stack.len() < MAX_SAVE_DEPTH {
            self.stack.push(self.dc.clone());
        }
    }

    fn restore_dc(&mut self, n: i32) {
        if n < 0 {
            let k = n.unsigned_abs() as usize;
            if k == 0 || k > self.stack.len() {
                return;
            }
            let idx = self.stack.len() - k;
            self.stack.truncate(idx + 1);
            if let Some(dc) = self.stack.pop() {
                self.dc = dc;
            }
        } else if n > 0 {
            let idx = (n - 1) as usize;
            if idx < self.stack.len() {
                self.stack.truncate(idx + 1);
                if let Some(dc) = self.stack.pop() {
                    self.dc = dc;
                }
            }
        }
    }

    fn brush_from_dib(&self, dib: Option<image::RgbaImage>) -> Brush {
        let Some(img) = dib else { return Brush::Solid(Rgb(0x80, 0x80, 0x80)) };
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 || w > 256 || h > 256 {
            return Brush::Solid(Rgb(0x80, 0x80, 0x80));
        }
        let Some(mut pm) = sk::Pixmap::new(w, h) else { return Brush::Null };
        for (o, p) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(img.pixels()) {
            let a = p.0[3] as u32;
            o[0] = ((p.0[0] as u32 * a + 127) / 255) as u8;
            o[1] = ((p.0[1] as u32 * a + 127) / 255) as u8;
            o[2] = ((p.0[2] as u32 * a + 127) / 255) as u8;
            o[3] = a as u8;
        }
        Brush::Pattern(Rc::new(pm))
    }

    // ----- text

    fn text_out(
        &mut self,
        x: f64,
        y: f64,
        codes: &[u32],
        dx: Option<&[f64]>,
        opts: u32,
        rect: Option<[f64; 4]>,
    ) {
        if let Some(r) = rect
            && opts & 0x2 != 0
        {
            let pts = self.rect_points(r);
            if let Some(p) = poly_path(&pts, true) {
                let bk = self.dc.bk_color;
                self.fill_color(&p, bk);
            }
        }
        let saved = match rect {
            Some(r) if opts & 0x4 != 0 => {
                let old = self.dc.clip.clone();
                let reg = self.logical_rect_region(r);
                self.combine_clip(reg, RGN_AND);
                Some(old)
            }
            _ => None,
        };
        self.draw_glyphs(x, y, codes, dx, opts & 0x10 != 0);
        if let Some(c) = saved {
            self.dc.clip = c;
        }
    }

    fn draw_glyphs(&mut self, x: f64, y: f64, codes: &[u32], dx: Option<&[f64]>, glyph_ids: bool) {
        if codes.is_empty() {
            return;
        }
        let font = self.dc.font.clone();
        let bold = font.weight >= 600;
        let files = resolve_fonts(&font.face, bold);
        let faces: Vec<(ttf_parser::Face, bool)> = files
            .iter()
            .filter_map(|f| ttf_parser::Face::parse(&f.data, f.index).ok().map(|face| (face, f.bold)))
            .collect();
        let Some((prim, _)) = faces.first() else { return };
        let upem = prim.units_per_em() as f64;
        if upem <= 0.0 {
            return;
        }
        let (asc_u, desc_u) = match prim.tables().os2 {
            Some(os2) if os2.windows_ascender() > 0 => {
                (os2.windows_ascender() as f64, -(os2.windows_descender() as f64))
            }
            _ => (prim.ascender() as f64, -(prim.descender() as f64)),
        };
        let cell_u = (asc_u + desc_u).max(upem * 0.5);
        let t = self.total();
        let xv = t.vec(1.0, 0.0);
        let yv = t.vec(0.0, 1.0);
        let xlen = xv.0.hypot(xv.1);
        let ylen = yv.0.hypot(yv.1);
        let em = if font.height < 0.0 {
            -font.height * ylen
        } else if font.height > 0.0 {
            font.height * ylen * upem / cell_u
        } else {
            12.0 * ylen
        };
        if !(em.is_finite() && em >= 0.3) {
            return;
        }
        let em = em.min(4.0 * self.w.max(self.h) as f64 + 100.0);
        let s = em / upem;
        let asc = asc_u * s;
        let desc = desc_u * s;
        let world_rot = if t.b.abs() < 1e-9 * t.a.abs().max(1e-300) { 0.0 } else { xv.1.atan2(xv.0) };
        let theta = world_rot - (font.escapement / 10.0).to_radians();
        let dir = (theta.cos(), theta.sin());
        let down = (-dir.1, dir.0);
        let hscale = if font.width > 0.0 {
            // Requested average width against the font's own.
            let avg = prim
                .glyph_index('x')
                .and_then(|g| prim.glyph_hor_advance(g))
                .map(|a| a as f64 * s)
                .unwrap_or(em * 0.5);
            let want = font.width * xlen;
            if avg > 0.0 { (want / avg).clamp(0.1, 10.0) } else { 1.0 }
        } else {
            1.0
        };

        // Lay out: (face index, glyph, pen position along the baseline).
        let mut glyphs: Vec<(usize, ttf_parser::GlyphId, f64)> = Vec::with_capacity(codes.len());
        let mut pen = 0.0f64;
        for (i, &code) in codes.iter().enumerate() {
            let found = if glyph_ids {
                Some((0usize, ttf_parser::GlyphId(code.min(0xFFFF) as u16)))
            } else if code < 0x20 {
                None
            } else {
                lookup_glyph(&faces, code)
            };
            let adv = match dx.and_then(|d| d.get(i)) {
                Some(d) => d * xlen,
                None => match found {
                    Some((fi, g)) => {
                        let f = &faces[fi].0;
                        let up = f.units_per_em().max(1) as f64;
                        f.glyph_hor_advance(g).unwrap_or(0) as f64 * em / up * hscale
                    }
                    None if code < 0x20 => 0.0,
                    None => em * 0.5,
                },
            };
            if let Some((fi, g)) = found {
                glyphs.push((fi, g, pen));
            }
            pen += if adv.is_finite() { adv.clamp(-1.0e6, 1.0e6) } else { 0.0 };
        }
        let total_w = pen;

        let align = self.dc.text_align;
        let update_cp = align & 1 != 0;
        let (rx, ry) = if update_cp { self.dc.cur } else { (x, y) };
        let rf = t.apply(rx, ry);
        let hshift = match align & 6 {
            6 => -total_w / 2.0,
            2 => -total_w,
            _ => 0.0,
        };
        let vshift = match align & 24 {
            24 => 0.0,
            8 => -desc,
            _ => asc,
        };
        let origin = (
            rf.0 + dir.0 * hshift + down.0 * vshift,
            rf.1 + dir.1 * hshift + down.1 * vshift,
        );
        if update_cp && xlen > 0.0 {
            self.dc.cur = (self.dc.cur.0 + total_w / xlen, self.dc.cur.1);
        }

        let at = |along: f64, across: f64| {
            spt((
                origin.0 + dir.0 * along + down.0 * across,
                origin.1 + dir.1 * along + down.1 * across,
            ))
        };
        let tc = self.dc.text_color;
        if self.dc.bk_opaque && total_w.abs() > 0.0 {
            let q = [at(0.0, -asc), at(total_w, -asc), at(total_w, desc), at(0.0, desc)];
            if let Some(p) = poly_path(&q, true) {
                let bk = self.dc.bk_color;
                self.fill_color(&p, bk);
            }
        }

        let skew = if font.italic { 0.2 } else { 0.0 };
        let mut pb = sk::PathBuilder::new();
        let mut synth_bold = false;
        for &(fi, g, pos) in &glyphs {
            let (f, fb) = &faces[fi];
            let up = f.units_per_em().max(1) as f64;
            let sf = em / up;
            let o = (origin.0 + dir.0 * pos, origin.1 + dir.1 * pos);
            let m = Aff {
                a: sf * hscale * dir.0,
                b: sf * hscale * dir.1,
                c: skew * sf * dir.0 - sf * down.0,
                d: skew * sf * dir.1 - sf * down.1,
                e: o.0,
                f: o.1,
            };
            let mut sink = GlyphSink { pb: &mut pb, m };
            f.outline_glyph(g, &mut sink);
            if bold && !*fb {
                synth_bold = true;
            }
        }
        if let Some(path) = pb.finish() {
            self.fill_color(&path, tc);
            if synth_bold {
                let mask = self.clip_mask();
                let mut paint = sk::Paint::default();
                paint.set_color_rgba8(tc.0, tc.1, tc.2, 255);
                let stroke = sk::Stroke { width: (em * 0.035) as f32, ..Default::default() };
                self.pix.stroke_path(&path, &paint, &stroke, sk::Transform::identity(), mask.as_deref());
            }
        }
        let mut deco = |metrics: Option<ttf_parser::LineMetrics>, fallback_pos: f64| {
            let (pos, thick) = match metrics {
                Some(m) => (m.position as f64 * s, (m.thickness as f64 * s).max(1.0)),
                None => (fallback_pos, (em / 14.0).max(1.0)),
            };
            let q = [
                at(0.0, -pos - thick / 2.0),
                at(total_w, -pos - thick / 2.0),
                at(total_w, -pos + thick / 2.0),
                at(0.0, -pos + thick / 2.0),
            ];
            if let Some(p) = poly_path(&q, true) {
                self.fill_color(&p, tc);
            }
        };
        if font.underline {
            deco(prim.underline_metrics(), -em * 0.1);
        }
        if font.strike {
            deco(prim.strikeout_metrics(), em * 0.3);
        }
    }

    // ----- EMF

    fn emf_points(rec: &[u8], off: usize, n: usize, small: bool) -> Vec<(f64, f64)> {
        let step = if small { 4 } else { 8 };
        let avail = rec.len().saturating_sub(off) / step;
        let n = n.min(avail);
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            let o = off + i * step;
            let p = if small {
                (rd_i16(rec, o).unwrap_or(0) as f64, rd_i16(rec, o + 2).unwrap_or(0) as f64)
            } else {
                (rd_i32(rec, o).unwrap_or(0) as f64, rd_i32(rec, o + 4).unwrap_or(0) as f64)
            };
            v.push(p);
        }
        v
    }

    fn emf_polys(rec: &[u8], small: bool) -> Vec<Vec<(f64, f64)>> {
        let npolys = rd_u32(rec, 24).unwrap_or(0) as usize;
        let total = rd_u32(rec, 28).unwrap_or(0) as usize;
        let counts_off = 32usize;
        if npolys > rec.len() / 4 {
            return Vec::new();
        }
        let pts_off = counts_off + npolys * 4;
        let pts = Self::emf_points(rec, pts_off, total, small);
        let mut out = Vec::with_capacity(npolys);
        let mut k = 0usize;
        for i in 0..npolys {
            let c = rd_u32(rec, counts_off + i * 4).unwrap_or(0) as usize;
            let end = k.saturating_add(c).min(pts.len());
            out.push(pts[k..end].to_vec());
            k = end;
        }
        out
    }

    fn emf_dib(rec: &[u8], off_bmi: usize, cb_bmi: usize, off_bits: usize, cb_bits: usize) -> Option<image::RgbaImage> {
        if cb_bmi == 0 {
            return None;
        }
        let bmi = slice(rec, off_bmi, cb_bmi)?;
        let bits = slice(rec, off_bits, cb_bits).unwrap_or(&[]);
        decode_dib(bmi, bits)
    }

    fn emf_record(&mut self, ty: u32, rec: &[u8]) {
        let i32a = |o: usize| rd_i32(rec, o).unwrap_or(0) as f64;
        let u32a = |o: usize| rd_u32(rec, o).unwrap_or(0);
        match ty {
            // poly records
            2 | 85 => {
                let n = u32a(24) as usize;
                let pts = Self::emf_points(rec, 28, n, ty == 85);
                self.polybezier(&pts);
            }
            3 | 86 => {
                let n = u32a(24) as usize;
                let pts = Self::emf_points(rec, 28, n, ty == 86);
                self.polyline(&pts, true, true);
            }
            4 | 87 => {
                let n = u32a(24) as usize;
                let pts = Self::emf_points(rec, 28, n, ty == 87);
                if self.in_path {
                    self.fig_open = false;
                }
                self.polyline(&pts, false, false);
            }
            5 | 88 => {
                let n = u32a(24) as usize;
                let pts = Self::emf_points(rec, 28, n, ty == 88);
                self.polybezier_to(&pts);
            }
            6 | 89 => {
                let n = u32a(24) as usize;
                let pts = Self::emf_points(rec, 28, n, ty == 89);
                self.polyline_to(&pts);
            }
            7 | 90 => {
                let polys = Self::emf_polys(rec, ty == 90);
                self.polypoly(&polys, false);
            }
            8 | 91 => {
                let polys = Self::emf_polys(rec, ty == 91);
                self.polypoly(&polys, true);
            }
            56 | 92 => {
                let n = u32a(24) as usize;
                let small = ty == 92;
                let pts = Self::emf_points(rec, 28, n, small);
                let toff = 28 + pts.len() * if small { 4 } else { 8 };
                let types = rec.get(toff..).unwrap_or(&[]);
                self.polydraw(&pts, types);
            }
            9 => self.dc.win_ext = (i32a(8), i32a(12)),
            10 => self.dc.win_org = (i32a(8), i32a(12)),
            11 => self.dc.vp_ext = (i32a(8), i32a(12)),
            12 => self.dc.vp_org = (i32a(8), i32a(12)),
            31 | 32 => {
                // SCALEVIEWPORTEXTEX / SCALEWINDOWEXTEX: xNum, xDenom, yNum, yDenom
                let (xn, xd, yn, yd) = (i32a(8), i32a(12), i32a(16), i32a(20));
                if xd != 0.0 && yd != 0.0 {
                    let e = if ty == 31 { &mut self.dc.vp_ext } else { &mut self.dc.win_ext };
                    *e = (e.0 * xn / xd, e.1 * yn / yd);
                }
            }
            17 => {
                let m = u32a(8);
                if (1..=8).contains(&m) {
                    self.dc.map_mode = m;
                }
            }
            18 => self.dc.bk_opaque = u32a(8) == 2,
            19 => self.dc.winding = u32a(8) == 2,
            22 => self.dc.text_align = u32a(8),
            24 => self.dc.text_color = colorref(u32a(8)),
            25 => self.dc.bk_color = colorref(u32a(8)),
            27 => {
                if self.in_path {
                    self.fig_open = false;
                }
                self.move_to(i32a(8), i32a(12));
            }
            54 => {
                let p = (i32a(8), i32a(12));
                let t = self.total();
                self.continue_to(&[Seg::Line(spt(t.apply(p.0, p.1)))], p);
            }
            29 | 30 => {
                if let Some(r) = rd_rect(rec, 8) {
                    let reg = self.logical_rect_region(r);
                    self.combine_clip(reg, if ty == 30 { RGN_AND } else { RGN_DIFF });
                }
            }
            33 => self.save_dc(),
            34 => self.restore_dc(rd_i32(rec, 8).unwrap_or(-1)),
            35 | 36 => {
                let Some(x) = read_xform(rec, 8) else { return };
                if ty == 35 {
                    self.dc.world = x;
                } else {
                    match u32a(32) {
                        1 => self.dc.world = Aff::ID,
                        2 => self.dc.world = x.then(&self.dc.world),
                        3 => self.dc.world = self.dc.world.then(&x),
                        4 => self.dc.world = x,
                        _ => {}
                    }
                }
                if !self.dc.world.finite() {
                    self.dc.world = Aff::ID;
                }
            }
            37 => {
                let ih = u32a(8);
                let obj = if ih & 0x8000_0000 != 0 {
                    self.stock_object(ih & 0x7FFF_FFFF)
                } else {
                    self.emf_objs.get(&ih).cloned()
                };
                if let Some(o) = obj {
                    self.select(o);
                }
            }
            38 => {
                // CREATEPEN: ih, LOGPEN { style, width POINTL, color }
                let ih = u32a(8);
                let style = u32a(12);
                let width = i32a(16).abs();
                let pen = Pen {
                    null: style & 0xF == 5,
                    width,
                    cosmetic: width == 0.0,
                    color: colorref(u32a(24)),
                    style,
                    user_dash: Vec::new(),
                };
                self.emf_objs.insert(ih, Obj::Pen(pen));
            }
            95 => {
                // EXTCREATEPEN: ih, offBmi, cbBmi, offBits, cbBits, LOGPEN_EX
                let ih = u32a(8);
                let style = u32a(28);
                let width = (u32a(32) as f64).min(1.0e6);
                let bstyle = u32a(36);
                let n = (u32a(48) as usize).min(rec.len().saturating_sub(52) / 4).min(64);
                let user_dash = (0..n).map(|i| u32a(52 + i * 4) as f64).collect();
                let geometric = style & 0x0001_0000 != 0;
                let pen = Pen {
                    null: style & 0xF == 5 || bstyle == 1,
                    width,
                    cosmetic: !geometric || width == 0.0,
                    color: colorref(u32a(40)),
                    style,
                    user_dash,
                };
                self.emf_objs.insert(ih, Obj::Pen(pen));
            }
            39 => {
                let ih = u32a(8);
                let b = make_brush(u32a(12), colorref(u32a(16)), u32a(20));
                self.emf_objs.insert(ih, Obj::Brush(b));
            }
            93 | 94 => {
                // CREATEMONOBRUSH / CREATEDIBPATTERNBRUSHPT
                let ih = u32a(8);
                let img = Self::emf_dib(rec, u32a(16) as usize, u32a(20) as usize, u32a(24) as usize, u32a(28) as usize);
                let b = self.brush_from_dib(img);
                self.emf_objs.insert(ih, Obj::Brush(b));
            }
            40 => {
                self.emf_objs.remove(&u32a(8));
            }
            49 => {
                self.emf_objs.insert(u32a(8), Obj::Other);
            }
            82 => {
                let ih = u32a(8);
                if let Some(f) = read_logfontw(rec, 12) {
                    self.emf_objs.insert(ih, Obj::Font(f));
                }
            }
            41 => {
                // ANGLEARC: center, radius, start angle, sweep (degrees, CCW)
                let (cx, cy) = (i32a(8), i32a(12));
                let r = u32a(16) as f64;
                let a0 = rd_f32(rec, 20).unwrap_or(0.0) as f64;
                let sw = rd_f32(rec, 24).unwrap_or(0.0) as f64;
                if !(a0.is_finite() && sw.is_finite()) {
                    return;
                }
                let t = self.total();
                let n = ((sw.abs() / 360.0) * 64.0).ceil().clamp(2.0, 512.0) as usize;
                let mut segs = Vec::with_capacity(n + 1);
                let mut last = self.dc.cur;
                for i in 0..=n {
                    let a = (a0 + sw * i as f64 / n as f64).to_radians();
                    let p = (cx + r * a.cos(), cy - r * a.sin());
                    segs.push(Seg::Line(spt(t.apply(p.0, p.1))));
                    last = p;
                }
                self.continue_to(&segs, last);
            }
            42 => {
                if let Some(r) = rd_rect(rec, 8) {
                    self.ellipse(r);
                }
            }
            43 => {
                if let Some(r) = rd_rect(rec, 8) {
                    self.rectangle(r);
                }
            }
            44 => {
                if let Some(r) = rd_rect(rec, 8) {
                    self.round_rect(r, i32a(24), i32a(28));
                }
            }
            45..=47 | 55 => {
                if let Some(r) = rd_rect(rec, 8) {
                    let s = (i32a(24), i32a(28));
                    let e = (i32a(32), i32a(36));
                    match ty {
                        45 => self.arc(0, r, s, e),
                        46 => self.arc(1, r, s, e),
                        47 => self.arc(2, r, s, e),
                        _ => self.arc_to(r, s, e),
                    }
                }
            }
            57 => self.dc.arc_ccw = u32a(8) != 2,
            59 => {
                self.path = Some(sk::PathBuilder::new());
                self.in_path = true;
                self.fig_open = false;
            }
            60 => self.in_path = false,
            61 => self.close_figure(),
            62..=64 => {
                self.in_path = false;
                let Some(path) = self.path.take().and_then(|pb| pb.finish()) else { return };
                if ty != 64 {
                    self.fill(&path);
                }
                if ty != 62 {
                    self.stroke(&path);
                }
            }
            68 => {
                self.path = None;
                self.in_path = false;
            }
            67 => {
                self.in_path = false;
                let path = self.path.take().and_then(|pb| pb.finish());
                let reg = self.path_region(path, self.dc.winding);
                let mode = u32a(8);
                self.combine_clip(reg, mode);
            }
            75 => {
                let cb = u32a(8) as usize;
                let mode = u32a(12);
                if cb < 32 {
                    if mode == RGN_COPY {
                        self.dc.clip = Clip::All;
                    }
                    return;
                }
                let rects = self.rgn_rects(rec, 16, cb, true);
                let reg = if rects.is_empty() {
                    Clip::Rect([0, 0, 0, 0])
                } else {
                    self.rects_region(&rects)
                };
                self.combine_clip(reg, mode);
            }
            71 | 74 => {
                // FILLRGN (bounds, cb, ihBrush, data) / PAINTRGN (bounds, cb, data)
                let cb = u32a(24) as usize;
                let (brush, off) = if ty == 71 {
                    let ih = u32a(28);
                    let b = if ih & 0x8000_0000 != 0 {
                        self.stock_object(ih & 0x7FFF_FFFF)
                    } else {
                        self.emf_objs.get(&ih).cloned()
                    };
                    match b {
                        Some(Obj::Brush(b)) => (b, 32),
                        _ => return,
                    }
                } else {
                    (self.dc.brush.clone(), 28)
                };
                let rects = self.rgn_rects(rec, off, cb, false);
                let mut pb = sk::PathBuilder::new();
                for r in rects {
                    if let Some(rc) = sk::Rect::from_ltrb(r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32) {
                        pb.push_rect(rc);
                    }
                }
                if let Some(p) = pb.finish() {
                    self.fill_with(&p, &brush, true);
                }
            }
            15 => {
                let (x, y) = (i32a(8), i32a(12));
                let c = colorref(u32a(16));
                let t = self.total();
                let (ox, oy) = t.apply(x, y);
                let s = self.line_scale(&t).max(1.0);
                if let Some(r) = sk::Rect::from_xywh(ox as f32, oy as f32, s as f32, s as f32) {
                    let p = sk::PathBuilder::from_rect(r);
                    self.fill_color(&p, c);
                }
            }
            76 | 77 | 114 => {
                // BITBLT / STRETCHBLT / ALPHABLEND
                let (x, y, cx, cy) = (i32a(24), i32a(28), i32a(32), i32a(36));
                let rop = u32a(40);
                let (xs, ys) = (rd_i32(rec, 44).unwrap_or(0) as i64, rd_i32(rec, 48).unwrap_or(0) as i64);
                let (off_bmi, cb_bmi, off_bits, cb_bits) =
                    (u32a(84) as usize, u32a(88) as usize, u32a(92) as usize, u32a(96) as usize);
                let (cxs, cys) = if ty == 76 {
                    (cx as i64, cy as i64)
                } else {
                    (rd_i32(rec, 100).unwrap_or(0) as i64, rd_i32(rec, 104).unwrap_or(0) as i64)
                };
                if cb_bmi == 0 || ty == 76 && rec.len() < 100 {
                    if ty != 114 {
                        self.pat_blt(x, y, cx, cy, rop);
                    }
                    return;
                }
                let Some(img) = Self::emf_dib(rec, off_bmi, cb_bmi, off_bits, cb_bits) else { return };
                let blend = if ty == 114 { sk::BlendMode::SourceOver } else { rop_blend(rop) };
                let img = if ty != 114 && (rop >> 16) & 0xFF == 0x33 { invert_image(img) } else { img };
                self.draw_image(&img, (xs, ys, cxs, cys), (x, y, cx, cy), blend);
            }
            81 => {
                // STRETCHDIBITS
                let (x, y) = (i32a(24), i32a(28));
                let (xs, ys) = (rd_i32(rec, 32).unwrap_or(0) as i64, rd_i32(rec, 36).unwrap_or(0) as i64);
                let (cxs, cys) = (rd_i32(rec, 40).unwrap_or(0) as i64, rd_i32(rec, 44).unwrap_or(0) as i64);
                let (off_bmi, cb_bmi, off_bits, cb_bits) =
                    (u32a(48) as usize, u32a(52) as usize, u32a(56) as usize, u32a(60) as usize);
                let rop = u32a(68);
                let (cx, cy) = (i32a(72), i32a(76));
                let Some(img) = Self::emf_dib(rec, off_bmi, cb_bmi, off_bits, cb_bits) else {
                    self.pat_blt(x, y, cx, cy, rop);
                    return;
                };
                let bottom_up = slice(rec, off_bmi, cb_bmi).map(dib_bottom_up).unwrap_or(true);
                let ys = if bottom_up { img.height() as i64 - ys - cys } else { ys };
                let blend = rop_blend(rop);
                let img = if (rop >> 16) & 0xFF == 0x33 { invert_image(img) } else { img };
                self.draw_image(&img, (xs, ys, cxs, cys), (x, y, cx, cy), blend);
            }
            80 => {
                // SETDIBITSTODEVICE
                let (x, y) = (i32a(24), i32a(28));
                let (cxs, cys) = (rd_i32(rec, 40).unwrap_or(0) as i64, rd_i32(rec, 44).unwrap_or(0) as i64);
                let (off_bmi, cb_bmi, off_bits, cb_bits) =
                    (u32a(48) as usize, u32a(52) as usize, u32a(56) as usize, u32a(60) as usize);
                if let Some(img) = Self::emf_dib(rec, off_bmi, cb_bmi, off_bits, cb_bits) {
                    let (w, h) = (img.width() as i64, img.height() as i64);
                    self.draw_image(&img, (0, 0, cxs.min(w), cys.min(h)), (x, y, cxs.min(w) as f64, cys.min(h) as f64), sk::BlendMode::SourceOver);
                }
            }
            83 | 84 => self.emf_text(rec, ty == 84),
            108 => {
                // SMALLTEXTOUT
                let (x, y) = (i32a(8), i32a(12));
                let n = (u32a(16) as usize).min(rec.len());
                let opts = u32a(20);
                let mut off = 36usize;
                let rect = if opts & 0x100 == 0 {
                    off += 16;
                    rd_rect(rec, 36)
                } else {
                    None
                };
                let codes: Vec<u32> = if opts & 0x200 != 0 {
                    rec.get(off..).unwrap_or(&[]).iter().take(n).map(|&b| b as u32).collect()
                } else {
                    (0..n).map_while(|i| rd_u16(rec, off + i * 2)).map(|c| c as u32).collect()
                };
                let codes = if opts & 0x10 != 0 { codes } else { utf16_codes(&codes) };
                self.text_out(x, y, &codes, None, opts, rect);
            }
            118 => self.gradient_fill(rec),
            20 => self.dc.rop2 = u32a(8),
            26 => {
                // OFFSETCLIPRGN: logical offset
                let v = self.total().vec(i32a(8), i32a(12));
                self.offset_clip(v);
            }
            72 => {
                // FRAMERGN: bounds, cbRgnData, ihBrush, width, height, RgnData
                let cb = u32a(24) as usize;
                let Some(Obj::Brush(b)) = self.emf_brush(u32a(28)) else { return };
                let rects = self.rgn_rects(rec, 40, cb, false);
                let t = self.total();
                let fw = t.vec(i32a(32), 0.0);
                let fh = t.vec(0.0, i32a(36));
                self.frame_rects(&rects, fw.0.hypot(fw.1), fh.0.hypot(fh.1), &b);
            }
            73 => {
                // INVERTRGN: bounds, cbRgnData, RgnData
                let rects = self.rgn_rects(rec, 28, u32a(24) as usize, false);
                self.invert_rects(&rects);
            }
            78 => self.emf_maskblt(rec),
            79 => self.emf_plgblt(rec),
            116 => {
                // TRANSPARENTBLT: STRETCHBLT layout, the colour key in dwRop.
                let (x, y, cx, cy) = (i32a(24), i32a(28), i32a(32), i32a(36));
                let key = colorref(u32a(40));
                let (xs, ys) = (rd_i32(rec, 44).unwrap_or(0) as i64, rd_i32(rec, 48).unwrap_or(0) as i64);
                let (cxs, cys) = (rd_i32(rec, 100).unwrap_or(0) as i64, rd_i32(rec, 104).unwrap_or(0) as i64);
                let img = Self::emf_dib(rec, u32a(84) as usize, u32a(88) as usize, u32a(92) as usize, u32a(96) as usize);
                let Some(mut img) = img else { return };
                for p in img.pixels_mut() {
                    if p.0[0] == key.0 && p.0[1] == key.1 && p.0[2] == key.2 {
                        p.0[3] = 0;
                    }
                }
                self.draw_image(&img, (xs, ys, cxs, cys), (x, y, cx, cy), sk::BlendMode::SourceOver);
            }
            _ => {}
        }
    }

    fn emf_brush(&self, ih: u32) -> Option<Obj> {
        if ih & 0x8000_0000 != 0 {
            self.stock_object(ih & 0x7FFF_FFFF)
        } else {
            self.emf_objs.get(&ih).cloned()
        }
    }

    /// Moves the clip region by an output-space vector.
    fn offset_clip(&mut self, v: (f64, f64)) {
        if !(v.0.is_finite() && v.1.is_finite()) {
            return;
        }
        let lim = (MAX_OUT_PX * 2) as f64;
        let (dx, dy) = (v.0.round().clamp(-lim, lim) as i32, v.1.round().clamp(-lim, lim) as i32);
        self.dc.clip = match &self.dc.clip {
            Clip::All => Clip::All,
            Clip::Rect(r) => Clip::Rect([r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy]),
            Clip::Mask(m) => Clip::Mask(Rc::new(shift_mask(m, dx, dy))),
        };
    }

    /// FRAMERGN: the inside border (fw × fh output pixels) of a region.
    fn frame_rects(&mut self, rects: &[[i32; 4]], fw: f64, fh: f64, brush: &Brush) {
        let Some(mut m) = sk::Mask::new(self.w, self.h) else { return };
        for r in rects {
            paint_mask_rect(&mut m, *r, 255);
        }
        let fw = (fw.round() as i32).clamp(1, MAX_OUT_PX as i32);
        let fh = (fh.round() as i32).clamp(1, MAX_OUT_PX as i32);
        let mut inner = m.clone();
        for (dx, dy) in [(fw, 0), (-fw, 0), (0, fh), (0, -fh)] {
            let s = shift_mask(&m, dx, dy);
            mask_op(&mut inner, &s, |a, b| a.min(b));
        }
        mask_op(&mut m, &inner, |a, b| a.saturating_sub(b));
        if let Some(c) = self.clip_mask() {
            mask_op(&mut m, &c, |a, b| ((a as u32 * b as u32 + 127) / 255) as u8);
        }
        if let Some(r) = sk::Rect::from_xywh(0.0, 0.0, self.w as f32, self.h as f32) {
            let p = sk::PathBuilder::from_rect(r);
            self.fill_with_mask(&p, brush, true, Some(&m));
        }
    }

    /// INVERTRGN: every pixel of the region inverted.
    fn invert_rects(&mut self, rects: &[[i32; 4]]) {
        let mut pb = sk::PathBuilder::new();
        for r in rects {
            if let Some(rc) = sk::Rect::from_ltrb(r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32) {
                pb.push_rect(rc);
            }
        }
        let Some(p) = pb.finish() else { return };
        let mask = self.clip_mask();
        let mut paint = sk::Paint { blend_mode: sk::BlendMode::Difference, anti_alias: false, ..Default::default() };
        paint.set_color_rgba8(255, 255, 255, 255);
        self.pix.fill_path(&p, &paint, sk::FillRule::Winding, sk::Transform::identity(), mask.as_deref());
    }

    /// MASKBLT: source where the mask is 1 drawn with the foreground ROP3,
    /// where it is 0 with the background ROP3 (usually "leave the
    /// destination": a transparent blit).
    fn emf_maskblt(&mut self, rec: &[u8]) {
        let i32a = |o: usize| rd_i32(rec, o).unwrap_or(0);
        let u32a = |o: usize| rd_u32(rec, o).unwrap_or(0) as usize;
        let (x, y, cx, cy) = (i32a(24) as f64, i32a(28) as f64, i32a(32) as f64, i32a(36) as f64);
        let rop4 = rd_u32(rec, 40).unwrap_or(0);
        let fore = (rop4 >> 16) & 0xFF;
        let back = (rop4 >> 24) & 0xFF;
        let (xs, ys) = (i32a(44) as i64, i32a(48) as i64);
        let src = Self::emf_dib(rec, u32a(84), u32a(88), u32a(92), u32a(96));
        let mask = Self::emf_dib(rec, u32a(112), u32a(116), u32a(120), u32a(124));
        let (xm, ym) = (i32a(100) as i64, i32a(104) as i64);
        let Some(src) = src else {
            self.pat_blt(x, y, cx, cy, rop3_code(fore));
            return;
        };
        let place = Aff { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: x, f: y };
        let (cw, ch) = (cx.abs() as i64, cy.abs() as i64);
        for (pass, rop) in [(false, back), (true, fore)] {
            if rop == 0xAA {
                continue; // destination unchanged
            }
            let Some(pm) = masked_rop_pixmap(&src, (xs, ys, cw, ch), mask.as_ref(), (xm, ym), pass, rop) else {
                continue;
            };
            self.blit(&pm, place, rop_blend(rop << 16));
        }
    }

    /// PLGBLT: the source rectangle mapped onto a parallelogram, optionally
    /// through a monochrome mask.
    fn emf_plgblt(&mut self, rec: &[u8]) {
        let i32a = |o: usize| rd_i32(rec, o).unwrap_or(0);
        let u32a = |o: usize| rd_u32(rec, o).unwrap_or(0) as usize;
        let p = |k: usize| (i32a(24 + k * 8) as f64, i32a(28 + k * 8) as f64);
        let (p0, p1, p2) = (p(0), p(1), p(2));
        let (xs, ys, cxs, cys) = (i32a(48) as i64, i32a(52) as i64, i32a(56) as i64, i32a(60) as i64);
        let Some(src) = Self::emf_dib(rec, u32a(96), u32a(100), u32a(104), u32a(108)) else { return };
        let mask = Self::emf_dib(rec, u32a(124), u32a(128), u32a(132), u32a(136));
        let (xm, ym) = (i32a(112) as i64, i32a(116) as i64);
        if cxs <= 0 || cys <= 0 {
            return;
        }
        let Some(pm) = masked_rop_pixmap(&src, (xs, ys, cxs, cys), mask.as_ref(), (xm, ym), true, 0xCC) else {
            return;
        };
        let (w, h) = (pm.width() as f64, pm.height() as f64);
        let place = Aff {
            a: (p1.0 - p0.0) / w,
            b: (p1.1 - p0.1) / w,
            c: (p2.0 - p0.0) / h,
            d: (p2.1 - p0.1) / h,
            e: p0.0,
            f: p0.1,
        };
        self.blit(&pm, place, sk::BlendMode::SourceOver);
    }

    /// Fills an output-space triangle with colours interpolated linearly
    /// from its corners (GRADIENT_FILL_TRIANGLE, EMF+ path gradients).
    /// Colours are non-premultiplied RGBA in 0..1; `extra` further masks.
    fn fill_triangle_gradient(&mut self, p: [(f64, f64); 3], c: [[f64; 4]; 3], extra: Option<&sk::Mask>) {
        let det = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
        if !det.is_finite() || det.abs() < 1e-9 {
            return;
        }
        let xs = [p[0].0, p[1].0, p[2].0];
        let ys = [p[0].1, p[1].1, p[2].1];
        let fmin = |v: [f64; 3]| v[0].min(v[1]).min(v[2]);
        let fmax = |v: [f64; 3]| v[0].max(v[1]).max(v[2]);
        let x0 = fmin(xs).floor().max(0.0);
        let y0 = fmin(ys).floor().max(0.0);
        let x1 = fmax(xs).ceil().min(self.w as f64);
        let y1 = fmax(ys).ceil().min(self.h as f64);
        if !(x1 > x0 && y1 > y0) {
            return;
        }
        let (bx, by) = (x0 as i64, y0 as i64);
        let (bw, bh) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let Some(mut cov) = sk::Mask::new(bw, bh) else { return };
        let tri = [spt((p[0].0 - x0, p[0].1 - y0)), spt((p[1].0 - x0, p[1].1 - y0)), spt((p[2].0 - x0, p[2].1 - y0))];
        let Some(path) = poly_path(&tri, true) else { return };
        cov.fill_path(&path, sk::FillRule::Winding, true, sk::Transform::identity());
        let clip = self.clip_mask();
        let stride = self.w as usize;
        let data = self.pix.data_mut();
        for row in 0..bh as usize {
            for col in 0..bw as usize {
                let mut a = cov.data()[row * bw as usize + col] as f64 / 255.0;
                if a <= 0.0 {
                    continue;
                }
                let (gx, gy) = (bx as usize + col, by as usize + row);
                let gi = gy * stride + gx;
                if let Some(m) = &clip {
                    a *= m.data()[gi] as f64 / 255.0;
                }
                if let Some(m) = extra {
                    a *= m.data().get(gi).copied().unwrap_or(0) as f64 / 255.0;
                }
                if a <= 0.0 {
                    continue;
                }
                // Barycentric weights at the pixel centre, clamped for
                // antialiased edge pixels just outside.
                let (px, py) = (gx as f64 + 0.5, gy as f64 + 0.5);
                let w1 = ((px - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (py - p[0].1)) / det;
                let w2 = ((p[1].0 - p[0].0) * (py - p[0].1) - (px - p[0].0) * (p[1].1 - p[0].1)) / det;
                let w = [(1.0 - w1 - w2).max(0.0), w1.max(0.0), w2.max(0.0)];
                let sum = w[0] + w[1] + w[2];
                if sum <= 0.0 {
                    continue;
                }
                let ch = |k: usize| (w[0] * c[0][k] + w[1] * c[1][k] + w[2] * c[2][k]) / sum;
                let alpha = (ch(3) * a).clamp(0.0, 1.0);
                let o = gi * 4;
                for k in 0..3 {
                    let s = ch(k).clamp(0.0, 1.0) * 255.0 * alpha;
                    data[o + k] = (s + data[o + k] as f64 * (1.0 - alpha)).round().clamp(0.0, 255.0) as u8;
                }
                data[o + 3] = (alpha * 255.0 + data[o + 3] as f64 * (1.0 - alpha)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// Rectangles of an RGNDATA in output pixels. `device`: coordinates are
    /// device units (EXTSELECTCLIPRGN), else logical.
    fn rgn_rects(&self, rec: &[u8], off: usize, cb: usize, device: bool) -> Vec<[i32; 4]> {
        let Some(data) = slice(rec, off, cb).or_else(|| rec.get(off..)) else { return Vec::new() };
        let n = rd_u32(data, 8).unwrap_or(0) as usize;
        let n = n.min(data.len().saturating_sub(32) / 16);
        let t = if device { self.dev_to_out } else { self.total() };
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            if let Some(r) = rd_rect(data, 32 + i * 16) {
                let (x0, y0) = t.apply(r[0], r[1]);
                let (x1, y1) = t.apply(r[2], r[3]);
                v.push(self.snap_rect(x0, y0, x1, y1));
            }
        }
        v
    }

    fn emf_text(&mut self, rec: &[u8], wide: bool) {
        let x = rd_i32(rec, 36).unwrap_or(0) as f64;
        let y = rd_i32(rec, 40).unwrap_or(0) as f64;
        let n = (rd_u32(rec, 44).unwrap_or(0) as usize).min(rec.len());
        let off_str = rd_u32(rec, 48).unwrap_or(0) as usize;
        let opts = rd_u32(rec, 52).unwrap_or(0);
        let rect = rd_rect(rec, 56);
        let off_dx = rd_u32(rec, 72).unwrap_or(0) as usize;
        let pdy = opts & 0x2000 != 0;
        let dx_step = if pdy { 8 } else { 4 };
        let units = n;
        let raw_dx: Option<Vec<f64>> = if off_dx >= 76 && off_dx.saturating_add(units * dx_step) <= rec.len() {
            Some((0..units).map(|i| rd_i32(rec, off_dx + i * dx_step).unwrap_or(0) as f64).collect())
        } else {
            None
        };
        let (codes, dx) = if wide {
            let units: Vec<u32> =
                (0..n).map_while(|i| rd_u16(rec, off_str.checked_add(i * 2)?)).map(|c| c as u32).collect();
            if opts & 0x10 != 0 {
                (units, raw_dx)
            } else {
                utf16_with_dx(&units, raw_dx.as_deref())
            }
        } else {
            let bytes = rec.get(off_str..).unwrap_or(&[]);
            let bytes = &bytes[..n.min(bytes.len())];
            let enc = encoding_for(self.dc.font.charset, &self.dc.font.face);
            decode_ansi(bytes, enc, raw_dx.as_deref())
        };
        let rect = if opts & 0x6 != 0 { rect } else { None };
        self.text_out(x, y, &codes, dx.as_deref(), opts, rect);
    }

    fn gradient_fill(&mut self, rec: &[u8]) {
        let nv = rd_u32(rec, 24).unwrap_or(0) as usize;
        let nt = rd_u32(rec, 28).unwrap_or(0) as usize;
        let mode = rd_u32(rec, 32).unwrap_or(0);
        if nv > rec.len() / 16 {
            return;
        }
        let vert = |i: usize| -> Option<((f64, f64), sk::Color)> {
            let o = 36 + i * 16;
            let x = rd_i32(rec, o)? as f64;
            let y = rd_i32(rec, o + 4)? as f64;
            let c = |k: usize| rd_u16(rec, o + 8 + k * 2).map(|v| (v >> 8) as u8);
            Some(((x, y), sk::Color::from_rgba8(c(0)?, c(1)?, c(2)?, 255)))
        };
        let rgba = |c: sk::Color| [c.red() as f64, c.green() as f64, c.blue() as f64, 1.0];
        let base = 36 + nv * 16;
        let t = self.total();
        let mask = self.clip_mask();
        if mode == 2 {
            let nt = nt.min(rec.len() / 12);
            for i in 0..nt {
                let idx = |k: usize| rd_u32(rec, base + i * 12 + k * 4).map(|v| v as usize);
                let (Some(a), Some(b), Some(c)) = (idx(0), idx(1), idx(2)) else { break };
                let (Some(va), Some(vb), Some(vc)) = (vert(a), vert(b), vert(c)) else { continue };
                let pts = [t.apply(va.0.0, va.0.1), t.apply(vb.0.0, vb.0.1), t.apply(vc.0.0, vc.0.1)];
                self.fill_triangle_gradient(pts, [rgba(va.1), rgba(vb.1), rgba(vc.1)], None);
            }
        } else {
            let nt = nt.min(rec.len() / 8);
            for i in 0..nt {
                let (Some(a), Some(b)) = (rd_u32(rec, base + i * 8), rd_u32(rec, base + i * 8 + 4)) else { break };
                let (Some(va), Some(vb)) = (vert(a as usize), vert(b as usize)) else { continue };
                let p0 = t.apply(va.0.0, va.0.1);
                let p1 = t.apply(vb.0.0, vb.0.1);
                let (s, e) = if mode == 0 {
                    (spt(p0), spt((p1.0, p0.1)))
                } else {
                    (spt(p0), spt((p0.0, p1.1)))
                };
                let shader = sk::LinearGradient::new(
                    s,
                    e,
                    vec![sk::GradientStop::new(0.0, va.1), sk::GradientStop::new(1.0, vb.1)],
                    sk::SpreadMode::Pad,
                    sk::Transform::identity(),
                );
                let rect = [p0, (p1.0, p0.1), p1, (p0.0, p1.1)].map(spt);
                if let (Some(sh), Some(p)) = (shader, poly_path(&rect, true)) {
                    let paint = sk::Paint { shader: sh, ..Default::default() };
                    self.pix.fill_path(&p, &paint, sk::FillRule::Winding, sk::Transform::identity(), mask.as_deref());
                } else if let Some(p) = poly_path(&rect, true) {
                    let mut paint = sk::Paint::default();
                    paint.set_color(va.1);
                    self.pix.fill_path(&p, &paint, sk::FillRule::Winding, sk::Transform::identity(), mask.as_deref());
                }
            }
        }
    }

    // ----- WMF

    fn wmf_add_object(&mut self, o: Obj) {
        if let Some(slot) = self.wmf_objs.iter_mut().find(|s| s.is_none()) {
            *slot = Some(o);
        } else if self.wmf_objs.len() < MAX_WMF_OBJECTS {
            self.wmf_objs.push(Some(o));
        }
    }

    fn wmf_record(&mut self, func: u16, rec: &[u8]) -> bool {
        let p = |i: usize| rd_i16(rec, 6 + i * 2).unwrap_or(0) as f64;
        let pu = |i: usize| rd_u16(rec, 6 + i * 2).unwrap_or(0);
        let nparams = (rec.len() - 6) / 2;
        let rect4 = |i: usize| [p(i + 3), p(i + 2), p(i + 1), p(i)]; // bottom,right,top,left order
        match func {
            0x0103 | 0x020D | 0x020E | 0x0211 | 0x0412 => {} // map mode / viewport: fixed by the player
            0x0102 => self.dc.bk_opaque = pu(0) == 2,
            0x0106 => self.dc.winding = pu(0) == 2,
            0x012E => self.dc.text_align = pu(0) as u32,
            0x0201 => self.dc.bk_color = colorref(rd_u32(rec, 6).unwrap_or(0)),
            0x0209 => self.dc.text_color = colorref(rd_u32(rec, 6).unwrap_or(0)),
            0x020B => self.dc.win_org = (p(1), p(0)),
            0x020C => self.dc.win_ext = (p(1), p(0)),
            0x020F => self.dc.win_org = (self.dc.win_org.0 + p(1), self.dc.win_org.1 + p(0)),
            0x0410 => {
                let (yd, yn, xd, xn) = (p(0), p(1), p(2), p(3));
                if xd != 0.0 && yd != 0.0 {
                    let e = self.dc.win_ext;
                    self.dc.win_ext = (e.0 * xn / xd, e.1 * yn / yd);
                }
            }
            0x0214 => self.move_to(p(1), p(0)),
            0x0213 => {
                let pt = (p(1), p(0));
                let t = self.total();
                self.continue_to(&[Seg::Line(spt(t.apply(pt.0, pt.1)))], pt);
            }
            0x0415 | 0x0416 => {
                let r = rect4(0);
                let reg = self.logical_rect_region(r);
                self.combine_clip(reg, if func == 0x0416 { RGN_AND } else { RGN_DIFF });
            }
            0x041B => self.rectangle(rect4(0)),
            0x0418 => self.ellipse(rect4(0)),
            0x061C => self.round_rect(rect4(2), p(1), p(0)),
            0x0817 | 0x081A | 0x0830 => {
                let r = rect4(4);
                let s = (p(3), p(2));
                let e = (p(1), p(0));
                let kind = match func {
                    0x0817 => 0,
                    0x0830 => 1,
                    _ => 2,
                };
                self.arc(kind, r, s, e);
            }
            0x0324 | 0x0325 => {
                let n = (pu(0) as usize).min(nparams.saturating_sub(1) / 2);
                let pts: Vec<(f64, f64)> = (0..n).map(|i| (p(1 + 2 * i), p(2 + 2 * i))).collect();
                if func == 0x0324 {
                    self.polyline(&pts, true, true);
                } else {
                    self.polyline(&pts, false, false);
                }
            }
            0x0538 => {
                let np = (pu(0) as usize).min(nparams.saturating_sub(1));
                let mut k = 1 + np;
                let mut polys = Vec::with_capacity(np);
                for i in 0..np {
                    let c = pu(1 + i) as usize;
                    let c = c.min(nparams.saturating_sub(k) / 2);
                    polys.push((0..c).map(|j| (p(k + 2 * j), p(k + 2 * j + 1))).collect());
                    k += 2 * c;
                }
                self.polypoly(&polys, true);
            }
            0x0521 => {
                // TEXTOUT: count, string (even padded), y, x
                let n = (pu(0) as usize).min(rec.len().saturating_sub(8));
                let bytes = rec.get(8..8 + n).unwrap_or(&[]);
                let pos = 8 + n.div_ceil(2) * 2;
                let y = rd_i16(rec, pos).unwrap_or(0) as f64;
                let x = rd_i16(rec, pos + 2).unwrap_or(0) as f64;
                let enc = encoding_for(self.dc.font.charset, &self.dc.font.face);
                let (codes, _) = decode_ansi(bytes, enc, None);
                self.text_out(x, y, &codes, None, 0, None);
            }
            0x0A32 => {
                // EXTTEXTOUT: y, x, count, options, [rect], string, [dx]
                let y = p(0);
                let x = p(1);
                let n = pu(2) as usize;
                let opts = pu(3) as u32;
                let mut off = 14usize;
                let rect = if opts & 0x6 != 0 {
                    let r = [p(4), p(5), p(6), p(7)];
                    off += 8;
                    Some(r)
                } else {
                    None
                };
                let n = n.min(rec.len().saturating_sub(off));
                let bytes = rec.get(off..off + n).unwrap_or(&[]);
                let dx_off = off + n.div_ceil(2) * 2;
                let dx: Option<Vec<f64>> = if dx_off + n * 2 <= rec.len() && n > 0 {
                    Some((0..n).map(|i| rd_i16(rec, dx_off + i * 2).unwrap_or(0) as f64).collect())
                } else {
                    None
                };
                let enc = encoding_for(self.dc.font.charset, &self.dc.font.face);
                let (codes, dx) = decode_ansi(bytes, enc, dx.as_deref());
                self.text_out(x, y, &codes, dx.as_deref(), opts & !0x10, rect);
            }
            0x001E => self.save_dc(),
            0x0127 => self.restore_dc(p(0) as i32),
            0x012D => {
                let i = pu(0) as usize;
                if let Some(Some(o)) = self.wmf_objs.get(i).cloned() {
                    self.select(o);
                }
            }
            0x012C => {
                let i = pu(0) as usize;
                match self.wmf_objs.get(i).cloned() {
                    Some(Some(o @ Obj::Region(_))) => self.select(o),
                    _ => self.dc.clip = Clip::All,
                }
            }
            0x01F0 => {
                let i = pu(0) as usize;
                if let Some(s) = self.wmf_objs.get_mut(i) {
                    *s = None;
                }
            }
            0x02FA => {
                let style = pu(0) as u32;
                let width = p(1).abs();
                let pen = Pen {
                    null: style & 0xF == 5,
                    width,
                    cosmetic: width == 0.0,
                    color: colorref(rd_u32(rec, 12).unwrap_or(0)),
                    style,
                    user_dash: Vec::new(),
                };
                self.wmf_add_object(Obj::Pen(pen));
            }
            0x02FC => {
                let b = make_brush(pu(0) as u32, colorref(rd_u32(rec, 8).unwrap_or(0)), pu(3) as u32);
                self.wmf_add_object(Obj::Brush(b));
            }
            0x02FB => {
                let f = read_logfont16(rec, 6);
                self.wmf_add_object(Obj::Font(f));
            }
            0x0142 => {
                // DIBCREATEPATTERNBRUSH: style, usage, DIB
                let img = rec.get(10..).and_then(packed_dib);
                let b = self.brush_from_dib(img);
                self.wmf_add_object(Obj::Brush(b));
            }
            0x06FF => {
                let rects = wmf_region_rects(rec.get(6..).unwrap_or(&[]));
                self.wmf_add_object(Obj::Region(rects));
            }
            0x00F7 | 0x01F9 => self.wmf_add_object(Obj::Other),
            0x0228 | 0x012B => {
                // FILLREGION (region, brush) / PAINTREGION (region)
                let reg = self.wmf_objs.get(pu(0) as usize).cloned().flatten();
                let brush = if func == 0x0228 {
                    match self.wmf_objs.get(pu(1) as usize).cloned().flatten() {
                        Some(Obj::Brush(b)) => b,
                        _ => return true,
                    }
                } else {
                    self.dc.brush.clone()
                };
                if let Some(Obj::Region(rects)) = reg {
                    let mut pb = sk::PathBuilder::new();
                    for r in rects {
                        let pts = self.rect_points(r);
                        pb.move_to(pts[0].x, pts[0].y);
                        for q in &pts[1..] {
                            pb.line_to(q.x, q.y);
                        }
                        pb.close();
                    }
                    if let Some(path) = pb.finish() {
                        self.fill_with(&path, &brush, true);
                    }
                }
            }
            0x061D => {
                // PATBLT: rop(u32), h, w, y, x
                let rop = rd_u32(rec, 6).unwrap_or(0);
                let (h, w, y, x) = (p(2), p(3), p(4), p(5));
                self.pat_blt(x, y, w, h, rop);
            }
            0x0F43 => {
                // STRETCHDIB: rop, usage, srcH, srcW, ySrc, xSrc, dstH, dstW, yDst, xDst, DIB
                let rop = rd_u32(rec, 6).unwrap_or(0);
                let (sh, sw, ys, xs) = (p(3), p(4), p(5), p(6));
                let (dh, dw, yd, xd) = (p(7), p(8), p(9), p(10));
                if let Some(dib) = rec.get(28..) {
                    self.wmf_dib(dib, rop, (xs, ys, sw, sh), (xd, yd, dw, dh));
                }
            }
            0x0B41 => {
                // DIBSTRETCHBLT
                let rop = rd_u32(rec, 6).unwrap_or(0);
                let words = rec.len() / 2;
                if words == 14 {
                    let (h, w, y, x) = (p(6), p(7), p(8), p(9));
                    self.pat_blt(x, y, w, h, rop);
                } else {
                    let (sh, sw, ys, xs) = (p(2), p(3), p(4), p(5));
                    let (dh, dw, yd, xd) = (p(6), p(7), p(8), p(9));
                    if let Some(dib) = rec.get(26..) {
                        self.wmf_dib(dib, rop, (xs, ys, sw, sh), (xd, yd, dw, dh));
                    }
                }
            }
            0x0940 => {
                // DIBBITBLT
                let rop = rd_u32(rec, 6).unwrap_or(0);
                let words = rec.len() / 2;
                if words == 12 {
                    let (h, w, y, x) = (p(4), p(5), p(6), p(7));
                    self.pat_blt(x, y, w, h, rop);
                } else {
                    let (ys, xs, h, w, yd, xd) = (p(2), p(3), p(4), p(5), p(6), p(7));
                    if let Some(dib) = rec.get(22..) {
                        self.wmf_dib(dib, rop, (xs, ys, w, h), (xd, yd, w, h));
                    }
                }
            }
            0x0104 => self.dc.rop2 = pu(0) as u32,
            0x0220 => {
                // OFFSETCLIPRGN: y, x
                let v = self.total().vec(p(1), p(0));
                self.offset_clip(v);
            }
            0x012A | 0x0429 => {
                // INVERTREGION (region) / FRAMEREGION (region, brush, height, width)
                let Some(Obj::Region(rects)) = self.wmf_objs.get(pu(0) as usize).cloned().flatten() else {
                    return true;
                };
                let t = self.total();
                let out: Vec<[i32; 4]> = rects
                    .iter()
                    .map(|r| {
                        let (x0, y0) = t.apply(r[0], r[1]);
                        let (x1, y1) = t.apply(r[2], r[3]);
                        self.snap_rect(x0, y0, x1, y1)
                    })
                    .collect();
                if func == 0x012A {
                    self.invert_rects(&out);
                } else if let Some(Obj::Brush(b)) = self.wmf_objs.get(pu(1) as usize).cloned().flatten() {
                    let fh = t.vec(0.0, p(2));
                    let fw = t.vec(p(3), 0.0);
                    self.frame_rects(&out, fw.0.hypot(fw.1), fh.0.hypot(fh.1), &b);
                }
            }
            _ => {}
        }
        true
    }

    fn wmf_dib(&mut self, dib: &[u8], rop: u32, src: (f64, f64, f64, f64), dst: (f64, f64, f64, f64)) {
        let Some(img) = packed_dib(dib) else {
            self.pat_blt(dst.0, dst.1, dst.2, dst.3, rop);
            return;
        };
        let (xs, ys, sw, sh) = (src.0 as i64, src.1 as i64, src.2 as i64, src.3 as i64);
        let ys = if dib_bottom_up(dib) { img.height() as i64 - ys - sh } else { ys };
        let img = if (rop >> 16) & 0xFF == 0x33 { invert_image(img) } else { img };
        self.draw_image(&img, (xs, ys, sw, sh), dst, rop_blend(rop));
    }
}

fn invert(t: &Aff) -> Aff {
    let det = t.det();
    if det.abs() < 1e-300 {
        return Aff::ID;
    }
    let a = t.d / det;
    let b = -t.b / det;
    let c = -t.c / det;
    let d = t.a / det;
    Aff { a, b, c, d, e: -(a * t.e + c * t.f), f: -(b * t.e + d * t.f) }
}

fn read_xform(rec: &[u8], o: usize) -> Option<Aff> {
    let v: Vec<f64> = (0..6).map(|i| rd_f32(rec, o + i * 4).map(|f| f as f64)).collect::<Option<_>>()?;
    let a = Aff { a: v[0], b: v[1], c: v[2], d: v[3], e: v[4], f: v[5] };
    a.finite().then_some(a)
}

fn make_brush(style: u32, color: Rgb, hatch: u32) -> Brush {
    match style {
        0 => Brush::Solid(color),
        1 => Brush::Null,
        2 => Brush::Hatch(color, hatch),
        _ => Brush::Solid(color),
    }
}

fn hatch_pixmap(style: u32, c: Rgb, bk: Option<Rgb>) -> Option<sk::Pixmap> {
    let mut pm = sk::Pixmap::new(8, 8)?;
    let px = pm.pixels_mut();
    for y in 0..8usize {
        for x in 0..8usize {
            let on = match style {
                0 => y == 4,
                1 => x == 4,
                2 => x == y,
                3 => x + y == 7,
                4 => x == 4 || y == 4,
                _ => x == y || x + y == 7,
            };
            let col = if on { Some(c) } else { bk };
            if let Some(c) = col {
                px[y * 8 + x] = sk::ColorU8::from_rgba(c.0, c.1, c.2, 255).premultiply();
            }
        }
    }
    Some(pm)
}

fn rop_blend(rop: u32) -> sk::BlendMode {
    match (rop >> 16) & 0xFF {
        0x88 => sk::BlendMode::Multiply,
        0xEE => sk::BlendMode::Lighten,
        0x66 => sk::BlendMode::Difference,
        _ => sk::BlendMode::SourceOver,
    }
}

/// Colour and blend mode a pen or brush colour is drawn with under a ROP2
/// mode (exact for black/white, approximate otherwise); None: draw nothing.
fn rop2_paint(rop2: u32, c: Rgb) -> Option<(Rgb, sk::BlendMode)> {
    use sk::BlendMode as B;
    let inv = Rgb(255 - c.0, 255 - c.1, 255 - c.2);
    Some(match rop2 {
        1 => (BLACK, B::SourceOver),       // R2_BLACK
        3 => (inv, B::Multiply),           // R2_MASKNOTPEN
        4 => (inv, B::SourceOver),         // R2_NOTCOPYPEN
        6 => (WHITE, B::Difference),       // R2_NOT
        7 => (c, B::Difference),           // R2_XORPEN
        9 => (c, B::Multiply),             // R2_MASKPEN
        10 => (inv, B::Difference),        // R2_NOTXORPEN
        11 => return None,                 // R2_NOP
        12 => (inv, B::Lighten),           // R2_MERGENOTPEN
        15 => (c, B::Lighten),             // R2_MERGEPEN
        16 => (WHITE, B::SourceOver),      // R2_WHITE
        _ => (c, B::SourceOver),           // R2_COPYPEN and the rest
    })
}

/// The full ROP3 code of a ROP3 index, for the PATBLT-style ones.
fn rop3_code(idx: u32) -> u32 {
    match idx {
        0x00 => 0x0000_0042,
        0xFF => 0x00FF_0062,
        0xF0 => 0x00F0_0021,
        0x55 => 0x0055_0009,
        0x5A => 0x005A_0049,
        _ => 0,
    }
}

/// A source rectangle of `src` as a pixmap for one ROP3 pass of a masked
/// blit: pixels where the mask bit equals `fg` (all when there is no mask),
/// the rest transparent. The mask's 1 bits are its light pixels.
fn masked_rop_pixmap(
    src: &image::RgbaImage,
    r: (i64, i64, i64, i64),
    mask: Option<&image::RgbaImage>,
    morg: (i64, i64),
    fg: bool,
    rop: u32,
) -> Option<sk::Pixmap> {
    let (sx, sy, w, h) = r;
    if mask.is_none() && !fg {
        return None;
    }
    let (w, h) = (w.clamp(1, MAX_OUT_PX as i64 * 4), h.clamp(1, MAX_OUT_PX as i64 * 4));
    if (w as u64) * (h as u64) > MAX_DIB_PIXELS {
        return None;
    }
    let mut pm = sk::Pixmap::new(w as u32, h as u32)?;
    let (iw, ih) = (src.width() as i64, src.height() as i64);
    let px = pm.pixels_mut();
    for y in 0..h {
        for x in 0..w {
            let bit = match mask {
                None => true,
                Some(m) => {
                    let (mx, my) = (morg.0 + x, morg.1 + y);
                    if mx < 0 || my < 0 || mx >= m.width() as i64 || my >= m.height() as i64 {
                        false
                    } else {
                        let q = m.get_pixel(mx as u32, my as u32).0;
                        q[0] as u32 + q[1] as u32 + q[2] as u32 > 384
                    }
                }
            };
            if bit != fg {
                continue;
            }
            let (ix, iy) = (sx + x, sy + y);
            let s = if ix >= 0 && iy >= 0 && ix < iw && iy < ih {
                src.get_pixel(ix as u32, iy as u32).0
            } else {
                [255, 255, 255, 255]
            };
            let c = match rop {
                0x00 => [0, 0, 0, 255],
                0xFF | 0x55 => [255, 255, 255, 255],
                0x33 => [255 - s[0], 255 - s[1], 255 - s[2], s[3]],
                _ => s,
            };
            px[(y * w + x) as usize] = sk::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
        }
    }
    Some(pm)
}

/// A rectangle of an image as a premultiplied pixmap.
fn rgba_pixmap(img: &image::RgbaImage, r: (u32, u32, u32, u32)) -> Option<sk::Pixmap> {
    let (sx, sy, sw, sh) = r;
    if sx.checked_add(sw)? > img.width() || sy.checked_add(sh)? > img.height() {
        return None;
    }
    let mut pm = sk::Pixmap::new(sw, sh)?;
    let out = pm.pixels_mut();
    for row in 0..sh {
        for col in 0..sw {
            let p = img.get_pixel(sx + col, sy + row).0;
            out[(row * sw + col) as usize] = sk::ColorU8::from_rgba(p[0], p[1], p[2], p[3]).premultiply();
        }
    }
    Some(pm)
}

/// A mask moved by whole pixels; uncovered pixels become 0.
fn shift_mask(m: &sk::Mask, dx: i32, dy: i32) -> sk::Mask {
    let mut out = m.clone();
    let (w, h) = (m.width() as i64, m.height() as i64);
    let src = m.data();
    let dst = out.data_mut();
    dst.fill(0);
    for y in 0..h {
        let sy = y - dy as i64;
        if sy < 0 || sy >= h {
            continue;
        }
        let x0 = (dx as i64).clamp(0, w);
        let x1 = (w + dx as i64).clamp(0, w);
        if x0 >= x1 {
            continue;
        }
        let (d0, s0) = ((y * w + x0) as usize, (sy * w + x0 - dx as i64) as usize);
        let n = (x1 - x0) as usize;
        dst[d0..d0 + n].copy_from_slice(&src[s0..s0 + n]);
    }
    out
}

fn invert_image(mut img: image::RgbaImage) -> image::RgbaImage {
    for p in img.pixels_mut() {
        p.0[0] = 255 - p.0[0];
        p.0[1] = 255 - p.0[1];
        p.0[2] = 255 - p.0[2];
    }
    img
}

fn rect_mask(w: u32, h: u32, r: [i32; 4]) -> Option<sk::Mask> {
    let mut m = sk::Mask::new(w, h)?;
    paint_mask_rect(&mut m, r, 255);
    Some(m)
}

fn paint_mask_rect(m: &mut sk::Mask, r: [i32; 4], v: u8) {
    let (w, h) = (m.width() as i32, m.height() as i32);
    let x0 = r[0].clamp(0, w) as usize;
    let x1 = r[2].clamp(0, w) as usize;
    let y0 = r[1].clamp(0, h) as usize;
    let y1 = r[3].clamp(0, h) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = w as usize;
    let data = m.data_mut();
    for y in y0..y1 {
        data[y * stride + x0..y * stride + x1].fill(v);
    }
}

fn mask_op(a: &mut sk::Mask, b: &sk::Mask, f: impl Fn(u8, u8) -> u8) {
    for (x, y) in a.data_mut().iter_mut().zip(b.data().iter()) {
        *x = f(*x, *y);
    }
}

// ---------------------------------------------------------------------------
// Fonts and text decoding

fn read_logfontw(rec: &[u8], o: usize) -> Option<LogFont> {
    let height = rd_i32(rec, o)? as f64;
    let width = rd_i32(rec, o + 4).unwrap_or(0) as f64;
    let esc = rd_i32(rec, o + 8).unwrap_or(0) as f64;
    let weight = rd_i32(rec, o + 16).unwrap_or(400);
    let italic = rd_u8(rec, o + 20).unwrap_or(0) != 0;
    let underline = rd_u8(rec, o + 21).unwrap_or(0) != 0;
    let strike = rd_u8(rec, o + 22).unwrap_or(0) != 0;
    let charset = rd_u8(rec, o + 23).unwrap_or(1);
    let units: Vec<u16> = (0..32).map_while(|i| rd_u16(rec, o + 28 + i * 2)).take_while(|&c| c != 0).collect();
    let face = String::from_utf16_lossy(&units);
    Some(LogFont {
        height: height.clamp(-1.0e6, 1.0e6),
        width: width.abs().min(1.0e6),
        escapement: esc,
        weight,
        italic,
        underline,
        strike,
        charset,
        face,
    })
}

fn read_logfont16(rec: &[u8], o: usize) -> LogFont {
    let g = |i: usize| rd_i16(rec, o + i * 2).unwrap_or(0) as f64;
    let b = |i: usize| rd_u8(rec, o + 10 + i).unwrap_or(0);
    let name: Vec<u8> = rec.get(o + 18..).unwrap_or(&[]).iter().take(32).copied().take_while(|&c| c != 0).collect();
    let charset = b(3);
    let face = if name.is_ascii() {
        String::from_utf8_lossy(&name).into_owned()
    } else {
        encoding_rs::EUC_KR.decode_without_bom_handling(&name).0.into_owned()
    };
    LogFont {
        height: g(0),
        width: g(1).abs(),
        escapement: g(2),
        weight: g(4) as i32,
        italic: b(0) != 0,
        underline: b(1) != 0,
        strike: b(2) != 0,
        charset,
        face,
    }
}

fn encoding_for(charset: u8, face: &str) -> &'static encoding_rs::Encoding {
    use encoding_rs::*;
    match charset {
        0 => WINDOWS_1252,
        128 => SHIFT_JIS,
        129 | 130 => EUC_KR,
        134 => GBK,
        136 => BIG5,
        161 => WINDOWS_1253,
        162 => WINDOWS_1254,
        163 => WINDOWS_1258,
        177 => WINDOWS_1255,
        178 => WINDOWS_1256,
        186 => WINDOWS_1257,
        204 => WINDOWS_1251,
        222 => WINDOWS_874,
        238 => WINDOWS_1250,
        2 => WINDOWS_1252,
        _ => {
            if face.is_ascii() && charset != 1 {
                WINDOWS_1252
            } else {
                EUC_KR
            }
        }
    }
}

/// Decodes ANSI text into code points; DBCS pairs become one character
/// whose dx is the sum of both bytes' dx.
fn decode_ansi(
    bytes: &[u8],
    enc: &'static encoding_rs::Encoding,
    dx: Option<&[f64]>,
) -> (Vec<u32>, Option<Vec<f64>>) {
    let dbcs = enc == encoding_rs::EUC_KR || enc == encoding_rs::GBK || enc == encoding_rs::BIG5;
    let sjis = enc == encoding_rs::SHIFT_JIS;
    let mut codes = Vec::with_capacity(bytes.len());
    let mut out_dx = dx.map(|_| Vec::with_capacity(bytes.len()));
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let lead = (dbcs && b >= 0x81 && b != 0xFF) || (sjis && ((0x81..=0x9F).contains(&b) || (0xE0..=0xFC).contains(&b)));
        let n = if lead && i + 1 < bytes.len() { 2 } else { 1 };
        let seg = &bytes[i..i + n];
        let s = if seg.is_ascii() {
            (seg[0] as char).to_string()
        } else {
            enc.decode_without_bom_handling(seg).0.into_owned()
        };
        let c = s.chars().next().unwrap_or('?');
        codes.push(c as u32);
        if let (Some(v), Some(d)) = (out_dx.as_mut(), dx) {
            let sum: f64 = (i..i + n).map(|k| d.get(k).copied().unwrap_or(0.0)).sum();
            v.push(sum);
        }
        i += n;
    }
    (codes, out_dx)
}

fn utf16_codes(units: &[u32]) -> Vec<u32> {
    utf16_with_dx(units, None).0
}

fn utf16_with_dx(units: &[u32], dx: Option<&[f64]>) -> (Vec<u32>, Option<Vec<f64>>) {
    let mut codes = Vec::with_capacity(units.len());
    let mut out_dx = dx.map(|_| Vec::with_capacity(units.len()));
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        let (c, n) = if (0xD800..0xDC00).contains(&u) && i + 1 < units.len() && (0xDC00..0xE000).contains(&units[i + 1]) {
            (0x10000 + ((u - 0xD800) << 10) + (units[i + 1] - 0xDC00), 2)
        } else {
            (u, 1)
        };
        codes.push(c);
        if let (Some(v), Some(d)) = (out_dx.as_mut(), dx) {
            v.push((i..i + n).map(|k| d.get(k).copied().unwrap_or(0.0)).sum());
        }
        i += n;
    }
    (codes, out_dx)
}

struct GlyphSink<'a> {
    pb: &'a mut sk::PathBuilder,
    m: Aff,
}

impl ttf_parser::OutlineBuilder for GlyphSink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = spt(self.m.apply(x as f64, y as f64));
        self.pb.move_to(p.x, p.y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = spt(self.m.apply(x as f64, y as f64));
        self.pb.line_to(p.x, p.y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let a = spt(self.m.apply(x1 as f64, y1 as f64));
        let p = spt(self.m.apply(x as f64, y as f64));
        self.pb.quad_to(a.x, a.y, p.x, p.y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let a = spt(self.m.apply(x1 as f64, y1 as f64));
        let b = spt(self.m.apply(x2 as f64, y2 as f64));
        let p = spt(self.m.apply(x as f64, y as f64));
        self.pb.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

fn lookup_glyph(faces: &[(ttf_parser::Face, bool)], code: u32) -> Option<(usize, ttf_parser::GlyphId)> {
    let ch = char::from_u32(code)?;
    for (i, (f, _)) in faces.iter().enumerate() {
        if let Some(g) = f.glyph_index(ch)
            && g.0 != 0
        {
            return Some((i, g));
        }
        // Symbol fonts map their glyphs at U+F000..U+F0FF.
        if i == 0
            && code < 0x100
            && let Some(g) = char::from_u32(0xF000 + code).and_then(|c| f.glyph_index(c))
            && g.0 != 0
        {
            return Some((0, g));
        }
    }
    None
}

#[derive(Clone)]
struct FontFile {
    data: Arc<Vec<u8>>,
    index: u32,
    /// The file itself is a bold face.
    bold: bool,
}

fn font_dirs() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    let win = std::env::var_os("WINDIR")
        .or_else(|| std::env::var_os("SystemRoot"))
        .unwrap_or_else(|| "C:\\Windows".into());
    v.push(std::path::PathBuf::from(win).join("Fonts"));
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        v.push(std::path::PathBuf::from(local).join("Microsoft").join("Windows").join("Fonts"));
    }
    v
}

type FileCache = HashMap<String, Option<Arc<Vec<u8>>>>;
type FontCache = HashMap<(String, bool), Vec<FontFile>>;

fn load_font_file(name: &str) -> Option<Arc<Vec<u8>>> {
    static FILES: OnceLock<Mutex<FileCache>> = OnceLock::new();
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.contains("..") {
        return None;
    }
    let cache = FILES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(c) = cache.lock()
        && let Some(v) = c.get(name)
    {
        return v.clone();
    }
    let data = font_dirs().into_iter().find_map(|d| {
        let p = d.join(name);
        let meta = std::fs::metadata(&p).ok()?;
        if meta.len() > 64 * 1024 * 1024 {
            return None;
        }
        std::fs::read(p).ok()
    });
    let v = data.map(Arc::new);
    if let Ok(mut c) = cache.lock() {
        c.insert(name.to_string(), v.clone());
    }
    v
}

fn font_file_names(face: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match face {
        "맑은 고딕" | "malgun gothic" => ("malgun.ttf", Some("malgunbd.ttf")),
        "맑은 고딕 semilight" | "malgun gothic semilight" => ("malgunsl.ttf", Some("malgunbd.ttf")),
        "굴림" | "gulim" | "굴림체" | "gulimche" | "돋움" | "dotum" | "돋움체" | "dotumche" => ("gulim.ttc", None),
        "바탕" | "batang" | "바탕체" | "batangche" | "궁서" | "gungsuh" | "궁서체" | "gungsuhche" => {
            ("batang.ttc", None)
        }
        "arial" => ("arial.ttf", Some("arialbd.ttf")),
        "arial black" => ("ariblk.ttf", None),
        "arial narrow" => ("arialn.ttf", Some("arialnb.ttf")),
        "calibri" => ("calibri.ttf", Some("calibrib.ttf")),
        "calibri light" => ("calibril.ttf", Some("calibrib.ttf")),
        "cambria" | "cambria math" => ("cambria.ttc", Some("cambriab.ttf")),
        "times new roman" | "times" => ("times.ttf", Some("timesbd.ttf")),
        "tahoma" => ("tahoma.ttf", Some("tahomabd.ttf")),
        "verdana" => ("verdana.ttf", Some("verdanab.ttf")),
        "segoe ui" => ("segoeui.ttf", Some("segoeuib.ttf")),
        "segoe ui light" => ("segoeuil.ttf", Some("segoeuib.ttf")),
        "segoe ui semibold" => ("seguisb.ttf", Some("segoeuib.ttf")),
        "courier new" | "courier" => ("cour.ttf", Some("courbd.ttf")),
        "consolas" => ("consola.ttf", Some("consolab.ttf")),
        "georgia" => ("georgia.ttf", Some("georgiab.ttf")),
        "trebuchet ms" => ("trebuc.ttf", Some("trebucbd.ttf")),
        "ms sans serif" | "microsoft sans serif" | "ms shell dlg" | "ms shell dlg 2" | "system" => {
            ("micross.ttf", None)
        }
        "symbol" => ("symbol.ttf", None),
        "wingdings" => ("wingding.ttf", None),
        "webdings" => ("webdings.ttf", None),
        _ => return None,
    })
}

/// The face index inside a font collection whose family/full name is `face`.
fn collection_index(data: &[u8], face: &str) -> u32 {
    let n = ttf_parser::fonts_in_collection(data).unwrap_or(1).min(64);
    if n <= 1 || face.is_empty() {
        return 0;
    }
    for i in 0..n {
        if let Ok(f) = ttf_parser::Face::parse(data, i) {
            let hit = f.names().into_iter().any(|nm| {
                (nm.name_id == ttf_parser::name_id::FAMILY || nm.name_id == ttf_parser::name_id::FULL_NAME)
                    && nm.to_string().is_some_and(|s| s.to_lowercase() == face)
            });
            if hit {
                return i;
            }
        }
    }
    0
}

/// The fonts to try for `face`: the face's own file, then 맑은 고딕, then 굴림.
fn resolve_fonts(face: &str, bold: bool) -> Vec<FontFile> {
    static CACHE: OnceLock<Mutex<FontCache>> = OnceLock::new();
    let key = face.trim().trim_start_matches('@').to_lowercase();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(c) = cache.lock()
        && let Some(v) = c.get(&(key.clone(), bold))
    {
        return v.clone();
    }
    let mut out: Vec<FontFile> = Vec::new();
    let mut push = |name: &str, is_bold: bool, face_name: &str| {
        if let Some(data) = load_font_file(name) {
            let index = collection_index(&data, face_name);
            if !out.iter().any(|f| Arc::ptr_eq(&f.data, &data) && f.index == index) {
                out.push(FontFile { data, index, bold: is_bold });
            }
        }
    };
    match font_file_names(&key) {
        Some((reg, bd)) => match (bold, bd) {
            (true, Some(b)) if load_font_file(b).is_some() => push(b, true, &key),
            _ => push(reg, false, &key),
        },
        None => {
            let guess = format!("{}.ttf", key.replace(' ', ""));
            if guess.len() > 4 && guess.is_ascii() {
                push(&guess, false, &key);
            }
        }
    }
    if bold && load_font_file("malgunbd.ttf").is_some() {
        push("malgunbd.ttf", true, "");
    } else {
        push("malgun.ttf", false, "");
    }
    push("gulim.ttc", false, "");
    if let Ok(mut c) = cache.lock() {
        c.insert((key, bold), out.clone());
    }
    out
}

// ---------------------------------------------------------------------------
// DIBs

fn dib_bottom_up(bmi: &[u8]) -> bool {
    match rd_u32(bmi, 0) {
        Some(12) => true,
        _ => rd_i32(bmi, 8).unwrap_or(1) > 0,
    }
}

/// Size of the BITMAPINFO (header + masks + color table) of a packed DIB.
fn dib_info_size(d: &[u8]) -> Option<usize> {
    let hs = rd_u32(d, 0)? as usize;
    if hs == 12 {
        let bpp = rd_u16(d, 10)?;
        let colors = if bpp <= 8 { 1usize << bpp } else { 0 };
        return Some(12 + colors * 3);
    }
    if !(16..=1024).contains(&hs) {
        return None;
    }
    let bpp = rd_u16(d, 14)?;
    let comp = rd_u32(d, 16).unwrap_or(0);
    let used = rd_u32(d, 32).unwrap_or(0) as usize;
    let colors = if used > 0 { used.min(4096) } else if bpp <= 8 { 1usize << bpp } else { 0 };
    let masks = if hs == 40 && comp == 3 {
        12
    } else if hs == 40 && comp == 6 {
        16
    } else {
        0
    };
    Some(hs + masks + colors * 4)
}

fn packed_dib(d: &[u8]) -> Option<image::RgbaImage> {
    let n = dib_info_size(d)?.min(d.len());
    decode_dib(&d[..n], &d[n..])
}

fn decode_dib(bmi: &[u8], bits: &[u8]) -> Option<image::RgbaImage> {
    let hs = rd_u32(bmi, 0)?;
    let (w, h, bpp, comp) = if hs == 12 {
        (rd_u16(bmi, 4)? as i64, rd_u16(bmi, 6)? as i16 as i64, rd_u16(bmi, 10)?, 0)
    } else {
        (rd_i32(bmi, 4)? as i64, rd_i32(bmi, 8)? as i64, rd_u16(bmi, 14)?, rd_u32(bmi, 16)?)
    };
    let ah = h.abs();
    if w <= 0 || ah == 0 || (w as u64) * (ah as u64) > MAX_DIB_PIXELS {
        return None;
    }
    if comp == 4 || comp == 5 {
        let img = image::load_from_memory(bits).ok()?;
        if (img.width() as u64) * (img.height() as u64) > MAX_DIB_PIXELS {
            return None;
        }
        return Some(img.to_rgba8());
    }
    if bpp == 32 && comp == 0 {
        // BGRA rows; alpha honored only when some pixel uses it.
        let stride = (w as usize) * 4;
        if bits.len() < stride * ah as usize {
            return None;
        }
        let mut img = image::RgbaImage::new(w as u32, ah as u32);
        let any_alpha = bits[..stride * ah as usize].as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        for row in 0..ah as usize {
            let src_row = if h > 0 { ah as usize - 1 - row } else { row };
            let s = &bits[src_row * stride..src_row * stride + stride];
            for x in 0..w as usize {
                let p = &s[x * 4..x * 4 + 4];
                let a = if any_alpha { p[3] } else { 255 };
                img.put_pixel(x as u32, row as u32, image::Rgba([p[2], p[1], p[0], a]));
            }
        }
        return Some(img);
    }
    if comp == 0 || comp == 3 {
        // Uncompressed: the bits must actually be there.
        let stride = ((w as u64) * (bpp.max(1) as u64)).div_ceil(32) * 4;
        if (bits.len() as u64) < stride * (ah as u64) {
            return None;
        }
    }
    let mut file = Vec::with_capacity(14 + bmi.len() + bits.len());
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&((14 + bmi.len() + bits.len()) as u32).to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&((14 + bmi.len()) as u32).to_le_bytes());
    file.extend_from_slice(bmi);
    file.extend_from_slice(bits);
    image::load_from_memory_with_format(&file, image::ImageFormat::Bmp)
        .ok()
        .map(|i| i.to_rgba8())
}

fn wmf_region_rects(d: &[u8]) -> Vec<[f64; 4]> {
    // nextInChain, objectType, objectCount(4), regionSize, scanCount, maxScan, bbox(8), scans
    let scan_count = rd_u16(d, 10).unwrap_or(0) as usize;
    let mut rects = Vec::new();
    let mut off = 22usize;
    for _ in 0..scan_count.min(10_000) {
        let Some(count) = rd_u16(d, off) else { break };
        let (Some(top), Some(bottom)) = (rd_i16(d, off + 2), rd_i16(d, off + 4)) else { break };
        let pairs = (count as usize) / 2;
        for k in 0..pairs {
            let (Some(l), Some(r)) = (rd_i16(d, off + 6 + k * 4), rd_i16(d, off + 8 + k * 4)) else { break };
            rects.push([l as f64, top as f64, r as f64, bottom as f64]);
        }
        off += 6 + pairs * 4 + 2;
        if rects.len() > 100_000 {
            break;
        }
    }
    if rects.is_empty()
        && let (Some(l), Some(t), Some(r), Some(b)) = (rd_i16(d, 14), rd_i16(d, 16), rd_i16(d, 18), rd_i16(d, 20))
        && r > l
        && b > t
    {
        rects.push([l as f64, t as f64, r as f64, b as f64]);
    }
    rects
}

// ---------------------------------------------------------------------------
// EMF+ ([MS-EMFPLUS]: GDI+ records carried in EMR_COMMENT)

const EMFPLUS_SIG: u32 = 0x2B46_4D45; // "EMF+"
const MAX_PLUS_OBJECT: usize = 64 * 1024 * 1024;
const MAX_PLUS_POINTS: usize = 1_000_000;
const MAX_REGION_NODES: usize = 256;
const MAX_TEXT_UNITS: usize = 100_000;

struct PlusHeader {
    dual: bool,
    video: bool,
    dpi: (f64, f64),
}

/// The EMF+ header record of an EMF (in one of its first comments).
fn emfplus_header(data: &[u8]) -> Option<PlusHeader> {
    let mut off = rd_u32(data, 4)? as usize;
    for _ in 0..8 {
        let ty = rd_u32(data, off)?;
        let size = rd_u32(data, off + 4)? as usize;
        if size < 8 || size > data.len() - off || ty == 14 {
            return None;
        }
        if ty == 70 && rd_u32(data, off + 12) == Some(EMFPLUS_SIG) {
            let p = off + 16;
            if rd_u16(data, p)? != 0x4001 {
                return None;
            }
            let flags = rd_u16(data, p + 2)?;
            let eflags = rd_u32(data, p + 16).unwrap_or(1);
            let dpi = |o: usize| {
                let v = rd_u32(data, o).unwrap_or(96) as f64;
                if (1.0..=100_000.0).contains(&v) { v } else { 96.0 }
            };
            return Some(PlusHeader { dual: flags & 1 != 0, video: eflags & 1 != 0, dpi: (dpi(p + 20), dpi(p + 24)) });
        }
        off += size;
    }
    None
}

/// RGBA from an EMF+ ARGB value.
fn argb(v: u32) -> [u8; 4] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8]
}

fn rgba_f(c: [u8; 4]) -> [f64; 4] {
    [c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0, c[3] as f64 / 255.0]
}

fn sk_color(c: [u8; 4]) -> sk::Color {
    sk::Color::from_rgba8(c[0], c[1], c[2], c[3])
}

fn rd_f(d: &[u8], o: usize) -> Option<f64> {
    let v = rd_f32(d, o)? as f64;
    Some(if v.is_finite() { v.clamp(-COORD_LIMIT, COORD_LIMIT) } else { 0.0 })
}

/// An EmfPlusIntegerN (7 or 15 bits, signed) of a relative point.
fn rd_int7_15(d: &[u8], o: usize) -> Option<(f64, usize)> {
    let b = rd_u8(d, o)?;
    if b & 0x80 == 0 {
        Some((((b << 1) as i8 >> 1) as f64, o + 1))
    } else {
        let raw = (((b & 0x7F) as u16) << 8) | rd_u8(d, o + 1)? as u16;
        Some((((raw << 1) as i16 >> 1) as f64, o + 2))
    }
}

/// `n` points at `o`: PointF, int16 Point (`compressed`) or relative
/// PointR (`relative`). Returns the points and the offset after them.
fn rd_points(d: &[u8], mut o: usize, n: usize, compressed: bool, relative: bool) -> Option<(Vec<(f64, f64)>, usize)> {
    if n > MAX_PLUS_POINTS || n > d.len() {
        return None;
    }
    let mut v = Vec::with_capacity(n);
    if relative {
        let (mut x, mut y) = (0.0, 0.0);
        for _ in 0..n {
            let (dx, o1) = rd_int7_15(d, o)?;
            let (dy, o2) = rd_int7_15(d, o1)?;
            x += dx;
            y += dy;
            v.push((x, y));
            o = o2;
        }
    } else if compressed {
        for _ in 0..n {
            v.push((rd_i16(d, o)? as f64, rd_i16(d, o + 2)? as f64));
            o += 4;
        }
    } else {
        for _ in 0..n {
            v.push((rd_f(d, o)?, rd_f(d, o + 4)?));
            o += 8;
        }
    }
    Some((v, o))
}

/// A rectangle (x, y, w, h): RectF, or int16 Rect when `compressed`.
fn rd_prect(d: &[u8], o: usize, compressed: bool) -> Option<[f64; 4]> {
    if compressed {
        Some([rd_i16(d, o)? as f64, rd_i16(d, o + 2)? as f64, rd_i16(d, o + 4)? as f64, rd_i16(d, o + 6)? as f64])
    } else {
        Some([rd_f(d, o)?, rd_f(d, o + 4)?, rd_f(d, o + 8)?, rd_f(d, o + 12)?])
    }
}

fn rd_prects(d: &[u8], o: usize, n: usize, compressed: bool) -> Vec<[f64; 4]> {
    let step = if compressed { 8 } else { 16 };
    let n = n.min(d.len().saturating_sub(o) / step);
    (0..n).filter_map(|i| rd_prect(d, o + i * step, compressed)).collect()
}

#[derive(Clone)]
struct PPath {
    pts: Vec<(f64, f64)>,
    types: Vec<u8>,
}

impl PPath {
    /// The path in world coordinates.
    fn to_sk(&self) -> Option<sk::Path> {
        let n = self.pts.len().min(self.types.len());
        let mut pb = sk::PathBuilder::new();
        let mut i = 0;
        while i < n {
            let p = spt(self.pts[i]);
            let mut last = i;
            match self.types[i] & 0x07 {
                0 => pb.move_to(p.x, p.y),
                3 if i + 2 < n => {
                    let (b, c) = (spt(self.pts[i + 1]), spt(self.pts[i + 2]));
                    pb.cubic_to(p.x, p.y, b.x, b.y, c.x, c.y);
                    last = i + 2;
                }
                _ => pb.line_to(p.x, p.y),
            }
            if self.types[last] & 0x80 != 0 {
                pb.close();
            }
            i = last + 1;
        }
        pb.finish()
    }

    /// First point and direction, last point and direction (for caps).
    fn ends(&self) -> Option<Ends> {
        ends_of(&self.pts)
    }
}

/// Start point, unit direction into the line at the start, end point,
/// unit direction out of the line at the end.
type Ends = ((f64, f64), (f64, f64), (f64, f64), (f64, f64));

fn ends_of(pts: &[(f64, f64)]) -> Option<Ends> {
    let first = *pts.first()?;
    let last = *pts.last()?;
    let dir = |a: (f64, f64), b: (f64, f64)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = dx.hypot(dy);
        (l > 1e-12).then(|| (dx / l, dy / l))
    };
    let d0 = pts.iter().find_map(|&q| dir(first, q))?;
    let d1 = pts.iter().rev().find_map(|&q| dir(q, last))?;
    Some((first, d0, last, d1))
}

fn rd_path(d: &[u8], o: usize) -> Option<PPath> {
    let n = rd_u32(d, o + 4)? as usize;
    let flags = rd_u32(d, o + 8)?;
    let (pts, q) = rd_points(d, o + 12, n, flags & 0x4000 != 0, flags & 0x0800 != 0)?;
    let mut types = Vec::with_capacity(n);
    if flags & 0x1000 != 0 {
        // Run-length encoded point types.
        let mut k = q;
        while types.len() < n {
            let run = (rd_u8(d, k)? & 0x3F) as usize;
            let ty = rd_u8(d, k + 1)?;
            types.extend(std::iter::repeat_n(ty, run.min(n - types.len())));
            k += 2;
        }
    } else {
        types.extend_from_slice(slice(d, q, n)?);
    }
    Some(PPath { pts, types })
}

#[derive(Clone)]
struct PathGrad {
    center: (f64, f64),
    center_color: [u8; 4],
    surround: Vec<[u8; 4]>,
    boundary: Vec<(f64, f64)>,
    xform: Aff,
}

#[derive(Clone)]
enum PBrush {
    Solid([u8; 4]),
    Hatch(u32, [u8; 4], [u8; 4]),
    Linear { rect: [f64; 4], stops: Vec<(f64, [u8; 4])>, xform: Aff, wrap: u32 },
    PathGrad(Box<PathGrad>),
    Texture { img: Rc<PImage>, xform: Aff, wrap: u32 },
}

impl PBrush {
    /// One representative colour (for strokes and text with a path
    /// gradient brush).
    fn main_color(&self) -> [u8; 4] {
        match self {
            PBrush::Solid(c) | PBrush::Hatch(_, c, _) => *c,
            PBrush::Linear { stops, .. } => stops.first().map(|s| s.1).unwrap_or([0, 0, 0, 255]),
            PBrush::PathGrad(g) => g.surround.first().copied().unwrap_or(g.center_color),
            PBrush::Texture { .. } => [128, 128, 128, 255],
        }
    }
}

fn rd_brush(d: &[u8], o: usize) -> Option<PBrush> {
    let ty = rd_u32(d, o + 4)?;
    let b = o + 8;
    match ty {
        0 => Some(PBrush::Solid(argb(rd_u32(d, b)?))),
        1 => Some(PBrush::Hatch(rd_u32(d, b)?, argb(rd_u32(d, b + 4)?), argb(rd_u32(d, b + 8)?))),
        2 => {
            let flags = rd_u32(d, b)?;
            let wrap = rd_u32(d, b + 4)?;
            let mut q = b + 8;
            let mut xform = Aff::ID;
            if flags & 0x02 != 0 {
                xform = read_xform(d, q).unwrap_or(Aff::ID);
                q += 24;
            }
            let img = rd_image(d, q)?;
            Some(PBrush::Texture { img: Rc::new(img), xform, wrap })
        }
        3 => {
            let flags = rd_u32(d, b)?;
            let center_color = argb(rd_u32(d, b + 8)?);
            let center = (rd_f(d, b + 12)?, rd_f(d, b + 16)?);
            let ns = (rd_u32(d, b + 20)? as usize).min(d.len() / 4);
            let surround: Vec<[u8; 4]> = (0..ns).filter_map(|i| rd_u32(d, b + 24 + i * 4).map(argb)).collect();
            let mut q = b + 24 + ns * 4;
            let boundary = if flags & 0x01 != 0 {
                let size = rd_u32(d, q)? as usize;
                let path = rd_path(d, q + 4)?;
                q = q.checked_add(4 + size)?;
                path.pts
            } else {
                let n = rd_u32(d, q)? as usize;
                let (pts, q2) = rd_points(d, q + 4, n, false, false)?;
                q = q2;
                pts
            };
            let xform = if flags & 0x02 != 0 { read_xform(d, q).unwrap_or(Aff::ID) } else { Aff::ID };
            Some(PBrush::PathGrad(Box::new(PathGrad { center, center_color, surround, boundary, xform })))
        }
        4 => {
            let flags = rd_u32(d, b)?;
            let wrap = rd_u32(d, b + 4)?;
            let rect = [rd_f(d, b + 8)?, rd_f(d, b + 12)?, rd_f(d, b + 16)?, rd_f(d, b + 20)?];
            let (c0, c1) = (argb(rd_u32(d, b + 24)?), argb(rd_u32(d, b + 28)?));
            let mut q = b + 40;
            let mut xform = Aff::ID;
            if flags & 0x02 != 0 {
                xform = read_xform(d, q).unwrap_or(Aff::ID);
                q += 24;
            }
            let lerp = |f: f64| -> [u8; 4] {
                let f = f.clamp(0.0, 1.0);
                std::array::from_fn(|k| (c0[k] as f64 + (c1[k] as f64 - c0[k] as f64) * f).round() as u8)
            };
            let mut stops = vec![(0.0, c0), (1.0, c1)];
            if flags & 0x04 != 0 {
                let n = (rd_u32(d, q)? as usize).min(256);
                let v: Vec<(f64, [u8; 4])> = (0..n)
                    .filter_map(|i| Some((rd_f(d, q + 4 + i * 4)?, argb(rd_u32(d, q + 4 + n * 4 + i * 4)?))))
                    .collect();
                if v.len() >= 2 {
                    stops = v;
                }
            } else if flags & 0x08 != 0 {
                let n = (rd_u32(d, q)? as usize).min(256);
                let v: Vec<(f64, [u8; 4])> = (0..n)
                    .filter_map(|i| Some((rd_f(d, q + 4 + i * 4)?, lerp(rd_f(d, q + 4 + n * 4 + i * 4)?))))
                    .collect();
                if v.len() >= 2 {
                    stops = v;
                }
            }
            Some(PBrush::Linear { rect, stops, xform, wrap })
        }
        _ => None,
    }
}

#[derive(Clone)]
struct PPen {
    width: f64,
    unit: u32,
    xform: Aff,
    start_cap: i32,
    end_cap: i32,
    join: u32,
    miter: f64,
    style: i32,
    dash: Vec<f64>,
    dash_offset: f64,
    brush: PBrush,
}

fn rd_pen(d: &[u8], o: usize) -> Option<PPen> {
    let flags = rd_u32(d, o + 8)?;
    let unit = rd_u32(d, o + 12)?;
    let width = rd_f(d, o + 16)?.abs();
    let mut q = o + 20;
    let mut pen = PPen {
        width,
        unit,
        xform: Aff::ID,
        start_cap: 0,
        end_cap: 0,
        join: 0,
        miter: 10.0,
        style: 0,
        dash: Vec::new(),
        dash_offset: 0.0,
        brush: PBrush::Solid([0, 0, 0, 255]),
    };
    if flags & 0x01 != 0 {
        pen.xform = read_xform(d, q).unwrap_or(Aff::ID);
        q += 24;
    }
    if flags & 0x02 != 0 {
        pen.start_cap = rd_i32(d, q)?;
        q += 4;
    }
    if flags & 0x04 != 0 {
        pen.end_cap = rd_i32(d, q)?;
        q += 4;
    }
    if flags & 0x08 != 0 {
        pen.join = rd_u32(d, q)?;
        q += 4;
    }
    if flags & 0x10 != 0 {
        pen.miter = rd_f(d, q)?.clamp(1.0, 100.0);
        q += 4;
    }
    if flags & 0x20 != 0 {
        pen.style = rd_i32(d, q)?;
        q += 4;
    }
    if flags & 0x40 != 0 {
        q += 4; // dashed line cap
    }
    if flags & 0x80 != 0 {
        pen.dash_offset = rd_f(d, q)?;
        q += 4;
    }
    if flags & 0x100 != 0 {
        let n = (rd_u32(d, q)? as usize).min(64);
        pen.dash = (0..n).filter_map(|i| rd_f(d, q + 4 + i * 4)).map(|v| v.abs()).collect();
        q += 4 + n * 4;
    }
    if flags & 0x200 != 0 {
        q += 4; // alignment
    }
    if flags & 0x400 != 0 {
        let n = (rd_u32(d, q)? as usize).min(d.len());
        q += 4 + n * 4;
    }
    for bit in [0x800, 0x1000] {
        if flags & bit != 0 {
            let n = rd_u32(d, q)? as usize;
            q = q.checked_add(4 + n)?;
        }
    }
    if let Some(b) = rd_brush(d, q) {
        pen.brush = b;
    }
    Some(pen)
}

/// An EmfPlusImage: decoded pixels and the natural size (in pixels) that
/// source rectangles refer to.
struct PImage {
    pm: sk::Pixmap,
    size: (f64, f64),
}

fn rd_image(d: &[u8], o: usize) -> Option<PImage> {
    match rd_u32(d, o + 4)? {
        1 => {
            let img = rd_plus_bitmap(d, o + 8)?;
            let (w, h) = img.dimensions();
            Some(PImage { pm: rgba_pixmap(&img, (0, 0, w, h))?, size: (w as f64, h as f64) })
        }
        2 => {
            let mtype = rd_u32(d, o + 8)?;
            let size = rd_u32(d, o + 12)? as usize;
            let data = slice(d, o + 16, size).or_else(|| d.get(o + 16..))?;
            let (img, nat) = match mtype {
                3..=5 => {
                    let frame = rd_rect(data, 24)?;
                    let nat = ((frame[2] - frame[0]) * 96.0 / 2540.0, (frame[3] - frame[1]) * 96.0 / 2540.0);
                    (render_emf(data, 1024)?, nat)
                }
                2 => {
                    let img = render_wmf(data, None, 1024)?;
                    let inch = rd_u16(data, 14).filter(|&v| v > 0).unwrap_or(1440) as f64;
                    let w = (rd_i16(data, 10)? as f64 - rd_i16(data, 6)? as f64).abs() * 96.0 / inch;
                    let h = (rd_i16(data, 12)? as f64 - rd_i16(data, 8)? as f64).abs() * 96.0 / inch;
                    (img, (w, h))
                }
                _ => {
                    let img = render_wmf(data, None, 1024)?;
                    let nat = (img.width() as f64, img.height() as f64);
                    (img, nat)
                }
            };
            let (w, h) = img.dimensions();
            let nat = if nat.0 > 0.0 && nat.1 > 0.0 && nat.0.is_finite() && nat.1.is_finite() {
                nat
            } else {
                (w as f64, h as f64)
            };
            Some(PImage { pm: rgba_pixmap(&img, (0, 0, w, h))?, size: nat })
        }
        _ => None,
    }
}

/// EmfPlusBitmap: raw pixels in a GDI+ pixel format, or a compressed
/// image (PNG, JPEG, GIF, BMP, TIFF…).
fn rd_plus_bitmap(d: &[u8], o: usize) -> Option<image::RgbaImage> {
    let w = rd_i32(d, o)?;
    let h = rd_i32(d, o + 4)?;
    let stride = rd_i32(d, o + 8)?;
    let fmt = rd_u32(d, o + 12)?;
    let data = d.get(o + 20..)?;
    if rd_u32(d, o + 16)? == 1 {
        let img = image::load_from_memory(data).ok()?;
        if (img.width() as u64) * (img.height() as u64) > MAX_DIB_PIXELS {
            return None;
        }
        return Some(img.to_rgba8());
    }
    if w <= 0 || h <= 0 || (w as u64) * (h as u64) > MAX_DIB_PIXELS {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    // Bits per pixel from the format index (the layout below relies on it).
    let bpp = match fmt & 0xFF {
        1 => 1,
        2 => 4,
        3 => 8,
        4..=7 => 16,
        8 => 24,
        9..=11 => 32,
        12 => 48,
        13 | 14 => 64,
        _ => return None,
    };
    let mut q = 0usize;
    let mut palette: Vec<[u8; 4]> = Vec::new();
    if (1..=3).contains(&(fmt & 0xFF)) {
        let n = (rd_u32(data, 4)? as usize).min(256);
        palette = (0..n).filter_map(|i| rd_u32(data, 8 + i * 4).map(argb)).collect();
        q = 8 + n * 4;
    }
    let row_bytes = (w * bpp).div_ceil(8);
    let st = (stride.unsigned_abs() as usize).max(row_bytes);
    let px = data.get(q..)?;
    if px.len() < st.checked_mul(h - 1)?.checked_add(row_bytes)? {
        return None;
    }
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    for y in 0..h {
        let src_row = if stride < 0 { h - 1 - y } else { y };
        let row = &px[src_row * st..src_row * st + row_bytes];
        for x in 0..w {
            let u16a = |i: usize| u16::from_le_bytes([row[i], row[i + 1]]);
            let c: [u8; 4] = match fmt & 0xFF {
                1..=3 => {
                    let idx = match bpp {
                        1 => (row[x / 8] >> (7 - x % 8)) & 1,
                        4 => (row[x / 2] >> if x % 2 == 0 { 4 } else { 0 }) & 0xF,
                        _ => row[x],
                    } as usize;
                    palette.get(idx).copied().unwrap_or(if idx == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] })
                }
                4 => {
                    let v = (u16a(x * 2) >> 8) as u8;
                    [v, v, v, 255]
                }
                5 | 7 => {
                    let v = u16a(x * 2);
                    let e = |s: u16| (((v >> s) & 31) as u8) << 3 | (((v >> s) & 31) as u8) >> 2;
                    let a = if fmt & 0xFF == 7 && v & 0x8000 == 0 { 0 } else { 255 };
                    [e(10), e(5), e(0), a]
                }
                6 => {
                    let v = u16a(x * 2);
                    let r = ((v >> 11) & 31) as u8;
                    let g = ((v >> 5) & 63) as u8;
                    let b = (v & 31) as u8;
                    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255]
                }
                8 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                9 => [row[x * 4 + 2], row[x * 4 + 1], row[x * 4], 255],
                10 => [row[x * 4 + 2], row[x * 4 + 1], row[x * 4], row[x * 4 + 3]],
                11 => {
                    let a = row[x * 4 + 3];
                    let un = |v: u8| if a == 0 { 0 } else { ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
                    [un(row[x * 4 + 2]), un(row[x * 4 + 1]), un(row[x * 4]), a]
                }
                12 => [row[x * 6 + 5], row[x * 6 + 3], row[x * 6 + 1], 255],
                13 | 14 => {
                    let a = row[x * 8 + 7];
                    let c = [row[x * 8 + 5], row[x * 8 + 3], row[x * 8 + 1]];
                    if fmt & 0xFF == 14 && a > 0 {
                        let un = |v: u8| ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                        [un(c[0]), un(c[1]), un(c[2]), a]
                    } else {
                        [c[0], c[1], c[2], a]
                    }
                }
                _ => return None,
            };
            img.put_pixel(x as u32, y as u32, image::Rgba(c));
        }
    }
    Some(img)
}

#[derive(Clone)]
struct PFont {
    em: f64,
    unit: u32,
    style: u32,
    face: String,
}

fn rd_font(d: &[u8], o: usize) -> Option<PFont> {
    let em = rd_f(d, o + 4)?.abs();
    let unit = rd_u32(d, o + 8)?;
    let style = rd_u32(d, o + 12)?;
    let n = (rd_u32(d, o + 20)? as usize).min(64);
    let units: Vec<u16> = (0..n).map_while(|i| rd_u16(d, o + 24 + i * 2)).take_while(|&c| c != 0).collect();
    Some(PFont { em, unit, style, face: String::from_utf16_lossy(&units) })
}

#[derive(Clone, Copy)]
struct PFormat {
    flags: u32,
    align: u32,
    line_align: u32,
    leading: f64,
    trailing: f64,
    tracking: f64,
}

impl PFormat {
    /// StringFormat.GenericDefault.
    const DEFAULT: PFormat =
        PFormat { flags: 0, align: 0, line_align: 0, leading: 1.0 / 6.0, trailing: 1.0 / 6.0, tracking: 1.0 };
}

fn rd_format(d: &[u8], o: usize) -> Option<PFormat> {
    let m = |v: f64| if (0.0..=10.0).contains(&v) { v } else { 0.0 };
    Some(PFormat {
        flags: rd_u32(d, o + 4)?,
        align: rd_u32(d, o + 12)?,
        line_align: rd_u32(d, o + 16)?,
        leading: m(rd_f(d, o + 36).unwrap_or(0.0)),
        trailing: m(rd_f(d, o + 40).unwrap_or(0.0)),
        tracking: rd_f(d, o + 44).filter(|v| (0.5..=2.0).contains(v)).unwrap_or(1.0),
    })
}

enum RNode {
    Op(u32, Box<RNode>, Box<RNode>),
    Rect([f64; 4]),
    Path(PPath),
    Empty,
    Infinite,
}

fn rd_region_node(d: &[u8], o: usize, depth: usize, count: &mut usize) -> Option<(RNode, usize)> {
    *count += 1;
    if depth > 16 || *count > MAX_REGION_NODES {
        return None;
    }
    let ty = rd_u32(d, o)?;
    Some(match ty {
        1..=5 => {
            let (l, q) = rd_region_node(d, o + 4, depth + 1, count)?;
            let (r, q) = rd_region_node(d, q, depth + 1, count)?;
            (RNode::Op(ty, Box::new(l), Box::new(r)), q)
        }
        0x1000_0000 => (RNode::Rect(rd_prect(d, o + 4, false)?), o + 20),
        0x1000_0001 => {
            let size = rd_u32(d, o + 4)? as usize;
            (RNode::Path(rd_path(d, o + 8)?), o.checked_add(8 + size)?)
        }
        0x1000_0002 => (RNode::Empty, o + 4),
        0x1000_0003 => (RNode::Infinite, o + 4),
        _ => return None,
    })
}

#[derive(Clone)]
enum PObj {
    Brush(Rc<PBrush>),
    Pen(Rc<PPen>),
    Path(Rc<PPath>),
    Region(Rc<RNode>),
    Image(Rc<PImage>),
    Font(Rc<PFont>),
    Format(PFormat),
    Other,
}

fn rd_object(ty: u16, d: &[u8]) -> Option<PObj> {
    Some(match ty {
        1 => PObj::Brush(Rc::new(rd_brush(d, 0)?)),
        2 => PObj::Pen(Rc::new(rd_pen(d, 0)?)),
        3 => PObj::Path(Rc::new(rd_path(d, 0)?)),
        4 => {
            let mut count = 0;
            PObj::Region(Rc::new(rd_region_node(d, 8, 0, &mut count)?.0))
        }
        5 => PObj::Image(Rc::new(rd_image(d, 0)?)),
        6 => PObj::Font(Rc::new(rd_font(d, 0)?)),
        7 => PObj::Format(rd_format(d, 0)?),
        _ => PObj::Other,
    })
}

/// Cardinal spline through `pts` as cubic Bézier points
/// (p0, c, c, p1, c, c, p2 …), GDI+ style (control = tension / 3).
fn cardinal_beziers(pts: &[(f64, f64)], tension: f64, closed: bool) -> Vec<(f64, f64)> {
    let n = pts.len();
    if n < 2 {
        return pts.to_vec();
    }
    let k = if tension.is_finite() { tension.clamp(-4.0, 4.0) / 3.0 } else { 0.5 / 3.0 };
    let get = |i: isize| -> (f64, f64) {
        if closed { pts[i.rem_euclid(n as isize) as usize] } else { pts[i.clamp(0, n as isize - 1) as usize] }
    };
    let segs = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(segs * 3 + 1);
    out.push(pts[0]);
    for i in 0..segs as isize {
        let (p0, p1, p2, p3) = (get(i - 1), get(i), get(i + 1), get(i + 2));
        out.push((p1.0 + (p2.0 - p0.0) * k, p1.1 + (p2.1 - p0.1) * k));
        out.push((p2.0 - (p3.0 - p1.0) * k, p2.1 - (p3.1 - p1.1) * k));
        out.push(p2);
    }
    out
}

fn bezier_path(v: &[(f64, f64)], close: bool) -> Option<sk::Path> {
    let first = spt(*v.first()?);
    let mut pb = sk::PathBuilder::new();
    pb.move_to(first.x, first.y);
    for c in v[1..].as_chunks::<3>().0 {
        let (a, b, e) = (spt(c[0]), spt(c[1]), spt(c[2]));
        pb.cubic_to(a.x, a.y, b.x, b.y, e.x, e.y);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

fn world_poly(pts: &[(f64, f64)], close: bool) -> Option<sk::Path> {
    let v: Vec<sk::Point> = pts.iter().map(|&p| spt(p)).collect();
    poly_path(&v, close)
}

/// A world-space path mapped to output pixels, coordinates clamped (the
/// rasterizer is only ever given bounded output-space geometry).
fn out_path(path: &sk::Path, t: &Aff) -> Option<sk::Path> {
    let m = |p: sk::Point| spt(t.apply(p.x as f64, p.y as f64));
    let mut pb = sk::PathBuilder::new();
    for seg in path.segments() {
        match seg {
            sk::PathSegment::MoveTo(p) => {
                let q = m(p);
                pb.move_to(q.x, q.y);
            }
            sk::PathSegment::LineTo(p) => {
                let q = m(p);
                pb.line_to(q.x, q.y);
            }
            sk::PathSegment::QuadTo(a, p) => {
                let (a, q) = (m(a), m(p));
                pb.quad_to(a.x, a.y, q.x, q.y);
            }
            sk::PathSegment::CubicTo(a, b, p) => {
                let (a, b, q) = (m(a), m(b), m(p));
                pb.cubic_to(a.x, a.y, b.x, b.y, q.x, q.y);
            }
            sk::PathSegment::Close => pb.close(),
        }
    }
    pb.finish()
}

/// Appends an elliptical arc (parametric angles, radians, y down) as
/// cubic Béziers; the first point is joined with a line (or moved to).
fn push_arc(pb: &mut sk::PathBuilder, c: (f64, f64), r: (f64, f64), t0: f64, sweep: f64, move_first: bool) {
    let n = ((sweep.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize).clamp(1, 8);
    let step = sweep / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |a: f64| (c.0 + r.0 * a.cos(), c.1 + r.1 * a.sin());
    let p0 = spt(at(t0));
    if move_first {
        pb.move_to(p0.x, p0.y);
    } else {
        pb.line_to(p0.x, p0.y);
    }
    for i in 0..n {
        let (a, b) = (t0 + step * i as f64, t0 + step * (i + 1) as f64);
        let c1 = spt((c.0 + r.0 * (a.cos() - k * a.sin()), c.1 + r.1 * (a.sin() + k * a.cos())));
        let c2 = spt((c.0 + r.0 * (b.cos() + k * b.sin()), c.1 + r.1 * (b.sin() - k * b.cos())));
        let e = spt(at(b));
        pb.cubic_to(c1.x, c1.y, c2.x, c2.y, e.x, e.y);
    }
}

/// Parametric start and sweep of a GDI+ arc (angles in degrees, clockwise,
/// measured on the ellipse itself).
fn ellipse_sweep(r: (f64, f64), start: f64, sweep: f64) -> (f64, f64) {
    let par = |deg: f64| {
        let a = deg.to_radians();
        (r.0 * a.sin()).atan2(r.1 * a.cos())
    };
    let t0 = par(start);
    if sweep.abs() >= 360.0 {
        return (t0, std::f64::consts::TAU.copysign(sweep));
    }
    let mut d = par(start + sweep) - t0;
    if sweep > 0.0 {
        while d <= 0.0 {
            d += std::f64::consts::TAU;
        }
    } else if sweep < 0.0 {
        while d >= 0.0 {
            d -= std::f64::consts::TAU;
        }
    } else {
        d = 0.0;
    }
    (t0, d)
}

/// kind: 0 ellipse, 1 arc, 2 pie. `r` is (x, y, w, h) in world units.
fn ellipse_path(r: [f64; 4], kind: u8, start: f64, sweep: f64) -> Option<sk::Path> {
    if !(start.is_finite() && sweep.is_finite()) {
        return None;
    }
    let c = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    let rad = ((r[2] / 2.0).abs(), (r[3] / 2.0).abs());
    let mut pb = sk::PathBuilder::new();
    match kind {
        0 => {
            push_arc(&mut pb, c, rad, 0.0, std::f64::consts::TAU, true);
            pb.close();
        }
        1 => {
            let (t0, sw) = ellipse_sweep(rad, start, sweep);
            push_arc(&mut pb, c, rad, t0, sw, true);
        }
        _ => {
            let (t0, sw) = ellipse_sweep(rad, start, sweep);
            let cp = spt(c);
            pb.move_to(cp.x, cp.y);
            push_arc(&mut pb, c, rad, t0, sw, false);
            pb.close();
        }
    }
    pb.finish()
}

fn hatch_on(style: u32, x: usize, y: usize) -> bool {
    const BAYER: [[u8; 8]; 8] = [
        [0, 32, 8, 40, 2, 34, 10, 42],
        [48, 16, 56, 24, 50, 18, 58, 26],
        [12, 44, 4, 36, 14, 46, 6, 38],
        [60, 28, 52, 20, 62, 30, 54, 22],
        [3, 35, 11, 43, 1, 33, 9, 41],
        [51, 19, 59, 27, 49, 17, 57, 25],
        [15, 47, 7, 39, 13, 45, 5, 37],
        [63, 31, 55, 23, 61, 29, 53, 21],
    ];
    const PERCENT: [u32; 12] = [5, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90];
    let (dn, up) = ((x + 8 - y) % 8, (x + y) % 8);
    match style {
        0 => y == 0,
        1 => x == 0,
        2 => dn == 0,
        3 => up == 7,
        4 => x == 0 || y == 0,
        5 => dn == 0 || up == 7,
        6..=17 => (BAYER[y][x] as u32) < PERCENT[(style - 6) as usize] * 64 / 100,
        18 => dn.is_multiple_of(4),
        19 => up % 4 == 3,
        20 => dn % 4 < 2,
        21 => up % 4 >= 2,
        22 => dn < 3,
        23 => up >= 5,
        24 => x.is_multiple_of(4),
        25 => y.is_multiple_of(4),
        26 => x.is_multiple_of(2),
        27 => y.is_multiple_of(2),
        28 => x % 4 < 2,
        29 => y % 4 < 2,
        30 => dn == 0 && y < 4 || dn == 4 && y >= 4,
        31 => up == 7 && y < 4 || up == 3 && y >= 4,
        32 => y == 0 && x < 4 || y == 4 && x >= 4,
        33 => x == 0 && y < 4 || x == 4 && y >= 4,
        43 => x == 0 && y.is_multiple_of(2) || y == 0 && x.is_multiple_of(2),
        48 => x.is_multiple_of(4) || y.is_multiple_of(4),
        49 => (x / 2 + y / 2).is_multiple_of(2),
        50 => (x / 4 + y / 4).is_multiple_of(2),
        _ => (x + y).is_multiple_of(2),
    }
}

#[derive(Clone)]
struct PState {
    world: Aff,
    unit: u32,
    scale: f64,
    base: Aff,
    clip: Clip,
}

struct Plus {
    video: bool,
    dpi: (f64, f64),
    objs: HashMap<u8, PObj>,
    /// A continued object being assembled: id, type, total size, bytes.
    cont: Option<(u8, u16, usize, Vec<u8>)>,
    world: Aff,
    unit: u32,
    scale: f64,
    /// The enclosing containers' transform, applied after world and page.
    base: Aff,
    stack: Vec<(u32, PState)>,
    /// GDI records are played (after EmfPlusGetDC).
    gdi: bool,
}

impl Plus {
    fn new(h: &PlusHeader) -> Plus {
        Plus {
            video: h.video,
            dpi: h.dpi,
            objs: HashMap::new(),
            cont: None,
            world: Aff::ID,
            unit: 1,
            scale: 1.0,
            base: Aff::ID,
            stack: Vec::new(),
            gdi: false,
        }
    }

    /// Device pixels per `unit` (x, y).
    fn unit_px(&self, unit: u32) -> (f64, f64) {
        let (dx, dy) = self.dpi;
        match unit {
            1 if !self.video => (dx / 100.0, dy / 100.0),
            3 => (dx / 72.0, dy / 72.0),
            4 => (dx, dy),
            5 => (dx / 300.0, dy / 300.0),
            6 => (dx / 25.4, dy / 25.4),
            _ => (1.0, 1.0),
        }
    }

    fn page(&self) -> Aff {
        let (sx, sy) = self.unit_px(self.unit);
        Aff { a: sx * self.scale, b: 0.0, c: 0.0, d: sy * self.scale, e: 0.0, f: 0.0 }
    }

    /// A length in `unit` as world units (world transform not undone).
    fn world_len(&self, v: f64, unit: u32) -> f64 {
        if unit == 0 {
            return v;
        }
        let per = self.unit_px(self.unit).0 * self.scale;
        if per.abs() > 1e-12 && per.is_finite() { v * self.unit_px(unit).0 / per } else { v }
    }

    fn brush(&self, flags: u16, v: u32) -> Option<Rc<PBrush>> {
        if flags & 0x8000 != 0 {
            return Some(Rc::new(PBrush::Solid(argb(v))));
        }
        match self.objs.get(&(v as u8)) {
            Some(PObj::Brush(b)) => Some(b.clone()),
            _ => None,
        }
    }

    fn pen(&self, id: u32) -> Option<Rc<PPen>> {
        match self.objs.get(&(id as u8)) {
            Some(PObj::Pen(p)) => Some(p.clone()),
            _ => None,
        }
    }

    fn state(&self, clip: &Clip) -> PState {
        PState { world: self.world, unit: self.unit, scale: self.scale, base: self.base, clip: clip.clone() }
    }

    fn set_world(&mut self, w: Aff) {
        self.world = if w.finite() { w } else { Aff::ID };
    }

    /// Multiplies the world transform: `append` applies `m` after it.
    fn mul_world(&mut self, m: Aff, append: bool) {
        let w = if append { self.world.then(&m) } else { m.then(&self.world) };
        self.set_world(w);
    }
}

impl Renderer {
    fn plus_total(&self, p: &Plus) -> Aff {
        let t = p.world.then(&p.page()).then(&p.base).then(&self.dev_to_out);
        if t.finite() { t } else { Aff::ID }
    }

    /// One EMR_COMMENT holding EMF+ records.
    fn plus_comment(&mut self, rec: &[u8]) {
        let Some(mut p) = self.plus.take() else { return };
        p.gdi = false;
        let size = (rd_u32(rec, 8).unwrap_or(0) as usize).min(rec.len().saturating_sub(12));
        let end = 12 + size;
        let mut off = 16usize;
        while off + 12 <= end {
            let (Some(ty), Some(flags), Some(sz), Some(dsz)) =
                (rd_u16(rec, off), rd_u16(rec, off + 2), rd_u32(rec, off + 4), rd_u32(rec, off + 8))
            else {
                break;
            };
            let sz = sz as usize;
            if sz < 12 || sz > end - off {
                break;
            }
            let dlen = (dsz as usize).min(sz - 12);
            let data = &rec[off + 12..off + 12 + dlen];
            // A continued object ends with its last chunk; anything else
            // first completes a pending one.
            if (ty != 0x4008 || (flags & 0xFF) as u8 != p.cont.as_ref().map_or(0, |c| c.0))
                && let Some((id, oty, _, buf)) = p.cont.take()
                && let Some(o) = rd_object(oty, &buf)
            {
                p.objs.insert(id, o);
            }
            self.plus_record(&mut p, ty, flags, data);
            off += sz;
        }
        self.plus = Some(p);
    }

    fn plus_record(&mut self, p: &mut Plus, ty: u16, flags: u16, d: &[u8]) {
        let u32a = |o: usize| rd_u32(d, o).unwrap_or(0);
        let small = flags & 0x4000 != 0;
        let rel = flags & 0x0800 != 0;
        let id = flags & 0xFF;
        match ty {
            0x4004 => p.gdi = true,
            0x4008 => self.plus_object(p, flags, d),
            0x4009 => {
                // Clear: the colour over the white page, within the clip.
                let c = argb(u32a(0));
                let a = c[3] as u32;
                let over = |v: u8| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
                let b = PBrush::Solid([over(c[0]), over(c[1]), over(c[2]), 255]);
                if let Some(path) = self.canvas_path() {
                    self.plus_fill(&path, &b, true, &Aff::ID, None);
                }
            }
            0x400A | 0x400B => {
                // FillRects (brush, count, rects) / DrawRects (count, rects)
                let fill = ty == 0x400A;
                let (n, o) = if fill { (u32a(4), 8) } else { (u32a(0), 4) };
                let rects = rd_prects(d, o, n as usize, small);
                let mut pb = sk::PathBuilder::new();
                for r in &rects {
                    let q = [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0] + r[2], r[1] + r[3]), (r[0], r[1] + r[3])];
                    let q = q.map(spt);
                    pb.move_to(q[0].x, q[0].y);
                    for v in &q[1..] {
                        pb.line_to(v.x, v.y);
                    }
                    pb.close();
                }
                if fill {
                    self.plus_fill_shape(p, flags, u32a(0), pb.finish(), true);
                } else {
                    self.plus_draw_shape(p, id, pb.finish(), None);
                }
            }
            0x400C => {
                let Some((pts, _)) = rd_points(d, 8, u32a(4) as usize, small, rel) else { return };
                self.plus_fill_shape(p, flags, u32a(0), world_poly(&pts, true), false);
            }
            0x400D => {
                let Some((pts, _)) = rd_points(d, 4, u32a(0) as usize, small, rel) else { return };
                let closed = flags & 0x2000 != 0;
                let ends = if closed { None } else { ends_of(&pts) };
                self.plus_draw_shape(p, id, world_poly(&pts, closed), ends);
            }
            0x400E => {
                let Some(r) = rd_prect(d, 4, small) else { return };
                self.plus_fill_shape(p, flags, u32a(0), ellipse_path(r, 0, 0.0, 360.0), true);
            }
            0x400F => {
                let Some(r) = rd_prect(d, 0, small) else { return };
                self.plus_draw_shape(p, id, ellipse_path(r, 0, 0.0, 360.0), None);
            }
            0x4010 => {
                let (Some(a), Some(s), Some(r)) = (rd_f(d, 4), rd_f(d, 8), rd_prect(d, 12, small)) else { return };
                self.plus_fill_shape(p, flags, u32a(0), ellipse_path(r, 2, a, s), true);
            }
            0x4011 | 0x4012 => {
                let (Some(a), Some(s), Some(r)) = (rd_f(d, 0), rd_f(d, 4), rd_prect(d, 8, small)) else { return };
                let kind = if ty == 0x4011 { 2 } else { 1 };
                self.plus_draw_shape(p, id, ellipse_path(r, kind, a, s), None);
            }
            0x4013 => {
                // FillRegion
                let (Some(PObj::Region(rg)), Some(b)) = (p.objs.get(&(id as u8)).cloned(), p.brush(flags, u32a(0)))
                else {
                    return;
                };
                let t = self.plus_total(p);
                let Some(m) = self.region_mask(&rg, &t) else { return };
                if let Some(path) = self.canvas_path() {
                    self.plus_fill(&path, &b, true, &t, Some(&m));
                }
            }
            0x4014 => {
                let Some(PObj::Path(pp)) = p.objs.get(&(id as u8)).cloned() else { return };
                self.plus_fill_shape(p, flags, u32a(0), pp.to_sk(), false);
            }
            0x4015 => {
                let Some(PObj::Path(pp)) = p.objs.get(&(id as u8)).cloned() else { return };
                self.plus_draw_shape(p, u32a(0) as u16, pp.to_sk(), pp.ends());
            }
            0x4016 => {
                // FillClosedCurve: brush, tension, count, points
                let Some((pts, _)) = rd_points(d, 12, u32a(8) as usize, small, rel) else { return };
                let tension = rd_f(d, 4).unwrap_or(0.5);
                let path = bezier_path(&cardinal_beziers(&pts, tension, true), true);
                self.plus_fill_shape(p, flags, u32a(0), path, flags & 0x2000 != 0);
            }
            0x4017 => {
                let Some((pts, _)) = rd_points(d, 8, u32a(4) as usize, small, rel) else { return };
                let tension = rd_f(d, 0).unwrap_or(0.5);
                let path = bezier_path(&cardinal_beziers(&pts, tension, true), true);
                self.plus_draw_shape(p, id, path, None);
            }
            0x4018 => {
                // DrawCurve: tension, offset, segments, count, points
                let Some((pts, _)) = rd_points(d, 16, u32a(12) as usize, small, false) else { return };
                let tension = rd_f(d, 0).unwrap_or(0.5);
                let all = cardinal_beziers(&pts, tension, false);
                let segs = all.len().saturating_sub(1) / 3;
                let first = (u32a(4) as usize).min(segs);
                let last = first.saturating_add(u32a(8) as usize).min(segs);
                if last <= first {
                    return;
                }
                let part = &all[first * 3..=last * 3];
                let ends = ends_of(part);
                self.plus_draw_shape(p, id, bezier_path(part, false), ends);
            }
            0x4019 => {
                let Some((pts, _)) = rd_points(d, 4, u32a(0) as usize, small, rel) else { return };
                if pts.len() < 4 {
                    return;
                }
                let ends = ends_of(&pts);
                self.plus_draw_shape(p, id, bezier_path(&pts, false), ends);
            }
            0x401A | 0x401B => {
                // DrawImage(Points): attributes, src unit, src rect, dest
                let Some(PObj::Image(img)) = p.objs.get(&(id as u8)).cloned() else { return };
                let src_unit = u32a(4);
                let Some(src) = rd_prect(d, 8, false) else { return };
                let dst = if ty == 0x401A {
                    let Some(r) = rd_prect(d, 24, small) else { return };
                    [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0], r[1] + r[3])]
                } else {
                    let Some((pts, _)) = rd_points(d, 28, (u32a(24) as usize).min(3), small, rel) else { return };
                    let [a, b, c] = pts[..] else { return };
                    [a, b, c]
                };
                self.plus_image(p, &img, src, src_unit, dst);
            }
            0x401C => {
                // DrawString: brush, format, length, layout rect, string
                let Some(PObj::Font(font)) = p.objs.get(&(id as u8)).cloned() else { return };
                let Some(brush) = p.brush(flags, u32a(0)) else { return };
                let fmt = match p.objs.get(&(u32a(4) as u8)) {
                    Some(PObj::Format(f)) if u32a(4) != u32::MAX => *f,
                    _ => PFormat::DEFAULT,
                };
                let n = (u32a(8) as usize).min(MAX_TEXT_UNITS);
                let Some(rect) = rd_prect(d, 12, false) else { return };
                let units: Vec<u16> = (0..n).map_while(|i| rd_u16(d, 28 + i * 2)).collect();
                let text = String::from_utf16_lossy(&units);
                self.plus_string(p, &font, &brush, &fmt, rect, &text);
            }
            0x4036 => self.plus_driver_string(p, flags, d),
            0x4025 | 0x4028 => {
                // Save / BeginContainerNoParams: StackIndex
                let st = p.state(&self.dc.clip);
                if p.stack.len() < MAX_SAVE_DEPTH {
                    p.stack.push((u32a(0), st));
                }
                if ty == 0x4028 {
                    p.base = p.world.then(&p.page()).then(&p.base);
                    p.world = Aff::ID;
                    p.unit = 2;
                    p.scale = 1.0;
                }
            }
            0x4027 => {
                // BeginContainer: dest rect, src rect, stack index. The
                // container maps the source rectangle onto the destination
                // (in the current world space); inside it the world and
                // page transforms start afresh.
                let (Some(dr), Some(sr)) = (rd_prect(d, 0, false), rd_prect(d, 16, false)) else { return };
                let st = p.state(&self.dc.clip);
                if p.stack.len() < MAX_SAVE_DEPTH {
                    p.stack.push((u32a(32), st));
                }
                let (sx, sy) = if sr[2].abs() > 1e-12 && sr[3].abs() > 1e-12 {
                    (dr[2] / sr[2], dr[3] / sr[3])
                } else {
                    (1.0, 1.0)
                };
                let m = Aff { a: sx, b: 0.0, c: 0.0, d: sy, e: dr[0] - sr[0] * sx, f: dr[1] - sr[1] * sy };
                let base = m.then(&p.world).then(&p.page()).then(&p.base);
                p.base = if base.finite() { base } else { p.base };
                p.world = Aff::ID;
                p.unit = 2;
                p.scale = 1.0;
            }
            0x4026 | 0x4029 => {
                let key = u32a(0);
                if let Some(i) = p.stack.iter().rposition(|(k, _)| *k == key) {
                    let st = p.stack[i].1.clone();
                    p.stack.truncate(i);
                    p.world = st.world;
                    p.unit = st.unit;
                    p.scale = st.scale;
                    p.base = st.base;
                    self.dc.clip = st.clip;
                }
            }
            0x402A => {
                if let Some(m) = read_xform(d, 0) {
                    p.set_world(m);
                }
            }
            0x402B => p.world = Aff::ID,
            0x402C => {
                if let Some(m) = read_xform(d, 0) {
                    p.mul_world(m, flags & 0x2000 != 0);
                }
            }
            0x402D => {
                let (Some(dx), Some(dy)) = (rd_f(d, 0), rd_f(d, 4)) else { return };
                p.mul_world(Aff { e: dx, f: dy, ..Aff::ID }, flags & 0x2000 != 0);
            }
            0x402E => {
                let (Some(sx), Some(sy)) = (rd_f(d, 0), rd_f(d, 4)) else { return };
                p.mul_world(Aff { a: sx, d: sy, ..Aff::ID }, flags & 0x2000 != 0);
            }
            0x402F => {
                let Some(a) = rd_f(d, 0) else { return };
                let (s, c) = a.to_radians().sin_cos();
                p.mul_world(Aff { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }, flags & 0x2000 != 0);
            }
            0x4030 => {
                p.unit = id as u32;
                p.scale = rd_f(d, 0).filter(|v| *v != 0.0).unwrap_or(1.0);
            }
            0x4031 => self.dc.clip = Clip::All,
            0x4032 => {
                let Some(r) = rd_prect(d, 0, false) else { return };
                let t = self.plus_total(p);
                let reg = self.quad_region(&t, r);
                self.combine_clip(reg, plus_combine(flags));
            }
            0x4033 => {
                let Some(PObj::Path(pp)) = p.objs.get(&(id as u8)).cloned() else { return };
                let t = self.plus_total(p);
                let reg = self.path_region(pp.to_sk().and_then(|q| out_path(&q, &t)), false);
                self.combine_clip(reg, plus_combine(flags));
            }
            0x4034 => {
                let Some(PObj::Region(rg)) = p.objs.get(&(id as u8)).cloned() else { return };
                let t = self.plus_total(p);
                if let Some(m) = self.region_mask(&rg, &t) {
                    self.combine_clip(Clip::Mask(Rc::new(m)), plus_combine(flags));
                }
            }
            0x4035 => {
                let (Some(dx), Some(dy)) = (rd_f(d, 0), rd_f(d, 4)) else { return };
                let v = self.plus_total(p).vec(dx, dy);
                self.offset_clip(v);
            }
            _ => {}
        }
    }

    fn plus_object(&mut self, p: &mut Plus, flags: u16, d: &[u8]) {
        let id = (flags & 0xFF) as u8;
        let ty = (flags >> 8) & 0x7F;
        if flags & 0x8000 != 0 {
            let total = rd_u32(d, 0).unwrap_or(0) as usize;
            let chunk = d.get(4..).unwrap_or(&[]);
            match &mut p.cont {
                Some((cid, _, _, buf)) if *cid == id => {
                    if buf.len() + chunk.len() <= MAX_PLUS_OBJECT {
                        buf.extend_from_slice(chunk);
                    }
                }
                _ => {
                    let mut buf = Vec::with_capacity(total.min(MAX_PLUS_OBJECT));
                    buf.extend_from_slice(chunk);
                    p.cont = Some((id, ty, total, buf));
                }
            }
            return;
        }
        let obj = match p.cont.take() {
            Some((cid, cty, _, mut buf)) if cid == id => {
                if buf.len() + d.len() <= MAX_PLUS_OBJECT {
                    buf.extend_from_slice(d);
                }
                rd_object(cty, &buf)
            }
            _ => rd_object(ty, d),
        };
        p.objs.insert(id, obj.unwrap_or(PObj::Other));
    }

    /// The whole output (for region fills and Clear).
    fn canvas_path(&self) -> Option<sk::Path> {
        sk::Rect::from_xywh(0.0, 0.0, self.w as f32, self.h as f32).map(sk::PathBuilder::from_rect)
    }

    /// A world rectangle (x, y, w, h) as a clip region.
    fn quad_region(&self, t: &Aff, r: [f64; 4]) -> Clip {
        let q = [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0] + r[2], r[1] + r[3]), (r[0], r[1] + r[3])];
        if t.axis_aligned() {
            let (x0, y0) = t.apply(q[0].0, q[0].1);
            let (x1, y1) = t.apply(q[2].0, q[2].1);
            Clip::Rect(self.snap_rect(x0, y0, x1, y1))
        } else {
            self.path_region(poly_path(&q.map(|(x, y)| spt(t.apply(x, y))), true), false)
        }
    }

    /// An EMF+ region as a coverage mask in output space.
    fn region_mask(&self, n: &RNode, t: &Aff) -> Option<sk::Mask> {
        let mut m = sk::Mask::new(self.w, self.h)?;
        match n {
            RNode::Empty => {}
            RNode::Infinite => m.data_mut().fill(255),
            RNode::Rect(r) => {
                let q = [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0] + r[2], r[1] + r[3]), (r[0], r[1] + r[3])];
                if let Some(path) = world_poly(&q, true).and_then(|w| out_path(&w, t)) {
                    m.fill_path(&path, sk::FillRule::Winding, true, sk::Transform::identity());
                }
            }
            RNode::Path(pp) => {
                if let Some(path) = pp.to_sk().and_then(|w| out_path(&w, t)) {
                    m.fill_path(&path, sk::FillRule::EvenOdd, true, sk::Transform::identity());
                }
            }
            RNode::Op(op, a, b) => {
                let mut m = self.region_mask(a, t)?;
                let r = self.region_mask(b, t)?;
                let mul = |x: u8, y: u8| ((x as u32 * y as u32 + 127) / 255) as u8;
                match op {
                    1 => mask_op(&mut m, &r, mul),
                    2 => mask_op(&mut m, &r, |x, y| x.max(y)),
                    3 => mask_op(&mut m, &r, |x, y| x.abs_diff(y)),
                    4 => mask_op(&mut m, &r, |x, y| mul(x, 255 - y)),
                    _ => mask_op(&mut m, &r, |x, y| mul(y, 255 - x)),
                }
                return Some(m);
            }
        }
        Some(m)
    }

    fn plus_fill_shape(&mut self, p: &Plus, flags: u16, brush: u32, path: Option<sk::Path>, winding: bool) {
        let (Some(path), Some(b)) = (path, p.brush(flags, brush)) else { return };
        let t = self.plus_total(p);
        if let Some(path) = out_path(&path, &t) {
            self.plus_fill(&path, &b, winding, &t, None);
        }
    }

    fn plus_draw_shape(&mut self, p: &Plus, pen: u16, path: Option<sk::Path>, ends: Option<Ends>) {
        let (Some(path), Some(pen)) = (path, p.pen(pen as u32)) else { return };
        let t = self.plus_total(p);
        self.plus_stroke(p, &path, &pen, &t, ends);
    }

    /// Runs `op` with a paint for `brush` (whose own space is world space;
    /// `t` maps world to output) and the clip mask, limited by `extra`.
    fn plus_paint(
        &mut self,
        brush: &PBrush,
        t: &Aff,
        extra: Option<&sk::Mask>,
        op: &dyn Fn(&mut sk::Pixmap, &sk::Paint, Option<&sk::Mask>),
    ) {
        let clip = self.clip_mask();
        let combined;
        let mask = match (clip.as_deref(), extra) {
            (Some(c), Some(e)) => {
                let mut m = c.clone();
                mask_op(&mut m, e, |x, y| ((x as u32 * y as u32 + 127) / 255) as u8);
                combined = m;
                Some(&combined)
            }
            (c, e) => c.or(e),
        };
        let mut paint = sk::Paint::default();
        match brush {
            PBrush::Solid(_) | PBrush::PathGrad(_) => {
                paint.set_color(sk_color(brush.main_color()));
                op(&mut self.pix, &paint, mask);
            }
            PBrush::Hatch(style, fg, bg) => {
                // Hatches are 8 × 8 output pixels, aligned to the output.
                let Some(mut pm) = sk::Pixmap::new(8, 8) else { return };
                for (i, px) in pm.pixels_mut().iter_mut().enumerate() {
                    let c = if hatch_on(*style, i % 8, i / 8) { fg } else { bg };
                    *px = sk::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
                }
                paint.shader = sk::Pattern::new(
                    pm.as_ref(),
                    sk::SpreadMode::Repeat,
                    sk::FilterQuality::Nearest,
                    1.0,
                    sk::Transform::identity(),
                );
                op(&mut self.pix, &paint, mask);
            }
            PBrush::Linear { rect, stops, xform, wrap } => {
                let s = sk::Point::from_xy(rect[0] as f32, rect[1] as f32);
                let e = sk::Point::from_xy((rect[0] + rect[2]) as f32, rect[1] as f32);
                let st: Vec<sk::GradientStop> =
                    stops.iter().map(|(pos, c)| sk::GradientStop::new(pos.clamp(0.0, 1.0) as f32, sk_color(*c))).collect();
                let mode = match wrap {
                    0 => sk::SpreadMode::Repeat,
                    1..=3 => sk::SpreadMode::Reflect,
                    _ => sk::SpreadMode::Pad,
                };
                match sk::LinearGradient::new(s, e, st, mode, xform.then(t).to_sk()) {
                    Some(sh) => paint.shader = sh,
                    None => paint.set_color(sk_color(brush.main_color())),
                }
                op(&mut self.pix, &paint, mask);
            }
            PBrush::Texture { img, xform, wrap } => {
                let mode = if *wrap == 4 { sk::SpreadMode::Pad } else { sk::SpreadMode::Repeat };
                let ts = xform.then(t).to_sk();
                paint.shader = sk::Pattern::new(img.pm.as_ref(), mode, sk::FilterQuality::Bilinear, 1.0, ts);
                op(&mut self.pix, &paint, mask);
            }
        }
    }

    /// Fills an output-space path; `t` maps world (brush space) to output.
    fn plus_fill(&mut self, path: &sk::Path, brush: &PBrush, winding: bool, t: &Aff, extra: Option<&sk::Mask>) {
        let rule = if winding { sk::FillRule::Winding } else { sk::FillRule::EvenOdd };
        let ts = sk::Transform::identity();
        if let PBrush::PathGrad(g) = brush {
            // Triangles from the centre to each boundary edge, colours
            // interpolated like GDI+, limited to the filled path.
            let Some(mut m) = sk::Mask::new(self.w, self.h) else { return };
            m.fill_path(path, rule, true, ts);
            if let Some(e) = extra {
                mask_op(&mut m, e, |x, y| ((x as u32 * y as u32 + 127) / 255) as u8);
            }
            let g2 = g.xform.then(t);
            let n = g.boundary.len();
            if n < 2 {
                return;
            }
            let c = g2.apply(g.center.0, g.center.1);
            let cc = rgba_f(g.center_color);
            let col = |i: usize| rgba_f(g.surround.get(i).or(g.surround.last()).copied().unwrap_or(g.center_color));
            for i in 0..n.min(4096) {
                let j = (i + 1) % n;
                let (a, b) = (g.boundary[i], g.boundary[j]);
                let tri = [c, g2.apply(a.0, a.1), g2.apply(b.0, b.1)];
                self.fill_triangle_gradient(tri, [cc, col(i), col(j)], Some(&m));
            }
            return;
        }
        self.plus_paint(brush, t, extra, &|pix, paint, mask| {
            pix.fill_path(path, paint, rule, ts, mask);
        });
    }

    fn plus_stroke(&mut self, p: &Plus, path: &sk::Path, pen: &PPen, t: &Aff, ends: Option<Ends>) {
        let scale = t.det().abs().sqrt();
        if !(scale.is_finite() && scale > 1e-12) {
            return;
        }
        let w = p.world_len(pen.width, pen.unit) * pen.xform.det().abs().sqrt();
        // At least one output pixel wide.
        let w = if w.is_finite() { w.max(1.0 / scale).min(1.0e6) } else { 1.0 / scale };
        let wo = (w * scale).min(1.0e5);
        let Some(path) = out_path(path, t) else { return };
        let mut stroke = sk::Stroke {
            width: wo as f32,
            miter_limit: pen.miter as f32,
            line_cap: match pen.start_cap {
                1 => sk::LineCap::Square,
                2 => sk::LineCap::Round,
                _ => sk::LineCap::Butt,
            },
            line_join: match pen.join {
                1 => sk::LineJoin::Bevel,
                2 => sk::LineJoin::Round,
                3 => sk::LineJoin::MiterClip,
                _ => sk::LineJoin::Miter,
            },
            ..Default::default()
        };
        let pattern: Vec<f64> = match pen.style {
            1 => vec![3.0, 1.0],
            2 => vec![1.0, 1.0],
            3 => vec![3.0, 1.0, 1.0, 1.0],
            4 => vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            5 => pen.dash.clone(),
            _ => Vec::new(),
        };
        if pattern.len() >= 2 && pattern.iter().sum::<f64>() > 0.0 {
            let mut v: Vec<f32> = pattern.iter().map(|d| (d * wo).clamp(0.1, 1.0e5) as f32).collect();
            if v.len() % 2 == 1 {
                v.extend_from_within(..);
            }
            stroke.dash = sk::StrokeDash::new(v, (pen.dash_offset * wo).clamp(-1.0e5, 1.0e5) as f32);
        }
        let brush = pen.brush.clone();
        self.plus_paint(&brush, t, None, &|pix, paint, mask| {
            pix.stroke_path(&path, paint, &stroke, sk::Transform::identity(), mask);
        });
        // Anchor caps as filled shapes at the line ends.
        let Some((s, sd, e, ed)) = ends else { return };
        let mut pb = sk::PathBuilder::new();
        for (cap, at, dir) in [(pen.start_cap, s, (-sd.0, -sd.1)), (pen.end_cap, e, ed)] {
            let n = (-dir.1, dir.0);
            let q = |along: f64, across: f64| spt((at.0 + dir.0 * along + n.0 * across, at.1 + dir.1 * along + n.1 * across));
            let pts: Vec<sk::Point> = match cap {
                0x11 => vec![q(-w, -w), q(w, -w), q(w, w), q(-w, w)],
                0x13 => vec![q(0.0, -w), q(w, 0.0), q(0.0, w), q(-w, 0.0)],
                0x14 => vec![q(0.0, 0.0), q(-2.0 * w, -w), q(-2.0 * w, w)],
                0x12 => {
                    let c = spt(at);
                    if let Some(r) = sk::Rect::from_ltrb(c.x - w as f32, c.y - w as f32, c.x + w as f32, c.y + w as f32) {
                        pb.push_oval(r);
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(path) = poly_path(&pts, true) {
                pb.push_path(&path);
            }
        }
        if let Some(caps) = pb.finish().and_then(|c| out_path(&c, t)) {
            self.plus_fill(&caps, &brush, true, t, None);
        }
    }

    /// DrawImage / DrawImagePoints: `src` (x, y, w, h in `src_unit`) onto
    /// the parallelogram `dst` (upper-left, upper-right, lower-left).
    fn plus_image(&mut self, p: &Plus, img: &PImage, src: [f64; 4], src_unit: u32, dst: [(f64, f64); 3]) {
        // Source units as image pixels (at 96 dpi).
        let k = match src_unit {
            3 => 96.0 / 72.0,
            4 => 96.0,
            5 => 96.0 / 300.0,
            6 => 96.0 / 25.4,
            _ => 1.0,
        };
        let (sx, sy, sw, sh) = (src[0] * k, src[1] * k, src[2] * k, src[3] * k);
        if sw.abs() < 1e-9 || sh.abs() < 1e-9 {
            return;
        }
        let fx = img.pm.width() as f64 / img.size.0;
        let fy = img.pm.height() as f64 / img.size.1;
        let to_unit = Aff { a: 1.0 / (fx * sw), b: 0.0, c: 0.0, d: 1.0 / (fy * sh), e: -sx / sw, f: -sy / sh };
        let (ul, ur, ll) = (dst[0], dst[1], dst[2]);
        let para = Aff { a: ur.0 - ul.0, b: ur.1 - ul.1, c: ll.0 - ul.0, d: ll.1 - ul.1, e: ul.0, f: ul.1 };
        let img_to_world = to_unit.then(&para);
        let t = self.plus_total(p);
        let full = img_to_world.then(&t);
        if !full.finite() || full.det().abs() < 1e-12 {
            return;
        }
        let quality = if full.a.abs().max(full.d.abs()) > 2.0 && full.axis_aligned() {
            sk::FilterQuality::Nearest
        } else {
            sk::FilterQuality::Bilinear
        };
        // Only the part of the source rectangle inside the image is drawn.
        let (nw, nh) = img.size;
        let u0 = ((0.0f64.max(sx.min(sx + sw)) - sx) / sw, (0.0f64.max(sy.min(sy + sh)) - sy) / sh);
        let u1 = ((nw.min(sx.max(sx + sw)) - sx) / sw, (nh.min(sy.max(sy + sh)) - sy) / sh);
        let q = [(u0.0, u0.1), (u1.0, u0.1), (u1.0, u1.1), (u0.0, u1.1)].map(|(u, v)| para.apply(u, v));
        let Some(quad) = world_poly(&q, true).and_then(|w| out_path(&w, &t)) else { return };
        let mask = self.clip_mask();
        let paint = sk::Paint {
            shader: sk::Pattern::new(img.pm.as_ref(), sk::SpreadMode::Pad, quality, 1.0, full.to_sk()),
            ..Default::default()
        };
        self.pix.fill_path(&quad, &paint, sk::FillRule::Winding, sk::Transform::identity(), mask.as_deref());
    }

    /// DrawString: text laid out in a rectangle (wrapping, alignment).
    fn plus_string(&mut self, p: &Plus, font: &PFont, brush: &PBrush, fmt: &PFormat, rect: [f64; 4], text: &str) {
        let bold = font.style & 1 != 0;
        let files = resolve_fonts(&font.face, bold);
        let faces: Vec<(ttf_parser::Face, bool)> = files
            .iter()
            .filter_map(|f| ttf_parser::Face::parse(&f.data, f.index).ok().map(|face| (face, f.bold)))
            .collect();
        let Some((prim, _)) = faces.first() else { return };
        let em = p.world_len(font.em, font.unit);
        let upem = prim.units_per_em() as f64;
        if !(em.is_finite() && em > 0.0 && upem > 0.0) {
            return;
        }
        let (asc_u, desc_u) = match prim.tables().os2 {
            Some(os2) if os2.windows_ascender() > 0 => (os2.windows_ascender() as f64, -(os2.windows_descender() as f64)),
            _ => (prim.ascender() as f64, -(prim.descender() as f64)),
        };
        let s = em / upem;
        let (asc, line_h) = (asc_u * s, (asc_u + desc_u).max(upem * 0.5) * s);
        let tracking = fmt.tracking;
        // Glyphs with their advances.
        let glyph = |c: char| -> (Option<(usize, ttf_parser::GlyphId)>, f64) {
            if (c as u32) < 0x20 {
                return (None, 0.0);
            }
            match lookup_glyph(&faces, c as u32) {
                Some((fi, g)) => {
                    let f = &faces[fi].0;
                    let up = f.units_per_em().max(1) as f64;
                    (Some((fi, g)), f.glyph_hor_advance(g).unwrap_or(0) as f64 * em / up * tracking)
                }
                None => (None, em * 0.5 * tracking),
            }
        };
        let lead = fmt.leading * em;
        let trail = fmt.trailing * em;
        let boxed = rect[2] > 0.0 && rect[3] > 0.0;
        let avail = rect[2] - lead - trail;
        let wrap = rect[2] > 0.0 && fmt.flags & 0x1000 == 0;
        // Lines of (char, glyph, advance).
        type Item = (char, Option<(usize, ttf_parser::GlyphId)>, f64);
        let mut lines: Vec<Vec<Item>> = Vec::new();
        for para in text.split('\n') {
            let mut line: Vec<Item> = Vec::new();
            let mut width = 0.0;
            let mut brk: Option<usize> = None;
            for c in para.chars().filter(|&c| c != '\r') {
                let (g, adv) = glyph(if c == '\t' { ' ' } else { c });
                let adv = if c == '\t' { adv * 4.0 } else { adv };
                if wrap && c != ' ' && width + adv > avail && !line.is_empty() {
                    let cut = brk.unwrap_or(line.len());
                    let rest = line.split_off(cut);
                    while line.last().is_some_and(|it| it.0 == ' ') {
                        line.pop();
                    }
                    lines.push(std::mem::take(&mut line));
                    line = rest.into_iter().skip_while(|it| it.0 == ' ').collect();
                    width = line.iter().map(|it| it.2).sum();
                    brk = None;
                    if lines.len() > 10_000 {
                        break;
                    }
                }
                let cjk = matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF);
                if cjk && !line.is_empty() {
                    brk = Some(line.len());
                }
                line.push((c, g, adv));
                width += adv;
                if c == ' ' {
                    brk = Some(line.len());
                }
            }
            lines.push(line);
        }
        let width_of = |l: &[Item]| {
            let n = l.iter().rposition(|it| it.0 != ' ').map_or(0, |i| i + 1);
            l[..n].iter().map(|it| it.2).sum::<f64>()
        };
        let total_h = line_h * lines.len() as f64;
        let top = match (boxed, fmt.line_align) {
            (true, 1) => rect[1] + (rect[3] - total_h) / 2.0,
            (true, 2) => rect[1] + rect[3] - total_h,
            (false, 1) => rect[1] - total_h / 2.0,
            (false, 2) => rect[1] - total_h,
            _ => rect[1],
        };
        let t = self.plus_total(p);
        let saved = self.dc.clip.clone();
        if boxed && fmt.flags & 0x4000 == 0 {
            let reg = self.quad_region(&t, rect);
            self.combine_clip(reg, RGN_AND);
        }
        let italic = font.style & 2 != 0;
        let skew = if italic { 0.2 } else { 0.0 };
        let mut pb = sk::PathBuilder::new();
        let mut deco = sk::PathBuilder::new();
        let mut synth_bold = false;
        for (i, line) in lines.iter().enumerate() {
            let lw = width_of(line);
            let x0 = match (fmt.align, rect[2] > 0.0) {
                (1, true) => rect[0] + lead + (avail - lw) / 2.0,
                (2, true) => rect[0] + rect[2] - trail - lw,
                (1, false) => rect[0] - lw / 2.0,
                (2, false) => rect[0] - lw,
                _ => rect[0] + lead,
            };
            let base = top + line_h * i as f64 + asc;
            let mut x = x0;
            for &(_, g, adv) in line {
                if let Some((fi, gid)) = g {
                    let (f, fb) = &faces[fi];
                    let sf = em / f.units_per_em().max(1) as f64;
                    let m = Aff { a: sf, b: 0.0, c: skew * sf, d: -sf, e: x, f: base };
                    f.outline_glyph(gid, &mut GlyphSink { pb: &mut pb, m });
                    synth_bold |= bold && !*fb;
                }
                x += adv;
            }
            let mut bar = |metrics: Option<ttf_parser::LineMetrics>, fallback: f64| {
                let (pos, th) = match metrics {
                    Some(m) => (m.position as f64 * s, (m.thickness as f64 * s).max(em / 20.0)),
                    None => (fallback, em / 14.0),
                };
                if let Some(r) = sk::Rect::from_xywh(x0 as f32, (base - pos - th / 2.0) as f32, lw as f32, th as f32) {
                    deco.push_rect(r);
                }
            };
            if font.style & 4 != 0 {
                bar(prim.underline_metrics(), -em * 0.1);
            }
            if font.style & 8 != 0 {
                bar(prim.strikeout_metrics(), em * 0.3);
            }
        }
        if let Some(path) = pb.finish().and_then(|w| out_path(&w, &t)) {
            self.plus_fill(&path, brush, true, &t, None);
            if synth_bold {
                let width = (em * 0.035 * t.det().abs().sqrt()).min(1.0e4) as f32;
                let stroke = sk::Stroke { width, ..Default::default() };
                let id = sk::Transform::identity();
                self.plus_paint(brush, &t, None, &|pix, paint, mask| pix.stroke_path(&path, paint, &stroke, id, mask));
            }
        }
        if let Some(path) = deco.finish().and_then(|w| out_path(&w, &t)) {
            self.plus_fill(&path, brush, true, &t, None);
        }
        self.dc.clip = saved;
    }

    /// DrawDriverString: glyphs (or characters) at given positions.
    fn plus_driver_string(&mut self, p: &Plus, flags: u16, d: &[u8]) {
        let Some(PObj::Font(font)) = p.objs.get(&((flags & 0xFF) as u8)).cloned() else { return };
        let Some(brush) = p.brush(flags, rd_u32(d, 0).unwrap_or(0)) else { return };
        let opts = rd_u32(d, 4).unwrap_or(0);
        let has_matrix = rd_u32(d, 8).unwrap_or(0) != 0;
        let n = (rd_u32(d, 12).unwrap_or(0) as usize).min(MAX_TEXT_UNITS).min(d.len() / 10);
        let glyphs: Vec<u16> = (0..n).map_while(|i| rd_u16(d, 16 + i * 2)).collect();
        let Some((pos, q)) = rd_points(d, 16 + n * 2, n, false, false) else { return };
        let m = if has_matrix { read_xform(d, q).unwrap_or(Aff::ID) } else { Aff::ID };
        let bold = font.style & 1 != 0;
        let files = resolve_fonts(&font.face, bold);
        let faces: Vec<(ttf_parser::Face, bool)> = files
            .iter()
            .filter_map(|f| ttf_parser::Face::parse(&f.data, f.index).ok().map(|face| (face, f.bold)))
            .collect();
        if faces.is_empty() {
            return;
        }
        let em = p.world_len(font.em, font.unit);
        if !(em.is_finite() && em > 0.0) {
            return;
        }
        let skew = if font.style & 2 != 0 { 0.2 } else { 0.0 };
        let cmap = opts & 1 != 0;
        let realized = opts & 4 != 0;
        let mut pb = sk::PathBuilder::new();
        let mut pen = pos.first().copied().unwrap_or((0.0, 0.0));
        for (i, &g) in glyphs.iter().enumerate() {
            let found = if cmap { lookup_glyph(&faces, g as u32) } else { Some((0, ttf_parser::GlyphId(g))) };
            let at = if realized { pen } else { pos.get(i).copied().unwrap_or(pen) };
            let Some((fi, gid)) = found else {
                pen = (at.0 + em * 0.5, at.1);
                continue;
            };
            let f = &faces[fi].0;
            let sf = em / f.units_per_em().max(1) as f64;
            let local = Aff { a: sf, b: 0.0, c: skew * sf, d: -sf, e: 0.0, f: 0.0 };
            let place = local.then(&Aff { e: 0.0, f: 0.0, ..m }).then(&Aff { e: at.0, f: at.1, ..Aff::ID });
            f.outline_glyph(gid, &mut GlyphSink { pb: &mut pb, m: place });
            let adv = f.glyph_hor_advance(gid).unwrap_or(0) as f64 * sf;
            pen = (at.0 + adv, at.1);
        }
        let t = self.plus_total(p);
        if let Some(path) = pb.finish().and_then(|w| out_path(&w, &t)) {
            self.plus_fill(&path, &brush, true, &t, None);
        }
    }
}

/// The GDI region mode for an EMF+ CombineMode (flags bits 8-11).
fn plus_combine(flags: u16) -> u32 {
    match (flags >> 8) & 0xF {
        1 => RGN_AND,
        2 => RGN_OR,
        3 => RGN_XOR,
        4 => RGN_DIFF,
        5 => RGN_COMPLEMENT,
        _ => RGN_COPY,
    }
}

// ---------------------------------------------------------------------------
// Tests

#[cfg(test)]
mod tests {
    use super::*;

    // ----- EMF assembly helpers

    struct Emf {
        recs: Vec<u8>,
        n: u32,
    }

    impl Emf {
        fn new() -> Emf {
            Emf { recs: Vec::new(), n: 0 }
        }
        fn rec(&mut self, ty: u32, body: &[u8]) -> &mut Self {
            let mut b = body.to_vec();
            while b.len() % 4 != 0 {
                b.push(0);
            }
            self.recs.extend_from_slice(&ty.to_le_bytes());
            self.recs.extend_from_slice(&((b.len() + 8) as u32).to_le_bytes());
            self.recs.extend_from_slice(&b);
            self.n += 1;
            self
        }
        fn ints(&mut self, ty: u32, v: &[i32]) -> &mut Self {
            let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            self.rec(ty, &b)
        }
        /// Header with bounds/frame for a `w` × `h` px MM_TEXT picture
        /// (reference device 96 dpi-ish: 1000 px = 264.58 mm).
        fn build(&mut self, w: i32, h: i32) -> Vec<u8> {
            self.ints(14, &[0, 0, 20]);
            let mut hd = Vec::new();
            let px_mm = 96.0 / 25.4;
            for v in [0, 0, w - 1, h - 1] {
                hd.extend_from_slice(&v.to_le_bytes());
            }
            for v in [0, 0, ((w as f64) / px_mm * 100.0) as i32, ((h as f64) / px_mm * 100.0) as i32] {
                hd.extend_from_slice(&v.to_le_bytes());
            }
            hd.extend_from_slice(&0x464D_4520u32.to_le_bytes());
            hd.extend_from_slice(&0x10000u32.to_le_bytes());
            let total = 88 + self.recs.len();
            hd.extend_from_slice(&(total as u32).to_le_bytes());
            hd.extend_from_slice(&(self.n + 1).to_le_bytes());
            hd.extend_from_slice(&16u16.to_le_bytes());
            hd.extend_from_slice(&0u16.to_le_bytes());
            hd.extend_from_slice(&0u32.to_le_bytes());
            hd.extend_from_slice(&0u32.to_le_bytes());
            hd.extend_from_slice(&0u32.to_le_bytes());
            for v in [1000i32, 1000, 265, 265] {
                hd.extend_from_slice(&v.to_le_bytes());
            }
            let mut out = Vec::new();
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&88u32.to_le_bytes());
            out.extend_from_slice(&hd);
            out.extend_from_slice(&self.recs);
            out
        }
    }

    fn logfontw(height: i32, weight: i32, esc: i32, face: &str) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [height, 0, esc, esc, weight] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
        let mut name: Vec<u16> = face.encode_utf16().collect();
        name.resize(32, 0);
        for u in name {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b
    }

    fn exttextoutw(x: i32, y: i32, s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut b = Vec::new();
        for v in [0i32, 0, 0, 0] {
            b.extend_from_slice(&v.to_le_bytes()); // bounds
        }
        b.extend_from_slice(&1u32.to_le_bytes()); // graphics mode
        b.extend_from_slice(&1.0f32.to_le_bytes());
        b.extend_from_slice(&1.0f32.to_le_bytes());
        b.extend_from_slice(&x.to_le_bytes());
        b.extend_from_slice(&y.to_le_bytes());
        b.extend_from_slice(&(units.len() as u32).to_le_bytes());
        b.extend_from_slice(&76u32.to_le_bytes()); // offString (record-relative)
        b.extend_from_slice(&0u32.to_le_bytes()); // options
        for v in [0i32, 0, -1, -1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&0u32.to_le_bytes()); // offDx
        for u in units {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b
    }

    fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 4] {
        img.get_pixel(x, y).0
    }

    fn is_red(p: [u8; 4]) -> bool {
        p[0] > 200 && p[1] < 60 && p[2] < 60
    }

    fn dark_count(img: &image::RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
        let mut n = 0;
        for y in y0..y1.min(img.height()) {
            for x in x0..x1.min(img.width()) {
                let p = px(img, x, y);
                if (p[0] as u32 + p[1] as u32 + p[2] as u32) < 300 {
                    n += 1;
                }
            }
        }
        n
    }

    fn save(img: &image::RgbaImage, name: &str) {
        let dir = std::env::temp_dir().join("metafile_test_png");
        let _ = std::fs::create_dir_all(&dir);
        let _ = img.save(dir.join(name));
    }

    fn have_fonts() -> bool {
        load_font_file("malgun.ttf").is_some()
    }

    fn fixture(name: &str) -> Option<Vec<u8>> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/metafile").join(name);
        std::fs::read(p).ok()
    }

    #[test]
    fn metafile_emf_shapes() {
        let mut e = Emf::new();
        // red brush, null pen, rectangle
        e.ints(39, &[1, 0, 0x0000FF, 0]); // CREATEBRUSHINDIRECT ih=1 solid red
        e.ints(37, &[1]);
        e.ints(37, &[0x8000_0008u32 as i32]); // NULL_PEN
        e.ints(43, &[10, 10, 60, 40]);
        // blue thick polyline
        e.ints(38, &[2, 0, 4, 0, 0xFF0000]); // CREATEPEN ih=2 width 4 blue
        e.ints(37, &[2]);
        e.ints(4, &[0, 0, 0, 0, 3, 10, 80, 90, 80, 90, 95]);
        // green ellipse with NULL brush outline only
        e.ints(38, &[3, 0, 2, 0, 0x00A000]);
        e.ints(37, &[3]);
        e.ints(37, &[0x8000_0005u32 as i32]);
        e.ints(42, &[100, 10, 180, 70]);
        let data = e.build(200, 100);
        let img = render_emf(&data, 400).expect("emf");
        save(&img, "emf_shapes.png");
        assert_eq!(img.dimensions(), (400, 200));
        // rect interior (35,25) logical → (70,50) px
        assert!(is_red(px(&img, 70, 50)), "{:?}", px(&img, 70, 50));
        assert!(is_red(px(&img, 25, 25)));
        // outside the rect: white
        assert_eq!(px(&img, 130, 50), [255, 255, 255, 255]);
        // polyline horizontal segment y=80 → 160 px between x=20..180
        let p = px(&img, 100, 160);
        assert!(p[2] > 150 && p[0] < 80, "{p:?}");
        // vertical segment x=90 → 180px, y 80..95
        let p = px(&img, 180, 175);
        assert!(p[2] > 150 && p[0] < 80, "{p:?}");
        // ellipse: outline at the left extreme (100,40)→(200,80), center white
        let p = px(&img, 201, 80);
        assert!(p[1] > 100 && p[0] < 100, "{p:?}");
        assert_eq!(px(&img, 280, 80), [255, 255, 255, 255]);
    }

    #[test]
    fn metafile_emf_mapping_and_clip() {
        let mut e = Emf::new();
        // Anisotropic: window 0..1000 maps to viewport 0..100 (x) and 0..50 (y).
        e.ints(17, &[8]);
        e.ints(9, &[1000, 1000]);
        e.ints(11, &[100, 50]);
        e.ints(39, &[1, 0, 0x0000FF, 0]);
        e.ints(37, &[1]);
        e.ints(37, &[0x8000_0008u32 as i32]);
        e.ints(33, &[]); // SAVEDC
        e.ints(30, &[0, 0, 500, 1000]); // intersect clip: left half
        e.ints(43, &[0, 0, 1000, 1000]); // full rect → only left half drawn
        e.ints(34, &[-1]); // RESTOREDC
        // after restore no clip: small rect at bottom right
        e.ints(43, &[800, 800, 1000, 1000]);
        let data = e.build(100, 50);
        let img = render_emf(&data, 200).expect("emf");
        save(&img, "emf_clip.png");
        assert_eq!(img.dimensions(), (200, 100));
        assert!(is_red(px(&img, 50, 50)));
        assert_eq!(px(&img, 150, 40), [255, 255, 255, 255]);
        assert!(is_red(px(&img, 190, 95)));
    }

    #[test]
    fn metafile_emf_world_transform_and_path() {
        let mut e = Emf::new();
        // world: translate by (50, 0)
        let x: Vec<u8> = [1.0f32, 0.0, 0.0, 1.0, 50.0, 0.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        e.rec(35, &x);
        e.ints(39, &[1, 0, 0x00FF00, 0]);
        e.ints(37, &[1]);
        e.ints(59, &[]); // BEGINPATH
        e.ints(27, &[0, 0]);
        e.ints(54, &[40, 0]);
        e.ints(54, &[40, 40]);
        e.ints(54, &[0, 40]);
        e.ints(61, &[]);
        e.ints(60, &[]);
        e.ints(62, &[0, 0, 0, 0]); // FILLPATH
        let data = e.build(100, 50);
        let img = render_emf(&data, 100).expect("emf");
        let p = px(&img, 70, 20);
        assert!(p[1] > 200 && p[0] < 50, "{p:?}");
        assert_eq!(px(&img, 20, 20), [255, 255, 255, 255]);
    }

    #[test]
    fn metafile_emf_text() {
        if !have_fonts() {
            return;
        }
        let mut e = Emf::new();
        let mut f = 1u32.to_le_bytes().to_vec();
        f.extend(logfontw(-40, 400, 0, "맑은 고딕"));
        e.rec(82, &f);
        e.ints(37, &[1]);
        e.ints(18, &[1]); // transparent
        e.rec(84, &exttextoutw(10, 10, "합계 123"));
        // rotated text, 90° (escapement 900), red
        let mut f = 2u32.to_le_bytes().to_vec();
        f.extend(logfontw(-30, 700, 900, "Arial"));
        e.rec(82, &f);
        e.ints(37, &[2]);
        e.ints(24, &[0x0000FF]);
        e.ints(22, &[24]); // baseline
        e.rec(84, &exttextoutw(260, 190, "Up"));
        let data = e.build(300, 200);
        let img = render_emf(&data, 300).expect("emf");
        save(&img, "emf_text.png");
        // Horizontal text in its box (top-aligned at y=10, ~40 px em)
        assert!(dark_count(&img, 10, 10, 200, 60) > 200);
        assert_eq!(dark_count(&img, 10, 80, 200, 150), 0);
        // Rotated red text goes upward from (260,190): left of the baseline x, above y.
        let mut red = 0;
        for y in 120..190 {
            for x in 225..262 {
                if is_red(px(&img, x, y)) {
                    red += 1;
                }
            }
        }
        assert!(red > 50, "red {red}");
    }

    #[test]
    fn metafile_emf_stretchdibits() {
        // 2x2 24-bit bottom-up DIB: bottom row red,green; top row blue,white
        let mut bmi = Vec::new();
        for v in [40u32, 2, 2] {
            bmi.extend_from_slice(&v.to_le_bytes());
        }
        bmi.extend_from_slice(&1u16.to_le_bytes());
        bmi.extend_from_slice(&24u16.to_le_bytes());
        bmi.extend_from_slice(&[0u8; 24]);
        let bits: Vec<u8> = vec![
            0, 0, 255, 0, 255, 0, 0, 0, // bottom row: red, green, pad
            255, 0, 0, 255, 255, 255, 0, 0, // top row: blue, white, pad
        ];
        let mut b = Vec::new();
        for v in [0i32, 0, 0, 0, 10, 10, 0, 0, 2, 2] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let off_bmi = 80u32;
        let off_bits = off_bmi + bmi.len() as u32;
        for v in [off_bmi, bmi.len() as u32, off_bits, bits.len() as u32, 0, 0x00CC_0020] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in [40i32, 40] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&bmi);
        b.extend_from_slice(&bits);
        let mut e = Emf::new();
        e.rec(81, &b);
        let data = e.build(60, 60);
        let img = render_emf(&data, 60).expect("emf");
        save(&img, "emf_dib.png");
        assert!(px(&img, 20, 20)[2] > 200 && px(&img, 20, 20)[0] < 50); // top-left blue
        assert!(is_red(px(&img, 20, 40))); // bottom-left red
        assert!(px(&img, 40, 40)[1] > 200 && px(&img, 40, 40)[0] < 50); // bottom-right green
    }

    // ----- WMF assembly

    struct Wmf {
        recs: Vec<u8>,
        max_rec: u32,
        objs: u16,
    }

    impl Wmf {
        fn new() -> Wmf {
            Wmf { recs: Vec::new(), max_rec: 3, objs: 0 }
        }
        fn rec(&mut self, func: u16, params: &[i16]) -> &mut Self {
            let words = 3 + params.len() as u32;
            self.max_rec = self.max_rec.max(words);
            self.recs.extend_from_slice(&words.to_le_bytes());
            self.recs.extend_from_slice(&func.to_le_bytes());
            for p in params {
                self.recs.extend_from_slice(&p.to_le_bytes());
            }
            self
        }
        fn raw(&mut self, func: u16, bytes: &[u8]) -> &mut Self {
            let mut b = bytes.to_vec();
            if b.len() % 2 == 1 {
                b.push(0);
            }
            let words = 3 + (b.len() / 2) as u32;
            self.recs.extend_from_slice(&words.to_le_bytes());
            self.recs.extend_from_slice(&func.to_le_bytes());
            self.recs.extend_from_slice(&b);
            self
        }
        fn build(&mut self, placeable: Option<[i16; 4]>) -> Vec<u8> {
            self.rec(0, &[]);
            let mut out = Vec::new();
            if let Some(bb) = placeable {
                out.extend_from_slice(&0x9AC6_CDD7u32.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                for v in bb {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.extend_from_slice(&1440u16.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
            }
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&9u16.to_le_bytes());
            out.extend_from_slice(&0x0300u16.to_le_bytes());
            out.extend_from_slice(&((9 + self.recs.len() / 2) as u32).to_le_bytes());
            out.extend_from_slice(&self.objs.to_le_bytes());
            out.extend_from_slice(&self.max_rec.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&self.recs);
            out
        }
    }

    fn colorref_params(r: u8, g: u8, b: u8) -> [i16; 2] {
        [i16::from_le_bytes([r, g]), i16::from_le_bytes([b, 0])]
    }

    #[test]
    fn metafile_wmf_shapes_and_object_table() {
        let mut w = Wmf::new();
        w.rec(0x020B, &[0, 0]); // window org (y, x)
        w.rec(0x020C, &[500, 1000]); // window ext y=500 x=1000
        let red = colorref_params(255, 0, 0);
        let blue = colorref_params(0, 0, 255);
        w.rec(0x02FC, &[0, red[0], red[1], 0]); // brush red → slot 0
        w.rec(0x02FC, &[0, blue[0], blue[1], 0]); // brush blue → slot 1
        w.rec(0x02FA, &[5, 0, 0, 0, 0]); // null pen → slot 2
        w.rec(0x01F0, &[0]); // delete slot 0
        let green = colorref_params(0, 200, 0);
        w.rec(0x02FC, &[0, green[0], green[1], 0]); // green → reuses slot 0
        w.rec(0x012D, &[2]);
        w.rec(0x012D, &[0]); // select slot 0 → must be green
        w.rec(0x041B, &[400, 400, 100, 100]); // rectangle (b, r, t, l)
        w.rec(0x012D, &[1]); // blue
        // polygon triangle
        w.rec(0x0324, &[3, 600, 100, 900, 100, 750, 400]);
        // black pen width 0 polyline
        w.rec(0x02FA, &[0, 0, 0, 0, 0]); // → slot 3
        w.rec(0x012D, &[3]);
        w.rec(0x0325, &[2, 0, 450, 1000, 450]);
        let data = w.build(None);
        let img = render_wmf(&data, None, 200).expect("wmf");
        save(&img, "wmf_shapes.png");
        assert_eq!(img.dimensions(), (200, 100));
        let p = px(&img, 50, 50);
        assert!(p[1] > 150 && p[0] < 50 && p[2] < 50, "{p:?}");
        let p = px(&img, 150, 40);
        assert!(p[2] > 200 && p[0] < 50, "{p:?}");
        let mut line = 0;
        for x in 0..200 {
            if (87..93).any(|y| px(&img, x, y)[0] < 160) {
                line += 1;
            }
        }
        assert!(line > 190, "line {line}");
    }

    #[test]
    fn metafile_wmf_hint_flip_and_text() {
        let mut w = Wmf::new();
        w.rec(0x020B, &[1000, 0]); // org y=1000
        w.rec(0x020C, &[-1000, 2000]); // y up
        let red = colorref_params(255, 0, 0);
        w.rec(0x02FC, &[0, red[0], red[1], 0]);
        w.rec(0x012D, &[0]);
        w.rec(0x041B, &[0, 500, 200, 0]); // logical y 0..200 → bottom of picture
        // font: height -200, charset HANGUL, face "굴림" in cp949
        let mut f = Vec::new();
        for v in [-200i16, 0, 0, 0, 400] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        f.extend_from_slice(&[0, 0, 0, 129, 0, 0, 0, 0]);
        let (name, _, _) = encoding_rs::EUC_KR.encode("굴림");
        f.extend_from_slice(&name);
        f.resize(18 + 32, 0);
        w.raw(0x02FB, &f);
        w.rec(0x012D, &[1]);
        w.rec(0x0102, &[1]);
        let (txt, _, _) = encoding_rs::EUC_KR.encode("합계 12");
        let mut t = Vec::new();
        t.extend_from_slice(&(txt.len() as i16).to_le_bytes());
        t.extend_from_slice(&txt);
        if txt.len() % 2 == 1 {
            t.push(0);
        }
        t.extend_from_slice(&900i16.to_le_bytes()); // y
        t.extend_from_slice(&100i16.to_le_bytes()); // x
        w.raw(0x0521, &t);
        let data = w.build(None);
        // hint 2:1 like the window
        let img = render_wmf(&data, Some((20000, 10000)), 400).expect("wmf");
        save(&img, "wmf_text.png");
        assert_eq!(img.dimensions(), (400, 200));
        // red rect at the bottom-left: logical (0..500, 0..200) → px x 0..100, y 160..200
        assert!(is_red(px(&img, 50, 190)));
        assert!(!is_red(px(&img, 50, 150)));
        if have_fonts() {
            // text top at y=900 → px 20, em 200 logical → 40 px
            assert!(dark_count(&img, 20, 20, 250, 70) > 150);
        }
    }

    #[test]
    fn metafile_wmf_placeable() {
        let mut w = Wmf::new();
        let red = colorref_params(255, 0, 0);
        w.rec(0x02FC, &[0, red[0], red[1], 0]);
        w.rec(0x012D, &[0]);
        w.rec(0x041B, &[100, 100, 0, 0]);
        let data = w.build(Some([0, 0, 200, 100]));
        let img = render_wmf(&data, None, 100).expect("wmf");
        assert_eq!(img.dimensions(), (100, 50));
        assert!(is_red(px(&img, 20, 20)));
        assert_eq!(px(&img, 80, 20), [255, 255, 255, 255]);
    }

    #[test]
    fn metafile_garbage_never_panics() {
        let mut seeds: Vec<Vec<u8>> = Vec::new();
        let mut e = Emf::new();
        e.ints(39, &[1, 0, 0x0000FF, 0]).ints(37, &[1]).ints(43, &[1, 1, 5, 5]);
        let mut f = 1u32.to_le_bytes().to_vec();
        f.extend(logfontw(-12, 400, 0, "Arial"));
        e.rec(82, &f).ints(37, &[1]).rec(84, &exttextoutw(1, 1, "ab"));
        seeds.push(e.build(10, 10));
        for name in ["gdi_emfonly.emf", "gdi_dual.emf", "gdi_table.emf"] {
            if let Some(d) = fixture(name) {
                seeds.push(d);
            }
        }
        let mut wm = Wmf::new();
        wm.rec(0x020C, &[10, 10]).rec(0x041B, &[5, 5, 1, 1]).rec(0x0324, &[3, 0, 0, 5, 5, 0, 5]);
        let wmf_seed = wm.build(None);
        let mut state = 0x1234_5678u64;
        let mut rnd = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for seed in &seeds {
            for len in (0..seed.len()).step_by((seed.len() / 50).max(1)) {
                let _ = render_emf(&seed[..len], 64);
            }
            for _ in 0..200 {
                let mut d = seed.clone();
                for _ in 0..8 {
                    let i = (rnd() as usize) % d.len();
                    d[i] = rnd() as u8;
                }
                let _ = render_emf(&d, 64);
            }
        }
        for len in 0..wmf_seed.len() {
            let _ = render_wmf(&wmf_seed[..len], None, 64);
        }
        for _ in 0..300 {
            let mut d = wmf_seed.clone();
            for _ in 0..6 {
                let i = (rnd() as usize) % d.len();
                d[i] = rnd() as u8;
            }
            let _ = render_wmf(&d, Some((rnd() as i32, rnd() as i32)), 64);
        }
        assert!(render_emf(&[], 64).is_none());
        assert!(render_wmf(&[], None, 64).is_none());
    }

    /// EMFs written by GDI+ (System.Drawing) — see tests/fixtures/metafile.
    #[test]
    fn metafile_gdiplus_fixtures() {
        for name in ["gdi_emfonly.emf", "gdi_dual.emf"] {
            let Some(data) = fixture(name) else { continue };
            let img = render_emf(&data, 600).expect(name);
            save(&img, &format!("{name}.png"));
            check_gdiplus_picture(&img, name);
        }
    }

    /// A table drawn with plain GDI (CreateEnhMetaFile / CreateMetaFile) in
    /// logical 800 × 400: light-blue header row, grid, bold 굴림 "합계" at
    /// (20,20), right-aligned red Arial "12,345" ending at x=780 in row 2,
    /// a green diag-cross hatched ellipse clipped to (0,200)-(400,300), a
    /// yellow pie (upper-right quarter of (450,210)-(650,390)) and a round
    /// rectangle at (660,220)-(790,380). (GDI itself stored only "합" in
    /// the WMF: TextOutW's count of 2 became 2 cp949 bytes.)
    fn check_gdi_table(img: &image::RgbaImage, name: &str) {
        let (w, h) = img.dimensions();
        assert!(w == 800 && (h as i32 - 400).abs() <= 3, "{name}: {w}x{h}");
        let at = |x: u32, y: u32| px(img, x, y);
        let hd = at(300, 80);
        assert!(hd[2] > 220 && hd[0] < 190 && hd[0] > 130, "{name} header {hd:?}");
        assert_eq!(at(300, 150), [255, 255, 255, 255], "{name} cell");
        let y = at(600, 260);
        assert!(y[0] > 170 && y[1] > 170 && y[2] < 40, "{name} pie {y:?}");
        assert_eq!(at(600, 345), [255, 255, 255, 255], "{name} pie lower half");
        let green = |x0: u32, y0: u32, x1: u32, y1: u32| {
            let mut n = 0;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let p = at(xx, yy);
                    if p[1] > 90 && p[0] < 80 && p[2] < 80 {
                        n += 1;
                    }
                }
            }
            n
        };
        assert!(green(120, 205, 280, 295) > 300, "{name} hatch");
        assert_eq!(green(120, 305, 280, 340), 0, "{name} hatch clipped below");
        assert_eq!(green(150, 160, 250, 195), 0, "{name} hatch clipped above");
        if have_fonts() {
            assert!(dark_count(img, 20, 20, 160, 85) > 300, "{name} 합계");
            let mut red = 0;
            let mut right_most = 0;
            for yy in 120..185 {
                for xx in 400..800 {
                    let p = at(xx, yy);
                    if is_red(p) {
                        red += 1;
                        right_most = right_most.max(xx);
                    }
                }
            }
            assert!(red > 300, "{name} red text {red}");
            assert!((770..=782).contains(&right_most), "{name} right edge {right_most}");
        }
    }

    #[test]
    fn metafile_gdi_table_fixtures() {
        if let Some(d) = fixture("gdi_table.emf") {
            let img = render_emf(&d, 800).expect("emf");
            save(&img, "gdi_table_emf.png");
            check_gdi_table(&img, "emf");
        }
        if let Some(d) = fixture("gdi_table.wmf") {
            // A bare WMF as stored in METAFILEPICT: 80 × 40 mm.
            let img = render_wmf(&d, Some((8000, 4000)), 800).expect("wmf");
            save(&img, "gdi_table_wmf.png");
            check_gdi_table(&img, "wmf");
            let img = render_wmf(&d, None, 800).expect("wmf");
            check_gdi_table(&img, "wmf no hint");
        }
    }

    /// The fixture picture (400 × 200 units): red filled rectangle at
    /// (20,20)-(120,100), blue filled triangle (200,20),(300,20),(250,100),
    /// green line from (20,150) to (380,150) width 3, black ellipse outline
    /// (320,30)-(380,90), text "합계 123" in 맑은 고딕 24px at (20,110).
    fn check_gdiplus_picture(img: &image::RgbaImage, name: &str) {
        let (w, h) = img.dimensions();
        assert!(w == 600 && (h as i32 - 300).abs() <= 2, "{name}: {w}x{h}");
        let s = w as f64 / 400.0;
        let at = |x: f64, y: f64| px(img, (x * s) as u32, (y * s) as u32);
        assert!(is_red(at(70.0, 60.0)), "{name} red {:?}", at(70.0, 60.0));
        let b = at(250.0, 50.0);
        assert!(b[2] > 200 && b[0] < 60, "{name} blue {b:?}");
        let g = at(200.0, 150.0);
        assert!(g[1] > 90 && g[0] < 60 && g[2] < 60, "{name} green {g:?}");
        assert_eq!(at(350.0, 60.0), [255, 255, 255, 255], "{name} ellipse center");
        if have_fonts() {
            let n = dark_count(img, (20.0 * s) as u32, (110.0 * s) as u32, (200.0 * s) as u32, (145.0 * s) as u32);
            assert!(n > 300, "{name} text dark pixels {n}");
        }
    }

    fn count(img: &image::RgbaImage, r: [u32; 4], f: impl Fn([u8; 4]) -> bool) -> usize {
        let mut n = 0;
        for y in r[1]..r[3].min(img.height()) {
            for x in r[0]..r[2].min(img.width()) {
                if f(px(img, x, y)) {
                    n += 1;
                }
            }
        }
        n
    }

    /// EMF+ only files (EmfType.EmfPlusOnly, no GDI fallback) written by
    /// System.Drawing; `*.emf` picture files are 1:1 pixels at 96 dpi.
    #[test]
    fn metafile_emfplus_basic_fixture() {
        let Some(data) = fixture("plus_basic.emf") else { return };
        assert!(emfplus_header(&data).is_some_and(|h| !h.dual && h.dpi == (96.0, 96.0)));
        let img = render_emf(&data, 600).expect("emf+");
        save(&img, "plus_basic.png");
        check_gdiplus_picture(&img, "plus_basic");
        // the ellipse outline (320,30)-(380,90): left extreme at (320,60)
        let s = img.width() as f64 / 400.0;
        let n = count(&img, [(316.0 * s) as u32, (55.0 * s) as u32, (324.0 * s) as u32, (65.0 * s) as u32], |p| p[0] < 120);
        assert!(n > 5, "ellipse outline {n}");
        // dual files keep playing their GDI records
        let dual = fixture("gdi_dual.emf").expect("dual");
        assert!(emfplus_header(&dual).is_some_and(|h| h.dual));
    }

    #[test]
    fn metafile_emfplus_extra_fixture() {
        let Some(data) = fixture("plus_extra.emf") else { return };
        let img = render_emf(&data, 400).expect("emf+");
        save(&img, "plus_extra.png");
        assert_eq!(img.dimensions(), (400, 300));
        let at = |x: u32, y: u32| px(&img, x, y);
        // linear gradient red → blue across (10..190, 10..60)
        let (l, m, r) = (at(14, 35), at(100, 35), at(186, 35));
        assert!(l[0] > 200 && l[2] < 60, "grad left {l:?}");
        assert!(r[2] > 200 && r[0] < 60, "grad right {r:?}");
        assert!((80..180).contains(&m[0]) && (80..180).contains(&m[2]), "grad mid {m:?}");
        // hatch (green cross on yellow) ellipse centred (300, 35)
        let yellow = count(&img, [270, 25, 330, 45], |p| p[0] > 200 && p[1] > 200 && p[2] < 80);
        let green = count(&img, [270, 25, 330, 45], |p| p[0] < 80 && p[1] > 90 && p[1] < 170 && p[2] < 80);
        assert!(yellow > 600 && green > 150, "hatch yellow {yellow} green {green}");
        // magenta path with a dashed black outline along y = 160
        let mg = at(100, 150);
        assert!(mg[0] > 200 && mg[1] < 60 && mg[2] > 200, "path {mg:?}");
        let mut dark_cols = 0;
        for x in 20..180 {
            if (157..163).any(|y| at(x, y)[0] < 100) {
                dark_cols += 1;
            }
        }
        assert!((60..150).contains(&dark_cols), "dashes {dark_cols}");
        // pie clipped to x >= 300
        let o = at(340, 130);
        assert!(o[0] > 200 && (120..200).contains(&o[1]) && o[2] < 60, "pie {o:?}");
        assert_eq!(at(260, 130), [255, 255, 255, 255], "pie clipped");
        // cyan square rotated 45° about (100, 230): a diamond
        let cyan = |p: [u8; 4]| p[0] < 60 && p[1] > 200 && p[2] > 200;
        assert!(cyan(at(100, 230)) && cyan(at(100, 260)) && cyan(at(70, 230)));
        assert_eq!(at(124, 254), [255, 255, 255, 255], "diamond corner");
        // 2 × 2 bitmap: red, lime / blue, white
        assert!(is_red(at(260, 240)), "img red {:?}", at(260, 240));
        let g = at(290, 240);
        assert!(g[1] > 200 && g[0] < 60 && g[2] < 60, "img green {g:?}");
        let b = at(260, 270);
        assert!(b[2] > 200 && b[0] < 60, "img blue {b:?}");
        // cardinal curve passes through (340, 280)
        let purple = count(&img, [334, 272, 346, 286], |p| p[0] > 90 && p[0] < 170 && p[1] < 60 && p[2] > 90);
        assert!(purple > 10, "curve {purple}");
        // 50 % black over white
        let gr = at(40, 190);
        assert!((100..160).contains(&gr[0]) && gr[0] == gr[2], "alpha {gr:?}");
    }

    #[test]
    fn metafile_emfplus_units_fixture() {
        let Some(data) = fixture("plus_units.emf") else { return };
        let img = render_emf(&data, 300).expect("emf+");
        save(&img, "plus_units.png");
        assert_eq!(img.dimensions(), (300, 150));
        let mm = 96.0 / 25.4;
        let at = |x: f64, y: f64| px(&img, (x * mm) as u32, (y * mm) as u32);
        // millimetre page unit: red (5..25 mm)
        assert!(is_red(at(15.0, 15.0)));
        assert_eq!(at(3.0, 3.0), [255, 255, 255, 255]);
        assert_eq!(at(27.0, 15.0), [255, 255, 255, 255]);
        // path gradient: white centre (45, 20) mm, blue towards the edge
        let c = at(45.0, 20.0);
        assert!(c[0] > 200 && c[1] > 200 && c[2] > 200, "centre {c:?}");
        let e = at(31.0, 20.0);
        assert!(e[2] > 200 && e[0] < 100, "edge {e:?}");
        let h = at(38.0, 20.0);
        assert!(h[0] > 80 && h[0] < 200 && h[2] > 200, "half {h:?}");
        if have_fonts() {
            // "Center", 12 pt bold dark green, centred in (0,100)-(300,150)
            let green = |p: [u8; 4]| p[1] > 60 && p[0] < 60 && p[2] < 60;
            let (mut n, mut sx, mut sy) = (0, 0u64, 0u64);
            for y in 95..150 {
                for x in 0..300 {
                    if green(px(&img, x, y)) {
                        n += 1;
                        sx += x as u64;
                        sy += y as u64;
                    }
                }
            }
            assert!(n > 100, "text {n}");
            let (cx, cy) = (sx as f64 / n as f64, sy as f64 / n as f64);
            assert!((cx - 150.0).abs() < 12.0 && (cy - 125.0).abs() < 6.0, "text centre {cx},{cy}");
        }
    }

    // ----- EMF+ assembly

    fn le32(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn lef(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    const GDIP_VERSION: u32 = 0xDBC0_1002;

    struct PlusRecs {
        recs: Vec<u8>,
    }

    impl PlusRecs {
        fn new() -> PlusRecs {
            PlusRecs { recs: Vec::new() }
        }
        fn header(&mut self, dual: bool) -> &mut Self {
            self.rec(0x4001, dual as u16, &le32(&[GDIP_VERSION, 1, 96, 96]))
        }
        fn rec(&mut self, ty: u16, flags: u16, data: &[u8]) -> &mut Self {
            let mut d = data.to_vec();
            while !d.len().is_multiple_of(4) {
                d.push(0);
            }
            self.recs.extend_from_slice(&ty.to_le_bytes());
            self.recs.extend_from_slice(&flags.to_le_bytes());
            self.recs.extend_from_slice(&(12 + d.len() as u32).to_le_bytes());
            self.recs.extend_from_slice(&(data.len() as u32).to_le_bytes());
            self.recs.extend_from_slice(&d);
            self
        }
        /// Emits the records gathered so far as one EMR_COMMENT.
        fn flush(&mut self, e: &mut Emf) {
            let mut body = ((4 + self.recs.len()) as u32).to_le_bytes().to_vec();
            body.extend_from_slice(&EMFPLUS_SIG.to_le_bytes());
            body.append(&mut self.recs);
            e.rec(70, &body);
        }
    }

    /// An EMF+ only picture (400 × 200 px) built record by record:
    /// continued object, page scale, save/restore, relative points,
    /// region XOR, clip, container, raw bitmap, GetDC section.
    fn plus_synthetic() -> Vec<u8> {
        let mut e = Emf::new();
        let mut p = PlusRecs::new();
        p.header(false);
        p.rec(0x4009, 0, &le32(&[0xFFC0_C0C0])); // Clear light grey
        // Brush 0 (solid red) split over two EmfPlusObject records.
        let brush = le32(&[GDIP_VERSION, 0, 0xFFFF_0000]);
        let mut first = le32(&[brush.len() as u32]);
        first.extend_from_slice(&brush[..6]);
        p.rec(0x4008, 0x8000 | 0x0100, &first);
        p.rec(0x4008, 0x0100, &brush[6..]);
        p.rec(0x4030, 2, &lef(&[2.0])); // page: pixels × 2
        let mut fr = le32(&[0, 1]);
        fr.extend(lef(&[5.0, 5.0, 10.0, 10.0]));
        p.rec(0x400A, 0, &fr); // → device (10,10)-(30,30) red
        p.rec(0x4025, 0, &le32(&[1])); // Save
        p.rec(0x402D, 0, &lef(&[50.0, 0.0])); // translate
        let mut el = le32(&[0xFF00_8000]);
        for v in [0i16, 0, 20, 20] {
            el.extend_from_slice(&v.to_le_bytes());
        }
        p.rec(0x400E, 0xC000, &el); // green ellipse → device (100..140, 0..40)
        p.rec(0x4026, 0, &le32(&[1])); // Restore
        // Pen 1: 2 world units, blue.
        let mut pen = le32(&[GDIP_VERSION, 0, 0, 0]);
        pen.extend(lef(&[2.0]));
        pen.extend(le32(&[GDIP_VERSION, 0, 0xFF00_00FF]));
        p.rec(0x4008, 0x0201, &pen);
        // DrawLines with relative points: (0,40), (+60,0) (15-bit form)
        let mut dl = le32(&[2]);
        dl.extend_from_slice(&[0x00, 0x28, 0x80, 0x3C, 0x00]);
        p.rec(0x400D, 0x0800 | 1, &dl); // → device (0..120, 80)
        // Region 2: rect(100,50,40,20) XOR rect(120,50,40,20)
        let mut rg = le32(&[GDIP_VERSION, 3, 3, 0x1000_0000]);
        rg.extend(lef(&[100.0, 50.0, 40.0, 20.0]));
        rg.extend(le32(&[0x1000_0000]));
        rg.extend(lef(&[120.0, 50.0, 40.0, 20.0]));
        p.rec(0x4008, 0x0402, &rg);
        p.rec(0x4013, 0x8000 | 2, &le32(&[0xFFFF_00FF])); // magenta
        // Clip to world (0,80,50,20); a wider black rect only shows inside.
        p.rec(0x4032, 0, &lef(&[0.0, 80.0, 50.0, 20.0]));
        let mut bl = le32(&[0xFF00_0000, 1]);
        bl.extend(lef(&[0.0, 80.0, 100.0, 20.0]));
        p.rec(0x400A, 0x8000, &bl);
        p.rec(0x4031, 0, &[]);
        // Container: src (0,0,20,10) → dst (100,80,40,20); cyan fill of src.
        let mut bc = lef(&[100.0, 80.0, 40.0, 20.0, 0.0, 0.0, 20.0, 10.0]);
        bc.extend(le32(&[7]));
        p.rec(0x4027, 2 << 8, &bc);
        let mut cy = le32(&[0xFF00_FFFF, 1]);
        cy.extend(lef(&[0.0, 0.0, 20.0, 10.0]));
        p.rec(0x400A, 0x8000, &cy);
        p.rec(0x4029, 0, &le32(&[7]));
        // Image 3: raw 2 × 1 32bpp ARGB (red, blue) → device (300..340, 0..20)
        let mut im = le32(&[GDIP_VERSION, 1, 2, 1, 8, 0x0026_200A, 0]);
        im.extend_from_slice(&[0, 0, 255, 255, 255, 0, 0, 255]);
        p.rec(0x4008, 0x0503, &im);
        let mut di = le32(&[u32::MAX, 2]);
        di.extend(lef(&[0.0, 0.0, 2.0, 1.0, 150.0, 0.0, 20.0, 10.0]));
        p.rec(0x401A, 3, &di);
        p.flush(&mut e);
        // GDI records outside a GetDC section are not played…
        e.ints(43, &[350, 40, 390, 60]);
        p.rec(0x4004, 0, &[]);
        p.flush(&mut e);
        // …but these are: a red GDI rectangle.
        e.ints(39, &[1, 0, 0x0000FF, 0]);
        e.ints(37, &[1]);
        e.ints(43, &[350, 0, 390, 30]);
        p.rec(0x4002, 0, &[]);
        p.flush(&mut e);
        e.build(400, 200)
    }

    #[test]
    fn metafile_emfplus_synthetic() {
        let img = render_emf(&plus_synthetic(), 400).expect("emf+");
        save(&img, "plus_synthetic.png");
        let at = |x: u32, y: u32| px(&img, x, y);
        assert_eq!(at(5, 150), [192, 192, 192, 255], "clear");
        assert!(is_red(at(20, 20)), "continued brush + page scale {:?}", at(20, 20));
        assert_eq!(at(35, 20), [192, 192, 192, 255]);
        let g = at(120, 20);
        assert!(g[1] > 100 && g[0] < 40, "translated ellipse {g:?}");
        assert_eq!(at(60, 20), [192, 192, 192, 255], "restored");
        let b = at(60, 80);
        assert!(b[2] > 200 && b[0] < 60, "relative points line {b:?}");
        let m = |p: [u8; 4]| p[0] > 200 && p[1] < 60 && p[2] > 200;
        assert!(m(at(220, 120)) && m(at(300, 120)), "region xor");
        assert_eq!(at(260, 120), [192, 192, 192, 255], "region xor hole");
        assert!(at(50, 180)[0] < 30, "clipped rect inside");
        assert_eq!(at(150, 180), [192, 192, 192, 255], "clipped rect outside");
        let c = at(260, 180);
        assert!(c[0] < 40 && c[1] > 200 && c[2] > 200, "container {c:?}");
        assert_eq!(at(195, 180), [192, 192, 192, 255], "container left");
        assert!(is_red(at(310, 10)), "bitmap red {:?}", at(310, 10));
        let bb = at(330, 10);
        assert!(bb[2] > 200 && bb[0] < 40, "bitmap blue {bb:?}");
        assert!(is_red(at(370, 15)), "GetDC section {:?}", at(370, 15));
        assert_eq!(count(&img, [345, 35, 395, 65], |p| p[0] < 150), 0, "GDI outside GetDC");
    }

    // ----- GDI gaps

    fn rgndata(rects: &[[i32; 4]]) -> Vec<u8> {
        let mut b = le32(&[32, 1, rects.len() as u32, (rects.len() * 16) as u32]);
        for v in [0i32, 0, 1000, 1000] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for r in rects {
            for v in r {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        b
    }

    /// A bottom-up 24-bit DIB of one row.
    fn dib_row(px: &[[u8; 3]]) -> (Vec<u8>, Vec<u8>) {
        let mut bmi = le32(&[40, px.len() as u32, 1]);
        bmi.extend_from_slice(&1u16.to_le_bytes());
        bmi.extend_from_slice(&24u16.to_le_bytes());
        bmi.extend_from_slice(&[0u8; 24]);
        let mut bits: Vec<u8> = px.iter().flat_map(|c| [c[2], c[1], c[0]]).collect();
        while !bits.len().is_multiple_of(4) {
            bits.push(0);
        }
        (bmi, bits)
    }

    #[test]
    fn metafile_emf_arc_direction() {
        let mut e = Emf::new();
        e.ints(39, &[1, 0, 0x0000FF, 0]).ints(37, &[1]).ints(37, &[0x8000_0008u32 as i32]);
        // y flipped by the world transform: logical north is screen up
        let x: Vec<u8> = lef(&[1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        e.rec(35, &x);
        // counter-clockwise in logical space = clockwise on screen: 3/4 pie
        e.ints(47, &[10, 90, 90, 10, 100, 50, 50, 100]);
        e.ints(57, &[2]);
        // clockwise in logical space = counter-clockwise on screen: 1/4 pie
        e.ints(47, &[110, 90, 190, 10, 200, 50, 150, 100]);
        let mut reset = lef(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        reset.extend(le32(&[1]));
        e.rec(36, &reset);
        // MM_TEXT, still clockwise: 3/4 pie (east → south → west → north)
        e.ints(47, &[210, 10, 290, 90, 300, 50, 250, 0]);
        let img = render_emf(&e.build(300, 100), 300).expect("emf");
        save(&img, "emf_arcs.png");
        let at = |x: u32, y: u32| px(&img, x, y);
        assert!(is_red(at(30, 70)) && !is_red(at(70, 30)), "flipped ccw");
        assert!(is_red(at(170, 30)) && !is_red(at(130, 70)), "flipped cw");
        assert!(is_red(at(230, 70)) && !is_red(at(270, 30)), "mm_text cw");
    }

    #[test]
    fn metafile_emf_rop2_regions_and_clip_offset() {
        let mut e = Emf::new();
        e.ints(37, &[0x8000_0008u32 as i32]); // null pen
        e.ints(37, &[0x8000_0004u32 as i32]); // black brush
        e.ints(43, &[0, 0, 50, 50]);
        e.ints(20, &[6]); // R2_NOT
        e.ints(43, &[25, 0, 75, 50]);
        e.ints(39, &[1, 0, 0x0000FF, 0]).ints(37, &[1]);
        e.ints(20, &[11]); // R2_NOP
        e.ints(43, &[0, 0, 120, 50]);
        e.ints(20, &[9]); // R2_MASKPEN: red AND white = red
        e.ints(43, &[80, 0, 120, 50]);
        e.ints(20, &[13]);
        // FRAMERGN 3 px of (10,60)-(50,100) with brush 1 (red)
        let mut fr = le32(&[0, 0, 0, 0]);
        let rd = rgndata(&[[10, 60, 50, 100]]);
        fr.extend(le32(&[rd.len() as u32, 1, 3, 3]));
        fr.extend(&rd);
        e.rec(72, &fr);
        // INVERTRGN (60,60)-(100,100) on white → black
        let mut iv = le32(&[0, 0, 0, 0]);
        let rd = rgndata(&[[60, 60, 100, 100]]);
        iv.extend(le32(&[rd.len() as u32]));
        iv.extend(&rd);
        e.rec(73, &iv);
        // clip (0,110)-(20,130) moved by (30,0) → only (30..50) filled
        e.ints(30, &[0, 110, 20, 130]);
        e.ints(26, &[30, 0]);
        e.ints(43, &[0, 110, 120, 130]);
        let img = render_emf(&e.build(120, 140), 140).expect("emf");
        save(&img, "emf_rop2.png");
        let at = |x: u32, y: u32| px(&img, x, y);
        assert_eq!(at(10, 25), [0, 0, 0, 255], "black");
        assert_eq!(at(37, 25), [255, 255, 255, 255], "R2_NOT on black");
        assert_eq!(at(62, 25), [0, 0, 0, 255], "R2_NOT on white");
        assert!(is_red(at(100, 25)), "R2_MASKPEN {:?}", at(100, 25));
        assert_eq!(at(77, 25), [255, 255, 255, 255], "R2_NOP");
        assert!(is_red(at(11, 80)) && is_red(at(48, 80)) && is_red(at(30, 61)), "frame");
        assert_eq!(at(30, 80), [255, 255, 255, 255], "frame inside");
        assert_eq!(at(80, 80), [0, 0, 0, 255], "inverted region");
        assert!(is_red(at(40, 120)), "offset clip {:?}", at(40, 120));
        assert_eq!(at(10, 120), [255, 255, 255, 255], "offset clip origin");
        assert_eq!(at(60, 120), [255, 255, 255, 255], "offset clip right");
    }

    #[test]
    fn metafile_emf_transparent_mask_plg_blt() {
        let mut e = Emf::new();
        e.ints(39, &[1, 0, 0xFF0000, 0]).ints(37, &[1]).ints(37, &[0x8000_0008u32 as i32]);
        e.ints(43, &[0, 0, 100, 100]); // blue background
        // TRANSPARENTBLT red|white, white keyed out, to (0,0)-(40,20)
        let (bmi, bits) = dib_row(&[[255, 0, 0], [255, 255, 255]]);
        let mut tb = le32(&[0, 0, 0, 0]);
        tb.extend(le32(&[0, 0, 40, 20, 0xFFFFFF, 0, 0]));
        tb.extend(lef(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        let off = 108u32;
        tb.extend(le32(&[0, 0, off, bmi.len() as u32, off + bmi.len() as u32, bits.len() as u32, 2, 1]));
        tb.extend(&bmi);
        tb.extend(&bits);
        e.rec(116, &tb);
        // MASKBLT 2 × 1 red with a mask (1, 0): only the left pixel, at (0,40)
        let (sbmi, sbits) = dib_row(&[[255, 0, 0], [255, 0, 0]]);
        let mut mbmi = le32(&[40, 2, 1]);
        mbmi.extend_from_slice(&1u16.to_le_bytes());
        mbmi.extend_from_slice(&1u16.to_le_bytes());
        mbmi.extend_from_slice(&[0u8; 24]);
        mbmi.extend(le32(&[0x000000, 0xFFFFFF]));
        let mbits = vec![0x80u8, 0, 0, 0];
        let mut mb = le32(&[0, 0, 0, 0]);
        mb.extend(le32(&[0, 40, 2, 1, 0xAACC_0020, 0, 0]));
        mb.extend(lef(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        let o1 = 128u32;
        let o2 = o1 + sbmi.len() as u32;
        let o3 = o2 + sbits.len() as u32;
        let o4 = o3 + mbmi.len() as u32;
        mb.extend(le32(&[0, 0, o1, sbmi.len() as u32, o2, sbits.len() as u32, 0, 0, 0]));
        mb.extend(le32(&[o3, mbmi.len() as u32, o4, mbits.len() as u32]));
        mb.extend(&sbmi);
        mb.extend(&sbits);
        mb.extend(&mbmi);
        mb.extend(&mbits);
        e.rec(78, &mb);
        // PLGBLT red|blue: source x runs down the screen, (60,10)..(60,50)
        let (pbmi, pbits) = dib_row(&[[255, 0, 0], [0, 255, 0]]);
        let mut pg = le32(&[0, 0, 0, 0]);
        pg.extend(le32(&[60, 10, 60, 50, 80, 10, 0, 0, 2, 1]));
        pg.extend(lef(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        let off = 140u32;
        pg.extend(le32(&[0, 0, off, pbmi.len() as u32, off + pbmi.len() as u32, pbits.len() as u32]));
        pg.extend(le32(&[0, 0, 0, 0, 0, 0, 0]));
        pg.extend(&pbmi);
        pg.extend(&pbits);
        e.rec(79, &pg);
        let img = render_emf(&e.build(100, 100), 100).expect("emf");
        save(&img, "emf_blts.png");
        let at = |x: u32, y: u32| px(&img, x, y);
        let blue = |p: [u8; 4]| p[2] > 200 && p[0] < 40 && p[1] < 40;
        assert!(is_red(at(10, 10)), "transparent blt {:?}", at(10, 10));
        assert!(blue(at(30, 10)), "keyed out {:?}", at(30, 10));
        // MaskBlt: 1 logical px = 1 output px here
        assert!(is_red(at(0, 40)), "mask fg {:?}", at(0, 40));
        assert!(blue(at(1, 40)), "mask bg {:?}", at(1, 40));
        assert!(is_red(at(70, 20)), "plg red {:?}", at(70, 20));
        let g = at(70, 40);
        assert!(g[1] > 200 && g[0] < 40, "plg green {g:?}");
    }

    #[test]
    fn metafile_emf_gradient_triangle() {
        let mut e = Emf::new();
        let mut g = le32(&[0, 0, 100, 100, 3, 1, 2]);
        for (x, y, c) in [(0i32, 0i32, [0xFF00u16, 0, 0]), (100, 0, [0, 0xFF00, 0]), (0, 100, [0, 0, 0xFF00])] {
            g.extend_from_slice(&x.to_le_bytes());
            g.extend_from_slice(&y.to_le_bytes());
            for v in [c[0], c[1], c[2], 0] {
                g.extend_from_slice(&v.to_le_bytes());
            }
        }
        g.extend(le32(&[0, 1, 2]));
        e.rec(118, &g);
        let img = render_emf(&e.build(100, 100), 100).expect("emf");
        save(&img, "emf_gradient.png");
        let (r, gr, b, mid) = (px(&img, 3, 3), px(&img, 92, 3), px(&img, 3, 92), px(&img, 33, 33));
        assert!(r[0] > 200 && r[1] < 40 && r[2] < 40, "{r:?}");
        assert!(gr[1] > 200 && gr[0] < 40, "{gr:?}");
        assert!(b[2] > 200 && b[0] < 40, "{b:?}");
        assert!(mid[..3].iter().all(|&c| (60..110).contains(&c)), "{mid:?}");
        assert_eq!(px(&img, 80, 80), [255, 255, 255, 255]);
    }

    #[test]
    fn metafile_wmf_rop2_frame_invert_offset() {
        let mut w = Wmf::new();
        w.rec(0x020C, &[100, 100]);
        let red = colorref_params(255, 0, 0);
        w.rec(0x02FC, &[0, red[0], red[1], 0]); // slot 0: red brush
        let mut rg = Vec::new();
        for v in [0i16, 6, 0, 0, 0, 1, 0, 10, 10, 50, 50, 2, 10, 50, 10, 50, 2] {
            rg.extend_from_slice(&v.to_le_bytes());
        }
        w.raw(0x06FF, &rg); // slot 1: region (10,10)-(50,50)
        w.rec(0x0429, &[1, 0, 3, 3]); // FRAMEREGION
        let mut rg2 = Vec::new();
        for v in [0i16, 6, 0, 0, 0, 1, 0, 60, 10, 90, 40, 2, 10, 40, 60, 90, 2] {
            rg2.extend_from_slice(&v.to_le_bytes());
        }
        w.raw(0x06FF, &rg2); // slot 2: (60,10)-(90,40)
        w.rec(0x012A, &[2]); // INVERTREGION → black
        w.rec(0x0416, &[80, 20, 60, 0]); // intersect clip (0,60)-(20,80)
        w.rec(0x0220, &[0, 30]); // offset by (30, 0)
        w.rec(0x012D, &[0]);
        w.rec(0x0104, &[11]); // R2_NOP: invisible
        w.rec(0x041B, &[100, 100, 0, 0]);
        w.rec(0x0104, &[13]);
        w.rec(0x041B, &[80, 100, 60, 0]); // only (30..50, 60..80) shows
        let img = render_wmf(&w.build(None), None, 100).expect("wmf");
        save(&img, "wmf_rop2.png");
        let at = |x: u32, y: u32| px(&img, x, y);
        assert!(is_red(at(11, 30)) && is_red(at(30, 48)), "frame");
        assert_eq!(at(30, 30), [255, 255, 255, 255]);
        assert_eq!(at(75, 25), [0, 0, 0, 255], "invert");
        assert!(is_red(at(40, 70)), "offset clip {:?}", at(40, 70));
        assert_eq!(at(10, 70), [255, 255, 255, 255]);
        assert_eq!(at(10, 90), [255, 255, 255, 255], "R2_NOP");
    }

    #[test]
    fn metafile_emfplus_metafile_image_and_driver_string() {
        // An EMF (20 × 10 px, left half red) embedded as an EMF+ image.
        let mut inner = Emf::new();
        inner.ints(39, &[1, 0, 0x0000FF, 0]).ints(37, &[1]).ints(37, &[0x8000_0008u32 as i32]);
        inner.ints(43, &[0, 0, 10, 10]);
        let inner = inner.build(20, 10);
        let mut e = Emf::new();
        let mut p = PlusRecs::new();
        p.header(false);
        let mut im = le32(&[GDIP_VERSION, 2, 3, inner.len() as u32]);
        im.extend(&inner);
        p.rec(0x4008, 0x0500, &im);
        let mut di = le32(&[u32::MAX, 2]);
        di.extend(lef(&[0.0, 0.0, 20.0, 10.0, 0.0, 0.0, 200.0, 100.0]));
        p.rec(0x401A, 0, &di);
        // Font 1: Arial 40 px; DrawDriverString "AB" (characters, one
        // position, advances from the font).
        let mut f = le32(&[GDIP_VERSION]);
        f.extend(lef(&[40.0]));
        f.extend(le32(&[2, 0, 0, 5]));
        for u in "Arial".encode_utf16() {
            f.extend_from_slice(&u.to_le_bytes());
        }
        p.rec(0x4008, 0x0601, &f);
        let mut ds = le32(&[0xFF00_0000, 1 | 4, 0, 2]);
        for u in "AB".encode_utf16() {
            ds.extend_from_slice(&u.to_le_bytes());
        }
        ds.extend(lef(&[10.0, 180.0, 0.0, 0.0]));
        p.rec(0x4036, 0x8001, &ds);
        p.flush(&mut e);
        let img = render_emf(&e.build(400, 200), 400).expect("emf+");
        save(&img, "plus_nested.png");
        assert!(is_red(px(&img, 50, 50)), "nested left {:?}", px(&img, 50, 50));
        assert_eq!(px(&img, 150, 50), [255, 255, 255, 255], "nested right");
        if have_fonts() {
            let n = dark_count(&img, 10, 145, 80, 182);
            assert!(n > 200, "driver string {n}");
            assert_eq!(dark_count(&img, 10, 182, 100, 200), 0, "baseline");
        }
    }

    #[test]
    fn metafile_emfplus_garbage_never_panics() {
        let mut seeds = vec![plus_synthetic()];
        for name in ["plus_basic.emf", "plus_extra.emf", "plus_units.emf"] {
            if let Some(d) = fixture(name) {
                seeds.push(d);
            }
        }
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for seed in &seeds {
            for len in (0..seed.len()).step_by((seed.len() / 40).max(1)) {
                let _ = render_emf(&seed[..len], 48);
            }
            for _ in 0..400 {
                let mut d = seed.clone();
                // Mutate past the EMF header so the EMF+ records get hit.
                for _ in 0..1 + rnd() % 8 {
                    let i = 88 + (rnd() as usize) % (d.len() - 88);
                    d[i] = match rnd() % 4 {
                        0 => 0xFF,
                        1 => 0,
                        _ => rnd() as u8,
                    };
                }
                let _ = render_emf(&d, 48);
            }
        }
    }
}
