//! The Ironforge mountain top.
//!
//! Ironforge is a city inside a mountain: its floors are the static models (the vmap), and the
//! `.map` terrain above them is the mountain's outside, 30 to 300 yards higher. Silvermoon's bots
//! kept ending up on that outside: a far bot's travel hop lands on the navmesh layer nearest the
//! interpolated height, which over the city is often the mountain surface, and once up there its
//! walks and chore spots are picked on the same surface, so it never came down (Dec 2: 109 of the
//! 121 characters in the city stood on the mountain, some since the first night). A player taking
//! one over came in up there, and the client crashed placing the character a few seconds later
//! (`.bot self` and the Manual/Auto toggle on Chino; Guile in Thunder Bluff was fine).
//!
//! Silvermoon: no upstream counterpart; upstream bots walk with the core's own movement, which keeps
//! them on the floor the vmap gives.

/// The city's footprint (map 0), kept inside the mountain's ring so the real outdoor slopes at its
/// edge (Coldmine at y -1265, the Ironforge Mountaineer at x -4552) stay out.
const MAP: u32 = 0;
const X_MIN: f32 = -5060.0;
const X_MAX: f32 = -4610.0;
const Y_MIN: f32 = -1200.0;
const Y_MAX: f32 = -820.0;

/// Above this, a point in the footprint is on the mountain, not a floor: every indoor creature
/// spawn and game object in the city sits at or under 528.3.
pub const ROOF_Z: f32 = 535.0;

/// The height a lower layer is looked for at, when a landing comes out on the mountain: the city's
/// main floor.
pub const FLOOR_HINT_Z: f32 = 505.0;

/// City floor points (the `game_tele` spot, the bank, the gryphon master, the inn, the auction house)
/// a bot on the mountain is put back down at, the nearest one.
const FLOOR_POINTS: [(f32, f32, f32); 5] = [
    (-4918.9, -940.4, 501.6),
    (-4886.5, -997.6, 504.0),
    (-4821.1, -1152.4, 502.3),
    (-4840.7, -857.1, 502.0),
    (-4958.0, -901.5, 505.2),
];

/// Whether `(x, y, z)` on `map` is on the Ironforge mountain top over the city.
#[must_use]
pub fn on_roof(map: u32, x: f32, y: f32, z: f32) -> bool {
    map == MAP && (X_MIN..=X_MAX).contains(&x) && (Y_MIN..=Y_MAX).contains(&y) && z > ROOF_Z
}

/// The city floor point nearest `(x, y)`.
#[must_use]
pub fn nearest_floor(x: f32, y: f32) -> (f32, f32, f32) {
    FLOOR_POINTS
        .iter()
        .copied()
        .min_by(|a, b| {
            let da = (a.0 - x).hypot(a.1 - y);
            let db = (b.0 - x).hypot(b.1 - y);
            da.total_cmp(&db)
        })
        .unwrap_or(FLOOR_POINTS[0])
}

/// Where a landing at `(x, y, z)` (already ground-snapped) goes instead when it is on the mountain:
/// `floor_under` — a walkable layer under the same spot, looked up by the caller near
/// [`FLOOR_HINT_Z`] — when there is one below the roof line, else the nearest city floor point.
/// `None` keeps the landing.
#[must_use]
pub fn off_roof(
    map: u32,
    x: f32,
    y: f32,
    z: f32,
    floor_under: Option<f32>,
) -> Option<(f32, f32, f32)> {
    if !on_roof(map, x, y, z) {
        return None;
    }
    Some(match floor_under.filter(|&f| f <= ROOF_Z) {
        Some(f) => (x, y, f),
        None => nearest_floor(x, y),
    })
}

#[cfg(test)]
mod tests {
    use super::{nearest_floor, off_roof, on_roof};

    #[test]
    fn the_mountain_over_the_city_is_the_roof_and_its_floors_are_not() {
        // Chino at 758 and the lowest lifted bot at 531.4 vs Stonefire Tavern's floor at 502 and
        // the Military Ward's upper floor at 524.8.
        assert!(on_roof(0, -4912.0, -925.0, 758.0));
        assert!(!on_roof(0, -4912.0, -925.0, 502.0));
        assert!(!on_roof(0, -4620.0, -910.0, 524.8));
        // The outdoor slopes at the edge, another map, and the rest of Dun Morogh are not.
        assert!(!on_roof(0, -4958.0, -1265.0, 717.0));
        assert!(!on_roof(0, -4552.0, -897.0, 629.0));
        assert!(!on_roof(1, -4912.0, -925.0, 758.0));
        assert!(!on_roof(0, -5600.0, -500.0, 600.0));
    }

    #[test]
    fn a_landing_on_the_roof_goes_to_the_floor_under_it_or_the_nearest_floor_point() {
        assert_eq!(
            off_roof(0, -4862.0, -866.0, 541.0, Some(502.0)),
            Some((-4862.0, -866.0, 502.0))
        );
        // Solid rock under it (or the only layer the roof itself): the nearest floor point, the inn.
        assert_eq!(
            off_roof(0, -4845.0, -860.0, 700.0, None),
            Some((-4840.7, -857.1, 502.0))
        );
        assert_eq!(
            off_roof(0, -4845.0, -860.0, 700.0, Some(700.0)),
            Some((-4840.7, -857.1, 502.0))
        );
        assert_eq!(off_roof(0, -4862.0, -866.0, 502.0, None), None);
        assert_eq!(nearest_floor(-4960.0, -905.0), (-4958.0, -901.5, 505.2));
    }
}
