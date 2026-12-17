//! Editing session: document, selection, undo history and the running
//! command. The GUI and the script runner both drive it.

use crate::doc::{Document, Geom};
use crate::geom;
use crate::pick::GeomCache;
use crate::tools::{self, Command, Ctx, Input, Op, Step};
use glam::DVec3;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

/// The block editor: the drawing is set aside while one block's contents
/// are the document being edited.
pub struct BlockEdit {
    pub block: Arc<crate::doc::Block>,
    /// Base point the block will have (BASE changes it).
    pub base: DVec3,
    outer: Document,
    undo: Vec<Document>,
    redo: Vec<Document>,
    modified: bool,
    /// Document version right after opening: anything later is an edit.
    opened_at: u64,
}

const UNDO_LIMIT: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Input,
    Info,
    Error,
}

pub struct Session {
    pub doc: Document,
    pub cache: GeomCache,
    /// Bumped on every document change (geometry, layers, colours).
    pub version: u64,
    /// Bumped when the selection changes.
    pub sel_version: u64,
    pub sel: BTreeSet<usize>,
    undo: Vec<Document>,
    redo: Vec<Document>,
    pub cmd: Option<Box<dyn Command>>,
    /// The running command is waiting for its selection set.
    pub selecting: bool,
    last_cmd: Option<String>,
    pub log: Vec<(LogKind, String)>,
    pub modified: bool,
    pub path: Option<PathBuf>,
    /// Working plane normal (set by the view).
    pub normal: DVec3,
    /// Current cursor point in the working plane, for direct distance entry.
    pub cursor: Option<DVec3>,
    /// Entity under the cursor (set by the viewport).
    pub hover: Option<usize>,
    coalesce: Option<u64>,
    /// Set while a block is open in the block editor.
    pub block_edit: Option<BlockEdit>,
    /// The model's geometry while a sheet is shown, for its viewports, and
    /// what it was built from.
    pub model_cache: Option<GeomCache>,
    model_key: (usize, usize, u64),
}

impl Default for Session {
    fn default() -> Self {
        let doc = Document::default();
        Session {
            cache: GeomCache::build(&doc),
            doc,
            version: 1,
            sel_version: 1,
            sel: BTreeSet::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            cmd: None,
            selecting: false,
            last_cmd: None,
            log: Vec::new(),
            modified: false,
            path: None,
            normal: DVec3::Z,
            cursor: None,
            hover: None,
            coalesce: None,
            block_edit: None,
            model_cache: None,
            model_key: (0, 0, 0),
        }
    }
}

impl Session {
    pub fn set_document(&mut self, doc: Document, path: Option<PathBuf>) {
        self.cancel();
        self.block_edit = None;
        self.doc = doc;
        self.doc.text_height = self.doc.suggested_text_height();
        if let Some(dir) = path.as_ref().and_then(|p| p.parent()) {
            self.doc.folder = Some(dir.to_path_buf());
        }
        self.path = path;
        self.undo.clear();
        self.redo.clear();
        self.modified = false;
        self.clear_selection();
        self.changed();
    }

    fn changed(&mut self) {
        self.cache = GeomCache::build(&self.doc);
        self.refresh_model_cache();
        self.version += 1;
    }

    /// Rebuilds the model's geometry when a sheet is shown and the model
    /// (or the layers and linetypes that draw it) is not what it was.
    fn refresh_model_cache(&mut self) {
        if self.doc.space.is_none() {
            self.model_cache = None;
            return;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for l in &self.doc.layers {
            (&l.name, &l.linetype).hash(&mut h);
        }
        self.doc.ltscale.to_bits().hash(&mut h);
        self.doc.linetypes.len().hash(&mut h);
        let m = self.doc.model_entities();
        let key = (m.as_ptr() as usize, m.len(), h.finish());
        if self.model_cache.is_none() || key != self.model_key {
            self.model_cache = Some(GeomCache::build_for(&self.doc, m));
            self.model_key = key;
        }
    }

    /// Adds an empty sheet after the others; returns its index.
    pub fn add_layout(&mut self) -> usize {
        let name = self.doc.new_layout_name();
        let order = self.doc.layouts.iter().map(|l| l.order).max().unwrap_or(0) + 1;
        self.edit_doc(None, |d| d.layouts.push(crate::doc::Layout { name, order, entities: Vec::new(), limits: None }));
        self.info(format!("배치를 추가했습니다: {}", self.doc.layouts.last().unwrap().name));
        self.doc.layouts.len() - 1
    }

    /// Renames sheet `k`; refused when another sheet has the name.
    pub fn rename_layout(&mut self, k: usize, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || k >= self.doc.layouts.len() {
            return false;
        }
        if name.eq_ignore_ascii_case("Model") || name == "모형" || self.doc.layouts.iter().enumerate().any(|(j, l)| j != k && l.name.eq_ignore_ascii_case(name)) {
            self.error(format!("이미 있는 이름입니다: {name}"));
            return false;
        }
        let name = name.to_string();
        self.edit_doc(None, |d| d.layouts[k].name = name);
        true
    }

    /// Deletes sheet `k` with everything on it; shows the model if it was shown.
    pub fn delete_layout(&mut self, k: usize) {
        if k >= self.doc.layouts.len() || self.block_edit.is_some() {
            return;
        }
        if self.doc.space == Some(k) {
            self.set_space(None);
        }
        let name = self.doc.layouts[k].name.clone();
        self.edit_doc(None, |d| {
            d.layouts.remove(k);
            if let Some(j) = d.space
                && j > k
            {
                d.space = Some(j - 1);
            }
        });
        self.info(format!("배치를 지웠습니다: {name}"));
    }

    /// Shows model space (`None`) or sheet `k`. Not an edit: it is not undone.
    pub fn set_space(&mut self, to: Option<usize>) {
        if self.block_edit.is_some() || to == self.doc.space {
            return;
        }
        self.cancel();
        self.clear_selection();
        self.doc.set_space(to);
        // Undo steps were taken in the other space; their indices no longer fit.
        for d in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            d.set_space(to);
        }
        self.changed();
    }

    pub fn info(&mut self, s: impl Into<String>) {
        self.push_log(LogKind::Info, s.into());
    }

    pub fn error(&mut self, s: impl Into<String>) {
        self.push_log(LogKind::Error, s.into());
    }

    fn push_log(&mut self, k: LogKind, s: String) {
        self.log.push((k, s));
        if self.log.len() > 500 {
            self.log.drain(..100);
        }
    }

    // --- selection -------------------------------------------------------

    pub fn clear_selection(&mut self) {
        if !self.sel.is_empty() {
            self.sel.clear();
            self.sel_version += 1;
        }
    }

    pub fn select(&mut self, items: impl IntoIterator<Item = usize>, remove: bool) {
        for i in items {
            if remove {
                self.sel.remove(&i);
            } else if self.doc.is_visible(i) {
                self.sel.insert(i);
            }
        }
        self.sel_version += 1;
    }

    pub fn select_all(&mut self) {
        let all: Vec<usize> = (0..self.doc.entities.len()).filter(|i| self.doc.is_visible(*i)).collect();
        self.select(all, false);
    }

    // --- edits -----------------------------------------------------------

    fn snapshot(&mut self) {
        self.undo.push(self.doc.clone());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.modified = true;
    }

    pub fn apply(&mut self, ops: Vec<Op>) {
        self.coalesce = None;
        self.snapshot();
        self.apply_ops(ops);
    }

    /// Like `apply`, but repeated edits with the same key (dragging a value
    /// in the properties panel) share one undo step.
    pub fn apply_coalesced(&mut self, ops: Vec<Op>, key: u64) {
        if self.coalesce != Some(key) {
            self.snapshot();
            self.coalesce = Some(key);
        }
        self.apply_ops(ops);
    }

    /// Change the document directly (layers, colours) as one undo step.
    pub fn edit_doc(&mut self, key: Option<u64>, f: impl FnOnce(&mut Document)) {
        match key {
            Some(k) if self.coalesce == Some(k) => {}
            _ => self.snapshot(),
        }
        self.coalesce = key;
        f(&mut self.doc);
        self.changed();
    }

    fn apply_ops(&mut self, ops: Vec<Op>) {
        let mut deletes = Vec::new();
        for op in ops {
            match op {
                Op::Set(i, g) => {
                    if let Some(e) = self.doc.entities.get_mut(i) {
                        e.geom = g;
                    }
                }
                Op::Add(e) => self.doc.entities.push(e),
                Op::AddBlock(b) => self.doc.blocks.push(b),
                Op::Delete(v) => deletes.extend(v),
            }
        }
        if !deletes.is_empty() {
            deletes.sort_unstable();
            deletes.dedup();
            for i in deletes.into_iter().rev() {
                if i < self.doc.entities.len() {
                    self.doc.entities.remove(i);
                }
            }
            self.clear_selection();
        }
        self.changed();
    }

    pub fn undo(&mut self) {
        self.cancel();
        match self.undo.pop() {
            Some(d) => {
                self.redo.push(std::mem::replace(&mut self.doc, d));
                self.after_history("실행 취소");
            }
            None => self.error("더 이상 취소할 작업이 없습니다."),
        }
    }

    pub fn redo(&mut self) {
        self.cancel();
        match self.redo.pop() {
            Some(d) => {
                self.undo.push(std::mem::replace(&mut self.doc, d));
                self.after_history("다시 실행");
            }
            None => self.error("다시 실행할 작업이 없습니다."),
        }
    }

    // --- block editor ----------------------------------------------------

    /// The block name of the one selected insert, if that is the selection.
    pub fn selected_insert(&self) -> Option<String> {
        let [i] = self.sel.iter().copied().collect::<Vec<_>>()[..] else { return None };
        match &self.doc.entities.get(i)?.geom {
            Geom::Insert(ins) => Some(ins.block.name.clone()),
            _ => None,
        }
    }

    /// Opens block `name` in the block editor.
    pub fn begin_block_edit(&mut self, name: &str) -> bool {
        if let Some(be) = &self.block_edit {
            self.error(format!("이미 '{}' 블록을 편집하고 있습니다. 먼저 닫으세요 (BC).", be.block.name));
            return false;
        }
        let Some(block) = self.doc.block(name).cloned() else {
            self.error(format!("'{name}' 블록이 없습니다."));
            return false;
        };
        // A dynamic block's frozen copy: edit the dynamic block itself.
        let block = block.source.clone().unwrap_or(block);
        if block.name.starts_with('*') {
            self.error("이름 없는 블록(치수·지시선·표 등의 그림)은 편집할 수 없습니다.");
            return false;
        }
        self.cancel();
        let mut work = self.doc.clone();
        work.entities = block.ents.clone();
        let outer = std::mem::replace(&mut self.doc, work);
        self.block_edit = Some(BlockEdit {
            block: block.clone(),
            base: block.base,
            outer,
            undo: std::mem::take(&mut self.undo),
            redo: std::mem::take(&mut self.redo),
            modified: self.modified,
            opened_at: 0,
        });
        self.coalesce = None;
        self.clear_selection();
        self.changed();
        if let Some(be) = &mut self.block_edit {
            be.opened_at = self.version;
        }
        self.info(format!("블록 편집기: '{}' — 기준점은 원점의 빨간 표시입니다. 다 고치면 BC(블록 닫기).", block.name));
        if block.vis.is_some() {
            self.info("동적 블록입니다: 편집기에는 모든 가시성 상태의 객체가 함께 보이고, 고쳐서 저장하면 상태 구분이 없어집니다.");
        }
        true
    }

    /// Whether the block editor has changes not yet put into the block.
    pub fn block_edit_changed(&self) -> bool {
        self.block_edit.as_ref().is_some_and(|b| b.opened_at != self.version || b.base != b.block.base)
    }

    /// Leaves the block editor, writing the contents back into the block
    /// (and so into every insert of it) when `save`.
    pub fn end_block_edit(&mut self, save: bool) -> bool {
        let changed = self.block_edit_changed();
        let Some(be) = self.block_edit.take() else { return false };
        self.cancel();
        if !(save && changed) {
            self.doc = be.outer;
            self.undo = be.undo;
            self.redo = be.redo;
            self.modified = be.modified;
            self.coalesce = None;
            self.clear_selection();
            self.changed();
            self.info(if changed { "블록 편집을 취소했습니다." } else { "블록 편집기를 닫았습니다." });
            return true;
        }
        let old = be.block.clone();
        let new = Arc::new(crate::doc::Block::new(old.name.clone(), be.base, self.doc.entities.clone()));
        if crate::block::uses(&new, &old) {
            self.block_edit = Some(be);
            self.error("블록 안에 그 블록 자신을 넣을 수는 없습니다. 해당 삽입을 지운 뒤 닫으세요.");
            return false;
        }
        let work = std::mem::take(&mut self.doc);
        let mut outer = be.outer;
        let before = outer.clone();
        // Layers, styles and blocks made while editing stay.
        outer.layers = work.layers;
        outer.styles = work.styles;
        outer.linetypes = work.linetypes;
        outer.blocks = work.blocks;
        if outer.current_layer >= outer.layers.len() {
            outer.current_layer = 0;
        }
        let key = |b: &crate::doc::Block| -> Vec<String> {
            crate::block::attdefs(b).iter().map(|d| format!("{}|{:?}|{}|{}|{}", d.tag, d.text.pos, d.text.height, d.text.rotation, d.flags)).collect()
        };
        let sync = key(&old) != key(&new);
        let count = outer.entities.iter().filter(|e| matches!(&e.geom, Geom::Insert(i) if Arc::ptr_eq(&i.block, &old))).count();
        crate::block::replace(&mut outer, &old, new, sync);
        self.doc = outer;
        self.undo = be.undo;
        self.undo.push(before);
        self.redo.clear();
        self.modified = true;
        self.coalesce = None;
        self.clear_selection();
        self.changed();
        self.info(format!("'{}' 블록을 저장했습니다. 삽입 {count}개에 반영했습니다.", old.name));
        true
    }

    fn after_history(&mut self, what: &str) {
        self.coalesce = None;
        self.modified = true;
        self.clear_selection();
        self.changed();
        self.info(what);
    }

    pub fn erase_selection(&mut self) {
        if !self.sel.is_empty() {
            let n = self.sel.len();
            self.apply(vec![Op::Delete(self.sel.iter().copied().collect())]);
            self.info(format!("{n}개 객체를 지웠습니다."));
        }
    }

    // --- commands --------------------------------------------------------

    pub fn start(&mut self, name: &str) -> bool {
        // Korean IME left on: "ㅣ" means L, "채" means CO, and so on.
        let found = tools::by_name(name).or_else(|| crate::hangul::to_keys(name).and_then(|k| tools::by_name(&k)));
        match found {
            Some(c) if c.name() == "블록 편집" && self.selected_insert().is_some() => {
                // A selected insert says which block.
                self.last_cmd = Some(name.to_string());
                let b = self.selected_insert().unwrap();
                self.begin_block_edit(&b)
            }
            Some(c) if c.name() == "블록 닫기" && self.block_edit.is_none() => {
                self.error("블록 편집기가 열려 있지 않습니다.");
                false
            }
            Some(c) => {
                self.last_cmd = Some(name.to_string());
                self.start_cmd(c);
                true
            }
            None => {
                self.error(format!("알 수 없는 명령: {name}"));
                false
            }
        }
    }

    pub fn start_cmd(&mut self, c: Box<dyn Command>) {
        self.cancel();
        self.push_log(LogKind::Input, format!("명령: {}", c.name()));
        let needs = c.needs_selection();
        self.cmd = Some(c);
        if needs {
            if self.sel.is_empty() {
                self.selecting = true;
            } else {
                self.confirm_selection();
            }
        }
    }

    /// Finish the "select objects" stage of the running command.
    fn confirm_selection(&mut self) {
        self.selecting = false;
        let sel: Vec<usize> = self.sel.iter().copied().collect();
        if sel.is_empty() {
            self.cancel();
            return;
        }
        let step = {
            let ctx = Ctx { doc: &self.doc, normal: self.normal, hover: self.hover };
            self.cmd.as_mut().unwrap().selected(sel, &ctx)
        };
        self.clear_selection();
        self.handle(step);
    }

    pub fn cancel(&mut self) {
        if self.cmd.take().is_some() {
            self.info("*취소*");
        }
        self.selecting = false;
    }

    /// Esc: cancel the command, or clear the selection.
    pub fn escape(&mut self) {
        if self.cmd.is_some() {
            self.cancel();
        } else {
            self.clear_selection();
        }
    }

    pub fn feed(&mut self, inp: Input) {
        if self.selecting {
            if let Input::Enter = inp {
                self.confirm_selection();
            }
            return;
        }
        let Some(cmd) = self.cmd.as_mut() else { return };
        let ctx = Ctx { doc: &self.doc, normal: self.normal, hover: self.hover };
        let step = cmd.input(inp, &ctx);
        self.handle(step);
    }

    fn handle(&mut self, step: Step) {
        match step {
            Step::Continue => {}
            Step::Message(m) => self.error(m),
            Step::Done => self.cmd = None,
            Step::EditBlock(name) => {
                self.cmd = None;
                self.begin_block_edit(&name);
            }
            Step::CloseBlock(save) => {
                self.cmd = None;
                self.end_block_edit(save);
            }
            Step::SelectMore => {
                self.clear_selection();
                self.selecting = true;
            }
            Step::Fail(m) => {
                self.cmd = None;
                self.error(m);
            }
            Step::SetBase(p) => {
                self.cmd = None;
                match &mut self.block_edit {
                    Some(be) => {
                        be.base = p;
                        self.info(format!("기준점을 {:.4}, {:.4} 으로 바꿉니다. 블록을 저장하면 반영되고, 기존 삽입은 제자리에 남습니다.", p.x, p.y));
                    }
                    None => self.error("기준점 바꾸기(BASE)는 블록 편집기 안에서 씁니다."),
                }
            }
            Step::Commit(ops, keep) => {
                self.apply(ops);
                if !keep {
                    self.cmd = None;
                }
            }
        }
    }

    pub fn point(&mut self, p: DVec3) {
        self.feed(Input::Point(p));
    }

    pub fn enter(&mut self) {
        if self.cmd.is_none() && !self.selecting {
            if let Some(c) = self.last_cmd.clone() {
                self.start(&c);
            }
            return;
        }
        self.feed(Input::Enter);
    }

    /// A line typed into the command line.
    pub fn submit(&mut self, text: &str) {
        if self.wants_text() {
            let raw = text.trim_end_matches(['\r', '\n']).to_string();
            self.push_log(LogKind::Input, format!("{}  {raw}", self.prompt()));
            if raw.trim().is_empty() {
                self.enter();
            } else {
                self.feed(Input::Raw(raw));
            }
            return;
        }
        let t = text.trim();
        if t.is_empty() {
            self.enter();
            return;
        }
        if self.cmd.is_none() {
            self.push_log(LogKind::Input, t.to_string());
            let keys = crate::hangul::to_keys(t).unwrap_or_else(|| t.to_uppercase());
            match keys.as_str() {
                "U" | "UNDO" => self.undo(),
                _ if t == "취소" => self.undo(),
                "REDO" => self.redo(),
                _ => {
                    self.start(t);
                }
            }
            return;
        }
        self.push_log(LogKind::Input, format!("{}  {t}", self.prompt()));
        let base = self.cmd.as_ref().and_then(|c| c.base());
        let wants_number = self.cmd.as_ref().is_some_and(|c| c.wants_number());
        if let Some(p) = parse_point(t, base, self.normal) {
            self.feed(Input::Point(p));
        } else if let Ok(v) = t.parse::<f64>() {
            if wants_number {
                self.feed(Input::Number(v));
            } else if let Some(b) = base {
                // Direct distance: along the rubber band towards the cursor.
                let dir = self.cursor.map(|c| c - b).filter(|d| d.length() > 1e-12).map(|d| d.normalize());
                let dir = dir.unwrap_or(geom::plane_axes(self.normal).0);
                self.feed(Input::Point(b + dir * v));
            } else {
                self.error("좌표는 x,y 또는 x,y,z 형식으로 입력하세요.");
            }
        } else {
            // Keyword options ("C", "Y") typed with the Korean IME on.
            let keyword = match crate::hangul::to_keys(t) {
                Some(k) if !matches!(t, "예" | "아니오") => k,
                _ => t.to_uppercase(),
            };
            self.feed(Input::Text(keyword));
        }
    }

    pub fn prompt(&self) -> String {
        if self.selecting {
            let what = self.cmd.as_ref().and_then(|c| c.select_prompt()).map(|p| format!("{}: {p}", self.cmd.as_ref().unwrap().name())).unwrap_or_else(|| "객체 선택".into());
            return format!("{what} ({}개 선택됨) <Enter: 확인>:", self.sel.len());
        }
        match &self.cmd {
            Some(c) => format!("{}: {}", c.name(), c.prompt()),
            None => "명령:".into(),
        }
    }

    pub fn preview(&self, cursor: DVec3) -> Vec<Geom> {
        match &self.cmd {
            Some(c) if !self.selecting => c.preview(cursor, &Ctx { doc: &self.doc, normal: self.normal, hover: self.hover }),
            _ => Vec::new(),
        }
    }

    pub fn base(&self) -> Option<DVec3> {
        self.cmd.as_ref().filter(|_| !self.selecting).and_then(|c| c.base())
    }

    /// The command wants a point next (so snapping applies).
    pub fn wants_point(&self) -> bool {
        self.cmd.as_ref().is_some_and(|c| !c.wants_pick()) && !self.selecting
    }

    pub fn wants_text(&self) -> bool {
        self.cmd.as_ref().is_some_and(|c| c.wants_text()) && !self.selecting
    }

    pub fn wants_pick(&self) -> bool {
        self.cmd.as_ref().is_some_and(|c| c.wants_pick()) && !self.selecting
    }

    pub fn active_name(&self) -> Option<&'static str> {
        self.cmd.as_ref().map(|c| c.name())
    }

    pub fn working_set(&self) -> Vec<usize> {
        self.cmd.as_ref().map(|c| c.working_set().to_vec()).unwrap_or_default()
    }
}

/// "x,y", "x,y,z", "@dx,dy[,dz]" or "@dist<angle".
pub fn parse_point(t: &str, base: Option<DVec3>, normal: DVec3) -> Option<DVec3> {
    let (rel, body) = match t.strip_prefix('@') {
        Some(b) => (true, b),
        None => (false, t),
    };
    let origin = if rel { base.unwrap_or(DVec3::ZERO) } else { DVec3::ZERO };
    if let Some((d, a)) = body.split_once('<') {
        let (d, a): (f64, f64) = (d.trim().parse().ok()?, a.trim().parse().ok()?);
        let (ax, ay) = geom::plane_axes(normal);
        let base = if rel { origin } else { base.unwrap_or(DVec3::ZERO) };
        let a = a.to_radians();
        return Some(base + (ax * a.cos() + ay * a.sin()) * d);
    }
    let parts: Vec<f64> = body.split(',').map(|s| s.trim().parse().ok()).collect::<Option<_>>()?;
    let v = match parts.as_slice() {
        [x, y] => DVec3::new(*x, *y, 0.0),
        [x, y, z] => DVec3::new(*x, *y, *z),
        [_] if rel => return None,
        _ => return None,
    };
    Some(origin + v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Session, lines: &[&str]) {
        for l in lines {
            s.submit(l);
        }
    }

    #[test]
    fn places_text_line_by_line() {
        let mut s = Session::default();
        run(&mut s, &["DT", "10,20", "5", "0", "도면 제목", "둘째 줄", ""]);
        assert!(s.cmd.is_none());
        assert_eq!(s.doc.entities.len(), 2);
        let Geom::Text(a) = &s.doc.entities[0].geom else { panic!() };
        let Geom::Text(b) = &s.doc.entities[1].geom else { panic!() };
        assert_eq!(a.text, "도면 제목", "spaces are part of the text");
        assert_eq!(a.pos, DVec3::new(10.0, 20.0, 0.0));
        assert!((b.pos.y - (20.0 - 5.0 * crate::text::LINE_SPACING)).abs() < 1e-9);
        // Typed with the Korean IME on, the command name still works.
        run(&mut s, &["ㅇㅅ", "0,0", "", "", "x", ""]);
        assert_eq!(s.doc.entities.len(), 3);
    }

    #[test]
    fn makes_inserts_and_explodes_blocks() {
        let mut s = Session::default();
        run(&mut s, &["L", "0,0", "10,0", "", "C", "5,5", "2"]);
        assert_eq!(s.doc.entities.len(), 2);
        s.select_all();
        run(&mut s, &["B", "의자", "0,0"]);
        assert_eq!(s.doc.entities.len(), 1, "both became one insert");
        assert_eq!(s.doc.blocks.len(), 1);
        let Geom::Insert(first) = &s.doc.entities[0].geom else { panic!() };
        // In place: the insert draws the line where it was.
        assert!(geom::strips(&s.doc.entities[0].geom)[0][1].distance(DVec3::new(10.0, 0.0, 0.0)) < 1e-9);
        assert_eq!(first.block.name, "의자");
        // Same name again is refused.
        s.select_all();
        run(&mut s, &["B", "의자"]);
        assert!(s.cmd.is_some());
        s.cancel();
        // Insert twice as big, turned 90 degrees, at (100,0).
        run(&mut s, &["I", "의자", "S", "2", "R", "90", "100,0"]);
        assert_eq!(s.doc.entities.len(), 2);
        let line = geom::strips(&s.doc.entities[1].geom)[0].clone();
        assert!(line[1].distance(DVec3::new(100.0, 20.0, 0.0)) < 1e-9, "{:?}", line);
        // Both inserts share one definition.
        let (Geom::Insert(a), Geom::Insert(b)) = (&s.doc.entities[0].geom, &s.doc.entities[1].geom) else { panic!() };
        assert!(std::sync::Arc::ptr_eq(&a.block, &b.block));
        s.clear_selection();
        s.select([1], false);
        run(&mut s, &["X"]);
        assert_eq!(s.doc.entities.len(), 3);
        let Geom::Line(_, e) = &s.doc.entities[1].geom else { panic!("{}", s.doc.entities[1].geom.kind_name()) };
        assert!(e.distance(DVec3::new(100.0, 20.0, 0.0)) < 1e-9);
        let Geom::Circle { radius, .. } = &s.doc.entities[2].geom else { panic!() };
        assert!((radius - 4.0).abs() < 1e-9);
        // Undo brings the insert back.
        s.undo();
        assert!(matches!(s.doc.entities[1].geom, Geom::Insert(_)));
    }

    #[test]
    fn sheets_made_renamed_and_deleted() {
        let mut s = Session::default();
        run(&mut s, &["REC", "0,0", "200,100"]);
        // A viewport only on a sheet.
        run(&mut s, &["MVIEW", "0,0", "100,100"]);
        assert_eq!(s.doc.entities.len(), 1);
        let k = s.add_layout();
        assert_eq!(s.doc.layouts[k].name, "배치1");
        s.set_space(Some(k));
        assert!(s.doc.entities.is_empty() && s.model_cache.is_some());
        run(&mut s, &["MVIEW", "10,10", "110,60"]);
        let Some(Geom::Viewport(v)) = s.doc.entities.first().map(|e| &e.geom) else { panic!("no viewport") };
        // The whole model (200 x 100) fits the 100 x 50 window.
        let m = v.model_to_sheet();
        for (p, q) in [(DVec3::ZERO, DVec3::new(10.0, 10.0, 0.0)), (DVec3::new(200.0, 100.0, 0.0), DVec3::new(110.0, 60.0, 0.0))] {
            let got = m.transform_point3(p).truncate();
            assert!(got.distance(q.truncate()) < 3.0, "{p} → {got}");
        }
        assert!(s.rename_layout(k, "평면도"));
        let k2 = s.add_layout();
        assert!(!s.rename_layout(k2, "평면도"), "names are unique");
        s.delete_layout(k);
        assert_eq!(s.doc.space, None, "back to the model");
        assert_eq!(s.doc.layouts.len(), 1);
        assert_eq!(s.doc.entities.len(), 1);
        s.undo();
        assert_eq!(s.doc.layouts[0].name, "평면도");
        assert_eq!(s.doc.layout_entities(0).len(), 1, "the sheet comes back with its viewport");
    }

    #[test]
    fn attributes_and_the_block_editor() {
        let mut s = Session::default();
        let ins_of = |s: &Session, i: usize| match &s.doc.entities[i].geom {
            Geom::Insert(x) => (**x).clone(),
            g => panic!("{}", g.kind_name()),
        };
        // A title box with one attribute: tag, prompt, default, place.
        run(&mut s, &["REC", "0,0", "40,10", "ATT", "도면명", "도면 이름", "무제", "2,4"]);
        assert!(matches!(s.doc.entities[1].geom, Geom::AttDef(_)));
        s.select_all();
        run(&mut s, &["B", "표제", "0,0"]);
        // Made in place: the definition's default shows on the new insert.
        assert_eq!(ins_of(&s, 0).attribs[0].text.text, "무제");
        // Inserting asks the value; a typed answer is kept with spaces.
        run(&mut s, &["I", "표제", "100,0", "1층 평면도"]);
        let b = ins_of(&s, 1);
        assert_eq!(b.attribs.len(), 1);
        assert_eq!(b.attribs[0].text.text, "1층 평면도");
        assert!(b.attribs[0].text.pos.distance(DVec3::new(102.0, 4.0, 0.0)) < 1e-9);
        // The definition itself is not drawn by the insert, only the value.
        let strips = s.cache.strips[1].len();

        // Edit the block: a circle and a second attribute.
        s.clear_selection();
        s.select([1], false);
        run(&mut s, &["BE"]);
        assert!(s.block_edit.is_some());
        assert_eq!(s.doc.entities.len(), 2, "the block's own contents");
        run(&mut s, &["C", "35,5", "3", "ATT", "축척", "", "1/100", "30,1"]);
        run(&mut s, &["BC", ""]);
        assert!(s.block_edit.is_none());
        assert_eq!(s.doc.entities.len(), 2);
        let (a, b) = (ins_of(&s, 0), ins_of(&s, 1));
        assert!(std::sync::Arc::ptr_eq(&a.block, &b.block));
        assert_eq!(b.block.ents.len(), 4);
        assert!(s.cache.strips[1].len() > strips, "the circle shows in the insert");
        // Values kept, new tag gets its default, moved with the insert.
        assert_eq!(b.attribs.iter().map(|a| a.text.text.as_str()).collect::<Vec<_>>(), ["1층 평면도", "1/100"]);
        assert!(b.attribs[1].text.pos.distance(DVec3::new(130.0, 1.0, 0.0)) < 1e-9);
        assert_eq!(s.doc.blocks.iter().filter(|x| x.name == "표제").count(), 1);

        // One undo step takes the whole edit back.
        s.undo();
        assert_eq!(ins_of(&s, 1).block.ents.len(), 2);
        assert_eq!(ins_of(&s, 1).attribs.len(), 1);

        // Leaving without saving changes nothing.
        s.select([0], false);
        run(&mut s, &["BE"]);
        s.select_all();
        s.erase_selection();
        run(&mut s, &["BC", "N"]);
        assert_eq!(ins_of(&s, 0).block.ents.len(), 2);

        // A block may not contain itself.
        run(&mut s, &["BE", "표제", "I", "표제", "0,0", ""]);
        run(&mut s, &["BC", "Y"]);
        assert!(s.block_edit.is_some(), "refused, still editing");
        s.end_block_edit(false);
    }

    #[test]
    fn a_new_base_point_keeps_inserts_in_place() {
        let mut s = Session::default();
        let world = |s: &Session, i: usize| geom::strips(&s.doc.entities[i].geom).concat();
        run(&mut s, &["L", "0,0", "10,0", ""]);
        s.select_all();
        run(&mut s, &["B", "막대", "0,0"]);
        run(&mut s, &["I", "막대", "S", "2", "R", "90", "100,0"]);
        // A block holding an insert of it, placed too.
        s.clear_selection();
        s.select([1], false);
        run(&mut s, &["B", "묶음", "100,0", "I", "묶음", "200,50"]);
        let before: Vec<Vec<DVec3>> = (0..s.doc.entities.len()).map(|i| world(&s, i)).collect();

        run(&mut s, &["BE", "막대", "BASE", "10,0"]);
        assert!(s.block_edit_changed(), "a new base alone is a change");
        run(&mut s, &["BC", ""]);
        let bar = s.doc.blocks.iter().find(|b| b.name == "막대").unwrap();
        assert_eq!(bar.base, DVec3::new(10.0, 0.0, 0.0));
        for (i, was) in before.iter().enumerate() {
            let now = world(&s, i);
            assert_eq!(now.len(), was.len());
            for (a, b) in now.iter().zip(was) {
                assert!(a.distance(*b) < 1e-9, "entity {i}: {a} vs {b}");
            }
        }
        // The insert's point is now the line's far end.
        let Geom::Insert(ins) = &s.doc.entities[0].geom else { panic!() };
        assert!(ins.pos.distance(DVec3::new(10.0, 0.0, 0.0)) < 1e-9, "{}", ins.pos);
        // Outside the block editor BASE only explains itself.
        run(&mut s, &["BASE", "0,0"]);
        assert!(s.log.last().is_some_and(|(k, _)| *k == LogKind::Error));
    }

    #[test]
    fn places_tolerance_frames() {
        let mut s = Session::default();
        run(&mut s, &["TOL", "없는기호"]);
        assert!(s.wants_text(), "asks again");
        run(&mut s, &["POS", "Ø0.1(M)", "A B C", "50,50"]);
        assert!(s.cmd.is_none());
        let Geom::Tolerance(t) = &s.doc.entities[0].geom else { panic!() };
        assert_eq!(t.text, "{\\Fgdt;j}%%v{\\Fgdt;n}0.1{\\Fgdt;m}%%v%%vA%%vB%%vC");
        assert_eq!(t.pos, DVec3::new(50.0, 50.0, 0.0));
        // Picked by its frame, moved like the rest.
        assert!(!s.cache.regions[0].is_empty());
        s.select([0], false);
        run(&mut s, &["M", "0,0", "10,0"]);
        let Geom::Tolerance(t) = &s.doc.entities[0].geom else { panic!() };
        assert_eq!(t.pos, DVec3::new(60.0, 50.0, 0.0));
        let m = geom::mirror_across(DVec3::ZERO, DVec3::X);
        let Geom::Tolerance(r) = geom::transform(&s.doc.entities[0].geom, &m) else { panic!() };
        assert!(r.pos.distance(DVec3::new(-60.0, 50.0, 0.0)) < 1e-9);
        assert!(r.normal.distance(DVec3::Z) < 1e-9 && r.dir.distance(DVec3::X) < 1e-9, "still reads left to right: {} {}", r.normal, r.dir);
    }

    #[test]
    fn draws_wipeouts_and_places_images() {
        let mut s = Session::default();
        run(&mut s, &["WIPEOUT", "0,0", "10,0", ""]);
        assert!(s.cmd.is_some(), "two points are not an area");
        run(&mut s, &["10,10", "0,10", ""]);
        let Geom::Wipeout(pts) = &s.doc.entities[0].geom else { panic!() };
        assert_eq!(pts.len(), 4);
        assert!(s.cache.covers[0].is_some());

        let dir = std::env::temp_dir().join(format!("ttukttak-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("그림 1.png");
        image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 30, 30, 255])).save(&file).unwrap();
        run(&mut s, &["IMAGE"]);
        assert!(s.wants_text());
        s.submit(&format!("\"{}\"", file.display()));
        run(&mut s, &["5,5", "80"]);
        let Geom::Image(img) = &s.doc.entities[1].geom else { panic!() };
        assert_eq!(img.size, [40.0, 20.0]);
        assert!((img.u.length() - 2.0).abs() < 1e-12, "80 wide over 40 pixels");
        let (lo, hi) = crate::doc::geom_bounds(&s.doc.entities[1].geom).unwrap();
        assert!(lo.distance(DVec3::new(5.0, 5.0, 0.0)) < 1e-9 && hi.distance(DVec3::new(85.0, 45.0, 0.0)) < 1e-9);
        assert!(std::path::Path::new(&img.path).is_file());
        // Unreadable files are refused, and the command waits for another.
        run(&mut s, &["IMAGE", "없는 파일.png"]);
        assert!(s.cmd.is_some());
        s.cancel();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mirrored_text_stays_readable() {
        let st = crate::doc::TextStyle::default();
        let t = crate::doc::Text::new("A".into(), DVec3::new(10.0, 0.0, 0.0), 2.0, &st);
        let m = geom::mirror_across(DVec3::ZERO, DVec3::X);
        let Geom::Text(r) = geom::transform(&Geom::Text(Box::new(t)), &m) else { panic!() };
        assert!((r.pos - DVec3::new(-10.0, 0.0, 0.0)).length() < 1e-9);
        assert!(r.rotation.abs() < 1e-9, "not reversed: {}", r.rotation);
        assert_eq!(r.halign, 2, "now ends at the mirrored insertion point");
        assert!((r.normal - DVec3::Z).length() < 1e-9);
    }

    #[test]
    fn draws_and_edits_with_typed_input() {
        let mut s = Session::default();
        run(&mut s, &["L", "0,0", "@100,0", "@0,50", "C"]);
        assert_eq!(s.doc.entities.len(), 3);
        run(&mut s, &["C", "0,0", "25"]);
        assert!(matches!(s.doc.entities[3].geom, Geom::Circle { radius, .. } if radius == 25.0));

        // Move the circle with a selection.
        s.select([3], false);
        run(&mut s, &["M", "0,0", "@10,10"]);
        let Geom::Circle { center, .. } = s.doc.entities[3].geom else { panic!() };
        assert_eq!(center, DVec3::new(10.0, 10.0, 0.0));

        // Copy without a prior selection: select, Enter, then base and targets.
        run(&mut s, &["CO"]);
        assert!(s.selecting);
        s.select([0], false);
        run(&mut s, &["", "0,0", "0,200", "0,400", ""]);
        assert_eq!(s.doc.entities.len(), 6);
        assert!(s.cmd.is_none());

        // Undo the last copy, redo it.
        s.undo();
        assert_eq!(s.doc.entities.len(), 5);
        s.redo();
        assert_eq!(s.doc.entities.len(), 6);

        // Rotate line 0 by 90 degrees about the origin.
        s.select([0], false);
        run(&mut s, &["RO", "0,0", "90"]);
        let Geom::Line(_, b) = s.doc.entities[0].geom else { panic!() };
        assert!(b.distance(DVec3::new(0.0, 100.0, 0.0)) < 1e-9);

        // Box and extrude.
        run(&mut s, &["BOX", "0,0", "@10,20", "30"]);
        let Geom::Mesh(f) = &s.doc.entities.last().unwrap().geom else { panic!() };
        assert_eq!(f.len(), 4 + 4); // 4 sides + 2 triangles per cap x 2 caps
        run(&mut s, &["REC", "100,100", "@50,50"]);
        let rect = s.doc.entities.len() - 1;
        s.select([rect], false);
        run(&mut s, &["EXT", "40"]);
        assert!(matches!(s.doc.entities.last().unwrap().geom, Geom::Mesh(_)));
    }

    #[test]
    fn direct_distance_follows_cursor() {
        let mut s = Session::default();
        run(&mut s, &["L", "0,0"]);
        s.cursor = Some(DVec3::new(0.0, 5.0, 0.0));
        run(&mut s, &["30", ""]);
        let Geom::Line(_, b) = s.doc.entities[0].geom else { panic!() };
        assert!(b.distance(DVec3::new(0.0, 30.0, 0.0)) < 1e-9);
    }

    #[test]
    fn parses_coordinates() {
        let b = Some(DVec3::new(10.0, 10.0, 0.0));
        assert_eq!(parse_point("1,2", b, DVec3::Z), Some(DVec3::new(1.0, 2.0, 0.0)));
        assert_eq!(parse_point("@1,2,3", b, DVec3::Z), Some(DVec3::new(11.0, 12.0, 3.0)));
        let p = parse_point("@10<90", b, DVec3::Z).unwrap();
        assert!(p.distance(DVec3::new(10.0, 20.0, 0.0)) < 1e-9);
        assert_eq!(parse_point("abc", b, DVec3::Z), None);
    }
}

