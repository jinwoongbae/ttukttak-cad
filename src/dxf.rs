//! ASCII DXF reader.
//!
//! Reads layers, blocks and the common 2D/3D entities. Block references
//! (INSERT) are expanded into world-space entities on load.

use crate::doc::{Color, Document, EntColor, Entity, Geom, Layer, MeshFace, PolyVertex, Rgb, Text, TextStyle, ocs_axes};
use crate::geom;
use glam::{DMat4, DVec2, DVec3};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Default)]
pub struct LoadReport {
    /// Entity type name -> how many were skipped because they are not supported yet.
    pub unsupported: BTreeMap<String, usize>,
    pub encoding: &'static str,
}

/// Why custom objects saved with no picture can't be shown, and what the
/// sender can do about it.
pub const NO_PICTURE_HINT: &str = "→ 보낸 쪽에 PROXYGRAPHICS를 1로 바꿔 다시 저장하거나, 일반 객체로 내보내 달라고 요청하세요 (EXPORTTOAUTOCAD, 天正: 图形导出).";

const NO_PICTURE: [&str; 2] = [" (그림 데이터 없음)", " (그림 데이터가 비어 있음)"];

impl LoadReport {
    /// What to tell the user after opening, each line with whether it is
    /// a problem (else advice): objects this program can't show yet, and
    /// custom objects saved with no picture, with what to do about them.
    pub fn messages(&self) -> Vec<(bool, String)> {
        let (blank, other): (Vec<_>, Vec<_>) = self.unsupported.iter().partition(|(k, _)| NO_PICTURE.iter().any(|s| k.ends_with(s)));
        let list = |v: &[(&String, &usize)]| v.iter().map(|(k, n)| format!("{} {n}개", NO_PICTURE.iter().fold(k.as_str(), |k, s| k.trim_end_matches(s)))).collect::<Vec<_>>().join(", ");
        let mut out = Vec::new();
        if !other.is_empty() {
            out.push((true, format!("아직 지원하지 않아 표시하지 못한 객체: {}", list(&other))));
        }
        if !blank.is_empty() {
            out.push((true, format!("그림 없이 저장되어 만든 프로그램 없이는 어디서도 보이지 않는 객체: {}", list(&blank))));
            out.push((false, NO_PICTURE_HINT.to_string()));
        }
        out
    }
}

/// One (group code, value) pair.
#[derive(Clone, Debug)]
struct Pair {
    code: i32,
    value: String,
}

impl Pair {
    fn f(&self) -> f64 {
        self.value.trim().parse().unwrap_or(0.0)
    }
    fn i(&self) -> i64 {
        self.value.trim().parse().unwrap_or(0)
    }
}

pub fn load(bytes: &[u8]) -> Result<(Document, LoadReport), String> {
    load_with(bytes, Extra::default())
}

/// A dynamic block's visibility parameter as stored: entity handles.
#[derive(Clone, Debug, Default)]
pub struct VisParam {
    pub name: String,
    /// Every entity the states switch on and off.
    pub all: Vec<String>,
    /// Each state's name and the entities it shows.
    pub states: Vec<(String, Vec<String>)>,
}

/// A handle as a lookup key: upper case, no leading zeros.
pub fn handle_key(h: &str) -> String {
    let h = h.trim().trim_start_matches('0').to_ascii_uppercase();
    if h.is_empty() { "0".into() } else { h }
}

/// ACIS data of a solid, read some other way than from its DXF groups.
#[derive(Clone, Debug)]
pub enum Acis {
    /// SAT text lines.
    Sat(Vec<String>),
    /// SAB binary, header included.
    Sab(Vec<u8>),
}

/// What the DWG converter leaves out of its DXF, got another way.
#[derive(Default)]
pub struct Extra {
    pub vis: Vec<VisParam>,
    /// Entity handle → its ACIS data.
    pub acis: HashMap<String, Acis>,
    /// Entity handle → the picture the DWG keeps of it (proxy graphics),
    /// for what can't be drawn otherwise.
    pub previews: HashMap<String, Vec<u8>>,
}

/// Like `load`, with what the DWG converter leaves out of its DXF.
pub fn load_with(bytes: &[u8], extra: Extra) -> Result<(Document, LoadReport), String> {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err("바이너리 DXF는 아직 지원하지 않습니다. ASCII DXF로 저장해 주세요.".into());
    }
    let (text, encoding) = decode(bytes);
    let text = unescape_unicode(text);
    let pairs = parse_pairs(&text)?;
    let mut report = LoadReport { encoding, ..Default::default() };
    let doc = build(&pairs, &mut report, extra);
    Ok((doc, report))
}

/// DXF before R2007 is stored in the drawing's ANSI code page; R2007+ is UTF-8.
fn decode(bytes: &[u8]) -> (String, &'static str) {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8");
    }
    // $DWGCODEPAGE is plain ASCII, so it can be found before decoding.
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]);
    let cp = head
        .find("$DWGCODEPAGE")
        .and_then(|i| head[i..].lines().nth(2))
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default();
    let enc = match cp.as_str() {
        "ANSI_932" => encoding_rs::SHIFT_JIS,
        "ANSI_936" => encoding_rs::GBK,
        "ANSI_950" => encoding_rs::BIG5,
        "ANSI_1252" => encoding_rs::WINDOWS_1252,
        "ANSI_1251" => encoding_rs::WINDOWS_1251,
        // Korean drawings (ANSI_949) and unknown pages: EUC-KR / CP949.
        _ => encoding_rs::EUC_KR,
    };
    let (s, _, _) = enc.decode(bytes);
    (s.into_owned(), enc.name())
}

/// `\U+XXXX` stands for a character the file's code page lacks.
fn unescape_unicode(s: String) -> String {
    if !s.contains("\\U+") && !s.contains("\\u+") {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find(['\\']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let hex = tail.get(3..7);
        let ok = (tail.starts_with("\\U+") || tail.starts_with("\\u+")) && hex.is_some_and(|h| h.chars().all(|c| c.is_ascii_hexdigit()));
        if let Some(c) = ok.then(|| char::from_u32(u32::from_str_radix(hex.unwrap(), 16).unwrap())).flatten() {
            out.push(c);
            rest = &tail[7..];
        } else {
            out.push('\\');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn parse_pairs(text: &str) -> Result<Vec<Pair>, String> {
    let mut lines = text.lines();
    let mut out = Vec::new();
    let mut line_no = 0usize;
    while let Some(code) = lines.next() {
        line_no += 1;
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        let code: i32 = code.parse().map_err(|_| format!("DXF {line_no}번째 줄: 그룹 코드가 숫자가 아닙니다 ({code:?})"))?;
        let value = lines.next().unwrap_or("").trim_end_matches('\r').to_string();
        line_no += 1;
        out.push(Pair { code, value });
    }
    Ok(out)
}

/// Raw entity: its type and group pairs, before interpretation.
#[derive(Clone, Debug)]
struct RawEnt {
    kind: String,
    pairs: Vec<Pair>,
}

impl RawEnt {
    fn get(&self, code: i32) -> Option<&Pair> {
        self.pairs.iter().find(|p| p.code == code)
    }
    fn f(&self, code: i32, default: f64) -> f64 {
        self.get(code).map(Pair::f).unwrap_or(default)
    }
    fn i(&self, code: i32, default: i64) -> i64 {
        self.get(code).map(Pair::i).unwrap_or(default)
    }
    fn s(&self, code: i32) -> Option<&str> {
        self.get(code).map(|p| p.value.trim())
    }
    fn v3(&self, base: i32) -> DVec3 {
        DVec3::new(self.f(base, 0.0), self.f(base + 10, 0.0), self.f(base + 20, 0.0))
    }
    fn normal(&self) -> DVec3 {
        DVec3::new(self.f(210, 0.0), self.f(220, 0.0), self.f(230, 1.0)).normalize_or(DVec3::Z)
    }
    fn color(&self) -> EntColor {
        if let Some(tc) = self.get(420) {
            let v = tc.i() as u32;
            return EntColor::Color(Color::Rgb(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)));
        }
        match self.i(62, 256) {
            0 => EntColor::ByBlock,
            256 => EntColor::ByLayer,
            c => EntColor::Color(Color::Aci(c.unsigned_abs().min(255) as u8)),
        }
    }
}

struct Block {
    base: DVec3,
    ents: Vec<RawEnt>,
}

/// Split a run of pairs into entities (each starts at a code-0 pair).
/// The outlines of the sheets' non-rectangular viewports (flag 0x10000),
/// from the entities they name (340), flattened.
fn viewport_clips(paper: &[RawEnt], blocks: &Blocks, ctx: &InsertCtx, doc: &mut Document, report: &mut LoadReport) -> HashMap<String, Vec<DVec2>> {
    let sheets: Vec<&RawEnt> = paper.iter().chain(blocks.raw.iter().filter(|(n, _)| n.to_uppercase().starts_with("*PAPER_SPACE")).flat_map(|(_, b)| b.ents.iter())).collect();
    let mut out = HashMap::new();
    for v in sheets.iter().filter(|e| e.kind == "VIEWPORT" && e.i(90, 0) & 0x10000 != 0) {
        let Some(h) = v.s(340).map(handle_key) else { continue };
        let Some(src) = sheets.iter().find(|e| e.s(5).map(handle_key).as_deref() == Some(h.as_str())) else { continue };
        let start = doc.entities.len();
        emit_all(std::slice::from_ref(*src), blocks, ctx, doc, report, None);
        let made = doc.entities.split_off(start);
        let pts: Vec<DVec2> = made.iter().flat_map(|e| crate::geom::strips(&e.geom)).max_by_key(|s| s.len()).unwrap_or_default().iter().map(|p| p.truncate()).collect();
        // Closed: drop the repeated first point.
        let mut pts = pts;
        if pts.len() > 1 && pts[0].distance(pts[pts.len() - 1]) < 1e-9 {
            pts.pop();
        }
        if pts.len() >= 3 {
            out.insert(h, pts);
        }
    }
    out
}

/// A LAYOUT object: name, tab order, block record handle, limits.
type LayoutObj = (String, i64, String, Option<(DVec2, DVec2)>);

fn split_entities(pairs: &[Pair]) -> Vec<RawEnt> {
    let mut out: Vec<RawEnt> = Vec::new();
    for p in pairs {
        if p.code == 0 {
            out.push(RawEnt { kind: p.value.trim().to_string(), pairs: Vec::new() });
        } else if let Some(e) = out.last_mut() {
            e.pairs.push(p.clone());
        }
    }
    out
}

fn build(pairs: &[Pair], report: &mut LoadReport, extra: Extra) -> Document {
    let Extra { mut vis, acis, previews } = extra;
    let mut doc = Document::default();
    doc.layer_index("0");
    let mut raw_blocks: HashMap<String, Block> = HashMap::new();
    let mut entities: Vec<RawEnt> = Vec::new();
    let mut image_files: HashMap<String, String> = HashMap::new();
    let mut underlay_defs: HashMap<String, (crate::underlay::Kind, String, String)> = HashMap::new();
    let mut insunits = 0;
    let mut classes: Vec<String> = Vec::new();
    // LAYOUT objects: name, tab order, block record handle, limits.
    let mut layout_objs: Vec<LayoutObj> = Vec::new();
    let mut tables = Tables::default();

    // Walk sections.
    let mut i = 0;
    while i < pairs.len() {
        if pairs[i].code == 0 && pairs[i].value.trim() == "SECTION" {
            let name = pairs.get(i + 1).map(|p| p.value.trim().to_string()).unwrap_or_default();
            let start = i + 2;
            let mut end = start;
            while end < pairs.len() && !(pairs[end].code == 0 && pairs[end].value.trim() == "ENDSEC") {
                end += 1;
            }
            let body = &pairs[start.min(end)..end];
            match name.as_str() {
                "TABLES" => tables = read_layers(body, &mut doc),
                // Custom object classes, numbered from 500 in this order.
                "CLASSES" => classes = split_entities(body).iter().filter(|c| c.kind == "CLASS").map(|c| c.s(1).unwrap_or("").trim().to_string()).collect(),
                "HEADER" => {
                    if let Some(k) = body.iter().position(|p| p.code == 9 && p.value.trim() == "$LTSCALE")
                        && let Some(v) = body.get(k + 1).filter(|p| p.code == 40)
                        && v.f() > 0.0
                    {
                        doc.ltscale = v.f();
                    }
                    if let Some(k) = body.iter().position(|p| p.code == 9 && p.value.trim() == "$INSUNITS")
                        && let Some(v) = body.get(k + 1).filter(|p| p.code == 70)
                    {
                        insunits = v.i();
                    }
                }
                "BLOCKS" => read_blocks(body, &mut raw_blocks),
                "ENTITIES" => entities = split_entities(body),
                "OBJECTS" => {
                    for o in split_entities(body) {
                        match o.kind.as_str() {
                            "IMAGEDEF" => {
                                if let (Some(h), Some(path)) = (o.s(5), o.s(1)) {
                                    image_files.insert(h.trim().to_uppercase(), path.to_string());
                                }
                            }
                            // Whether outlines show (frames).
                            "WIPEOUTVARIABLES" => doc.wipeout_frame = o.i(70, 1) != 0,
                            "RASTERVARIABLES" => doc.image_frame = o.i(70, 1) != 0,
                            "BLOCKVISIBILITYPARAMETER" => vis.push(read_visibility(&o)),
                            "LAYOUT" => {
                                // The layout's own groups follow its AcDbLayout marker.
                                let at = o.pairs.iter().position(|p| p.code == 100 && p.value.trim() == "AcDbLayout").unwrap_or(0);
                                let l = RawEnt { kind: "LAYOUT".into(), pairs: o.pairs[at..].to_vec() };
                                let limits = (l.get(10).is_some() && l.get(11).is_some()).then(|| (DVec2::new(l.f(10, 0.0), l.f(20, 0.0)), DVec2::new(l.f(11, 0.0), l.f(21, 0.0))));
                                if let (Some(name), Some(rec)) = (l.s(1), l.s(330)) {
                                    layout_objs.push((name.to_string(), l.i(71, 0), handle_key(rec), limits));
                                }
                            }
                            k @ ("PDFDEFINITION" | "DWFDEFINITION" | "DGNDEFINITION") => {
                                let kind = match k {
                                    "PDFDEFINITION" => crate::underlay::Kind::Pdf,
                                    "DWFDEFINITION" => crate::underlay::Kind::Dwf,
                                    _ => crate::underlay::Kind::Dgn,
                                };
                                if let Some(h) = o.s(5) {
                                    underlay_defs.insert(h.trim().to_uppercase(), (kind, o.s(1).unwrap_or("").to_string(), o.s(2).unwrap_or("").to_string()));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }

    // Frozen copies of dynamic blocks, by the name of what they came from.
    let rep_source: HashMap<String, String> = tables.rep_source.iter().filter_map(|(anon, h)| Some((anon.clone(), tables.record_names.get(h)?.clone()))).collect();
    vis.retain(|v| !v.states.is_empty());
    let mut blocks = Blocks { raw: raw_blocks, built: RefCell::new(HashMap::new()), building: RefCell::new(HashSet::new()), image_files, dim_text: tables.dim_text, acis, switched: vis.iter().flat_map(|v| v.all.iter().cloned()).collect(), vis, rep_source, shape_files: tables.shape_files, underlay_defs, insunits, layer_names: tables.layer_names.clone(), viewport_clips: HashMap::new(), classes, previews };
    let ctx = InsertCtx { m: DMat4::IDENTITY, layer: None, color: EntColor::ByLayer};
    // Model space, and the first sheet's entities (group 67), which share
    // the ENTITIES section; vertices and attributes go with their owner.
    let (mut model, mut paper): (Vec<RawEnt>, Vec<RawEnt>) = (Vec::new(), Vec::new());
    let mut on_paper = false;
    for e in entities {
        if !matches!(e.kind.as_str(), "VERTEX" | "ATTRIB" | "SEQEND") {
            on_paper = e.i(67, 0) == 1;
        }
        if on_paper { paper.push(e) } else { model.push(e) }
    }
    emit_all(&model, &blocks, &ctx, &mut doc, report, None);
    blocks.viewport_clips = viewport_clips(&paper, &blocks, &ctx, &mut doc, report);
    // The sheets, in tab order: each from its paper space block.
    layout_objs.sort_by_key(|l| l.1);
    let mut paper_used = false;
    for (name, order, rec, limits) in &layout_objs {
        let Some(bname) = tables.record_names.get(rec) else { continue };
        let upper = bname.to_uppercase();
        if !upper.starts_with("*PAPER_SPACE") {
            continue;
        }
        let start = doc.entities.len();
        if upper == "*PAPER_SPACE" {
            emit_all(&paper, &blocks, &ctx, &mut doc, report, None);
            paper_used = true;
        }
        if let Some(b) = blocks.raw.get(bname.as_str()) {
            emit_all(&b.ents, &blocks, &ctx, &mut doc, report, None);
        }
        let ents = doc.entities.split_off(start);
        doc.layouts.push(crate::doc::Layout { name: name.clone(), order: *order, entities: ents, limits: *limits });
    }
    // Sheet entities with no layout to hold them (old files): one sheet.
    if !paper.is_empty() && !paper_used {
        let start = doc.entities.len();
        emit_all(&paper, &blocks, &ctx, &mut doc, report, None);
        let ents = doc.entities.split_off(start);
        doc.layouts.push(crate::doc::Layout { name: "배치1".into(), order: 1, entities: ents, limits: None });
    }
    // Named blocks nothing inserts are kept too (a block library).
    let mut names: Vec<&String> = blocks.raw.keys().filter(|n| !n.starts_with('*')).collect();
    names.sort();
    for n in names {
        blocks.def(n, &mut doc, report);
    }
    doc
}

/// Block definitions from the file, turned into shared blocks the first
/// time something inserts them.
struct Blocks {
    raw: HashMap<String, Block>,
    built: RefCell<HashMap<String, Arc<crate::doc::Block>>>,
    /// Blocks being built just now: one inserting itself stops here.
    building: RefCell<HashSet<String>>,
    /// IMAGEDEF handle → linked file.
    image_files: HashMap<String, String>,
    /// Dimension style (upper case) → text height, scale applied.
    dim_text: HashMap<String, f64>,
    vis: Vec<VisParam>,
    acis: HashMap<String, Acis>,
    /// Every entity some visibility state switches.
    switched: HashSet<String>,
    /// "*U" block → the dynamic block it is a copy of.
    rep_source: HashMap<String, String>,
    shape_files: Vec<String>,
    /// Underlay definition handle → kind, file, page.
    underlay_defs: HashMap<String, (crate::underlay::Kind, String, String)>,
    insunits: i64,
    layer_names: HashMap<String, String>,
    /// Outlines of non-rectangular viewports, by the handle of the entity
    /// that gives them; that entity becomes part of its viewport.
    viewport_clips: HashMap<String, Vec<DVec2>>,
    /// Custom classes' DXF names, class number 500 first.
    classes: Vec<String>,
    previews: HashMap<String, Vec<u8>>,
}

impl Blocks {
    fn def(&self, name: &str, doc: &mut Document, report: &mut LoadReport) -> Option<Arc<crate::doc::Block>> {
        if let Some(b) = self.built.borrow().get(name) {
            return Some(b.clone());
        }
        let raw = self.raw.get(name)?;
        if !self.building.borrow_mut().insert(name.to_string()) {
            return None;
        }
        // Read the contents as entities of their own, in block coordinates.
        let saved = std::mem::take(&mut doc.entities);
        let ctx = InsertCtx { m: DMat4::IDENTITY, layer: None, color: EntColor::ByBlock};
        let mut marks = Vec::new();
        emit_all(&raw.ents, self, &ctx, doc, report, Some(&mut marks));
        let ents = std::mem::replace(&mut doc.entities, saved);
        self.building.borrow_mut().remove(name);
        let vis = self.visibility(&marks, ents.len());
        let source = self.rep_source.get(name).filter(|s| *s != name).and_then(|s| self.def(s, doc, report)).filter(|s| s.vis.is_some());
        let b = Arc::new(crate::doc::Block { name: name.to_string(), base: raw.base, ents, vis, source });
        self.built.borrow_mut().insert(name.to_string(), b.clone());
        doc.blocks.push(b.clone());
        Some(b)
    }
}

/// Layers, linetypes and text styles into `doc`; dimension styles' text
/// heights returned.
#[derive(Default)]
struct Tables {
    /// Dimension style (upper case) → text height, scale applied.
    dim_text: HashMap<String, f64>,
    /// Block record handle → block name.
    record_names: HashMap<String, String>,
    /// Anonymous block → handle of the dynamic block it shows.
    rep_source: HashMap<String, String>,
    /// Shape files the styles load (flag 1), for SHAPE entities.
    shape_files: Vec<String>,
    /// Layer handle → name, for viewports' frozen layers.
    layer_names: HashMap<String, String>,
}

fn read_layers(body: &[Pair], doc: &mut Document) -> Tables {
    let mut styles: Vec<TextStyle> = Vec::new();
    let mut t = Tables::default();
    let dim_text = &mut t.dim_text;
    for e in split_entities(body) {
        if e.kind == "BLOCK_RECORD" {
            if let (Some(h), Some(name)) = (e.s(5), e.s(2)) {
                t.record_names.insert(handle_key(h), name.to_string());
                if let Some(k) = e.pairs.iter().position(|p| p.code == 1001 && p.value.trim() == "AcDbBlockRepBTag")
                    && let Some(src) = e.pairs[k + 1..].iter().take_while(|p| p.code != 1001).find(|p| p.code == 1005)
                {
                    t.rep_source.insert(name.to_string(), handle_key(&src.value));
                }
            }
            continue;
        }
        if e.kind == "DIMSTYLE" {
            if let Some(name) = e.s(2) {
                let scale = e.f(40, 1.0);
                let scale = if scale > 0.0 { scale } else { 1.0 };
                dim_text.insert(name.trim().to_uppercase(), e.f(140, 2.5) * scale);
            }
            continue;
        }
        if e.kind == "STYLE" {
            let name = e.s(2).unwrap_or("").to_string();
            // Flag 1 = shape file, not a text style.
            if e.i(70, 0) & 1 != 0 {
                if let Some(f) = e.s(3).filter(|f| !f.is_empty()) {
                    t.shape_files.push(f.to_string());
                }
                continue;
            }
            if name.is_empty() {
                continue;
            }
            styles.push(TextStyle {
                name,
                font: e.s(3).unwrap_or("txt").to_string(),
                bigfont: e.s(4).unwrap_or("").to_string(),
                height: e.f(40, 0.0),
                width: e.f(41, 1.0),
                oblique: e.f(50, 0.0).to_radians(),
            });
            continue;
        }
        if e.kind == "LTYPE" {
            let Some(name) = e.s(2) else { continue };
            if crate::linetype::is_continuous(name) || name.eq_ignore_ascii_case("BYLAYER") || name.eq_ignore_ascii_case("BYBLOCK") {
                continue;
            }
            // Shapes and text inside a pattern are left out; their
            // lengths still space the dashes.
            let dashes: Vec<f64> = e.pairs.iter().filter(|p| p.code == 49).map(Pair::f).collect();
            if !doc.linetypes.iter().any(|l| l.name.eq_ignore_ascii_case(name)) {
                doc.linetypes.push(crate::doc::Linetype { name: name.to_string(), desc: e.s(3).unwrap_or("").to_string(), dashes });
            }
            continue;
        }
        if e.kind != "LAYER" {
            continue;
        }
        let Some(name) = e.s(2) else { continue };
        if let Some(h) = e.s(5) {
            t.layer_names.insert(handle_key(h), name.to_string());
        }
        let color_num = e.i(62, 7);
        let color = match e.get(420) {
            Some(tc) => {
                let v = tc.i() as u32;
                Color::Rgb(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
            }
            None => Color::Aci(color_num.unsigned_abs().clamp(1, 255) as u8),
        };
        // Negative colour = layer off; flag bit 1 = frozen.
        let visible = color_num >= 0 && e.i(70, 0) & 1 == 0;
        let idx = doc.layer_index(name);
        let linetype = e.s(6).filter(|l| !crate::linetype::is_continuous(l)).unwrap_or("").to_string();
        doc.layers[idx] = Layer { name: name.to_string(), color, visible, linetype };
    }
    if !styles.is_empty() {
        doc.current_style = styles.iter().position(|s| s.name.eq_ignore_ascii_case("standard")).unwrap_or(0);
        doc.styles = styles;
    }
    t
}

fn read_visibility(o: &RawEnt) -> VisParam {
    let mut v = VisParam::default();
    let start = o.pairs.iter().position(|p| p.code == 100 && p.value.trim() == "AcDbBlockVisibilityParameter").unwrap_or(0);
    for p in &o.pairs[start..] {
        match p.code {
            301 => v.name = p.value.trim().to_string(),
            331 => v.all.push(handle_key(&p.value)),
            303 => v.states.push((p.value.trim().to_string(), Vec::new())),
            332 => {
                if let Some(s) = v.states.last_mut() {
                    s.1.push(handle_key(&p.value));
                }
            }
            _ => {}
        }
    }
    v
}

impl Blocks {
    /// Visibility states of a block whose entities came from `marks`
    /// (handle, first entity it made).
    fn visibility(&self, marks: &[(String, usize)], count: usize) -> Option<Arc<crate::doc::Visibility>> {
        if !marks.iter().any(|(h, _)| self.switched.contains(h)) {
            return None;
        }
        let p = self.vis.iter().find(|p| marks.iter().any(|(h, _)| p.all.contains(h)))?;
        let mut shown = vec![vec![true; count]; p.states.len()];
        for (k, (h, start)) in marks.iter().enumerate() {
            if !p.all.contains(h) {
                continue;
            }
            let end = marks.get(k + 1).map_or(count, |m| m.1);
            for (s, (_, members)) in p.states.iter().enumerate() {
                let on = members.contains(h);
                shown[s][*start..end].iter_mut().for_each(|x| *x = on);
            }
        }
        Some(Arc::new(crate::doc::Visibility { name: p.name.clone(), states: p.states.iter().map(|s| s.0.clone()).collect(), shown }))
    }
}

/// A dimension variable overridden on the entity (ACAD DSTYLE xdata).
fn dstyle_override(e: &RawEnt, var: i64) -> Option<f64> {
    let k = e.pairs.iter().position(|p| p.code == 1001 && p.value.trim() == "ACAD")?;
    let data = &e.pairs[k + 1..];
    let data = &data[..data.iter().position(|p| p.code == 1001).unwrap_or(data.len())];
    if !data.iter().any(|p| p.code == 1000 && p.value.trim() == "DSTYLE") {
        return None;
    }
    data.windows(2).find(|w| w[0].code == 1070 && w[0].i() == var && w[1].code == 1040).map(|w| w[1].f())
}

fn style_of(doc: &Document, e: &RawEnt) -> TextStyle {
    let name = e.s(7).unwrap_or("STANDARD");
    doc.style(name).cloned().unwrap_or_else(|| TextStyle { name: name.to_string(), ..doc.styles.first().cloned().unwrap_or_default() })
}

/// Rotation (about `n`, from its OCS X axis) of a WCS direction.
fn ocs_angle(dir: DVec3, n: DVec3) -> f64 {
    let (ax, ay) = ocs_axes(n);
    dir.dot(ay).atan2(dir.dot(ax))
}

/// ATTRIB and ATTDEF text: like TEXT, but group 73 is a field length
/// there and the vertical alignment is group 74 only.
fn read_att_text(e: &RawEnt, doc: &Document) -> Text {
    let mut e = e.clone();
    e.pairs.retain(|p| p.code != 73);
    read_text(&e, doc)
}

/// TEXT and ATTRIB (points in OCS).
fn read_text(e: &RawEnt, doc: &Document) -> Text {
    let n = e.normal();
    let st = style_of(doc, e);
    let p1 = ocs_to_wcs(e.v3(10), n);
    let p2 = ocs_to_wcs(e.v3(11), n);
    let mut h = e.f(40, 0.0);
    if h <= 0.0 {
        h = if st.height > 0.0 { st.height } else { doc.text_height };
    }
    let mut t = Text::new(crate::text::decode_text_codes(e.s(1).unwrap_or("")), p1, h, &st);
    t.normal = n;
    t.rotation = e.f(50, 0.0).to_radians();
    t.width = e.f(41, st.width).max(1e-6);
    t.oblique = e.get(51).map(|p| p.f().to_radians()).unwrap_or(st.oblique);
    t.flags = (e.i(71, 0) & 6) as u8;
    let (hj, vj) = (e.i(72, 0), e.i(74, e.i(73, 0)));
    match hj {
        3 | 5 => {
            // Aligned / fit between the two points.
            let d = p2 - p1;
            if d.length() > 1e-12 {
                t.rotation = ocs_angle(d, n);
                let w = crate::text::measure(&t);
                if w > 1e-12 {
                    if hj == 3 {
                        t.height *= d.length() / w;
                    } else {
                        t.width *= d.length() / w;
                    }
                }
            }
        }
        4 => {
            t.pos = p2;
            t.halign = 1;
            t.valign = 2;
        }
        _ if hj != 0 || vj != 0 => {
            t.pos = p2;
            t.halign = hj.clamp(0, 2) as u8;
            t.valign = vj.clamp(0, 3) as u8;
        }
        _ => {}
    }
    t
}

/// A dimension this program wrote (it carries our application data, with
/// every point): read back as a dimension, not as its block.
fn read_own_dim(e: &RawEnt, doc: &Document) -> Option<crate::doc::Dim> {
    let app = e.pairs.iter().position(|p| p.code == 1001 && p.value.trim() == crate::dxf_r2000::APP)?;
    let data = &e.pairs[app + 1..];
    let data = &data[..data.iter().position(|p| p.code == 1001).unwrap_or(data.len())];
    let nums: Vec<f64> = data.iter().filter(|p| p.code == 1040).map(Pair::f).collect();
    let kind = data.iter().find(|p| p.code == 1070).map(Pair::i);
    let mut pts = Vec::new();
    for (k, p) in data.iter().enumerate() {
        if p.code == 1010 {
            let y = data.get(k + 1).filter(|q| q.code == 1020).map_or(0.0, Pair::f);
            let z = data.get(k + 2).filter(|q| q.code == 1030).map_or(0.0, Pair::f);
            pts.push(DVec3::new(p.f(), y, z));
        }
    }
    let height = *nums.first()?;
    let own = &e.pairs[..app];
    let get = |code: i32| own.iter().find(|p| p.code == code);
    let (kind, a, b, c, at, angle) = match (kind, pts.as_slice()) {
        // Full record: kind, a, b, c, at, angle.
        (Some(k), [a, b, c, at, ..]) => (crate::doc::DimKind::from_dxf(k)?, *a, *b, *c, *at, nums.get(1).copied().unwrap_or(0.0)),
        // Earlier files: linear or aligned from the entity's own groups.
        _ => {
            let kind = crate::doc::DimKind::from_dxf(e.i(70, 0) & 7).filter(|k| matches!(k, crate::doc::DimKind::Linear | crate::doc::DimKind::Aligned))?;
            let v3 = |base: i32| DVec3::new(get(base).map_or(0.0, Pair::f), get(base + 10).map_or(0.0, Pair::f), get(base + 20).map_or(0.0, Pair::f));
            (kind, v3(13), v3(14), DVec3::ZERO, v3(10), get(50).map_or(0.0, Pair::f).to_radians())
        }
    };
    if height <= 0.0 {
        return None;
    }
    let st = doc.current_text_style();
    Some(crate::doc::Dim {
        kind,
        a,
        b,
        c,
        at,
        angle,
        normal: e.normal(),
        text: get(1).map(|p| p.value.clone()).unwrap_or_default(),
        height,
        style: st.name,
        font: st.font,
        bigfont: st.bigfont,
    })
}

/// Collects points from repeated x/y/z groups (base, base+10, base+20).
struct PointCollector {
    base: i32,
    pts: Vec<DVec3>,
}

impl PointCollector {
    fn new(base: i32) -> Self {
        PointCollector { base, pts: Vec::new() }
    }
    fn feed(&mut self, p: &Pair) {
        if p.code == self.base {
            self.pts.push(DVec3::new(p.f(), 0.0, 0.0));
        } else if p.code == self.base + 10 {
            if let Some(q) = self.pts.last_mut() {
                q.y = p.f();
            }
        } else if p.code == self.base + 20
            && let Some(q) = self.pts.last_mut()
        {
            q.z = p.f();
        }
    }
    fn done(self) -> Vec<DVec3> {
        self.pts
    }
}

/// Sequential reader over an entity's pairs.
struct Cursor<'a> {
    pairs: &'a [Pair],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a Pair> {
        self.pairs.get(self.i)
    }
    /// Next pair with this code, skipping others up to `limit` pairs.
    fn take(&mut self, code: i32) -> Option<&'a Pair> {
        let start = self.i;
        while let Some(p) = self.pairs.get(self.i) {
            self.i += 1;
            if p.code == code {
                return Some(p);
            }
            if self.i - start > 8 {
                break;
            }
        }
        self.i = start;
        None
    }
    fn f(&mut self, code: i32) -> f64 {
        self.take(code).map(Pair::f).unwrap_or(0.0)
    }
    fn n(&mut self, code: i32) -> i64 {
        self.take(code).map(Pair::i).unwrap_or(0)
    }
}

/// Points of a circle/ellipse arc in OCS 2D, in drawing order.
fn arc2(c: glam::DVec2, major: glam::DVec2, ratio: f64, a0: f64, a1: f64, ccw: bool) -> Vec<glam::DVec2> {
    // Clockwise edges store mirrored angles.
    let (s, e) = if ccw { (a0, a1) } else { (-a0, -a1) };
    let sweep = if ccw { (e - s).rem_euclid(std::f64::consts::TAU) } else { -(s - e).rem_euclid(std::f64::consts::TAU) };
    let sweep = if sweep.abs() < 1e-12 { std::f64::consts::TAU * sweep.signum().max(0.0).max(1.0) } else { sweep };
    let minor = major.perp() * ratio;
    let n = ((sweep.abs() / std::f64::consts::TAU) * 96.0).ceil().max(4.0) as usize;
    (0..=n)
        .map(|k| {
            let t = s + sweep * k as f64 / n as f64;
            c + major * t.cos() + minor * t.sin()
        })
        .collect()
}

fn read_hatch(e: &RawEnt) -> Option<crate::doc::Hatch> {
    use glam::DVec2;
    let n = e.normal();
    let elev = e.v3(10).z;
    let to3 = |q: DVec2| ocs_to_wcs(DVec3::new(q.x, q.y, elev), n);
    let pairs = &e.pairs;
    let start = pairs.iter().position(|p| p.code == 91)?;
    let mut c = Cursor { pairs, i: start + 1 };
    let paths = pairs[start].i().max(0) as usize;
    let mut loops: Vec<Vec<DVec3>> = Vec::new();
    for _ in 0..paths {
        let flags = c.n(92);
        let mut pts: Vec<DVec2> = Vec::new();
        if flags & 2 != 0 {
            // Polyline path.
            let has_bulge = c.n(72) != 0;
            let _closed = c.n(73);
            let count = c.n(93).max(0) as usize;
            let mut verts: Vec<(DVec2, f64)> = Vec::new();
            for _ in 0..count {
                let x = c.f(10);
                let y = c.f(20);
                let b = if has_bulge && c.peek().is_some_and(|p| p.code == 42) { c.f(42) } else { 0.0 };
                verts.push((DVec2::new(x, y), b));
            }
            for k in 0..verts.len() {
                let (a, b) = (verts[k], verts[(k + 1) % verts.len()]);
                pts.push(a.0);
                if a.1 != 0.0 {
                    let pv = [crate::doc::PolyVertex { pos: a.0.extend(0.0), bulge: a.1 }, crate::doc::PolyVertex { pos: b.0.extend(0.0), bulge: 0.0 }];
                    let arc = geom::polyline_points(&pv, DVec3::Z, false);
                    pts.extend(arc[1..arc.len() - 1].iter().map(|p| p.truncate()));
                }
            }
        } else {
            let edges = c.n(93).max(0) as usize;
            for _ in 0..edges {
                let kind = c.n(72);
                let seg: Vec<DVec2> = match kind {
                    1 => {
                        let a = DVec2::new(c.f(10), c.f(20));
                        let b = DVec2::new(c.f(11), c.f(21));
                        vec![a, b]
                    }
                    2 => {
                        let ctr = DVec2::new(c.f(10), c.f(20));
                        let r = c.f(40);
                        let (a0, a1) = (c.f(50).to_radians(), c.f(51).to_radians());
                        let ccw = c.n(73) != 0;
                        arc2(ctr, DVec2::new(r, 0.0), 1.0, a0, a1, ccw)
                    }
                    3 => {
                        let ctr = DVec2::new(c.f(10), c.f(20));
                        let major = DVec2::new(c.f(11), c.f(21));
                        let ratio = c.f(40);
                        let (a0, a1) = (c.f(50).to_radians(), c.f(51).to_radians());
                        let ccw = c.n(73) != 0;
                        // Angles are given for the circle the ellipse is squashed from.
                        arc2(ctr, major, ratio, a0, a1, ccw)
                    }
                    4 => {
                        let degree = c.n(94).max(1) as usize;
                        let _rational = c.n(73);
                        let _periodic = c.n(74);
                        let nk = c.n(95).max(0) as usize;
                        let nc = c.n(96).max(0) as usize;
                        let knots: Vec<f64> = (0..nk).map(|_| c.f(40)).collect();
                        let mut ctrl = Vec::new();
                        let mut weights = Vec::new();
                        for _ in 0..nc {
                            ctrl.push(DVec3::new(c.f(10), c.f(20), 0.0));
                            if c.peek().is_some_and(|p| p.code == 42) {
                                weights.push(c.f(42));
                            }
                        }
                        // Fit data may follow.
                        if c.peek().is_some_and(|p| p.code == 97) {
                            let nf = c.n(97).max(0) as usize;
                            for _ in 0..nf {
                                c.f(11);
                                c.f(21);
                            }
                            for code in [12, 22, 13, 23] {
                                if c.peek().is_some_and(|p| p.code == code) {
                                    c.f(code);
                                }
                            }
                        }
                        let sp = crate::doc::Spline { degree, knots, ctrl, weights, fit: Vec::new(), closed: false };
                        geom::spline_points(&sp).into_iter().map(|p| p.truncate()).collect()
                    }
                    _ => Vec::new(),
                };
                // Edges may come in either direction: join them end to start.
                let mut seg = seg;
                if let (Some(last), Some(first), Some(end)) = (pts.last(), seg.first(), seg.last())
                    && last.distance(*end) < last.distance(*first)
                {
                    seg.reverse();
                }
                if let (Some(last), Some(first)) = (pts.last(), seg.first())
                    && last.distance(*first) < 1e-9
                {
                    seg.remove(0);
                }
                pts.extend(seg);
            }
        }
        // Source boundary objects.
        if c.peek().is_some_and(|p| p.code == 97) {
            let k = c.n(97).max(0);
            for _ in 0..k {
                c.take(330);
            }
        }
        if pts.len() > 1 && pts[0].distance(*pts.last().unwrap()) < 1e-9 {
            pts.pop();
        }
        if pts.len() >= 3 {
            loops.push(pts.into_iter().map(to3).collect());
        }
    }
    if loops.is_empty() {
        return None;
    }
    let solid = e.i(70, 0) & 1 != 0;
    let name = e.s(2).unwrap_or("SOLID").to_string();
    // Pattern lines follow code 78, already scaled and rotated: take the
    // scale (41) and angle (52) back out so they stay editable.
    let scale = pairs.iter().position(|p| p.code == 78).and_then(|k| pairs[..k].iter().rev().find(|p| p.code == 41)).map(Pair::f).filter(|v| *v > 1e-12).unwrap_or(1.0);
    let angle = pairs.iter().position(|p| p.code == 78).and_then(|k| pairs[..k].iter().rev().find(|p| p.code == 52)).map(Pair::f).unwrap_or(0.0).to_radians();
    let unrot = |v: DVec2| DVec2::from_angle(-angle).rotate(v) / scale;
    let mut lines = Vec::new();
    if let Some(k) = pairs.iter().position(|p| p.code == 78) {
        let mut c = Cursor { pairs, i: k + 1 };
        for _ in 0..pairs[k].i().max(0) {
            let line_angle = c.f(53).to_radians();
            let base = DVec2::new(c.f(43), c.f(44));
            let offset = DVec2::new(c.f(45), c.f(46));
            let nd = c.n(79).max(0) as usize;
            let dashes = (0..nd).map(|_| c.f(49) / scale).collect();
            lines.push(crate::doc::PatLine { angle: line_angle - angle, base: unrot(base), offset: unrot(offset), dashes });
        }
    }
    Some(crate::doc::Hatch {
        loops,
        normal: n,
        pattern: name,
        solid,
        lines,
        scale,
        angle,
        // Pattern coordinates are relative to the OCS origin.
        origin: ocs_to_wcs(DVec3::new(0.0, 0.0, elev), n),
    })
}

fn read_mtext(e: &RawEnt, doc: &Document) -> Text {
    let n = e.normal();
    let st = style_of(doc, e);
    let mut raw = String::new();
    for p in &e.pairs {
        if p.code == 3 {
            raw.push_str(&p.value);
        }
    }
    if let Some(p) = e.get(1) {
        raw.push_str(&p.value);
    }
    let mut h = e.f(40, 0.0);
    if h <= 0.0 {
        h = if st.height > 0.0 { st.height } else { doc.text_height };
    }
    let mut t = Text::new(crate::text::strip_mtext(&raw), e.v3(10), h, &st);
    t.mtext = true;
    t.normal = n;
    t.wrap = e.f(41, 0.0).max(0.0);
    t.spacing = e.f(44, 1.0);
    let a = e.i(71, 1).clamp(1, 9) - 1;
    t.halign = (a % 3) as u8;
    t.valign = [3, 2, 1][(a / 3) as usize];
    t.rotation = if e.get(11).is_some() { ocs_angle(e.v3(11), n) } else { e.f(50, 0.0).to_radians() };
    t
}

fn read_blocks(body: &[Pair], blocks: &mut HashMap<String, Block>) {
    let ents = split_entities(body);
    let mut cur: Option<(String, Block)> = None;
    for e in ents {
        match e.kind.as_str() {
            "BLOCK" => {
                let name = e.s(2).unwrap_or("").to_string();
                cur = Some((name, Block { base: e.v3(10), ents: Vec::new() }));
            }
            "ENDBLK" => {
                if let Some((name, b)) = cur.take() {
                    blocks.insert(name, b);
                }
            }
            _ => {
                if let Some((_, b)) = cur.as_mut() {
                    b.ents.push(e);
                }
            }
        }
    }
}

#[derive(Clone)]
struct InsertCtx {
    m: DMat4,
    /// Layer of the enclosing INSERT: entities on layer "0" inherit it.
    layer: Option<usize>,
    /// Colour of the enclosing INSERT: BYBLOCK entities inherit it.
    color: EntColor,
}

/// `marks` collects each entity's handle and the first entity made from it.
fn emit_all(ents: &[RawEnt], blocks: &Blocks, ctx: &InsertCtx, doc: &mut Document, report: &mut LoadReport, mut marks: Option<&mut Vec<(String, usize)>>) {
    let mut i = 0;
    while i < ents.len() {
        let e = &ents[i];
        // A viewport's clip outline is part of the viewport.
        if !blocks.viewport_clips.is_empty() && e.s(5).is_some_and(|h| blocks.viewport_clips.contains_key(&handle_key(h))) {
            i += 1;
            continue;
        }
        if let Some(m) = marks.as_deref_mut() {
            m.push((handle_key(e.s(5).unwrap_or("")), doc.entities.len()));
        }
        if e.kind == "POLYLINE" {
            // Old-style polyline: VERTEX entities follow until SEQEND.
            let mut j = i + 1;
            while j < ents.len() && ents[j].kind == "VERTEX" {
                j += 1;
            }
            emit_old_polyline(e, &ents[i + 1..j], ctx, doc, blocks);
            i = if j < ents.len() && ents[j].kind == "SEQEND" { j + 1 } else { j };
            continue;
        }
        if e.kind == "INSERT" {
            // Attributes follow their insert, up to SEQEND.
            let mut j = i + 1;
            while j < ents.len() && ents[j].kind == "ATTRIB" {
                j += 1;
            }
            emit_insert(e, &ents[i + 1..j], blocks, ctx, doc, report);
            i = if j > i + 1 && j < ents.len() && ents[j].kind == "SEQEND" { j + 1 } else { j };
            continue;
        }
        emit(e, blocks, ctx, doc, report);
        i += 1;
    }
}

fn push(doc: &mut Document, e: &RawEnt, ctx: &InsertCtx, g: Geom) {
    let layer_name = e.s(8).unwrap_or("0");
    let mut layer = doc.layer_index(layer_name);
    if layer_name == "0"
        && let Some(l) = ctx.layer {
            layer = l;
        }
    let mut color = e.color();
    if color == EntColor::ByBlock {
        color = ctx.color;
    }
    if color == EntColor::ByLayer && layer_name == "0" && ctx.layer.is_some() {
        // Layer-0 BYLAYER inside a block takes the insert's resolved colour.
        color = ctx.color;
    }
    let geom = if ctx.m == DMat4::IDENTITY { g } else { geom::transform(&g, &ctx.m) };
    let mut ent = Entity::new(layer, color, geom);
    ent.linetype = match e.s(6) {
        Some(l) if l.eq_ignore_ascii_case("BYLAYER") => String::new(),
        Some(l) if l.eq_ignore_ascii_case("BYBLOCK") => "BYBLOCK".into(),
        Some(l) => l.to_string(),
        None => String::new(),
    };
    ent.ltscale = e.f(48, 1.0);
    doc.entities.push(ent);
}

/// OCS point -> WCS.
fn ocs_to_wcs(p: DVec3, normal: DVec3) -> DVec3 {
    let (ax, ay) = ocs_axes(normal);
    ax * p.x + ay * p.y + normal * p.z
}

/// A pasted OLE object as a picture over its frame: upper-left corner 10,
/// lower-right 11, the object's data in 310s. Objects with no picture we
/// can show still keep their frame, and their data for saving.
fn ole_frame(e: &RawEnt) -> Option<crate::doc::Image> {
    let hex: String = e.pairs.iter().filter(|p| p.code == 310).map(|p| p.value.trim()).collect();
    let raw: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect();
    if raw.is_empty() {
        return None;
    }
    let (ul, lr) = (e.v3(10), e.v3(11));
    let (w, h) = ((lr.x - ul.x).abs(), (ul.y - lr.y).abs());
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let ole = crate::ole::Ole::new(e.s(3).unwrap_or("").to_string(), e.i(70, 2), e.i(71, 2), e.i(72, 0), raw);
    let (pw, ph) = ole.picture.as_ref().map_or((1, 1), |p| p.dimensions());
    let (pw, ph) = (pw.max(1) as f64, ph.max(1) as f64);
    Some(crate::doc::Image {
        path: String::new(),
        pos: DVec3::new(ul.x.min(lr.x), ul.y.min(lr.y), ul.z),
        u: DVec3::X * (w / pw),
        v: DVec3::Y * (h / ph),
        size: [pw, ph],
        clip: None,
        ole: Some(std::sync::Arc::new(ole)),
        underlay: None,
    })
}

/// Invisible and left out, unless a dynamic block's state shows it.
fn hidden(e: &RawEnt, blocks: &Blocks) -> bool {
    e.i(60, 0) == 1 && !e.s(5).is_some_and(|h| blocks.switched.contains(&handle_key(h)))
}

fn emit(e: &RawEnt, blocks: &Blocks, ctx: &InsertCtx, doc: &mut Document, report: &mut LoadReport) {
    // Group 60 = 1: invisible (hidden states of dynamic blocks and the like).
    if hidden(e, blocks) {
        return;
    }
    match e.kind.as_str() {
        "LINE" => push(doc, e, ctx, Geom::Line(e.v3(10), e.v3(11))),
        "XLINE" | "RAY" => {
            let dir = e.v3(11);
            if dir.length() > 0.0 {
                push(doc, e, ctx, Geom::XLine { base: e.v3(10), dir: dir.normalize(), ray: e.kind == "RAY" });
            }
        }
        "POINT" => push(doc, e, ctx, Geom::Point(e.v3(10))),
        "IMAGE" | "WIPEOUT" => {
            let size = [e.f(13, 1.0).max(1e-9), e.f(23, 1.0).max(1e-9)];
            let clip_on = e.kind == "WIPEOUT" || (e.i(280, 0) != 0 && e.i(70, 0) & 4 != 0);
            let pts: Vec<DVec2> = e.pairs.iter().filter(|p| p.code == 14).zip(e.pairs.iter().filter(|p| p.code == 24)).map(|(x, y)| DVec2::new(x.f(), y.f())).collect();
            let img = crate::doc::Image {
                path: e.s(340).and_then(|h| blocks.image_files.get(&h.trim().to_uppercase())).cloned().unwrap_or_default(),
                pos: e.v3(10),
                u: e.v3(11),
                v: e.v3(12),
                size,
                clip: (clip_on && pts.len() >= 2).then_some(pts),
                ole: None,
                underlay: None,
            };
            if e.kind == "WIPEOUT" {
                let mut outline = img.outline();
                if outline.len() > 3 && outline.first().zip(outline.last()).is_some_and(|(a, b)| a.distance(*b) < 1e-9) {
                    outline.pop();
                }
                if outline.len() >= 3 {
                    push(doc, e, ctx, Geom::Wipeout(outline));
                }
            } else {
                push(doc, e, ctx, Geom::Image(Box::new(img)));
            }
        }
        "OLE2FRAME" => match ole_frame(e) {
            Some(img) => push(doc, e, ctx, Geom::Image(Box::new(img))),
            None => *report.unsupported.entry(e.kind.clone()).or_default() += 1,
        },
        "CIRCLE" => {
            let n = e.normal();
            push(doc, e, ctx, Geom::Circle { center: ocs_to_wcs(e.v3(10), n), radius: e.f(40, 0.0), normal: n });
        }
        "ARC" => {
            let n = e.normal();
            push(
                doc,
                e,
                ctx,
                Geom::Arc {
                    center: ocs_to_wcs(e.v3(10), n),
                    radius: e.f(40, 0.0),
                    start: e.f(50, 0.0).to_radians(),
                    end: e.f(51, 360.0).to_radians(),
                    normal: n,
                },
            );
        }
        "LWPOLYLINE" => {
            let n = e.normal();
            let elev = e.f(38, 0.0);
            let mut verts: Vec<PolyVertex> = Vec::new();
            let mut x = None;
            for p in &e.pairs {
                match p.code {
                    10 => x = Some(p.f()),
                    20 => {
                        if let Some(xv) = x.take() {
                            verts.push(PolyVertex { pos: ocs_to_wcs(DVec3::new(xv, p.f(), elev), n), bulge: 0.0 });
                        }
                    }
                    42 => {
                        if let Some(v) = verts.last_mut() {
                            v.bulge = p.f();
                        }
                    }
                    _ => {}
                }
            }
            let closed = e.i(70, 0) & 1 != 0;
            push(doc, e, ctx, Geom::Polyline { verts, normal: n, closed });
        }
        "3DFACE" | "SOLID" | "TRACE" => {
            let mut p = [e.v3(10), e.v3(11), e.v3(12), e.v3(13)];
            if e.kind != "3DFACE" {
                // 2D solids are in OCS and store their 3rd/4th corners swapped (Z order).
                let n = e.normal();
                p = p.map(|q| ocs_to_wcs(q, n));
                p.swap(2, 3);
            }
            if e.kind != "3DFACE" {
                // A 2D solid is a flat fill without outline: a one-loop solid hatch.
                let mut lp: Vec<DVec3> = Vec::new();
                for q in p {
                    if !lp.iter().any(|x| x.distance(q) < 1e-12) {
                        lp.push(q);
                    }
                }
                if lp.len() >= 3 {
                    let n = e.normal();
                    let h = crate::hatch::new_hatch(vec![lp], n, "SOLID", 1.0, 0.0);
                    push(doc, e, ctx, Geom::Hatch(Box::new(h)));
                }
                return;
            }
            // Invisible-edge flags: bit i hides edge i.
            let hidden = (e.i(70, 0) & 15) as u8;
            push(doc, e, ctx, Geom::Mesh(vec![MeshFace { pts: p, hidden }]));
        }
        "INSERT" => emit_insert(e, &[], blocks, ctx, doc, report),
        // A table is drawn by its anonymous block (*T…), placed like an insert.
        "ACAD_TABLE" => emit_insert(e, &[], blocks, ctx, doc, report),
        "LEADER" => emit_leader(e, ctx, doc),
        "MLINE" => emit_mline(e, ctx, doc),
        "MULTILEADER" | "MLEADER" => emit_mleader(e, ctx, doc),
        "TEXT" => {
            let t = read_text(e, doc);
            push(doc, e, ctx, Geom::Text(Box::new(t)));
        }
        "ATTRIB" => {
            // Bit 1: invisible attribute.
            if e.i(70, 0) & 1 == 0 {
                let t = read_att_text(e, doc);
                push(doc, e, ctx, Geom::Text(Box::new(t)));
            }
        }
        "ELLIPSE" => {
            let n = e.normal();
            let el = crate::doc::Ellipse {
                center: e.v3(10),
                major: e.v3(11),
                ratio: e.f(40, 1.0),
                start: e.f(41, 0.0),
                end: e.f(42, std::f64::consts::TAU),
                normal: n,
            };
            push(doc, e, ctx, Geom::Ellipse(Box::new(el)));
        }
        "HELIX" => {
            // A spline, then its axis and turns (AcDbHelix), left out.
            let end = e.pairs.iter().position(|p| p.code == 100 && p.value.trim() == "AcDbHelix").unwrap_or(e.pairs.len());
            let spline = RawEnt { kind: "SPLINE".into(), pairs: e.pairs[..end].to_vec() };
            emit(&spline, blocks, ctx, doc, report);
        }
        "RTEXT" => {
            // Remote text: shown as its text (or its expression, unevaluated).
            let style = style_of(doc, e);
            let mut t = Text::new(e.s(1).unwrap_or("").to_string(), DVec3::ZERO, e.f(40, 2.5), &style);
            let n = e.normal();
            t.normal = n;
            t.pos = ocs_to_wcs(e.v3(10), n);
            t.rotation = e.f(50, 0.0).to_radians();
            push(doc, e, ctx, Geom::Text(Box::new(t)));
        }
        "ARCALIGNEDTEXT" => emit_arc_text(e, ctx, doc),
        "PDFUNDERLAY" | "DWFUNDERLAY" | "DGNUNDERLAY" => match read_underlay(e, blocks) {
            Ok((img, why)) => {
                if let Some(why) = why {
                    *report.unsupported.entry(format!("{} ({why})", e.kind)).or_default() += 1;
                }
                push(doc, e, ctx, Geom::Image(Box::new(img)));
            }
            Err(why) => *report.unsupported.entry(format!("{} ({why})", e.kind)).or_default() += 1,
        },
        "MPOLYGON" => {
            // A hatch's boundary and fill, but the fill flag is 71 (70 is
            // the version) and the fill has its own colour (63). Its
            // outline always shows.
            let mut pairs: Vec<Pair> = e.pairs.iter().filter(|p| p.code != 70).cloned().collect();
            pairs.push(Pair { code: 70, value: e.i(71, 0).to_string() });
            let Some(h) = read_hatch(&RawEnt { kind: "HATCH".into(), pairs }) else {
                *report.unsupported.entry(e.kind.clone()).or_default() += 1;
                return;
            };
            let n = e.normal();
            let mut ents: Vec<Entity> = h
                .loops
                .iter()
                .map(|l| Entity::new(0, EntColor::ByBlock, Geom::Polyline { verts: l.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal: n, closed: true }))
                .collect();
            let fill = match e.i(63, 0) {
                c @ 1..=255 => EntColor::Color(Color::Aci(c as u8)),
                _ => EntColor::ByBlock,
            };
            if e.i(71, 0) != 0 || e.s(2).is_some_and(|p| !p.is_empty() && !p.eq_ignore_ascii_case("SOLID")) {
                ents.insert(0, Entity::new(0, fill, Geom::Hatch(Box::new(h))));
            }
            push_group(doc, e, ctx, "*MPOLYGON", ents);
        }
        "MESH" => {
            let faces = read_mesh(e);
            if faces.is_empty() {
                *report.unsupported.entry(e.kind.clone()).or_default() += 1;
            } else {
                push(doc, e, ctx, Geom::Mesh(faces));
            }
        }
        "SHAPE" => match shape_strokes(e, &blocks.shape_files) {
            Some(strokes) => {
                let n = e.normal();
                let ents: Vec<Entity> = strokes
                    .into_iter()
                    .filter(|s| s.len() >= 2)
                    .map(|s| Entity::new(0, EntColor::ByBlock, Geom::Polyline { verts: s.into_iter().map(|pos| PolyVertex { pos, bulge: 0.0 }).collect(), normal: n, closed: false }))
                    .collect();
                push_group(doc, e, ctx, "*SHAPE", ents);
            }
            None => *report.unsupported.entry("SHAPE (모양 파일 없음)".into()).or_default() += 1,
        },
        // Things that draw nothing themselves.
        "LIGHT" | "CAMERA" | "SUN" | "SECTIONOBJECT" | "GEOPOSITIONMARKER" | "NAVISWORKSMODEL" => {}
        "SPLINE" => {
            let flags = e.i(70, 0);
            let mut sp = crate::doc::Spline { degree: e.i(71, 3).max(1) as usize, knots: Vec::new(), ctrl: Vec::new(), weights: Vec::new(), fit: Vec::new(), closed: flags & 1 != 0 };
            let mut ctrl = PointCollector::new(10);
            let mut fit = PointCollector::new(11);
            for p in &e.pairs {
                match p.code {
                    40 => sp.knots.push(p.f()),
                    41 => sp.weights.push(p.f()),
                    _ => {
                        ctrl.feed(p);
                        fit.feed(p);
                    }
                }
            }
            sp.ctrl = ctrl.done();
            sp.fit = fit.done();
            if sp.ctrl.len() < 2 && sp.fit.len() < 2 {
                *report.unsupported.entry("SPLINE".into()).or_default() += 1;
                return;
            }
            push(doc, e, ctx, Geom::Spline(Box::new(sp)));
        }
        "HATCH" => {
            if let Some(h) = read_hatch(e) {
                push(doc, e, ctx, Geom::Hatch(Box::new(h)));
            }
        }
        "MTEXT" => {
            let t = read_mtext(e, doc);
            push(doc, e, ctx, Geom::Text(Box::new(t)));
        }
        "DIMENSION" if read_own_dim(e, doc).is_some() => {
            let d = read_own_dim(e, doc).unwrap();
            push(doc, e, ctx, Geom::Dim(Box::new(d)));
        }
        "DIMENSION" | "ARC_DIMENSION" | "LARGE_RADIAL_DIMENSION" => {
            // Someone else's dimension: kept as the picture its block draws.
            if let Some(name) = e.s(2)
                && let Some(def) = blocks.def(name, doc, report)
            {
                let base = def.base;
                let mut ins = crate::doc::Insert::new(def, base);
                ins.normal = DVec3::Z;
                push(doc, e, ctx, Geom::Insert(Box::new(ins)));
            } else {
                *report.unsupported.entry(e.kind.clone()).or_default() += 1;
            }
        }
        "ATTDEF" => {
            let a = crate::doc::AttDef {
                tag: e.s(2).unwrap_or("").to_string(),
                prompt: e.s(3).unwrap_or("").to_string(),
                text: read_att_text(e, doc),
                flags: (e.i(70, 0) & 0xff) as u8,
            };
            push(doc, e, ctx, Geom::AttDef(Box::new(a)));
        }
        "3DSOLID" | "REGION" | "BODY" | "SURFACE" | "EXTRUDEDSURFACE" | "LOFTEDSURFACE" | "REVOLVEDSURFACE" | "SWEPTSURFACE" | "PLANESURFACE" | "NURBSURFACE" => {
            let kind = match e.kind.as_str() {
                "REGION" => crate::doc::SolidKind::Region,
                "BODY" => crate::doc::SolidKind::Body,
                k if k.ends_with("SURFACE") => crate::doc::SolidKind::Surface,
                _ => crate::doc::SolidKind::Solid,
            };
            // From the DWG reader, or the entity's own encrypted lines.
            let data = e.s(5).and_then(|h| blocks.acis.get(&handle_key(h)).cloned()).or_else(|| {
                let mut lines: Vec<String> = Vec::new();
                let start = e.pairs.iter().position(|p| p.code == 100 && p.value.trim() == "AcDbModelerGeometry")?;
                for p in &e.pairs[start..] {
                    match p.code {
                        1 => lines.push(p.value.clone()),
                        3 => {
                            if let Some(l) = lines.last_mut() {
                                l.push_str(&p.value);
                            }
                        }
                        100 if p.value.trim() != "AcDbModelerGeometry" => break,
                        _ => {}
                    }
                }
                (!lines.is_empty()).then(|| Acis::Sat(lines.iter().map(|l| crate::acis::decrypt(l)).collect()))
            });
            let solid = data.and_then(|d| match d {
                Acis::Sat(lines) => {
                    let mesh = crate::acis::tessellate_sat(&lines.join("\n"))?;
                    Some(crate::solid::from_acis(kind, mesh, Some(lines)))
                }
                Acis::Sab(bytes) => Some(crate::solid::from_acis(kind, crate::acis::tessellate_sab(&bytes)?, None)),
            });
            match solid {
                Some(s) => push(doc, e, ctx, Geom::Solid(Box::new(s))),
                // Its picture, at least.
                None if draw_picture(e, None, blocks, ctx, doc) => {}
                None => *report.unsupported.entry(e.kind.clone()).or_default() += 1,
            }
        }
        "TOLERANCE" => {
            let style = e.s(3).unwrap_or("Standard").trim().to_string();
            let scale = dstyle_override(e, 40).filter(|s| *s > 0.0).unwrap_or(1.0);
            let height = dstyle_override(e, 140).map(|h| h * scale).or_else(|| blocks.dim_text.get(&style.to_uppercase()).copied()).filter(|h| *h > 0.0).unwrap_or(2.5);
            let normal = DVec3::new(e.f(210, 0.0), e.f(220, 0.0), e.f(230, 1.0)).normalize_or(DVec3::Z);
            let t = crate::doc::Tolerance {
                text: e.s(1).unwrap_or("").to_string(),
                pos: DVec3::new(e.f(10, 0.0), e.f(20, 0.0), e.f(30, 0.0)),
                dir: DVec3::new(e.f(11, 1.0), e.f(21, 0.0), e.f(31, 0.0)).normalize_or(DVec3::X),
                normal,
                height,
            };
            push(doc, e, ctx, Geom::Tolerance(Box::new(t)));
        }
        "SEQEND" => {}
        "VIEWPORT" => {
            // Id 1 is the sheet's own view, not a window on it.
            if e.i(69, 0) != 1 && e.f(40, 0.0) > 0.0 && e.f(41, 0.0) > 0.0 {
                let v = crate::doc::Viewport {
                    center: e.v3(10),
                    width: e.f(40, 0.0),
                    height: e.f(41, 0.0),
                    target: e.v3(17),
                    dir: DVec3::new(e.f(16, 0.0), e.f(26, 0.0), e.f(36, 1.0)).normalize_or(DVec3::Z),
                    view_center: DVec2::new(e.f(12, 0.0), e.f(22, 0.0)),
                    view_height: e.f(45, 1.0).max(1e-12),
                    twist: e.f(51, 0.0).to_radians(),
                    on: e.i(68, 1) != 0,
                    frozen: e.pairs.iter().filter(|p| p.code == 331).filter_map(|p| blocks.layer_names.get(&handle_key(&p.value)).cloned()).collect(),
                    clip: (e.i(90, 0) & 0x10000 != 0).then(|| e.s(340).and_then(|h| blocks.viewport_clips.get(&handle_key(h)).cloned())).flatten(),
                };
                push(doc, e, ctx, Geom::Viewport(Box::new(v)));
            }
        }
        // Objects of programs we do not know (ACAD_PROXY_ENTITY, Civil 3D
        // and other add-ons): the picture they left for us, if any.
        other => {
            // A proxy says which program's object it stands for.
            let name = match other {
                "ACAD_PROXY_ENTITY" => e.get(91).and_then(|c| usize::try_from(c.i() - 500).ok()).and_then(|k| blocks.classes.get(k)).filter(|n| !n.is_empty()).map_or(other, |n| n.as_str()),
                _ => other,
            };
            // Its picture, as the program that made it drew it.
            let data = proxy_graphics(e).filter(|d| d.len() > 8).or_else(|| preview_of(e, blocks).cloned());
            if draw_picture(e, data.as_deref(), blocks, ctx, doc) {
                return;
            }
            let why = match data {
                Some(d) if crate::proxy::read(&d, &crate::proxy::Context { layers: &[], style: &Default::default() }).is_none() => "그림 데이터를 읽지 못함",
                Some(_) => "그림 데이터가 비어 있음",
                None if other == "ACAD_PROXY_ENTITY" || e.s(5).is_some_and(|h| blocks.previews.contains_key(&handle_key(h))) => "그림 데이터 없음",
                None => "",
            };
            let key = if why.is_empty() { name.to_string() } else { format!("{name} ({why})") };
            *report.unsupported.entry(key).or_default() += 1;
        }
    }
}

/// The picture the DWG keeps of `e`, from the DWG reader.
fn preview_of<'a>(e: &RawEnt, blocks: &'a Blocks) -> Option<&'a Vec<u8>> {
    e.s(5).and_then(|h| blocks.previews.get(&handle_key(h))).filter(|d| d.len() > 8)
}

/// Draws `e` from a picture of it (`data`, else the DWG's), as a group;
/// false when there is none or it draws nothing.
fn draw_picture(e: &RawEnt, data: Option<&[u8]>, blocks: &Blocks, ctx: &InsertCtx, doc: &mut Document) -> bool {
    let Some(data) = data.or_else(|| preview_of(e, blocks).map(Vec::as_slice)) else { return false };
    let layers: Vec<usize> = (0..doc.layers.len()).collect();
    let style = doc.styles.first().cloned().unwrap_or_default();
    match crate::proxy::read(data, &crate::proxy::Context { layers: &layers, style: &style }) {
        Some(d) if !d.ents.is_empty() => {
            push_group(doc, e, ctx, "*PROXY", d.ents);
            true
        }
        _ => false,
    }
}

/// An entity's proxy graphics: a byte count (92, or 160 for big ones)
/// followed by the bytes in 310s.
fn proxy_graphics(e: &RawEnt) -> Option<Vec<u8>> {
    let k = e.pairs.windows(2).position(|w| matches!(w[0].code, 92 | 160) && w[1].code == 310)?;
    let size = e.pairs[k].i().max(0) as usize;
    let mut data = Vec::with_capacity(size);
    for p in e.pairs[k + 1..].iter().take_while(|p| p.code == 310) {
        let hex = p.value.trim();
        data.extend((0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()));
    }
    (data.len() >= size && size >= 8).then(|| {
        data.truncate(size);
        data
    })
}

fn emit_insert(e: &RawEnt, attribs: &[RawEnt], blocks: &Blocks, ctx: &InsertCtx, doc: &mut Document, report: &mut LoadReport) {
    if hidden(e, blocks) {
        return;
    }
    let Some(name) = e.s(2) else { return };
    let Some(def) = blocks.def(name, doc, report) else { return };
    let n = e.normal();
    let ins_ocs = e.v3(10);
    let scale = DVec3::new(e.f(41, 1.0), e.f(42, 1.0), e.f(43, 1.0));
    let rot = e.f(50, 0.0).to_radians();
    let cols = e.i(70, 1).max(1);
    let rows = e.i(71, 1).max(1);
    let (col_sp, row_sp) = (e.f(44, 0.0), e.f(45, 0.0));
    let tags: Vec<crate::doc::Attrib> = attribs
        .iter()
        // Bit 1: invisible attribute.
        .map(|a| crate::doc::Attrib { tag: a.s(2).unwrap_or("").to_string(), text: read_att_text(a, doc), invisible: a.i(70, 0) & 1 != 0 })
        .collect();
    // A MINSERT array becomes one insert per cell.
    for r in 0..rows {
        for c in 0..cols {
            let offset = glam::DVec2::new(c as f64 * col_sp, r as f64 * row_sp);
            let o = glam::DVec2::from_angle(rot).rotate(offset);
            let pos = ocs_to_wcs(ins_ocs + DVec3::new(o.x, o.y, 0.0), n);
            let mut ins = crate::doc::Insert::new(def.clone(), pos);
            ins.scale = scale;
            ins.rotation = rot;
            ins.normal = n;
            if r == 0 && c == 0 {
                ins.attribs = tags.clone();
            }
            push(doc, e, ctx, Geom::Insert(Box::new(ins)));
        }
    }
}

/// A leader: its line, with an arrowhead at the first point. Kept as one
/// object, a small anonymous block.
fn emit_leader(e: &RawEnt, ctx: &InsertCtx, doc: &mut Document) {
    let mut pts = Vec::new();
    for (k, p) in e.pairs.iter().enumerate() {
        if p.code == 10 {
            let y = e.pairs.get(k + 1).filter(|q| q.code == 20).map_or(0.0, Pair::f);
            let z = e.pairs.get(k + 2).filter(|q| q.code == 30).map_or(0.0, Pair::f);
            pts.push(DVec3::new(p.f(), y, z));
        }
    }
    pts.dedup_by(|a, b| a.distance(*b) < 1e-12);
    if pts.len() < 2 {
        return;
    }
    let n = e.normal();
    let mut ents = Vec::new();
    // Group 72: path type, 1 = spline through the points.
    let line = if e.i(72, 0) == 1 && pts.len() > 2 {
        Geom::Spline(Box::new(crate::doc::Spline { degree: 3, knots: Vec::new(), ctrl: Vec::new(), weights: Vec::new(), fit: pts.clone(), closed: false }))
    } else {
        Geom::Polyline { verts: pts.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal: n, closed: false }
    };
    ents.push(Entity::new(0, EntColor::ByBlock, line));
    if e.i(71, 1) != 0 {
        // Arrow as long as the annotation's text is high, or a tenth of
        // the first segment.
        let first = pts[1] - pts[0];
        let size = { let h = e.f(40, 0.0); if h > 0.0 { h } else { first.length() * 0.1 } }.min(first.length() * 0.5);
        ents.extend(arrow_head(pts[0], pts[1], size, n));
    }
    push_group(doc, e, ctx, "*LEADER", ents);
}

/// A filled arrowhead with its tip at `tip`, pointing away from `from`.
fn arrow_head(tip: DVec3, from: DVec3, size: f64, n: DVec3) -> Option<Entity> {
    let d = (from - tip).normalize_or_zero();
    if d == DVec3::ZERO || size <= 0.0 {
        return None;
    }
    let w = n.normalize_or(DVec3::Z).cross(d) * size / 6.0;
    let base = tip + d * size;
    let h = crate::hatch::new_hatch(vec![vec![tip, base + w, base - w]], n, "SOLID", 1.0, 0.0);
    Some(Entity::new(0, EntColor::ByBlock, Geom::Hatch(Box::new(h))))
}

/// Entities that make up one object of the file (a leader, a multiline),
/// kept together as a small unnamed block on the object's layer.
/// An underlay as a picture of its page, placed by insertion point,
/// scale and rotation, clipped by its boundary (given in the page's own
/// units from the insertion point).
/// One that can't be shown comes back as a frame only (its clip, or a
/// unit square), with why: it is still written back on saving.
fn read_underlay(e: &RawEnt, blocks: &Blocks) -> Result<(crate::doc::Image, Option<&'static str>), &'static str> {
    use crate::underlay::{Kind, Underlay};
    let kind = Kind::from_entity(&e.kind).ok_or("?")?;
    let (_, path, page) = e.s(340).and_then(|h| blocks.underlay_defs.get(&h.trim().to_uppercase())).cloned().ok_or("정의 없음")?;
    let (flags, contrast, fade) = (e.i(280, 2), e.i(281, 100), e.i(282, 0));
    let loaded = if kind == Kind::Pdf { Underlay::load(kind, path.clone(), page.clone(), flags, contrast, fade, blocks.insunits) } else { None };
    let (u, why) = match loaded {
        Some(u) => (u, None),
        None => {
            // The frame: as far as the clip reaches, from the page's corner.
            let far = e.pairs.iter().filter(|p| p.code == 11).zip(e.pairs.iter().filter(|p| p.code == 21)).fold(DVec2::ZERO, |m, (x, y)| m.max(DVec2::new(x.f(), y.f())));
            let size = if far.x > 1e-9 && far.y > 1e-9 { [far.x, far.y] } else { [1.0, 1.0] };
            let why = if kind == Kind::Pdf { "파일 없음, 틀만 표시" } else { "표시할 수 없는 형식, 틀만 표시" };
            (Underlay::placeholder(kind, path, page, flags, contrast, fade, blocks.insunits, size), Some(why))
        }
    };
    let (pw, ph) = u.picture.as_ref().map_or((1, 1), |p| p.dimensions());
    let (pw, ph) = (pw.max(1) as f64, ph.max(1) as f64);
    let n = e.normal();
    let (ax, ay) = ocs_axes(n);
    let rot = e.f(50, 0.0).to_radians();
    let dx = ax * rot.cos() + ay * rot.sin();
    let dy = ay * rot.cos() - ax * rot.sin();
    let (sx, sy) = (e.f(41, 1.0), e.f(42, 1.0));
    let [w, h] = u.page_size;
    let pts: Vec<DVec2> = e.pairs.iter().filter(|p| p.code == 11).zip(e.pairs.iter().filter(|p| p.code == 21)).map(|(x, y)| DVec2::new(x.f() / w * pw - 0.5, (h - y.f()) / h * ph - 0.5)).collect();
    let img = crate::doc::Image {
        path: String::new(),
        pos: e.v3(10),
        u: dx * (w * sx / pw),
        v: dy * (h * sy / ph),
        size: [pw, ph],
        clip: (e.i(280, 0) & 1 != 0 && pts.len() >= 2).then_some(pts),
        ole: None,
        underlay: Some(Arc::new(u)),
    };
    Ok((img, why))
}

/// Text set along an arc (Express Tools' ARCALIGNEDTEXT), one text per
/// character, kept together as a group.
fn emit_arc_text(e: &RawEnt, ctx: &InsertCtx, doc: &mut Document) {
    use std::f64::consts::{FRAC_PI_2, TAU};
    let n = e.normal();
    let style = style_of(doc, e);
    let text: Vec<char> = e.s(1).unwrap_or("").chars().collect();
    let (h, radius) = (e.f(42, 2.5).max(1e-9), e.f(40, 0.0));
    if text.is_empty() || radius <= 0.0 {
        return;
    }
    let width = e.f(41, 1.0).max(1e-6);
    let spacing = e.f(43, 0.0);
    let offset = e.f(44, 0.0);
    let (start, mut end) = (e.f(50, 0.0).to_radians(), e.f(51, 0.0).to_radians());
    if end <= start {
        end += TAU;
    }
    let outward = e.i(71, 1) != 2;
    let convex = e.i(73, 1) != 2;
    let reverse = e.i(70, 0) != 0;
    // Where the baseline runs: the glyphs grow away from it.
    let r = match (convex, outward) {
        (true, true) => radius + offset,
        (true, false) => radius + offset + h,
        (false, true) => radius - offset - h,
        (false, false) => radius - offset,
    }
    .max(h * 0.1);
    let one = |c: char| {
        let mut t = Text::new(c.to_string(), DVec3::ZERO, h, &style);
        t.width = width;
        t
    };
    let widths: Vec<f64> = text.iter().map(|c| if c.is_whitespace() { h * width * 0.6 } else { let l = crate::text::layout(&one(*c)); l.corners[0].distance(l.corners[1]) }).collect();
    let total: f64 = widths.iter().sum::<f64>() + spacing * (text.len() - 1) as f64;
    let span = (end - start) * r;
    // Reading runs clockwise when the letters stand outward.
    let sign = if outward { -1.0 } else { 1.0 };
    let (from, gap) = match e.i(72, 1) {
        1 if text.len() > 1 => (0.0, spacing + (span - total).max(0.0) / (text.len() - 1) as f64),
        2 => (0.0, spacing),
        3 => ((span - total).max(0.0), spacing),
        _ => ((span - total).max(0.0) / 2.0, spacing),
    };
    let begin = if outward { end } else { start };
    let mut along = from;
    let order: Vec<usize> = if reverse { (0..text.len()).rev().collect() } else { (0..text.len()).collect() };
    let mut ents = Vec::new();
    for k in order {
        let a = begin + sign * (along + widths[k] / 2.0) / r;
        along += widths[k] + gap;
        if text[k].is_whitespace() {
            continue;
        }
        let mut t = one(text[k]);
        t.halign = 1;
        t.normal = n;
        t.pos = ocs_to_wcs(e.v3(10) + DVec3::new(a.cos(), a.sin(), 0.0) * r, n);
        t.rotation = a + sign * FRAC_PI_2;
        ents.push(Entity::new(0, EntColor::ByBlock, Geom::Text(Box::new(t))));
    }
    push_group(doc, e, ctx, "*ARCTEXT", ents);
}

/// A subdivision mesh at its base level: vertices (92 then 10s), then
/// faces (93, then 90s: a corner count followed by vertex indices).
fn read_mesh(e: &RawEnt) -> Vec<MeshFace> {
    let mut c = Cursor { pairs: &e.pairs, i: 0 };
    while c.peek().is_some_and(|p| p.code != 92) {
        c.i += 1;
    }
    let count = c.n(92).max(0) as usize;
    let mut verts = Vec::with_capacity(count);
    for _ in 0..count {
        verts.push(read_point(&mut c, 10));
    }
    while c.peek().is_some_and(|p| p.code != 93) {
        c.i += 1;
    }
    let size = c.n(93).max(0) as usize;
    let list: Vec<i64> = (0..size).map(|_| c.n(90)).collect();
    let mut faces = Vec::new();
    let mut i = 0;
    while i < list.len() {
        let k = list[i].max(0) as usize;
        let idx: Option<Vec<DVec3>> = list.get(i + 1..i + 1 + k).map(|ix| ix.iter().filter_map(|&j| verts.get(j as usize).copied()).collect());
        i += 1 + k;
        let Some(p) = idx.filter(|p| p.len() == k && k >= 3) else { continue };
        if k == 4 {
            faces.push(MeshFace { pts: [p[0], p[1], p[2], p[3]], hidden: 0 });
            continue;
        }
        // A fan of triangles; the edges inside the polygon are hidden.
        for j in 1..k - 1 {
            let mut hidden = 0;
            if j > 1 {
                hidden |= 1;
            }
            if j < k - 2 {
                hidden |= 4 | 8;
            }
            faces.push(MeshFace { pts: [p[0], p[j], p[j + 1], p[j + 1]], hidden });
        }
    }
    faces
}

/// A SHAPE's strokes in the drawing: the named shape from the drawing's
/// shape files, sized, slanted, turned and placed.
fn shape_strokes(e: &RawEnt, files: &[String]) -> Option<Vec<Vec<DVec3>>> {
    let name = e.s(2)?;
    let (font, glyph) = files.iter().filter_map(|f| crate::text::shx(f)).find_map(|f| f.shape(name).map(|g| (f, g)))?;
    let size = e.f(40, 1.0);
    let scale = if font.has_header { size / font.above.max(1e-9) } else { size };
    let (sx, sy) = (scale * e.f(41, 1.0), scale);
    let (rot, obl) = (e.f(50, 0.0).to_radians(), e.f(51, 0.0).to_radians());
    let (n, at) = (e.normal(), e.v3(10));
    let (cr, sr) = (rot.cos(), rot.sin());
    let place = |p: DVec2| {
        let q = DVec2::new(p.x * sx + p.y * sy * obl.tan(), p.y * sy);
        let r = DVec2::new(q.x * cr - q.y * sr, q.x * sr + q.y * cr);
        ocs_to_wcs(at + r.extend(0.0), n)
    };
    Some(glyph.strokes.iter().map(|s| s.iter().map(|p| place(*p)).collect()).collect())
}

fn push_group(doc: &mut Document, e: &RawEnt, ctx: &InsertCtx, name: &str, mut ents: Vec<Entity>) {
    if ents.is_empty() {
        return;
    }
    // The pieces draw in the object's own linetype.
    for p in &mut ents {
        p.linetype = "BYBLOCK".into();
    }
    let block = Arc::new(crate::doc::Block::new(name, DVec3::ZERO, ents));
    push(doc, e, ctx, Geom::Insert(Box::new(crate::doc::Insert::new(block, DVec3::ZERO))));
}

fn read_point(c: &mut Cursor, base: i32) -> DVec3 {
    let x = c.f(base);
    let y = c.f(base + 10);
    let z = c.f(base + 20);
    DVec3::new(x, y, z)
}

/// A multiline: parallel lines along a path, each element offset along
/// the mitre at every vertex.
fn emit_mline(e: &RawEnt, ctx: &InsertCtx, doc: &mut Document) {
    let n = e.normal();
    let closed = e.i(71, 0) & 2 != 0;
    let n_elems = e.i(73, 0).max(0) as usize;
    let start = e.pairs.iter().position(|p| p.code == 11).unwrap_or(e.pairs.len());
    let mut c = Cursor { pairs: &e.pairs[start..], i: 0 };
    let mut lines: Vec<Vec<DVec3>> = vec![Vec::new(); n_elems];
    while c.peek().is_some_and(|p| p.code == 11) {
        let v = read_point(&mut c, 11);
        let _dir = read_point(&mut c, 12);
        let miter = read_point(&mut c, 13);
        for line in lines.iter_mut() {
            let count = c.n(74).max(0) as usize;
            let mut params = Vec::with_capacity(count);
            for _ in 0..count {
                params.push(c.f(41));
            }
            let fills = c.n(75).max(0) as usize;
            for _ in 0..fills {
                c.f(42);
            }
            line.push(v + miter * params.first().copied().unwrap_or(0.0));
        }
    }
    let ents: Vec<Entity> = lines
        .into_iter()
        .filter(|l| l.len() >= 2)
        .map(|l| Entity::new(0, EntColor::ByBlock, Geom::Polyline { verts: l.into_iter().map(|pos| PolyVertex { pos, bulge: 0.0 }).collect(), normal: n, closed }))
        .collect();
    push_group(doc, e, ctx, "*MLINE", ents);
}

/// A multileader: leader lines with arrowheads, landings and its text.
fn emit_mleader(e: &RawEnt, ctx: &InsertCtx, doc: &mut Document) {
    struct Leader {
        last: Option<DVec3>,
        dogleg: DVec3,
        dogleg_len: f64,
        lines: Vec<Vec<DVec3>>,
    }
    let mut text = String::new();
    let mut has_text = false;
    let (mut text_at, mut text_dir, mut text_h, mut width, mut attach) = (None, DVec3::X, 0.0, 0.0, 1);
    let mut arrow = 0.0;
    let mut normal = DVec3::Z;
    let mut leaders: Vec<Leader> = Vec::new();
    // 0 = context, 1 = in a leader, 2 = in a leader line, 3 = after the context.
    let mut depth = 0;
    let mut in_context = false;
    let ps = &e.pairs;
    let pt = |k: usize| {
        let y = ps.get(k + 1).filter(|q| q.code == ps[k].code + 10).map_or(0.0, Pair::f);
        let z = ps.get(k + 2).filter(|q| q.code == ps[k].code + 20).map_or(0.0, Pair::f);
        DVec3::new(ps[k].f(), y, z)
    };
    let (mut leader_type, mut has_dogleg, mut arrow_top) = (1, true, 0.0);
    for (k, p) in ps.iter().enumerate() {
        let v = p.value.trim();
        match (p.code, depth) {
            (300, _) if v == "CONTEXT_DATA{" => in_context = true,
            (301, _) => {
                in_context = false;
                depth = 3;
            }
            (302, _) if in_context => {
                depth = 1;
                leaders.push(Leader { last: None, dogleg: DVec3::X, dogleg_len: 0.0, lines: Vec::new() });
            }
            (303, _) => depth = 0,
            (304, 1) if v == "LEADER_LINE{" => {
                depth = 2;
                if let Some(l) = leaders.last_mut() {
                    l.lines.push(Vec::new());
                }
            }
            (305, 2) => depth = 1,
            (10, 2) => {
                if let Some(line) = leaders.last_mut().and_then(|l| l.lines.last_mut()) {
                    line.push(pt(k));
                }
            }
            (10, 1) => {
                if let Some(l) = leaders.last_mut() {
                    l.last = Some(pt(k));
                }
            }
            (11, 1) => {
                if let Some(l) = leaders.last_mut() {
                    l.dogleg = pt(k);
                }
            }
            (40, 1) => {
                if let Some(l) = leaders.last_mut() {
                    l.dogleg_len = p.f();
                }
            }
            _ if in_context && depth == 0 => match p.code {
                304 => text = p.value.clone(),
                290 => has_text = p.i() != 0,
                12 => text_at = Some(pt(k)),
                13 => text_dir = pt(k),
                11 => normal = pt(k).normalize_or(DVec3::Z),
                41 => text_h = p.f(),
                43 => width = p.f(),
                140 => arrow = p.f(),
                171 => attach = p.i(),
                _ => {}
            },
            (170, 3) => leader_type = p.i(),
            (291, 3) => has_dogleg = p.i() != 0,
            (42, 3) => arrow_top = p.f(),
            _ => {}
        }
    }
    let size = if arrow > 0.0 { arrow } else { arrow_top };
    let mut ents = Vec::new();
    for l in &leaders {
        let Some(last) = l.last else { continue };
        for line in &l.lines {
            let mut pts = line.clone();
            pts.push(last);
            pts.dedup_by(|a, b| a.distance(*b) < 1e-12);
            if pts.len() < 2 || leader_type == 0 {
                continue;
            }
            let g = if leader_type == 2 && pts.len() > 2 {
                Geom::Spline(Box::new(crate::doc::Spline { degree: 3, knots: Vec::new(), ctrl: Vec::new(), weights: Vec::new(), fit: pts.clone(), closed: false }))
            } else {
                Geom::Polyline { verts: pts.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal, closed: false }
            };
            ents.push(Entity::new(0, EntColor::ByBlock, g));
            ents.extend(arrow_head(pts[0], pts[1], size.min(pts[0].distance(pts[1]) * 0.5), normal));
        }
        if has_dogleg && l.dogleg_len > 0.0 && l.dogleg.length() > 0.0 {
            ents.push(Entity::new(0, EntColor::ByBlock, Geom::Line(last, last + l.dogleg.normalize() * l.dogleg_len)));
        }
    }
    if has_text && !text.is_empty()
        && let Some(at) = text_at
    {
        let mut pairs = vec![(1, text), (10, at.x.to_string()), (20, at.y.to_string()), (30, at.z.to_string())];
        pairs.extend([(40, text_h.to_string()), (41, width.to_string()), (71, attach.to_string())]);
        pairs.extend([(11, text_dir.x.to_string()), (21, text_dir.y.to_string()), (31, text_dir.z.to_string())]);
        pairs.extend([(210, normal.x.to_string()), (220, normal.y.to_string()), (230, normal.z.to_string())]);
        let raw = RawEnt { kind: "MTEXT".into(), pairs: pairs.into_iter().map(|(code, value)| Pair { code, value }).collect() };
        let t = read_mtext(&raw, doc);
        ents.push(Entity::new(0, EntColor::ByBlock, Geom::Text(Box::new(t))));
    }
    push_group(doc, e, ctx, "*MLEADER", ents);
}

fn emit_old_polyline(e: &RawEnt, verts: &[RawEnt], ctx: &InsertCtx, doc: &mut Document, blocks: &Blocks) {
    if hidden(e, blocks) {
        return;
    }
    let flags = e.i(70, 0);
    if flags & 64 != 0 {
        // Polyface mesh: vertices with flag 128 are faces indexing earlier vertices.
        let pts: Vec<DVec3> = verts.iter().filter(|v| v.i(70, 0) & 128 == 0 || v.i(70, 0) & 64 != 0).map(|v| v.v3(10)).collect();
        let mut faces = Vec::new();
        for v in verts.iter().filter(|v| v.i(70, 0) & 128 != 0 && v.i(70, 0) & 64 == 0) {
            // Negative index = edge from that vertex is invisible.
            let raw: Vec<i64> = [71, 72, 73, 74].iter().map(|c| v.i(*c, 0)).filter(|i| *i != 0).collect();
            let idx: Vec<usize> = raw.iter().map(|i| i.unsigned_abs() as usize).collect();
            if idx.len() >= 3 && idx.iter().all(|i| *i <= pts.len()) {
                let q = [pts[idx[0] - 1], pts[idx[1] - 1], pts[idx[2] - 1], pts[*idx.get(3).unwrap_or(&idx[2]) - 1]];
                let mut hidden = 0u8;
                for (k, r) in raw.iter().enumerate() {
                    if *r < 0 {
                        // For triangles the third edge closes back to the first point (bit 3).
                        let bit = if raw.len() == 3 && k == 2 { 3 } else { k };
                        hidden |= 1 << bit;
                    }
                }
                faces.push(MeshFace { pts: q, hidden });
            }
        }
        if !faces.is_empty() {
            push(doc, e, ctx, Geom::Mesh(faces));
        }
        return;
    }
    if flags & 16 != 0 {
        // Polygon mesh (M x N grid) -> quads.
        let (m, n) = (e.i(71, 0).max(0) as usize, e.i(72, 0).max(0) as usize);
        let pts: Vec<DVec3> = verts.iter().map(|v| v.v3(10)).collect();
        if m * n == pts.len() && m > 1 && n > 1 {
            let mut faces = Vec::new();
            for a in 0..m - 1 {
                for b in 0..n - 1 {
                    faces.push(MeshFace::quad([pts[a * n + b], pts[a * n + b + 1], pts[(a + 1) * n + b + 1], pts[(a + 1) * n + b]]));
                }
            }
            push(doc, e, ctx, Geom::Mesh(faces));
        }
        return;
    }
    let is3d = flags & 8 != 0;
    let n = if is3d { DVec3::Z } else { e.normal() };
    let elev = e.f(30, 0.0);
    let pv = verts
        .iter()
        .map(|v| {
            let p = v.v3(10);
            let pos = if is3d { p } else { ocs_to_wcs(DVec3::new(p.x, p.y, elev), n) };
            PolyVertex { pos, bulge: if is3d { 0.0 } else { v.f(42, 0.0) } }
        })
        .collect();
    push(doc, e, ctx, Geom::Polyline { verts: pv, normal: n, closed: flags & 1 != 0 });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dynamic block "램프" with two states and its frozen copy "*U5".
    fn dynamic_sample() -> String {
        let pairs: &[(i32, &str)] = &[
            (0, "SECTION"), (2, "TABLES"), (0, "TABLE"), (2, "BLOCK_RECORD"),
            (0, "BLOCK_RECORD"), (5, "1F"), (2, "램프"),
            (0, "BLOCK_RECORD"), (5, "2A"), (2, "*U5"), (1001, "AcDbBlockRepBTag"), (1070, "1"), (1005, "1F"),
            (0, "ENDTAB"), (0, "ENDSEC"),
            (0, "SECTION"), (2, "BLOCKS"),
            (0, "BLOCK"), (2, "램프"), (10, "0"), (20, "0"), (30, "0"),
            (0, "LINE"), (5, "A1"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"),
            (0, "CIRCLE"), (5, "A2"), (8, "0"), (10, "5"), (20, "5"), (40, "2"),
            (0, "POINT"), (5, "A3"), (8, "0"), (10, "0"), (20, "0"),
            (0, "ENDBLK"),
            (0, "BLOCK"), (2, "*U5"), (10, "0"), (20, "0"), (30, "0"),
            (0, "CIRCLE"), (5, "B1"), (8, "0"), (10, "5"), (20, "5"), (40, "2"),
            (0, "POINT"), (5, "B2"), (8, "0"), (10, "0"), (20, "0"),
            (0, "ENDBLK"), (0, "ENDSEC"),
            (0, "SECTION"), (2, "ENTITIES"),
            (0, "INSERT"), (8, "0"), (2, "*U5"), (10, "100"), (20, "0"), (30, "0"),
            (0, "ENDSEC"),
            (0, "SECTION"), (2, "OBJECTS"),
            (0, "BLOCKVISIBILITYPARAMETER"), (5, "C1"), (100, "AcDbBlockVisibilityParameter"), (281, "1"), (301, "모양"), (302, ""),
            (93, "2"), (331, "A1"), (331, "A2"),
            (92, "2"), (303, "선"), (94, "1"), (332, "A1"), (95, "0"), (303, "원"), (94, "1"), (332, "A2"), (95, "0"),
            (0, "ENDSEC"), (0, "EOF"),
        ];
        pairs.iter().map(|(c, v)| format!("{c}\n{v}\n")).collect()
    }

    #[test]
    fn reads_visibility_states_of_dynamic_blocks() {
        let (doc, _) = load(dynamic_sample().as_bytes()).unwrap();
        let lamp = doc.blocks.iter().find(|b| b.name == "램프").unwrap();
        let v = lamp.vis.as_ref().unwrap();
        assert_eq!(v.name, "모양");
        assert_eq!(v.states, ["선", "원"]);
        // The point is in no state's list: it always shows.
        assert_eq!(v.shown, [vec![true, false, true], vec![false, true, true]]);
        let Geom::Insert(ins) = &doc.entities[0].geom else { panic!() };
        assert_eq!(ins.block.name, "*U5");
        let src = ins.block.source.as_ref().unwrap();
        assert!(Arc::ptr_eq(src, lamp));
        assert_eq!(crate::block::guess_state(src, &ins.block), Some(1));

        // Switch to the other state: the line and the point show.
        let mut sw = (**ins).clone();
        crate::block::switch_block(&mut sw, src.clone());
        sw.state = 0;
        let kinds: Vec<&str> = crate::block::leaves(&sw).iter().map(|l| l.geom.kind_name()).collect();
        assert_eq!(kinds, ["선", "점"]);
        // Saved, it is a plain block of those two others can read.
        let mut out = doc.clone();
        out.entities[0].geom = Geom::Insert(Box::new(sw));
        let (back, _) = load(&crate::dxf_r2000::write(&out)).unwrap();
        let Geom::Insert(b) = &back.entities[0].geom else { panic!() };
        let kinds: Vec<&str> = b.block.ents.iter().map(|e| e.geom.kind_name()).collect();
        assert_eq!(kinds, ["선", "점"]);
        assert!(b.block.name.starts_with("*U"));
        assert!(b.pos.distance(DVec3::new(100.0, 0.0, 0.0)) < 1e-12);
    }

    const SAMPLE: &str = "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n0\nLAYER\n2\n벽체\n62\n1\n70\n0\n0\nENDTAB\n0\nENDSEC\n\
0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nBOX\n10\n0\n20\n0\n30\n0\n0\nLINE\n8\n0\n10\n0\n20\n0\n30\n0\n11\n1\n21\n0\n31\n0\n0\nENDBLK\n0\nENDSEC\n\
0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n벽체\n10\n0\n20\n0\n30\n0\n11\n10\n21\n0\n31\n0\n\
0\nINSERT\n8\n벽체\n2\nBOX\n10\n5\n20\n5\n30\n0\n41\n2\n42\n2\n43\n2\n50\n90\n\
0\nLWPOLYLINE\n8\n0\n90\n2\n70\n0\n10\n0\n20\n0\n42\n1\n10\n2\n20\n0\n\
0\nSPLINE\n8\n0\n0\nENDSEC\n0\nEOF\n";

    #[test]
    fn reads_layers_entities_and_inserts() {
        let (doc, rep) = load(SAMPLE.as_bytes()).unwrap();
        let wall = doc.layers.iter().position(|l| l.name == "벽체").unwrap();
        assert_eq!(doc.layers[wall].color.rgb(), Rgb(255, 0, 0));
        assert_eq!(doc.entities.len(), 3);
        // The insert stays one entity pointing at the BOX block.
        let Geom::Insert(ins) = &doc.entities[1].geom else { panic!() };
        assert_eq!(ins.block.name, "BOX");
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(doc.entities[1].layer, wall);
        // Its line: (0,0)-(1,0) scaled 2, rotated 90deg, moved to (5,5),
        // on layer 0 so drawn on the insert's layer.
        let leaves = crate::block::leaves(ins);
        let Geom::Line(a, b) = &leaves[0].geom else { panic!() };
        assert!((*a - DVec3::new(5.0, 5.0, 0.0)).length() < 1e-9, "{a}");
        assert!((*b - DVec3::new(5.0, 7.0, 0.0)).length() < 1e-9, "{b}");
        assert_eq!(leaves[0].layer, None);
        assert_eq!(rep.unsupported.get("SPLINE"), Some(&1));
    }

    #[test]
    fn bulge_makes_a_semicircle() {
        let (doc, _) = load(SAMPLE.as_bytes()).unwrap();
        let Geom::Polyline { verts, normal, closed } = &doc.entities[2].geom else { panic!() };
        let pts = geom::polyline_points(verts, *normal, *closed);
        // Bulge 1 from (0,0) to (2,0) = half circle of radius 1 around (1,0),
        // counter-clockwise, so it dips below the X axis.
        for p in &pts {
            assert!(((*p - DVec3::new(1.0, 0.0, 0.0)).length() - 1.0).abs() < 1e-9);
            assert!(p.y <= 1e-9);
        }
        assert!(pts.iter().any(|p| (p.y + 1.0).abs() < 1e-6));
    }

    #[test]
    fn decodes_cp949() {
        let (bytes, _, _) = encoding_rs::EUC_KR.encode("0\nSECTION\n2\nTABLES\n0\nLAYER\n2\n치수\n0\nENDSEC\n0\nEOF\n");
        let (doc, rep) = load(&bytes).unwrap();
        assert_eq!(rep.encoding, "EUC-KR");
        assert!(doc.layers.iter().any(|l| l.name == "치수"));
    }

    /// A drawing with these tables and entities, written as AutoCAD would.
    fn drawing(tables: &str, entities: &str) -> String {
        format!("0\nSECTION\n2\nTABLES\n{tables}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n")
    }

    #[test]
    fn reads_mesh_helix_and_remote_text() {
        // A unit cube mesh (ezdxf's), a helix and an RTEXT.
        let mut mesh = String::from("0\nMESH\n8\n0\n100\nAcDbSubDMesh\n71\n2\n72\n0\n91\n0\n92\n8\n");
        for (x, y, z) in [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)] {
            mesh += &format!("10\n{x}\n20\n{y}\n30\n{z}\n");
        }
        // Four quads, then one pentagon-ish face reusing corners.
        let faces: &[&[i32]] = &[&[0, 3, 2, 1], &[4, 5, 6, 7], &[0, 1, 5, 4], &[1, 2, 6, 5], &[2, 3, 7, 6, 2]];
        let list: Vec<i32> = faces.iter().flat_map(|f| std::iter::once(f.len() as i32).chain(f.iter().copied())).collect();
        mesh += &format!("93\n{}\n", list.len());
        for v in list {
            mesh += &format!("90\n{v}\n");
        }
        mesh += "94\n0\n95\n0\n90\n0\n";
        let mut helix = String::from("0\nHELIX\n8\n0\n100\nAcDbSpline\n70\n0\n71\n3\n72\n8\n73\n4\n74\n0\n");
        for k in [0, 0, 0, 0, 1, 1, 1, 1] {
            helix += &format!("40\n{k}\n");
        }
        for (x, y) in [(5, 0), (5, 3), (-5, 3), (-5, 0)] {
            helix += &format!("10\n{x}\n20\n{y}\n30\n0\n");
        }
        // The helix part's own points must not be taken for control points.
        helix += "100\nAcDbHelix\n90\n31\n91\n8\n10\n0\n20\n0\n30\n0\n11\n5\n21\n0\n31\n0\n12\n0\n22\n0\n32\n1\n40\n5\n41\n3\n42\n2\n290\n1\n280\n1\n";
        let rtext = "0\nRTEXT\n8\n0\n100\nRText\n10\n3\n20\n4\n30\n0\n50\n90\n40\n2.5\n7\nStandard\n70\n0\n1\n도면 이름\n";
        let (doc, rep) = load(drawing("", &(mesh + &helix + rtext)).as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Mesh(f) = &doc.entities[0].geom else { panic!("{}", doc.entities[0].geom.kind_name()) };
        assert_eq!(f.len(), 4 + 3, "four quads and a fan of three triangles");
        assert_eq!(f[0].pts[2], DVec3::new(1.0, 1.0, 0.0));
        let Geom::Spline(sp) = &doc.entities[1].geom else { panic!() };
        assert_eq!(sp.ctrl.len(), 4);
        let Geom::Text(t) = &doc.entities[2].geom else { panic!() };
        assert_eq!(t.text, "도면 이름");
        assert_eq!(t.pos, DVec3::new(3.0, 4.0, 0.0));
        assert!((t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn reads_arc_aligned_text() {
        // "ABC" on top of an arc of radius 10 from 0 to 180 degrees, centred.
        let e = "0\nARCALIGNEDTEXT\n8\n0\n100\nAcDbArcAlignedText\n1\nABC\n7\nStandard\n10\n0\n20\n0\n30\n0\n40\n10\n41\n1\n42\n2\n43\n0\n44\n0\n50\n0\n51\n180\n70\n0\n71\n1\n72\n4\n73\n1\n";
        let (doc, rep) = load(drawing("", e).as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Insert(ins) = &doc.entities[0].geom else { panic!() };
        let texts: Vec<&Text> = ins.block.ents.iter().filter_map(|e| if let Geom::Text(t) = &e.geom { Some(&**t) } else { None }).collect();
        assert_eq!(texts.iter().map(|t| t.text.as_str()).collect::<String>(), "ABC");
        // Centred: B near the top (letters differ in width), A to its left,
        // C to its right, all on the arc.
        assert!(texts[1].pos.x.abs() < 0.2, "{:?}", texts[1].pos);
        assert!(texts[0].pos.x < 0.0 && texts[2].pos.x > 0.0);
        for t in &texts {
            assert!((t.pos.length() - 10.0).abs() < 1e-9);
        }
        // Upright at the top, leaning along the arc either side.
        assert!(texts[1].rotation.abs() < 0.02);
        assert!(texts[0].rotation > 0.05 && texts[2].rotation < -0.05);
    }

    #[test]
    fn reads_shapes_from_the_drawings_shape_file() {
        // A shape file with one shape, "BOX": 4 along +X, then 4 up.
        let dir = std::env::temp_dir().join(format!("ttukttak-shape-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut shx = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
        let def = b"BOX\0\x40\x44\0";
        for v in [1u16, 1, 1, 1, def.len() as u16] {
            shx.extend(v.to_le_bytes());
        }
        shx.extend(def);
        std::fs::write(dir.join("testshp.shx"), shx).unwrap();
        crate::text::set_drawing_dir(Some(&dir));
        let tables = "0\nTABLE\n2\nSTYLE\n0\nSTYLE\n2\n\n70\n1\n3\ntestshp.shx\n0\nENDTAB\n";
        let e = "0\nSHAPE\n8\n0\n100\nAcDbShape\n10\n10\n20\n20\n30\n0\n40\n2\n2\nBOX\n50\n90\n";
        let (doc, rep) = load(drawing(tables, e).as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Insert(ins) = &doc.entities[0].geom else { panic!() };
        let Geom::Polyline { verts, .. } = &ins.block.ents[0].geom else { panic!() };
        let pts: Vec<DVec3> = verts.iter().map(|v| v.pos).collect();
        // Size 2, turned 90 degrees: +X becomes +Y.
        let want = [DVec3::new(10.0, 20.0, 0.0), DVec3::new(10.0, 28.0, 0.0), DVec3::new(2.0, 28.0, 0.0)];
        assert_eq!(pts.len(), 3);
        for (a, b) in pts.iter().zip(want) {
            assert!(a.distance(b) < 1e-9, "{pts:?}");
        }
        // Without the file: reported, not dropped silently.
        let (_, rep) = load(drawing(&tables.replace("testshp", "없는모양"), e).as_bytes()).unwrap();
        assert_eq!(rep.unsupported.len(), 1);
        crate::text::set_drawing_dir(None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reads_surfaces_like_bodies() {
        let mut e = String::from("0\nEXTRUDEDSURFACE\n8\n0\n100\nAcDbModelerGeometry\n70\n1\n");
        for l in crate::acis::tests::CONE.lines() {
            e += &format!("1\n{}\n", crate::acis::encrypt(l));
        }
        e += "100\nAcDbSurface\n71\n6\n72\n6\n100\nAcDbExtrudedSurface\n";
        let (doc, rep) = load(drawing("", &e).as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Solid(s) = &doc.entities[0].geom else { panic!() };
        assert_eq!(s.kind, crate::doc::SolidKind::Surface);
        assert!(!s.mesh.tris.is_empty());
    }

    #[test]
    fn non_drawing_objects_are_not_reported() {
        let e = "0\nLIGHT\n8\n0\n100\nAcDbLight\n1\n전등\n0\nCAMERA\n8\n0\n";
        let (doc, rep) = load(drawing("", e).as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty() && doc.entities.is_empty(), "{:?}", rep.unsupported);
    }

    #[test]
    fn reads_mpolygons_as_fill_and_outline() {
        // ezdxf's: a 10 x 10 square with a triangular hole, solid green fill.
        let e = "0\nMPOLYGON\n5\n2F\n100\nAcDbEntity\n8\n0\n62\n1\n100\nAcDbMPolygon\n70\n1\n10\n0.0\n20\n0.0\n30\n0.0\n210\n0.0\n220\n0.0\n230\n1.0\n2\nSOLID\n71\n1\n91\n2\n92\n3\n73\n1\n72\n0\n93\n4\n10\n0.0\n20\n0.0\n10\n10.0\n20\n0.0\n10\n10.0\n20\n10.0\n10\n0.0\n20\n10.0\n92\n2\n73\n1\n72\n0\n93\n3\n10\n3.0\n20\n3.0\n10\n6.0\n20\n3.0\n10\n6.0\n20\n6.0\n76\n1\n63\n3\n11\n0.0\n21\n0.0\n99\n0\n";
        let (doc, rep) = load(drawing("", e).as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Insert(ins) = &doc.entities[0].geom else { panic!() };
        let Geom::Hatch(h) = &ins.block.ents[0].geom else { panic!() };
        assert_eq!(h.loops.len(), 2);
        assert_eq!(h.loops[1].len(), 3);
        assert_eq!(ins.block.ents[0].color, EntColor::Color(Color::Aci(3)));
        let outlines = ins.block.ents.iter().filter(|e| matches!(e.geom, Geom::Polyline { closed: true, .. })).count();
        assert_eq!(outlines, 2);
    }

    #[test]
    fn draws_unknown_objects_from_their_proxy_graphics() {
        use crate::proxy::tests::{Writer, f};
        let mut poly = 2u32.to_le_bytes().to_vec();
        poly.extend(f(&[0.0, 0.0, 0.0, 20.0, 0.0, 0.0]));
        // Layer 1 in table order is "측점".
        let data = Writer::new().cmd(16, &1u32.to_le_bytes()).cmd(6, &poly).done();
        let hex: Vec<String> = data.chunks(127).map(|c| c.iter().map(|b| format!("{b:02X}")).collect()).collect();
        let tables = "0\nTABLE\n2\nLAYER\n0\nLAYER\n2\n0\n70\n0\n62\n7\n0\nLAYER\n2\n측점\n70\n0\n62\n1\n0\nENDTAB\n";
        // A Civil 3D object, and an ACAD_PROXY_ENTITY with the same picture.
        let mut e = format!("0\nAECC_COGO_POINT\n8\n0\n100\nAcDbEntity\n92\n{}\n", data.len());
        for h in &hex {
            e += &format!("310\n{h}\n");
        }
        e += "100\nAeccDbCogoPoint\n90\n7\n";
        e += &format!("0\nACAD_PROXY_ENTITY\n8\n0\n100\nAcDbProxyEntity\n90\n498\n91\n500\n92\n{}\n", data.len());
        for h in &hex {
            e += &format!("310\n{h}\n");
        }
        e += "93\n0\n";
        // One with no picture is still reported.
        e += "0\nAECC_ALIGNMENT\n8\n0\n100\nAcDbEntity\n";
        let (doc, rep) = load(drawing(tables, &e).as_bytes()).unwrap();
        assert_eq!(rep.unsupported.keys().collect::<Vec<_>>(), ["AECC_ALIGNMENT"]);
        assert_eq!(doc.entities.len(), 2);
        for ent in &doc.entities {
            let Geom::Insert(ins) = &ent.geom else { panic!() };
            let Geom::Polyline { verts, .. } = &ins.block.ents[0].geom else { panic!() };
            assert_eq!(verts[1].pos, DVec3::new(20.0, 0.0, 0.0));
            assert_eq!(doc.layers[ins.block.ents[0].layer].name, "측점");
        }
    }

    #[test]
    fn names_proxies_and_draws_from_the_dwgs_pictures() {
        use crate::proxy::tests::{Writer, f};
        let mut poly = 2u32.to_le_bytes().to_vec();
        poly.extend(f(&[0.0, 0.0, 0.0, 30.0, 0.0, 0.0]));
        let picture = Writer::new().cmd(6, &poly).done();
        // Classes 500 and 501; a wall with only the header for a picture,
        // and a surface whose ACIS can't be read, which the DWG has a
        // picture of (as dwgread gives it).
        let classes = "0\nSECTION\n2\nCLASSES\n0\nCLASS\n1\nTCH_WALL\n2\nTDbWall\n0\nCLASS\n1\nTCH_BLOCK_INSERT\n2\nTDbBlockInsert\n0\nENDSEC\n";
        let ents = "0\nACAD_PROXY_ENTITY\n5\n2A\n8\n0\n100\nAcDbProxyEntity\n90\n498\n91\n501\n92\n8\n310\n0800000000000000\n0\nEXTRUDEDSURFACE\n5\n2B\n8\n0\n100\nAcDbModelerGeometry\n";
        let text = format!("{classes}{}", drawing("", ents));
        let (doc, rep) = load(text.as_bytes()).unwrap();
        assert_eq!(doc.entities.len(), 0);
        let mut keys: Vec<&String> = rep.unsupported.keys().collect();
        keys.sort();
        assert_eq!(keys, ["EXTRUDEDSURFACE", "TCH_BLOCK_INSERT (그림 데이터 없음)"]);
        // Said apart, with what to do about it.
        let said: Vec<(bool, String)> = vec![
            (true, "아직 지원하지 않아 표시하지 못한 객체: EXTRUDEDSURFACE 1개".into()),
            (true, "그림 없이 저장되어 만든 프로그램 없이는 어디서도 보이지 않는 객체: TCH_BLOCK_INSERT 1개".into()),
            (false, NO_PICTURE_HINT.into()),
        ];
        assert_eq!(rep.messages(), said);
        let extra = Extra { previews: [("2B".to_string(), picture)].into_iter().collect(), ..Default::default() };
        let (doc, rep) = load_with(text.as_bytes(), extra).unwrap();
        assert_eq!(rep.unsupported.keys().collect::<Vec<_>>(), ["TCH_BLOCK_INSERT (그림 데이터 없음)"]);
        let Some(Geom::Insert(ins)) = doc.entities.first().map(|e| &e.geom) else { panic!("{:?}", doc.entities) };
        let Geom::Polyline { verts, .. } = &ins.block.ents[0].geom else { panic!() };
        assert_eq!(verts[1].pos, DVec3::new(30.0, 0.0, 0.0));
    }

    #[test]
    fn places_pdf_underlays_and_writes_them_back() {
        // A 144 x 72 pt page (2 x 1 inch = 50.8 x 25.4 mm), at (100, 50),
        // scale 2, turned 90 degrees, in a millimetre drawing.
        let dir = std::env::temp_dir().join(format!("ttukttak-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("배치도.pdf");
        std::fs::write(&file, crate::underlay::tests::pdf(144, 72)).unwrap();
        let path = file.to_string_lossy().to_string();
        let text = format!(
            "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nPDFUNDERLAY\n5\n80\n8\n0\n100\nAcDbUnderlayReference\n340\n81\n10\n100\n20\n50\n30\n0\n41\n2\n42\n2\n43\n2\n50\n90\n280\n10\n281\n100\n282\n0\n0\nENDSEC\n0\nSECTION\n2\nOBJECTS\n0\nPDFDEFINITION\n5\n81\n100\nAcDbUnderlayDefinition\n1\n{path}\n2\n1\n0\nENDSEC\n0\nEOF\n"
        );
        let (doc, rep) = load(text.as_bytes()).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Image(img) = &doc.entities[0].geom else { panic!() };
        let u = img.underlay.as_ref().unwrap();
        assert!((u.page_size[0] - 50.8).abs() < 1e-9 && (u.page_size[1] - 25.4).abs() < 1e-9);
        assert!(img.embedded().is_some());
        // Corners: the page's width runs up (+Y), its height to -X.
        let o = img.outline();
        let (lo, hi) = o.iter().fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(a, b), p| (a.min(*p), b.max(*p)));
        assert!(lo.distance(DVec3::new(100.0 - 50.8, 50.0, 0.0)) < 1e-6, "{lo}");
        assert!(hi.distance(DVec3::new(100.0, 50.0 + 101.6, 0.0)) < 1e-6, "{hi}");

        // Saved and read again: the same place.
        let (back, rep) = load(&crate::dxf_r2000::write(&doc)).unwrap();
        assert!(rep.unsupported.is_empty(), "{:?}", rep.unsupported);
        let Geom::Image(b) = &back.entities[0].geom else { panic!() };
        assert_eq!(b.underlay.as_ref().unwrap().path, path);
        for (p, q) in b.outline().iter().zip(&o) {
            assert!(p.distance(*q) < 1e-6, "{p} {q}");
        }
        // Without the file: reported, kept as a frame, and written back.
        let gone = text.replace(&path, "C:\\없는 폴더\\없음.pdf");
        let (kept, rep) = load(gone.as_bytes()).unwrap();
        assert_eq!(rep.unsupported.keys().collect::<Vec<_>>(), ["PDFUNDERLAY (파일 없음, 틀만 표시)"]);
        let Geom::Image(k) = &kept.entities[0].geom else { panic!() };
        assert!(k.underlay.as_ref().unwrap().picture.is_none());
        let saved = encoding_rs::EUC_KR.decode(&crate::dxf_r2000::write(&kept)).0.into_owned();
        assert!(saved.contains("PDFUNDERLAY") && saved.contains("없음.pdf"));
        // The same scale and place as the original said.
        let num = |src: &str, code: &str| -> f64 {
            let at = src.find("AcDbUnderlayReference").unwrap();
            let lines: Vec<&str> = src[at..].lines().map(str::trim).collect();
            let k = lines.iter().position(|l| *l == code).unwrap();
            lines[k + 1].parse().unwrap()
        };
        for code in ["41", "10", "20", "50"] {
            assert!((num(&saved, code) - num(&gone, code)).abs() < 1e-6, "{code}: {} vs {}", num(&saved, code), num(&gone, code));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
