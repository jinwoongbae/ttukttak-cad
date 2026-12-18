//! The session running real commands, as typed.

use crate::entities::drawing::model::*;
use crate::entities::session::command::*;
use crate::entities::session::*;
use crate::entities::drawing::geom;
use glam::DVec3;

fn run(s: &mut Session, lines: &[&str]) {
    for l in lines {
        s.submit(l);
    }
}

#[test]
fn places_text_line_by_line() {
    let mut s = Session::new(super::commands::by_name);
    run(&mut s, &["DT", "10,20", "5", "0", "도면 제목", "둘째 줄", ""]);
    assert!(s.cmd.is_none());
    assert_eq!(s.doc.entities.len(), 2);
    let Geom::Text(a) = &s.doc.entities[0].geom else { panic!() };
    let Geom::Text(b) = &s.doc.entities[1].geom else { panic!() };
    assert_eq!(a.text, "도면 제목", "spaces are part of the text");
    assert_eq!(a.pos, DVec3::new(10.0, 20.0, 0.0));
    assert!((b.pos.y - (20.0 - 5.0 * crate::entities::drawing::text::LINE_SPACING)).abs() < 1e-9);
    // Typed with the Korean IME on, the command name still works.
    run(&mut s, &["ㅇㅅ", "0,0", "", "", "x", ""]);
    assert_eq!(s.doc.entities.len(), 3);
}

#[test]
fn makes_inserts_and_explodes_blocks() {
    let mut s = Session::new(super::commands::by_name);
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
    let mut s = Session::new(super::commands::by_name);
    run(&mut s, &["REC", "0,0", "200,100"]);
    // A viewport only on a sheet.
    run(&mut s, &["MVIEW", "0,0", "100,100"]);
    assert_eq!(s.doc.entities.len(), 1);
    let k = crate::features::layout::model::add(&mut s);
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
    assert!(crate::features::layout::model::rename(&mut s, k, "평면도"));
    let k2 = crate::features::layout::model::add(&mut s);
    assert!(!crate::features::layout::model::rename(&mut s, k2, "평면도"), "names are unique");
    crate::features::layout::model::delete(&mut s, k);
    assert_eq!(s.doc.space, None, "back to the model");
    assert_eq!(s.doc.layouts.len(), 1);
    assert_eq!(s.doc.entities.len(), 1);
    s.undo();
    assert_eq!(s.doc.layouts[0].name, "평면도");
    assert_eq!(s.doc.layout_entities(0).len(), 1, "the sheet comes back with its viewport");
}

#[test]
fn attributes_and_the_block_editor() {
    let mut s = Session::new(super::commands::by_name);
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
    let mut s = Session::new(super::commands::by_name);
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
    let mut s = Session::new(super::commands::by_name);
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
    let mut s = Session::new(super::commands::by_name);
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
    let (lo, hi) = crate::entities::drawing::model::geom_bounds(&s.doc.entities[1].geom).unwrap();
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
    let st = crate::entities::drawing::model::TextStyle::default();
    let t = crate::entities::drawing::model::Text::new("A".into(), DVec3::new(10.0, 0.0, 0.0), 2.0, &st);
    let m = geom::mirror_across(DVec3::ZERO, DVec3::X);
    let Geom::Text(r) = geom::transform(&Geom::Text(Box::new(t)), &m) else { panic!() };
    assert!((r.pos - DVec3::new(-10.0, 0.0, 0.0)).length() < 1e-9);
    assert!(r.rotation.abs() < 1e-9, "not reversed: {}", r.rotation);
    assert_eq!(r.halign, 2, "now ends at the mirrored insertion point");
    assert!((r.normal - DVec3::Z).length() < 1e-9);
}

#[test]
fn draws_and_edits_with_typed_input() {
    let mut s = Session::new(super::commands::by_name);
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
    let mut s = Session::new(super::commands::by_name);
    run(&mut s, &["L", "0,0"]);
    s.cursor = Some(DVec3::new(0.0, 5.0, 0.0));
    run(&mut s, &["30", ""]);
    let Geom::Line(_, b) = s.doc.entities[0].geom else { panic!() };
    assert!(b.distance(DVec3::new(0.0, 30.0, 0.0)) < 1e-9);
}
