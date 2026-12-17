//! OLE objects pasted into a drawing (OLE2FRAME): a logo from Paint, a
//! photo, a picture of a spreadsheet. The data is AutoCAD's 128-byte
//! header (the frame's corners) followed by an OLE compound file. We show
//! the picture it carries and write the data back unchanged on saving,
//! so AutoCAD gets the object it had.

use glam::DVec3;
use std::io::{Cursor, Read};
use std::sync::Arc;

/// AutoCAD's header before the compound file: a 2-byte mark, then the
/// frame's four corners (upper-left, upper-right, lower-right,
/// lower-left) as x, y, z doubles.
const HEADER: usize = 128;
const CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

pub struct Ole {
    /// The program it came from, as the drawing names it ("PBrush").
    pub class: String,
    /// DXF groups 70 (OLE version), 71 (link/embedded/static) and 72.
    pub version: i64,
    pub kind: i64,
    pub tilemode: i64,
    /// Everything group 310 carried, header included.
    pub raw: Vec<u8>,
    /// The picture inside, when one could be found and decoded.
    pub picture: Option<Arc<image::RgbaImage>>,
    /// Content hash: the renderer's texture key.
    pub id: u64,
}

impl std::fmt::Debug for Ole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = self.picture.as_ref().map(|p| p.dimensions());
        write!(f, "Ole {{ class: {:?}, bytes: {}, picture: {size:?} }}", self.class, self.raw.len())
    }
}

impl PartialEq for Ole {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.class == other.class && self.kind == other.kind && self.tilemode == other.tilemode
    }
}

impl Ole {
    pub fn new(class: String, version: i64, kind: i64, tilemode: i64, raw: Vec<u8>) -> Ole {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        raw.hash(&mut h);
        let picture = picture(&raw).map(Arc::new);
        Ole { class, version, kind, tilemode, raw, picture, id: h.finish() }
    }

    /// The data with the header's corners set to where the frame now is.
    pub fn with_corners(&self, corners: [DVec3; 4]) -> Vec<u8> {
        let mut out = self.raw.clone();
        if out.len() >= 2 + 12 * 8 && compound_at(&out) == Some(HEADER) {
            for (k, c) in corners.iter().enumerate() {
                for (j, v) in [c.x, c.y, c.z].into_iter().enumerate() {
                    let at = 2 + (k * 3 + j) * 8;
                    out[at..at + 8].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        out
    }
}

/// Where the compound file starts: after the header, or wherever its
/// signature is if a writer put something else first.
fn compound_at(raw: &[u8]) -> Option<usize> {
    if raw.get(HEADER..HEADER + 8) == Some(&CFB_MAGIC[..]) {
        return Some(HEADER);
    }
    raw.windows(8).position(|w| w == CFB_MAGIC)
}

/// The picture an OLE object carries: the object's own data when it is a
/// picture file (Paint's "\x01Ole10Native", a "CONTENTS" stream), else
/// the bitmap Windows cached for showing it ("\x02OlePres000").
pub fn picture(raw: &[u8]) -> Option<image::RgbaImage> {
    let at = compound_at(raw)?;
    let mut cf = cfb::CompoundFile::open(Cursor::new(&raw[at..])).ok()?;
    let mut streams: Vec<(String, std::path::PathBuf)> = cf.walk().filter(|e| e.is_stream()).map(|e| (e.name().to_string(), e.path().to_path_buf())).collect();
    // The object's own data first: it is the full picture.
    let rank = |n: &str| match n {
        "\u{1}Ole10Native" => 0,
        "CONTENTS" | "Contents" => 1,
        n if n.starts_with("\u{2}OlePres") => 2,
        _ => 3,
    };
    streams.sort_by_key(|(n, _)| rank(n));
    for (name, path) in streams {
        let mut data = Vec::new();
        if cf.open_stream(&path).ok()?.read_to_end(&mut data).is_err() {
            continue;
        }
        let found = if name.starts_with("\u{2}OlePres") { presentation(&data) } else { embedded_file(&data) };
        if let Some(img) = found {
            return Some(img);
        }
    }
    None
}

/// Longest side of a played metafile, in pixels.
const METAFILE_PX: u32 = 2048;

fn decode(bytes: &[u8]) -> Option<image::RgbaImage> {
    if is_emf(bytes) {
        return crate::metafile::render_emf(bytes, METAFILE_PX);
    }
    if bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        return crate::metafile::render_wmf(bytes, None, METAFILE_PX);
    }
    image::load_from_memory(bytes).ok().map(|i| i.to_rgba8())
}

/// An enhanced metafile: header record type 1, " EMF" at 40.
fn is_emf(b: &[u8]) -> bool {
    b.len() > 44 && b[..4] == [1, 0, 0, 0] && &b[40..44] == b" EMF"
}

/// A bare Windows metafile header: type 1 or 2, 9 words long.
fn is_wmf(b: &[u8]) -> bool {
    b.len() > 18 && matches!(b[0..2], [1, 0] | [2, 0]) && b[2..4] == [9, 0]
}

/// A picture file inside a stream: the stream itself, or (Ole10Native) after
/// its 4-byte length, or anywhere a picture file's signature shows, as in
/// packaged files.
fn embedded_file(data: &[u8]) -> Option<image::RgbaImage> {
    if let Some(img) = decode(data) {
        return Some(img);
    }
    if data.len() > 4 {
        let n = u32::from_le_bytes(data[..4].try_into().ok()?) as usize;
        if let Some(img) = data.get(4..4 + n.min(data.len() - 4)).and_then(decode) {
            return Some(img);
        }
    }
    let sigs: [&[u8]; 4] = [b"\x89PNG\r\n\x1a\n", b"\xFF\xD8\xFF", b"GIF8", b"BM"];
    for sig in sigs {
        let mut from = 0;
        while let Some(k) = data[from..].windows(sig.len()).position(|w| w == sig) {
            let at = from + k;
            if let Some(img) = decode(&data[at..]) {
                return Some(img);
            }
            from = at + 1;
        }
    }
    None
}

/// An OLE presentation stream holding a device-independent bitmap
/// (clipboard format CF_DIB = 8). Metafiles (Excel, Word) are not drawn.
fn presentation(data: &[u8]) -> Option<image::RgbaImage> {
    let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let mut at = 0;
    // Clipboard format: -1 then a standard format id, or a name.
    let format = match u32_at(at)? {
        0xFFFF_FFFF => {
            at += 8;
            u32_at(4)?
        }
        0 => return None,
        len => {
            at += 4 + len as usize;
            0
        }
    };
    // DIB, metafile picture or enhanced metafile.
    if !matches!(format, 3 | 8 | 14) {
        return None;
    }
    // Target device (its size counts its own 4 bytes), then aspect,
    // lindex, advf, reserved, width, height; then the data's size.
    at += (u32_at(at)? as usize).max(4);
    let (w, h) = (u32_at(at + 16)? as i32, u32_at(at + 20)? as i32);
    at += 4 * 6;
    let size = u32_at(at)? as usize;
    at += 4;
    let body = data.get(at..at + size.min(data.len().saturating_sub(at)))?;
    match format {
        8 => decode(&dib_to_bmp(body)?),
        14 => crate::metafile::render_emf(body, METAFILE_PX),
        _ => {
            // The metafile, sometimes behind the 8-byte METAFILEPICT head
            // (mapping mode, extent, handle).
            let wmf = if is_wmf(body) { body } else { body.get(8..).filter(|b| is_wmf(b))? };
            let hint = (w > 0 && h > 0).then_some((w, h));
            crate::metafile::render_wmf(wmf, hint, METAFILE_PX)
        }
    }
}

/// A packed DIB with a BMP file header in front, for the decoder.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let head = u32_at(0)? as usize;
    let bits = *dib.get(14)? as u32 | (*dib.get(15)? as u32) << 8;
    let compression = if head >= 40 { u32_at(16)? } else { 0 };
    let used = if head >= 40 { u32_at(32)? } else { 0 };
    let colours = if used > 0 { used } else if bits <= 8 { 1 << bits } else { 0 };
    let masks = if head == 40 && (compression == 3 || compression == 6) { 12 } else { 0 };
    let entry = if head == 12 { 3 } else { 4 };
    let offset = 14 + head + masks + colours as usize * entry;
    let mut out = Vec::with_capacity(14 + dib.len());
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A compound file with one stream, made by the cfb crate.
    fn compound(name: &str, data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut cf = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        cf.create_stream(format!("/{name}")).unwrap().write_all(data).unwrap();
        cf.flush().unwrap();
        cf.into_inner().into_inner()
    }

    fn bmp(w: u32, h: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(w, h, image::Rgb([0, 100, 200])).write_to(&mut out, image::ImageFormat::Bmp).unwrap();
        out.into_inner()
    }

    fn frame(cfb: Vec<u8>) -> Vec<u8> {
        let mut raw = vec![0x80, 0x55];
        raw.resize(HEADER, 0);
        raw.extend(cfb);
        raw
    }

    #[test]
    fn paint_picture_from_ole10native() {
        let file = bmp(30, 10);
        let mut native = (file.len() as u32).to_le_bytes().to_vec();
        native.extend(&file);
        let ole = Ole::new("PBrush".into(), 2, 2, 1, frame(compound("\u{1}Ole10Native", &native)));
        let p = ole.picture.as_ref().expect("picture");
        assert_eq!(p.dimensions(), (30, 10));
        assert_eq!(p.get_pixel(3, 3).0, [0, 100, 200, 255]);
    }

    #[test]
    fn cached_bitmap_from_presentation() {
        let file = bmp(8, 4);
        let dib = &file[14..];
        let mut pres = Vec::new();
        for v in [0xFFFF_FFFFu32, 8, 4, 1, 0xFFFF_FFFF, 2, 0, 1000, 500, dib.len() as u32] {
            pres.extend(v.to_le_bytes());
        }
        pres.extend(dib);
        let ole = Ole::new("Excel.Sheet.8".into(), 2, 2, 1, frame(compound("\u{2}OlePres000", &pres)));
        assert_eq!(ole.picture.as_ref().map(|p| p.dimensions()), Some((8, 4)));
    }

    #[test]
    fn metafile_presentations_are_played() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/metafile");
        let pres = |format: u32, body: &[u8]| {
            let mut p = Vec::new();
            for v in [0xFFFF_FFFFu32, format, 4, 1, 0xFFFF_FFFF, 2, 0, 20000, 10000, body.len() as u32] {
                p.extend(v.to_le_bytes());
            }
            p.extend(body);
            p
        };
        // An enhanced metafile (CF_ENHMETAFILE).
        let emf = std::fs::read(dir.join("gdi_table.emf")).unwrap();
        let ole = Ole::new("Excel.Sheet.8".into(), 2, 2, 1, frame(compound("\u{2}OlePres000", &pres(14, &emf))));
        let p = ole.picture.expect("emf picture");
        assert!(p.pixels().any(|px| px.0[0] < 100), "something drawn");
        // One drawn with GDI+ records only (EMF+).
        let plus = std::fs::read(dir.join("plus_basic.emf")).unwrap();
        let ole = Ole::new("Excel.Sheet.12".into(), 2, 2, 1, frame(compound("\u{2}OlePres000", &pres(14, &plus))));
        let p = ole.picture.expect("emf+ picture");
        assert!(p.pixels().any(|px| px.0[..3] != [255, 255, 255]), "not blank");
        // A metafile picture (CF_METAFILEPICT), bare and behind its head,
        // sized from the presentation's extent (2:1).
        let wmf = std::fs::read(dir.join("gdi_table.wmf")).unwrap();
        let bare = if wmf.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) { wmf[22..].to_vec() } else { wmf.clone() };
        let mut headed = vec![8, 0, 0, 0, 0x20, 0x4E, 0x10, 0x27];
        headed.extend(&bare);
        for body in [&bare, &headed] {
            let ole = Ole::new("Word.Document.8".into(), 2, 2, 1, frame(compound("\u{2}OlePres000", &pres(3, body))));
            let (w, h) = ole.picture.as_ref().expect("wmf picture").dimensions();
            assert!((w as f64 / h as f64 - 2.0).abs() < 0.05, "{w}x{h}");
        }
    }

    #[test]
    fn corners_are_rewritten_and_the_rest_kept() {
        let raw = frame(compound("\u{1}Ole10Native", b"nothing"));
        let ole = Ole::new("X".into(), 2, 2, 1, raw.clone());
        assert!(ole.picture.is_none());
        let c = [DVec3::new(1.0, 9.0, 0.0), DVec3::new(5.0, 9.0, 0.0), DVec3::new(5.0, 2.0, 0.0), DVec3::new(1.0, 2.0, 0.0)];
        let out = ole.with_corners(c);
        assert_eq!(out.len(), raw.len());
        assert_eq!(f64::from_le_bytes(out[2 + 3 * 8..2 + 4 * 8].try_into().unwrap()), 5.0);
        assert_eq!(f64::from_le_bytes(out[2 + 7 * 8..2 + 8 * 8].try_into().unwrap()), 2.0);
        assert_eq!(out[98..], raw[98..]);
    }

    #[test]
    fn read_moved_saved_and_read_again() {
        use crate::doc::{Document, EntColor, Entity, Geom};
        let file = bmp(40, 10);
        let mut native = (file.len() as u32).to_le_bytes().to_vec();
        native.extend(&file);
        let raw = frame(compound("\u{1}Ole10Native", &native));
        // A DXF with one OLE frame, 40 x 10 at (100, 200) .. (140, 210).
        let mut dxf = String::from("0\nSECTION\n2\nENTITIES\n0\nOLE2FRAME\n5\n2A\n8\n0\n100\nAcDbOle2Frame\n70\n2\n3\nPBrush\n10\n100\n20\n210\n30\n0\n11\n140\n21\n200\n31\n0\n71\n2\n72\n1\n");
        dxf += &format!("90\n{}\n", raw.len());
        for c in raw.chunks(127) {
            dxf += &format!("310\n{}\n", c.iter().map(|b| format!("{b:02X}")).collect::<String>());
        }
        dxf += "1\nOLE\n0\nENDSEC\n0\nEOF\n";
        let (doc, report) = crate::dxf::load(dxf.as_bytes()).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let Geom::Image(img) = &doc.entities[0].geom else { panic!() };
        assert_eq!(img.size, [40.0, 10.0]);
        assert_eq!(img.outline()[0], DVec3::new(100.0, 210.0, 0.0));
        assert!(img.ole.as_ref().unwrap().picture.is_some());

        // Moved by (5, -50), saved and read back: same object, new place.
        let mut moved = Document::default();
        let g = crate::geom::transform(&doc.entities[0].geom, &glam::DMat4::from_translation(DVec3::new(5.0, -50.0, 0.0)));
        moved.entities.push(Entity::new(0, EntColor::ByLayer, g));
        let (back, report) = crate::dxf::load(&crate::dxf_r2000::write(&moved)).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let Geom::Image(b) = &back.entities[0].geom else { panic!() };
        let o = b.ole.as_ref().unwrap();
        assert_eq!(o.class, "PBrush");
        assert_eq!((o.kind, o.tilemode), (2, 1));
        assert_eq!(o.raw[HEADER..], raw[HEADER..], "the object itself unchanged");
        assert_eq!(f64::from_le_bytes(o.raw[2..10].try_into().unwrap()), 105.0, "header corner moved");
        assert!(b.outline()[0].distance(DVec3::new(105.0, 160.0, 0.0)) < 1e-9);
        assert!(b.outline()[2].distance(DVec3::new(145.0, 150.0, 0.0)) < 1e-9);
    }
}
