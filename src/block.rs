//! Block inserts: what an insert shows, and moving inserts about.

use crate::doc::{AttDef, Attrib, Block, Document, EntColor, Geom, Insert, ocs_axes};
use glam::{DMat3, DMat4, DVec3};
use std::collections::HashMap;
use std::sync::Arc;

/// One drawable piece of an insert, in world coordinates.
pub struct Leaf {
    pub geom: Geom,
    /// `None`: on layer 0 inside the block, so on the insert's layer.
    pub layer: Option<usize>,
    /// `ByBlock` (or BYLAYER on layer 0): takes the insert's colour.
    pub color: EntColor,
    /// As the entity in the block has it; "BYBLOCK" takes the insert's.
    pub linetype: String,
    /// The entity's linetype scale times how much the inserts enlarge it.
    pub ltscale: f64,
}

/// Nesting deeper than this is treated as a mistake in the file.
const MAX_DEPTH: u32 = 16;

/// The insert's block contents, placed, with nested inserts opened up.
/// Attributes come last.
pub fn leaves(ins: &Insert) -> Vec<Leaf> {
    let mut out = Vec::new();
    collect(ins, &DMat4::IDENTITY, 0, &mut out);
    for a in ins.attribs.iter().filter(|a| !a.invisible) {
        out.push(Leaf { geom: Geom::Text(Box::new(a.text.clone())), layer: None, color: EntColor::ByBlock, linetype: String::new(), ltscale: 1.0 });
    }
    out
}

fn collect(ins: &Insert, outer: &DMat4, depth: u32, out: &mut Vec<Leaf>) {
    if depth > MAX_DEPTH {
        return;
    }
    let m = *outer * ins.matrix();
    let enlarge = (m.x_axis.truncate().length() + m.y_axis.truncate().length()) * 0.5;
    for e in ins.shown() {
        // Layer 0 (index 0) and BYBLOCK pass the insert's through.
        let layer = (e.layer != 0).then_some(e.layer);
        let inherits = |c: EntColor| c == EntColor::ByBlock || (c == EntColor::ByLayer && layer.is_none());
        match &e.geom {
            // Definitions show through the inserts' values, except
            // constant ones, which show their fixed value.
            Geom::AttDef(a) if !a.constant() || a.flags & crate::doc::ATT_INVISIBLE != 0 => {}
            Geom::AttDef(a) => out.push(Leaf {
                geom: crate::geom::transform(&Geom::Text(Box::new(a.text.clone())), &m),
                layer,
                color: if inherits(e.color) { EntColor::ByBlock } else { e.color },
                linetype: String::new(),
                ltscale: 1.0,
            }),
            Geom::Insert(child) => {
                let start = out.len();
                collect(child, &m, depth + 1, out);
                for a in child.attribs.iter().filter(|a| !a.invisible) {
                    out.push(Leaf { geom: crate::geom::transform(&Geom::Text(Box::new(a.text.clone())), &m), layer: None, color: EntColor::ByBlock, linetype: String::new(), ltscale: 1.0 });
                }
                // What the child passed through, it takes from its own entity.
                for leaf in &mut out[start..] {
                    if leaf.layer.is_none() {
                        leaf.layer = layer;
                    }
                    if leaf.color == EntColor::ByBlock || (leaf.color == EntColor::ByLayer && leaf.layer.is_none()) {
                        leaf.color = if inherits(e.color) { EntColor::ByBlock } else { e.color };
                    }
                    if leaf.linetype.eq_ignore_ascii_case("BYBLOCK") {
                        leaf.linetype = e.linetype.clone();
                    }
                    leaf.ltscale *= e.ltscale;
                }
            }
            g => out.push(Leaf {
                geom: crate::geom::transform(g, &m),
                layer,
                color: if inherits(e.color) { EntColor::ByBlock } else { e.color },
                linetype: e.linetype.clone(),
                ltscale: e.ltscale * enlarge,
            }),
        }
    }
}

/// The attribute definitions an insert asks values for, in order.
pub fn attdefs(b: &Block) -> Vec<&AttDef> {
    b.ents
        .iter()
        .filter_map(|e| match &e.geom {
            Geom::AttDef(a) if !a.constant() => Some(&**a),
            _ => None,
        })
        .collect()
}

/// The attribute an insert carries for `def`, holding `value`.
pub fn attrib_for(def: &AttDef, ins: &Insert, value: String) -> Attrib {
    let mut text = match crate::geom::transform(&Geom::Text(Box::new(def.text.clone())), &ins.matrix()) {
        Geom::Text(t) => *t,
        _ => unreachable!(),
    };
    text.text = value;
    Attrib { tag: def.tag.clone(), text, invisible: def.flags & crate::doc::ATT_INVISIBLE != 0 }
}

/// Brings an insert's attributes in line with its block's definitions:
/// values are kept by tag, placement and style come from the
/// definitions, new tags get their defaults, dropped tags go.
pub fn sync_attribs(ins: &mut Insert) {
    sync_attribs_since(ins, None);
}

/// Like `sync_attribs`, but attributes whose definition is the same as in
/// `before` (the block's previous version) stay exactly as they are, with
/// any placement or style given to this insert alone.
pub fn sync_attribs_since(ins: &mut Insert, before: Option<&Block>) {
    let old = std::mem::take(&mut ins.attribs);
    let defs: Vec<AttDef> = attdefs(&ins.block).into_iter().cloned().collect();
    let unchanged = |d: &AttDef| {
        before.is_some_and(|b| attdefs(b).iter().any(|o| o.tag == d.tag && o.prompt == d.prompt && o.flags == d.flags && same_text(&o.text, &d.text)))
    };
    for d in &defs {
        let had = old.iter().find(|a| a.tag.eq_ignore_ascii_case(&d.tag));
        match had {
            Some(a) if unchanged(d) => ins.attribs.push(a.clone()),
            _ => {
                let value = had.map_or_else(|| d.text.text.clone(), |a| a.text.text.clone());
                let a = attrib_for(d, ins, value);
                ins.attribs.push(a);
            }
        }
    }
}

fn same_text(a: &crate::doc::Text, b: &crate::doc::Text) -> bool {
    a.pos.distance(b.pos) < 1e-9 && a.height == b.height && a.rotation == b.rotation && a.style == b.style && a.halign == b.halign && a.valign == b.valign && a.width == b.width
}

/// Whether `b` uses `target`, itself or through nested inserts.
pub fn uses(b: &Block, target: &Arc<Block>) -> bool {
    b.ents.iter().any(|e| match &e.geom {
        Geom::Insert(i) => Arc::ptr_eq(&i.block, target) || uses(&i.block, target),
        _ => false,
    })
}

/// Puts `new` in place of block `old` everywhere: in the block table, in
/// every insert, and in the blocks that nest it (which become new blocks
/// themselves). Inserts of it get their attributes synced when `sync`.
///
/// When the new block has another base point, inserts of it move by the
/// difference, so what they show stays where it was.
pub fn replace(doc: &mut Document, old: &Arc<Block>, new: Arc<Block>, sync: bool) {
    let mut done: HashMap<*const Block, Arc<Block>> = HashMap::new();
    let shift = new.base - old.base;
    done.insert(Arc::as_ptr(old), new);
    let old_ptr = Arc::as_ptr(old);
    // An insert of the old block, moved to keep its contents in place.
    let keep_in_place = move |i: &mut Insert| {
        if Arc::as_ptr(&i.block) == old_ptr && shift != DVec3::ZERO {
            i.pos += i.matrix().transform_vector3(shift);
        }
    };
    fn swap(b: &Arc<Block>, done: &mut HashMap<*const Block, Arc<Block>>, keep: &dyn Fn(&mut Insert)) -> Arc<Block> {
        if let Some(n) = done.get(&Arc::as_ptr(b)) {
            return n.clone();
        }
        let mut changed = false;
        let ents: Vec<crate::doc::Entity> = b
            .ents
            .iter()
            .map(|e| {
                let mut e = e.clone();
                if let Geom::Insert(i) = &mut e.geom {
                    let nb = swap(&i.block, done, keep);
                    if !Arc::ptr_eq(&nb, &i.block) {
                        keep(i);
                        i.block = nb;
                        changed = true;
                    }
                }
                e
            })
            .collect();
        let out = if changed { Arc::new(Block { name: b.name.clone(), base: b.base, ents, vis: b.vis.clone(), source: b.source.clone() }) } else { b.clone() };
        done.insert(Arc::as_ptr(b), out.clone());
        out
    }
    for b in &mut doc.blocks {
        *b = swap(b, &mut done, &keep_in_place);
    }
    for e in doc.all_entities_mut() {
        if let Geom::Insert(i) = &mut e.geom {
            let was = Arc::as_ptr(&i.block);
            keep_in_place(i);
            i.block = swap(&i.block, &mut done, &keep_in_place);
            if sync && was == old_ptr {
                sync_attribs_since(i, Some(old));
            }
        }
    }
}

/// The insert after the world transform `m`. Inserts hold a position,
/// rotation and scale per axis, so a skewing transform comes out as the
/// nearest of those.
pub fn transform(ins: &Insert, m: &DMat4) -> Insert {
    let lin = DMat3::from_mat4(*m);
    let old_n = ins.normal.normalize_or(DVec3::Z);
    let (ox, oy) = ocs_axes(old_n);
    // Block axes in the world, scaled.
    let rot = |v: DVec3| v * ins.rotation.cos() + old_n.cross(v) * ins.rotation.sin();
    let bx = lin * (rot(ox) * ins.scale.x);
    let by = lin * (rot(oy) * ins.scale.y);
    let bz = lin * (old_n * ins.scale.z);
    // A mirror keeps the plane; the block flips inside it instead.
    let mirrored = lin.determinant() < 0.0;
    let n = (if mirrored { -bx.cross(by) } else { bx.cross(by) }).normalize_or((lin * old_n).normalize_or(DVec3::Z));
    let (nx, ny) = ocs_axes(n);
    let sx = bx.length();
    let rotation = bx.dot(ny).atan2(bx.dot(nx));
    let ux = if sx > 0.0 { bx / sx } else { nx };
    let sy = by.dot(n.cross(ux));
    let sz = bz.dot(n);
    let mut out = ins.clone();
    out.pos = m.transform_point3(ins.pos);
    out.normal = n;
    out.rotation = rotation;
    out.scale = DVec3::new(sx, sy, if sz.abs() > 1e-12 { sz } else { ins.scale.z });
    for a in &mut out.attribs {
        if let Geom::Text(t) = crate::geom::transform(&Geom::Text(Box::new(a.text.clone())), m) {
            a.text = *t;
        }
    }
    out
}

/// Which visibility state of `src` the frozen copy `copy` shows, judged
/// by the kinds of its entities in order.
pub fn guess_state(src: &Block, copy: &Block) -> Option<usize> {
    let v = src.vis.as_ref()?;
    let kinds: Vec<&str> = copy.ents.iter().map(|e| e.geom.kind_name()).collect();
    (0..v.states.len()).find(|&s| {
        let shown: Vec<&str> = src.ents.iter().enumerate().filter(|(k, _)| v.shown[s].get(*k).copied().unwrap_or(true)).map(|(_, e)| e.geom.kind_name()).collect();
        shown == kinds
    })
}

/// Points an insert at another block (a dynamic block and its frozen
/// copies), keeping what both have in common where it was.
pub fn switch_block(ins: &mut Insert, to: Arc<Block>) {
    let shift = ins.matrix().transform_vector3(to.base - ins.block.base);
    ins.pos += shift;
    ins.block = to;
}

/// The document with each insert of a block with visibility states
/// pointed at a copy holding only its state's entities: other programs
/// read that without knowing the states. `None` when there are none.
pub fn bake_states(doc: &Document) -> Option<Document> {
    fn any(b: &Block, depth: u32) -> bool {
        b.vis.is_some() || (depth < MAX_DEPTH && b.ents.iter().any(|e| matches!(&e.geom, Geom::Insert(i) if any(&i.block, depth + 1))))
    }
    if !doc.all_entities().any(|e| matches!(&e.geom, Geom::Insert(i) if any(&i.block, 0))) && !doc.blocks.iter().any(|b| any(b, 0)) {
        return None;
    }
    type Done = HashMap<(*const Block, Option<usize>), Arc<Block>>;
    fn block(b: &Arc<Block>, state: Option<usize>, done: &mut Done, depth: u32) -> Arc<Block> {
        if let Some(x) = done.get(&(Arc::as_ptr(b), state)) {
            return x.clone();
        }
        let shown = |k: usize| state.is_none_or(|s| b.vis.as_ref().is_none_or(|v| v.shown[s].get(k).copied().unwrap_or(true)));
        let ents: Vec<_> = b
            .ents
            .iter()
            .enumerate()
            .filter(|(k, _)| shown(*k))
            .map(|(_, e)| {
                let mut e = e.clone();
                if let Geom::Insert(i) = &mut e.geom
                    && depth < MAX_DEPTH
                {
                    insert(i, done, depth + 1);
                }
                e
            })
            .collect();
        let out = match state {
            Some(_) => Arc::new(Block::new("*U", b.base, ents)),
            None => Arc::new(Block { name: b.name.clone(), base: b.base, ents, vis: b.vis.clone(), source: None }),
        };
        done.insert((Arc::as_ptr(b), state), out.clone());
        out
    }
    fn insert(i: &mut Insert, done: &mut Done, depth: u32) {
        let state = i.block.vis.as_ref().map(|v| i.state.min(v.states.len().saturating_sub(1)));
        i.block = block(&i.block, state, done, depth);
        i.state = 0;
    }
    let mut done = Done::new();
    let mut out = doc.clone();
    for e in out.all_entities_mut() {
        if let Geom::Insert(i) = &mut e.geom {
            insert(i, &mut done, 0);
        }
    }
    out.blocks = doc.blocks.iter().map(|b| block(b, None, &mut done, 0)).collect();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Block, Color, Entity};
    use std::sync::Arc;

    fn block() -> Arc<Block> {
        Arc::new(Block::new(
            "문",
            DVec3::new(1.0, 0.0, 0.0),
            vec![
                Entity::new(0, EntColor::ByBlock, Geom::Line(DVec3::new(1.0, 0.0, 0.0), DVec3::new(3.0, 0.0, 0.0))),
                Entity::new(2, EntColor::Color(Color::Aci(1)), Geom::Point(DVec3::new(1.0, 1.0, 0.0))),
            ],
        ))
    }

    fn ends(g: &Geom) -> (DVec3, DVec3) {
        let Geom::Line(a, b) = g else { panic!() };
        (*a, *b)
    }

    #[test]
    fn places_and_moves_inserts() {
        let mut ins = Insert::new(block(), DVec3::new(10.0, 0.0, 0.0));
        ins.rotation = std::f64::consts::FRAC_PI_2;
        ins.scale = DVec3::new(2.0, 2.0, 1.0);
        let l = leaves(&ins);
        let (a, b) = ends(&l[0].geom);
        // Base point on the position; the line runs up, twice as long.
        assert!(a.distance(DVec3::new(10.0, 0.0, 0.0)) < 1e-9 && b.distance(DVec3::new(10.0, 4.0, 0.0)) < 1e-9, "{a} {b}");
        assert_eq!((l[0].layer, l[0].color), (None, EntColor::ByBlock));
        assert_eq!(l[1].layer, Some(2));

        // Mirror about the y axis: same leaves as mirroring the leaves.
        let m = DMat4::from_scale(DVec3::new(-1.0, 1.0, 1.0));
        let moved = transform(&ins, &m);
        let want = crate::geom::transform(&l[1].geom, &m);
        let got = &leaves(&moved)[1].geom;
        let (Geom::Point(p), Geom::Point(q)) = (want, got) else { panic!() };
        assert!(p.distance(*q) < 1e-9, "{p} {q}");
        assert!((moved.normal - DVec3::Z).length() < 1e-9);
    }

    #[test]
    fn nested_inserts_pass_layer_and_colour_down() {
        let inner = block();
        let outer = Arc::new(Block::new("묶음", DVec3::ZERO, vec![Entity::new(3, EntColor::Color(Color::Aci(5)), Geom::Insert(Box::new(Insert::new(inner, DVec3::new(0.0, 5.0, 0.0)))))]));
        let l = leaves(&Insert::new(outer, DVec3::ZERO));
        // The BYBLOCK line takes the inner insert's layer and colour.
        assert_eq!((l[0].layer, l[0].color), (Some(3), EntColor::Color(Color::Aci(5))));
        let (a, _) = ends(&l[0].geom);
        assert!(a.distance(DVec3::new(0.0, 5.0, 0.0)) < 1e-9);
        assert_eq!(l[1].color, EntColor::Color(Color::Aci(1)));
    }
}
