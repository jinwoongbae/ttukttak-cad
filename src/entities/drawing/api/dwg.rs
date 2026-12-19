//! Opening DWG files.
//!
//! DWG is a closed format. We read it through GNU LibreDWG's `dwg2dxf`
//! (GPL-3.0-or-later, like this program), shipped next to the program in
//! a `libredwg` folder: it turns the DWG into an R2000 DXF, which the DXF
//! reader then opens. Dynamic blocks' visibility states come from its
//! `dwgread` instead, which writes them where `dwg2dxf` leaves them out.

use crate::entities::drawing::model::Document;
use crate::entities::drawing::api::dxf::LoadReport;
use std::collections::HashMap;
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
    find_tool(EXE)
}

/// LibreDWG's `dwgread`, which can write everything it reads as JSON:
/// dynamic blocks' visibility states are only there.
fn reader() -> Option<PathBuf> {
    find_tool("dwgread.exe")
}

pub(super) fn find_tool(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut places = vec![dir.join("libredwg").join(name), dir.join(name)];
    // Running from a build (target/debug, target/debug/deps): the
    // repository root is a few folders up.
    for up in dir.ancestors().skip(1).take(3) {
        places.push(up.join("third_party").join("libredwg").join(name));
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
        return crate::entities::drawing::api::dxf::load(&bytes);
    }
    let tool = converter().ok_or("DWG 변환기(LibreDWG dwg2dxf)를 찾지 못했습니다. 프로그램 폴더의 libredwg 폴더를 확인하세요.")?;
    // Work on copies with plain names: the converter takes its arguments
    // in the system code page, which not every file name fits.
    // One folder per conversion, so two at once do not share files.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join("ttukttak-cad").join(format!("dwg-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        let src = dir.join("in.dwg");
        std::fs::copy(path, &src).map_err(|e| format!("{}: {e}", path.display()))?;
        let out = dir.join("out.dxf");
        let err = run(&tool, &["-y", "--as", "r2000", "-o", "out.dxf", "in.dwg"], &dir)?;
        if !out.is_file() {
            let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            return Err(format!("DWG를 읽지 못했습니다. {last}"));
        }
        let bytes = std::fs::read(&out).map_err(|e| e.to_string())?;
        // Dynamic blocks: their visibility states, from the JSON dump.
        // Solids: the converter leaves their ACIS data out; the dump has it.
        let mut extra = crate::entities::drawing::api::dxf::Extra::default();
        let dynamic = contains(&bytes, b"BLOCKVISIBILITYPARAMETER");
        let solids = contains(&bytes, b"\n3DSOLID") || contains(&bytes, b"\nREGION") || contains(&bytes, b"\nBODY");
        let dump = || {
            let r = reader()?;
            run(&r, &["-O", "json", "-o", "dump.json", "in.dwg"], &dir).ok()?;
            std::fs::read(dir.join("dump.json")).ok()
        };
        let fill = |extra: &mut crate::entities::drawing::api::dxf::Extra, json: &[u8]| {
            extra.vis = visibility_from_json(json);
            extra.acis = acis_from_json(json);
            extra.previews = previews_from_json(json);
        };
        let mut json = None;
        if dynamic || solids {
            json = dump();
            if let Some(j) = &json {
                fill(&mut extra, j);
            }
        }
        let first = crate::entities::drawing::api::dxf::load_with(&bytes, extra)?;
        // Something left undrawn: what the dump has may draw it (surfaces'
        // ACIS data, custom objects' pictures).
        if first.1.unsupported.is_empty() || json.is_some() {
            return Ok(first);
        }
        match dump() {
            Some(j) => {
                let mut extra = crate::entities::drawing::api::dxf::Extra::default();
                fill(&mut extra, &j);
                crate::entities::drawing::api::dxf::load_with(&bytes, extra)
            }
            None => Ok(first),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    let (doc, mut report) = result?;
    report.encoding = "DWG";
    Ok((doc, report))
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Runs a LibreDWG tool in `dir`; returns what it said on stderr.
pub(super) fn run(tool: &Path, args: &[&str], dir: &Path) -> Result<String, String> {
    let mut cmd = Command::new(tool);
    cmd.args(args).current_dir(dir);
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
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err("DWG 변환이 너무 오래 걸려 중단했습니다.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(reader.and_then(|r| r.join().ok()).unwrap_or_default())
}

/// Visibility parameters out of `dwgread -O json` output. The file is
/// big, so only the objects wanted are cut out and parsed.
fn visibility_from_json(json: &[u8]) -> Vec<crate::entities::drawing::api::dxf::VisParam> {
    let text = String::from_utf8_lossy(json);
    let handle = |v: &serde_json::Value| v.as_array().and_then(|a| a.last()).and_then(|h| h.as_u64()).map(|h| format!("{h:X}"));
    let handles = |v: Option<&serde_json::Value>| -> Vec<String> { v.and_then(|v| v.as_array()).map(|a| a.iter().filter_map(handle).collect()).unwrap_or_default() };
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(k) = text[from..].find("\"object\": \"BLOCKVISIBILITYPARAMETER\"") {
        let at = from + k;
        from = at + 1;
        let Some(open) = text[..at].rfind('{') else { continue };
        let Some(close) = matching_brace(&text[open..]) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[open..open + close + 1]) else { continue };
        let states = v.get("states").and_then(|s| s.as_array()).map(|a| a.iter().map(|s| (s.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), handles(s.get("blocks")))).collect()).unwrap_or_default();
        out.push(crate::entities::drawing::api::dxf::VisParam {
            name: v.get("blockvisi_name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
            all: handles(v.get("blocks")),
            states,
        });
    }
    out
}

/// ACIS data of each solid in `dwgread -O json` output, by handle.
fn acis_from_json(json: &[u8]) -> HashMap<String, crate::entities::drawing::api::dxf::Acis> {
    let text = String::from_utf8_lossy(json);
    let mut out = HashMap::new();
    for kind in ["3DSOLID", "REGION", "BODY", "SURFACE", "EXTRUDEDSURFACE", "LOFTEDSURFACE", "REVOLVEDSURFACE", "SWEPTSURFACE", "PLANESURFACE", "NURBSURFACE"] {
        let key = format!("\"entity\": \"{kind}\"");
        let mut from = 0;
        while let Some(k) = text[from..].find(&key) {
            let at = from + k;
            from = at + 1;
            let Some(open) = text[..at].rfind('{') else { continue };
            let Some(close) = matching_brace(&text[open..]) else { continue };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[open..open + close + 1]) else { continue };
            let Some(h) = v.get("handle").and_then(|h| h.as_array()).and_then(|a| a.last()).and_then(|h| h.as_u64()) else { continue };
            let Some(lines) = v.get("acis_data").and_then(|a| a.as_array()) else { continue };
            let lines: Vec<String> = lines.iter().filter_map(|l| l.as_str().map(str::to_string)).collect();
            let data = if lines.first().is_some_and(|l| l.contains("BinaryFile")) {
                // Binary: the header text, then the rest in hex.
                let hex: String = lines[1..].concat();
                let mut bytes = lines[0].as_bytes().to_vec();
                bytes.extend((0..hex.len() / 2).filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()));
                crate::entities::drawing::api::dxf::Acis::Sab(bytes)
            } else {
                // Text, possibly one string with line breaks.
                crate::entities::drawing::api::dxf::Acis::Sat(lines.iter().flat_map(|l| l.split('\n')).map(|l| l.trim_end_matches('\r').to_string()).filter(|l| !l.is_empty()).collect())
            };
            out.insert(format!("{h:X}"), data);
        }
    }
    out
}

/// The pictures the DWG keeps of its entities (proxy graphics), by
/// handle, out of `dwgread -O json` output. Read as text: an entity's
/// own handle is the first after its `"entity"` key.
fn previews_from_json(json: &[u8]) -> HashMap<String, Vec<u8>> {
    let text = String::from_utf8_lossy(json);
    let starts: Vec<usize> = text.match_indices("\"entity\": \"").map(|(i, _)| i).collect();
    let mut out = HashMap::new();
    for (k, &at) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(text.len());
        let body = &text[at..end];
        let Some(p) = body.find("\"preview\": \"") else { continue };
        let hex = &body[p + 12..];
        let hex = &hex[..hex.find('"').unwrap_or(0)];
        if hex.len() <= 16 {
            continue;
        }
        let Some(h) = body.find("\"handle\": [").and_then(|i| {
            let list = &body[i + 11..];
            let list = &list[..list.find(']')?];
            list.split(',').next_back()?.trim().parse::<u64>().ok()
        }) else {
            continue;
        };
        let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect();
        out.insert(format!("{h:X}"), bytes);
    }
    out
}

/// Length to the brace closing the one `s` starts with, minus one.
fn matching_brace(s: &str) -> Option<usize> {
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, c) in s.char_indices() {
        if in_str {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::drawing::model::Geom;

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
    fn reads_pictures_from_the_dump() {
        // As dwgread writes it: the entity's own handle first, an EED
        // handle after it.
        let json = br#"{ "OBJECTS": [
            { "object": "LAYER", "handle": [0,1,16] },
            { "entity": "UNKNOWN_ENT", "handle": [0,2,650], "eed": [ { "handle": [5,2,730] } ],
              "preview_exists": 1, "preview_size": 12, "preview": "0C00000001000000AABBCCDD" },
            { "entity": "LINE", "handle": [0,2,651], "preview_exists": 0 },
            { "entity": "TCH_BLOCK_INSERT", "handle": [0,2,652], "preview_exists": 1, "preview": "0800000000000000" }
        ] }"#;
        let p = previews_from_json(json);
        assert_eq!(p.keys().collect::<Vec<_>>(), ["28A"]);
        assert_eq!(p["28A"][8..], [0xAA, 0xBB, 0xCC, 0xDD]);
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

