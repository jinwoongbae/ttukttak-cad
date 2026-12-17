//! Underlays: a PDF (or DWF, DGN) page placed under the drawing
//! (PDFUNDERLAY and its PDFDEFINITION). The drawing keeps only where the
//! file is; the page is drawn from the file when the drawing is opened.
//! PDF pages are rendered with hayro; DWF and DGN files are kept and
//! written back but not drawn.

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Dwf,
    Dgn,
}

impl Kind {
    pub fn from_entity(name: &str) -> Option<Kind> {
        match name {
            "PDFUNDERLAY" => Some(Kind::Pdf),
            "DWFUNDERLAY" => Some(Kind::Dwf),
            "DGNUNDERLAY" => Some(Kind::Dgn),
            _ => None,
        }
    }
    pub fn entity(self) -> &'static str {
        match self {
            Kind::Pdf => "PDFUNDERLAY",
            Kind::Dwf => "DWFUNDERLAY",
            Kind::Dgn => "DGNUNDERLAY",
        }
    }
    pub fn definition(self) -> &'static str {
        match self {
            Kind::Pdf => "PDFDEFINITION",
            Kind::Dwf => "DWFDEFINITION",
            Kind::Dgn => "DGNDEFINITION",
        }
    }
    pub fn reference_class(self) -> &'static str {
        match self {
            Kind::Pdf => "AcDbPdfReference",
            Kind::Dwf => "AcDbDwfReference",
            Kind::Dgn => "AcDbDgnReference",
        }
    }
    pub fn definition_class(self) -> &'static str {
        match self {
            Kind::Pdf => "AcDbPdfDefinition",
            Kind::Dwf => "AcDbDwfDefinition",
            Kind::Dgn => "AcDbDgnDefinition",
        }
    }
    pub fn dictionary(self) -> &'static str {
        match self {
            Kind::Pdf => "ACAD_PDFDEFINITIONS",
            Kind::Dwf => "ACAD_DWFDEFINITIONS",
            Kind::Dgn => "ACAD_DGNDEFINITIONS",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pdf => "PDF",
            Kind::Dwf => "DWF",
            Kind::Dgn => "DGN",
        }
    }
}

pub struct Underlay {
    pub kind: Kind,
    /// The file and page (PDF: page number from 1, or its label) as the
    /// drawing names them.
    pub path: String,
    pub page: String,
    /// DXF group 280: 1 clip, 2 on, 4 monochrome, 8 adjust for background;
    /// 281 contrast, 282 fade.
    pub flags: i64,
    pub contrast: i64,
    pub fade: i64,
    /// The page at scale 1, in drawing units; the picture's pixels span it.
    pub page_size: [f64; 2],
    /// The page in PDF points (1/72 inch), for writing the scale back.
    pub page_points: [f64; 2],
    pub picture: Option<Arc<image::RgbaImage>>,
    pub id: u64,
}

impl std::fmt::Debug for Underlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Underlay {{ {:?} {:?} page {:?} }}", self.kind, self.path, self.page)
    }
}

impl PartialEq for Underlay {
    fn eq(&self, o: &Self) -> bool {
        self.kind == o.kind && self.path == o.path && self.page == o.page && self.flags == o.flags && self.contrast == o.contrast && self.fade == o.fade && self.page_size == o.page_size
    }
}

/// Where the file a drawing names is: as written, under the drawing's
/// folder by the same relative path, or there by name alone.
pub fn find_file(path: &str) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    let p = PathBuf::from(path.replace('/', "\\"));
    let mut tries = vec![p.clone()];
    if let Some(dir) = crate::text::drawing_dir() {
        if p.is_relative() {
            tries.push(dir.join(&p));
        }
        if let Some(name) = Path::new(&path.replace('\\', "/")).file_name() {
            tries.push(dir.join(name));
        }
    }
    tries.into_iter().find(|t| t.is_file())
}

/// A PDF page: its size in points and its picture, the longest side at
/// most `max_px` pixels, transparent where the page is empty.
pub fn render_pdf(data: Vec<u8>, page: &str, max_px: u32) -> Option<([f64; 2], image::RgbaImage)> {
    use hayro::hayro_interpret::InterpreterSettings;
    let pdf = hayro::hayro_syntax::Pdf::new(data).ok()?;
    let pages = pdf.pages();
    let index = page.trim().parse::<usize>().ok().filter(|n| *n >= 1).map_or(0, |n| n - 1);
    let p = pages.get(index).or_else(|| pages.first())?;
    let (w, h) = p.render_dimensions();
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let scale = (max_px as f32 / w.max(h)).min(8.0);
    let cache = hayro::RenderCache::new();
    let settings = hayro::PixmapSettings { x_scale: scale, y_scale: scale, bg_color: hayro::vello_cpu::color::palette::css::TRANSPARENT };
    let pix = hayro::render(p, &cache, &InterpreterSettings::default(), &hayro::RenderSettings::default(), &settings);
    let mut img = image::RgbaImage::from_raw(pix.width() as u32, pix.height() as u32, pix.data_as_u8_slice().to_vec())?;
    // Premultiplied alpha to straight.
    for px in img.pixels_mut() {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in 0..3 {
                px[c] = ((px[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Some(([w as f64, h as f64], img))
}

/// The picture as AutoCAD shows it: faded, grey, and with dark lines
/// turned light on a dark background when asked to adjust.
pub fn adjust(mut img: image::RgbaImage, flags: i64, fade: i64, dark_background: bool) -> image::RgbaImage {
    let keep = 1.0 - (fade.clamp(0, 80) as f32 / 100.0);
    for px in img.pixels_mut() {
        let [r, g, b, a] = px.0;
        let (mut r, mut g, mut b) = (r as f32, g as f32, b as f32);
        if flags & 4 != 0 {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            (r, g, b) = (l, l, l);
        }
        if flags & 8 != 0 && dark_background {
            // Lightness flipped, hue kept: black ink reads as white.
            let l = (r.max(g).max(b) + r.min(g).min(b)) / 2.0;
            let shift = 255.0 - 2.0 * l;
            (r, g, b) = ((r + shift).clamp(0.0, 255.0), (g + shift).clamp(0.0, 255.0), (b + shift).clamp(0.0, 255.0));
        }
        px.0 = [r as u8, g as u8, b as u8, (a as f32 * keep) as u8];
    }
    img
}

/// Inches in one drawing unit's worth, by $INSUNITS (unset: millimetres,
/// as Korean drawings are).
pub fn inch_in_units(insunits: i64) -> f64 {
    match insunits {
        1 => 1.0,
        2 => 1.0 / 12.0,
        3 => 1.0 / 63360.0,
        5 => 2.54,
        6 => 0.0254,
        7 => 0.0000254,
        8 => 1.0e6,
        9 => 1000.0,
        10 => 1.0 / 36.0,
        11 => 2.54e8,
        12 => 2.54e7,
        13 => 25400.0,
        14 => 0.254,
        15 => 0.00254,
        16 => 0.000254,
        _ => 25.4,
    }
}

impl Underlay {
    /// Reads the file the drawing names and sets up the picture. `None`
    /// size when the file cannot be read (then the page size is unknown).
    #[allow(clippy::too_many_arguments)]
    pub fn load(kind: Kind, path: String, page: String, flags: i64, contrast: i64, fade: i64, insunits: i64) -> Option<Underlay> {
        let file = find_file(&path)?;
        let data = std::fs::read(&file).ok()?;
        let (size, points, picture) = match kind {
            Kind::Pdf => {
                let (pts, img) = render_pdf(data, &page, 4096)?;
                let per_point = inch_in_units(insunits) / 72.0;
                ([pts[0] * per_point, pts[1] * per_point], pts, Some(Arc::new(adjust(img, flags, fade, true))))
            }
            Kind::Dwf | Kind::Dgn => return None,
        };
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (file.to_string_lossy(), &page, flags, fade).hash(&mut h);
        Some(Underlay { kind, path, page, flags, contrast, fade, page_size: size, page_points: points, picture, id: h.finish() })
    }

    /// One that can't be shown (DWF, DGN, a missing file): kept with its
    /// settings so saving writes it back, its page `size` (drawing units)
    /// only a guess for the frame.
    #[allow(clippy::too_many_arguments)]
    pub fn placeholder(kind: Kind, path: String, page: String, flags: i64, contrast: i64, fade: i64, insunits: i64, size: [f64; 2]) -> Underlay {
        let per_point = inch_in_units(insunits) / 72.0;
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&path, &page, "placeholder").hash(&mut h);
        Underlay { kind, path, page, flags, contrast, fade, page_size: size, page_points: [size[0] / per_point, size[1] / per_point], picture: None, id: h.finish() }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A one-page PDF, `w` × `h` points, with a filled red square at
    /// (10, 10)–(40, 40) from its lower left.
    pub(crate) fn pdf(w: u32, h: u32) -> Vec<u8> {
        let content = "1 0 0 rg 10 10 30 30 re f";
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R /Resources << >> >>"),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for off in offsets {
            out.extend(format!("{off:010} 00000 n \n").bytes());
        }
        out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
        out
    }

    #[test]
    fn renders_a_pdf_page() {
        let (size, img) = render_pdf(pdf(200, 100), "1", 400).unwrap();
        assert_eq!(size, [200.0, 100.0]);
        assert_eq!(img.dimensions(), (400, 200));
        // The square: red; elsewhere: empty.
        assert_eq!(img.get_pixel(50, 200 - 50).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(300, 50).0[3], 0);
    }

    #[test]
    fn dark_ink_turns_light_on_dark_backgrounds() {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        assert_eq!(adjust(img.clone(), 8, 0, true).get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(adjust(img.clone(), 0, 0, true).get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(adjust(img, 0, 50, true).get_pixel(0, 0).0[3], 127);
    }
}
