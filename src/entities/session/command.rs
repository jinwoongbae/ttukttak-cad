//! Commands: small state machines the session feeds with points, numbers
//! and keywords. Each feature brings its own; this is what they share.

use crate::entities::drawing::model::{Document, EntColor, Entity, Geom, PolyVertex};
use glam::DVec3;

pub enum Input {
    Point(DVec3),
    Number(f64),
    /// A keyword option, upper-cased.
    Text(String),
    Enter,
    /// An object picked by clicking, and the point on it nearest the click.
    Pick(Option<usize>, DVec3),
    /// Free text, exactly as typed (text content).
    Raw(String),
}

pub enum Op {
    Add(Entity),
    /// A new block definition.
    AddBlock(std::sync::Arc<crate::entities::drawing::model::Block>),
    Set(usize, Geom),
    Delete(Vec<usize>),
}

pub enum Step {
    Continue,
    /// Apply these edits; `true` keeps the command running.
    Commit(Vec<Op>, bool),
    Done,
    /// Keep running, but tell the user something.
    Message(String),
    /// Open this block in the block editor.
    EditBlock(String),
    /// Leave the block editor, keeping the changes or not.
    CloseBlock(bool),
    /// The block being edited gets this base point.
    SetBase(DVec3),
    /// Select objects again (a second set), then `selected` once more.
    SelectMore,
    /// Stop, telling the user why.
    Fail(String),
}

pub struct Ctx<'a> {
    pub doc: &'a Document,
    /// Working plane normal.
    pub normal: DVec3,
    /// Entity under the cursor, for commands that pick objects.
    pub hover: Option<usize>,
}

impl Ctx<'_> {
    pub fn new_entity(&self, geom: Geom) -> Entity {
        Entity::new(self.doc.current_layer, EntColor::ByLayer, geom)
    }
}

/// How a command's preview is drawn over the drawing.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewLook {
    #[default]
    Plain,
    /// What will be taken away (red); the object under the cursor is not lit.
    Removes,
    /// An area being filled.
    Fills,
}

/// A command's part in the block editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BlockEditor {
    /// Opens it (on the selected insert's block when there is one).
    Opens,
    /// Closes it; nothing to do when none is open.
    Closes,
}

pub trait Command {
    fn name(&self) -> &'static str;
    fn prompt(&self) -> String;
    /// Needs a selection set before it starts taking input.
    fn needs_selection(&self) -> bool {
        false
    }
    /// Called once the selection is confirmed.
    fn selected(&mut self, _sel: Vec<usize>, _ctx: &Ctx) -> Step {
        Step::Continue
    }
    /// What to say while objects are being selected, if not the usual.
    fn select_prompt(&self) -> Option<String> {
        None
    }
    /// Bare numbers typed now are values (radius, angle…), not distances.
    fn wants_number(&self) -> bool {
        false
    }
    /// The command line is taking free text: spaces are part of it.
    fn wants_text(&self) -> bool {
        false
    }
    /// The next click picks an object rather than a point.
    fn wants_pick(&self) -> bool {
        false
    }
    /// Point the rubber band, ortho and direct distance work from.
    fn base(&self) -> Option<DVec3> {
        None
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step;
    /// Temporary geometry showing what the next input would do.
    fn preview(&self, _cursor: DVec3, _ctx: &Ctx) -> Vec<Geom> {
        Vec::new()
    }
    /// Entity indices the command is working on (highlighted).
    fn working_set(&self) -> &[usize] {
        &[]
    }
    fn preview_look(&self) -> PreviewLook {
        PreviewLook::Plain
    }
    fn block_editor(&self) -> Option<BlockEditor> {
        None
    }
    /// It starts from a file the user picks first: what to call the kind of
    /// file, and its extensions (the path is then typed in as text).
    fn file_first(&self) -> Option<(&'static str, &'static [&'static str])> {
        None
    }
}

pub fn line(a: DVec3, b: DVec3) -> Geom {
    Geom::Line(a, b)
}

pub fn poly(pts: &[DVec3], normal: DVec3, closed: bool) -> Geom {
    Geom::Polyline { verts: pts.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal, closed }
}

/// Height of the last text placed, so the next one defaults to it.
pub static LAST_TEXT_HEIGHT: std::sync::Mutex<Option<f64>> = std::sync::Mutex::new(None);

pub fn default_text_height(doc: &Document) -> f64 {
    LAST_TEXT_HEIGHT.lock().unwrap().unwrap_or_else(|| doc.suggested_text_height())
}
