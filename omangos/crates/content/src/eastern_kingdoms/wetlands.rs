//! Wetlands escorts: Tapoke "Slim" Jahn (the Missing Diplomat chase — he turns on the
//! player, then surrenders and confesses). The quest is accepted from **Mikhail**, who pokes
//! Slim (a separate creature) into starting the escort.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/wetlands.cpp`
//! [`npc_tapoke_slim_jahnAI`] + [`QuestAccept_npc_mikhail`].

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{
    EscortStart, ScriptCtx, TEMPFACTION_RESTORE_COMBAT_STOP, TEMPFACTION_RESTORE_RESPAWN, TempSpawn,
};

/// The Missing Diplomat (part 11). upstream: `QUEST_MISSING_DIPLOMAT11`.
const QUEST_MISSING_DIPLOMAT11: u32 = 1249;
/// upstream: the `SAY_SLIM_*` / `SAY_FRIEND_*` `script_texts`.
const SAY_SLIM_AGGRO: i32 = -1_000_977;
const SAY_SLIM_DEFEAT: i32 = -1_000_978;
const SAY_FRIEND_DEFEAT: i32 = -1_000_979;
const SAY_SLIM_NOTES: i32 = -1_000_980;
/// Slim himself — the escortee. upstream: `NPC_TAPOKE_SLIM_JAHN`.
const NPC_TAPOKE_SLIM_JAHN: u32 = 4962;
/// The thug he calls in. upstream: `NPC_SLIMS_FRIEND` (summoned by `SPELL_CALL_FRIENDS`
/// 16457 — the summon stands in for the cast here).
const NPC_SLIMS_FRIEND: u32 = 4971;
/// `GetClosestCreatureWithEntry` search radius from Mikhail. upstream: the `25.0f` literal.
const SLIM_SEARCH_RANGE: f32 = 25.0;
/// His stealth, dropped when he turns hostile. upstream: `SPELL_STEALTH`.
const SPELL_STEALTH: u32 = 1785;
/// The hostile faction he flips to at the ambush point. upstream: `FACTION_ENEMY`.
const FACTION_ENEMY: u32 = 168;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// `REACT_PASSIVE` / `_AGGRESSIVE`. upstream: CreatureAI.h.
const REACT_PASSIVE: u8 = 0;
const REACT_AGGRESSIVE: u8 = 2;
/// He surrenders at this health. upstream: the `GetHealthPercent() < 20.0f` check.
const SLIM_YIELD_PCT: f32 = 0.20;
/// How long his thug lingers after its send-off line. upstream: `pFriend->ForcedDespawn(1000)`.
const FRIEND_DESPAWN_MS: u32 = 1000;
/// Search radius for the thug he summoned, standing in for upstream's guardian-pet lookup.
const FRIEND_SEARCH_RANGE: f32 = 100.0;
/// The lead-in before the confession's first line, standing in for the evade walk home that
/// upstream hangs it on. upstream: `JustReachedHome` → `StartNextDialogueText(SAY_SLIM_DEFEAT)`.
const DIALOGUE_HOME_MS: u32 = 1000;

/// Whether a hit of `damage` makes Slim throw in the towel: he is already under a fifth of his
/// pool, or the blow would kill him. Note the first arm reads the **current** pool (upstream does
/// not subtract the pending damage from it, unlike Calvin's and Bartleby's tests). The second arm
/// is `>=`, not upstream's strict `>`: `DealDamage` kills on `health <= damage`, so a blow exactly
/// equal to what is left is lethal, and above a fifth of his pool upstream let it kill him instead
/// of yielding — fixed here, see `UPSTREAM_BUGS.md` (an exactly-lethal blow slips past a surrender
/// check).
///
/// upstream: `npc_tapoke_slim_jahnAI::DamageTaken`'s
/// `m_creature->GetHealthPercent() < 20.0f || damage > m_creature->GetHealth()`.
fn slim_yields(damage: u32, health: u32, health_pct: f32) -> bool {
    health_pct < SLIM_YIELD_PCT || damage >= health
}

/// upstream: `npc_tapoke_slim_jahnAI` — Slim leads the player on, turns hostile at the
/// ambush point (calling in a thug), and surrenders near death to confess. Adaptation: the
/// confession starts on a short timer after the surrender rather than on `JustReachedHome`,
/// since the evade walk home has no arrival hook here.
#[derive(Default)]
pub struct TapokeSlimJahnAi {
    /// His thug is out. upstream: `m_bFriendSummoned`.
    friend_summoned: bool,
    /// He has surrendered. upstream: `m_bEventComplete`.
    yielded: bool,
    /// The confession dialogue position (0 = idle). upstream: the `DialogueHelper` state.
    dialogue: u32,
    /// Counts down to the next confession line.
    dialogue_ms: u32,
}

impl CreatureScript for TapokeSlimJahnAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — hidden, passive, untouchable until the ambush.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.set_react_state(REACT_PASSIVE);
        if !ctx.is_escorting() {
            self.friend_summoned = false;
            self.yielded = false;
            self.dialogue = 0;
            self.dialogue_ms = 0;
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — call in the thug (attacks the player), once.
        if ctx.is_escorting() && !self.friend_summoned {
            let here = ctx.position();
            let player = ctx.escort_player();
            ctx.summon_at(NPC_SLIMS_FRIEND, here, TempSpawn::dead(), player, None);
            ctx.script_text(SAY_SLIM_AGGRO, None);
            self.friend_summoned = true;
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached. (The escort is started by Mikhail's quest-accept, not Slim's
        // — Mikhail is the quest giver; see `MikhailAi`.)
        match point_id {
            3 => {
                // The ambush: drop stealth, turn hostile, become attackable.
                // upstream: WaypointReached case 3.
                ctx.set_escort_run(true);
                ctx.remove_aura(SPELL_STEALTH);
                ctx.set_faction_temporary(
                    FACTION_ENEMY,
                    TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_RESTORE_COMBAT_STOP,
                );
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
                ctx.set_react_state(REACT_AGGRESSIVE);
            }
            7 => {
                // He reached the escape point: the quest fails.
                if let Some(player) = ctx.escort_player() {
                    ctx.fail_quest(player, QUEST_MISSING_DIPLOMAT11);
                }
                ctx.end_escort();
                ctx.despawn();
            }
            _ => {}
        }
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, amount: &mut u32) {
        // upstream: DamageTaken — nothing happens outside the escort.
        if !ctx.is_escorting() {
            return;
        }
        let health = ctx.health();
        // The `yielded` half of the guard is ours, not upstream's: upstream re-runs this block on
        // every later hit but only *starts* the confession from `JustReachedHome`, so re-entry is
        // harmless there and would restart the dialogue here.
        if self.yielded || !slim_yields(*amount, health, ctx.health_pct()) {
            return;
        }
        self.yielded = true;
        // The thug speaks its own send-off and follows him out a second later.
        // upstream: `if (Pet* pFriend = FindGuardianWithEntry(NPC_SLIMS_FRIEND))
        // { DoScriptText(SAY_FRIEND_DEFEAT, pFriend); pFriend->ForcedDespawn(1000); }`.
        if let Some(friend) = ctx.nearest_creature(NPC_SLIMS_FRIEND, FRIEND_SEARCH_RANGE) {
            ctx.creature_text(friend, SAY_FRIEND_DEFEAT, None);
            ctx.despawn_creature_after(friend, FRIEND_DESPAWN_MS);
        }
        // The blow is clamped to leave him standing on 1 HP — he surrenders, he does not die.
        // upstream: `damage = std::min(damage, m_creature->GetHealth() - 1);`
        *amount = (*amount).min(health.saturating_sub(1));
        ctx.set_escort_paused(true);
        ctx.enter_evade();
        self.dialogue = 1;
        self.dialogue_ms = DIALOGUE_HOME_MS;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The confession dialogue after the surrender.
        if self.dialogue == 0 || ctx.victim().is_some() {
            return;
        }
        if self.dialogue_ms > diff {
            self.dialogue_ms -= diff;
            return;
        }
        match self.dialogue {
            1 => {
                ctx.script_text(SAY_SLIM_DEFEAT, None);
                self.dialogue = 2;
                self.dialogue_ms = 4000;
            }
            2 => {
                ctx.script_text(SAY_SLIM_NOTES, None);
                self.dialogue = 3;
                self.dialogue_ms = 7000;
            }
            _ => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_MISSING_DIPLOMAT11);
                }
                ctx.end_escort();
                ctx.despawn();
                self.dialogue = 0;
            }
        }
    }
}

/// upstream: `QuestAccept_npc_mikhail` — Mikhail is the quest giver for the Missing Diplomat (11).
/// On accept he finds the nearby (stealthed) Slim, re-stealths him, and starts *Slim's* escort with
/// the player. Without this the ported `TapokeSlimJahnAi` never fires: the quest-accept dispatch
/// reaches the giver (Mikhail, 4963), not the escortee (Slim, 4962).
pub struct MikhailAi;

impl CreatureScript for MikhailAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → find Slim, cast Stealth on him, SendAIEvent(START_ESCORT).
        if quest != QUEST_MISSING_DIPLOMAT11 {
            return;
        }
        let Some(slim) = ctx.nearest_creature(NPC_TAPOKE_SLIM_JAHN, SLIM_SEARCH_RANGE) else {
            return;
        };
        // upstream: `if (!pSlim->HasAura(SPELL_STEALTH)) pSlim->CastSpell(pSlim, SPELL_STEALTH,
        // TRIGGERED_OLD_TRIGGERED)` (wetlands.cpp:215-216).
        if !ctx.unit_has_aura(slim, SPELL_STEALTH) {
            ctx.creature_cast_triggered_at_self(slim, SPELL_STEALTH);
        }
        // upstream: the START_ESCORT event Slim's `ReceiveAIEvent` turns into
        // `Start(false, player, quest, true)` — instant respawn.
        ctx.send_start_escort(
            slim,
            player,
            QUEST_MISSING_DIPLOMAT11,
            EscortStart::WALK_INSTANT_RESPAWN,
        );
    }
}

#[cfg(test)]
mod tests {
    /// Slim's surrender is decided inside the hit, and — unlike Calvin's and Bartleby's — on the
    /// *current* pool, not the post-hit one: only the lethal-blow arm looks at the damage at all.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/wetlands.cpp`
    /// `npc_tapoke_slim_jahnAI::DamageTaken`
    #[test]
    fn slim_surrenders_below_a_fifth_or_on_a_lethal_blow() {
        /// Slim (4962) is a level-34 fixed pool — `creature_template.minlevelhealth` checked by
        /// number in `vanilla`.
        const SLIM_HEALTH: u32 = 1279;

        #[expect(
            clippy::cast_precision_loss,
            reason = "mirrors upstream's `(GetHealth() * 100.0f) / GetMaxHealth()`"
        )]
        fn pct(health: u32) -> f32 {
            health as f32 / SLIM_HEALTH as f32
        }

        // `GetHealthPercent() < 20.0f` is the CURRENT pool, so a scratch at full health is
        // nothing...
        assert!(!super::slim_yields(1, SLIM_HEALTH, pct(SLIM_HEALTH)));
        // ...and a huge blow that has not landed yet only counts through the second arm, which
        // catches every LETHAL blow: one exactly equal to what is left kills (`DealDamage`'s
        // `health <= damage`), so it yields too — upstream's strict `>` let it through, see
        // UPSTREAM_BUGS.md (an exactly-lethal blow slips past a surrender check).
        assert!(!super::slim_yields(
            SLIM_HEALTH - 1,
            SLIM_HEALTH,
            pct(SLIM_HEALTH)
        ));
        assert!(super::slim_yields(
            SLIM_HEALTH,
            SLIM_HEALTH,
            pct(SLIM_HEALTH)
        ));
        assert!(
            super::slim_yields(SLIM_HEALTH, SLIM_HEALTH, pct(SLIM_HEALTH)),
            "a blow for exactly his remaining health would kill him, so he yields to it"
        );
        assert!(super::slim_yields(
            SLIM_HEALTH + 1,
            SLIM_HEALTH,
            pct(SLIM_HEALTH)
        ));
        // A fifth of 1279 is 255.8: standing on 256 he fights on, on 255 he yields to any hit.
        assert!(!super::slim_yields(1, 256, pct(256)));
        assert!(super::slim_yields(1, 255, pct(255)));
    }
}

#[cfg(test)]
mod cast_flag_tests {
    use shared::ObjectGuid;
    use world_core::scripts::CreatureScript;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{MikhailAi, NPC_TAPOKE_SLIM_JAHN, QUEST_MISSING_DIPLOMAT11, SPELL_STEALTH};

    /// `SMSG_SPELL_START` / `SMSG_SPELL_GO`.
    const SMSG_SPELL_START: u16 = 0x0131;
    const SMSG_SPELL_GO: u16 = 0x0132;

    /// A visual-less self aura, so a triggered cast of it sends no packet at all while an
    /// untriggered one is announced.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw any cast announced.
    fn saw_a_cast(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer)
            .into_iter()
            .any(|op| op == SMSG_SPELL_START || op == SMSG_SPELL_GO)
    }

    /// Mikhail re-stealths Slim with a TRIGGERED cast, and only when Slim is not stealthed already.
    ///
    /// upstream: `wetlands.cpp` `QuestAccept_npc_mikhail` (:215-216,
    /// `if (!pSlim->HasAura(SPELL_STEALTH)) pSlim->CastSpell(pSlim, SPELL_STEALTH,
    /// TRIGGERED_OLD_TRIGGERED)`)
    #[tokio::test]
    async fn mikhail_restealths_slim_with_a_triggered_cast() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_STEALTH)]);
        let player = map.spawn_player();
        let mikhail = map.spawn_creature(4_963, |_| {});
        let slim = map.spawn_creature(NPC_TAPOKE_SLIM_JAHN, |_| {});
        let _ = map.sent_opcodes(player);

        MikhailAi.on_quest_accept(&mut map.ctx(mikhail), player, QUEST_MISSING_DIPLOMAT11);

        assert_eq!(
            map.aura_casters(slim, SPELL_STEALTH),
            vec![slim],
            "Slim is stealthed"
        );
        assert!(!saw_a_cast(&mut map, player), "by a triggered cast");
    }
}
