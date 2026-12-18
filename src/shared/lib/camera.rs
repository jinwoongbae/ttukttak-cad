//! Orbit camera for the viewport. Z is up, as in CAD.

use glam::{DMat4, DVec2, DVec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    Ortho,
    Perspective,
}

#[derive(Clone, Debug)]
pub struct Camera {
    pub target: DVec3,
    /// Rotation about Z (radians). 0 looks along +Y.
    pub yaw: f64,
    /// Elevation above the XY plane (radians). PI/2 looks straight down.
    pub pitch: f64,
    /// Height of the visible area at the target, in world units.
    pub view_height: f64,
    pub projection: Projection,
}

const FOV_Y: f64 = 0.8; // radians, perspective only

impl Default for Camera {
    fn default() -> Self {
        let mut c = Camera {
            target: DVec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            view_height: 100.0,
            projection: Projection::Ortho,
        };
        c.set_view(StdView::Top);
        c
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StdView {
    Top,
    Front,
    Right,
    Iso,
}

impl Camera {
    pub fn set_view(&mut self, v: StdView) {
        let (yaw, pitch) = match v {
            // Tiny offset keeps "up" well defined when looking straight down.
            StdView::Top => (0.0, std::f64::consts::FRAC_PI_2 - 1e-6),
            StdView::Front => (0.0, 0.0),
            StdView::Right => (std::f64::consts::FRAC_PI_2, 0.0),
            StdView::Iso => (std::f64::consts::FRAC_PI_4, 35.264_f64.to_radians()),
        };
        self.yaw = yaw;
        self.pitch = pitch;
    }

    /// Unit vector from the target towards the eye.
    pub fn back(&self) -> DVec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        DVec3::new(sy * cp, -cy * cp, sp)
    }

    fn distance(&self) -> f64 {
        self.view_height * 0.5 / (FOV_Y * 0.5).tan()
    }

    pub fn eye(&self) -> DVec3 {
        self.target + self.back() * self.distance()
    }

    pub fn right(&self) -> DVec3 {
        let (sy, cy) = self.yaw.sin_cos();
        DVec3::new(cy, sy, 0.0)
    }

    pub fn up(&self) -> DVec3 {
        self.back().cross(self.right())
    }

    /// World -> clip matrix for a viewport of `aspect` = width / height.
    /// `depth_radius` bounds the scene so the clip planes fit it.
    pub fn view_proj(&self, aspect: f64, depth_radius: f64) -> DMat4 {
        let eye = self.eye();
        let view = look_at_rh(eye, self.target, self.up());
        let dist = self.distance();
        let r = depth_radius.max(self.view_height);
        let proj = match self.projection {
            Projection::Ortho => {
                let h = self.view_height * 0.5;
                let w = h * aspect;
                // Eye sits `dist` from target; cover the scene on both sides.
                orthographic_rh(-w, w, -h, h, dist - r * 2.0, dist + r * 2.0)
            }
            Projection::Perspective => {
                let near = (dist * 0.01).max(1e-6);
                perspective_rh(FOV_Y, aspect, near, dist + r * 4.0)
            }
        };
        proj * view
    }

    /// Orbit by a screen drag in pixels.
    pub fn orbit(&mut self, delta: DVec2) {
        self.yaw -= delta.x * 0.008;
        let lim = std::f64::consts::FRAC_PI_2 - 1e-4;
        self.pitch = (self.pitch + delta.y * 0.008).clamp(-lim, lim);
    }

    /// Pan by a screen drag in pixels, for a viewport `height_px` tall.
    pub fn pan(&mut self, delta: DVec2, height_px: f64) {
        let per_px = self.view_height / height_px.max(1.0);
        self.target += (-self.right() * delta.x + self.up() * delta.y) * per_px;
    }

    /// Zoom by `factor` (< 1 zooms in), keeping the world point under the
    /// cursor fixed. `cursor_ndc` is the cursor in [-1, 1] with +y up.
    pub fn zoom_at(&mut self, factor: f64, cursor_ndc: DVec2, aspect: f64) {
        let half_h = self.view_height * 0.5;
        let offset = self.right() * cursor_ndc.x * half_h * aspect + self.up() * cursor_ndc.y * half_h;
        // At the zoom limits the step is cut short: move the target only as
        // far as the zoom really went, or zooming back would not return.
        let new_height = (self.view_height * factor).clamp(1e-6, 1e12);
        let factor = new_height / self.view_height;
        self.view_height = new_height;
        self.target += offset * (1.0 - factor);
    }

    /// Smooth blend between two cameras (for view transitions).
    pub fn lerp(a: &Camera, b: &Camera, t: f64) -> Camera {
        let t = t.clamp(0.0, 1.0);
        let e = t * t * (3.0 - 2.0 * t); // smoothstep
        let mut dyaw = (b.yaw - a.yaw).rem_euclid(std::f64::consts::TAU);
        if dyaw > std::f64::consts::PI {
            dyaw -= std::f64::consts::TAU;
        }
        Camera {
            target: a.target.lerp(b.target, e),
            yaw: a.yaw + dyaw * e,
            pitch: a.pitch + (b.pitch - a.pitch) * e,
            view_height: (a.view_height.ln() + (b.view_height.ln() - a.view_height.ln()) * e).exp(),
            projection: if t < 0.5 { a.projection } else { b.projection },
        }
    }

    /// Frame the box `lo..hi`.
    pub fn fit(&mut self, lo: DVec3, hi: DVec3, aspect: f64) {
        self.target = (lo + hi) * 0.5;
        // Project the box corners onto the screen axes to get its extent.
        let (r, u) = (self.right(), self.up());
        let (mut w, mut h) = (0.0f64, 0.0f64);
        for i in 0..8 {
            let c = DVec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            ) - self.target;
            w = w.max(c.dot(r).abs());
            h = h.max(c.dot(u).abs());
        }
        let need = (h * 2.0).max(w * 2.0 / aspect.max(1e-6));
        self.view_height = (need * 1.1).max(1e-3);
    }
}

// Projection helpers (right-handed, depth 0..1 as wgpu expects).

fn look_at_rh(eye: DVec3, center: DVec3, up: DVec3) -> DMat4 {
    let f = (center - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    DMat4::from_cols(
        glam::DVec4::new(s.x, u.x, -f.x, 0.0),
        glam::DVec4::new(s.y, u.y, -f.y, 0.0),
        glam::DVec4::new(s.z, u.z, -f.z, 0.0),
        glam::DVec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

fn orthographic_rh(l: f64, r: f64, b: f64, t: f64, near: f64, far: f64) -> DMat4 {
    let c = 1.0 / (near - far);
    DMat4::from_cols(
        glam::DVec4::new(2.0 / (r - l), 0.0, 0.0, 0.0),
        glam::DVec4::new(0.0, 2.0 / (t - b), 0.0, 0.0),
        glam::DVec4::new(0.0, 0.0, c, 0.0),
        glam::DVec4::new(-(r + l) / (r - l), -(t + b) / (t - b), near * c, 1.0),
    )
}

fn perspective_rh(fov_y: f64, aspect: f64, near: f64, far: f64) -> DMat4 {
    let f = 1.0 / (fov_y * 0.5).tan();
    let c = 1.0 / (near - far);
    DMat4::from_cols(
        glam::DVec4::new(f / aspect, 0.0, 0.0, 0.0),
        glam::DVec4::new(0.0, f, 0.0, 0.0),
        glam::DVec4::new(0.0, 0.0, far * c, -1.0),
        glam::DVec4::new(0.0, 0.0, near * far * c, 0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_projects_to_centre_and_inside_depth() {
        for proj in [Projection::Ortho, Projection::Perspective] {
            let mut c = Camera { projection: proj, ..Camera::default() };
            c.target = DVec3::new(10.0, 20.0, 3.0);
            c.set_view(StdView::Iso);
            let m = c.view_proj(1.5, 50.0);
            let p = m.project_point3(c.target);
            assert!(p.x.abs() < 1e-9 && p.y.abs() < 1e-9, "{proj:?} {p}");
            assert!(p.z > 0.0 && p.z < 1.0, "{proj:?} depth {}", p.z);
            // Screen-right is +X in clip space.
            let r = m.project_point3(c.target + c.right());
            assert!(r.x > 0.0);
            let u = m.project_point3(c.target + c.up());
            assert!(u.y > 0.0);
        }
    }

    #[test]
    fn zooming_out_past_the_limit_and_back_returns() {
        let mut c = Camera::default();
        c.target = DVec3::new(14090.0, -1345.0, 0.0);
        c.view_height = 605.0;
        let start = c.clone();
        let cursor = DVec2::new(0.3, 0.2);
        // Far more wheel steps out than the zoom limit allows.
        for _ in 0..150 {
            c.zoom_at(1.35, cursor, 1.6);
        }
        assert_eq!(c.view_height, 1e12);
        for _ in 0..150 {
            c.zoom_at(1.0 / 1.35, cursor, 1.6);
            if c.view_height <= start.view_height {
                break;
            }
        }
        assert!((c.view_height / start.view_height - 1.0).abs() < 0.4, "{}", c.view_height);
        assert!(c.target.truncate().distance(start.target.truncate()) < c.view_height, "{:?}", c.target);
    }
}
