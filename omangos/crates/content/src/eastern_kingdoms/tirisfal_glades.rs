//! Tirisfal Glades: the Brill mausoleum (using the trigger/door rouses Ulag the Cleaver) and
//! Calvin Montague (a Bartleby-style brawl for "A Rogue's Deal", quest 590).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/tirisfal_glades.cpp`
//! [`go_mausoleum_door`], [`go_mausoleum_trigger`], [`npc_calvin_montagueAI`].

use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GoUseScript};
use world_core::world::{
    EventCtx, ScriptCtx, TEMPFACTION_RESTORE_COMBAT_STOP, TEMPFACTION_RESTORE_RESPAWN, TempSpawn,
};

// ───────────────────────────── the mausoleum ─────────────────────────────

/// Ulag the Cleaver. upstream: `QUEST_ULAG` / `NPC_ULAG`.
const QUEST_ULAG: u32 = 1819;
const NPC_ULAG: u32 = 6390;
/// The paired objects. upstream: `GO_TRIGGER` / `GO_DOOR`.
const GO_TRIGGER: u32 = 104_593;
const GO_DOOR: u32 = 176_594;
/// Where Ulag rises. upstream: the `SummonCreature` coordinates.
const ULAG_SPAWN: (f32, f32, f32, f32) = (2_390.26, 336.47, 40.01, 2.26);
const ULAG_DESPAWN_MS: u32 = 300_000;
/// `GO_STATE_ACTIVE` (open) / `_READY` (closed). upstream: SharedDefines.h.
const GO_STATE_ACTIVE: u8 = 0;
const GO_STATE_READY: u8 = 1;
/// `GO_FLAG_INTERACT_COND` — cleared to allow the door to open. upstream: SharedDefines.h.
const GO_FLAG_INTERACT_COND: u32 = 0x0000_0004;

/// upstream: `go_mausoleum_door` — disturbing the door arms the trigger and summons Ulag.
pub struct GoMausoleumDoor;

impl GoUseScript for GoMausoleumDoor {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.quest_incomplete(ctx.source(), QUEST_ULAG)
            && let Some(trigger) = ctx.nearest_gameobject_guid(GO_TRIGGER, 30.0)
        {
            ctx.set_go_state(trigger, GO_STATE_READY);
            ctx.summon_at(
                NPC_ULAG,
                ULAG_SPAWN,
                TempSpawn::timed_ooc_or_dead(ULAG_DESPAWN_MS),
                None,
                None,
            );
        }
        false
    }
}

/// upstream: `go_mausoleum_trigger` — the trigger opens the mausoleum door.
pub struct GoMausoleumTrigger;

impl GoUseScript for GoMausoleumTrigger {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.quest_incomplete(ctx.source(), QUEST_ULAG)
            && let Some(door) = ctx.nearest_gameobject_guid(GO_DOOR, 30.0)
        {
            ctx.set_go_state(ctx.target(), GO_STATE_ACTIVE);
            ctx.set_go_flag(door, GO_FLAG_INTERACT_COND, false);
            return true;
        }
        false
    }
}

// ───────────────────────────── npc_calvin_montague ─────────────────────────────

/// A Rogue's Deal — `quest_template.title` checked by number in `vanilla`. upstream: `QUEST_590`.
const QUEST_ROGUES_DEAL: u32 = 590;
/// upstream: `SPELL_DRINK_SD` / `SAY_COMPLETE` / `FACTION_HOSTILE`.
const SPELL_DRINK: u32 = 2639;
const SAY_COMPLETE: i32 = -1_000_356;
const FACTION_HOSTILE: u32 = 168;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// `REACT_PASSIVE` / `REACT_AGGRESSIVE`. upstream: CreatureAI.h.
const REACT_PASSIVE: u8 = 0;
const REACT_AGGRESSIVE: u8 = 2;
/// The countdown to the first outro line, armed on reset and never re-armed by a later hit.
/// upstream: `m_uiPhaseTimer = 5000` in `Reset`.
const CALVIN_PHASE_FIRST_MS: u32 = 5000;

/// Whether a hit of `damage` ends the brawl: it would overshoot his pool, or leave him under 15%
/// of it. Both reads are the PRE-hit pool, as upstream's are — `Unit::DealDamageMods` runs ahead of
/// `Unit::DealDamage` — and the threshold is upstream's *integer* percentage, so a blow leaving him
/// at exactly 15% does not end it. (`max_health` is floored at 1: upstream divides by
/// `GetMaxHealth()` unguarded, which is never 0 for a spawned creature.)
///
/// upstream: `npc_calvin_montagueAI::DamageTaken`'s `damage > m_creature->GetHealth() ||
/// ((m_creature->GetHealth() - damage) * 100 / m_creature->GetMaxHealth() < 15)`.
fn calvin_yields(damage: u32, health: u32, max_health: u32) -> bool {
    damage > health || u64::from(health - damage) * 100 / u64::from(max_health.max(1)) < 15
}

/// upstream: `npc_calvin_montagueAI` — accepting the quest makes the surly miner attackable; the
/// blow that would take him under 15% is clamped to leave him on 1 HP, and he concedes, drinks
/// himself stupid, and completes the quest.
#[derive(Default)]
pub struct CalvinMontagueAi {
    player: Option<ObjectGuid>,
    /// The post-yield outro phase (0 = still fighting). upstream: `m_uiPhase`.
    phase: u32,
    phase_ms: u32,
}

impl CreatureScript for CalvinMontagueAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.player = None;
        self.phase = 0;
        self.phase_ms = CALVIN_PHASE_FIRST_MS;
        // The yield's passivity ends with the brawl. upstream: `SetReactState(REACT_AGGRESSIVE)`.
        ctx.set_react_state(REACT_AGGRESSIVE);
        // Untouchable until the quest is taken. upstream: SetImmuneToPlayer(true).
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest == QUEST_ROGUES_DEAL {
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            ctx.set_faction_temporary(
                FACTION_HOSTILE,
                TEMPFACTION_RESTORE_COMBAT_STOP | TEMPFACTION_RESTORE_RESPAWN,
            );
            ctx.attack(player);
        }
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, dealer: ObjectGuid, amount: &mut u32) {
        let health = ctx.health();
        let me = ctx.me();
        if !calvin_yields(*amount, health, ctx.creature_max_health(me)) {
            return;
        }
        // The blow is clamped to leave him standing on 1 HP — he concedes, he does not die.
        // upstream: `damage = std::min(damage, m_creature->GetHealth() - 1);`
        *amount = (*amount).min(health.saturating_sub(1));
        ctx.stop_combat();
        ctx.set_react_state(REACT_PASSIVE);
        // Re-entrant exactly as upstream: another hit while the outro runs sets the phase back to
        // its first step (the timer, armed only by `Reset`, is deliberately left alone).
        self.phase = 1;
        // Credit goes to whoever landed the blow, not to whoever took the quest.
        // upstream: `if (dealer && dealer->GetTypeId() == TYPEID_PLAYER) m_playerGuid = ...`.
        if dealer.is_player() {
            self.player = Some(dealer);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.phase != 0 {
            if self.phase_ms > diff {
                self.phase_ms -= diff;
                return;
            }
            self.phase_ms = 7500;
            match self.phase {
                1 => {
                    ctx.script_text(SAY_COMPLETE, None);
                    self.phase = 2;
                }
                2 => {
                    if let Some(player) = self.player {
                        // Solo credit: upstream is `AreaExploredOrEventHappens(QUEST_590)`, not
                        // the group fan-out (which Slim's own dialogue script does use).
                        ctx.quest_explored(player, QUEST_ROGUES_DEAL);
                    }
                    // upstream: `m_creature->CastSpell(m_creature, SPELL_DRINK_SD, …)`.
                    ctx.cast_triggered_at_self(SPELL_DRINK);
                    self.phase = 3;
                }
                _ => {
                    self.phase = 0;
                    ctx.stop_combat();
                    self.reset(ctx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The brawl's end is decided inside the hit, on the PRE-hit pool, by upstream's *integer*
    /// percentage — not by a float poll on the next tick.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/tirisfal_glades.cpp`
    /// `npc_calvin_montagueAI::DamageTaken`
    #[test]
    fn calvin_yields_on_the_upstream_integer_threshold() {
        // `damage > GetHealth()` — a blow that overshoots his pool ends the brawl.
        assert!(super::calvin_yields(101, 100, 200));
        // A blow for exactly his remaining health is caught by the second arm (post-hit pool 0),
        // unlike Hendel's, whose test is only the strict `>`.
        assert!(super::calvin_yields(100, 100, 200));
        // `(GetHealth() - damage) * 100 / GetMaxHealth() < 15` truncates: 30/200 is 15 exactly,
        // which is NOT below 15, so the brawl goes on...
        assert!(!super::calvin_yields(70, 100, 200));
        // ...and one more point of damage (29/200 = 14) ends it.
        assert!(super::calvin_yields(71, 100, 200));
        // An untouched miner is nowhere near yielding.
        assert!(!super::calvin_yields(0, 200, 200));
    }

    /// The yield leaves him passive, and only his `Reset` makes him aggressive again — so the next
    /// player to take the quest is attacked, not ignored.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/tirisfal_glades.cpp`
    /// `npc_calvin_montagueAI::Reset` (`SetReactState(REACT_AGGRESSIVE)`) and
    /// `QuestAccept_npc_calvin_montague` (`AI()->AttackStart(pPlayer)`)
    #[tokio::test]
    async fn calvin_fights_the_next_quester_after_yielding_once() {
        use world_core::world::testkit::ScriptHarness;

        // Arrange: Calvin yields to a first quester and evades home.
        let mut map = ScriptHarness::new();
        let first = map.spawn_player();
        let second = map.spawn_player();
        let calvin = map.spawn_scripted(6784, Box::new(super::CalvinMontagueAi::default()), |c| {
            c.health = 1000;
            c.max_health = 1000;
        });
        map.dispatch(calvin, |script, ctx| {
            let mut amount = 990;
            script.damage_taken(ctx, first, &mut amount);
        });
        assert_eq!(map.react_state(calvin), 0, "the yield holds him passive");
        map.evade(calvin);

        // Act
        map.dispatch(calvin, |script, ctx| {
            script.on_quest_accept(ctx, second, super::QUEST_ROGUES_DEAL);
        });

        // Assert
        assert_eq!(map.react_state(calvin), 2, "his reset made him aggressive");
        assert!(map.in_combat(calvin), "he attacks the new quester");
    }
}
