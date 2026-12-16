//! Solids as triangles: moving them, making them from meshes, and the
//! boolean operations (union, subtract, intersect) through boolmesh.

use crate::acis::Tess;
use crate::doc::{Geom, MeshFace, Solid, SolidKind};
use glam::{DMat3, DMat4, DVec3};
use std::collections::HashMap;
use std::sync::Arc;

/// Edges between faces bending more than this show as lines.
const FEATURE_COS: f64 = 0.94; // about 20 degrees

pub fn transform(s: &Solid, m: &DMat4) -> Solid {
    let lin = DMat3::from_mat4(*m);
    let nm = lin.inverse().transpose();
    let mut t = (*s.mesh).clone();
    t.pos.iter_mut().for_each(|p| *p = m.transform_point3(*p));
    t.nrm.iter_mut().for_each(|n| *n = (nm * *n).normalize_or_zero());
    t.edges.iter_mut().flatten().for_each(|p| *p = m.transform_point3(*p));
    if lin.determinant() < 0.0 {
        t.tris.iter_mut().for_each(|k| k.swap(1, 2));
    }
    Solid { kind: s.kind, mesh: Arc::new(t), sat: s.sat.clone(), moved: *m * s.moved }
}

/// Positions merged where they are the same point.
fn weld(tris: &[[DVec3; 3]]) -> (Vec<DVec3>, Vec<[u32; 3]>) {
    let mut pos: Vec<DVec3> = Vec::new();
    let mut index: HashMap<[u64; 3], u32> = HashMap::new();
    let mut out = Vec::new();
    // Tiny differences (from arithmetic) count as the same point.
    let size = tris.iter().flatten().fold(0.0f64, |m, p| m.max(p.abs().max_element())).max(1.0);
    let q = size * 1e-10;
    for t in tris {
        let mut k = [0u32; 3];
        for (i, p) in t.iter().enumerate() {
            let key = [((p.x / q).round()) as i64 as u64, ((p.y / q).round()) as i64 as u64, ((p.z / q).round()) as i64 as u64];
            k[i] = *index.entry(key).or_insert_with(|| {
                pos.push(*p);
                (pos.len() - 1) as u32
            });
        }
        if k[0] != k[1] && k[1] != k[2] && k[0] != k[2] {
            out.push(k);
        }
    }
    (pos, out)
}

/// A closed triangle mesh of a geometry that encloses a volume: solids,
/// and meshes such as boxes and extrusions.
pub fn closed_mesh(g: &Geom) -> Option<(Vec<DVec3>, Vec<[u32; 3]>)> {
    let tris: Vec<[DVec3; 3]> = match g {
        Geom::Solid(s) if s.kind != SolidKind::Region => s.mesh.tris.iter().map(|t| t.map(|i| s.mesh.pos[i as usize])).collect(),
        Geom::Mesh(_) => crate::geom::face_tris(g),
        _ => return None,
    };
    let (pos, mut tris) = weld(&tris);
    orient(&mut tris);
    // Every edge used once each way.
    let mut count: HashMap<(u32, u32), i32> = HashMap::new();
    for t in &tris {
        for i in 0..3 {
            *count.entry((t[i], t[(i + 1) % 3])).or_default() += 1;
        }
    }
    let closed = count.iter().all(|((a, b), n)| *n == 1 && count.get(&(*b, *a)) == Some(&1));
    if !closed || tris.len() < 4 {
        return None;
    }
    // Faces out: a mesh drawn the other way round has negative volume.
    let vol: f64 = tris.iter().map(|t| pos[t[0] as usize].dot(pos[t[1] as usize].cross(pos[t[2] as usize]))).sum();
    let tris = if vol < 0.0 { tris.into_iter().map(|[a, b, c]| [a, c, b]).collect() } else { tris };
    Some((pos, tris))
}

/// A solid read from ACIS: one made of flat faces only (a faceted copy of
/// a curved one, as booleans write) gets its slight bends smoothed.
pub fn from_acis(kind: SolidKind, mesh: Tess, sat: Option<Vec<String>>) -> Solid {
    let mut s = Solid::new(kind, mesh);
    if s.mesh.planar && kind != SolidKind::Region
        && let Some((pos, tris)) = closed_mesh(&Geom::Solid(Box::new(s.clone())))
    {
        s.mesh = Arc::new(from_mesh(&pos, &tris));
    }
    s.sat = sat.map(Arc::new);
    s
}

/// Turns triangles so that neighbours agree (meshes made of faces need
/// not go round the same way).
fn orient(tris: &mut [[u32; 3]]) {
    let mut by_edge: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            by_edge.entry((a.min(b), a.max(b))).or_default().push(k);
        }
    }
    let mut done = vec![false; tris.len()];
    for s in 0..tris.len() {
        if done[s] {
            continue;
        }
        done[s] = true;
        let mut stack = vec![s];
        while let Some(k) = stack.pop() {
            let t = tris[k];
            for i in 0..3 {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                let Some(list) = by_edge.get(&(a.min(b), a.max(b))) else { continue };
                if list.len() != 2 {
                    continue;
                }
                for &j in list {
                    if j == k || done[j] {
                        continue;
                    }
                    // The neighbour must run this edge b -> a.
                    let u = tris[j];
                    let same = (0..3).any(|m| u[m] == a && u[(m + 1) % 3] == b);
                    if same {
                        tris[j].swap(1, 2);
                    }
                    done[j] = true;
                    stack.push(j);
                }
            }
        }
    }
}

/// A solid from a closed triangle mesh: smooth normals where faces meet
/// at small angles, lines where they bend.
pub fn from_mesh(pos: &[DVec3], tris: &[[u32; 3]]) -> Tess {
    let fnorm: Vec<DVec3> = tris.iter().map(|t| (pos[t[1] as usize] - pos[t[0] as usize]).cross(pos[t[2] as usize] - pos[t[0] as usize])).collect();
    let mut around: Vec<Vec<usize>> = vec![Vec::new(); pos.len()];
    for (k, t) in tris.iter().enumerate() {
        for &v in t {
            around[v as usize].push(k);
        }
    }
    let mut out = Tess::default();
    let mut seen: HashMap<(u32, [i64; 3]), u32> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        let me = fnorm[k].normalize_or_zero();
        let mut idx = [0u32; 3];
        for (i, &v) in t.iter().enumerate() {
            let n = around[v as usize].iter().map(|&j| fnorm[j]).filter(|n| n.normalize_or_zero().dot(me) > FEATURE_COS).fold(DVec3::ZERO, |a, n| a + n).normalize_or(me);
            let key = (v, [(n.x * 1e6) as i64, (n.y * 1e6) as i64, (n.z * 1e6) as i64]);
            idx[i] = *seen.entry(key).or_insert_with(|| {
                out.pos.push(pos[v as usize]);
                out.nrm.push(n);
                (out.pos.len() - 1) as u32
            });
        }
        out.tris.push(idx);
    }
    out.edges = feature_edges(pos, tris);
    out
}

/// Lines where neighbouring faces bend, joined into runs.
fn feature_edges(pos: &[DVec3], tris: &[[u32; 3]]) -> Vec<Vec<DVec3>> {
    let mut face_of: HashMap<(u32, u32), usize> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        for i in 0..3 {
            face_of.insert((t[i], t[(i + 1) % 3]), k);
        }
    }
    let n = |k: usize| {
        let t = tris[k];
        (pos[t[1] as usize] - pos[t[0] as usize]).cross(pos[t[2] as usize] - pos[t[0] as usize]).normalize_or_zero()
    };
    let mut segs: Vec<(u32, u32)> = Vec::new();
    for (&(a, b), &k) in &face_of {
        if a > b {
            continue;
        }
        let show = match face_of.get(&(b, a)) {
            Some(&j) => n(k).dot(n(j)) < FEATURE_COS,
            None => true,
        };
        if show {
            segs.push((a, b));
        }
    }
    segs.sort();
    // Join segments end to end where only two meet.
    let mut at: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, s) in segs.iter().enumerate() {
        at.entry(s.0).or_default().push(i);
        at.entry(s.1).or_default().push(i);
    }
    let mut used = vec![false; segs.len()];
    let mut runs = Vec::new();
    for i in 0..segs.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut run = vec![segs[i].0, segs[i].1];
        for forward in [true, false] {
            loop {
                let end = if forward { *run.last().unwrap() } else { run[0] };
                let next = at.get(&end).filter(|v| v.len() == 2).and_then(|v| v.iter().find(|&&j| !used[j]).copied());
                let Some(j) = next else { break };
                used[j] = true;
                let other = if segs[j].0 == end { segs[j].1 } else { segs[j].0 };
                if forward { run.push(other) } else { run.insert(0, other) }
            }
        }
        runs.push(run.into_iter().map(|v| pos[v as usize]).collect());
    }
    runs
}

/// The faces of a solid as a mesh (for files that cannot hold solids):
/// lines between faces that do not bend stay hidden.
pub fn as_mesh_faces(s: &Solid) -> Vec<MeshFace> {
    let tris: Vec<[DVec3; 3]> = s.mesh.tris.iter().map(|t| t.map(|i| s.mesh.pos[i as usize])).collect();
    let (pos, tris) = weld(&tris);
    let mut face_of: HashMap<(u32, u32), usize> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        for i in 0..3 {
            face_of.insert((t[i], t[(i + 1) % 3]), k);
        }
    }
    let n = |k: usize| {
        let t = tris[k];
        (pos[t[1] as usize] - pos[t[0] as usize]).cross(pos[t[2] as usize] - pos[t[0] as usize]).normalize_or_zero()
    };
    tris.iter()
        .enumerate()
        .map(|(k, t)| {
            let mut hidden = 1 << 2; // the repeated last corner
            for (i, bit) in [(0usize, 0u8), (1, 1), (2, 3)] {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                if face_of.get(&(b, a)).is_some_and(|&j| n(j).dot(n(k)) >= FEATURE_COS) {
                    hidden |= 1 << bit;
                }
            }
            let p = t.map(|i| pos[i as usize]);
            MeshFace { pts: [p[0], p[1], p[2], p[2]], hidden }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Union,
    Subtract,
    Intersect,
}

fn manifold(pos: &[DVec3], tris: &[[u32; 3]]) -> Result<boolmesh::prelude::Manifold, String> {
    let p: Vec<f64> = pos.iter().flat_map(|v| [v.x, v.y, v.z]).collect();
    let i: Vec<usize> = tris.iter().flat_map(|t| t.map(|k| k as usize)).collect();
    boolmesh::prelude::Manifold::new(&p, &i)
}

/// `a` op `b`, both closed.
pub fn boolean(a: (&[DVec3], &[[u32; 3]]), b: (&[DVec3], &[[u32; 3]]), op: Op) -> Result<(Vec<DVec3>, Vec<[u32; 3]>), String> {
    // Nothing on one side: no need to cut.
    let (ea, eb) = (a.1.is_empty(), b.1.is_empty());
    if ea || eb {
        return Ok(match op {
            Op::Union if ea => (b.0.to_vec(), b.1.to_vec()),
            Op::Union | Op::Subtract if eb => (a.0.to_vec(), a.1.to_vec()),
            _ => (Vec::new(), Vec::new()),
        });
    }
    let (ma, mb) = (manifold(a.0, a.1)?, manifold(b.0, b.1)?);
    let kind = match op {
        Op::Union => boolmesh::prelude::OpType::Add,
        Op::Subtract => boolmesh::prelude::OpType::Subtract,
        Op::Intersect => boolmesh::prelude::OpType::Intersect,
    };
    let r = match boolmesh::prelude::compute_boolean(&ma, &mb, kind) {
        Ok(r) => r,
        // An empty result comes back as an error.
        Err(e) if e.contains("empty") => return Ok((Vec::new(), Vec::new())),
        Err(e) => return Err(e),
    };
    let pos: Vec<DVec3> = r.ps.iter().map(|p| DVec3::new(p.x, p.y, p.z)).collect();
    let idx: Vec<u32> = r.hs.iter().map(|h| h.tail as u32).collect();
    let tris = idx.as_chunks::<3>().0.to_vec();
    Ok((pos, tris))
}

/// Positions and triangles.
type Tris = (Vec<DVec3>, Vec<[u32; 3]>);

/// Several solids combined: the first `keep` united, then the rest united
/// and taken away (subtract), or all of them met (intersect, union).
pub fn combine(meshes: &[Tris], keep: usize, op: Op) -> Result<Option<Solid>, String> {
    let mut acc: Option<Tris> = None;
    let fold = |acc: Option<Tris>, m: &Tris, op: Op| -> Result<Option<Tris>, String> {
        Ok(Some(match acc {
            None => m.clone(),
            Some(a) => boolean((&a.0, &a.1), (&m.0, &m.1), op)?,
        }))
    };
    match op {
        Op::Union | Op::Intersect => {
            for m in meshes {
                acc = fold(acc, m, op)?;
            }
        }
        Op::Subtract => {
            for m in &meshes[..keep] {
                acc = fold(acc, m, Op::Union)?;
            }
            let mut tool: Option<Tris> = None;
            for m in &meshes[keep..] {
                tool = fold(tool, m, Op::Union)?;
            }
            if let (Some(a), Some(t)) = (acc.take(), tool) {
                acc = Some(boolean((&a.0, &a.1), (&t.0, &t.1), Op::Subtract)?);
            }
        }
    }
    Ok(acc.filter(|(_, t)| !t.is_empty()).map(|(p, t)| Solid::new(SolidKind::Solid, from_mesh(&p, &t))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(at: DVec3, size: f64) -> (Vec<DVec3>, Vec<[u32; 3]>) {
        let g = crate::geom::make_box(at, at + DVec3::new(size, size, 0.0), DVec3::Z, size);
        closed_mesh(&g).unwrap()
    }

    #[test]
    fn booleans_of_two_cubes() {
        let (a, b) = (cube(DVec3::ZERO, 10.0), cube(DVec3::splat(5.0), 10.0));
        let vol = |s: &Solid| s.volume();
        let u = combine(&[a.clone(), b.clone()], 1, Op::Union).unwrap().unwrap();
        assert!((vol(&u) - (2000.0 - 125.0)).abs() < 1e-6, "{}", vol(&u));
        let d = combine(&[a.clone(), b.clone()], 1, Op::Subtract).unwrap().unwrap();
        assert!((vol(&d) - 875.0).abs() < 1e-6, "{}", vol(&d));
        let i = combine(&[a.clone(), b.clone()], 1, Op::Intersect).unwrap().unwrap();
        assert!((vol(&i) - 125.0).abs() < 1e-6, "{}", vol(&i));
        // A cube minus a corner shows its 21 straight edges as lines,
        // flat faces staying one face each.
        let lines: usize = d.mesh.edges.iter().map(|r| r.len() - 1).sum();
        assert!(lines >= 21, "{lines}");
        // Apart: nothing in common.
        let far = cube(DVec3::splat(50.0), 1.0);
        assert!(combine(&[a, far], 1, Op::Intersect).unwrap().is_none());
    }

    #[test]
    fn written_and_read_back() {
        let (a, b) = (cube(DVec3::ZERO, 10.0), cube(DVec3::new(3.0, 3.0, -1.0), 4.0));
        let d = combine(&[a, b], 1, Op::Subtract).unwrap().unwrap();
        let (pos, tris) = closed_mesh(&Geom::Solid(Box::new(d.clone()))).unwrap();
        let sat = crate::acis::write_sat(&pos, &tris).unwrap();
        let back = crate::acis::tessellate_sat(&sat.join("\n")).unwrap();
        let s = Solid::new(SolidKind::Solid, back);
        assert!((s.volume() - (1000.0 - 48.0)).abs() < 1e-6, "{}", s.volume());
        // A pocket in the bottom: that face keeps an inner loop.
        assert!(sat.iter().filter(|l| l.starts_with("loop ")).count() > sat.iter().filter(|l| l.starts_with("face ")).count());
    }
}
