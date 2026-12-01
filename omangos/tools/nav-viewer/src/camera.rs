//! A Z-up free-fly (noclip) camera: WASD moves through the scene, mouse-drag looks around, Shift
//! boosts speed, scroll tunes the base speed. It produces the `view_proj` matrix the mesh shader
//! consumes and the CPU `world → screen` / `screen → ray` maps the egui overlay and picking need. It
//! holds no egui or wgpu state — `app.rs` drives it from pointer + keyboard input.

use egui::{Pos2, Rect};
use glam::{Mat4, Vec2, Vec3, Vec4};

/// Free-fly camera positioned in the server frame (`+Z` up).
pub struct FlyCamera {
    /// Eye position.
    pub pos: Vec3,
    /// Azimuth around `+Z`, radians.
    pub yaw: f32,
    /// Elevation, radians (clamped away from the poles).
    pub pitch: f32,
    /// Vertical field of view, radians.
    pub fov_y: f32,
    /// Base movement speed, yards/second (Shift multiplies it; scroll tunes it).
    pub speed: f32,
    /// The scene radius, for far-plane sizing.
    pub scene_radius: f32,
}

/// Shift-held speed multiplier.
pub const BOOST: f32 = 6.0;

impl FlyCamera {
    /// Places the camera back and above `center`, looking at it, with a speed scaled to the scene.
    #[must_use]
    pub fn framing(center: Vec3, radius: f32) -> Self {
        let pos = center + Vec3::new(-1.0, -1.0, 0.8).normalize() * radius * 1.6;
        let dir = (center - pos).normalize_or_zero();
        FlyCamera {
            pos,
            yaw: dir.y.atan2(dir.x),
            pitch: dir.z.clamp(-1.0, 1.0).asin(),
            fov_y: 60f32.to_radians(),
            // A fixed base speed (yd/s) so close-up movement stays controllable regardless of scene
            // size; Shift (BOOST) and scroll cover fast traversal of a big continent window.
            speed: 100.0,
            scene_radius: radius,
        }
    }

    /// The unit view direction from the current yaw/pitch.
    #[must_use]
    pub fn dir(&self) -> Vec3 {
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        Vec3::new(cp * cy, cp * sy, sp)
    }

    /// The unit rightward (strafe) axis, on the horizon plane.
    #[must_use]
    pub fn right(&self) -> Vec3 {
        self.dir().cross(Vec3::Z).normalize_or_zero()
    }

    /// Keeps pitch off the exact poles so the `+Z` up vector never becomes parallel to the view.
    pub fn clamp(&mut self) {
        self.pitch = self.pitch.clamp(-1.53, 1.53);
        self.speed = self.speed.clamp(1.0, 100_000.0);
    }

    /// The view-projection matrix for a viewport of the given pixel `aspect` (width / height).
    #[must_use]
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = Mat4::look_at_rh(self.pos, self.pos + self.dir(), Vec3::Z);
        let far = (self.scene_radius * 20.0).max(5_000.0);
        let proj = Mat4::perspective_rh(self.fov_y, aspect.max(0.01), 0.5, far);
        proj * view
    }

    /// Projects a server-frame point to a screen position within `rect`, or `None` if behind the eye.
    #[must_use]
    pub fn world_to_screen(&self, p: Vec3, rect: Rect) -> Option<Pos2> {
        let clip = self.view_proj(rect.aspect_ratio()) * Vec4::new(p.x, p.y, p.z, 1.0);
        if clip.w <= 1e-5 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        let x = rect.left() + (ndc.x * 0.5 + 0.5) * rect.width();
        let y = rect.top() + (1.0 - (ndc.y * 0.5 + 0.5)) * rect.height();
        Some(Pos2::new(x, y))
    }

    /// A picking ray (origin, unit direction) through screen position `sp` within `rect`.
    #[must_use]
    pub fn screen_to_ray(&self, sp: Pos2, rect: Rect) -> (Vec3, Vec3) {
        let inv = self.view_proj(rect.aspect_ratio()).inverse();
        let ndc = Vec2::new(
            (sp.x - rect.left()) / rect.width() * 2.0 - 1.0,
            1.0 - (sp.y - rect.top()) / rect.height() * 2.0,
        );
        let unproject = |z: f32| {
            let clip = inv * Vec4::new(ndc.x, ndc.y, z, 1.0);
            clip.truncate() / clip.w
        };
        let near = unproject(0.0);
        let far = unproject(1.0);
        (near, (far - near).normalize_or_zero())
    }
}
