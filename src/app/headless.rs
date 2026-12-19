//! Drawing without a window: a picture of a session, for `--shot`,
//! `--script` and the MCP server.

use crate::entities::drawing::render;
use crate::entities::session::Session;
use crate::shared::lib::camera::{self, StdView};
use eframe::wgpu;

/// A GPU device kept for pictures taken one after another.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Gpu {
    pub fn new() -> Result<Gpu, String> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| format!("GPU 어댑터 없음: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("GPU 장치 생성 실패: {e}"))?;
        Ok(Gpu { device, queue })
    }

    /// The drawing as `w`×`h` RGBA pixels, fitted to the view.
    pub fn render(&self, s: &Session, view: StdView, w: u32, h: u32) -> Result<(u32, u32, Vec<u8>), String> {
        let mut cam = camera::Camera::default();
        cam.set_view(view);
        if let Some((lo, hi)) = s.doc.bounds() {
            // A little room around the drawing, so its edges show.
            let pad = (hi - lo) * 0.04;
            cam.fit(lo - pad, hi + pad, w as f64 / h as f64);
        }
        let mut vp = render::Viewport::new(&self.device);
        vp.upload(&self.device, &self.queue, &s.doc, &s.cache, s.model_cache.as_ref(), &s.sel, 1.0);
        vp.render(&self.device, &self.queue, &cam, [w, h], 1.0, true, &[]);
        vp.read_pixels(&self.device, &self.queue).ok_or_else(|| "읽기 실패".to_string())
    }

    /// The same picture as PNG bytes.
    pub fn render_png(&self, s: &Session, view: StdView, w: u32, h: u32) -> Result<Vec<u8>, String> {
        let (w, h, px) = self.render(s, view, w, h)?;
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).map_err(|e| e.to_string())?;
        Ok(out)
    }
}

/// "top", "front", "right" or "iso" (anything else is top).
pub fn view_named(name: &str) -> StdView {
    match name {
        "front" => StdView::Front,
        "right" => StdView::Right,
        "iso" => StdView::Iso,
        _ => StdView::Top,
    }
}
