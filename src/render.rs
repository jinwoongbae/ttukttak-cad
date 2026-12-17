//! Offscreen 3D viewport renderer (wgpu).
//!
//! Lines are drawn as screen-space quads (instanced), so width is in pixels
//! and selection/hover can be emphasised. Everything goes into MSAA colour +
//! depth targets that resolve into a texture the UI shows as an image. The
//! same path renders headless screenshots.

use crate::camera::Camera;
use crate::doc::{Document, Geom};
use crate::pick::GeomCache;
use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use glam::{DMat4, DVec2, DVec3};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use wgpu::util::DeviceExt;

pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const UI_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MSAA: u32 = 4;

/// Viewport background (sRGB).
pub const BACKGROUND: [f32; 3] = [0.118, 0.133, 0.157];
/// Selection highlight (sRGB).
pub const ACCENT: [f32; 3] = [0.30, 0.62, 1.0];

/// A world-space line segment drawn on top of everything (previews, hover).
#[derive(Clone, Copy)]
pub struct WorldLine {
    pub a: DVec3,
    pub b: DVec3,
    /// sRGB + alpha.
    pub color: [f32; 4],
    /// Logical points; scaled by pixels-per-point.
    pub width: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineInst {
    a: [f32; 3],
    b: [f32; 3],
    color: [f32; 4],
    width: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TriVertex {
    pos: [f32; 3],
    color: [f32; 3],
    normal: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ImgVertex {
    pos: [f32; 3],
    uv: [f32; 2],
}

/// What is drawn, in drawing order: runs of ordinary geometry, and the
/// wipeouts and images that cover whatever came before them.
enum Seg {
    Scene { lines: Range<u32>, tris: Range<u32> },
    Wipe(Range<u32>),
    Picture { verts: Range<u32>, tex: String },
}

/// Uploaded geometry of one space, relative to `origin`.
#[derive(Default)]
struct Scene {
    imgs: Option<(wgpu::Buffer, u32)>,
    segs: Vec<Seg>,
    lines: Option<(wgpu::Buffer, u32)>,
    tris: Option<(wgpu::Buffer, u32)>,
}

/// A sheet's window onto the model: which model scene it shows, how,
/// and its own camera matrix.
struct Window {
    scene: usize,
    to_sheet: DMat4,
    /// Its outline on the sheet, and the part of `masks` outside it.
    corners: Vec<DVec3>,
    mask: Option<Range<u32>>,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// A loaded picture, ready to sample.
struct Tex {
    bind: wgpu::BindGroup,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    light: [f32; 4],
    viewport: [f32; 4],
}

const SHADER: &str = r#"
struct U { view_proj: mat4x4<f32>, light: vec4<f32>, viewport: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;

struct LOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_line(@builtin(vertex_index) vi: u32,
           @location(0) a: vec3<f32>, @location(1) b: vec3<f32>,
           @location(2) color: vec4<f32>, @location(3) width: f32) -> LOut {
    var o: LOut;
    o.color = color;
    var ca = u.view_proj * vec4<f32>(a, 1.0);
    var cb = u.view_proj * vec4<f32>(b, 1.0);
    let eps = 1e-6;
    if (ca.w < eps && cb.w < eps) {
        o.pos = vec4<f32>(4.0, 4.0, 4.0, 1.0);
        return o;
    }
    // Clip against the eye plane so perspective lines behind the camera behave.
    if (ca.w < eps) { ca = mix(ca, cb, (eps - ca.w) / (cb.w - ca.w)); }
    if (cb.w < eps) { cb = mix(cb, ca, (eps - cb.w) / (ca.w - cb.w)); }
    let half_vp = u.viewport.xy * 0.5;
    let sa = ca.xy / ca.w * half_vp;
    let sb = cb.xy / cb.w * half_vp;
    var dir = sb - sa;
    let len = length(dir);
    if (len > 1e-6) { dir = dir / len; } else { dir = vec2<f32>(1.0, 0.0); }
    let nrm = vec2<f32>(-dir.y, dir.x);
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0));
    let k = corners[vi];
    let hw = width * 0.5;
    var c = ca;
    if (k.x > 0.5) { c = cb; }
    // Extend past the ends by half the width so strips join without gaps.
    let off = dir * hw * (k.x * 2.0 - 1.0) + nrm * hw * k.y;
    o.pos = vec4<f32>(c.xy + off / half_vp * c.w, c.z, c.w);
    return o;
}

@fragment
fn fs_line(i: LOut) -> @location(0) vec4<f32> {
    return i.color;
}

struct TOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

@vertex
fn vs_tri(@location(0) pos: vec3<f32>, @location(1) color: vec3<f32>, @location(2) normal: vec3<f32>) -> TOut {
    var o: TOut;
    o.pos = u.view_proj * vec4<f32>(pos, 1.0);
    o.color = color;
    o.normal = normal;
    return o;
}

// A viewport's mask: what lies outside its outline, at the nearest depth
// (nothing behind draws) or back at the farthest (cleared again).
@vertex
fn vs_mask_near(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    var p = u.view_proj * vec4<f32>(pos, 1.0);
    p.z = 0.0;
    return p;
}

@vertex
fn vs_mask_far(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    var p = u.view_proj * vec4<f32>(pos, 1.0);
    p.z = p.w;
    return p;
}

@fragment
fn fs_mask() {
}

struct IOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(1) @binding(0) var pic: texture_2d<f32>;
@group(1) @binding(1) var pic_sampler: sampler;

@vertex
fn vs_img(@location(0) pos: vec3<f32>, @location(1) uv: vec2<f32>) -> IOut {
    var o: IOut;
    o.pos = u.view_proj * vec4<f32>(pos, 1.0);
    o.uv = uv;
    return o;
}

@fragment
fn fs_img(i: IOut) -> @location(0) vec4<f32> {
    return textureSample(pic, pic_sampler, i.uv);
}

@fragment
fn fs_tri(i: TOut) -> @location(0) vec4<f32> {
    // Text glyphs carry no normal: flat, unlit colour.
    if (dot(i.normal, i.normal) < 0.25) {
        return vec4<f32>(i.color, 1.0);
    }
    let d = abs(dot(normalize(i.normal), normalize(u.light.xyz)));
    return vec4<f32>(i.color * (0.32 + 0.60 * d), 1.0);
}
"#;

/// The targets are sRGB, so colours given in sRGB must be linearised.
fn lin(c: [f32; 3]) -> [f32; 3] {
    c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) })
}

fn lin4(c: [f32; 4]) -> [f32; 4] {
    let [r, g, b] = lin([c[0], c[1], c[2]]);
    [r, g, b, c[3]]
}

struct Targets {
    size: [u32; 2],
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
    resolve: wgpu::Texture,
    resolve_view: wgpu::TextureView,
    /// Same pixels viewed as plain UNORM: egui works in gamma space and
    /// must get the stored sRGB bytes without a decode on sampling.
    ui_view: wgpu::TextureView,
}

pub struct Viewport {
    line_pipe: wgpu::RenderPipeline,
    overlay_pipe: wgpu::RenderPipeline,
    tri_pipe: wgpu::RenderPipeline,
    /// Wipeouts: background-coloured faces over everything before them.
    cover_pipe: wgpu::RenderPipeline,
    /// Depth-only: shut out, then open again, what lies outside a
    /// non-rectangular viewport.
    mask_near_pipe: wgpu::RenderPipeline,
    mask_far_pipe: wgpu::RenderPipeline,
    /// Those outsides, for all windows, relative to `origin`.
    masks: Option<(wgpu::Buffer, u32)>,
    img_pipe: wgpu::RenderPipeline,
    tex_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Pictures by file, loaded once; `None` when the file can't be read.
    textures: HashMap<String, Option<Tex>>,
    scene: Scene,
    /// On a sheet: the model, once per set of viewport-frozen layers, and
    /// the windows that show it.
    model_scenes: Vec<(Vec<String>, Scene)>,
    model_origin: DVec3,
    windows: Vec<Window>,
    bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// The grid's own camera matrix, centred where it is drawn: far from
    /// the drawing's origin, f32 could no longer place its lines.
    grid_uniform_buf: wgpu::Buffer,
    grid_bind_group: wgpu::BindGroup,
    /// Vertices are stored relative to this point to keep f32 precise for
    /// drawings far from the origin.
    origin: DVec3,
    /// Radius of the document around `origin`, for clip planes.
    pub scene_radius: f64,
    targets: Option<Targets>,
}

impl Viewport {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("viewport bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() }],
        });
        let grid_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grid uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let grid_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grid bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: grid_uniform_buf.as_entire_binding() }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("picture bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let img_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("picture layout"),
            bind_group_layouts: &[Some(&bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("picture sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let line_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32];
        let img_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2];
        let img_vlayout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ImgVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &img_attrs,
        };
        let tri_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3];
        let line_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LineInst>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &line_attrs,
        };
        let tri_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<TriVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &tri_attrs,
        };
        // `cover`: drawn over what is there (depth always passes) and sets
        // the depth, so later lines in the same plane still show.
        let make_full = |label, layout: &wgpu::PipelineLayout, vs, fs, vlayout: wgpu::VertexBufferLayout, depth_test: bool, cover: bool, bias: i32, blend: bool, colour: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[Some(vlayout)],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_test || cover),
                    depth_compare: Some(if depth_test && !cover { wgpu::CompareFunction::LessEqual } else { wgpu::CompareFunction::Always }),
                    stencil: Default::default(),
                    // Faces sit slightly behind their edges.
                    bias: wgpu::DepthBiasState { constant: bias, slope_scale: bias as f32 * 0.5, clamp: 0.0 },
                }),
                multisample: wgpu::MultisampleState { count: MSAA, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: if colour { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let make_with = |label, layout: &wgpu::PipelineLayout, vs, fs, vlayout, depth_test, cover, bias, blend| make_full(label, layout, vs, fs, vlayout, depth_test, cover, bias, blend, true);
        let make = |label, vs, fs, vlayout, depth_test, bias, blend| make_with(label, &layout, vs, fs, vlayout, depth_test, false, bias, blend);
        let mask_near_pipe = make_full("viewport mask", &layout, "vs_mask_near", "fs_mask", tri_layout.clone(), false, true, 0, false, false);
        let mask_far_pipe = make_full("viewport mask clear", &layout, "vs_mask_far", "fs_mask", tri_layout.clone(), false, true, 0, false, false);
        let line_pipe = make("lines", "vs_line", "fs_line", line_layout.clone(), true, 0, true);
        let overlay_pipe = make("overlay lines", "vs_line", "fs_line", line_layout, false, 0, true);
        let tri_pipe = make("faces", "vs_tri", "fs_tri", tri_layout.clone(), true, 3, false);
        let cover_pipe = make_with("wipeouts", &layout, "vs_tri", "fs_tri", tri_layout, true, true, 12, false);
        let img_pipe = make_with("pictures", &img_layout, "vs_img", "fs_img", img_vlayout, true, true, 12, true);

        Viewport {
            line_pipe,
            overlay_pipe,
            tri_pipe,
            cover_pipe,
            mask_near_pipe,
            mask_far_pipe,
            masks: None,
            img_pipe,
            tex_bgl,
            sampler,
            textures: HashMap::new(),
            scene: Scene::default(),
            model_scenes: Vec::new(),
            model_origin: DVec3::ZERO,
            windows: Vec::new(),
            bgl,
            uniform_buf,
            bind_group,
            grid_uniform_buf,
            grid_bind_group,
            origin: DVec3::ZERO,
            scene_radius: 1.0,
            targets: None,
        }
    }

    /// Re-upload geometry after the document, selection or DPI changed.
    /// `model` is the model's geometry when a sheet is shown, for its windows.
    #[allow(clippy::too_many_arguments)]
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, doc: &Document, cache: &GeomCache, model: Option<&GeomCache>, sel: &BTreeSet<usize>, ppp: f32) {
        let (lo, hi) = doc.bounds().unwrap_or((DVec3::ZERO, DVec3::ZERO));
        self.origin = ((lo + hi) * 0.5).round();
        self.scene_radius = ((hi - lo).length() * 0.5).max(1.0);
        let shown = |l: usize| doc.layers.get(l).is_some_and(|l| l.visible);
        let mark = self.scene_radius * 0.006;
        self.scene = self.build_scene(device, queue, doc, &doc.entities, cache, sel, ppp, self.origin, mark, &shown);

        // The model through each window of the sheet.
        self.model_scenes.clear();
        self.windows.clear();
        self.masks = None;
        let Some(model) = model.filter(|_| doc.space.is_some()) else { return };
        let views: Vec<&crate::doc::Viewport> = doc
            .entities
            .iter()
            .filter(|e| shown(e.layer))
            .filter_map(|e| match &e.geom {
                Geom::Viewport(v) if v.on => Some(&**v),
                _ => None,
            })
            .collect();
        let Some(first) = views.first() else { return };
        // Model vertices relative to what the first window looks at.
        self.model_origin = first.target.round();
        let model_ents = doc.model_entities();
        let model_mark = first.view_height * 0.003;
        let mut masks: Vec<TriVertex> = Vec::new();
        for v in views {
            let mut frozen: Vec<String> = v.frozen.iter().map(|n| n.to_uppercase()).collect();
            frozen.sort();
            let k = match self.model_scenes.iter().position(|(f, _)| *f == frozen) {
                Some(k) => k,
                None => {
                    let ok = |l: usize| doc.layers.get(l).is_some_and(|l| l.visible && !frozen.binary_search(&l.name.to_uppercase()).is_ok());
                    let sc = self.build_scene(device, queue, doc, model_ents, model, &BTreeSet::new(), ppp, self.model_origin, model_mark, &ok);
                    self.model_scenes.push((frozen, sc));
                    self.model_scenes.len() - 1
                }
            };
            let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("window uniforms"),
                size: std::mem::size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("window bind group"),
                layout: &self.bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() }],
            });
            // Outside the clip outline, within its box: even-odd fill of
            // the box and the outline.
            let corners = v.outline();
            let mask = v.clip.as_ref().map(|clip| {
                let (lo, hi) = clip.iter().fold((DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
                let (lo, hi) = (lo - (hi - lo) * 0.01, hi + (hi - lo) * 0.01);
                let rect = vec![lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)];
                let start = masks.len() as u32;
                for t in crate::hatch::fill(&[rect, clip.clone()]) {
                    for p in t {
                        masks.push(TriVertex { pos: (p.extend(v.center.z) - self.origin).as_vec3().to_array(), color: [0.0; 3], normal: [0.0; 3] });
                    }
                }
                start..masks.len() as u32
            });
            self.windows.push(Window { scene: k, to_sheet: v.model_to_sheet(), corners, mask, uniform_buf, bind_group });
        }
        self.masks = upload_buf(device, &masks, "viewport masks");
    }

    /// Lines, faces and pictures of `ents` (with their `cache`), relative to
    /// `o`, keeping the layers `layer_ok` allows.
    #[allow(clippy::too_many_arguments)]
    fn build_scene(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, doc: &Document, ents: &[crate::doc::Entity], cache: &GeomCache, sel: &BTreeSet<usize>, ppp: f32, o: DVec3, mark: f64, layer_ok: &dyn Fn(usize) -> bool) -> Scene {
        let rel = |p: DVec3| (p - o).as_vec3().to_array();

        let mut lines: Vec<LineInst> = Vec::new();
        let mut tris: Vec<TriVertex> = Vec::new();
        let mut imgs: Vec<ImgVertex> = Vec::new();
        let mut segs: Vec<Seg> = Vec::new();
        // Start of the run of ordinary geometry not yet in `segs`.
        let mut run = (0u32, 0u32);
        let bg = lin(BACKGROUND);
        let mut covered = |c: &crate::pick::Cover, lines: &Vec<LineInst>, tris: &mut Vec<TriVertex>, segs: &mut Vec<Seg>, run: &mut (u32, u32)| {
            let (l, t) = (lines.len() as u32, tris.len() as u32);
            if l > run.0 || t > run.1 {
                segs.push(Seg::Scene { lines: run.0..l, tris: run.1..t });
            }
            match c {
                crate::pick::Cover::Wipe(ts) => {
                    for p in ts.iter().flatten() {
                        tris.push(TriVertex { pos: rel(*p), color: bg, normal: [0.0; 3] });
                    }
                    segs.push(Seg::Wipe(t..tris.len() as u32));
                }
                crate::pick::Cover::Picture { path, embedded, tris: ts } => {
                    let key = self.texture(device, queue, doc, path, embedded.as_ref());
                    if let Some(key) = key {
                        let start = imgs.len() as u32;
                        for (p, uv) in ts.iter().flatten() {
                            imgs.push(ImgVertex { pos: rel(*p), uv: *uv });
                        }
                        segs.push(Seg::Picture { verts: start..imgs.len() as u32, tex: key });
                    }
                }
            }
            *run = (lines.len() as u32, tris.len() as u32);
        };
        let accent = lin4([ACCENT[0], ACCENT[1], ACCENT[2], 1.0]);
        for (i, e) in ents.iter().enumerate() {
            if !layer_ok(e.layer) || i >= cache.parts.len() {
                continue;
            }
            if let Some(c) = &cache.covers[i] {
                covered(c, &lines, &mut tris, &mut segs, &mut run);
            }
            let selected = sel.contains(&i);
            let base = lin(doc.resolve_color(e).to_f32());
            let (color, width) = if selected { (accent, 2.2 * ppp) } else { ([base[0], base[1], base[2], 1.0], 1.15 * ppp) };
            let mut seg = |a: DVec3, b: DVec3| lines.push(LineInst { a: rel(a), b: rel(b), color, width, _pad: 0.0 });
            if let Geom::Point(p) = &e.geom {
                for d in [DVec3::X, DVec3::Y, DVec3::Z] {
                    seg(*p - d * mark, *p + d * mark);
                }
            }
            let parts = &cache.parts[i];
            // A selected wipeout or image shows its outline even with frames off.
            let drawn = if selected && matches!(e.geom, Geom::Image(_) | Geom::Wipeout(_)) { None } else { cache.drawn[i].as_ref() };
            if parts.is_empty() {
                for strip in drawn.unwrap_or(&cache.strips[i]) {
                    for w in strip.windows(2) {
                        seg(w[0], w[1]);
                    }
                }
            }
            let tint = lin(ACCENT);
            let fc = if selected { [0, 1, 2].map(|k| base[k] * 0.5 + tint[k] * 0.25) } else { base.map(|c| c * 0.62) };
            // Solid hatches lighten when selected so the pick shows but the area stays readable.
            let text_color = if !selected {
                base
            } else if matches!(e.geom, Geom::Hatch(_)) {
                [0, 1, 2].map(|k| base[k] * 0.45 + lin(ACCENT)[k] * 0.55)
            } else {
                lin(ACCENT)
            };
            if parts.is_empty() {
                for t in &cache.fills[i] {
                    for p in t {
                        tris.push(TriVertex { pos: rel(*p), color: text_color, normal: [0.0; 3] });
                    }
                }
            }
            // Insert pieces in their own colours, on their own layers.
            for part in parts {
                if !layer_ok(part.layer) {
                    continue;
                }
                if let Some(c) = &part.cover {
                    covered(c, &lines, &mut tris, &mut segs, &mut run);
                }
                let pc = lin(doc.resolve_color(&crate::doc::Entity::new(part.layer, part.color, Geom::Point(DVec3::ZERO))).to_f32());
                let lc = if selected { accent } else { [pc[0], pc[1], pc[2], 1.0] };
                let strips = match drawn {
                    Some(d) => &d[part.drawn.clone()],
                    None => &cache.strips[i][part.strips.clone()],
                };
                for strip in strips {
                    for w in strip.windows(2) {
                        lines.push(LineInst { a: rel(w[0]), b: rel(w[1]), color: lc, width, _pad: 0.0 });
                    }
                }
                let fc = if selected { lin(ACCENT) } else { pc };
                for t in &cache.fills[i][part.fills.clone()] {
                    for p in t {
                        tris.push(TriVertex { pos: rel(*p), color: fc, normal: [0.0; 3] });
                    }
                }
            }
            // Solids carry smooth normals for their curved faces.
            if let Geom::Solid(s) = &e.geom {
                let m = &s.mesh;
                for t in &m.tris {
                    for &k in t {
                        tris.push(TriVertex { pos: rel(m.pos[k as usize]), color: fc, normal: m.nrm[k as usize].as_vec3().to_array() });
                    }
                }
                continue;
            }
            for t in crate::geom::face_tris(&e.geom) {
                let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero().as_vec3().to_array();
                for p in t {
                    tris.push(TriVertex { pos: rel(p), color: fc, normal: n });
                }
            }
        }
        let (l, t) = (lines.len() as u32, tris.len() as u32);
        if l > run.0 || t > run.1 {
            segs.push(Seg::Scene { lines: run.0..l, tris: run.1..t });
        }
        Scene { segs, lines: upload_buf(device, &lines, "scene lines"), tris: upload_buf(device, &tris, "scene faces"), imgs: upload_buf(device, &imgs, "pictures") }
    }

    /// The picture a drawing links as `path`, loaded on first use. Looked
    /// for as written, then next to the drawing; a pasted OLE object's is
    /// in the drawing. Returns its cache key.
    fn texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, doc: &Document, path: &str, embedded: Option<&(u64, std::sync::Arc<image::RgbaImage>)>) -> Option<String> {
        let max = device.limits().max_texture_dimension_2d;
        let (key, found) = match embedded {
            Some((id, _)) => (format!("embedded:{id:x}"), None),
            None => {
                let found = find_image(doc, path)?;
                (found.to_string_lossy().into_owned(), Some(found))
            }
        };
        if !self.textures.contains_key(&key) {
            let picture = match (&found, embedded) {
                (Some(f), _) => load_picture(f, max),
                (None, Some((_, p))) => Some(fit_texture(image::DynamicImage::ImageRgba8((**p).clone()), max)),
                _ => None,
            };
            let tex = picture.map(|img| {
                let (w, h) = img.dimensions();
                let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("picture"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                queue.write_texture(
                    texture.as_image_copy(),
                    img.as_raw(),
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) },
                    size,
                );
                let view = texture.create_view(&Default::default());
                let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("picture bg"),
                    layout: &self.tex_bgl,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) }],
                });
                Tex { bind }
            });
            self.textures.insert(key.clone(), tex);
        }
        self.textures[&key].as_ref().map(|_| key)
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, size: [u32; 2]) -> bool {
        let size = [size[0].max(1), size[1].max(1)];
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return false;
        }
        let tex = |label, format, samples, usage, view_formats: &[wgpu::TextureFormat]| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats,
            })
        };
        let msaa = tex("viewport msaa", COLOR_FORMAT, MSAA, wgpu::TextureUsages::RENDER_ATTACHMENT, &[]);
        let depth = tex("viewport depth", DEPTH_FORMAT, MSAA, wgpu::TextureUsages::RENDER_ATTACHMENT, &[]);
        let resolve = tex(
            "viewport resolve",
            COLOR_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            &[UI_FORMAT],
        );
        self.targets = Some(Targets {
            size,
            msaa: msaa.create_view(&Default::default()),
            depth: depth.create_view(&Default::default()),
            resolve_view: resolve.create_view(&Default::default()),
            ui_view: resolve.create_view(&wgpu::TextureViewDescriptor { format: Some(UI_FORMAT), ..Default::default() }),
            resolve,
        });
        true
    }

    /// Camera matrix as the GPU uses it, for CPU-side projection.
    pub fn view_proj(&self, cam: &Camera, aspect: f64) -> DMat4 {
        cam.view_proj(aspect, self.scene_radius + (cam.target - self.origin).length())
    }

    /// Render a frame. `on_top` lines ignore depth (previews, hover).
    /// Returns true if the output texture was recreated (callers that show
    /// it must re-register it).
    #[allow(clippy::too_many_arguments)]
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, cam: &Camera, size: [u32; 2], ppp: f32, show_grid: bool, on_top: &[WorldLine]) -> bool {
        let recreated = self.ensure_targets(device, size);
        let t = self.targets.as_ref().unwrap();
        let aspect = t.size[0] as f64 / t.size[1] as f64;

        let vp = self.view_proj(cam, aspect) * DMat4::from_translation(self.origin);
        let light = (cam.back() * 0.8 + cam.up() * 0.5 - cam.right() * 0.35).normalize();
        let u = Uniforms {
            view_proj: vp.as_mat4().to_cols_array_2d(),
            light: light.as_vec3().extend(0.0).to_array(),
            viewport: [t.size[0] as f32, t.size[1] as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&u));
        let sheet_vp = self.view_proj(cam, aspect);
        for win in &self.windows {
            let m = sheet_vp * win.to_sheet * DMat4::from_translation(self.model_origin);
            queue.write_buffer(&win.uniform_buf, 0, bytemuck::bytes_of(&Uniforms { view_proj: m.as_mat4().to_cols_array_2d(), ..u }));
        }

        let o = self.origin;
        let rel = |p: DVec3| (p - o).as_vec3().to_array();
        let mut grid = Vec::new();
        if show_grid {
            // Relative to a point under the view, not the drawing's origin.
            let go = DVec3::new(cam.target.x, cam.target.y, 0.0);
            let gu = Uniforms { view_proj: (self.view_proj(cam, aspect) * DMat4::from_translation(go)).as_mat4().to_cols_array_2d(), ..u };
            queue.write_buffer(&self.grid_uniform_buf, 0, bytemuck::bytes_of(&gu));
            let rel_g = |p: DVec3| (p - go).as_vec3().to_array();
            grid_lines(cam, aspect, t.size[1] as f64, ppp, &mut |a, b, color, width| grid.push(LineInst { a: rel_g(a), b: rel_g(b), color: lin4(color), width, _pad: 0.0 }));
        }
        let grid_buf = upload_buf(device, &grid, "grid");
        let top: Vec<LineInst> = on_top
            .iter()
            .map(|l| LineInst { a: rel(l.a), b: rel(l.b), color: lin4(l.color), width: l.width * ppp, _pad: 0.0 })
            .collect();
        let top_buf = upload_buf(device, &top, "on top");

        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("viewport") });
        {
            let [r, g, b] = lin(BACKGROUND).map(f64::from);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.msaa,
                    depth_slice: None,
                    resolve_target: Some(&t.resolve_view),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }), store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            let draw_lines = |pass: &mut wgpu::RenderPass, pipe, buf: &Option<(wgpu::Buffer, u32)>| {
                if let Some((buf, n)) = buf {
                    pass.set_pipeline(pipe);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..6, 0..*n);
                }
            };
            if grid_buf.is_some() {
                pass.set_bind_group(0, &self.grid_bind_group, &[]);
                draw_lines(&mut pass, &self.overlay_pipe, &grid_buf);
                pass.set_bind_group(0, &self.bind_group, &[]);
            }
            // The model through the sheet's windows, each cut to its frame.
            let [w, h] = t.size;
            for win in &self.windows {
                let Some(sc) = self.model_scenes.get(win.scene).map(|(_, sc)| sc) else { continue };
                let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &c in &win.corners {
                    let p = sheet_vp.project_point3(c);
                    let (x, y) = ((p.x + 1.0) * 0.5 * w as f64, (1.0 - p.y) * 0.5 * h as f64);
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
                let (x0, y0) = (x0.floor().clamp(0.0, w as f64) as u32, y0.floor().clamp(0.0, h as f64) as u32);
                let (x1, y1) = (x1.ceil().clamp(0.0, w as f64) as u32, y1.ceil().clamp(0.0, h as f64) as u32);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                let mask = win.mask.as_ref().zip(self.masks.as_ref()).map(|(r, (buf, _))| (r.clone(), buf));
                if let Some((r, buf)) = &mask {
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_pipeline(&self.mask_near_pipe);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(r.clone(), 0..1);
                }
                pass.set_bind_group(0, &win.bind_group, &[]);
                self.draw_scene(&mut pass, sc);
                if let Some((r, buf)) = &mask {
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_pipeline(&self.mask_far_pipe);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(r.clone(), 0..1);
                }
            }
            pass.set_scissor_rect(0, 0, w, h);
            pass.set_bind_group(0, &self.bind_group, &[]);
            self.draw_scene(&mut pass, &self.scene);
            draw_lines(&mut pass, &self.overlay_pipe, &top_buf);
        }
        queue.submit([enc.finish()]);
        recreated
    }

    fn draw_scene(&self, pass: &mut wgpu::RenderPass, sc: &Scene) {
    // In drawing order: each wipeout or picture covers what came before.
    for seg in &sc.segs {
            match seg {
                Seg::Scene { lines, tris } => {
                    if let Some((buf, _)) = &sc.tris
                        && !tris.is_empty()
                    {
                        pass.set_pipeline(&self.tri_pipe);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(tris.clone(), 0..1);
                    }
                    if let Some((buf, _)) = &sc.lines
                        && !lines.is_empty()
                    {
                        pass.set_pipeline(&self.line_pipe);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..6, lines.clone());
                    }
                }
                Seg::Wipe(tris) => {
                    if let Some((buf, _)) = &sc.tris {
                        pass.set_pipeline(&self.cover_pipe);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(tris.clone(), 0..1);
                    }
                }
                Seg::Picture { verts, tex } => {
                    if let (Some((buf, _)), Some(Some(t))) = (&sc.imgs, self.textures.get(tex)) {
                        pass.set_pipeline(&self.img_pipe);
                        pass.set_bind_group(1, &t.bind, &[]);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(verts.clone(), 0..1);
                    }
                }
            }
        }
    }

    /// The rendered frame, for showing as an egui image.
    pub fn output_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.ui_view)
    }

    /// Read the last rendered frame back as tightly packed RGBA8 (sRGB).
    pub fn read_pixels(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<(u32, u32, Vec<u8>)> {
        let t = self.targets.as_ref()?;
        let [w, h] = t.size;
        let row = (w * 4).div_ceil(256) * 256;
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            t.resolve.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = slice.get_mapped_range().ok()?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let s = (y * row) as usize;
            out.extend_from_slice(&data[s..s + (w * 4) as usize]);
        }
        Some((w, h, out))
    }
}

/// Where a linked image's file is: as written, beside the drawing under
/// the same relative path, or beside it by file name alone.
pub fn find_image(doc: &Document, path: &str) -> Option<std::path::PathBuf> {
    if path.is_empty() {
        return None;
    }
    let p = std::path::PathBuf::from(path.replace('/', "\\"));
    let mut tries = vec![p.clone()];
    if let Some(dir) = &doc.folder {
        if p.is_relative() {
            tries.push(dir.join(&p));
        }
        if let Some(name) = std::path::Path::new(&path.replace('\\', "/")).file_name() {
            tries.push(dir.join(name));
        }
    }
    tries.into_iter().find(|t| t.is_file())
}

/// Decode a picture, shrunk to fit a texture if it is very large.
fn load_picture(path: &std::path::Path, max: u32) -> Option<image::RgbaImage> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    Some(fit_texture(img, max))
}

fn fit_texture(img: image::DynamicImage, max: u32) -> image::RgbaImage {
    let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
    img.to_rgba8()
}

fn upload_buf<T: Pod>(device: &wgpu::Device, v: &[T], label: &str) -> Option<(wgpu::Buffer, u32)> {
    (!v.is_empty()).then(|| {
        (
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytemuck::cast_slice(v), usage: wgpu::BufferUsages::VERTEX }),
            v.len() as u32,
        )
    })
}

/// Grid on the XY plane around the view target, plus world axes. The step
/// is a power of ten giving 4-40 cells over the view height; minor lines
/// fade out as cells get small.
fn grid_lines(cam: &Camera, aspect: f64, height_px: f64, ppp: f32, out: &mut dyn FnMut(DVec3, DVec3, [f32; 4], f32)) {
    let step = 10f64.powf((cam.view_height / 40.0).log10().ceil());
    let cell_px = step / cam.view_height * height_px / ppp as f64;
    let minor_a = (((cell_px - 6.0) / 30.0).clamp(0.0, 1.0) * 0.07) as f32;
    let half = ((cam.view_height * aspect.max(1.0) * 1.6 / step).ceil() as i64 + 1).clamp(10, 400);
    let cx = (cam.target.x / step).round() * step;
    let cy = (cam.target.y / step).round() * step;
    let ext = half as f64 * step;
    let w = ppp;
    let style = |v: f64| {
        let k = (v / step).round() as i64;
        if k.rem_euclid(10) == 0 { [1.0, 1.0, 1.0, 0.11] } else { [1.0, 1.0, 1.0, minor_a] }
    };
    for i in -half..=half {
        let x = cx + i as f64 * step;
        let y = cy + i as f64 * step;
        if (x / step).round() != 0.0 && style(x)[3] > 0.0 {
            out(DVec3::new(x, cy - ext, 0.0), DVec3::new(x, cy + ext, 0.0), style(x), w);
        }
        if (y / step).round() != 0.0 && style(y)[3] > 0.0 {
            out(DVec3::new(cx - ext, y, 0.0), DVec3::new(cx + ext, y, 0.0), style(y), w);
        }
    }
    // World axes along the grid: X red, Y green; Z blue up from the origin.
    out(DVec3::new(cx - ext, 0.0, 0.0), DVec3::new(cx + ext, 0.0, 0.0), [0.85, 0.32, 0.32, 0.5], w * 1.2);
    out(DVec3::new(0.0, cy - ext, 0.0), DVec3::new(0.0, cy + ext, 0.0), [0.35, 0.78, 0.38, 0.5], w * 1.2);
    out(DVec3::ZERO, DVec3::Z * cam.view_height * 0.12, [0.35, 0.5, 1.0, 0.8], w * 1.2);
}
