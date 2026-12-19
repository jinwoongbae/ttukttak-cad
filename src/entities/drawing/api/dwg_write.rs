//! Saving DWG files.
//!
//! The drawing is written as R2000 DXF, then turned into DWG by a
//! converter:
//!
//! - the ODA File Converter (Open Design Alliance), when the user has
//!   installed it. Free but not free software, so it cannot ship with this
//!   program; it writes DWG as exactly as anything but AutoCAD does.
//! - otherwise GNU LibreDWG's `dxf2dwg`, which ships beside `dwg2dxf`.
//!   LibreDWG calls its DWG writing experimental, so the user is told.
//!
//! Either way the DWG is read back and its entities counted against the
//! DXF it came from.

use super::dwg;
use crate::entities::drawing::model::Document;
use std::path::{Path, PathBuf};

/// Where to get the ODA File Converter.
pub const ODA_URL: &str = "https://www.opendesign.com/guestfiles/oda_file_converter";

pub enum Converter {
    Oda(PathBuf),
    LibreDwg(PathBuf),
}

impl Converter {
    pub fn name(&self) -> &'static str {
        match self {
            Converter::Oda(_) => "ODA File Converter",
            Converter::LibreDwg(_) => "LibreDWG",
        }
    }
}

/// How a save went.
pub struct Saved {
    pub by: &'static str,
    /// Written by LibreDWG, whose DWG writing is experimental.
    pub experimental: bool,
    /// Something to tell the user (the read-back did not match, …).
    pub warning: Option<String>,
}

/// The ODA File Converter, if installed: `TTUKTTAK_ODA` (the program's
/// path), else the newest under Program Files\ODA.
pub fn oda() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TTUKTTAK_ODA").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let mut found = Vec::new();
    for root in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        let Some(base) = std::env::var_os(root).map(|r| PathBuf::from(r).join("ODA")) else { continue };
        for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let exe = e.path().join("ODAFileConverter.exe");
            if exe.is_file() {
                found.push(exe);
            }
        }
    }
    // Folders are named "ODAFileConverter 26.4.0": the highest version last.
    found.sort_by_key(|p| version_key(p));
    found.pop()
}

fn version_key(p: &Path) -> Vec<u32> {
    let name = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
}

/// The converter a DWG save would use just now.
pub fn converter() -> Option<Converter> {
    oda().map(Converter::Oda).or_else(|| dwg::find_tool("dxf2dwg.exe").map(Converter::LibreDwg))
}

/// Writes `doc` to `path`: DWG when the name ends in .dwg, else R2000 DXF.
/// What a DWG save says (which converter, any warning) comes back.
pub fn write_file(doc: &Document, path: &Path) -> Result<Option<Saved>, String> {
    if dwg::is_dwg(path) {
        return save(doc, path).map(Some);
    }
    std::fs::write(path, super::dxf_r2000::write(doc)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(None)
}

impl Saved {
    /// One line for the user.
    pub fn message(&self, path: &Path) -> String {
        let mut m = format!("DWG로 저장됨: {} ({})", path.display(), self.by);
        if self.experimental {
            m.push_str(&format!(
                ". LibreDWG의 DWG 쓰기는 실험 기능이라 다른 프로그램에서 안 열릴 수 있습니다. 그럴 때는 DXF로 저장하거나, 무료 ODA File Converter를 설치하면 더 정확하게 저장됩니다: {ODA_URL}"
            ));
        }
        m
    }
}

/// Writes `doc` to `path` as DWG.
pub fn save(doc: &Document, path: &Path) -> Result<Saved, String> {
    let conv = converter().ok_or("DWG로 저장할 변환기가 없습니다. 프로그램 폴더의 libredwg 폴더를 확인하세요.")?;
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join("ttukttak-cad").join(format!("dwg-save-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let result = convert(doc, &conv, &dir, &out_dir).and_then(|(made, warning)| {
        std::fs::copy(&made, path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Saved { by: conv.name(), experimental: matches!(conv, Converter::LibreDwg(_)), warning })
    });
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Makes `drawing.dwg` in `out_dir`; returns it and any warning.
fn convert(doc: &Document, conv: &Converter, dir: &Path, out_dir: &Path) -> Result<(PathBuf, Option<String>), String> {
    let dxf = dir.join("drawing.dxf");
    std::fs::write(&dxf, super::dxf_r2000::write(doc)).map_err(|e| e.to_string())?;
    let made = out_dir.join("drawing.dwg");
    let said = match conv {
        // ODAFileConverter <in folder> <out folder> <version> <type> <recurse> <audit> [filter]
        Converter::Oda(exe) => {
            let (i, o) = (dir.to_string_lossy().into_owned(), out_dir.to_string_lossy().into_owned());
            dwg::run(exe, &[&i, &o, "ACAD2018", "DWG", "0", "1", "drawing.dxf"], dir)?
        }
        // R2000: the version LibreDWG writes most surely.
        Converter::LibreDwg(exe) => dwg::run(exe, &["-y", "--as", "r2000", "-o", "out/drawing.dwg", "drawing.dxf"], dir)?,
    };
    if !made.is_file() {
        let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        return Err(format!("{}이(가) DWG를 만들지 못했습니다. {last}", conv.name()));
    }
    Ok((made.clone(), check(&dxf, &made, conv)?))
}

/// Reads the DWG back and compares it with the DXF it came from.
fn check(dxf: &Path, dwg_file: &Path, conv: &Converter) -> Result<Option<String>, String> {
    let want = dwg::load_path(dxf).map(|(d, _)| (d.entities.len(), d.layers.len())).ok();
    match dwg::load_path(dwg_file) {
        Ok((d, _)) => {
            let got = (d.entities.len(), d.layers.len());
            Ok(match want {
                Some(w) if w != got => Some(format!("저장한 DWG를 다시 읽어 보니 객체 {}개 → {}개, 레이어 {}개 → {}개로 다릅니다.", w.0, got.0, w.1, got.1)),
                _ => None,
            })
        }
        // A DWG LibreDWG wrote and cannot read is surely broken: not saved.
        Err(e) if matches!(conv, Converter::LibreDwg(_)) => Err(format!("만든 DWG를 다시 읽지 못해 저장하지 않았습니다: {e}")),
        // ODA's may be newer than the reader knows; it is still the surer one.
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::drawing::model::{Color, EntColor, Entity, Geom};
    use glam::DVec3;

    #[test]
    fn saves_a_dwg_that_reads_back_the_same() {
        if converter().is_none() || dwg::converter().is_none() {
            eprintln!("no DWG converter: skipped");
            return;
        }
        let mut doc = Document::default();
        let wall = doc.layer_index("벽체");
        doc.layers[wall].color = Color::Aci(1);
        doc.entities.push(Entity::new(wall, EntColor::ByLayer, Geom::Line(DVec3::ZERO, DVec3::new(3000.0, 0.0, 0.0))));
        doc.entities.push(Entity::new(wall, EntColor::ByLayer, Geom::Circle { center: DVec3::new(1500.0, 800.0, 0.0), radius: 400.0, normal: DVec3::Z }));
        let dir = std::env::temp_dir().join(format!("ttcad-dwgw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("도면.dwg");
        let saved = save(&doc, &f).unwrap();
        assert!(saved.warning.is_none(), "{:?}", saved.warning);
        let (back, report) = dwg::load_path(&f).unwrap();
        assert_eq!(report.encoding, "DWG");
        assert_eq!(back.entities.len(), 2);
        let l = back.layers.iter().find(|l| l.name == "벽체").expect("Korean layer name survives");
        assert_eq!(l.color, Color::Aci(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_oda_wins() {
        let a = PathBuf::from("C:/x/ODAFileConverter 25.12.0/ODAFileConverter.exe");
        let b = PathBuf::from("C:/x/ODAFileConverter 26.4.0/ODAFileConverter.exe");
        assert!(version_key(&a) < version_key(&b));
    }
}
