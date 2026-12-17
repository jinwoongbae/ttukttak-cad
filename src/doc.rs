//! Drawing document: layers and entities in world space (WCS).
//!
//! Every entity is stored in 3D. A 2D drawing is simply geometry that lies
//! on the XY plane, so 2D and 3D share one model.

use glam::{DMat4, DVec3};
use std::sync::Arc;

/// RGB colour, 0..=255 per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const WHITE: Rgb = Rgb(255, 255, 255);

    pub fn to_f32(self) -> [f32; 3] {
        [self.0 as f32 / 255.0, self.1 as f32 / 255.0, self.2 as f32 / 255.0]
    }
}

/// A concrete colour: an AutoCAD Colour Index or true colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Aci(u8),
    Rgb(Rgb),
}

impl Color {
    pub fn rgb(self) -> Rgb {
        match self {
            Color::Aci(i) => aci(i),
            Color::Rgb(c) => c,
        }
    }

    /// Nearest ACI, for formats that only store an index.
    pub fn to_aci(self) -> u8 {
        match self {
            Color::Aci(i) => i,
            Color::Rgb(c) => nearest_aci(c),
        }
    }
}

/// Entity colour as DXF knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntColor {
    ByLayer,
    ByBlock,
    Color(Color),
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub color: Color,
    pub visible: bool,
    /// Linetype name; empty or "Continuous" draws solid.
    pub linetype: String,
}

impl Layer {
    pub fn new(name: &str, color: Color) -> Self {
        Layer { name: name.to_string(), color, visible: true, linetype: String::new() }
    }
}

/// A dash pattern: lengths in drawing units, positive = dash, negative =
/// gap, zero = dot.
#[derive(Clone, Debug, PartialEq)]
pub struct Linetype {
    pub name: String,
    pub desc: String,
    pub dashes: Vec<f64>,
}

/// One face of a mesh. A triangle repeats its third point as the fourth.
/// Bit i of `hidden` hides the edge pts[i] -> pts[(i + 1) % 4].
#[derive(Clone, Copy, Debug)]
pub struct MeshFace {
    pub pts: [DVec3; 4],
    pub hidden: u8,
}

impl MeshFace {
    pub fn quad(pts: [DVec3; 4]) -> Self {
        MeshFace { pts, hidden: 0 }
    }

    pub fn is_triangle(&self) -> bool {
        self.pts[3].distance_squared(self.pts[2]) < 1e-18
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PolyVertex {
    pub pos: DVec3,
    /// tan(included angle / 4) of the arc to the next vertex; 0 = straight,
    /// positive = counter-clockwise about the polyline normal.
    pub bulge: f64,
}

/// Single-line TEXT or multi-line MTEXT, in the plane of `normal`.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    /// Plain text; '\n' separates lines.
    pub text: String,
    /// Anchor point (WCS) the alignment refers to.
    pub pos: DVec3,
    pub normal: DVec3,
    /// Radians about `normal`, from the OCS X axis.
    pub rotation: f64,
    pub height: f64,
    /// Width factor.
    pub width: f64,
    /// Oblique angle, radians.
    pub oblique: f64,
    /// 0 left, 1 center, 2 right.
    pub halign: u8,
    /// TEXT: 0 baseline, 1 bottom, 2 middle, 3 top. MTEXT: 1 bottom, 2 middle, 3 top.
    pub valign: u8,
    /// MTEXT box width for word wrap; 0 = none.
    pub wrap: f64,
    /// Line spacing factor.
    pub spacing: f64,
    pub mtext: bool,
    /// Bit 2 = backwards, bit 4 = upside down.
    pub flags: u8,
    pub style: String,
    /// Font files of the style, copied here so layout needs no lookup.
    pub font: String,
    pub bigfont: String,
}

impl Text {
    pub fn new(text: String, pos: DVec3, height: f64, style: &TextStyle) -> Self {
        Text {
            text,
            pos,
            normal: DVec3::Z,
            rotation: 0.0,
            height,
            width: style.width,
            oblique: style.oblique,
            halign: 0,
            valign: 0,
            wrap: 0.0,
            spacing: 1.0,
            mtext: false,
            flags: 0,
            style: style.name.clone(),
            font: style.font.clone(),
            bigfont: style.bigfont.clone(),
        }
    }
}

/// Text style: font files and defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub name: String,
    pub font: String,
    pub bigfont: String,
    /// Fixed height; 0 = chosen per text.
    pub height: f64,
    pub width: f64,
    pub oblique: f64,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle { name: "Standard".into(), font: "txt".into(), bigfont: "whgtxt.shx".into(), height: 0.0, width: 1.0, oblique: 0.0 }
    }
}

/// Ellipse or elliptical arc (DXF ELLIPSE).
#[derive(Clone, Debug, PartialEq)]
pub struct Ellipse {
    pub center: DVec3,
    /// Centre to the end of the major axis.
    pub major: DVec3,
    /// Minor / major axis length.
    pub ratio: f64,
    /// Parameters (radians); start == end - TAU for a full ellipse.
    pub start: f64,
    pub end: f64,
    pub normal: DVec3,
}

impl Ellipse {
    pub fn minor(&self) -> DVec3 {
        self.normal.normalize_or(DVec3::Z).cross(self.major) * self.ratio
    }
    pub fn point(&self, t: f64) -> DVec3 {
        self.center + self.major * t.cos() + self.minor() * t.sin()
    }
    pub fn is_closed(&self) -> bool {
        (self.end - self.start - std::f64::consts::TAU).abs() < 1e-9 || (self.end - self.start).abs() < 1e-12
    }
    pub fn sweep(&self) -> f64 {
        if self.is_closed() { std::f64::consts::TAU } else { (self.end - self.start).rem_euclid(std::f64::consts::TAU) }
    }
}

/// NURBS curve (DXF SPLINE).
#[derive(Clone, Debug, PartialEq)]
pub struct Spline {
    pub degree: usize,
    pub knots: Vec<f64>,
    pub ctrl: Vec<DVec3>,
    /// Empty = all 1 (non-rational).
    pub weights: Vec<f64>,
    /// Used when there are no control points.
    pub fit: Vec<DVec3>,
    pub closed: bool,
}

/// One family of parallel dashed lines of a hatch pattern, in pattern
/// space (before the hatch's scale and angle).
#[derive(Clone, Debug, PartialEq)]
pub struct PatLine {
    pub angle: f64,
    pub base: glam::DVec2,
    /// Shift from one line to the next (absolute, not along the line).
    pub offset: glam::DVec2,
    /// Dash lengths: positive = draw, negative = gap, 0 = dot.
    pub dashes: Vec<f64>,
}

/// Hatch: boundary loops (even-odd) filled solid or with a pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Hatch {
    /// Closed loops, already tessellated, in WCS.
    pub loops: Vec<Vec<DVec3>>,
    pub normal: DVec3,
    pub pattern: String,
    pub solid: bool,
    pub lines: Vec<PatLine>,
    pub scale: f64,
    /// Radians, about `normal`.
    pub angle: f64,
    /// Where the pattern is anchored (WCS).
    pub origin: DVec3,
}

/// What a dimension measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DimKind {
    /// Distance along `angle` in the plane (horizontal, vertical, rotated).
    Linear,
    /// Distance from `a` to `b`.
    Aligned,
    /// Angle at `c` from ray c->a to ray c->b, on the side of `at`.
    Angular,
    /// Circle through `b` about `a`, across the centre.
    Diameter,
    /// From centre `a` to `b` on the circle.
    Radius,
}

impl DimKind {
    /// DXF dimension type (group 70, low bits).
    pub fn dxf(self) -> i64 {
        match self {
            DimKind::Linear => 0,
            DimKind::Aligned => 1,
            DimKind::Diameter => 3,
            DimKind::Radius => 4,
            DimKind::Angular => 5,
        }
    }
    pub fn from_dxf(v: i64) -> Option<Self> {
        Some(match v {
            0 => DimKind::Linear,
            1 => DimKind::Aligned,
            3 => DimKind::Diameter,
            4 => DimKind::Radius,
            5 => DimKind::Angular,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            DimKind::Linear => "선형 치수",
            DimKind::Aligned => "정렬 치수",
            DimKind::Angular => "각도 치수",
            DimKind::Diameter => "지름 치수",
            DimKind::Radius => "반지름 치수",
        }
    }
}

/// Dimension.
#[derive(Clone, Debug, PartialEq)]
pub struct Dim {
    pub kind: DimKind,
    /// The measured points (see `DimKind`).
    pub a: DVec3,
    pub b: DVec3,
    /// Vertex of an angular dimension.
    pub c: DVec3,
    /// Where the dimension line (or arc, or leader end) goes.
    pub at: DVec3,
    /// Measuring direction of a linear dimension.
    pub angle: f64,
    pub normal: DVec3,
    /// Replaces the measured value when not empty; "<>" stands for it.
    pub text: String,
    pub height: f64,
    pub style: String,
    pub font: String,
    pub bigfont: String,
}

/// What kind of ACIS object a solid was (DXF entity name).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SolidKind {
    Solid,
    Region,
    Body,
    /// A surface (EXTRUDEDSURFACE and the like): ACIS like a body.
    Surface,
}

impl SolidKind {
    pub fn dxf(self) -> &'static str {
        match self {
            SolidKind::Solid => "3DSOLID",
            SolidKind::Region => "REGION",
            SolidKind::Body | SolidKind::Surface => "BODY",
        }
    }
}

/// A 3D solid, region or body, as triangles (see `crate::acis`).
#[derive(Clone, Debug)]
pub struct Solid {
    pub kind: SolidKind,
    pub mesh: Arc<crate::acis::Tess>,
    /// The ACIS text it was read with (SAT lines), and how it has been
    /// moved since: written back as it came where that can be done.
    pub sat: Option<Arc<Vec<String>>>,
    pub moved: DMat4,
}

impl Solid {
    pub fn new(kind: SolidKind, mesh: crate::acis::Tess) -> Self {
        Solid { kind, mesh: Arc::new(mesh), sat: None, moved: DMat4::IDENTITY }
    }

    /// Enclosed volume (closed solids).
    pub fn volume(&self) -> f64 {
        let p = &self.mesh.pos;
        self.mesh.tris.iter().map(|t| p[t[0] as usize].dot(p[t[1] as usize].cross(p[t[2] as usize]))).sum::<f64>() / 6.0
    }

    /// Total face area.
    pub fn area(&self) -> f64 {
        let p = &self.mesh.pos;
        self.mesh.tris.iter().map(|t| (p[t[1] as usize] - p[t[0] as usize]).cross(p[t[2] as usize] - p[t[0] as usize]).length()).sum::<f64>() / 2.0
    }
}

/// A geometric tolerance frame (DXF TOLERANCE); see `crate::tolerance`.
#[derive(Clone, Debug)]
pub struct Tolerance {
    /// AutoCAD's code: `%%v` between cells, `^J` between rows.
    pub text: String,
    /// Middle of the left edge of the first row.
    pub pos: DVec3,
    /// Direction of the rows.
    pub dir: DVec3,
    pub normal: DVec3,
    /// Text height; rows are twice this.
    pub height: f64,
}

#[derive(Clone, Debug)]
pub enum Geom {
    Point(DVec3),
    Line(DVec3, DVec3),
    /// Full circle. `normal` is the plane normal (extrusion direction).
    Circle { center: DVec3, radius: f64, normal: DVec3 },
    /// Arc from `start` to `end` angle (radians, counter-clockwise) in the
    /// plane defined by `normal`, measured from that plane's X axis (OCS).
    Arc { center: DVec3, radius: f64, start: f64, end: f64, normal: DVec3 },
    /// Polyline whose vertices lie in the plane of `normal`.
    Polyline { verts: Vec<PolyVertex>, normal: DVec3, closed: bool },
    /// Faces: 3D faces, solids and polyface meshes.
    Mesh(Vec<MeshFace>),
    Text(Box<Text>),
    Ellipse(Box<Ellipse>),
    Spline(Box<Spline>),
    Hatch(Box<Hatch>),
    Dim(Box<Dim>),
    /// A placed block.
    Insert(Box<Insert>),
    /// An attribute definition (shown as its tag outside inserts).
    AttDef(Box<AttDef>),
    /// A construction line through `base` along `dir` (unit length),
    /// endless both ways, or one way from `base` for a ray.
    XLine { base: DVec3, dir: DVec3, ray: bool },
    /// A raster picture linked from a file (DXF IMAGE).
    Image(Box<Image>),
    /// An area painted in the background colour, hiding what was drawn
    /// before it (DXF WIPEOUT). A closed polygon, without its first point
    /// repeated.
    Wipeout(Vec<DVec3>),
    Tolerance(Box<Tolerance>),
    Solid(Box<Solid>),
    /// A window in a layout onto model space (VIEWPORT).
    Viewport(Box<Viewport>),
}

/// A layout's window onto model space: where it sits on the sheet and
/// which part of the model it shows, at what scale.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewport {
    /// Centre on the sheet, and the window's size there.
    pub center: DVec3,
    pub width: f64,
    pub height: f64,
    /// What it looks at: the target, the direction from the target to the
    /// eye, the centre of the view (in view coordinates) and how much model
    /// height fits in the window.
    pub target: DVec3,
    pub dir: DVec3,
    pub view_center: glam::DVec2,
    pub view_height: f64,
    /// Turn of the view, radians.
    pub twist: f64,
    pub on: bool,
    /// Layers hidden in this viewport only, by name.
    pub frozen: Vec<String>,
    /// A non-rectangular window: its outline on the sheet.
    pub clip: Option<Vec<glam::DVec2>>,
}

impl Viewport {
    /// Model space → sheet: the model as this window shows it, flattened
    /// onto the sheet (a hair below it, so the sheet's own lines stay on top).
    pub fn model_to_sheet(&self) -> glam::DMat4 {
        use glam::{DMat4, DVec4};
        let dir = self.dir.normalize_or(DVec3::Z);
        let (ax, ay) = ocs_axes(dir);
        let s = self.height / self.view_height.max(1e-12);
        let (st, ct) = self.twist.sin_cos();
        // Rows of the linear part: twist applied to the view axes.
        let rx = ax * ct - ay * st;
        let ry = ax * st + ay * ct;
        let view = DMat4::from_cols(DVec4::new(rx.x, ry.x, 0.0, 0.0), DVec4::new(rx.y, ry.y, 0.0, 0.0), DVec4::new(rx.z, ry.z, 0.0, 0.0), DVec4::new(0.0, 0.0, 0.0, 1.0));
        DMat4::from_translation(self.center - DVec3::Z * 1e-3 * self.height.max(1.0))
            * DMat4::from_scale(DVec3::new(s, s, 0.0))
            * DMat4::from_translation(-self.view_center.extend(0.0))
            * view
            * DMat4::from_translation(-self.target)
    }
    /// The window's outline on the sheet: its clip, or its rectangle.
    pub fn outline(&self) -> Vec<DVec3> {
        match &self.clip {
            Some(c) => c.iter().map(|p| p.extend(self.center.z)).collect(),
            None => self.corners().to_vec(),
        }
    }

    pub fn corners(&self) -> [DVec3; 4] {
        let (w, h) = (self.width / 2.0, self.height / 2.0);
        [self.center + DVec3::new(-w, -h, 0.0), self.center + DVec3::new(w, -h, 0.0), self.center + DVec3::new(w, h, 0.0), self.center + DVec3::new(-w, h, 0.0)]
    }
}

/// A layout (paper space sheet): its own entities, viewports among them.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub name: String,
    /// Tab position (1 = first sheet).
    pub order: i64,
    pub entities: Vec<Entity>,
    /// The sheet's drawable area, when the drawing says.
    pub limits: Option<(glam::DVec2, glam::DVec2)>,
}

/// A raster image: linked (the drawing names its file and where it lies)
/// or, from a pasted OLE object, carried in the drawing itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// The file as the drawing names it; found next to the drawing too.
    pub path: String,
    /// Lower-left corner of the picture.
    pub pos: DVec3,
    /// One pixel along the picture's width, and one pixel up it.
    pub u: DVec3,
    pub v: DVec3,
    /// Width and height in pixels.
    pub size: [f64; 2],
    /// Shown part, a polygon in pixel coordinates (DXF: from the top-left
    /// pixel's centre, y down); `None` = all of it.
    pub clip: Option<Vec<glam::DVec2>>,
    /// A pasted OLE object (OLE2FRAME) this picture shows; saved back as
    /// one. `path` is empty then.
    pub ole: Option<std::sync::Arc<crate::ole::Ole>>,
    /// A PDF/DWF/DGN underlay this picture shows a page of; saved back as
    /// one. `path` is empty then.
    pub underlay: Option<std::sync::Arc<crate::underlay::Underlay>>,
}

impl Image {
    /// The picture carried with the drawing (pasted OLE object, rendered
    /// underlay page) and a key for it, instead of a linked file.
    pub fn embedded(&self) -> Option<(u64, std::sync::Arc<image::RgbaImage>)> {
        if let Some(o) = &self.ole {
            return o.picture.clone().map(|p| (o.id, p));
        }
        self.underlay.as_ref().and_then(|u| u.picture.clone().map(|p| (u.id, p)))
    }
    /// A point given in pixel coordinates, in the drawing.
    pub fn at(&self, p: glam::DVec2) -> DVec3 {
        self.pos + self.u * (p.x + 0.5) + self.v * (self.size[1] - p.y - 0.5)
    }
    /// The shown outline in pixel coordinates, as a polygon.
    pub fn clip_pixels(&self) -> Vec<glam::DVec2> {
        use glam::DVec2;
        let (w, h) = (self.size[0], self.size[1]);
        let rect = |a: DVec2, b: DVec2| vec![DVec2::new(a.x, a.y), DVec2::new(b.x, a.y), DVec2::new(b.x, b.y), DVec2::new(a.x, b.y)];
        match &self.clip {
            Some(c) if c.len() == 2 => rect(c[0].min(c[1]), c[0].max(c[1])),
            Some(c) if c.len() >= 3 => {
                let mut c = c.clone();
                if c.len() > 3 && c.first() == c.last() {
                    c.pop();
                }
                c
            }
            _ => rect(DVec2::splat(-0.5), DVec2::new(w - 0.5, h - 0.5)),
        }
    }
    /// The shown outline in the drawing.
    pub fn outline(&self) -> Vec<DVec3> {
        self.clip_pixels().into_iter().map(|p| self.at(p)).collect()
    }
    /// Texture coordinates (0..1, from the top-left) of a pixel point.
    pub fn uv(&self, p: glam::DVec2) -> [f32; 2] {
        [((p.x + 0.5) / self.size[0]) as f32, ((p.y + 0.5) / self.size[1]) as f32]
    }
}

/// A named group of entities, placed by inserts. Shared: changing a
/// definition means replacing it in the document and in every insert.
#[derive(Debug)]
pub struct Block {
    pub name: String,
    /// The point of the block that lands on an insert's position.
    pub base: DVec3,
    /// In block coordinates. Layer 0 and BYBLOCK take the insert's.
    pub ents: Vec<Entity>,
    /// A dynamic block's visibility states: which entities each shows.
    pub vis: Option<Arc<Visibility>>,
    /// For a dynamic block's frozen copy (AutoCAD's "*U" blocks), the
    /// dynamic block it was made from.
    pub source: Option<Arc<Block>>,
}

impl Block {
    pub fn new(name: impl Into<String>, base: DVec3, ents: Vec<Entity>) -> Self {
        Block { name: name.into(), base, ents, vis: None, source: None }
    }
}

/// Visibility states of a dynamic block (BLOCKVISIBILITYPARAMETER).
#[derive(Debug)]
pub struct Visibility {
    /// What the parameter is called, e.g. "가시성1".
    pub name: String,
    pub states: Vec<String>,
    /// Per state, per entity of the block: whether it shows.
    pub shown: Vec<Vec<bool>>,
}

/// A labelled text carried by an insert (title block fields and the like).
#[derive(Clone, Debug)]
pub struct Attrib {
    pub tag: String,
    /// In world coordinates.
    pub text: Text,
    /// Kept with the insert but not drawn.
    pub invisible: bool,
}

/// Attribute flags (DXF group 70).
pub const ATT_INVISIBLE: u8 = 1;
pub const ATT_CONSTANT: u8 = 2;

/// An attribute definition inside a block: each insert of the block
/// carries a value for `tag`, placed and styled like `text`.
#[derive(Clone, Debug)]
pub struct AttDef {
    pub tag: String,
    /// Asked when inserting.
    pub prompt: String,
    /// `text.text` is the default value.
    pub text: Text,
    pub flags: u8,
}

impl AttDef {
    pub fn constant(&self) -> bool {
        self.flags & ATT_CONSTANT != 0
    }

    /// What the definition looks like on its own: its tag.
    pub fn tag_text(&self) -> Text {
        let mut t = self.text.clone();
        t.text = if self.tag.is_empty() { "?".into() } else { self.tag.clone() };
        t
    }
}

#[derive(Clone, Debug)]
pub struct Insert {
    pub block: Arc<Block>,
    /// Where the block's base point goes (WCS).
    pub pos: DVec3,
    pub scale: DVec3,
    /// Radians, about `normal`.
    pub rotation: f64,
    pub normal: DVec3,
    pub attribs: Vec<Attrib>,
    /// Visibility state, when the block has them.
    pub state: usize,
}

impl Insert {
    pub fn new(block: Arc<Block>, pos: DVec3) -> Self {
        Insert { block, pos, scale: DVec3::ONE, rotation: 0.0, normal: DVec3::Z, attribs: Vec::new(), state: 0 }
    }

    /// The block's entities this insert shows (all, unless the block has
    /// visibility states).
    pub fn shown(&self) -> impl Iterator<Item = &Entity> {
        let shown = self.block.vis.as_ref().and_then(|v| v.shown.get(self.state.min(v.shown.len().saturating_sub(1))));
        self.block.ents.iter().enumerate().filter(move |(k, _)| shown.is_none_or(|s| s.get(*k).copied().unwrap_or(true))).map(|(_, e)| e)
    }

    /// Block coordinates -> world.
    pub fn matrix(&self) -> DMat4 {
        let n = self.normal.normalize_or(DVec3::Z);
        let (ax, ay) = ocs_axes(n);
        let ocs = DMat4::from_cols(ax.extend(0.0), ay.extend(0.0), n.extend(0.0), glam::DVec4::W);
        DMat4::from_translation(self.pos) * ocs * DMat4::from_rotation_z(self.rotation) * DMat4::from_scale(self.scale) * DMat4::from_translation(-self.block.base)
    }
}

impl Geom {
    /// Korean display name of the entity type.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Geom::Viewport(_) => "뷰포트",
            Geom::Point(_) => "점",
            Geom::Line(..) => "선",
            Geom::Circle { .. } => "원",
            Geom::Arc { .. } => "호",
            Geom::Polyline { .. } => "폴리선",
            Geom::Mesh(f) if f.len() == 1 => "3D 면",
            Geom::Mesh(_) => "메쉬",
            Geom::Text(t) if t.mtext => "여러 줄 문자",
            Geom::Text(_) => "문자",
            Geom::Tolerance(_) => "기하 공차",
            Geom::Solid(s) => match s.kind {
                SolidKind::Solid => "3D 솔리드",
                SolidKind::Region => "영역",
                SolidKind::Body => "바디",
                SolidKind::Surface => "곡면",
            },
            Geom::Ellipse(e) if e.is_closed() => "타원",
            Geom::Ellipse(_) => "타원형 호",
            Geom::Spline(_) => "스플라인",
            Geom::Hatch(_) => "해치",
            Geom::Dim(d) => d.kind.name(),
            Geom::Insert(_) => "블록",
            Geom::AttDef(_) => "속성 정의",
            Geom::XLine { ray: false, .. } => "구성선",
            Geom::XLine { ray: true, .. } => "광선",
            Geom::Image(_) => "이미지",
            Geom::Wipeout(_) => "가림 영역",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entity {
    pub layer: usize,
    pub color: EntColor,
    pub geom: Geom,
    /// Linetype: empty = BYLAYER, "BYBLOCK", or a linetype's name.
    pub linetype: String,
    /// The entity's own linetype scale, on top of the drawing's.
    pub ltscale: f64,
}

impl Entity {
    pub fn new(layer: usize, color: EntColor, geom: Geom) -> Self {
        Entity { layer, color, geom, linetype: String::new(), ltscale: 1.0 }
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub layers: Vec<Layer>,
    pub entities: Vec<Entity>,
    /// Layer that new entities go on.
    pub current_layer: usize,
    pub styles: Vec<TextStyle>,
    /// Style and height of new text.
    pub current_style: usize,
    pub text_height: f64,
    /// Block definitions, inserted or not.
    pub blocks: Vec<Arc<Block>>,
    /// Linetypes the drawing defines (Continuous is implied).
    pub linetypes: Vec<Linetype>,
    /// Drawing-wide linetype scale ($LTSCALE).
    pub ltscale: f64,
    /// Folder of the drawing file, where linked images are also looked for.
    pub folder: Option<std::path::PathBuf>,
    /// Whether wipeouts and images show their outline.
    pub wipeout_frame: bool,
    pub image_frame: bool,
    /// The drawing's sheets, in tab order.
    pub layouts: Vec<Layout>,
    /// The sheet being shown, if not model space: its entities are then in
    /// `entities`, and the model's are set aside in `model_aside`.
    pub space: Option<usize>,
    pub model_aside: Vec<Entity>,
}

impl Default for Document {
    fn default() -> Self {
        Document {
            layers: vec![Layer::new("0", Color::Aci(7))],
            entities: Vec::new(),
            current_layer: 0,
            styles: vec![TextStyle::default()],
            current_style: 0,
            text_height: 2.5,
            blocks: Vec::new(),
            linetypes: Vec::new(),
            ltscale: 1.0,
            folder: None,
            wipeout_frame: true,
            image_frame: true,
            layouts: Vec::new(),
            space: None,
            model_aside: Vec::new(),
        }
    }
}

impl Document {
    /// Model space's entities, wherever they are kept just now.
    pub fn model_entities(&self) -> &[Entity] {
        if self.space.is_some() { &self.model_aside } else { &self.entities }
    }

    /// A sheet's entities, wherever they are kept just now.
    pub fn layout_entities(&self, k: usize) -> &[Entity] {
        if self.space == Some(k) { &self.entities } else { self.layouts.get(k).map_or(&[], |l| &l.entities) }
    }

    /// Every entity of every space: the one shown, and those set aside.
    pub fn all_entities(&self) -> impl Iterator<Item = &Entity> {
        self.entities.iter().chain(&self.model_aside).chain(self.layouts.iter().flat_map(|l| l.entities.iter()))
    }

    pub fn all_entities_mut(&mut self) -> impl Iterator<Item = &mut Entity> {
        self.entities.iter_mut().chain(self.model_aside.iter_mut()).chain(self.layouts.iter_mut().flat_map(|l| l.entities.iter_mut()))
    }

    /// Shows model space (`None`) or a sheet in `entities`.
    pub fn set_space(&mut self, to: Option<usize>) {
        if to == self.space || to.is_some_and(|k| k >= self.layouts.len()) {
            return;
        }
        // Back to model space first.
        if let Some(k) = self.space.take() {
            let model = std::mem::take(&mut self.model_aside);
            self.layouts[k].entities = std::mem::replace(&mut self.entities, model);
        }
        if let Some(k) = to {
            let sheet = std::mem::take(&mut self.layouts[k].entities);
            self.model_aside = std::mem::replace(&mut self.entities, sheet);
            self.space = Some(k);
        }
    }

    pub fn style(&self, name: &str) -> Option<&TextStyle> {
        self.styles.iter().find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// A height for new text and dimensions: what the drawing already
    /// uses, or a size that reads well at the drawing's scale.
    pub fn suggested_text_height(&self) -> f64 {
        let mut hs: Vec<f64> = self
            .entities
            .iter()
            .filter_map(|e| match &e.geom {
                Geom::Text(t) => Some(t.height),
                Geom::Dim(d) => Some(d.height),
                _ => None,
            })
            .collect();
        if !hs.is_empty() {
            hs.sort_by(f64::total_cmp);
            return hs[hs.len() / 2];
        }
        match self.bounds() {
            Some((lo, hi)) if (hi - lo).length() > 0.0 => {
                let v = (hi - lo).length() / 60.0;
                let p = 10f64.powf(v.log10().floor());
                [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * p).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs())).unwrap()
            }
            _ => self.text_height,
        }
    }

    pub fn current_text_style(&self) -> TextStyle {
        self.styles.get(self.current_style).cloned().unwrap_or_default()
    }

    /// Index of the layer called `name`, creating it if needed.
    pub fn block(&self, name: &str) -> Option<&Arc<Block>> {
        self.blocks.iter().find(|b| b.name.eq_ignore_ascii_case(name))
    }

    pub fn layer_index(&mut self, name: &str) -> usize {
        if let Some(i) = self.layers.iter().position(|l| l.name == name) {
            return i;
        }
        self.layers.push(Layer::new(name, Color::Aci(7)));
        self.layers.len() - 1
    }

    pub fn resolve_color(&self, e: &Entity) -> Rgb {
        match e.color {
            EntColor::Color(c) => c.rgb(),
            EntColor::ByLayer | EntColor::ByBlock => {
                self.layers.get(e.layer).map(|l| l.color.rgb()).unwrap_or(Rgb::WHITE)
            }
        }
    }

    pub fn linetype(&self, name: &str) -> Option<&Linetype> {
        self.linetypes.iter().find(|l| l.name.eq_ignore_ascii_case(name))
    }

    /// The dash pattern a linetype choice draws with, for an entity on
    /// `layer`; `None` draws solid. BYBLOCK outside a block is solid.
    pub fn pattern(&self, linetype: &str, layer: usize) -> Option<&[f64]> {
        let name = if linetype.is_empty() || linetype.eq_ignore_ascii_case("BYLAYER") {
            self.layers.get(layer).map_or("", |l| l.linetype.as_str())
        } else {
            linetype
        };
        let lt = self.linetype(name)?;
        (lt.dashes.len() >= 2).then_some(lt.dashes.as_slice())
    }

    /// Makes sure a linetype is defined, taking it from the built-in set.
    pub fn ensure_linetype(&mut self, name: &str) {
        if self.linetype(name).is_none()
            && let Some(lt) = crate::linetype::standard().into_iter().find(|l| l.name.eq_ignore_ascii_case(name))
        {
            self.linetypes.push(lt);
        }
    }

    pub fn is_visible(&self, idx: usize) -> bool {
        self.entities.get(idx).is_some_and(|e| self.layers.get(e.layer).is_some_and(|l| l.visible))
    }

    /// Axis-aligned bounds of all visible geometry, if any.
    pub fn bounds(&self) -> Option<(DVec3, DVec3)> {
        self.bounds_of(&self.entities)
    }

    /// Bounds of the model, wherever it is kept just now.
    pub fn model_bounds(&self) -> Option<(DVec3, DVec3)> {
        self.bounds_of(self.model_entities())
    }

    fn bounds_of(&self, ents: &[Entity]) -> Option<(DVec3, DVec3)> {
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        let mut any = false;
        for e in ents {
            if !self.layers.get(e.layer).is_some_and(|l| l.visible) {
                continue;
            }
            if let Some((a, b)) = geom_bounds(&e.geom) {
                lo = lo.min(a);
                hi = hi.max(b);
                any = true;
            }
        }
        any.then_some((lo, hi))
    }

    /// A fresh sheet name like "배치3".
    pub fn new_layout_name(&self) -> String {
        (1..).map(|i| format!("배치{i}")).find(|n| !self.layouts.iter().any(|l| l.name.eq_ignore_ascii_case(n))).unwrap()
    }

    /// A fresh layer name like "레이어1".
    pub fn new_layer_name(&self) -> String {
        (1..)
            .map(|i| format!("레이어{i}"))
            .find(|n| !self.layers.iter().any(|l| &l.name == n))
            .unwrap()
    }
}

pub fn geom_bounds(g: &Geom) -> Option<(DVec3, DVec3)> {
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    // Endless lines do not stretch the drawing: only their base counts.
    if let Geom::XLine { base, .. } = g {
        return Some((*base, *base));
    }
    // Empty text has no size, as in AutoCAD: a stray one far from the
    // drawing must not stretch "zoom extents" over empty space.
    if let Geom::Text(t) = g
        && t.text.is_empty()
    {
        return None;
    }
    let extra: Vec<DVec3> = match g {
        Geom::Text(t) => crate::text::layout(t).corners.to_vec(),
        Geom::AttDef(a) => crate::text::layout(&a.tag_text()).corners.to_vec(),
        Geom::Hatch(h) => h.loops.iter().flatten().copied().collect(),
        Geom::Dim(d) => crate::dim::layout(d).strokes.into_iter().flatten().collect(),
        Geom::Tolerance(t) => crate::tolerance::layout(t).corners.to_vec(),
        Geom::Solid(s) => s.mesh.pos.iter().chain(s.mesh.edges.iter().flatten()).copied().collect(),
        _ => Vec::new(),
    };
    if !extra.is_empty() || matches!(g, Geom::Text(_) | Geom::AttDef(_) | Geom::Hatch(_) | Geom::Dim(_) | Geom::Tolerance(_)) {
        for p in extra {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        return lo.x.is_finite().then_some((lo, hi));
    }
    for strip in crate::geom::strips(g) {
        for p in strip {
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    if let Geom::Point(p) = g {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    lo.x.is_finite().then_some((lo, hi))
}

/// DXF "arbitrary axis algorithm": the OCS X and Y axes for a plane normal.
pub fn ocs_axes(normal: DVec3) -> (DVec3, DVec3) {
    let n = normal.normalize_or(DVec3::Z);
    let ax = if n.x.abs() < 1.0 / 64.0 && n.y.abs() < 1.0 / 64.0 {
        DVec3::Y.cross(n)
    } else {
        DVec3::Z.cross(n)
    }
    .normalize();
    let ay = n.cross(ax).normalize();
    (ax, ay)
}

/// A world-space point on a circle/arc at `angle` radians.
pub fn point_on_circle(center: DVec3, radius: f64, normal: DVec3, angle: f64) -> DVec3 {
    let (ax, ay) = ocs_axes(normal);
    center + (ax * angle.cos() + ay * angle.sin()) * radius
}

/// AutoCAD Colour Index -> RGB.
pub fn aci(i: u8) -> Rgb {
    match i {
        1 => Rgb(255, 0, 0),
        2 => Rgb(255, 255, 0),
        3 => Rgb(0, 255, 0),
        4 => Rgb(0, 255, 255),
        5 => Rgb(0, 0, 255),
        6 => Rgb(255, 0, 255),
        8 => Rgb(128, 128, 128),
        9 => Rgb(192, 192, 192),
        10..=249 => {
            // 24 hues x 5 shades x (full, half saturation).
            let hue = ((i - 10) / 10) as f32 * 15.0;
            let k = (i - 10) % 10;
            let value = [1.0, 0.65, 0.5, 0.3, 0.15][(k / 2) as usize];
            let sat = if k.is_multiple_of(2) { 1.0 } else { 0.5 };
            hsv(hue, sat, value)
        }
        250..=255 => {
            let g = [51, 91, 132, 173, 214, 255][(i - 250) as usize];
            Rgb(g, g, g)
        }
        // 7 (and 0 / out of range): white on a dark background.
        _ => Rgb::WHITE,
    }
}

pub fn nearest_aci(c: Rgb) -> u8 {
    let d = |a: Rgb| {
        let (r, g, b) = (a.0 as i32 - c.0 as i32, a.1 as i32 - c.1 as i32, a.2 as i32 - c.2 as i32);
        r * r + g * g + b * b
    };
    (1..=255u8).min_by_key(|i| d(aci(*i))).unwrap()
}

fn hsv(h: f32, s: f32, v: f32) -> Rgb {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |f: f32| ((f + m) * 255.0).round() as u8;
    Rgb(to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_does_not_stretch_extents() {
        let st = TextStyle::default();
        let mut doc = Document::default();
        doc.entities.push(Entity::new(0, EntColor::ByLayer, Geom::Line(DVec3::new(100.0, 100.0, 0.0), DVec3::new(110.0, 105.0, 0.0))));
        // A blank text far away, as some drawings carry.
        doc.entities.push(Entity::new(0, EntColor::ByLayer, Geom::Text(Box::new(Text::new(String::new(), DVec3::new(-5000.0, -5000.0, 0.0), 2.5, &st)))));
        let (lo, hi) = doc.bounds().unwrap();
        assert_eq!((lo, hi), (DVec3::new(100.0, 100.0, 0.0), DVec3::new(110.0, 105.0, 0.0)));
        // Text that says something still counts.
        doc.entities.push(Entity::new(0, EntColor::ByLayer, Geom::Text(Box::new(Text::new("A".into(), DVec3::new(-50.0, 0.0, 0.0), 2.5, &st)))));
        assert!(doc.bounds().unwrap().0.x < -49.0);
    }
}
