//! Blocks: defining, inserting, attributes, the base point, the block editor, exploding.

use crate::entities::drawing::model::{Entity, Geom};
use glam::DVec3;
use crate::entities::session::command::*;

/// Block name the last insert used.
pub static LAST_BLOCK: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn valid_block_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("이름을 입력하세요.");
    }
    if name.starts_with('*') || name.chars().any(|c| "<>/\\\":;?,|=`".contains(c)) {
        return Err("이름에 * < > / \\ \" : ; ? , | = ` 는 쓸 수 없습니다.");
    }
    Ok(())
}

#[derive(Default)]
pub struct BlockCmd {
    sel: Vec<usize>,
    name: Option<String>,
}

impl Command for BlockCmd {
    fn name(&self) -> &'static str {
        "블록"
    }
    fn prompt(&self) -> String {
        match &self.name {
            None => "블록 이름".into(),
            Some(_) => "기준점 지정".into(),
        }
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn selected(&mut self, sel: Vec<usize>, _: &Ctx) -> Step {
        self.sel = sel;
        Step::Continue
    }
    fn wants_text(&self) -> bool {
        self.name.is_none()
    }
    fn working_set(&self) -> &[usize] {
        &self.sel
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (&self.name, inp) {
            (None, Input::Raw(t) | Input::Text(t)) => {
                let t = t.trim().to_string();
                if let Err(e) = valid_block_name(&t) {
                    return Step::Message(e.into());
                }
                if ctx.doc.block(&t).is_some() {
                    return Step::Message(format!("'{t}' 블록이 이미 있습니다. 다른 이름을 쓰세요."));
                }
                self.name = Some(t);
                Step::Continue
            }
            (Some(name), Input::Point(base)) => {
                // Entities stay where they are: the insert at the base point
                // puts them back in place.
                let ents: Vec<Entity> = self.sel.iter().filter_map(|&i| ctx.doc.entities.get(i).cloned()).collect();
                let block = std::sync::Arc::new(crate::entities::drawing::model::Block::new(name.clone(), base, ents));
                let mut ins = crate::entities::drawing::model::Insert::new(block.clone(), base);
                crate::entities::drawing::block::sync_attribs(&mut ins);
                *LAST_BLOCK.lock().unwrap() = name.clone();
                Step::Commit(vec![Op::AddBlock(block), Op::Delete(self.sel.clone()), Op::Add(ctx.new_entity(Geom::Insert(Box::new(ins))))], false)
            }
            (_, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
}

#[derive(Default)]
pub struct InsertCmd {
    block: Option<std::sync::Arc<crate::entities::drawing::model::Block>>,
    scale: Option<f64>,
    rotation: f64,
    /// Waiting for: 1 scale, 2 rotation.
    option: u8,
    /// Placed at this point; asking attribute values, these so far.
    placed: Option<(DVec3, Vec<String>)>,
}

impl InsertCmd {
    fn make(&self, p: DVec3, ctx: &Ctx) -> Option<Geom> {
        let mut ins = crate::entities::drawing::model::Insert::new(self.block.clone()?, p);
        ins.scale = DVec3::splat(self.scale.unwrap_or(1.0));
        ins.rotation = self.rotation;
        ins.normal = ctx.normal;
        Some(Geom::Insert(Box::new(ins)))
    }

    /// The insert at `p` with these attribute values (defaults for the rest).
    fn finish(&self, p: DVec3, values: &[String], ctx: &Ctx) -> Step {
        let Some(Geom::Insert(mut ins)) = self.make(p, ctx) else { return Step::Done };
        let block = ins.block.clone();
        for (k, d) in crate::entities::drawing::block::attdefs(&block).into_iter().enumerate() {
            let v = values.get(k).cloned().unwrap_or_else(|| d.text.text.clone());
            let a = crate::entities::drawing::block::attrib_for(d, &ins, v);
            ins.attribs.push(a);
        }
        Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Insert(ins)))], false)
    }
}

impl Command for InsertCmd {
    fn name(&self) -> &'static str {
        "삽입"
    }
    fn prompt(&self) -> String {
        if let (Some(b), Some((_, vals))) = (&self.block, &self.placed)
            && let Some(d) = crate::entities::drawing::block::attdefs(b).get(vals.len())
        {
            let ask = if d.prompt.is_empty() { &d.tag } else { &d.prompt };
            return format!("{ask} <{}>", d.text.text);
        }
        match (&self.block, self.option) {
            (None, _) => {
                let last = LAST_BLOCK.lock().unwrap().clone();
                if last.is_empty() { "블록 이름 (? = 목록)".into() } else { format!("블록 이름 (? = 목록) <{last}>") }
            }
            (_, 1) => format!("축척 <{}>", crate::entities::drawing::dim::format_value(self.scale.unwrap_or(1.0))),
            (_, 2) => format!("회전 각도 <{}>", crate::entities::drawing::dim::format_value(self.rotation.to_degrees())),
            _ => "삽입점 지정 또는 [축척(S)/회전(R)]".into(),
        }
    }
    fn wants_text(&self) -> bool {
        self.block.is_none() || self.placed.is_some()
    }
    fn wants_number(&self) -> bool {
        self.option != 0
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if let Some((p, mut vals)) = self.placed.take() {
            let d = self.block.as_ref().map(|b| crate::entities::drawing::block::attdefs(b).len()).unwrap_or(0);
            match inp {
                Input::Raw(t) | Input::Text(t) => vals.push(t),
                Input::Enter => {
                    let b = self.block.clone().unwrap();
                    vals.push(crate::entities::drawing::block::attdefs(&b)[vals.len()].text.text.clone());
                }
                _ => {}
            }
            if vals.len() >= d {
                return self.finish(p, &vals, ctx);
            }
            self.placed = Some((p, vals));
            return Step::Continue;
        }
        if self.block.is_none() {
            let name = match inp {
                Input::Raw(t) | Input::Text(t) => t.trim().to_string(),
                Input::Enter => LAST_BLOCK.lock().unwrap().clone(),
                _ => return Step::Continue,
            };
            let named: Vec<&str> = ctx.doc.blocks.iter().map(|b| b.name.as_str()).filter(|n| !n.starts_with('*')).collect();
            if name.is_empty() && named.len() != 1 {
                return Step::Message(if named.is_empty() { "도면에 블록이 없습니다. 먼저 블록(B)을 만드세요.".into() } else { "블록 이름을 입력하세요.".into() });
            }
            if name == "?" {
                return Step::Message(format!("블록: {}", named.join(", ")));
            }
            let name = if name.is_empty() { named[0].to_string() } else { name };
            match ctx.doc.block(&name) {
                Some(b) => {
                    *LAST_BLOCK.lock().unwrap() = b.name.clone();
                    self.block = Some(b.clone());
                    Step::Continue
                }
                None => Step::Message(format!("'{name}' 블록이 없습니다. ?를 입력하면 목록이 나옵니다.")),
            }
        } else {
            match (self.option, inp) {
                (1, Input::Number(v)) if v != 0.0 => {
                    self.scale = Some(v);
                    self.option = 0;
                    Step::Continue
                }
                (2, Input::Number(v)) => {
                    self.rotation = v.to_radians();
                    self.option = 0;
                    Step::Continue
                }
                (1 | 2, Input::Enter) => {
                    self.option = 0;
                    Step::Continue
                }
                (0, Input::Text(t)) => {
                    self.option = match t.as_str() {
                        "S" | "축척" => 1,
                        "R" | "회전" => 2,
                        _ => return Step::Message("S 또는 R을 입력하세요.".into()),
                    };
                    Step::Continue
                }
                (0, Input::Point(p)) => {
                    if self.block.as_ref().is_some_and(|b| !crate::entities::drawing::block::attdefs(b).is_empty()) {
                        self.placed = Some((p, Vec::new()));
                        return Step::Continue;
                    }
                    self.finish(p, &[], ctx)
                }
                (_, Input::Enter) => Step::Done,
                _ => Step::Continue,
            }
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        if let Some((p, _)) = &self.placed {
            return self.make(*p, ctx).into_iter().collect();
        }
        if self.option != 0 {
            return Vec::new();
        }
        self.make(cursor, ctx).into_iter().collect()
    }
}

/// Picks a new base point for the block in the block editor.
pub struct BaseCmd;

impl Command for BaseCmd {
    fn name(&self) -> &'static str {
        "기준점"
    }
    fn prompt(&self) -> String {
        "블록의 새 기준점 지정:".into()
    }
    fn input(&mut self, inp: Input, _: &Ctx) -> Step {
        match inp {
            Input::Point(p) => Step::SetBase(p),
            Input::Enter => Step::Done,
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
}

/// Defines an attribute: tag, prompt, default value, then where.
#[derive(Default)]
pub struct AttDefCmd {
    /// Tag, prompt, default as entered so far.
    given: Vec<String>,
}

impl AttDefCmd {
    fn make(&self, p: DVec3, ctx: &Ctx) -> Option<Geom> {
        let [tag, prompt, default] = self.given.as_slice() else { return None };
        let mut text = crate::entities::drawing::model::Text::new(default.clone(), p, ctx.doc.text_height, &ctx.doc.current_text_style());
        text.normal = ctx.normal;
        Some(Geom::AttDef(Box::new(crate::entities::drawing::model::AttDef { tag: tag.clone(), prompt: prompt.clone(), text, flags: 0 })))
    }
}

impl Command for AttDefCmd {
    fn name(&self) -> &'static str {
        "속성 정의"
    }
    fn prompt(&self) -> String {
        match self.given.len() {
            0 => "태그 입력 (예: 도면번호, 띄어쓰기 없이)".into(),
            1 => format!("프롬프트 입력 <{}>", self.given[0]),
            2 => "기본값 입력 <없음>".into(),
            _ => "삽입점 지정".into(),
        }
    }
    fn wants_text(&self) -> bool {
        self.given.len() < 3
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.given.len(), inp) {
            (0, Input::Raw(t) | Input::Text(t)) => {
                let t = t.trim().to_string();
                if t.is_empty() || t.contains(char::is_whitespace) {
                    return Step::Message("태그에는 띄어쓰기를 쓸 수 없습니다.".into());
                }
                self.given.push(t);
                Step::Continue
            }
            (0, Input::Enter) => Step::Done,
            (1, Input::Raw(t) | Input::Text(t)) => {
                self.given.push(t);
                Step::Continue
            }
            (1, Input::Enter) => {
                let tag = self.given[0].clone();
                self.given.push(tag);
                Step::Continue
            }
            (2, Input::Raw(t) | Input::Text(t)) => {
                self.given.push(t);
                Step::Continue
            }
            (2, Input::Enter) => {
                self.given.push(String::new());
                Step::Continue
            }
            (_, Input::Point(p)) => match self.make(p, ctx) {
                Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                None => Step::Continue,
            },
            (_, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        self.make(cursor, ctx).into_iter().collect()
    }
}

/// Opens a block in the block editor: the insert under the cursor or
/// selected, or a block by name.
pub struct BEditCmd;

impl Command for BEditCmd {
    fn name(&self) -> &'static str {
        "블록 편집"
    }
    fn block_editor(&self) -> Option<BlockEditor> {
        Some(BlockEditor::Opens)
    }
    fn prompt(&self) -> String {
        let last = LAST_BLOCK.lock().unwrap().clone();
        if last.is_empty() { "편집할 블록 이름 (? = 목록)".into() } else { format!("편집할 블록 이름 (? = 목록) <{last}>") }
    }
    fn wants_text(&self) -> bool {
        true
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        let name = match inp {
            Input::Raw(t) | Input::Text(t) => t.trim().to_string(),
            Input::Enter => LAST_BLOCK.lock().unwrap().clone(),
            _ => return Step::Continue,
        };
        let named: Vec<&str> = ctx.doc.blocks.iter().map(|b| b.name.as_str()).filter(|n| !n.starts_with('*')).collect();
        if name == "?" || name.is_empty() {
            return Step::Message(if named.is_empty() { "도면에 블록이 없습니다.".into() } else { format!("블록: {}", named.join(", ")) });
        }
        match ctx.doc.block(&name) {
            Some(b) => {
                *LAST_BLOCK.lock().unwrap() = b.name.clone();
                Step::EditBlock(b.name.clone())
            }
            None => Step::Message(format!("'{name}' 블록이 없습니다. ?를 입력하면 목록이 나옵니다.")),
        }
    }
}

/// Leaves the block editor.
pub struct BCloseCmd;

impl Command for BCloseCmd {
    fn name(&self) -> &'static str {
        "블록 닫기"
    }
    fn block_editor(&self) -> Option<BlockEditor> {
        Some(BlockEditor::Closes)
    }
    fn prompt(&self) -> String {
        "변경 내용을 블록에 저장할까요? [예(Y)/아니오(N)] <Y>".into()
    }
    fn input(&mut self, inp: Input, _: &Ctx) -> Step {
        match inp {
            Input::Enter => Step::CloseBlock(true),
            Input::Text(t) if t == "Y" || t == "예" => Step::CloseBlock(true),
            Input::Text(t) if t == "N" || t == "아니오" => Step::CloseBlock(false),
            _ => Step::Message("Y 또는 N을 입력하세요.".into()),
        }
    }
}
