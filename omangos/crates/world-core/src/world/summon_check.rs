//! `Spell::CheckCast`'s `SPELL_EFFECT_SUMMON_PLAYER` arm, across the map tasks.
//!
//! The arm reads the caster's selection and judges the player it names: online, not the caster,
//! in the caster's group — and, when the caster stands in a dungeon, inside that dungeon's
//! `instance_template` level band, not permanently bound to another copy of it, and admitted by
//! its entrance trigger's lock ladder. Upstream reads all of that off a `Player*` from anywhere in
//! the world. Here the summonee is almost always on another map task, and its binds and the
//! ladder's live-copy rungs are only the registry's to answer, so the arm runs in two halves:
//!
//! * the map half ([`MapState::summon_player_refusal`]) answers what the caster's own task can —
//!   no player caster, no selection, the caster itself, and the whole arm for a summonee this
//!   task holds when the caster is not in a dungeon — and otherwise holds the cast: nothing is
//!   paid, started or channelled while the registry is asked
//!   ([`MapState::hold_cast_for_summon_verdict`]);
//! * the registry half ([`summon_player_verdict`]) asks the summonee's own task for its sheet and
//!   runs the rest; its verdict comes back as `MapCommand::SummonPlayerVerdict`, which fails the
//!   held cast with the arm's reason or re-runs it with the arm granted
//!   ([`MapState::finish_summon_player_check`]).
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5698-5736)

use shared::ObjectGuid;
use tokio::sync::oneshot;

use super::check_cast_effects::EffectRefusal;
use super::{Entity, MapCommand, MapState, area_lock, cast_state};
use crate::entities::{self, InstanceBind};
use crate::spells::CastFailure as Reason;

/// What re-runs a held cast once its verdict is in: the same cast entry with the same inputs.
pub(crate) type SummonResume = Box<dyn FnOnce(&mut MapState) + Send + Sync>;

/// The inputs a creature-path cast held on the summon arm re-runs with.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-cast inputs (the block's TARGET_FLAG_UNIT, TRIGGERED_INSTANT_CAST, \
              TRIGGERED_PET_CAST, TRIGGERED_DO_NOT_PROC, TRIGGERED_IGNORE_CURRENT_CASTED_SPELL, a \
              raw CastSpell), each re-run as it was cast"
)]
pub(crate) struct HeldCreatureCast {
    /// The unit the cast names, or its caster for a cast that names none.
    pub(crate) target: ObjectGuid,
    /// Whether the block names [`Self::target`] (`TARGET_FLAG_UNIT`): false for a
    /// `CastSpell(nullptr, …)`.
    pub(crate) named: bool,
    /// `TRIGGERED_INSTANT_CAST`.
    pub(crate) instant: bool,
    /// `TRIGGERED_PET_CAST`.
    pub(crate) pet_cast: bool,
    /// `TRIGGERED_DO_NOT_PROC`.
    pub(crate) do_not_proc: bool,
    /// `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL`: the re-run takes no cast slot either.
    pub(crate) ignore_current_cast: bool,
    /// A raw `Unit::CastSpell` rather than a `DoCastSpellIfCan`: the re-run takes the cast slot
    /// over as the first run would have.
    pub(crate) raw_cast: bool,
    /// `TRIGGERED_HIDE_CAST_IN_COMBAT_LOG`.
    pub(crate) hide_in_combat_log: bool,
    /// `TRIGGERED_IGNORE_HIT_CALCULATION`.
    pub(crate) ignore_hit: bool,
    /// `TRIGGERED_IGNORE_COSTS`.
    pub(crate) ignore_costs: bool,
    /// `TRIGGERED_IGNORE_GCD`.
    pub(crate) ignore_gcd: bool,
    /// `TRIGGERED_IGNORE_COOLDOWNS`.
    pub(crate) ignore_cooldowns: bool,
    /// The cast's destination and source.
    pub(crate) points: super::cast_source::CastPoints,
    /// The spell it is cast from (`triggeredBy`). upstream: `Spell::m_triggeredBySpellInfo`
    pub(crate) triggered_by: Option<u32>,
}

/// A caster's cast that is waiting on, or has just been granted, the summon arm's verdict.
pub(crate) struct SummonCheck {
    /// The spell held.
    pub(crate) spell: u32,
    /// The summonee the verdict is about: the caster's selection when the arm ran.
    pub(crate) target: ObjectGuid,
    /// Waiting, or granted for the one re-run the verdict allows.
    pub(crate) state: SummonCheckState,
}

/// Where a [`SummonCheck`] stands.
pub(crate) enum SummonCheckState {
    /// The registry has been asked; the cast re-runs through this when it answers `Ok`.
    Pending(SummonResume),
    /// The registry answered `Ok`: the next pass of the arm for this spell and summonee lets the
    /// cast through, once.
    Granted,
}

impl MapState {
    /// The `SPELL_EFFECT_SUMMON_PLAYER` arm: `None` lets the cast on, a refusal fails it, and
    /// [`EffectRefusal::AwaitSummonVerdict`] asks the caller to hold it for the registry.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5698-5736)
    pub(super) fn summon_player_refusal(
        &mut self,
        caster: ObjectGuid,
        spell: u32,
    ) -> Option<EffectRefusal> {
        // `if (m_caster->GetTypeId() != TYPEID_PLAYER) return SPELL_FAILED_BAD_TARGETS;`
        if !matches!(self.sim.map.get(caster), Some(Entity::Player(_))) {
            return Some(Reason::BAD_TARGETS.into());
        }
        // `if (!caster->GetSelectionGuid()) return SPELL_FAILED_BAD_TARGETS;`
        let Some(&target) = self
            .sim
            .selections
            .get(&caster)
            .filter(|target| !target.is_empty())
        else {
            return Some(Reason::BAD_TARGETS.into());
        };
        // The registry already let this very summon through: the held cast is re-running.
        if self
            .sim
            .cast
            .summon_checks
            .get(&caster)
            .is_some_and(|check| {
                check.spell == spell
                    && check.target == target
                    && matches!(check.state, SummonCheckState::Granted)
            })
        {
            self.sim.cast.summon_checks.remove(&caster);
            return None;
        }
        // `if (!target || caster == target || !target->IsInGroup(m_caster))`
        if target == caster {
            return Some(Reason::BAD_TARGETS.into());
        }
        // Outside a dungeon a summonee this task holds is answered here: it is online, and the
        // group roster this task keeps says whether it shares the caster's group. Everything else —
        // a summonee elsewhere, or any summonee into a dungeon (its binds and the entrance ladder)
        // — is the registry's to judge.
        if !self.map_is_dungeon() && matches!(self.sim.map.get(target), Some(Entity::Player(_))) {
            return (!self.in_same_group(target, caster)).then_some(Reason::BAD_TARGETS.into());
        }
        Some(EffectRefusal::AwaitSummonVerdict(target))
    }

    /// Holds `caster`'s cast of `spell` on the summon arm's verdict about `target`: records how to
    /// re-run it, and asks the registry. The map task never waits on the registry — the registry
    /// waits on the summonee's task for its sheet, which may be this one — so the verdict is
    /// posted back as `MapCommand::SummonPlayerVerdict`. A newer hold by the same caster replaces
    /// this one, and the older verdict then finds nothing to answer.
    pub(super) fn hold_cast_for_summon_verdict(
        &mut self,
        caster: ObjectGuid,
        spell: u32,
        target: ObjectGuid,
        resume: SummonResume,
    ) {
        self.sim.cast.summon_checks.insert(
            caster,
            SummonCheck {
                spell,
                target,
                state: SummonCheckState::Pending(resume),
            },
        );
        let (reply, verdict) = oneshot::channel();
        self.sim
            .script_services
            .world
            .summon_player_check(caster, self.sim.map_id, target, reply);
        let tx = self.sim.self_tx.clone();
        tokio::spawn(async move {
            if let Ok(verdict) = verdict.await {
                let _ = tx.send(MapCommand::SummonPlayerVerdict {
                    caster,
                    spell,
                    target,
                    verdict,
                });
            } else {
                tracing::warn!(?caster, spell, "the registry dropped a summon-player check");
            }
        });
    }

    /// Holds a creature-path cast (a scripted cast whose caster is a player) on the summon arm's
    /// verdict: the cast re-runs with the same inputs once the registry answers, and a refusal it
    /// meets then is the caster's cast result.
    pub(super) fn hold_creature_cast_for_summon_verdict(
        &mut self,
        caster: ObjectGuid,
        spell: u32,
        summonee: ObjectGuid,
        held: HeldCreatureCast,
    ) {
        self.hold_cast_for_summon_verdict(
            caster,
            spell,
            summonee,
            Box::new(move |world: &mut MapState| {
                world.sim.cast.next_do_not_proc = held.do_not_proc;
                world.sim.cast.next_ignore_current_cast = held.ignore_current_cast;
                world.sim.cast.next_raw_cast = held.raw_cast;
                world.sim.cast.next_hide_in_combat_log = held.hide_in_combat_log;
                world.sim.cast.ignore_hit_calculation = held.ignore_hit;
                world.sim.cast.next_ignore_costs = held.ignore_costs;
                world.sim.cast.next_ignore_gcd = held.ignore_gcd;
                world.sim.cast.next_ignore_cooldowns = held.ignore_cooldowns;
                world.sim.cast.next_triggered_by = held.triggered_by;
                if held.named {
                    cast_state::mark_next_cast_at_unit(world);
                } else {
                    cast_state::mark_next_cast_untargeted(world);
                }
                let started = world.start_creature_cast_at(
                    caster,
                    spell,
                    held.target,
                    tokio::time::Instant::now(),
                    held.instant,
                    held.pet_cast,
                    held.points,
                );
                if let Err(reason) = started {
                    cast_state::send_cast_failure(world, caster, spell, reason, 0);
                }
            }),
        );
    }

    /// The registry's verdict on a held summon: a refusal fails the cast with the arm's reason
    /// (`SendCastResult`), `None` re-runs it with the arm granted. A verdict about a cast this
    /// caster no longer holds — replaced by a newer one, or the caster gone — is dropped.
    pub(super) fn finish_summon_player_check(
        &mut self,
        caster: ObjectGuid,
        spell: u32,
        target: ObjectGuid,
        verdict: Option<Reason>,
    ) {
        let Some(check) = self.sim.cast.summon_checks.remove(&caster) else {
            return;
        };
        if check.spell != spell || check.target != target {
            self.sim.cast.summon_checks.insert(caster, check);
            return;
        }
        let SummonCheckState::Pending(resume) = check.state else {
            return;
        };
        if self.sim.map.get(caster).is_none() {
            return;
        }
        if let Some(reason) = verdict {
            cast_state::send_cast_failure(self, caster, spell, reason, 0);
            return;
        }
        self.sim.cast.summon_checks.insert(
            caster,
            SummonCheck {
                spell,
                target,
                state: SummonCheckState::Granted,
            },
        );
        resume(self);
        // A re-run refused before it reached the arm leaves the grant unspent; it must not let a
        // later cast through.
        if self
            .sim
            .cast
            .summon_checks
            .get(&caster)
            .is_some_and(|check| matches!(check.state, SummonCheckState::Granted))
        {
            self.sim.cast.summon_checks.remove(&caster);
        }
    }
}

/// The level rungs of the arm, for a caster in a dungeon whose `instance_template` row is
/// `template` (`None`: the map has none): `TARGET_NOT_IN_INSTANCE` without one, `LOWLEVEL` below
/// its `levelMin`, `HIGHLEVEL` above a non-zero `levelMax`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5715-5722)
pub(crate) fn summon_level_rungs(
    template: Option<&entities::InstanceTemplate>,
    target_level: u8,
) -> Option<Reason> {
    let Some(template) = template else {
        return Some(Reason::TARGET_NOT_IN_INSTANCE);
    };
    if template.level_min > target_level {
        return Some(Reason::LOWLEVEL);
    }
    if template.level_max != 0 && template.level_max < target_level {
        return Some(Reason::HIGHLEVEL);
    }
    None
}

/// The bind rung of the arm: `UNKNOWN` when the summonee holds a PERMANENT bind to the caster's
/// dungeon that names another copy than the caster's own bind does — only when both hold one.
/// "TODO: Error was added in TBC maybe wrong" — upstream's reason, kept.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5724-5728)
pub(crate) fn summon_bind_rung(
    target_bind: Option<InstanceBind>,
    caster_bind: Option<InstanceBind>,
) -> Option<Reason> {
    match (target_bind, caster_bind) {
        (Some((target_copy, true)), Some((caster_copy, _))) if target_copy != caster_copy => {
            Some(Reason::UNKNOWN)
        }
        _ => None,
    }
}

/// The registry half of the arm for `caster` (on `map`) summoning `target`: online, grouped with
/// the caster, and — when `map` is a dungeon — the level and bind rungs and the entrance trigger's
/// lock ladder, read off the summonee's sheet as its own map task holds it. `None` admits the
/// summon. `ctx.game_master` is the summonee's GM mode.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5705-5735)
pub(crate) async fn summon_player_verdict(
    ctx: &area_lock::LoginLockContext<'_>,
    caster: ObjectGuid,
    map: u32,
    target: ObjectGuid,
) -> Option<Reason> {
    // `Player* target = sObjectMgr.GetPlayer(...)`: online anywhere.
    let Some(online) = ctx.online.get(&target) else {
        return Some(Reason::BAD_TARGETS);
    };
    // `caster == target || !target->IsInGroup(m_caster)`.
    let group = ctx.groups.group_id_of(target);
    if caster == target || group.is_none() || group != ctx.groups.group_id_of(caster) {
        return Some(Reason::BAD_TARGETS);
    }
    // `if (map->IsDungeon())`.
    if !super::instance::map_is_dungeon(ctx.dbc, map) {
        return None;
    }
    let template = ctx.instance_templates.get(&map);
    if template.is_none() {
        return summon_level_rungs(None, 0);
    }
    // The summonee's sheet, from the task that holds it. One that left the world between the
    // directory read and the question is upstream's null `GetPlayer`.
    let sheet = match ctx.maps.get(&(online.map_id, online.instance_id)) {
        Some(handle) => {
            let (reply, rx) = oneshot::channel();
            handle.player_sheet(target, reply);
            rx.await.ok().flatten()
        }
        None => None,
    };
    let Some(sheet) = sheet else {
        return Some(Reason::BAD_TARGETS);
    };
    let now = super::now_unix();
    let bind = |who: ObjectGuid| async move {
        entities::character_bind_for_map(ctx.pool, who.counter(), map, now)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, map, "instance bind lookup failed on the summon check");
                None
            })
    };
    if let Some(reason) = summon_level_rungs(template, sheet.level) {
        return Some(reason);
    }
    // `target->GetBoundInstance(mapId)` / `caster->GetBoundInstance(mapId)`: their own binds.
    if let Some(reason) = summon_bind_rung(bind(target).await, bind(caster).await) {
        return Some(reason);
    }
    // `if (AREA_LOCKSTATUS_OK != target->GetAreaTriggerLockStatus(at, miscRequirement))`
    // "TODO: Verify this result" — upstream's reason, kept.
    if let Some(at) = ctx.map_entrance_triggers.get(&map)
        && area_lock::lock_status_at(ctx, &sheet, at, false).await != area_lock::AreaLockStatus::Ok
    {
        return Some(Reason::BAD_TARGETS);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(level_min: u8, level_max: u8) -> entities::InstanceTemplate {
        entities::InstanceTemplate {
            parent: 0,
            level_min,
            level_max,
            max_players: 5,
            reset_delay: 0,
            ghost_entrance: entities::Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
        }
    }

    /// The dungeon rungs in upstream's order: no template, then the level band (a `levelMax` of 0
    /// is no cap), then a permanent bind of the summonee's to another copy than the caster's —
    /// which needs both binds, and only the summonee's permanence.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5715-5728)
    #[test]
    fn the_dungeon_rungs_read_as_upstreams() {
        let band = template(55, 60);
        assert_eq!(
            summon_level_rungs(None, 60),
            Some(Reason::TARGET_NOT_IN_INSTANCE)
        );
        assert_eq!(summon_level_rungs(Some(&band), 54), Some(Reason::LOWLEVEL));
        assert_eq!(summon_level_rungs(Some(&band), 61), Some(Reason::HIGHLEVEL));
        assert_eq!(summon_level_rungs(Some(&band), 55), None);
        assert_eq!(summon_level_rungs(Some(&template(10, 0)), 60), None);
        assert_eq!(
            summon_bind_rung(Some((7, true)), Some((8, false))),
            Some(Reason::UNKNOWN)
        );
        assert_eq!(
            summon_bind_rung(Some((7, false)), Some((8, true))),
            None,
            "a temporary bind of the summonee's never refuses"
        );
        assert_eq!(
            summon_bind_rung(Some((7, true)), None),
            None,
            "a caster with no bind compares nothing"
        );
        assert_eq!(summon_bind_rung(Some((7, true)), Some((7, true))), None);
    }

    /// The registry half, short of the database: an offline summonee and one outside the caster's
    /// group are `BAD_TARGETS`; a grouped one is admitted outright to a continent; into a dungeon
    /// with no `instance_template` row it is `TARGET_NOT_IN_INSTANCE`, and below the dungeon's
    /// level band `LOWLEVEL` — read off the sheet the summonee's own map task hands over, before
    /// any bind is looked up.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5705-5722)
    #[tokio::test]
    async fn the_registry_judges_the_summonee_where_it_stands() {
        use std::collections::HashMap;

        use shared::HighGuid;

        use crate::groups::GroupRegistry;
        use crate::world::{MapHandle, MapTickStats, OnlinePlayer};

        const CONTINENT: u32 = 0;
        const DUNGEON: u32 = 289;
        const UNLISTED_DUNGEON: u32 = 290;
        let guid = |counter| ObjectGuid::from_high_counter(HighGuid::Player, counter);
        let (warlock, friend, stranger, absent) = (guid(1), guid(2), guid(3), guid(4));
        let mut groups = GroupRegistry::default();
        groups.invite(warlock, "Warlock", friend);
        groups.accept(friend, "Friend");
        let mut online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::new();
        for who in [warlock, friend, stranger] {
            let (session, _rx) = crate::session_channel::session_channel(0, "client");
            online.insert(who, online_on_continent(session));
        }
        // The summonee's map task: answers its sheet, a level-40 character.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut maps = HashMap::new();
        maps.insert(
            (CONTINENT, 0),
            MapHandle {
                tx,
                tick_stats: MapTickStats::default(),
            },
        );
        tokio::spawn(async move {
            while let Some(command) = rx.recv().await {
                if let MapCommand::PlayerSheet { player, reply } = command {
                    let mut sheet = entities::Player::test_dummy();
                    sheet.guid = player;
                    sheet.level = 40;
                    let _ = reply.send(Some(Box::new(sheet)));
                }
            }
        });
        let mut dbc = dbc::Dbc::empty();
        dbc.push_map(DUNGEON, 1, false);
        dbc.push_map(UNLISTED_DUNGEON, 1, false);
        let config = crate::config::ServerConfig::default();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://harness:harness@127.0.0.1:1/harness")
            .expect("a lazy pool never dials");
        let instance_templates = HashMap::from([(DUNGEON, template(45, 60))]);
        let triggers = HashMap::new();
        let ctx = area_lock::LoginLockContext {
            pool: &pool,
            dbc: &dbc,
            config: &config,
            groups: &groups,
            game_master: false,
            map_entrance_triggers: &triggers,
            go_back_triggers: &triggers,
            instance_templates: &instance_templates,
            online: &online,
            maps: &maps,
        };

        assert_eq!(
            summon_player_verdict(&ctx, warlock, CONTINENT, absent).await,
            Some(Reason::BAD_TARGETS),
            "offline"
        );
        assert_eq!(
            summon_player_verdict(&ctx, warlock, CONTINENT, stranger).await,
            Some(Reason::BAD_TARGETS),
            "not in the caster's group"
        );
        assert_eq!(
            summon_player_verdict(&ctx, warlock, CONTINENT, friend).await,
            None
        );
        assert_eq!(
            summon_player_verdict(&ctx, warlock, UNLISTED_DUNGEON, friend).await,
            Some(Reason::TARGET_NOT_IN_INSTANCE)
        );
        assert_eq!(
            summon_player_verdict(&ctx, warlock, DUNGEON, friend).await,
            Some(Reason::LOWLEVEL)
        );
    }

    /// A directory entry standing on the continent.
    fn online_on_continent(
        session: crate::session_channel::SessionSender,
    ) -> crate::world::OnlinePlayer {
        crate::world::OnlinePlayer {
            name: "Member".to_owned(),
            alliance: true,
            session,
            away: None,
            gm_level: 0,
            gm_mode: false,
            taxi_cheat: false,
            gm_invisible: false,
            unkillable: false,
            auction_access_mode: 0,
            recall_point: None,
            gm_chat: false,
            accept_whispers: true,
            accept_tickets: false,
            whisper_restriction: false,
            party_stats: crate::groups::PartyStats::default(),
            race: 1,
            class: 9,
            lfg_talent_tab: 0,
            account_id: 1,
            friends: Vec::new(),
            ignores: Vec::new(),
            map_id: 0,
            instance_id: 0,
            is_bot: false,
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            guild_id: 0,
            locale: crate::locales::DEFAULT_LOCALE,
        }
    }
}
