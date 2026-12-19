//! 뚝딱캐드 (TtukttakCAD) — a free 2D/3D CAD program.
//!
//! Usage:
//!   ttukttak-cad [drawing.dxf]
//!   ttukttak-cad --shot <drawing.dxf> <out.png> [top|front|right|iso] [WxH] [sheet:N]
//!       Render a drawing headless to a PNG (for checking the renderer).
//!   ttukttak-cad --script <script.txt> <out.png> [top|front|right|iso] [WxH]
//!       Run command-line input (one entry per line; empty line = Enter)
//!       on a new drawing, then render it. `#open <file.dxf>`,
//!       `#select all|<index>…` and `#save <file.dxf>` are also understood.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod entities;
mod features;
#[cfg(test)]
mod layers;
mod shared;
mod widgets;

use std::path::PathBuf;

use entities::drawing::api::{dwg, dxf_r2000};
use entities::drawing::render;
use entities::session;
use shared::lib::camera;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--shot") => return shot_cmd(&args[1..]),
        Some("--script") => return script_cmd(&args[1..]),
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
    use camera::StdView;
    let view = match rest.first().map(String::as_str).unwrap_or("top") {
        "front" => StdView::Front,
        "right" => StdView::Right,
        "iso" => StdView::Iso,
        _ => StdView::Top,
    };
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

fn script_cmd(args: &[String]) -> Result<(), String> {
    let [script, output, rest @ ..] = args else {
        return Err("사용법: --script <스크립트.txt> <출력.png> [보기] [WxH]".into());
    };
    let text = std::fs::read_to_string(script).map_err(|e| format!("{script}: {e}"))?;
    let mut s = session::Session::new(app::commands::by_name);
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix('#') {
            let mut parts = rest.split_whitespace();
            match parts.next() {
                Some("open") => {
                    let p = parts.next().ok_or("#open 경로")?;
                    crate::entities::drawing::text::set_drawing_dir(std::path::Path::new(p).parent());
                    let (doc, _) = dwg::load_path(std::path::Path::new(p))?;
                    s.set_document(doc, Some(p.into()));
                }
                Some("pick") => {
                    // #pick <entity> <x,y[,z]>: click an object at a point.
                    let i: usize = parts.next().and_then(|v| v.parse().ok()).ok_or("#pick 번호 좌표")?;
                    let p = parts.next().and_then(|v| session::parse_point(v, None, glam::DVec3::Z)).ok_or("#pick 좌표")?;
                    s.feed(session::command::Input::Pick(Some(i), p));
                }
                Some("select") => {
                    let items: Vec<&str> = parts.collect();
                    if items == ["all"] {
                        s.select_all();
                    } else {
                        s.select(items.iter().filter_map(|x| x.parse().ok()), false);
                    }
                }
                Some("save") => {
                    let p = parts.next().ok_or("#save 경로")?;
                    std::fs::write(p, dxf_r2000::write(&s.doc)).map_err(|e| e.to_string())?;
                }
                _ => {} // comment
            }
            continue;
        }
        s.submit(line);
    }
    for (_, l) in &s.log {
        eprintln!("{l}");
    }
    let (view, w, h) = parse_view(rest);
    render_png(&s, view, w, h, output)
}

fn render_png(s: &session::Session, view: camera::StdView, w: u32, h: u32, output: &str) -> Result<(), String> {
    use eframe::wgpu;
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| format!("GPU 어댑터 없음: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("GPU 장치 생성 실패: {e}"))?;

    let mut cam = camera::Camera::default();
    cam.set_view(view);
    if let Some((lo, hi)) = s.doc.bounds() {
        cam.fit(lo, hi, w as f64 / h as f64);
    }
    let mut vp = render::Viewport::new(&device);
    vp.upload(&device, &queue, &s.doc, &s.cache, s.model_cache.as_ref(), &s.sel, 1.0);
    vp.render(&device, &queue, &cam, [w, h], 1.0, true, &[]);
    let (w, h, px) = vp.read_pixels(&device, &queue).ok_or("읽기 실패")?;

    let file = std::fs::File::create(output).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).map_err(|e| e.to_string())?;
    eprintln!("wrote {output} ({w}x{h})");
    Ok(())
}
