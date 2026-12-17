//! Text: fonts and layout.
//!
//! Drawings name their fonts in text styles: usually an AutoCAD SHX font
//! (romans.shx) plus, in Korean drawings, an SHX "big font" for Hangul
//! (whgtxt.shx). Those files are not ours to ship, so they are used when
//! found next to the drawing or in a fonts folder, and a system TrueType
//! font (맑은 고딕) stands in for any glyph they cannot draw.
//!
//! Layout turns a `Text` into world-space strokes (SHX) and triangles
//! (TrueType), plus the box used for picking.

use crate::doc::{Text, ocs_axes};
use glam::{DVec2, DVec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------------------
// SHX

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShxKind {
    Shapes,
    Unifont,
    Bigfont,
}

pub struct ShxFont {
    pub kind: ShxKind,
    pub above: f64,
    /// Whether the file says how tall its letters are (shape 0 of a font);
    /// plain shape files do not, and their units are drawing units × size.
    pub has_header: bool,
    #[allow(dead_code)]
    pub below: f64,
    shapes: HashMap<u32, Vec<u8>>,
    /// Shape names (upper case) → numbers, for SHAPE entities.
    names: HashMap<String, u32>,
    glyphs: Mutex<HashMap<u32, Option<Arc<ShxGlyph>>>>,
}

/// A rendered shape in font units: polylines and the pen's end point.
pub struct ShxGlyph {
    pub strokes: Vec<Vec<DVec2>>,
    pub advance: f64,
}

fn u16le(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

/// Shape bytes after the NUL-terminated name.
fn strip_name(rec: &[u8]) -> Vec<u8> {
    match rec.iter().position(|&b| b == 0) {
        Some(n) => rec[n + 1..].to_vec(),
        None => rec.to_vec(),
    }
}

impl ShxFont {
    pub fn parse(data: &[u8]) -> Option<ShxFont> {
        let kind = if data.starts_with(b"AutoCAD-86 shapes 1.") {
            ShxKind::Shapes
        } else if data.starts_with(b"AutoCAD-86 unifont 1.0") {
            ShxKind::Unifont
        } else if data.starts_with(b"AutoCAD-86 bigfont 1.0") {
            ShxKind::Bigfont
        } else {
            return None;
        };
        let start = data.iter().position(|&b| b == 0x1a)? + 1;
        let mut shapes: HashMap<u32, Vec<u8>> = HashMap::new();
        let mut names: HashMap<String, u32> = HashMap::new();
        let (mut above, mut below) = (0.0, 0.0);
        match kind {
            ShxKind::Shapes => {
                let count = u16le(data, start + 4)? as usize;
                let mut idx = start + 6;
                let mut pos = idx + count * 4;
                for _ in 0..count {
                    let num = u16le(data, idx)? as u32;
                    let len = u16le(data, idx + 2)? as usize;
                    idx += 4;
                    let rec = data.get(pos..pos + len)?;
                    pos += len;
                    if let Some(n) = rec.iter().position(|&b| b == 0) {
                        names.insert(String::from_utf8_lossy(&rec[..n]).trim().to_uppercase(), num);
                    }
                    shapes.insert(num, strip_name(rec));
                }
                if let Some(info) = shapes.remove(&0) {
                    above = *info.first()? as f64;
                    below = info.get(1).copied().unwrap_or(0) as f64;
                }
            }
            ShxKind::Unifont => {
                // u32 count, u16 info length, then the info record:
                // name\0, above, below, modes, encoding, embed, 0.
                let mut pos = start + 6;
                let name_end = pos + data.get(pos..)?.iter().position(|&b| b == 0)?;
                above = *data.get(name_end + 1)? as f64;
                below = *data.get(name_end + 2)? as f64;
                pos = name_end + 7;
                while pos + 4 <= data.len() {
                    let num = u16le(data, pos)? as u32;
                    let len = u16le(data, pos + 2)? as usize;
                    pos += 4;
                    let Some(rec) = data.get(pos..pos + len) else { break };
                    pos += len;
                    shapes.insert(num, strip_name(rec));
                }
            }
            ShxKind::Bigfont => {
                // u16 index entries, u16 characters, u16 escape ranges,
                // ranges (u16 first, u16 last), then entries of
                // (u16 code, u16 length, u32 offset).
                let entries = u16le(data, start)? as usize;
                let ranges = u16le(data, start + 4)? as usize;
                let mut idx = start + 6 + ranges * 4;
                for _ in 0..entries {
                    let code = u16le(data, idx)? as u32;
                    let len = u16le(data, idx + 2)? as usize;
                    let off = u32::from_le_bytes(data.get(idx + 4..idx + 8)?.try_into().ok()?) as usize;
                    idx += 8;
                    if len == 0 {
                        continue;
                    }
                    if let Some(rec) = data.get(off..off + len) {
                        shapes.insert(code, strip_name(rec));
                    }
                }
                if let Some(info) = shapes.remove(&0) {
                    above = *info.first()? as f64;
                    below = info.get(1).copied().unwrap_or(0) as f64;
                }
            }
        }
        let has_header = above > 0.0;
        let mut font = ShxFont { kind, above, below, has_header, shapes, names, glyphs: Mutex::new(HashMap::new()) };
        if font.above <= 0.0 {
            // No metrics: measure a capital.
            font.above = font
                .glyph('A' as u32)
                .and_then(|g| g.strokes.iter().flatten().map(|p| p.y).reduce(f64::max))
                .filter(|h| *h > 0.0)
                .unwrap_or(1.0);
            font.glyphs.lock().unwrap().clear();
        }
        Some(font)
    }

    /// A shape by name, as SHAPE entities name them, or by number.
    pub fn shape(&self, name: &str) -> Option<Arc<ShxGlyph>> {
        let key = name.trim().to_uppercase();
        let code = self.names.get(&key).copied().or_else(|| key.parse().ok())?;
        self.glyph(code)
    }

    pub fn glyph(&self, code: u32) -> Option<Arc<ShxGlyph>> {
        if let Some(g) = self.glyphs.lock().unwrap().get(&code) {
            return g.clone();
        }
        let g = self.shapes.contains_key(&code).then(|| {
            let mut r = ShapeRenderer { font: self, pos: DVec2::ZERO, pen: true, scale: DVec2::ONE, strokes: Vec::new(), cur: Vec::new(), stack: Vec::new() };
            r.run(code, 0);
            r.flush();
            Arc::new(ShxGlyph { strokes: r.strokes, advance: r.pos.x })
        });
        self.glyphs.lock().unwrap().insert(code, g.clone());
        g
    }
}

const VEC_X: [f64; 16] = [1.0, 1.0, 1.0, 0.5, 0.0, -0.5, -1.0, -1.0, -1.0, -1.0, -1.0, -0.5, 0.0, 0.5, 1.0, 1.0];
const VEC_Y: [f64; 16] = [0.0, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.0, -0.5, -1.0, -1.0, -1.0, -1.0, -1.0, -0.5];

struct ShapeRenderer<'a> {
    font: &'a ShxFont,
    pos: DVec2,
    pen: bool,
    /// Vector length multiplier (codes 3/4) per axis.
    scale: DVec2,
    strokes: Vec<Vec<DVec2>>,
    cur: Vec<DVec2>,
    stack: Vec<DVec2>,
}

fn i8v(b: u8) -> f64 {
    b as i8 as f64
}

impl ShapeRenderer<'_> {
    fn flush(&mut self) {
        if self.cur.len() >= 2 {
            self.strokes.push(std::mem::take(&mut self.cur));
        }
        self.cur.clear();
    }

    fn move_to(&mut self, p: DVec2, draw: bool) {
        if draw && self.pen {
            if self.cur.is_empty() {
                self.cur.push(self.pos);
            }
            self.cur.push(p);
        } else if draw {
            self.flush();
        }
        if draw {
            self.pos = p;
        }
    }

    fn pen_up(&mut self) {
        self.pen = false;
        self.flush();
    }

    /// Arc about `c` from angle `a0` sweeping `sweep` radians.
    fn arc(&mut self, c: DVec2, r: DVec2, a0: f64, sweep: f64, draw: bool) {
        let n = ((sweep.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).max(2);
        for k in 1..=n {
            let a = a0 + sweep * k as f64 / n as f64;
            self.move_to(c + DVec2::new(a.cos() * r.x, a.sin() * r.y), draw);
        }
    }

    /// Bulge arc to `d` (displacement); `b` in -127..127.
    fn bulge(&mut self, d: DVec2, b: f64, draw: bool) {
        let end = self.pos + d;
        if b == 0.0 || d.length_squared() < 1e-18 {
            self.move_to(end, draw);
            return;
        }
        let bulge = b / 127.0;
        let sweep = 4.0 * bulge.atan();
        let chord = d.length();
        let r = chord / (2.0 * (sweep / 2.0).sin()).abs();
        let mid = self.pos + d * 0.5;
        let perp = DVec2::new(-d.y, d.x) / chord;
        // Centre distance from the chord midpoint along the left normal.
        let h = r * (sweep / 2.0).cos() * if sweep > 0.0 { 1.0 } else { -1.0 };
        let c = mid + perp * h;
        let a0 = (self.pos - c).to_angle();
        self.arc(c, DVec2::splat(r), a0, sweep, draw);
        self.pos = end;
    }

    fn run(&mut self, code: u32, depth: u32) {
        if depth > 8 {
            return;
        }
        let Some(bytes) = self.font.shapes.get(&code) else { return };
        let bytes = bytes.clone();
        let mut i = 0;
        let mut skip = false;
        let next = |i: &mut usize| -> u8 {
            let b = bytes.get(*i).copied().unwrap_or(0);
            *i += 1;
            b
        };
        self.pen = true;
        while i < bytes.len() {
            let c = next(&mut i);
            let draw = !skip;
            skip = false;
            match c {
                0 => break,
                1 => {
                    if draw {
                        self.pen = true;
                    }
                }
                2 => {
                    if draw {
                        self.pen_up();
                    }
                }
                3 => {
                    let f = next(&mut i) as f64;
                    if draw && f > 0.0 {
                        self.scale /= f;
                    }
                }
                4 => {
                    let f = next(&mut i) as f64;
                    if draw {
                        self.scale *= f;
                    }
                }
                5 => {
                    if draw && self.stack.len() < 16 {
                        self.stack.push(self.pos);
                    }
                }
                6 => {
                    if draw && let Some(p) = self.stack.pop() {
                        self.flush();
                        self.pos = p;
                    }
                }
                7 => {
                    let sub = match self.font.kind {
                        ShxKind::Shapes => next(&mut i) as u32,
                        ShxKind::Unifont => ((next(&mut i) as u32) << 8) | next(&mut i) as u32,
                        ShxKind::Bigfont => {
                            let b = next(&mut i);
                            if b == 0 {
                                // Extended big font: shape, origin and size.
                                let num = ((next(&mut i) as u32) << 8) | next(&mut i) as u32;
                                let (x, y, w, h) = (next(&mut i) as f64, next(&mut i) as f64, next(&mut i) as f64, next(&mut i) as f64);
                                if draw {
                                    let (save_pos, save_scale, save_pen) = (self.pos, self.scale, self.pen);
                                    self.flush();
                                    let a = self.font.above.max(1.0);
                                    self.pos = save_pos + DVec2::new(x, y) * save_scale;
                                    self.scale = DVec2::new(w / a, h / a) * save_scale;
                                    self.run(num, depth + 1);
                                    self.flush();
                                    self.pos = save_pos;
                                    self.scale = save_scale;
                                    self.pen = save_pen;
                                }
                                continue;
                            }
                            ((b as u32) << 8) | next(&mut i) as u32
                        }
                    };
                    if draw {
                        self.flush();
                        let pen = self.pen;
                        self.run(sub, depth + 1);
                        self.flush();
                        self.pen = pen;
                    }
                }
                8 => {
                    let d = DVec2::new(i8v(next(&mut i)), i8v(next(&mut i)));
                    let p = self.pos + d * self.scale;
                    self.move_to(p, draw);
                }
                9 => loop {
                    let d = DVec2::new(i8v(next(&mut i)), i8v(next(&mut i)));
                    if d == DVec2::ZERO || i >= bytes.len() {
                        break;
                    }
                    let p = self.pos + d * self.scale;
                    self.move_to(p, draw);
                },
                10 => {
                    let r = next(&mut i) as f64;
                    let spec = next(&mut i);
                    let (s, span, ccw) = octant_spec(spec);
                    let span = if span == 0 { 8 } else { span };
                    let a0 = s as f64 * std::f64::consts::FRAC_PI_4;
                    let sweep = span as f64 * std::f64::consts::FRAC_PI_4 * if ccw { 1.0 } else { -1.0 };
                    let rr = self.scale * r;
                    let c = self.pos - DVec2::new(a0.cos() * rr.x, a0.sin() * rr.y);
                    self.arc(c, rr, a0, sweep, draw);
                }
                11 => {
                    let so = next(&mut i) as f64;
                    let eo = next(&mut i) as f64;
                    let r = ((next(&mut i) as u32) << 8 | next(&mut i) as u32) as f64;
                    let (s, span, ccw) = octant_spec(next(&mut i));
                    let deg = std::f64::consts::FRAC_PI_4 / 256.0;
                    let span = if span == 0 { 8 } else { span } as f64;
                    let (a0, a1) = if ccw {
                        (s as f64 * std::f64::consts::FRAC_PI_4 + so * deg, (s as f64 + span - 1.0) * std::f64::consts::FRAC_PI_4 + eo * deg)
                    } else {
                        (s as f64 * std::f64::consts::FRAC_PI_4 - so * deg, (s as f64 - span + 1.0) * std::f64::consts::FRAC_PI_4 - eo * deg)
                    };
                    let rr = self.scale * r;
                    let c = self.pos - DVec2::new(a0.cos() * rr.x, a0.sin() * rr.y);
                    self.arc(c, rr, a0, a1 - a0, draw);
                }
                12 => {
                    let d = DVec2::new(i8v(next(&mut i)), i8v(next(&mut i)));
                    let b = i8v(next(&mut i));
                    self.bulge_scaled(d, b, draw);
                }
                13 => loop {
                    let d = DVec2::new(i8v(next(&mut i)), i8v(next(&mut i)));
                    if d == DVec2::ZERO || i >= bytes.len() {
                        break;
                    }
                    let b = i8v(next(&mut i));
                    self.bulge_scaled(d, b, draw);
                },
                14 => {
                    // Vertical text only: skip the next command.
                    skip = true;
                }
                15 => {}
                v => {
                    let dir = (v & 0x0f) as usize;
                    let len = (v >> 4) as f64;
                    let p = self.pos + DVec2::new(VEC_X[dir], VEC_Y[dir]) * len * self.scale;
                    self.move_to(p, draw);
                }
            }
        }
    }

    fn bulge_scaled(&mut self, d: DVec2, b: f64, draw: bool) {
        if self.pen && draw {
            self.bulge(d * self.scale, b, true);
        } else {
            self.move_to(self.pos + d * self.scale, draw);
        }
    }
}

/// Octant byte: sign = clockwise, high nibble start octant, low nibble span.
fn octant_spec(b: u8) -> (u8, u8, bool) {
    let ccw = b & 0x80 == 0;
    let s = b & 0x7f;
    ((s >> 4) & 7, s & 0x0f, ccw)
}

// ---------------------------------------------------------------------------
// TrueType

pub struct TtfFont {
    face: ttf_parser::Face<'static>,
    /// Font units per text-height unit for Latin and Hangul glyphs.
    latin_unit: f64,
    cjk_unit: f64,
    glyphs: Mutex<HashMap<char, Option<Arc<TtfGlyph>>>>,
}

pub struct TtfGlyph {
    /// Filled triangles in font units.
    pub tris: Vec<[DVec2; 3]>,
    pub advance: f64,
}

struct PathSink(lyon_tessellation::path::path::Builder, bool);

impl ttf_parser::OutlineBuilder for PathSink {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.1 {
            self.0.end(true);
        }
        self.0.begin(lyon_tessellation::math::point(x, y));
        self.1 = true;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(lyon_tessellation::math::point(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quadratic_bezier_to(lyon_tessellation::math::point(x1, y1), lyon_tessellation::math::point(x, y));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        use lyon_tessellation::math::point;
        self.0.cubic_bezier_to(point(x1, y1), point(x2, y2), point(x, y));
    }
    fn close(&mut self) {
        if self.1 {
            self.0.end(true);
            self.1 = false;
        }
    }
}

impl TtfFont {
    pub fn load(path: &Path) -> Option<TtfFont> {
        let data: &'static [u8] = Box::leak(std::fs::read(path).ok()?.into_boxed_slice());
        let face = ttf_parser::Face::parse(data, 0).ok()?;
        let mut f = TtfFont { face, latin_unit: 1.0, cjk_unit: 1.0, glyphs: Mutex::new(HashMap::new()) };
        let top = |c: char| {
            let id = f.face.glyph_index(c)?;
            f.face.glyph_bounding_box(id).map(|b| b.y_max as f64).filter(|h| *h > 0.0)
        };
        let em = f.face.units_per_em() as f64;
        f.latin_unit = f.face.capital_height().map(|h| h as f64).filter(|h| *h > 0.0).or_else(|| top('H')).unwrap_or(em * 0.7);
        f.cjk_unit = top('가').unwrap_or(f.latin_unit);
        Some(f)
    }

    pub fn has(&self, c: char) -> bool {
        self.face.glyph_index(c).is_some()
    }

    fn unit(&self, c: char) -> f64 {
        if is_wide(c) { self.cjk_unit } else { self.latin_unit }
    }

    pub fn glyph(&self, c: char) -> Option<Arc<TtfGlyph>> {
        if let Some(g) = self.glyphs.lock().unwrap().get(&c) {
            return g.clone();
        }
        let g = self.build(c).map(Arc::new);
        self.glyphs.lock().unwrap().insert(c, g.clone());
        g
    }

    fn build(&self, c: char) -> Option<TtfGlyph> {
        use lyon_tessellation::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers};
        let id = self.face.glyph_index(c)?;
        let advance = self.face.glyph_hor_advance(id).unwrap_or(0) as f64;
        let mut sink = PathSink(lyon_tessellation::path::Path::builder(), false);
        let mut tris = Vec::new();
        if self.face.outline_glyph(id, &mut sink).is_some() {
            if sink.1 {
                sink.0.end(true);
            }
            let path = sink.0.build();
            let mut buf: VertexBuffers<DVec2, u32> = VertexBuffers::new();
            let tol = self.face.units_per_em() as f32 / 600.0;
            let ok = FillTessellator::new()
                .tessellate_path(
                    &path,
                    &FillOptions::tolerance(tol).with_fill_rule(lyon_tessellation::FillRule::NonZero),
                    &mut BuffersBuilder::new(&mut buf, |v: FillVertex| DVec2::new(v.position().x as f64, v.position().y as f64)),
                )
                .is_ok();
            if ok {
                for t in buf.indices.as_chunks::<3>().0 {
                    tris.push([buf.vertices[t[0] as usize], buf.vertices[t[1] as usize], buf.vertices[t[2] as usize]]);
                }
            }
        }
        Some(TtfGlyph { tris, advance })
    }
}

/// Full-width characters: Hangul, CJK and their punctuation.
fn is_wide(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFF00..=0xFF60)
}

// ---------------------------------------------------------------------------
// Font registry

enum Loaded {
    Shx(Arc<ShxFont>),
    Ttf(Arc<TtfFont>),
}

#[derive(Default)]
struct Registry {
    dirs: Vec<PathBuf>,
    fonts: HashMap<String, Option<Arc<Loaded>>>,
    fallback: Option<Option<Arc<TtfFont>>>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry::default()))
}

/// Folders searched for SHX/TTF files named by text styles, besides the
/// built-in ones. Call when a drawing is opened (its folder goes first).
pub fn set_drawing_dir(dir: Option<&Path>) {
    let mut r = registry().lock().unwrap();
    let mut dirs = Vec::new();
    if let Some(d) = dir {
        dirs.push(d.to_path_buf());
        dirs.push(d.join("fonts"));
        dirs.push(d.join("Fonts"));
    }
    if dirs != r.dirs[..r.dirs.len().min(dirs.len())] || r.dirs.is_empty() {
        r.dirs = dirs;
        r.fonts.clear();
    }
}

/// The folder of the drawing being opened, as `set_drawing_dir` was told.
pub fn drawing_dir() -> Option<PathBuf> {
    registry().lock().unwrap().dirs.first().cloned()
}

/// Where users can drop SHX fonts so every drawing finds them.
pub fn user_font_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("ttukttak-cad").join("fonts"))
}

fn search_dirs(r: &Registry) -> Vec<PathBuf> {
    let mut v = r.dirs.clone();
    if let Some(d) = user_font_dir() {
        v.push(d);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(d) = exe.parent()
    {
        v.push(d.join("fonts"));
    }
    // AutoCAD and its viewers, when installed, ship the standard fonts.
    for root in ["C:\\Program Files\\Autodesk", "C:\\Program Files (x86)\\Autodesk"] {
        if let Ok(rd) = std::fs::read_dir(root) {
            for e in rd.flatten() {
                v.push(e.path().join("Fonts"));
            }
        }
    }
    if let Some(w) = std::env::var_os("WINDIR") {
        v.push(PathBuf::from(w).join("Fonts"));
    }
    v
}

fn find_file(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let file = Path::new(name).file_name()?.to_string_lossy().to_string();
    let has_ext = Path::new(&file).extension().is_some();
    let candidates: Vec<String> = if has_ext { vec![file.clone()] } else { vec![format!("{file}.shx"), format!("{file}.ttf"), file.clone()] };
    // An absolute path in the style that still exists.
    if Path::new(name).is_absolute() && Path::new(name).is_file() {
        return Some(PathBuf::from(name));
    }
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let entries: Vec<_> = rd.flatten().collect();
        for c in &candidates {
            if let Some(e) = entries.iter().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(c)) {
                return Some(e.path());
            }
        }
    }
    None
}

fn load_font(name: &str) -> Option<Arc<Loaded>> {
    let key = name.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    let dirs = {
        let r = registry().lock().unwrap();
        if let Some(f) = r.fonts.get(&key) {
            return f.clone();
        }
        search_dirs(&r)
    };
    let loaded = find_file(&dirs, name.trim()).and_then(|p| {
        let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if ext == "shx" {
            std::fs::read(&p).ok().and_then(|d| ShxFont::parse(&d)).map(|f| Arc::new(Loaded::Shx(Arc::new(f))))
        } else {
            TtfFont::load(&p).map(|f| Arc::new(Loaded::Ttf(Arc::new(f))))
        }
    });
    registry().lock().unwrap().fonts.insert(key, loaded.clone());
    loaded
}

fn fallback() -> Option<Arc<TtfFont>> {
    if let Some(f) = &registry().lock().unwrap().fallback {
        return f.clone();
    }
    let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let f = ["malgun.ttf", "gulim.ttc", "NotoSansKR-VF.ttf", "batang.ttc"]
        .iter()
        .find_map(|n| TtfFont::load(&windir.join("Fonts").join(n)))
        .map(Arc::new);
    registry().lock().unwrap().fallback = Some(f.clone());
    f
}

/// An SHX file of shapes (or a font), as a style names it.
pub fn shx(name: &str) -> Option<Arc<ShxFont>> {
    match load_font(name)?.as_ref() {
        Loaded::Shx(s) => Some(s.clone()),
        Loaded::Ttf(_) => None,
    }
}

/// Whether a font file named by a style can be found.
pub fn font_available(name: &str) -> bool {
    load_font(name).is_some()
}

// ---------------------------------------------------------------------------
// Layout

pub const LINE_SPACING: f64 = 5.0 / 3.0;

/// World-space result of laying out one text entity.
#[derive(Default, Clone)]
pub struct Layout {
    pub strokes: Vec<Vec<DVec3>>,
    pub tris: Vec<[DVec3; 3]>,
    /// Corners of the text box (counter-clockwise from bottom-left).
    pub corners: [DVec3; 4],
}

enum GlyphRef {
    Shx(Arc<ShxGlyph>, f64),
    Ttf(Arc<TtfGlyph>, f64),
    Space(f64),
}

impl GlyphRef {
    /// Advance in text-height units.
    fn advance(&self) -> f64 {
        match self {
            GlyphRef::Shx(g, s) => g.advance * s,
            GlyphRef::Ttf(g, s) => g.advance * s,
            GlyphRef::Space(a) => *a,
        }
    }
}

/// Code of `c` in a Korean big font (CP949 double-byte, lead byte high).
fn cp949_code(c: char) -> Option<u32> {
    let mut buf = [0u8; 4];
    let (bytes, _, bad) = encoding_rs::EUC_KR.encode(c.encode_utf8(&mut buf));
    (!bad && bytes.len() == 2).then(|| ((bytes[0] as u32) << 8) | bytes[1] as u32)
}

struct FontPair {
    main: Option<Arc<Loaded>>,
    big: Option<Arc<ShxFont>>,
    ttf: Option<Arc<TtfFont>>,
}

impl FontPair {
    fn new(font: &str, bigfont: &str) -> Self {
        let main = load_font(font);
        let big = load_font(bigfont).and_then(|l| match &*l {
            Loaded::Shx(s) => Some(s.clone()),
            _ => None,
        });
        FontPair { main, big, ttf: fallback() }
    }

    /// Glyph for `c`, scaled so 1.0 = text height.
    fn glyph(&self, c: char) -> GlyphRef {
        let shx_code = match c {
            '°' => Some(127),
            '±' => Some(128),
            '⌀' | 'Ø' => Some(129),
            c if (c as u32) < 127 => Some(c as u32),
            _ => None,
        };
        match self.main.as_deref() {
            Some(Loaded::Shx(f)) => {
                let code = match f.kind {
                    ShxKind::Unifont => Some(c as u32),
                    _ => shx_code,
                };
                if let Some(code) = code
                    && let Some(g) = f.glyph(code)
                {
                    return GlyphRef::Shx(g, 1.0 / f.above);
                }
            }
            Some(Loaded::Ttf(f)) => {
                if f.has(c)
                    && let Some(g) = f.glyph(c)
                {
                    return GlyphRef::Ttf(g, 1.0 / f.unit(c));
                }
            }
            None => {}
        }
        if let Some(b) = &self.big
            && let Some(code) = cp949_code(c)
            && let Some(g) = b.glyph(code)
        {
            return GlyphRef::Shx(g, 1.0 / b.above);
        }
        if let Some(f) = &self.ttf {
            let c2 = if c == '⌀' && !f.has(c) { 'Ø' } else { c };
            if let Some(g) = f.glyph(c2) {
                return GlyphRef::Ttf(g, 1.0 / f.unit(c2));
            }
        }
        GlyphRef::Space(if is_wide(c) { 1.0 } else { 0.6 })
    }
}

/// Lines of glyphs after word wrapping, in text-height units.
fn shape_lines(fonts: &FontPair, t: &Text) -> Vec<(Vec<(f64, GlyphRef, char)>, f64)> {
    let w = t.width.max(1e-6);
    let wrap = if t.wrap > 0.0 { t.wrap / t.height.max(1e-12) } else { f64::INFINITY };
    let mut out = Vec::new();
    for para in t.text.split('\n') {
        let mut line: Vec<(f64, GlyphRef, char)> = Vec::new();
        let mut x = 0.0;
        let mut last_break: Option<usize> = None;
        for c in para.chars() {
            let g = fonts.glyph(c);
            let adv = g.advance() * w;
            if x + adv > wrap && !line.is_empty() {
                // Break at the last space, or before this character.
                let cut = last_break.map(|b| b + 1).unwrap_or(line.len());
                let rest: Vec<(f64, GlyphRef, char)> = line.drain(cut..).collect();
                let width = line.iter().map(|(x, g, _)| x + g.advance() * w).fold(0.0, f64::max);
                out.push((std::mem::take(&mut line), width));
                let shift = rest.first().map(|r| r.0).unwrap_or(0.0);
                line = rest.into_iter().map(|(x, g, c)| (x - shift, g, c)).collect();
                x = line.last().map(|(x, g, _)| x + g.advance() * w).unwrap_or(0.0);
                last_break = None;
                if c == ' ' && line.is_empty() {
                    continue;
                }
            }
            if c == ' ' {
                last_break = Some(line.len());
            }
            line.push((x, g, c));
            x += adv;
        }
        out.push((line, x));
    }
    out
}

/// Baseline of the first line relative to the anchor, in height units.
fn first_baseline(t: &Text, n: f64, step: f64) -> f64 {
    if t.mtext {
        match t.valign {
            3 => -1.0,
            2 => -1.0 + ((n - 1.0) * step + 1.0) / 2.0,
            _ => (n - 1.0) * step,
        }
    } else {
        match t.valign {
            1 => 0.3,
            2 => -0.5,
            3 => -1.0,
            _ => 0.0,
        }
    }
}

fn frame(t: &Text) -> (DVec3, DVec3) {
    let (ox, oy) = ocs_axes(t.normal);
    let xdir = ox * t.rotation.cos() + oy * t.rotation.sin();
    (xdir, t.normal.normalize_or(DVec3::Z).cross(xdir))
}

/// Each displayed line with its left-baseline-relative anchor, for
/// writing formats without multi-line text: (text, point on the
/// baseline at the line's alignment position).
pub fn export_lines(t: &Text) -> Vec<(String, DVec3)> {
    let fonts = FontPair::new(&t.font, &t.bigfont);
    let lines = shape_lines(&fonts, t);
    let step = LINE_SPACING * t.spacing.max(0.25);
    let first = first_baseline(t, lines.len().max(1) as f64, step);
    let (_, ydir) = frame(t);
    lines
        .iter()
        .enumerate()
        .map(|(i, (g, _))| {
            let s: String = g.iter().map(|x| x.2).collect();
            (s.trim_end().to_string(), t.pos + ydir * (first - i as f64 * step) * t.height)
        })
        .collect()
}

pub fn layout(t: &Text) -> Layout {
    let fonts = FontPair::new(&t.font, &t.bigfont);
    let lines = shape_lines(&fonts, t);
    let h = t.height;
    let n = lines.len().max(1) as f64;
    let step = LINE_SPACING * t.spacing.max(0.25);
    let max_w = lines.iter().map(|l| l.1).fold(0.0, f64::max);
    let first_base = first_baseline(t, n, step);

    let (ox, oy) = ocs_axes(t.normal);
    let xdir = ox * t.rotation.cos() + oy * t.rotation.sin();
    let ydir = t.normal.normalize_or(DVec3::Z).cross(xdir);
    let shear = t.oblique.tan();
    let (fx, fy) = (if t.flags & 2 != 0 { -1.0 } else { 1.0 }, if t.flags & 4 != 0 { -1.0 } else { 1.0 });
    let to_world = |p: DVec2| {
        let p = DVec2::new((p.x + p.y * shear) * fx, p.y * fy) * h;
        t.pos + xdir * p.x + ydir * p.y
    };

    let mut out = Layout::default();
    let w = t.width;
    for (li, (glyphs, lw)) in lines.iter().enumerate() {
        let base_y = first_base - li as f64 * step;
        let x0 = match t.halign {
            1 => -lw / 2.0,
            2 => -lw,
            _ => 0.0,
        };
        for (x, g, _) in glyphs {
            let org = DVec2::new(x0 + x, base_y);
            match g {
                GlyphRef::Shx(g, s) => {
                    for st in &g.strokes {
                        out.strokes.push(st.iter().map(|p| to_world(org + DVec2::new(p.x * s * w, p.y * s))).collect());
                    }
                }
                GlyphRef::Ttf(g, s) => {
                    for tri in &g.tris {
                        out.tris.push(tri.map(|p| to_world(org + DVec2::new(p.x * s * w, p.y * s))));
                    }
                }
                GlyphRef::Space(_) => {}
            }
        }
    }
    let x0 = match t.halign {
        1 => -max_w / 2.0,
        2 => -max_w,
        _ => 0.0,
    };
    let x1 = x0 + max_w;
    let bottom = first_base - (n - 1.0) * step - 0.25;
    let top = first_base + 1.0;
    let x1 = if x1 - x0 < 0.3 { x0 + 0.3 } else { x1 };
    out.corners = [DVec2::new(x0, bottom), DVec2::new(x1, bottom), DVec2::new(x1, top), DVec2::new(x0, top)].map(|p| {
        // Box without the oblique shear, so it stays a rectangle.
        let p = DVec2::new(p.x * fx, p.y * fy) * h;
        t.pos + xdir * p.x + ydir * p.y
    });
    out
}

/// Width of a single line of text in drawing units, for fitting.
pub fn measure(t: &Text) -> f64 {
    let fonts = FontPair::new(&t.font, &t.bigfont);
    t.text.chars().map(|c| fonts.glyph(c).advance()).sum::<f64>() * t.width * t.height
}

// ---------------------------------------------------------------------------
// Text codes

/// TEXT control codes: %%d, %%p, %%c, %%%, %%nnn; %%u/%%o toggles dropped.
pub fn decode_text_codes(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '%' && it.peek() == Some(&'%') {
            it.next();
            match it.peek().copied() {
                Some('d' | 'D') => {
                    it.next();
                    out.push('°');
                }
                Some('p' | 'P') => {
                    it.next();
                    out.push('±');
                }
                Some('c' | 'C') => {
                    it.next();
                    out.push('⌀');
                }
                Some('%') => {
                    it.next();
                    out.push('%');
                }
                Some('u' | 'U' | 'o' | 'O' | 'k' | 'K') => {
                    it.next();
                }
                Some(d) if d.is_ascii_digit() => {
                    let mut n = String::new();
                    while n.len() < 3 && it.peek().is_some_and(|c| c.is_ascii_digit()) {
                        n.push(it.next().unwrap());
                    }
                    if let Some(ch) = n.parse::<u32>().ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                _ => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Inverse of `decode_text_codes` for the characters AutoCAD encodes.
pub fn encode_text_codes(s: &str) -> String {
    s.replace('%', "%%%").replace('°', "%%d").replace('±', "%%p").replace('⌀', "%%c")
}

/// MTEXT inline formatting -> plain text with '\n' paragraphs.
pub fn strip_mtext(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' | '}' => {}
            '\\' => match it.next() {
                Some('P') | Some('X') => out.push('\n'),
                Some('~') => out.push(' '),
                Some(e @ ('\\' | '{' | '}')) => out.push(e),
                Some('S') => {
                    // Stacked fraction: \Sup^down; or up/down or up#down.
                    let mut body = String::new();
                    for ch in it.by_ref() {
                        if ch == ';' {
                            break;
                        }
                        body.push(ch);
                    }
                    out.push_str(&body.replace(['^', '#'], "/"));
                }
                Some('U') if it.peek() == Some(&'+') => {
                    it.next();
                    let hex: String = (0..4).filter_map(|_| it.next()).collect();
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some('L' | 'l' | 'O' | 'o' | 'K' | 'k' | 'N') => {}
                Some(_) => {
                    // \f..; \H..; \W..; \C..; \T..; \Q..; \A..; \p..; etc.
                    for ch in it.by_ref() {
                        if ch == ';' {
                            break;
                        }
                    }
                }
                None => {}
            },
            '^' => match it.next() {
                Some('I') => out.push('\t'),
                Some('J') => out.push('\n'),
                Some(' ') => out.push('^'),
                Some(o) => out.push(o),
                None => {}
            },
            c => out.push(c),
        }
    }
    decode_text_codes(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny shapes file: 'A' is a vector up then right.
    fn tiny_font() -> Vec<u8> {
        let mut d = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
        let recs: Vec<(u16, Vec<u8>)> = vec![(0, b"T\0\x0a\x02\x00\x00".to_vec()), (65, b"A\0\xa4\xa0\x00".to_vec()), (66, b"B\0\x0a\x10\x02\x0a\x00".to_vec())];
        d.extend(0u16.to_le_bytes());
        d.extend(66u16.to_le_bytes());
        d.extend((recs.len() as u16).to_le_bytes());
        for (n, r) in &recs {
            d.extend(n.to_le_bytes());
            d.extend((r.len() as u16).to_le_bytes());
        }
        for (_, r) in &recs {
            d.extend(r);
        }
        d.extend(b"EOF");
        d
    }

    #[test]
    fn parses_and_renders_shapes() {
        let f = ShxFont::parse(&tiny_font()).unwrap();
        assert_eq!(f.above, 10.0);
        let a = f.glyph(65).unwrap();
        // 0xA4: length 10 up; 0xA0: length 10 right.
        assert_eq!(a.strokes, vec![vec![DVec2::ZERO, DVec2::new(0.0, 10.0), DVec2::new(10.0, 10.0)]]);
        assert_eq!(a.advance, 10.0);
        // Octant arc: radius 10, start octant 1, span 2, counter-clockwise.
        let b = f.glyph(66).unwrap();
        assert!(!b.strokes.is_empty());
    }

    #[test]
    fn decodes_codes() {
        assert_eq!(decode_text_codes("%%c100 %%d %%p5 50%%%"), "⌀100 ° ±5 50%");
        assert_eq!(strip_mtext("{\\fArial|b0;제목}\\P둘째 줄\\~끝 \\S1^2;"), "제목\n둘째 줄 끝 1/2");
        assert_eq!(cp949_code('가'), Some(0xB0A1));
    }
}
