//! 뚝딱캐드 (TtukttakCAD) — a free 2D/3D CAD program.
//!
//! Usage: `ttukttak-cad --help` (the text is `app::script::USAGE`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod entities;
mod features;
#[cfg(test)]
mod layers;
mod shared;
mod widgets;

use std::path::PathBuf;

use entities::drawing::api::dwg;
use entities::session;
use shared::lib::camera;

fn main() {
    if let Err(e) = run() {
        eprintln!("오류: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--mcp") => return app::mcp::serve(),
        Some(c @ ("--help" | "-h" | "/?" | "--commands" | "--info" | "--shot" | "--script")) => {
            attach_console();
            return match c {
                "--commands" => {
                    println!("{}", app::script::SCRIPT_COMMANDS);
                    Ok(())
                }
                "--info" => info_cmd(&args[1..]),
                "--shot" => shot_cmd(&args[1..]),
                "--script" => script_cmd(&args[1..]),
                _ => {
                    print!("{}", app::script::USAGE);
                    Ok(())
                }
            };
        }
        _ => {}
    }

    let open = args.first().filter(|a| !a.starts_with("--")).map(PathBuf::from);
    let more: Vec<PathBuf> = args.iter().skip(1).take_while(|a| !a.starts_with("--")).map(PathBuf::from).collect();
    let demo = args.iter().position(|a| a == "--demo").map(|i| {
        let script = args.get(i + 1).cloned().unwrap_or_default();
        let cursor = args.get(i + 2).and_then(|c| c.split_once(',')).and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
        (script, cursor)
    });
    // `--capture out.png`: open in the background (no focus, not
    // maximised), save one frame and quit. For checking the UI.
    let capture = args.iter().position(|a| a == "--capture").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let mut vb = eframe::egui::ViewportBuilder::default().with_title("뚝딱캐드").with_inner_size([1280.0, 800.0]);
    vb = if capture.is_some() { vb.with_active(false).with_position([40.0, 40.0]) } else { vb.with_maximized(true) };
    let options = eframe::NativeOptions {
        viewport: vb
            .with_min_inner_size([900.0, 560.0])
            .with_drag_and_drop(true)
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon.png"))).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native("뚝딱캐드", options, Box::new(move |cc| {
        let mut app = app::App::new(cc, open);
        // More drawings after the first open in tabs of their own.
        for p in &more {
            app.open_more(p);
        }
        app.capture = capture;
        if let Some((script, cursor)) = &demo {
            app = app.with_demo(script, *cursor);
        }
        Ok(Box::new(app))
    })).map_err(|e| e.to_string())
}

fn parse_view(rest: &[String]) -> (camera::StdView, u32, u32) {
    let view = app::headless::view_named(rest.first().map(String::as_str).unwrap_or("top"));
    let (w, h) = rest
        .get(1)
        .and_then(|s| s.split_once('x'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .unwrap_or((1280u32, 800u32));
    (view, w, h)
}

fn shot_cmd(args: &[String]) -> Result<(), String> {
    let [input, output, rest @ ..] = args else {
        return Err("사용법: --shot <도면.dxf> <출력.png> [top|front|right|iso] [WxH]".into());
    };
    crate::entities::drawing::text::set_drawing_dir(std::path::Path::new(input).parent());
    let (doc, report) = dwg::load_path(std::path::Path::new(input)).map_err(|e| format!("{input}: {e}"))?;
    eprintln!("entities: {}, layers: {}, encoding: {}, unsupported: {:?}", doc.entities.len(), doc.layers.len(), report.encoding, report.unsupported);
    eprintln!("layouts: {:?}", doc.layouts.iter().map(|l| (l.name.as_str(), l.entities.len())).collect::<Vec<_>>());
    let mut s = session::Session::new(app::commands::by_name);
    s.set_document(doc, None);
    // `sheet:N` shows the N-th layout (from 1) instead of the model.
    let sheet = rest.iter().find_map(|a| a.strip_prefix("sheet:")?.parse::<usize>().ok());
    if let Some(k) = sheet {
        s.set_space(Some(k.saturating_sub(1)));
    }
    let rest: Vec<String> = rest.iter().filter(|a| !a.starts_with("sheet:")).cloned().collect();
    let (view, w, h) = parse_view(&rest);
    render_png(&s, view, w, h, output)
}

fn info_cmd(args: &[String]) -> Result<(), String> {
    let input = args.first().ok_or("사용법: --info <도면> [--all]")?;
    let s = open_session(input)?;
    let limit = if args.iter().any(|a| a == "--all") { usize::MAX } else { 200 };
    let v = serde_json::json!({"drawing": app::describe::summary(&s), "list": app::describe::entities(&s.doc, None, 0, limit)});
    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    Ok(())
}

fn open_session(input: &str) -> Result<session::Session, String> {
    let p = std::path::Path::new(input);
    crate::entities::drawing::text::set_drawing_dir(p.parent());
    let (doc, _) = dwg::load_path(p).map_err(|e| format!("{input}: {e}"))?;
    let mut s = session::Session::new(app::commands::by_name);
    s.set_document(doc, Some(p.into()));
    Ok(s)
}

fn script_cmd(args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let args: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    let [script, rest @ ..] = args.as_slice() else {
        return Err("사용법: --script <스크립트.txt> [그림.png] [보기] [가로x세로] [--json]".into());
    };
    // The picture is optional: the next word is it when it names a .png.
    let (output, rest) = match rest.split_first() {
        Some((o, r)) if o.to_ascii_lowercase().ends_with(".png") => (Some(o.as_str()), r),
        _ => (None, rest),
    };
    let text = std::fs::read_to_string(script).map_err(|e| format!("{script}: {e}"))?;
    let mut s = session::Session::new(app::commands::by_name);
    let ran = app::script::run(&mut s, &text);
    let (log, errors) = app::describe::log_text(&s);
    print!("{log}");
    ran?;
    if s.cmd.is_some() || s.selecting {
        println!("(끝나지 않은 명령: {})", s.prompt());
    }
    println!("객체 {}개", s.doc.entities.len());
    if let Some(output) = output {
        let (view, w, h) = parse_view(rest);
        render_png(&s, view, w, h, output)?;
    }
    if json {
        let v = serde_json::json!({"drawing": app::describe::summary(&s), "list": app::describe::entities(&s.doc, None, 0, usize::MAX)});
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    }
    if errors > 0 {
        return Err(format!("명령 오류 {errors}개"));
    }
    Ok(())
}

/// A program built for windows has no console: when run from one, write
/// to it (unless the output already goes to a file or a pipe).
fn attach_console() {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> isize;
            fn AttachConsole(pid: u32) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        // SAFETY: plain Win32 calls with no pointers.
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            if h == 0 || h == -1 {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

fn render_png(s: &session::Session, view: camera::StdView, w: u32, h: u32, output: &str) -> Result<(), String> {
    let png = app::headless::Gpu::new()?.render_png(s, view, w, h)?;
    std::fs::write(output, png).map_err(|e| e.to_string())?;
    println!("그림: {output} ({w}x{h})");
    Ok(())
}
