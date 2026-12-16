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
    let Extra { mut vis, acis } = extra;
    let mut doc = Document::default();
    doc.layer_index("0");
    let mut raw_blocks: HashMap<String, Block> = HashMap::new();
    let mut entities: Vec<RawEnt> = Vec::new();
    let mut image_files: HashMap<String, String> = HashMap::new();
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
                "HEADER" => {
                    if let Some(k) = body.iter().position(|p| p.code == 9 && p.value.trim() == "$LTSCALE")
                        && let Some(v) = body.get(k + 1).filter(|p| p.code == 40)
                        && v.f() > 0.0
                    {
                        doc.ltscale = v.f();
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
    let blocks = Blocks { raw: raw_blocks, built: RefCell::new(HashMap::new()), building: RefCell::new(HashSet::new()), image_files, dim_text: tables.dim_text, acis, switched: vis.iter().flat_map(|v| v.all.iter().cloned()).collect(), vis, rep_source };
    let ctx = InsertCtx { m: DMat4::IDENTITY, layer: None, color: EntColor::ByLayer};
    emit_all(&entities, &blocks, &ctx, &mut doc, report, None);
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
            if name.is_empty() || e.i(70, 0) & 1 != 0 {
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
        "3DSOLID" | "REGION" | "BODY" => {
            let kind = match e.kind.as_str() {
                "REGION" => crate::doc::SolidKind::Region,
                "BODY" => crate::doc::SolidKind::Body,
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
        "SEQEND" | "VIEWPORT" => {}
        other => *report.unsupported.entry(other.to_string()).or_default() += 1,
    }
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
}
