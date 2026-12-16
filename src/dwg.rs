//! Opening DWG files.
//!
//! DWG is a closed format. We read it through GNU LibreDWG's `dwg2dxf`
//! (GPL-3.0-or-later, like this program), shipped next to the program in
//! a `libredwg` folder: it turns the DWG into an R2000 DXF, which the DXF
//! reader then opens.

use crate::doc::Document;
use crate::dxf::LoadReport;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const EXE: &str = "dwg2dxf.exe";
/// Big drawings take a few seconds; a stuck converter must not hang us.
const TIMEOUT: Duration = Duration::from_secs(120);

pub fn is_dwg(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dwg"))
}

/// Where `dwg2dxf.exe` is: beside the program, or in the source tree's
/// `third_party` folder when running from a build.
pub fn converter() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut places = vec![dir.join("libredwg").join(EXE), dir.join(EXE)];
    // Running from a build (target/debug, target/debug/deps): the
    // repository root is a few folders up.
    for up in dir.ancestors().skip(1).take(3) {
        places.push(up.join("third_party").join("libredwg").join(EXE));
    }
    places.into_iter().find(|p| p.is_file())
}

/// Reads any drawing file: DXF directly, DWG through the converter.
pub fn load_path(path: &Path) -> Result<(Document, LoadReport), String> {
    let (mut doc, report) = load_file(path)?;
    // Linked images are also looked for next to the drawing.
    doc.folder = path.parent().map(Path::to_path_buf);
    Ok((doc, report))
}

fn load_file(path: &Path) -> Result<(Document, LoadReport), String> {
    if !is_dwg(path) {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        return crate::dxf::load(&bytes);
    }
    let dxf = convert(path)?;
    let bytes = std::fs::read(&dxf).map_err(|e| e.to_string());
    if let Some(dir) = dxf.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
    let (doc, mut report) = crate::dxf::load(&bytes?)?;
    report.encoding = "DWG";
    Ok((doc, report))
}

/// DWG -> a temporary R2000 DXF; returns its path.
fn convert(path: &Path) -> Result<PathBuf, String> {
    let tool = converter().ok_or("DWG 변환기(LibreDWG dwg2dxf)를 찾지 못했습니다. 프로그램 폴더의 libredwg 폴더를 확인하세요.")?;
    // Work on copies with plain names: the converter takes its arguments
    // in the system code page, which not every file name fits.
    // One folder per conversion, so two at once do not share files.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join("ttukttak-cad").join(format!("dwg-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let src = dir.join("in.dwg");
    let out = dir.join("out.dxf");
    let _ = std::fs::remove_file(&out);
    std::fs::copy(path, &src).map_err(|e| format!("{}: {e}", path.display()))?;

    let mut cmd = Command::new(&tool);
    cmd.arg("-y").arg("--as").arg("r2000").arg("-o").arg(&out).arg(&src).current_dir(&dir);
    cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("DWG 변환기를 실행하지 못했습니다: {e}"))?;
    // Drain its warnings as they come, so a full pipe cannot stall it.
    let reader = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut s = Vec::new();
            let _ = e.read_to_end(&mut s);
            String::from_utf8_lossy(&s).into_owned()
        })
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&dir);
            return Err("DWG 변환이 너무 오래 걸려 중단했습니다.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let err = reader.and_then(|r| r.join().ok()).unwrap_or_default();
    let _ = std::fs::remove_file(&src);
    if !out.is_file() {
        let _ = std::fs::remove_dir_all(&dir);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        return Err(format!("DWG를 읽지 못했습니다 (종료 코드 {}). {last}", status.code().unwrap_or(-1)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Geom;

    #[test]
    fn opens_a_korean_dwg() {
        if converter().is_none() {
            eprintln!("dwg2dxf not found: skipped");
            return;
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join("sample.dwg");
        let (doc, report) = load_path(&path).unwrap();
        assert_eq!(report.encoding, "DWG");
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let texts: Vec<&str> = doc.entities.iter().filter_map(|e| if let Geom::Text(t) = &e.geom { Some(t.text.as_str()) } else { None }).collect();
        assert!(texts.iter().any(|t| t.contains("거실")), "{texts:?}");
        assert!(doc.layers.iter().any(|l| l.name == "벽체"));
        let inserts = doc.entities.iter().filter(|e| matches!(e.geom, Geom::Insert(_))).count();
        assert_eq!(inserts, 4);
    }

    #[test]
    fn reports_a_broken_dwg() {
        if converter().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join("ttukttak-cad-test");
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("깨진 파일.dwg");
        std::fs::write(&bad, b"AC1015 not really a drawing").unwrap();
        assert!(load_path(&bad).is_err());
    }
}
