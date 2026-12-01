//! namigator's world-coordinate math, replicated exactly so the collision geometry lands in the
//! same **server** frame the rest of the server uses (X = north, Y = west, Z = up).
//!
//! namigator reads model/terrain vertices raw and places them with these transforms; the only
//! axis swap to Recast's `(-Y, Z, -X)` happens later, at navmesh generation (M3), never here.
//!
//! upstream(dep): `utility/MathHelper.cpp` (`ADTToWorldNorthwestCorner`, `ToRadians`),
//! `utility/Matrix.cpp` (`CreateRotation*`), `parser/Adt/Chunks/MCNK.cpp` (terrain offset),
//! `parser/Wmo/WmoPlacement.hpp` + `parser/Doodad/DoodadPlacement.hpp` (`GetTransformMatrix`).

use glam::{Mat4, Vec3};

use crate::ADT_SIZE;

/// `32 * AdtSize` — the world-frame midpoint used to flip placement coordinates.
/// upstream(dep): `mid` in `WmoPlacement::GetTransformMatrix` / `DoodadPlacement::GetTransformMatrix`.
pub const MID: f32 = 32.0 * ADT_SIZE;

/// One terrain quad — the MCVT grid spacing, `AdtSize / 128` ≈ 4.1667 yd.
/// upstream(dep): `quadSize` in `MCNK.cpp`.
pub const QUAD: f32 = ADT_SIZE / 128.0;

/// The unique-id sentinel marking a global WMO (its placement skips the `mid -` coordinate flip).
/// upstream(dep): `UniqueId == 0xFFFFFFFF` in `WmoPlacement::GetTransformMatrix`.
pub const GLOBAL_WMO_UNIQUE_ID: u32 = 0xFFFF_FFFF;

/// Degrees → radians (namigator's `ToRadians`; its truncated `PI` differs from `f32::to_radians`
/// only sub-ulp, well below nav geometry's precision).
/// upstream(dep): `MathHelper::ToRadians`.
#[must_use]
pub fn to_radians(degrees: f32) -> f32 {
    degrees.to_radians()
}

/// The world-space transform for a WMO placement (MODF): translation flip + `Rx·Ry·Rz`.
///
/// `position`/`orientation` are the MODF `BasePosition` / `Orientation` (`[X, Y, Z]`; orientation in
/// degrees). Euler remap `rotX←Z, rotY←X, rotZ←Y+180`; translation `(mid−Z, mid−X, Y)`, or
/// `(Z, X, Y)` unflipped for a global WMO (`unique_id == 0xFFFFFFFF`). Column-vector `M·v`.
///
/// upstream(dep): `WmoPlacement::GetTransformMatrix`.
#[must_use]
pub fn wmo_transform(position: [f32; 3], orientation: [f32; 3], unique_id: u32) -> Mat4 {
    let rot_x = to_radians(orientation[2]);
    let rot_y = to_radians(orientation[0]);
    let rot_z = to_radians(orientation[1] + 180.0);
    let translation = if unique_id == GLOBAL_WMO_UNIQUE_ID {
        Vec3::new(position[2], position[0], position[1])
    } else {
        Vec3::new(MID - position[2], MID - position[0], position[1])
    };
    Mat4::from_translation(translation)
        * Mat4::from_rotation_x(rot_x)
        * Mat4::from_rotation_y(rot_y)
        * Mat4::from_rotation_z(rot_z)
}

/// The world-space transform for an M2 doodad placement (MDDF): translation flip + scale +
/// `Rz·Ry·Rx` (the reverse rotation order of a WMO).
///
/// `scale` is the raw MDDF `Scale` (1024 = 1.0). Same Euler/translation remap as [`wmo_transform`],
/// always flipped (doodads have no global branch).
///
/// upstream(dep): `DoodadPlacement::GetTransformMatrix`.
#[must_use]
pub fn doodad_transform(position: [f32; 3], orientation: [f32; 3], scale: u16) -> Mat4 {
    let rot_x = to_radians(orientation[2]);
    let rot_y = to_radians(orientation[0]);
    let rot_z = to_radians(orientation[1] + 180.0);
    let factor = f32::from(scale) / 1024.0;
    let translation = Vec3::new(MID - position[2], MID - position[0], position[1]);
    Mat4::from_translation(translation)
        * Mat4::from_scale(Vec3::splat(factor))
        * Mat4::from_rotation_z(rot_z)
        * Mat4::from_rotation_y(rot_y)
        * Mat4::from_rotation_x(rot_x)
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::{MID, doodad_transform, wmo_transform};

    #[test]
    fn identity_placement_flips_around_mid() {
        // Zero orientation, unit doodad at the origin: the translation flip maps (0,0,0) to
        // (mid, mid, 0) in the server frame.
        let m = doodad_transform([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 1024);
        let p = m.transform_point3(Vec3::ZERO);
        assert!((p.x - MID).abs() < 1e-2, "x = {}", p.x);
        assert!((p.y - MID).abs() < 1e-2, "y = {}", p.y);
        assert!(p.z.abs() < 1e-2, "z = {}", p.z);
    }

    #[test]
    fn global_wmo_skips_the_mid_flip() {
        let m = wmo_transform(
            [10.0, 20.0, 30.0],
            [0.0, 0.0, 0.0],
            super::GLOBAL_WMO_UNIQUE_ID,
        );
        let p = m.transform_point3(Vec3::ZERO);
        // Global translation is (pos.Z, pos.X, pos.Y) = (30, 10, 20).
        assert!(
            (p - Vec3::new(30.0, 10.0, 20.0)).length() < 1e-2,
            "p = {p:?}"
        );
    }
}
