//! Creature linking: spawn-mates that aggro, evade, die, despawn, and respawn together (guard
//! pairs, boss adds, totem clusters).
//!
//! Links resolve to concrete spawn pairs at load: both sides of the reference's range check use
//! spawn coordinates, so the in-range result never changes at runtime. Per-spawn rows
//! (`creature_linking`) bind two db guids; template rows (`creature_linking_template`) bind every
//! spawn of an entry to the master spawns of another entry within `search_range` (0 = map-wide).
//!
//! upstream: classic/src/game/Entities/CreatureLinkingMgr.cpp (`CreatureLinkingMgr`,
//! `CreatureLinkingHolder`)

use std::collections::HashMap;

use sqlx::PgPool;

/// upstream: CreatureLinkingMgr.h (`CreatureLinkingFlags`)
pub mod flag {
    /// The slave attacks whoever the master aggroed.
    pub const AGGRO_ON_AGGRO: u32 = 0x0001;
    /// The master attacks whoever the slave aggroed.
    pub const TO_AGGRO_ON_AGGRO: u32 = 0x0002;
    /// A dead slave respawns when the master evades.
    pub const RESPAWN_ON_EVADE: u32 = 0x0004;
    /// A dead master respawns when the slave evades.
    pub const TO_RESPAWN_ON_EVADE: u32 = 0x0008;
    /// The slave despawns when the master dies.
    pub const DESPAWN_ON_DEATH: u32 = 0x0010;
    /// The slave dies with the master.
    pub const SELFKILL_ON_DEATH: u32 = 0x0020;
    /// A dead slave respawns when the master dies.
    pub const RESPAWN_ON_DEATH: u32 = 0x0040;
    /// A dead slave respawns when the master respawns.
    pub const RESPAWN_ON_RESPAWN: u32 = 0x0080;
    /// A live slave despawns when the master respawns.
    pub const DESPAWN_ON_RESPAWN: u32 = 0x0100;
    /// The slave follows the master, holding its spawn-relative formation offset.
    pub const FOLLOW: u32 = 0x0200;
    /// The slave cannot (re)spawn while the master is dead.
    pub const CANT_SPAWN_IF_BOSS_DEAD: u32 = 0x0400;
    /// The slave cannot (re)spawn while the master lives.
    pub const CANT_SPAWN_IF_BOSS_ALIVE: u32 = 0x0800;
    /// A live slave despawns when the master evades.
    pub const DESPAWN_ON_EVADE: u32 = 0x1000;
    /// The slave despawns with the master.
    pub const DESPAWN_ON_DESPAWN: u32 = 0x2000;
    /// The slave evades with the master.
    pub const EVADE_ON_EVADE: u32 = 0x4000;
    /// One past the highest valid flag bit: a flag with any bit at or above this, or no bits at
    /// all, is rejected at load. upstream: `CreatureLinkingFlags::LINKING_FLAG_INVALID`.
    pub const INVALID: u32 = 0x8000;
}

/// What just happened to the linked-event trigger.
///
/// upstream: CreatureLinkingMgr.h (`CreatureLinkingEvent`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEvent {
    /// The trigger entered combat.
    Aggro,
    /// The trigger gave up the chase and went home.
    Evade,
    /// The trigger died.
    Die,
    /// The trigger respawned.
    Respawn,
    /// The trigger was (script-)despawned.
    Despawn,
}

/// One directed link: the spawn counter on the other end and the flags travelling it.
#[derive(Debug, Clone, Copy)]
pub struct Link {
    /// The other end's db spawn counter.
    pub other: u32,
    /// [`flag`] bits.
    pub flag: u32,
    /// The link is map-wide (`searchRange == 0`): a per-spawn `creature_linking` row, or a template
    /// row with no search range. Such a link names one master spawn whose spawn readiness —
    /// resident or not — decides a `CANT_SPAWN_IF_BOSS_*` slave; a ranged template link instead
    /// asks a master that is actually on the map.
    /// upstream: `CreatureLinkingInfo::searchRange` / `masterDBGuid`.
    pub map_wide: bool,
}

/// A spawn's authored position, the basis for the load-time range check and the `FLAG_FOLLOW`
/// formation offset (the C++ `GetRespawnCoord`).
///
/// upstream: `CreatureData::posX/posY/posZ/orientation`.
#[derive(Debug, Clone, Copy)]
pub struct SpawnCoord {
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
    /// Facing, radians (only the master's is used, to make the follow angle relative).
    pub orientation: f32,
}

/// All creature links on one map, keyed by db spawn counter.
#[derive(Default)]
pub struct LinkingStore {
    /// Master → its slaves.
    slaves: HashMap<u32, Vec<Link>>,
    /// Slave → its master (per-spawn rows win; template rows keep the nearest master).
    master_of: HashMap<u32, Link>,
    /// The authored spawn position of every spawn touched by a link, for the `FLAG_FOLLOW`
    /// formation offset. upstream: `Creature::GetRespawnCoord`.
    spawn_coords: HashMap<u32, SpawnCoord>,
}

impl LinkingStore {
    /// Loads and resolves the links touching `map`.
    ///
    /// upstream: `CreatureLinkingMgr::LoadFromDB`
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    #[expect(
        clippy::too_many_lines,
        clippy::items_after_statements,
        reason = "one sequential block per linking source table; the validity-mask const sits with its use"
    )]
    pub async fn load(pool: &PgPool, map: u32) -> Result<Self, sqlx::Error> {
        let map_id = i32::try_from(map).unwrap_or(i32::MAX);
        let mut store = Self::default();
        // Per-spawn rows bind two db guids. The master JOIN enforces both ends share a map, the
        // upstream same-map reject. upstream: IsLinkingEntryValid (guid case).
        for row in sqlx::query!(
            r#"SELECT cl.guid, cl.master_guid, cl.flag,
                      c.position_x::real AS "sx!", c.position_y::real AS "sy!",
                      c.position_z::real AS "sz!", c.orientation::real AS "so!",
                      m.position_x::real AS "mx!", m.position_y::real AS "my!",
                      m.position_z::real AS "mz!", m.orientation::real AS "mo!"
               FROM vanilla.creature_linking cl
               JOIN vanilla.creature c ON c.guid = cl.guid
               JOIN vanilla.creature m ON m.guid = cl.master_guid AND m.map = c.map
               WHERE c.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?
        {
            let (Ok(slave), Ok(master)) = (u32::try_from(row.guid), u32::try_from(row.master_guid))
            else {
                continue;
            };
            let flag = u32::try_from(row.flag).unwrap_or(0);
            // Reject malformed rows the C++ logs-and-skips. upstream: IsLinkingEntryValid.
            if !flag_is_valid(flag) {
                tracing::warn!(
                    map_id,
                    slave,
                    master,
                    flag,
                    "skipping invalid creature_linking"
                );
                continue;
            }
            if flag & flag::DESPAWN_ON_RESPAWN != 0 && slave == master {
                tracing::warn!(
                    map_id,
                    slave,
                    "skipping pointless self FLAG_DESPAWN_ON_RESPAWN"
                );
                continue;
            }
            store.slaves.entry(master).or_default().push(Link {
                other: slave,
                flag,
                map_wide: true,
            });
            store.master_of.insert(
                slave,
                Link {
                    other: master,
                    flag,
                    map_wide: true,
                },
            );
            store.spawn_coords.entry(slave).or_insert(SpawnCoord {
                x: row.sx,
                y: row.sy,
                z: row.sz,
                orientation: row.so,
            });
            store.spawn_coords.entry(master).or_insert(SpawnCoord {
                x: row.mx,
                y: row.my,
                z: row.mz,
                orientation: row.mo,
            });
        }

        // A template row with search_range == 0 and FOLLOW / spawn-dependent flags requires a
        // unique master spawn on its map; the whole row is rejected otherwise (and one master
        // makes the nearest-master resolution unambiguous). upstream: IsLinkingEntryValid's
        // `SELECT guid ... LIMIT 2` uniqueness probe.
        const SPAWN_DEPENDENT: u32 =
            flag::FOLLOW | flag::CANT_SPAWN_IF_BOSS_DEAD | flag::CANT_SPAWN_IF_BOSS_ALIVE;
        let mut rejected_entries: std::collections::HashSet<(i64, i64)> =
            std::collections::HashSet::new();
        // The template rows with no search range: their links are map-wide.
        let mut map_wide_entries: std::collections::HashSet<(i64, i64)> =
            std::collections::HashSet::new();
        for row in sqlx::query!(
            r#"SELECT t.entry, t.master_entry, t.flag,
                      (SELECT count(*) FROM vanilla.creature mm
                         WHERE mm.id = t.master_entry AND mm.map = t.map) AS "masters!"
               FROM vanilla.creature_linking_template t
               WHERE t.map = $1 AND t.search_range = 0"#,
            map_id,
        )
        .fetch_all(pool)
        .await?
        {
            map_wide_entries.insert((i64::from(row.entry), i64::from(row.master_entry)));
            let flag = u32::try_from(row.flag).unwrap_or(0);
            if flag & SPAWN_DEPENDENT != 0 && row.masters != 1 {
                tracing::warn!(
                    map_id,
                    entry = row.entry,
                    master_entry = row.master_entry,
                    masters = row.masters,
                    "skipping spawn-dependent template link with non-unique master"
                );
                rejected_entries.insert((i64::from(row.entry), i64::from(row.master_entry)));
            }
        }

        // Template links expand to every (slave spawn, master spawn) pair within search range —
        // both ends measured at their spawn points, exactly like IsSlaveInRangeOfMaster.
        let mut nearest: HashMap<u32, (f32, Link)> = HashMap::new();
        for row in sqlx::query!(
            r#"SELECT t.entry, t.master_entry,
                      s.guid AS "slave!", m.guid AS "master!", t.flag,
                      s.position_x::real AS "sx!", s.position_y::real AS "sy!",
                      s.position_z::real AS "sz!", s.orientation::real AS "so!",
                      m.position_x::real AS "mx!", m.position_y::real AS "my!",
                      m.position_z::real AS "mz!", m.orientation::real AS "mo!",
                      ((s.position_x - m.position_x) * (s.position_x - m.position_x)
                     + (s.position_y - m.position_y) * (s.position_y - m.position_y))::real
                        AS "dist2!"
               FROM vanilla.creature_linking_template t
               JOIN vanilla.creature s ON s.map = t.map AND s.id = t.entry
               JOIN vanilla.creature m ON m.map = t.map AND m.id = t.master_entry
               WHERE t.map = $1
                 AND (t.search_range = 0
                      OR (s.position_x - m.position_x) * (s.position_x - m.position_x)
                       + (s.position_y - m.position_y) * (s.position_y - m.position_y)
                       < (t.search_range * t.search_range)::numeric)"#,
            map_id,
        )
        .fetch_all(pool)
        .await?
        {
            let (Ok(slave), Ok(master)) = (u32::try_from(row.slave), u32::try_from(row.master))
            else {
                continue;
            };
            let flag = u32::try_from(row.flag).unwrap_or(0);
            if !flag_is_valid(flag) {
                tracing::warn!(
                    map_id,
                    entry = row.entry,
                    master_entry = row.master_entry,
                    flag,
                    "skipping invalid creature_linking_template"
                );
                continue;
            }
            if flag & flag::DESPAWN_ON_RESPAWN != 0 && row.entry == row.master_entry {
                tracing::warn!(
                    map_id,
                    entry = row.entry,
                    "skipping pointless self FLAG_DESPAWN_ON_RESPAWN (template)"
                );
                continue;
            }
            if rejected_entries.contains(&(i64::from(row.entry), i64::from(row.master_entry))) {
                continue;
            }
            let map_wide =
                map_wide_entries.contains(&(i64::from(row.entry), i64::from(row.master_entry)));
            store.slaves.entry(master).or_default().push(Link {
                other: slave,
                flag,
                map_wide,
            });
            store.spawn_coords.entry(slave).or_insert(SpawnCoord {
                x: row.sx,
                y: row.sy,
                z: row.sz,
                orientation: row.so,
            });
            store.spawn_coords.entry(master).or_insert(SpawnCoord {
                x: row.mx,
                y: row.my,
                z: row.mz,
                orientation: row.mo,
            });
            // The reverse direction keeps the nearest master; a per-spawn row outranks it.
            if store.master_of.contains_key(&slave) {
                continue;
            }
            let candidate = (
                row.dist2,
                Link {
                    other: master,
                    flag,
                    map_wide,
                },
            );
            nearest
                .entry(slave)
                .and_modify(|best| {
                    if candidate.0 < best.0 {
                        *best = candidate;
                    }
                })
                .or_insert(candidate);
        }
        for (slave, (_, link)) in nearest {
            store.master_of.insert(slave, link);
        }

        if !store.slaves.is_empty() {
            tracing::info!(
                map_id,
                masters = store.slaves.len(),
                slaves = store.master_of.len(),
                "loaded creature links"
            );
        }
        Ok(store)
    }

    /// Registers one resolved master → slave link, both directions, exactly as [`load`] leaves a
    /// `creature_linking` row.
    ///
    /// A seam, not a stub: every field of this store is private and [`load`] is the only writer,
    /// which needs a live database — so the whole creature-linking fan-out was reachable in
    /// production and unreachable from any test, and a change that stopped firing linked-aggro
    /// events entirely would go unnoticed. No spawn coordinate is recorded: that is only read for
    /// the `FLAG_FOLLOW` formation offset, and a caller that wants one can go through [`load`].
    ///
    /// [`load`]: Self::load
    pub fn push_link(&mut self, master: u32, slave: u32, flag: u32) {
        self.push_resolved_link(master, slave, flag, true);
    }

    /// Registers one resolved master → slave link from a template row WITH a search range — the
    /// pair [`load`] makes when the slave's spawn point lies within range of the master's. The
    /// companion seam to [`push_link`], whose per-spawn row is map-wide.
    ///
    /// [`load`]: Self::load
    /// [`push_link`]: Self::push_link
    pub fn push_ranged_link(&mut self, master: u32, slave: u32, flag: u32) {
        self.push_resolved_link(master, slave, flag, false);
    }

    fn push_resolved_link(&mut self, master: u32, slave: u32, flag: u32, map_wide: bool) {
        self.slaves.entry(master).or_default().push(Link {
            other: slave,
            flag,
            map_wide,
        });
        self.master_of.insert(
            slave,
            Link {
                other: master,
                flag,
                map_wide,
            },
        );
    }

    /// Records one spawn's authored coordinate, exactly as [`load`] does for both ends of every
    /// row it reads.
    ///
    /// The companion seam to [`push_link`], which deliberately records none: without a coordinate
    /// for both ends, `FLAG_FOLLOW` cannot resolve its formation offset and the follow silently
    /// does not start — so the follow arms stayed untestable even after `push_link` opened the rest
    /// of the linking fan-out.
    ///
    /// [`load`]: Self::load
    /// [`push_link`]: Self::push_link
    pub fn push_spawn_coord(&mut self, counter: u32, coord: SpawnCoord) {
        self.spawn_coords.insert(counter, coord);
    }

    /// The slaves linked under a master spawn.
    #[must_use]
    pub fn slaves_of(&self, master: u32) -> &[Link] {
        self.slaves.get(&master).map_or(&[], Vec::as_slice)
    }

    /// The master a slave spawn is linked to.
    #[must_use]
    pub fn master_of(&self, slave: u32) -> Option<Link> {
        self.master_of.get(&slave).copied()
    }

    /// The authored spawn position of a linked spawn, if known.
    #[must_use]
    pub fn spawn_coord(&self, counter: u32) -> Option<SpawnCoord> {
        self.spawn_coords.get(&counter).copied()
    }
}

/// Whether a linking flag is in range: at least one bit set and no bit at or above
/// [`flag::INVALID`]. upstream: `IsLinkingEntryValid`'s `linkingFlag & ~(LINKING_FLAG_INVALID - 1)
/// || linkingFlag == 0`.
#[must_use]
fn flag_is_valid(flag: u32) -> bool {
    flag != 0 && flag & !(flag::INVALID - 1) == 0
}

/// The `FLAG_FOLLOW` formation offset (distance, master-relative angle) from a slave's and master's
/// spawn coords and bounding radii, matching `CreatureLinkingHolder::SetFollowing`.
///
/// `dist` is the 3D spawn separation minus both bounding radii, floored at 0; `angle` is
/// `atan2(dy, dx) - master_orientation` normalized to `[0, 2π)`. The follow generator adds the
/// master's live orientation back, recovering the authored absolute bearing.
///
/// upstream: `CreatureLinkingHolder::SetFollowing`.
#[must_use]
pub fn follow_offset(
    slave: SpawnCoord,
    master: SpawnCoord,
    slave_radius: f32,
    master_radius: f32,
) -> (f32, f32) {
    let dx = slave.x - master.x;
    let dy = slave.y - master.y;
    let dz = slave.z - master.z;
    let dist =
        (dx.mul_add(dx, dy.mul_add(dy, dz * dz)).sqrt() - slave_radius - master_radius).max(0.0);
    let angle = dy.atan2(dx) - master.orientation;
    let angle = if angle >= 0.0 {
        angle
    } else {
        2.0 * std::f32::consts::PI + angle
    };
    (dist, angle)
}

#[cfg(test)]
mod tests {
    use super::{SpawnCoord, flag, flag_is_valid, follow_offset};

    fn coord(x: f32, y: f32, z: f32, orientation: f32) -> SpawnCoord {
        SpawnCoord {
            x,
            y,
            z,
            orientation,
        }
    }

    #[test]
    fn flag_validity_rejects_zero_and_out_of_range() {
        // Arrange / Act / Assert: a real flag passes, zero and any bit ≥ INVALID fail.
        assert!(flag_is_valid(flag::FOLLOW));
        assert!(flag_is_valid(flag::INVALID - 1));
        assert!(!flag_is_valid(0));
        assert!(!flag_is_valid(flag::INVALID));
        assert!(!flag_is_valid(flag::FOLLOW | flag::INVALID));
    }

    #[test]
    fn follow_offset_subtracts_both_bounding_radii() {
        // Arrange: slave 5 yards due east of the master (master faces east).
        let master = coord(0.0, 0.0, 0.0, 0.0);
        let slave = coord(5.0, 0.0, 0.0, 0.0);

        // Act
        let (dist, angle) = follow_offset(slave, master, 0.5, 1.0);

        // Assert: separation minus both radii; angle east relative to an east-facing master is 0.
        assert!((dist - 3.5).abs() < 1e-4, "dist {dist}");
        assert!(angle.abs() < 1e-4, "angle {angle}");
    }

    #[test]
    fn follow_offset_makes_angle_relative_to_master_facing() {
        // Arrange: slave due north of a master that itself faces north (π/2).
        let master = coord(0.0, 0.0, 0.0, std::f32::consts::FRAC_PI_2);
        let slave = coord(0.0, 4.0, 0.0, 0.0);

        // Act
        let (_dist, angle) = follow_offset(slave, master, 0.0, 0.0);

        // Assert: north absolute bearing minus the master's north facing is 0 (straight ahead).
        assert!(angle.abs() < 1e-4, "angle {angle}");
    }

    #[test]
    fn follow_offset_normalizes_negative_angle_into_full_turn() {
        // Arrange: slave due south of an east-facing master → atan2 = -π/2, must wrap to 3π/2.
        let master = coord(0.0, 0.0, 0.0, 0.0);
        let slave = coord(0.0, -4.0, 0.0, 0.0);

        // Act
        let (_dist, angle) = follow_offset(slave, master, 0.0, 0.0);

        // Assert
        let want = 3.0 * std::f32::consts::FRAC_PI_2;
        assert!((angle - want).abs() < 1e-4, "angle {angle}");
    }

    #[test]
    fn follow_offset_floors_distance_at_zero_when_radii_overlap() {
        // Arrange: spawns 1 yard apart but bounding radii sum to 3.
        let master = coord(0.0, 0.0, 0.0, 0.0);
        let slave = coord(1.0, 0.0, 0.0, 0.0);

        // Act
        let (dist, _angle) = follow_offset(slave, master, 2.0, 1.0);

        // Assert
        assert!((dist - 0.0).abs() < 1e-6, "dist {dist}");
    }
}
