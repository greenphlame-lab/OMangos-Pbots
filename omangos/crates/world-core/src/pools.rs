//! Spawn pools: mutually-exclusive spawn sets (mineral nodes, herbs, rare spawns) where only a
//! rolled subset of the members exists at any time, re-rolled whenever a member's respawn timer
//! fires.
//!
//! The store is map-local (every pool's members sit on a single map in this data) and pure: it
//! mutates only its [`PoolState`] bookkeeping and emits [`SpawnChange`] decisions; the map task
//! applies them to the world. Pools bound to a game event (their members appear in
//! `game_event_creature`/`game_event_gameobject`) spawn with the event instead of at map init.
//!
//! upstream: classic/src/game/Pools/PoolManager.cpp (`PoolManager`, `PoolGroup`,
//! `SpawnedPoolData`)

use std::collections::{HashMap, HashSet};

use rand::Rng;
use rand::seq::SliceRandom;
use sqlx::PgPool;

use crate::game_events::EventSpawns;

/// One spawn-set decision for the map task to apply. `Spawn` brings a dormant member into the
/// world (instantly at init, after its respawn delay on a re-roll), `Despawn` parks a live one,
/// `Respawn` means the rolled member is the one whose timer fired — the normal respawn proceeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnChange {
    /// Bring this creature spawn (db counter) into the world.
    SpawnCreature(u32),
    /// The re-rolled member is the same creature: let its normal respawn proceed.
    RespawnCreature(u32),
    /// Remove this creature spawn from the world.
    DespawnCreature(u32),
    /// Bring this gameobject spawn into the world.
    SpawnGameObject(u32),
    /// The re-rolled member is the same gameobject: let its normal respawn proceed.
    RespawnGameObject(u32),
    /// Remove this gameobject spawn from the world.
    DespawnGameObject(u32),
}

/// What lives inside a pool: spawned counts per pool and which members are currently spawned or
/// excluded. A member stays "spawned" while dead and awaiting respawn — only a re-roll that picks
/// a different member releases it.
///
/// upstream: `SpawnedPoolData`
#[derive(Default)]
pub struct PoolState {
    spawned_creatures: HashSet<u32>,
    spawned_gameobjects: HashSet<u32>,
    /// Key present = the (sub)pool is spawned; value = how many of its members are.
    spawned_pools: HashMap<u16, u32>,
    /// Members barred from rolls while a negative game event runs (`SetExcludeObject`).
    excluded_creatures: HashSet<u32>,
    excluded_gameobjects: HashSet<u32>,
}

impl PoolState {
    /// Whether creature spawn `guid` is currently the pool's chosen spawn (`.pool spawns`).
    #[must_use]
    pub(crate) fn creature_spawned(&self, guid: u32) -> bool {
        self.spawned_creatures.contains(&guid)
    }

    /// Whether gameobject spawn `guid` is currently the pool's chosen spawn (`.pool spawns`).
    #[must_use]
    pub(crate) fn gameobject_spawned(&self, guid: u32) -> bool {
        self.spawned_gameobjects.contains(&guid)
    }

    /// Bars or re-admits a creature member from rolls. upstream: `PoolGroup::SetExcludeObject`.
    pub fn exclude_creature(&mut self, guid: u32, excluded: bool) {
        if excluded {
            self.excluded_creatures.insert(guid);
        } else {
            self.excluded_creatures.remove(&guid);
        }
    }

    /// Bars or re-admits a gameobject member from rolls.
    pub fn exclude_gameobject(&mut self, guid: u32, excluded: bool) {
        if excluded {
            self.excluded_gameobjects.insert(guid);
        } else {
            self.excluded_gameobjects.remove(&guid);
        }
    }

    pub(crate) fn spawned_count(&self, pool: u16) -> u32 {
        self.spawned_pools.get(&pool).copied().unwrap_or(0)
    }

    fn is_spawned(&self, kind: Kind, id: u32) -> bool {
        match kind {
            Kind::Creature => self.spawned_creatures.contains(&id),
            Kind::GameObject => self.spawned_gameobjects.contains(&id),
            Kind::SubPool => self.spawned_pools.contains_key(&narrow(id)),
        }
    }

    fn is_excluded(&self, kind: Kind, id: u32) -> bool {
        match kind {
            Kind::Creature => self.excluded_creatures.contains(&id),
            Kind::GameObject => self.excluded_gameobjects.contains(&id),
            Kind::SubPool => false,
        }
    }

    /// upstream: `SpawnedPoolData::AddSpawn` (a sub-pool's own count restarts at zero).
    fn add_spawn(&mut self, kind: Kind, id: u32, pool: u16) {
        match kind {
            Kind::Creature => {
                self.spawned_creatures.insert(id);
            }
            Kind::GameObject => {
                self.spawned_gameobjects.insert(id);
            }
            Kind::SubPool => {
                self.spawned_pools.insert(narrow(id), 0);
            }
        }
        *self.spawned_pools.entry(pool).or_insert(0) += 1;
    }

    /// upstream: `SpawnedPoolData::RemoveSpawn`
    fn remove_spawn(&mut self, kind: Kind, id: u32, pool: u16) {
        match kind {
            Kind::Creature => {
                self.spawned_creatures.remove(&id);
            }
            Kind::GameObject => {
                self.spawned_gameobjects.remove(&id);
            }
            Kind::SubPool => {
                self.spawned_pools.remove(&narrow(id));
            }
        }
        if let Some(count) = self.spawned_pools.get_mut(&pool)
            && *count > 0
        {
            *count -= 1;
        }
    }
}

/// Which of a pool's three member groups a caller wants listed. The internal `Kind` stays private
/// because it also drives the roll machinery; this is the read-only face of it, for `.pool <id>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolMemberKind {
    /// `pool_creature` members — creature spawn counters.
    Creature,
    /// `pool_gameobject` members — gameobject spawn counters.
    GameObject,
    /// `pool_pool` members — nested pool ids.
    SubPool,
}

/// Member ids are u32 (spawn counters); sub-pool ids fit u16 by table schema.
fn narrow(id: u32) -> u16 {
    u16::try_from(id).unwrap_or(u16::MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Creature,
    GameObject,
    SubPool,
}

#[derive(Debug, Clone, Copy)]
struct Member {
    id: u32,
    chance: f32,
}

/// One pool's members, split by chance kind: explicitly-chanced members are tried against a
/// single percent roll, equal-chanced members are an unweighted shuffle.
///
/// upstream: `PoolGroup` (`ExplicitlyChanced`/`EqualChanced`)
#[derive(Default)]
struct Group {
    explicit: Vec<Member>,
    equal: Vec<Member>,
}

impl Group {
    /// upstream: `PoolGroup::AddEntry` — a non-zero chance is explicit only when the pool picks a
    /// single member.
    fn add(&mut self, member: Member, max_limit: u32) {
        if member.chance != 0.0 && max_limit == 1 {
            self.explicit.push(member);
        } else {
            self.equal.push(member);
        }
    }

    fn is_empty(&self) -> bool {
        self.explicit.is_empty() && self.equal.is_empty()
    }
}

#[derive(Default)]
struct Pool {
    max_limit: u32,
    creatures: Group,
    gameobjects: Group,
    pools: Group,
}

impl Pool {
    fn group(&self, kind: Kind) -> &Group {
        match kind {
            Kind::Creature => &self.creatures,
            Kind::GameObject => &self.gameobjects,
            Kind::SubPool => &self.pools,
        }
    }
}

/// All pools whose members live on one map, plus the membership indexes the respawn path needs.
#[derive(Default)]
pub struct PoolStore {
    pools: HashMap<u16, Pool>,
    /// Creature spawn counter → its pool.
    creature_pools: HashMap<u32, u16>,
    /// Gameobject spawn counter → its pool.
    gameobject_pools: HashMap<u32, u16>,
    /// Child pool → mother pool.
    mother_pools: HashMap<u16, u16>,
    /// Pools spawned at map init: top-level and not bound to a game event.
    auto_spawn: Vec<u16>,
    /// Top pools spawned/despawned with their game event (filled by [`Self::bind_events`]).
    event_pools: HashMap<u16, Vec<u16>>,
}

impl PoolStore {
    /// Test seam: a store holding one auto-spawned pool of equal-chanced gameobject members.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_gameobject_pool(pool_id: u16, max_limit: u32, members: &[u32]) -> Self {
        let mut store = Self::default();
        let mut pool = Pool {
            max_limit,
            ..Pool::default()
        };
        for &id in members {
            pool.gameobjects.add(Member { id, chance: 0.0 }, max_limit);
            store.gameobject_pools.insert(id, pool_id);
        }
        store.pools.insert(pool_id, pool);
        store.auto_spawn.push(pool_id);
        store
    }

    /// Test seam: a store holding one auto-spawned pool of equal-chanced creature members.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_creature_pool(pool_id: u16, max_limit: u32, members: &[u32]) -> Self {
        let mut store = Self::default();
        let mut pool = Pool {
            max_limit,
            ..Pool::default()
        };
        for &id in members {
            pool.creatures.add(Member { id, chance: 0.0 }, max_limit);
            store.creature_pools.insert(id, pool_id);
        }
        store.pools.insert(pool_id, pool);
        store.auto_spawn.push(pool_id);
        store
    }

    /// `(pool id, max_limit)` for every pool on the map, sorted by id, for `.pool list`.
    #[must_use]
    pub(crate) fn summaries(&self) -> Vec<(u16, u32)> {
        let mut out: Vec<(u16, u32)> = self
            .pools
            .iter()
            .map(|(&id, pool)| (id, pool.max_limit))
            .collect();
        out.sort_unstable_by_key(|&(id, _)| id);
        out
    }

    /// The creature spawn counters belonging to `pool`, for `.pool spawns`.
    #[must_use]
    pub(crate) fn creatures_in_pool(&self, pool: u16) -> Vec<u32> {
        self.creature_pools
            .iter()
            .filter(|&(_, &owner)| owner == pool)
            .map(|(&guid, _)| guid)
            .collect()
    }

    /// The gameobject spawn counters belonging to `pool`, for `.pool spawns`.
    #[must_use]
    pub(crate) fn gameobjects_in_pool(&self, pool: u16) -> Vec<u32> {
        self.gameobject_pools
            .iter()
            .filter(|&(_, &owner)| owner == pool)
            .map(|(&guid, _)| guid)
            .collect()
    }

    /// Whether this map holds pool `id` at all — what tells `.pool <id>` apart from a typo.
    /// upstream: the `pool_id > sPoolMgr.GetMaxPoolId()` guard of `HandlePoolInfoCommand`, which is
    /// global where this store is per map.
    #[must_use]
    pub(crate) fn contains(&self, id: u16) -> bool {
        self.pools.contains_key(&id)
    }

    /// Pool `id`'s spawn limit — how many of its members are up at once.
    /// upstream: `PoolTemplateData::MaxLimit`.
    #[must_use]
    pub(crate) fn max_limit(&self, id: u16) -> u32 {
        self.pools.get(&id).map_or(0, |pool| pool.max_limit)
    }

    /// The pool `id` is nested inside, if any. upstream: `PoolManager::IsPartOfAPool<Pool>`.
    #[must_use]
    pub(crate) fn mother_pool(&self, id: u16) -> Option<u16> {
        self.mother_pools.get(&id).copied()
    }

    /// Whether pool `id` spawns at map load rather than with a game event.
    /// upstream: `PoolTemplateData::AutoSpawn`.
    #[must_use]
    pub(crate) fn auto_spawns(&self, id: u16) -> bool {
        self.auto_spawn.contains(&id)
    }

    /// Pool `id`'s members of one kind as `(member id, chance, explicitly chanced)`, for
    /// `.pool <id>`. An explicitly-chanced member is rolled against a single percent throw; an
    /// equal-chanced one takes part in an unweighted shuffle and reports a zero chance, which is
    /// what its `pool_*.chance` column holds. Sorted by member id so the listing is stable.
    ///
    /// upstream: the `GetExplicitlyChanced()` / `GetEqualChanced()` pair
    /// `HandlePoolInfoCommand` walks for creatures, game objects and sub-pools alike.
    #[must_use]
    pub(crate) fn members_in_pool(&self, id: u16, kind: PoolMemberKind) -> Vec<(u32, f32, bool)> {
        let Some(pool) = self.pools.get(&id) else {
            return Vec::new();
        };
        let group = pool.group(match kind {
            PoolMemberKind::Creature => Kind::Creature,
            PoolMemberKind::GameObject => Kind::GameObject,
            PoolMemberKind::SubPool => Kind::SubPool,
        });
        let mut out: Vec<(u32, f32, bool)> = group
            .explicit
            .iter()
            .map(|member| (member.id, member.chance, true))
            .chain(
                group
                    .equal
                    .iter()
                    .map(|member| (member.id, member.chance, false)),
            )
            .collect();
        out.sort_unstable_by_key(|&(id, ..)| id);
        out
    }

    /// Loads every pool with members on `map`: `pool_template` limits, guid members, template
    /// members (every spawn of the entry), and `pool_pool` nesting (cycles dropped like the
    /// reference's load-time check).
    ///
    /// upstream: `PoolManager::LoadFromDB`
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    #[expect(
        clippy::too_many_lines,
        reason = "six member queries in a row; splitting would scatter one load step"
    )]
    pub async fn load(pool: &PgPool, map: u32) -> Result<Self, sqlx::Error> {
        let map_id = i32::try_from(map).unwrap_or(i32::MAX);
        let templates: HashMap<u16, u32> =
            sqlx::query!("SELECT entry, max_limit FROM vanilla.pool_template")
                .fetch_all(pool)
                .await?
                .into_iter()
                .filter_map(|row| {
                    Some((
                        u16::try_from(row.entry).ok()?,
                        u32::try_from(row.max_limit).unwrap_or(0),
                    ))
                })
                .collect();

        let mut store = Self::default();
        let mut missing_warned = std::collections::HashSet::new();

        let creature_members = sqlx::query!(
            r#"SELECT pc.guid, pc.pool_entry, pc.chance::real AS "chance!"
               FROM vanilla.pool_creature pc
               JOIN vanilla.creature c ON c.guid = pc.guid
               WHERE c.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?;
        for row in creature_members {
            store.add_member(
                Kind::Creature,
                row.guid,
                row.pool_entry,
                row.chance,
                &templates,
                &mut missing_warned,
            );
        }
        // Template pools list every spawn of the entry as a member with the row's chance.
        let creature_template_members = sqlx::query!(
            r#"SELECT c.guid, pct.pool_entry, pct.chance::real AS "chance!"
               FROM vanilla.pool_creature_template pct
               JOIN vanilla.creature c ON c.id = pct.id
               WHERE c.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?;
        for row in creature_template_members {
            store.add_member(
                Kind::Creature,
                row.guid,
                row.pool_entry,
                row.chance,
                &templates,
                &mut missing_warned,
            );
        }

        let gameobject_members = sqlx::query!(
            r#"SELECT pg.guid, pg.pool_entry, pg.chance::real AS "chance!"
               FROM vanilla.pool_gameobject pg
               JOIN vanilla.gameobject g ON g.guid = pg.guid
               WHERE g.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?;
        for row in gameobject_members {
            store.add_member(
                Kind::GameObject,
                row.guid,
                row.pool_entry,
                row.chance,
                &templates,
                &mut missing_warned,
            );
        }
        let gameobject_template_members = sqlx::query!(
            r#"SELECT g.guid, pgt.pool_entry, pgt.chance::real AS "chance!"
               FROM vanilla.pool_gameobject_template pgt
               JOIN vanilla.gameobject g ON g.id = pgt.id
               WHERE g.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?;
        for row in gameobject_template_members {
            store.add_member(
                Kind::GameObject,
                row.guid,
                row.pool_entry,
                row.chance,
                &templates,
                &mut missing_warned,
            );
        }

        for row in sqlx::query!(
            "SELECT pool_id, mother_pool, chance::real AS \"chance!\" FROM vanilla.pool_pool"
        )
        .fetch_all(pool)
        .await?
        {
            let (Ok(child), Ok(mother)) =
                (u16::try_from(row.pool_id), u16::try_from(row.mother_pool))
            else {
                continue;
            };
            // Only nest pools that actually have content on this map.
            if !store.pools.contains_key(&child) {
                continue;
            }
            if child == mother || store.creates_cycle(child, mother) {
                tracing::warn!(child, mother, "pool_pool row would create a cycle, skipped");
                continue;
            }
            let max_limit = templates.get(&mother).copied().unwrap_or_else(|| {
                tracing::warn!(pool = mother, "mother pool missing from pool_template");
                0
            });
            let entry = store.pools.entry(mother).or_default();
            entry.max_limit = max_limit;
            entry.pools.add(
                Member {
                    id: u32::from(child),
                    chance: row.chance,
                },
                max_limit,
            );
            store.mother_pools.insert(child, mother);
        }

        // Top-level pools with valid chances auto-spawn at init; bind_events removes the
        // event-bound ones afterwards. upstream: PoolManager::LoadFromDB tail + CheckPool.
        let mut auto: Vec<u16> = store
            .pools
            .keys()
            .copied()
            .filter(|id| !store.mother_pools.contains_key(id))
            .filter(|id| {
                let ok = store.chances_valid(*id);
                if !ok {
                    tracing::warn!(
                        pool = *id,
                        "explicit chances do not sum to 100 with no equal-chanced members"
                    );
                }
                ok
            })
            .collect();
        auto.sort_unstable();
        store.auto_spawn = auto;

        tracing::info!(
            pools = store.pools.len(),
            creatures = store.creature_pools.len(),
            gameobjects = store.gameobject_pools.len(),
            "loaded spawn pools"
        );
        Ok(store)
    }

    fn add_member(
        &mut self,
        kind: Kind,
        guid: i64,
        pool_entry: i32,
        chance: f32,
        templates: &HashMap<u16, u32>,
        missing_warned: &mut std::collections::HashSet<u16>,
    ) {
        let (Ok(guid), Ok(pool_id)) = (u32::try_from(guid), u16::try_from(pool_entry)) else {
            return;
        };
        if !(0.0..=100.0).contains(&chance) {
            tracing::warn!(guid, pool_id, chance, "invalid pool member chance, skipped");
            return;
        }
        let membership = match kind {
            Kind::Creature => &mut self.creature_pools,
            Kind::GameObject | Kind::SubPool => &mut self.gameobject_pools,
        };
        // A guid listed both directly and via its template keeps the first row (the tables
        // cannot legitimately overlap). upstream: the IsPartOfAPool duplicate guard.
        if membership.contains_key(&guid) {
            tracing::warn!(guid, pool_id, "spawn already pooled, duplicate row skipped");
            return;
        }
        membership.insert(guid, pool_id);
        // A pool without a template keeps limit 0 and never spawns — the reference's
        // default-constructed PoolTemplateData does the same for in-range missing rows.
        let max_limit = templates.get(&pool_id).copied().unwrap_or_else(|| {
            if missing_warned.insert(pool_id) {
                tracing::warn!(
                    pool = pool_id,
                    "pool missing from pool_template; its members never spawn"
                );
            }
            0
        });
        let entry = self.pools.entry(pool_id).or_default();
        entry.max_limit = max_limit;
        let member = Member { id: guid, chance };
        match kind {
            Kind::Creature => entry.creatures.add(member, max_limit),
            Kind::GameObject | Kind::SubPool => entry.gameobjects.add(member, max_limit),
        }
    }

    /// Would linking `child` under `mother` close a loop?
    fn creates_cycle(&self, child: u16, mother: u16) -> bool {
        let mut cursor = mother;
        let mut steps = 0;
        while let Some(&up) = self.mother_pools.get(&cursor) {
            if up == child {
                return true;
            }
            cursor = up;
            steps += 1;
            if steps > 64 {
                return true; // pre-existing loop; refuse to extend it
            }
        }
        false
    }

    /// upstream: `PoolGroup::CheckPool` — with no equal-chanced members, explicit chances must
    /// sum to 100 (or all be zero).
    fn chances_valid(&self, pool_id: u16) -> bool {
        let Some(pool) = self.pools.get(&pool_id) else {
            return false;
        };
        for group in [&pool.creatures, &pool.gameobjects, &pool.pools] {
            if group.equal.is_empty() && !group.explicit.is_empty() {
                let sum: f32 = group.explicit.iter().map(|member| member.chance).sum();
                if (sum - 100.0).abs() > 0.01 && sum.abs() > 0.01 {
                    return false;
                }
            }
        }
        true
    }

    /// Moves event-tagged pool members out of the positive spawn lists and binds their top pool
    /// to the event: the pool spawns and despawns as a whole with it.
    ///
    /// upstream: `GameEventMgr::LoadFromDB` — pool members are not listed individually for an
    /// event; the top pool joins `m_gameEventSpawnPoolIds` and loses its auto-spawn.
    pub fn bind_events(&mut self, spawns: &mut EventSpawns) {
        let bind = |event: u16, top: u16, event_pools: &mut HashMap<u16, Vec<u16>>| {
            let pools = event_pools.entry(event).or_default();
            if !pools.contains(&top) {
                pools.push(top);
            }
        };
        for (event, guids) in &mut spawns.creatures_on {
            guids.retain(|guid| {
                let Some(&pool) = self.creature_pools.get(guid) else {
                    return true;
                };
                bind(*event, self.top_pool(pool), &mut self.event_pools);
                false
            });
        }
        for (event, guids) in &mut spawns.gameobjects_on {
            guids.retain(|guid| {
                let Some(&pool) = self.gameobject_pools.get(guid) else {
                    return true;
                };
                bind(*event, self.top_pool(pool), &mut self.event_pools);
                false
            });
        }
        let bound: HashSet<u16> = self.event_pools.values().flatten().copied().collect();
        self.auto_spawn.retain(|id| !bound.contains(id));
    }

    /// The root of a pool's mother chain. upstream: `PoolManager::IsPartOfTopPool`.
    fn top_pool(&self, mut pool: u16) -> u16 {
        while let Some(&mother) = self.mother_pools.get(&pool) {
            pool = mother;
        }
        pool
    }

    /// Pools to spawn at map init.
    #[must_use]
    pub fn auto_spawn_pools(&self) -> &[u16] {
        &self.auto_spawn
    }

    /// Top pools bound to a game event.
    #[must_use]
    pub fn pools_for_event(&self, event: u16) -> &[u16] {
        self.event_pools.get(&event).map_or(&[], Vec::as_slice)
    }

    /// The pool a creature spawn belongs to, if any.
    #[must_use]
    pub fn creature_pool(&self, guid: u32) -> Option<u16> {
        self.creature_pools.get(&guid).copied()
    }

    /// The pool a gameobject spawn belongs to, if any.
    #[must_use]
    pub fn gameobject_pool(&self, guid: u32) -> Option<u16> {
        self.gameobject_pools.get(&guid).copied()
    }

    /// Rolls a pool up to its limit: sub-pools first, then gameobjects, then creatures.
    ///
    /// upstream: `PoolManager::SpawnPool`
    pub fn spawn_pool(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        pool_id: u16,
        out: &mut Vec<SpawnChange>,
    ) {
        self.spawn_group(Kind::SubPool, pool_id, None, state, rng, out);
        self.spawn_group(Kind::GameObject, pool_id, None, state, rng, out);
        self.spawn_group(Kind::Creature, pool_id, None, state, rng, out);
    }

    /// Despawns everything a pool currently has out, sub-pools included.
    ///
    /// upstream: `PoolManager::DespawnPool`
    pub fn despawn_pool(&self, state: &mut PoolState, pool_id: u16, out: &mut Vec<SpawnChange>) {
        let Some(pool) = self.pools.get(&pool_id) else {
            return;
        };
        for kind in [Kind::SubPool, Kind::GameObject, Kind::Creature] {
            let members: Vec<u32> = pool
                .group(kind)
                .explicit
                .iter()
                .chain(&pool.group(kind).equal)
                .map(|member| member.id)
                .collect();
            for member in members {
                if state.is_spawned(kind, member) {
                    self.despawn_one(kind, pool_id, member, state, out);
                }
            }
        }
    }

    /// Re-rolls after a pooled creature's respawn timer fired. The result always tells the
    /// caller what to do with the dead member: `RespawnCreature` if it won the roll again (or
    /// the roll picked nobody), otherwise a `DespawnCreature` plus the replacement's `Spawn`.
    ///
    /// upstream: `PoolManager::UpdatePool` (called from `Creature::Update`'s respawn).
    pub fn update_pool_creature(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        guid: u32,
        out: &mut Vec<SpawnChange>,
    ) {
        self.reroll_creature(state, rng, guid, out);
        if !out.contains(&SpawnChange::DespawnCreature(guid))
            && !out.contains(&SpawnChange::RespawnCreature(guid))
        {
            out.insert(0, SpawnChange::RespawnCreature(guid));
        }
    }

    /// Re-rolls as a pooled gameobject leaves the world (used, gathered or looted); same contract
    /// as [`Self::update_pool_creature`]. Unlike a creature, a gameobject rolls at despawn, never at
    /// its respawn.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp [`GameObject::Update`]
    /// (`GO_JUST_DEACTIVATED`) and [`GameObject::Delete`] — the only gameobject `UpdatePool` sites.
    pub fn update_pool_gameobject(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        guid: u32,
        out: &mut Vec<SpawnChange>,
    ) {
        self.reroll_gameobject(state, rng, guid, out);
        if !out.contains(&SpawnChange::DespawnGameObject(guid))
            && !out.contains(&SpawnChange::RespawnGameObject(guid))
        {
            out.insert(0, SpawnChange::RespawnGameObject(guid));
        }
    }

    /// Re-rolls a member's pool with the member as the trigger (an exclusion swap: a barred
    /// member is rolled out in favour of a sibling). upstream: `UpdatePool(pool, guid)`.
    pub fn reroll_creature(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        guid: u32,
        out: &mut Vec<SpawnChange>,
    ) {
        if let Some(&pool) = self.creature_pools.get(&guid) {
            self.update_pool(Kind::Creature, pool, Some(guid), state, rng, out);
        }
    }

    /// See [`Self::reroll_creature`].
    pub fn reroll_gameobject(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        guid: u32,
        out: &mut Vec<SpawnChange>,
    ) {
        if let Some(&pool) = self.gameobject_pools.get(&guid) {
            self.update_pool(Kind::GameObject, pool, Some(guid), state, rng, out);
        }
    }

    /// Tops a member's pool back up without a trigger (a re-admitted member gets its chance at
    /// the next free slot). upstream: `UpdatePool(pool, 0)`.
    pub fn refresh_creature_pool(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        guid: u32,
        out: &mut Vec<SpawnChange>,
    ) {
        if let Some(&pool) = self.creature_pools.get(&guid) {
            self.update_pool(Kind::Creature, pool, None, state, rng, out);
        }
    }

    /// See [`Self::refresh_creature_pool`].
    pub fn refresh_gameobject_pool(
        &self,
        state: &mut PoolState,
        rng: &mut impl Rng,
        guid: u32,
        out: &mut Vec<SpawnChange>,
    ) {
        if let Some(&pool) = self.gameobject_pools.get(&guid) {
            self.update_pool(Kind::GameObject, pool, None, state, rng, out);
        }
    }

    /// A pool nested in a mother re-rolls at the pool level (a different sibling pool may swap
    /// in, and the pool itself is the trigger); a top-level pool re-rolls the member.
    ///
    /// upstream: `PoolManager::UpdatePool`
    fn update_pool(
        &self,
        kind: Kind,
        pool: u16,
        leaf_trigger: Option<u32>,
        state: &mut PoolState,
        rng: &mut impl Rng,
        out: &mut Vec<SpawnChange>,
    ) {
        if let Some(&mother) = self.mother_pools.get(&pool) {
            self.spawn_group(
                Kind::SubPool,
                mother,
                Some(u32::from(pool)),
                state,
                rng,
                out,
            );
        } else {
            self.spawn_group(kind, pool, leaf_trigger, state, rng, out);
        }
    }

    /// Tops a pool group up to its limit. With `trigger_from`, the member whose respawn fired is
    /// re-entered into the roll: winning again means a plain respawn, losing means a
    /// one-out-one-in swap.
    ///
    /// upstream: `PoolGroup::SpawnObject`
    fn spawn_group(
        &self,
        kind: Kind,
        pool_id: u16,
        trigger_from: Option<u32>,
        state: &mut PoolState,
        rng: &mut impl Rng,
        out: &mut Vec<SpawnChange>,
    ) {
        let Some(pool) = self.pools.get(&pool_id) else {
            return;
        };
        if pool.group(kind).is_empty() {
            return;
        }
        let mut count = i64::from(pool.max_limit) - i64::from(state.spawned_count(pool_id));
        let mut trigger = trigger_from;
        if let Some(member) = trigger {
            // The triggering member is still marked spawned, so make room to re-roll it.
            if state.is_spawned(kind, member) {
                count += 1;
            } else {
                trigger = None;
            }
        }
        let mut last_despawned = None;
        for _ in 0..count {
            let Some(member) = self.roll_one(kind, pool_id, trigger, state, rng) else {
                continue;
            };
            if Some(member) == last_despawned {
                continue;
            }
            if Some(member) == trigger {
                match kind {
                    Kind::Creature => out.push(SpawnChange::RespawnCreature(member)),
                    Kind::GameObject => out.push(SpawnChange::RespawnGameObject(member)),
                    // A re-rolled sub-pool just tops itself back up.
                    Kind::SubPool => self.spawn_pool(state, rng, narrow(member), out),
                }
                trigger = None;
                continue;
            }
            state.add_spawn(kind, member, pool_id);
            match kind {
                Kind::Creature => out.push(SpawnChange::SpawnCreature(member)),
                Kind::GameObject => out.push(SpawnChange::SpawnGameObject(member)),
                Kind::SubPool => self.spawn_pool(state, rng, narrow(member), out),
            }
            if let Some(old) = trigger.take() {
                // One spawn, one despawn: no net count change.
                self.despawn_one(kind, pool_id, old, state, out);
                last_despawned = Some(old);
            }
        }
    }

    /// Picks one not-yet-spawned member: explicitly-chanced members are tried in random order
    /// against a single percent roll (remembering the first eligible as a fallback), then the
    /// equal-chanced members shuffle.
    ///
    /// upstream: `PoolGroup::RollOne`
    fn roll_one(
        &self,
        kind: Kind,
        pool_id: u16,
        trigger_from: Option<u32>,
        state: &PoolState,
        rng: &mut impl Rng,
    ) -> Option<u32> {
        let group = self.pools.get(&pool_id)?.group(kind);
        let eligible = |member: &Member| {
            !state.is_excluded(kind, member.id)
                && (Some(member.id) == trigger_from || !state.is_spawned(kind, member.id))
        };
        let mut fallback = None;
        if !group.explicit.is_empty() {
            let roll: f32 = rng.random_range(0.0..100.0);
            let mut order: Vec<&Member> = group.explicit.iter().collect();
            order.shuffle(rng);
            for member in order {
                if !eligible(member) {
                    continue;
                }
                if fallback.is_none() {
                    fallback = Some(member.id);
                }
                if roll < member.chance {
                    return Some(member.id);
                }
            }
        }
        if !group.equal.is_empty() {
            let mut order: Vec<&Member> = group.equal.iter().collect();
            order.shuffle(rng);
            for member in order {
                if eligible(member) {
                    return Some(member.id);
                }
            }
        }
        fallback
    }

    /// upstream: `PoolGroup::DespawnObject`/`Despawn1Object` for one member.
    fn despawn_one(
        &self,
        kind: Kind,
        pool_id: u16,
        member: u32,
        state: &mut PoolState,
        out: &mut Vec<SpawnChange>,
    ) {
        match kind {
            Kind::Creature => out.push(SpawnChange::DespawnCreature(member)),
            Kind::GameObject => out.push(SpawnChange::DespawnGameObject(member)),
            Kind::SubPool => self.despawn_pool(state, narrow(member), out),
        }
        state.remove_spawn(kind, member, pool_id);
    }
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;

    fn rng() -> StdRng {
        StdRng::seed_from_u64(0x5eed)
    }

    /// A store with one pool of equal-chanced creature members.
    fn store_with_pool(pool_id: u16, max_limit: u32, members: &[u32]) -> PoolStore {
        let mut store = PoolStore::default();
        let mut pool = Pool {
            max_limit,
            ..Pool::default()
        };
        for &id in members {
            pool.creatures.add(Member { id, chance: 0.0 }, max_limit);
            store.creature_pools.insert(id, pool_id);
        }
        store.pools.insert(pool_id, pool);
        store.auto_spawn.push(pool_id);
        store
    }

    #[test]
    fn spawns_up_to_the_limit() {
        // Arrange
        let store = store_with_pool(7, 2, &[10, 11, 12, 13, 14]);
        let mut state = PoolState::default();
        let mut out = Vec::new();

        // Act
        store.spawn_pool(&mut state, &mut rng(), 7, &mut out);

        // Assert
        assert_eq!(out.len(), 2, "exactly max_limit members spawn: {out:?}");
        assert_eq!(state.spawned_count(7), 2);
    }

    #[test]
    fn sole_member_respawns_in_place() {
        // Arrange: one member, spawned, whose timer fired.
        let store = store_with_pool(7, 1, &[10]);
        let mut state = PoolState::default();
        let mut out = Vec::new();
        store.spawn_pool(&mut state, &mut rng(), 7, &mut out);
        out.clear();

        // Act
        store.update_pool_creature(&mut state, &mut rng(), 10, &mut out);

        // Assert
        assert_eq!(out, vec![SpawnChange::RespawnCreature(10)]);
    }

    #[test]
    fn excluded_member_swaps_out_on_reroll() {
        // Arrange: two members, one out; the spawned one becomes excluded (negative event).
        let store = store_with_pool(7, 1, &[10, 11]);
        let mut state = PoolState::default();
        let mut out = Vec::new();
        store.spawn_pool(&mut state, &mut rng(), 7, &mut out);
        let spawned = match out.first() {
            Some(&SpawnChange::SpawnCreature(id)) => id,
            other => panic!("expected a creature spawn, got {other:?}"),
        };
        let replacement = if spawned == 10 { 11 } else { 10 };
        state.exclude_creature(spawned, true);
        out.clear();

        // Act
        store.update_pool_creature(&mut state, &mut rng(), spawned, &mut out);

        // Assert
        assert!(
            out.contains(&SpawnChange::SpawnCreature(replacement))
                && out.contains(&SpawnChange::DespawnCreature(spawned)),
            "the excluded member must swap out: {out:?}"
        );
    }

    #[test]
    fn mother_pool_spawns_one_child() {
        // Arrange: a mother (limit 1) over two child pools with one member each.
        let mut store = PoolStore::default();
        for (child, member) in [(1_u16, 10_u32), (2, 20)] {
            let mut pool = Pool {
                max_limit: 1,
                ..Pool::default()
            };
            pool.creatures.add(
                Member {
                    id: member,
                    chance: 0.0,
                },
                1,
            );
            store.creature_pools.insert(member, child);
            store.pools.insert(child, pool);
            store.mother_pools.insert(child, 9);
        }
        let mut mother = Pool {
            max_limit: 1,
            ..Pool::default()
        };
        mother.pools.add(Member { id: 1, chance: 0.0 }, 1);
        mother.pools.add(Member { id: 2, chance: 0.0 }, 1);
        store.pools.insert(9, mother);
        let mut state = PoolState::default();
        let mut out = Vec::new();

        // Act
        store.spawn_pool(&mut state, &mut rng(), 9, &mut out);

        // Assert: exactly one creature spawned, from exactly one child pool.
        let spawns: Vec<_> = out
            .iter()
            .filter(|change| matches!(change, SpawnChange::SpawnCreature(_)))
            .collect();
        assert_eq!(spawns.len(), 1, "one child pool spawns: {out:?}");
        assert_eq!(state.spawned_count(9), 1);
    }

    #[test]
    fn despawn_pool_clears_all_members() {
        // Arrange
        let store = store_with_pool(7, 3, &[10, 11, 12]);
        let mut state = PoolState::default();
        let mut out = Vec::new();
        store.spawn_pool(&mut state, &mut rng(), 7, &mut out);
        out.clear();

        // Act
        store.despawn_pool(&mut state, 7, &mut out);

        // Assert
        assert_eq!(out.len(), 3, "every spawned member despawns: {out:?}");
        assert_eq!(state.spawned_count(7), 0);
    }

    #[test]
    fn explicit_chance_of_100_always_wins() {
        // Arrange: one certain member, one equal-chanced filler, single-pick pool.
        let mut store = PoolStore::default();
        let mut pool = Pool {
            max_limit: 1,
            ..Pool::default()
        };
        pool.creatures.add(
            Member {
                id: 10,
                chance: 100.0,
            },
            1,
        );
        pool.creatures.add(
            Member {
                id: 11,
                chance: 0.0,
            },
            1,
        );
        store.creature_pools.extend([(10, 7_u16), (11, 7)]);
        store.pools.insert(7, pool);
        let mut state = PoolState::default();
        let mut out = Vec::new();

        // Act
        store.spawn_pool(&mut state, &mut rng(), 7, &mut out);

        // Assert
        assert_eq!(out, vec![SpawnChange::SpawnCreature(10)]);
    }
}
