//! Server-side cinematic camera follow: the fly-by paths extracted from the client's camera models,
//! and the per-player state that walks a remote-sight object along one while a cinematic plays.
//!
//! When the client is told to play a cinematic (`SMSG_TRIGGER_CINEMATIC`) it renders the movie from
//! its own data — the server contributes nothing to what is on screen. What the server *does*
//! contribute is where the player is looking from: it summons an invisible marker at the camera
//! path's first keyframe, binds the player's camera to it (`PLAYER_FARSIGHT`), and moves it along
//! the path every 200 ms, so the client streams in the world around the flying camera instead of the
//! world around the player's body. On `CMSG_COMPLETE_CINEMATIC` the view is released and the marker
//! removed.
//!
//! The path itself is not in the DBCs. `CinematicCamera.dbc` gives a camera's world origin and
//! origin facing plus the *name* of a client model (`Cameras\FlyByHuman.mdx`); the timestamped
//! spline lives inside that model. `extractor cameras` writes the ten models the vanilla client
//! ships to `<data_dir>/cameras/*.m2`, and [`load_m2_cameras`] parses them at startup into the store
//! this module hands to the map tasks.
//!
//! upstream: classic/src/game/Cinematics/{M2Stores,M2Structure,CinematicMgr}.{h,cpp}

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

// The map task's clock: every other timer in this crate is a `tokio::time::Instant`, and mixing the
// two would not compile at the call sites in `world.rs`.
use tokio::time::Instant;

use dbc::{Dbc, DbcTable};
use shared::ObjectGuid;

use crate::maps::is_valid_map_coord;

/// How far ahead of the current playback time the remote-sight object is placed, in milliseconds.
/// The object leads the camera so the client has the geometry before the camera arrives; the lead is
/// scaled by the cosine of the camera's heading, which turns it into a *lag* for a path whose camera
/// points backwards (the human intro).
///
/// upstream: classic/src/game/Cinematics/CinematicMgr.h `CINEMATIC_LOOKAHEAD` (`2 * IN_MILLISECONDS`)
const CINEMATIC_LOOKAHEAD_MS: f32 = 2000.0;

/// How often the remote-sight object is re-placed while a cinematic plays.
///
/// upstream: classic/src/game/Cinematics/CinematicMgr.h `CINEMATIC_UPDATEDIFF` (200)
pub const CINEMATIC_UPDATE_INTERVAL: Duration = Duration::from_millis(200);

/// Grace period after the last keyframe before an un-acknowledged cinematic is force-ended: a client
/// that never sends `CMSG_COMPLETE_CINEMATIC` (disconnect, alt-F4) must not strand its marker.
///
/// upstream: `CinematicMgr::UpdateCinematicLocation`'s `m_cinematicLength + 10 * IN_MILLISECONDS`
const CINEMATIC_END_GRACE_MS: u32 = 10_000;

/// The speed the remote-sight object is moved at, in yards/second. Effectively instant: the leg
/// between two 200 ms samples is covered long before the next sample is due, so the client's spline
/// interpolation never lags the path.
///
/// upstream: `CinematicMgr::UpdateCinematicLocation`'s `MonsterMoveWithSpeed(…, 500.0f, …)`
pub const CINEMATIC_OBJECT_SPEED: f32 = 500.0;

/// One keyframe of a camera path: a world position plus the facing towards the camera's target at
/// that moment. upstream: `FlyByCamera` / `CamLocation` (M2Stores.h)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlyByCamera {
    /// Milliseconds from the start of the cinematic.
    pub time_stamp: u32,
    /// World X.
    pub x: f32,
    /// World Y.
    pub y: f32,
    /// World Z.
    pub z: f32,
    /// Radians the camera faces at this keyframe — the bearing from the camera position to the
    /// interpolated target position. `0.0` when the model carries no target track.
    pub orientation: f32,
}

/// Every cinematic camera path the server could load, keyed by `CinematicCamera.dbc` id.
///
/// upstream: `sFlyByCameraStore` (`std::unordered_map<uint32, FlyByCameraCollection>`)
#[derive(Debug, Default)]
pub struct FlyByCameraStore {
    paths: HashMap<u32, Vec<FlyByCamera>>,
}

impl FlyByCameraStore {
    /// The keyframes of one camera path, or `None` when that camera has no extracted model.
    /// upstream: `sFlyByCameraStore.find(cameraId)`
    #[must_use]
    pub fn path(&self, camera: u32) -> Option<&[FlyByCamera]> {
        self.paths.get(&camera).map(Vec::as_slice)
    }

    /// Records one camera's keyframes, replacing any already held for that camera.
    /// upstream: `sFlyByCameraStore[dbcentry->ID] = cameras`
    pub fn insert(&mut self, camera: u32, path: Vec<FlyByCamera>) {
        self.paths.insert(camera, path);
    }

    /// How many camera paths were loaded. upstream: `sFlyByCameraStore.size()`
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    /// Whether no camera path was loaded at all — the shape of a data root extracted before
    /// `extractor cameras` existed, in which case no cinematic gets a server-side follow.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

// ---------------------------------------------------------------------------------------------
// M2 camera model parsing
// ---------------------------------------------------------------------------------------------

/// The classic M2 model magic.
const M2_MAGIC: &[u8; 4] = b"MD20";
/// Header offset of `nCameras` (`ofsCameras` follows it). The 1.12 `M2Header` is a flat run of
/// `u32` pairs with the two `AABox`+radius blocks at 180..236; `nBoundingTriangles` at 0xEC is the
/// same anchor `nav-geom`'s collision reader uses, and the camera pair sits 56 bytes past it.
/// upstream: classic/src/game/Cinematics/M2Structure.h `M2Header`
const M2_HEADER_CAMERAS: usize = 292;

/// Byte offsets inside an `M2Camera`, which is `#pragma pack(1)`: `type`/`fov`/`far_clip`/
/// `near_clip` (16), then a 28-byte `M2Track` for the camera positions, a 12-byte position base, a
/// second 28-byte `M2Track` for the target positions, and a 12-byte target base.
/// upstream: classic/src/game/Cinematics/M2Structure.h `M2Camera` / `M2Track` / `M2Array`
mod camera_offsets {
    /// `positions.timestamps` (`M2Array`: count then offset).
    pub const POSITION_TIMESTAMPS: usize = 28;
    /// `positions.values` (`M2Array`).
    pub const POSITION_VALUES: usize = 36;
    /// `position_base` (`C3Vector`).
    pub const POSITION_BASE: usize = 44;
    /// `target_positions.timestamps` (`M2Array`).
    pub const TARGET_TIMESTAMPS: usize = 68;
    /// `target_positions.values` (`M2Array`).
    pub const TARGET_VALUES: usize = 76;
    /// `target_position_base` (`C3Vector`).
    pub const TARGET_BASE: usize = 84;
}

/// Bytes of one `M2SplineKey<C3Vector>` — three `C3Vector`s (`p0` the value, `p1`/`p2` the Hermite
/// tangents, which the camera reader ignores). upstream: `M2SplineKey<G3D::Vector3>`
const SPLINE_KEY_STRIDE: usize = 36;

/// Reads a little-endian `u32` at `offset`.
fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset.checked_add(4)?)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

/// Reads a little-endian `f32` at `offset`.
fn read_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    read_u32(bytes, offset).map(f32::from_bits)
}

/// Reads a `C3Vector` (three consecutive `f32`s) at `offset`.
fn read_vec3(bytes: &[u8], offset: usize) -> Option<(f32, f32, f32)> {
    Some((
        read_f32(bytes, offset)?,
        read_f32(bytes, offset.checked_add(4)?)?,
        read_f32(bytes, offset.checked_add(8)?)?,
    ))
}

/// Reads an `M2Array` (`{ u32 number; u32 offset_elements; }`) at `offset`.
fn read_m2_array(bytes: &[u8], offset: usize) -> Option<(u32, u32)> {
    Some((
        read_u32(bytes, offset)?,
        read_u32(bytes, offset.checked_add(4)?)?,
    ))
}

/// Turns one spline value (model-local, relative to the track's base vector) into a world position,
/// using the camera's `CinematicCamera.dbc` origin and origin facing.
///
/// The model's spline is authored around a local origin; the DBC row says where in the world that
/// origin sits and which way it faces, so the local offset is rotated into world space and added.
///
/// upstream: classic/src/game/Cinematics/M2Stores.cpp `TranslateLocation`
fn translate_location(
    origin: (f32, f32, f32, f32),
    base: (f32, f32, f32),
    spline: (f32, f32, f32),
) -> (f32, f32, f32) {
    let (ox, oy, oz, facing) = origin;
    let x = base.0 + spline.0;
    let y = base.1 + spline.1;
    let z = base.2 + spline.2;
    let distance = x.mul_add(x, y * y).sqrt();
    // `atan2(x, y)`, arguments in that order — the reference measures the bearing off the +Y axis
    // here and pairs it with `sin`/`cos` swapped below, which is what keeps the extracted path in
    // the client's own frame.
    let mut angle = x.atan2(y) - facing;
    if angle < 0.0 {
        angle += 2.0 * std::f32::consts::PI;
    }
    (
        distance.mul_add(angle.sin(), ox),
        distance.mul_add(angle.cos(), oy),
        oz + z,
    )
}

/// Decodes the keyframes of the first (and in every 1.12 camera model, only) camera in an `.m2`.
///
/// Returns `None` when the file is not a classic camera model or its arrays reach past its end —
/// the same "damaged file" outcome the reference logs and skips.
///
/// upstream: classic/src/game/Cinematics/M2Stores.cpp `readCamera`
fn read_camera(bytes: &[u8], origin: (f32, f32, f32, f32)) -> Option<Vec<FlyByCamera>> {
    if bytes.get(0..4) != Some(M2_MAGIC.as_slice()) {
        return None;
    }
    let camera_count = read_u32(bytes, M2_HEADER_CAMERAS)?;
    let camera_offset = read_u32(bytes, M2_HEADER_CAMERAS.checked_add(4)?)? as usize;
    // "Number of cameras not used. Multiple cameras never used" — the reference reads the first
    // camera and ignores `nCameras` beyond needing one to exist.
    if camera_count == 0 {
        return None;
    }

    // The target track first: each camera keyframe's facing is the bearing to the interpolated
    // target position at the same moment, so the targets must be resolved before the positions.
    let target_base = read_vec3(
        bytes,
        camera_offset.checked_add(camera_offsets::TARGET_BASE)?,
    )?;
    let targets = read_track(
        bytes,
        camera_offset.checked_add(camera_offsets::TARGET_TIMESTAMPS)?,
        camera_offset.checked_add(camera_offsets::TARGET_VALUES)?,
        origin,
        target_base,
    )?;

    let position_base = read_vec3(
        bytes,
        camera_offset.checked_add(camera_offsets::POSITION_BASE)?,
    )?;
    let mut cameras = read_track(
        bytes,
        camera_offset.checked_add(camera_offsets::POSITION_TIMESTAMPS)?,
        camera_offset.checked_add(camera_offsets::POSITION_VALUES)?,
        origin,
        position_base,
    )?;

    // Aim each camera keyframe at where the target is at that same timestamp. The two tracks are
    // sampled independently, so the target position is interpolated between its bracketing pair.
    for camera in &mut cameras {
        let Some(aim) = target_at(&targets, camera.time_stamp) else {
            continue;
        };
        let angle = (aim.1 - camera.y).atan2(aim.0 - camera.x);
        camera.orientation = if angle < 0.0 {
            angle + 2.0 * std::f32::consts::PI
        } else {
            angle
        };
    }
    Some(cameras)
}

/// Reads one `M2Track`'s timestamps and `M2SplineKey<C3Vector>` values into world-space keyframes.
///
/// Both arrays are bounds-checked against the file **before** anything is allocated: the keyframe
/// count comes straight out of the file, so reserving from it would let a corrupt (or hostile)
/// model ask for a multi-gigabyte `Vec` before the first read failed. The reference reaches the
/// same "damaged file, skip it" outcome from its in-loop `currPos + sizeof(key) > buffSize` check,
/// which allocates nothing up front either.
///
/// upstream: the two identical extraction loops in `readCamera`
fn read_track(
    bytes: &[u8],
    timestamps_array: usize,
    values_array: usize,
    origin: (f32, f32, f32, f32),
    base: (f32, f32, f32),
) -> Option<Vec<FlyByCamera>> {
    let (count, timestamps_at) = read_m2_array(bytes, timestamps_array)?;
    let (_, values_at) = read_m2_array(bytes, values_array)?;
    let (count, timestamps_at, values_at) =
        (count as usize, timestamps_at as usize, values_at as usize);
    let timestamps_end = timestamps_at.checked_add(count.checked_mul(4)?)?;
    let values_end = values_at.checked_add(count.checked_mul(SPLINE_KEY_STRIDE)?)?;
    if timestamps_end > bytes.len() || values_end > bytes.len() {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let time_stamp = read_u32(bytes, timestamps_at.checked_add(i.checked_mul(4)?)?)?;
        let spline = read_vec3(
            bytes,
            values_at.checked_add(i.checked_mul(SPLINE_KEY_STRIDE)?)?,
        )?;
        let (x, y, z) = translate_location(origin, base, spline);
        out.push(FlyByCamera {
            time_stamp,
            x,
            y,
            z,
            orientation: 0.0,
        });
    }
    Some(out)
}

/// Where the camera's target sits at `at` milliseconds, interpolated between the bracketing target
/// keyframes. `None` when the model carries no target track (the facing then stays `0.0`).
///
/// upstream: the `if (targetcam.size() > 0)` block of `readCamera`
fn target_at(targets: &[FlyByCamera], at: u32) -> Option<(f32, f32)> {
    let (mut last, mut next) = (*targets.first()?, *targets.first()?);
    for &target in targets {
        next = target;
        if target.time_stamp > at {
            break;
        }
        last = target;
    }
    if last.time_stamp == at {
        return Some((last.x, last.y));
    }
    // A zero span leaves the ratio non-finite, exactly as the reference's float division does; the
    // caller's `atan2` then yields a NaN facing, which is what upstream stores too.
    #[expect(
        clippy::cast_precision_loss,
        reason = "the reference interpolates these millisecond timestamps in `float` too, and a \
                  cinematic's are under 2^17"
    )]
    let (span, into) = (
        next.time_stamp.saturating_sub(last.time_stamp) as f32,
        at.saturating_sub(last.time_stamp) as f32,
    );
    let ratio = into / span;
    Some((
        (next.x - last.x).mul_add(ratio, last.x),
        (next.y - last.y).mul_add(ratio, last.y),
    ))
}

/// The `<data_dir>/cameras` file name a `CinematicCamera.dbc` `Model` value resolves to.
///
/// The DBC stores the authoring path (`Cameras\FlyByHuman.mdx`); the client ships `.m2`, and
/// `extractor cameras` flattens the models into one directory the way `dbc/` and `maps/` are
/// flattened. upstream: the `\` → `/` and `.mdx` → `.m2` rewrites in `LoadM2Cameras`.
fn camera_model_file(model: &str) -> String {
    let basename = model.rsplit(['\\', '/']).next().unwrap_or(model);
    match basename.rfind(".mdx") {
        Some(at) => {
            let mut name = String::with_capacity(basename.len().saturating_sub(1));
            name.push_str(basename.get(..at).unwrap_or_default());
            name.push_str(".m2");
            name.push_str(basename.get(at + ".mdx".len()..).unwrap_or_default());
            name
        }
        None => basename.to_owned(),
    }
}

/// Loads every cinematic camera path named by `CinematicCamera.dbc` from `<data_dir>/cameras`.
///
/// Best-effort per camera, as upstream is: a model that is absent, too small, not `MD20`, or whose
/// arrays reach past its end is logged and skipped, and the rest still load. A data root with no
/// `cameras/` directory yields an empty store — every cinematic then plays client-side with no
/// server follow, which is precisely what this port did before the pass existed.
///
/// upstream: classic/src/game/Cinematics/M2Stores.cpp `LoadM2Cameras`
#[must_use]
pub fn load_m2_cameras(data_dir: &Path, dbc: &Dbc) -> FlyByCameraStore {
    let dir = data_dir.join("cameras");
    let mut store = FlyByCameraStore::default();
    for row in dbc.cinematic_cameras.rows() {
        let path = dir.join(camera_model_file(&row.model));
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(
                    camera = row.id.id,
                    file = %path.display(),
                    ?err,
                    "cinematic camera model missing; that cinematic gets no server-side follow"
                );
                continue;
            }
        };
        let origin = (row.location_x, row.location_y, row.location_z, row.rotation);
        if let Some(keyframes) = read_camera(&bytes, origin) {
            store.insert(row.id.id, keyframes);
        } else {
            tracing::error!(
                camera = row.id.id,
                file = %path.display(),
                "camera model is damaged: not an MD20 camera, or its arrays reach past the file end"
            );
        }
    }
    tracing::info!(paths = store.len(), dir = %dir.display(), "loaded cinematic camera paths");
    store
}

// ---------------------------------------------------------------------------------------------
// Per-player cinematic state
// ---------------------------------------------------------------------------------------------

/// One player's in-flight cinematic: which camera path is playing, how far into it playback is, and
/// the remote-sight object being walked along it.
///
/// Created when the server sends `SMSG_TRIGGER_CINEMATIC` and dropped when the client acknowledges
/// the end (or the grace period expires). `object` is `None` between the trigger and the client's
/// `CMSG_NEXT_CINEMATIC_CAMERA` — the reference's "just created and waiting `BeginCinematic`" state.
///
/// upstream: classic/src/game/Cinematics/CinematicMgr.h `CinematicMgr`
#[derive(Debug)]
pub struct CinematicMgr {
    /// When playback started. The reference accumulates `m_cinematicDiff` from each world update's
    /// `diff` and zeroes it in `BeginCinematic`; reading the elapsed time off the start instant is
    /// the same quantity without the accumulation drift.
    /// upstream: `m_cinematicDiff` (and the `m_cinematicDiff = 0` in `BeginCinematic`)
    pub started: Instant,
    /// When the position was last recomputed; the follow re-places the object no more often than
    /// [`CINEMATIC_UPDATE_INTERVAL`]. upstream: `m_lastCinematicCheck`
    pub last_check: Instant,
    /// `CinematicCamera.dbc` id of the path being played, or `0` for a sequence whose row names no
    /// camera — which the reference treats as "nothing to follow" and tears down on its first
    /// update. upstream: `m_activeCinematicCameraId`
    pub camera: u32,
    /// Timestamp of the path's final keyframe. upstream: `m_cinematicLength`
    pub length_ms: u32,
    /// The summoned marker the player's camera is bound to, once the client has begun playback.
    /// `None` between the trigger and `CMSG_NEXT_CINEMATIC_CAMERA` — the reference's "just created
    /// and waiting `BeginCinematic`" state. upstream: `m_CinematicObject`
    pub object: Option<ObjectGuid>,
}

impl CinematicMgr {
    /// A cinematic that has been triggered but not yet begun by the client.
    /// upstream: `CinematicMgr::CinematicMgr` + `SetActiveCinematicCamera`
    #[must_use]
    pub fn new(camera: u32, now: Instant) -> Self {
        Self {
            started: now,
            last_check: now,
            camera,
            length_ms: 0,
            object: None,
        }
    }

    /// Milliseconds of playback elapsed at `now`. upstream: `m_cinematicDiff`
    #[must_use]
    pub fn diff_ms(&self, now: Instant) -> u32 {
        u32::try_from(now.saturating_duration_since(self.started).as_millis()).unwrap_or(u32::MAX)
    }

    /// Whether the follow is due another sample. upstream: `Player::Update`'s
    /// `getMSTimeDiff(m_lastCinematicCheck, getMSTime()) > CINEMATIC_UPDATEDIFF`
    #[must_use]
    pub fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_check) > CINEMATIC_UPDATE_INTERVAL
    }

    /// Whether playback has run past the final keyframe plus the grace period without the client
    /// ever acknowledging the end, so the follow must be torn down anyway.
    ///
    /// upstream: `UpdateCinematicLocation`'s `m_cinematicDiff > m_cinematicLength + 10 * IN_MILLISECONDS`
    #[must_use]
    pub fn overran(&self, now: Instant) -> bool {
        self.diff_ms(now) > self.length_ms.saturating_add(CINEMATIC_END_GRACE_MS)
    }
}

/// Where the remote-sight object belongs at `diff_ms` into `path`.
///
/// Two passes, as the reference does them. The first finds the keyframe pair bracketing the current
/// playback time and takes the camera's heading from it; the second re-brackets against a time
/// shifted by [`CINEMATIC_LOOKAHEAD_MS`] scaled by the cosine of that heading, so a path whose
/// camera looks forwards leads and one whose camera looks backwards (the human intro) trails. The
/// bracketing pair of the shifted time is then linearly interpolated.
///
/// `None` when the path is empty or the interpolation does not land on a position the map can hold
/// — a zero-span keyframe pair divides by zero and yields a NaN, which is discarded here exactly as
/// the reference's `IsValidMapCoord` guard discards it.
///
/// upstream: classic/src/game/Cinematics/CinematicMgr.cpp `CinematicMgr::UpdateCinematicLocation`
#[must_use]
pub fn cinematic_position(path: &[FlyByCamera], diff_ms: u32) -> Option<(f32, f32, f32)> {
    let zero = FlyByCamera {
        time_stamp: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
    };
    // Pass 1 — direction of travel at the current playback time. `last`/`next` start at the origin
    // sentinel the reference's default-constructed `Position`s carry, and stay there when the very
    // first keyframe is already past `diff_ms`.
    let (mut last, mut next) = (zero, zero);
    for &cam in path {
        if cam.time_stamp > diff_ms {
            next = cam;
            break;
        }
        last = cam;
    }
    let mut angle = (next.y - last.y).atan2(next.x - last.x);
    if angle < 0.0 {
        angle += 2.0 * std::f32::consts::PI;
    }
    angle -= last.orientation;
    if angle < 0.0 {
        angle += 2.0 * std::f32::consts::PI;
    }

    // Pass 2 — the look-ahead (or look-behind) time, clamped to the path's own span.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "playback time is milliseconds of a <2-minute cinematic; the i64 window is ample"
    )]
    let mut work_diff = i64::from(diff_ms) + (CINEMATIC_LOOKAHEAD_MS * angle.cos()) as i64;
    if let Some(end) = path.last()
        && work_diff > i64::from(end.time_stamp)
    {
        work_diff = i64::from(end.time_stamp);
    }
    // "Never try to go back in time before the start of cinematic!"
    if work_diff < 0 {
        work_diff = i64::from(diff_ms);
    }
    for &cam in path {
        if i64::from(cam.time_stamp) >= work_diff {
            next = cam;
            break;
        }
        last = cam;
    }
    if work_diff > i64::from(next.time_stamp) {
        work_diff = i64::from(next.time_stamp);
    }

    // Interpolate. Both subtractions saturate: the reference leaves `last` carrying pass 1's
    // keyframe when pass 2 breaks on its very first entry, which can put `last` *after* `work_diff`
    // and wrap its `uint32` arithmetic into a nonsense offset. Saturating pins that case to the
    // `last` keyframe itself instead of a wrapped one — the only divergence in this function, and it
    // replaces a value the reference's own coordinate guard rejects anyway.
    #[expect(
        clippy::cast_precision_loss,
        reason = "the reference interpolates these millisecond timestamps in `float` too, and a \
                  cinematic's are under 2^17"
    )]
    let span = next.time_stamp.saturating_sub(last.time_stamp) as f32;
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "`work_diff` is clamped to >= 0 above and to a u32 keyframe timestamp, and the \
                  reference interpolates in `float` too"
    )]
    let into = (work_diff.max(0) as u32).saturating_sub(last.time_stamp) as f32;
    let ratio = into / span;
    let position = (
        (next.x - last.x).mul_add(ratio, last.x),
        (next.y - last.y).mul_add(ratio, last.y),
        (next.z - last.z).mul_add(ratio, last.z),
    );
    is_valid_map_coord(position.0, position.1, position.2).then_some(position)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(time_stamp: u32, x: f32, y: f32, z: f32) -> FlyByCamera {
        FlyByCamera {
            time_stamp,
            x,
            y,
            z,
            orientation: 0.0,
        }
    }

    #[test]
    fn a_dbc_model_name_resolves_to_the_extracted_file() {
        assert_eq!(
            camera_model_file(r"Cameras\FlyByHuman.mdx"),
            "FlyByHuman.m2"
        );
        assert_eq!(camera_model_file("Cameras/FlybyOrc.mdx"), "FlybyOrc.m2");
        assert_eq!(camera_model_file(r"Cameras\Scry_cam.m2"), "Scry_cam.m2");
    }

    #[test]
    fn an_unrotated_camera_origin_offsets_the_spline_into_world_space() {
        // Facing 0 with a spline offset purely along +Y: `atan2(0, d)` is 0, so the point lands
        // `d` yards along the origin's +Y and the Z simply adds.
        let world =
            translate_location((100.0, 200.0, 50.0, 0.0), (0.0, 0.0, 0.0), (0.0, 10.0, 3.0));

        assert!((world.0 - 100.0).abs() < 0.001, "x unchanged: {world:?}");
        assert!((world.1 - 210.0).abs() < 0.001, "y advanced: {world:?}");
        assert!((world.2 - 53.0).abs() < 0.001, "z added: {world:?}");
    }

    #[test]
    fn the_origin_facing_rotates_the_spline_offset() {
        // The same +Y offset, with the origin facing a quarter turn, lands along **-X**: the
        // reference measures the local bearing as `atan2(x, y)` (off +Y, not off +X), subtracts the
        // origin facing, and then pairs `sin` with world X and `cos` with world Y. A +90° facing
        // therefore takes the bearing to -90°, whose sine is -1. Pinning the sign is the point of
        // this test — getting it backwards would mirror every extracted camera path through the
        // origin.
        let world = translate_location(
            (0.0, 0.0, 0.0, std::f32::consts::FRAC_PI_2),
            (0.0, 0.0, 0.0),
            (0.0, 10.0, 0.0),
        );

        assert!((world.0 + 10.0).abs() < 0.001, "rotated onto -X: {world:?}");
        assert!(world.1.abs() < 0.001, "off +Y: {world:?}");
    }

    #[test]
    fn playback_interpolates_between_the_bracketing_keyframes() {
        // A straight 100-yard run over 10 s, with the camera facing across the path so the
        // look-ahead cosine is ~0 and the sample lands on the playback time itself.
        let mut path = vec![frame(0, 0.0, 0.0, 10.0), frame(10_000, 100.0, 0.0, 10.0)];
        for cam in &mut path {
            cam.orientation = std::f32::consts::FRAC_PI_2;
        }

        let position = cinematic_position(&path, 5_000).expect("a valid mid-path position");

        assert!(
            (position.0 - 50.0).abs() < 1.0,
            "halfway along the leg: {position:?}"
        );
        assert!((position.2 - 10.0).abs() < 0.001, "z held: {position:?}");
    }

    #[test]
    fn a_forward_facing_path_is_sampled_ahead_of_playback() {
        // Orientation 0 = the camera looks along +X, the direction of travel, so `cos` is 1 and the
        // sample leads playback by the full two-second look-ahead.
        let path = vec![frame(0, 0.0, 0.0, 0.0), frame(10_000, 100.0, 0.0, 0.0)];

        let position = cinematic_position(&path, 4_000).expect("a valid position");

        assert!(
            position.0 > 55.0 && position.0 < 65.0,
            "sampled ~2 s (20 yards) ahead of the 40-yard playback point: {position:?}"
        );
    }

    #[test]
    fn playback_never_samples_past_the_final_keyframe() {
        let path = vec![frame(0, 0.0, 0.0, 0.0), frame(10_000, 100.0, 0.0, 0.0)];

        let position = cinematic_position(&path, 9_500).expect("a valid position");

        assert!(
            position.0 <= 100.001,
            "clamped to the last keyframe: {position:?}"
        );
    }

    #[test]
    fn an_empty_path_has_no_position() {
        assert_eq!(cinematic_position(&[], 0), None);
    }

    /// `Scry_cam.m2` really does ship a single position keyframe. There is no pair to bracket, so
    /// both scans leave `last` at the reference's default-constructed origin sentinel and take
    /// `next` as the sole keyframe; the look-ahead is then clamped to that keyframe's timestamp,
    /// which makes the interpolation ratio exactly 1 and parks the object *on* the keyframe.
    ///
    /// The reference does the identical thing — this pins that the degenerate path is handled the
    /// same way rather than dividing by a zero span.
    #[test]
    fn a_single_keyframe_path_parks_the_object_on_that_keyframe() {
        let path = vec![frame(33, 10.0, 20.0, 30.0)];

        let position = cinematic_position(&path, 0).expect("a valid position");

        assert!(
            (position.0 - 10.0).abs() < 0.001
                && (position.1 - 20.0).abs() < 0.001
                && (position.2 - 30.0).abs() < 0.001,
            "parked on the sole keyframe: {position:?}"
        );
    }

    #[test]
    fn an_overrun_cinematic_is_flagged_for_teardown() {
        let now = Instant::now();
        let mut mgr = CinematicMgr::new(1, now);
        mgr.length_ms = 5_000;

        assert!(
            !mgr.overran(now + Duration::from_secs(5)),
            "still inside the run"
        );
        assert!(
            !mgr.overran(now + Duration::from_secs(14)),
            "still inside the 10 s grace"
        );
        assert!(
            mgr.overran(now + Duration::from_millis(15_001)),
            "past the grace period"
        );
    }

    #[test]
    fn the_follow_samples_no_faster_than_the_reference_cadence() {
        let now = Instant::now();
        let mgr = CinematicMgr::new(1, now);

        assert!(!mgr.due(now), "just sampled");
        assert!(!mgr.due(now + Duration::from_millis(200)), "exactly on it");
        assert!(mgr.due(now + Duration::from_millis(201)), "past it");
    }

    #[test]
    fn a_camera_model_that_is_not_md20_is_rejected() {
        assert_eq!(read_camera(b"MD21\0\0\0\0", (0.0, 0.0, 0.0, 0.0)), None);
        assert_eq!(read_camera(&[], (0.0, 0.0, 0.0, 0.0)), None);
    }

    #[test]
    fn a_truncated_camera_model_is_rejected_rather_than_panicking() {
        // Correct magic, but the header stops before `nCameras`.
        let mut bytes = vec![0_u8; 64];
        bytes.splice(0..4, M2_MAGIC.iter().copied());

        assert_eq!(read_camera(&bytes, (0.0, 0.0, 0.0, 0.0)), None);
    }

    /// Assembles a minimal but structurally real 1.12 camera model: an `MD20` header pointing at one
    /// `M2Camera`, whose position and target tracks each carry `frames` `M2SplineKey<C3Vector>`
    /// values. This is the layout `read_camera` navigates, built byte for byte from
    /// `M2Structure.h`, so the offsets are pinned by construction rather than by a checked-in blob
    /// of Blizzard client data.
    fn synthetic_camera_model(
        position_keys: &[(u32, (f32, f32, f32))],
        target_keys: &[(u32, (f32, f32, f32))],
        position_base: (f32, f32, f32),
        target_base: (f32, f32, f32),
    ) -> Vec<u8> {
        /// Where the single `M2Camera` is placed; anywhere past the 304-byte header works.
        const CAMERA_AT: usize = 320;
        /// Where the camera's array payloads start.
        const PAYLOAD_AT: usize = CAMERA_AT + 128;

        let write_int = |bytes: &mut Vec<u8>, at: usize, value: u32| {
            bytes.splice(at..at + 4, value.to_le_bytes());
        };
        let write_float = |bytes: &mut Vec<u8>, at: usize, value: f32| {
            bytes.splice(at..at + 4, value.to_le_bytes());
        };
        // Offsets and counts inside a hand-built fixture of a few hundred bytes.
        let as_u32 = |value: usize| u32::try_from(value).expect("the fixture is tiny");

        // Payload layout: position timestamps, position values, target timestamps, target values.
        let pos_ts_at = PAYLOAD_AT;
        let pos_val_at = pos_ts_at + position_keys.len() * 4;
        let targ_ts_at = pos_val_at + position_keys.len() * SPLINE_KEY_STRIDE;
        let targ_val_at = targ_ts_at + target_keys.len() * 4;
        let total = targ_val_at + target_keys.len() * SPLINE_KEY_STRIDE;

        let mut bytes = vec![0_u8; total];
        bytes.splice(0..4, M2_MAGIC.iter().copied());
        write_int(&mut bytes, 4, 256); // Version
        write_int(&mut bytes, M2_HEADER_CAMERAS, 1); // nCameras
        write_int(&mut bytes, M2_HEADER_CAMERAS + 4, as_u32(CAMERA_AT)); // ofsCameras

        for (array_at, count, offset) in [
            (
                camera_offsets::POSITION_TIMESTAMPS,
                position_keys.len(),
                pos_ts_at,
            ),
            (
                camera_offsets::POSITION_VALUES,
                position_keys.len(),
                pos_val_at,
            ),
            (
                camera_offsets::TARGET_TIMESTAMPS,
                target_keys.len(),
                targ_ts_at,
            ),
            (
                camera_offsets::TARGET_VALUES,
                target_keys.len(),
                targ_val_at,
            ),
        ] {
            write_int(&mut bytes, CAMERA_AT + array_at, as_u32(count));
            write_int(&mut bytes, CAMERA_AT + array_at + 4, as_u32(offset));
        }
        for (base_at, base) in [
            (camera_offsets::POSITION_BASE, position_base),
            (camera_offsets::TARGET_BASE, target_base),
        ] {
            write_float(&mut bytes, CAMERA_AT + base_at, base.0);
            write_float(&mut bytes, CAMERA_AT + base_at + 4, base.1);
            write_float(&mut bytes, CAMERA_AT + base_at + 8, base.2);
        }
        for (track_keys, ts_at, val_at) in [
            (position_keys, pos_ts_at, pos_val_at),
            (target_keys, targ_ts_at, targ_val_at),
        ] {
            for (i, &(time_stamp, value)) in track_keys.iter().enumerate() {
                write_int(&mut bytes, ts_at + i * 4, time_stamp);
                let key = val_at + i * SPLINE_KEY_STRIDE;
                write_float(&mut bytes, key, value.0);
                write_float(&mut bytes, key + 4, value.1);
                write_float(&mut bytes, key + 8, value.2);
            }
        }
        bytes
    }

    #[test]
    fn a_camera_model_decodes_into_world_space_keyframes() {
        // Two camera keyframes running along +Y from an origin at (1000, 2000, 30) facing 0, with a
        // target track sitting further along the same axis so every keyframe looks forwards.
        let model = synthetic_camera_model(
            &[(0, (0.0, 0.0, 0.0)), (5_000, (0.0, 40.0, 5.0))],
            &[(0, (0.0, 0.0, 0.0)), (5_000, (0.0, 40.0, 0.0))],
            (0.0, 10.0, 0.0),
            (0.0, 60.0, 0.0),
        );

        let path = read_camera(&model, (1000.0, 2000.0, 30.0, 0.0)).expect("a decodable camera");

        assert_eq!(path.len(), 2, "one keyframe per timestamp");
        let first = path.first().expect("two keyframes");
        assert_eq!(first.time_stamp, 0);
        assert!(
            (first.y - 2010.0).abs() < 0.01,
            "origin + position base: {first:?}"
        );
        assert!(
            (first.z - 30.0).abs() < 0.01,
            "origin z + base z: {first:?}"
        );
        let second = path.get(1).expect("two keyframes");
        assert_eq!(second.time_stamp, 5_000);
        assert!(
            (second.y - 2050.0).abs() < 0.01,
            "advanced 40 yards along +Y: {second:?}"
        );
        assert!(
            (second.z - 35.0).abs() < 0.01,
            "the spline's z adds: {second:?}"
        );
        // Every keyframe faces the target, which is ahead along +Y — a quarter turn in world terms.
        for frame in &path {
            assert!(
                (frame.orientation - std::f32::consts::FRAC_PI_2).abs() < 0.01,
                "facing the target ahead: {frame:?}"
            );
        }
    }

    #[test]
    fn a_camera_model_whose_arrays_reach_past_the_file_end_is_rejected() {
        let mut model = synthetic_camera_model(
            &[(0, (0.0, 0.0, 0.0)), (5_000, (0.0, 40.0, 0.0))],
            &[(0, (0.0, 0.0, 0.0))],
            (0.0, 0.0, 0.0),
            (0.0, 0.0, 0.0),
        );
        // Claim ten more position keyframes than the file carries.
        model.splice(
            320 + camera_offsets::POSITION_TIMESTAMPS
                ..320 + camera_offsets::POSITION_TIMESTAMPS + 4,
            12_u32.to_le_bytes(),
        );

        assert_eq!(read_camera(&model, (0.0, 0.0, 0.0, 0.0)), None);
    }

    #[test]
    fn an_absurd_keyframe_count_is_rejected_without_reserving_for_it() {
        // A `u32::MAX` count is what a corrupt model would ask the loader to allocate for; the
        // bounds check has to reject it before any `Vec::with_capacity` sees it.
        let mut model = synthetic_camera_model(
            &[(0, (0.0, 0.0, 0.0))],
            &[(0, (0.0, 0.0, 0.0))],
            (0.0, 0.0, 0.0),
            (0.0, 0.0, 0.0),
        );
        model.splice(
            320 + camera_offsets::TARGET_TIMESTAMPS..320 + camera_offsets::TARGET_TIMESTAMPS + 4,
            u32::MAX.to_le_bytes(),
        );

        assert_eq!(read_camera(&model, (0.0, 0.0, 0.0, 0.0)), None);
    }

    /// The full pipeline against the real client models. Extract them with
    /// `cargo run -p extractor -- cameras --client <client> --out <dir>` and run with
    /// `MANGOS_DATA_DIR=<dir> cargo nextest run -p world-core --run-ignored all`.
    #[test]
    #[ignore = "requires extracted camera models + DBCs (set MANGOS_DATA_DIR)"]
    fn every_shipped_cinematic_camera_loads_a_well_formed_path() {
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dir = std::path::Path::new(&dir);
        let dbc = Dbc::load(dir.join("dbc")).expect("the core tables load");

        let store = load_m2_cameras(dir, &dbc);

        // 1.12.1 ships exactly ten cinematic cameras: eight race intros plus the Palantir of Azora
        // and the scrying camera used by the two `GAMEOBJECT_TYPE_CAMERA` objects.
        assert_eq!(
            dbc.cinematic_cameras.rows().len(),
            10,
            "CinematicCamera.dbc row count"
        );
        assert_eq!(store.len(), 10, "every row's model parsed");

        for row in dbc.cinematic_cameras.rows() {
            let path = store
                .path(row.id.id)
                .unwrap_or_else(|| panic!("camera {} has a path", row.id.id));
            assert!(!path.is_empty(), "camera {} has keyframes", row.id.id);
            let mut previous = 0;
            for frame in path {
                assert!(
                    frame.time_stamp >= previous,
                    "camera {} keyframes are ordered in time",
                    row.id.id
                );
                previous = frame.time_stamp;
                assert!(
                    is_valid_map_coord(frame.x, frame.y, frame.z),
                    "camera {} keyframe {frame:?} is a position a map can hold",
                    row.id.id
                );
            }
        }
    }

    /// Every race's intro sequence resolves to a camera whose path actually loaded — the reach of
    /// the follow, measured against the real tables. Same harness as
    /// [`every_shipped_cinematic_camera_loads_a_well_formed_path`].
    #[test]
    #[ignore = "requires extracted camera models + DBCs (set MANGOS_DATA_DIR)"]
    fn every_race_intro_sequence_reaches_a_loaded_camera_path() {
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dir = std::path::Path::new(&dir);
        let dbc = Dbc::load(dir.join("dbc")).expect("the core tables load");
        let store = load_m2_cameras(dir, &dbc);

        // The eight playable 1.12 races.
        for race in [1_u8, 2, 3, 4, 5, 6, 7, 8] {
            let sequence = dbc.race_cinematic(race);
            assert_ne!(sequence, 0, "race {race} has an intro cinematic");
            let camera = dbc
                .sequence_camera(sequence)
                .unwrap_or_else(|| panic!("sequence {sequence} exists"));
            assert!(
                store.path(camera).is_some_and(|path| !path.is_empty()),
                "race {race} sequence {sequence} camera {camera} has a loaded path"
            );
        }
    }
}
