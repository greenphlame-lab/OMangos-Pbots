//! Item-cast spell scripts ported from `VMaNGOS`' `scripts/spells/spell_item.cpp` whose `CMaNGOS`
//! counterparts are missing or inert: the random-result food/elixir consumables (Deviate Fish,
//! Cooked Deviate Fish, Noggenfogger Elixir, Linken's Boomerang, Scorpid Surprise) and Elune's
//! Candle's Omen-targeted roll.
//!
//! upstream: vmangos `src/scripts/spells/spell_item.cpp` (cmangos inert/missing).

use rand::Rng as _;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, SpellScript};
use world_core::world::ScriptCtx;

// ───────────────────────────── Deviate Fish (8063) ─────────────────────────────

/// The six Deviate Fish outcomes, rolled uniformly. upstream: the `PickRandomValue` set
/// (Sleepy / Invigorate / Shrink / Party Time! / Healthy Spirit / Rejuvenation).
const DEVIATE_FISH_RESULTS: [u32; 6] = [8064, 8065, 8066, 8067, 8068, 8070];

/// Deviate Fish (8063): eating it self-casts one of six random transform/buff outcomes on the eater.
///
/// upstream: vmangos `DeviateFishScript` (cmangos inert/missing).
pub struct DeviateFish;

impl SpellScript for DeviateFish {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `if (!pPlayer) return false;` — only a player eats.
        if !caster.is_player() {
            return;
        }
        let pick = rand::rng().random_range(0..DEVIATE_FISH_RESULTS.len());
        if let Some(&spell) = DEVIATE_FISH_RESULTS.get(pick) {
            // upstream: `pPlayer->CastSpell(pPlayer, randomSpellId, true)`.
            ctx.creature_cast_triggered_at_self(caster, spell);
        }
    }
}

// ───────────────────────────── Cooked Deviate Fish (8213) ─────────────────────────────

/// `GENDER_MALE` — the value [`ScriptCtx::player_gender`] returns for a male player. upstream:
/// `SharedDefines.h` `GENDER_MALE = 0`.
const GENDER_MALE: u8 = 0;
/// Flip Out (the ninja transform): male / female model. upstream: `8219u : 8220u`.
const COOKED_FLIP_OUT_MALE: u32 = 8219;
const COOKED_FLIP_OUT_FEMALE: u32 = 8220;
/// Yaaarrrr (the pirate transform): male / female model. upstream: `8221u : 8222u`.
const COOKED_YAAARRRR_MALE: u32 = 8221;
const COOKED_YAAARRRR_FEMALE: u32 = 8222;

/// Cooked Deviate Fish (8213): eating it self-casts a 50/50 random transform — Flip Out (ninja) or
/// Yaaarrrr (pirate) — picking the gender-matched model for each. On 1.12.1 only these two outcomes
/// roll; the other four (`8223`/`8215`/`8224`/`8226`) were pre-1.6 only.
///
/// upstream: vmangos `CookedDeviateFishScript::OnEffectExecute` (cmangos inert/missing) — the
/// `urand(0, 1)` arm taken for `SUPPORTED_CLIENT_BUILD > CLIENT_BUILD_1_5_1`, with the first two
/// `spells[]` entries gender-selected by `pPlayer->GetGender()`.
pub struct CookedDeviateFish;

impl CookedDeviateFish {
    /// The gender-matched transform for one of the two outcomes. `flip_out` chooses Flip Out (ninja)
    /// over Yaaarrrr (pirate); `gender` is [`ScriptCtx::player_gender`]'s 0-male/1-female value.
    /// upstream: the gender ternaries on `spells[0]`/`spells[1]`.
    fn outcome(flip_out: bool, gender: u8) -> u32 {
        let male = gender == GENDER_MALE;
        match (flip_out, male) {
            (true, true) => COOKED_FLIP_OUT_MALE,
            (true, false) => COOKED_FLIP_OUT_FEMALE,
            (false, true) => COOKED_YAAARRRR_MALE,
            (false, false) => COOKED_YAAARRRR_FEMALE,
        }
    }
}

impl SpellScript for CookedDeviateFish {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `if (!pPlayer) return false;` — only a player eats.
        if !caster.is_player() {
            return;
        }
        // upstream: `spells[urand(0, 1)]` — Flip Out or Yaaarrrr, each gender-matched.
        let spell = Self::outcome(rand::rng().random_bool(0.5), ctx.player_gender(caster));
        // upstream: `pPlayer->CastSpell(pPlayer, randomSpellId, true)`.
        ctx.creature_cast_triggered_at_self(caster, spell);
    }
}

// ───────────────────────────── Noggenfogger Elixir (16589) ─────────────────────────────

/// Noggenfogger Elixir outcomes: skeleton (60 %), miniaturize (20 %), slow fall (20 %). upstream:
/// the `urand(1, 10)` switch — cases 1–2 mini, 3–4 slow fall, 5–10 (default) skeleton.
const NOGGENFOGGER_SKELETON: u32 = 16_591;
const NOGGENFOGGER_MINI: u32 = 16_595;
const NOGGENFOGGER_SLOW_FALL: u32 = 16_593;

/// Noggenfogger Elixir (16589): drinking it self-casts one of three weighted outcomes — a skeleton
/// transform (60 %), miniaturisation (20 %), or slow fall (20 %).
///
/// upstream: vmangos `NoggenfoggerElixirScript` (cmangos inert/missing).
pub struct NoggenfoggerElixir;

impl NoggenfoggerElixir {
    /// Maps the `urand(1, 10)` roll to its outcome (cases 1–2 → mini, 3–4 → slow fall, else skeleton).
    fn outcome(roll: u32) -> u32 {
        match roll {
            1 | 2 => NOGGENFOGGER_MINI,
            3 | 4 => NOGGENFOGGER_SLOW_FALL,
            _ => NOGGENFOGGER_SKELETON,
        }
    }
}

impl SpellScript for NoggenfoggerElixir {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        if !caster.is_player() {
            return;
        }
        // upstream: `urand(1, 10)` weighting (60/20/20).
        let roll = rand::rng().random_range(1..=10);
        // upstream: `pPlayer->CastSpell(pPlayer, randomSpellId, true)`.
        ctx.creature_cast_triggered_at_self(caster, Self::outcome(roll));
    }
}

// ───────────────────────────── Linken's Boomerang (15712) ─────────────────────────────

/// Linken's Boomerang (15712): a thrown weapon whose two on-hit proc effects fire on a chance —
/// effect 1 (stun) at `urand(0, 30)` (1/31 ≈ 3 %), effect 2 (disarm) at `urand(0, 10)` (1/11 ≈ 9 %)
/// — and whose damage effect sends it flying back: the struck target casts 15713 "Boomerang" at
/// the thrower.
///
/// upstream: the chances are vmangos `LinkensBoomerangScript` (cmangos has no chance roll). The
/// C++ rolls a "fail" range and `return false` to skip the effect, so the effect *runs* on the
/// single zero roll; expressed here as the run-chance percentage per effect index. The return
/// flight is `classic/src/game/AI/ScriptDevAI/scripts/world/item_scripts.cpp` `LinkensBoomerang`
/// (6b2f8e13e), bound by `spell.sql` `(15712,'spell_linkens_boomerang')`.
pub struct LinkensBoomerang;

impl LinkensBoomerang {
    /// The per-effect run chance (percent): effect 1 ≈ 3 % (1/31), effect 2 ≈ 9 % (1/11); other
    /// effects always run. upstream: the `urand(0, 30)` / `urand(0, 10)` "fail unless zero" rolls.
    fn chance_for(eff_index: usize) -> Option<u8> {
        match eff_index {
            1 => Some(3),
            2 => Some(9),
            _ => None,
        }
    }
}

impl SpellScript for LinkensBoomerang {
    fn effect_chance(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
    ) -> Option<u8> {
        Self::chance_for(eff_index)
    }

    /// Effect 0 sends the boomerang home: the struck target casts 15713 back at the thrower,
    /// triggered. upstream: `item_scripts.cpp` `LinkensBoomerang::OnEffectExecute` (:414-421).
    fn on_effect_execute(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, eff_index: usize) {
        /// The return flight. upstream: `CastSpell(spell->GetCaster(), 15713, ..)`.
        const SPELL_BOOMERANG_RETURN: u32 = 15_713;
        if eff_index != 0 {
            return;
        }
        let target = ctx.me();
        ctx.creature_cast_triggered(target, caster, SPELL_BOOMERANG_RETURN);
    }
}

// ───────────────────────────── Scorpid Surprise (6410) ─────────────────────────────

/// Scorpid Surprise (6410): the food's effect 1 (the heal-over-time) fires only on a chance —
/// `urand(0, 10)` (1/11 ≈ 9 %), the "bit down on a poison sac" roll.
///
/// upstream: vmangos `ScorpidSurpriseScript` (cmangos inert/missing).
pub struct ScorpidSurprise;

impl ScorpidSurprise {
    /// The per-effect run chance: effect 1 ≈ 9 % (1/11), other effects always run. upstream: the
    /// `!urand(0, 10)` roll on effect 1.
    fn chance_for(eff_index: usize) -> Option<u8> {
        (eff_index == 1).then_some(9)
    }
}

impl SpellScript for ScorpidSurprise {
    fn effect_chance(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
    ) -> Option<u8> {
        Self::chance_for(eff_index)
    }
}

// ───────────────────────────── Elune's Candle (26374) ─────────────────────────────

/// Omen — the Lunar Festival world boss. upstream: `target->GetEntry() == 15467`.
const NPC_OMEN: u32 = 15_467;
/// Minion of Omen — Omen's adds. upstream: `target->GetEntry() == 15466`.
const NPC_MINION_OF_OMEN: u32 = 15_466;
/// The five effects Elune's Candle rolls on Omen himself. upstream:
/// `OmenSpells[] = { 26622, 26623, 26624, 26625, 26649 }`.
const ELUNE_OMEN_SPELLS: [u32; 5] = [26_622, 26_623, 26_624, 26_625, 26_649];
/// The fixed effect on a Minion of Omen. upstream: `spellId = 26624`.
const ELUNE_MINION_SPELL: u32 = 26_624;
/// The miss visual on anything else. upstream: `uint32 spellId = 26636`.
const ELUNE_MISS_SPELL: u32 = 26_636;

/// Elune's Candle (26374): the Lunar Festival toy. Cast on Omen it triggers one of five random Omen
/// effects; on a Minion of Omen it triggers 26624; on any other (or no) target it plays the miss
/// visual 26636.
///
/// upstream: vmangos `ElunesCandleScript::OnCast` (cmangos inert/missing).
pub struct ElunesCandle;

impl SpellScript for ElunesCandle {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: pick the spell by the unit target's entry (default = the miss visual).
        let target = ctx.me();
        let spell = if target.is_empty() {
            ELUNE_MISS_SPELL
        } else {
            match ctx.unit_entry(target) {
                NPC_OMEN => {
                    let pick = rand::rng().random_range(0..ELUNE_OMEN_SPELLS.len());
                    ELUNE_OMEN_SPELLS
                        .get(pick)
                        .copied()
                        .unwrap_or(ELUNE_MISS_SPELL)
                }
                NPC_MINION_OF_OMEN => ELUNE_MINION_SPELL,
                _ => ELUNE_MISS_SPELL,
            }
        };
        // upstream: `spell->m_caster->CastSpell(target, spellId, true)` — a null target names no
        // unit; the caster itself, once named, is named as itself.
        if target.is_empty() {
            ctx.creature_cast_triggered_untargeted(caster, spell);
        } else if target == caster {
            ctx.creature_cast_triggered_at_self(caster, spell);
        } else {
            ctx.creature_cast_triggered(caster, target, spell);
        }
    }
}

// ───────────────────────────── Release Umi's Yeti (17166) ─────────────────────────────

/// The quest NPC the yeti seeks in each of the three turn-in areas. upstream: `NPC_QUIXXIL` (Un'Goro),
/// `NPC_SPRINKLE` (Tanaris), `NPC_LEGACKI` (Winterspring).
const NPC_QUIXXIL: u32 = 10_977;
const NPC_SPRINKLE: u32 = 7_583;
const NPC_LEGACKI: u32 = 10_978;
/// The areas the three turn-ins sit in. upstream: the `GetAreaId()` switch (`541` Un'Goro Crater,
/// `976` Tanaris, `2255` Winterspring).
const AREA_UNGORO: u32 = 541;
const AREA_TANARIS: u32 = 976;
const AREA_WINTERSPRING: u32 = 2_255;
/// The yeti's own lines on arrival. upstream: `summon->MonsterTextEmote(6327)` (the "%s marches
/// around, roaring" emote) + `summon->MonsterSay(9055)` (its roar).
const YETI_EMOTE_MARCH: u32 = 6_327;
const YETI_SAY_ROAR: u32 = 9_055;
/// Each quest NPC's reaction line. upstream: Quixxil's `MonsterSay(6314)`, Sprinkle's
/// `MonsterTextEmote(6301)`, Legacki's `MonsterTextEmote(6306)`.
const QUIXXIL_SAY: u32 = 6_314;
const SPRINKLE_EMOTE: u32 = 6_301;
const LEGACKI_EMOTE: u32 = 6_306;
/// How far the yeti reaches for the area's quest NPC. upstream: the `FindNearestCreature(…, 30.0f)`.
const QUEST_NPC_SEARCH: f32 = 30.0;
/// The yeti's follow offset behind the quest NPC. upstream: `MoveFollow(pCreature, 0.6f, M_PI_F)`.
const YETI_FOLLOW_DIST: f32 = 0.6;
const YETI_FOLLOW_ANGLE: f32 = std::f32::consts::PI;

/// Umi's Mechanical Yeti AI: on arrival it roars (emote + say), finds the area's quest NPC, follows it
/// at the upstream offset, and makes that NPC speak its reaction line. Ported as the *summon's own*
/// creature AI rather than a `SpellScript::OnSummon` hook so the yeti is the script subject — the
/// follow and the yeti's own emote/say are self-driven, which the `on_summon` seam (where the context
/// subject is the item-using player, not the yeti) cannot express.
///
/// Once the found NPC has spoken it switches to run and resumes its waypoint rounds via
/// [`ScriptCtx::resume_waypoints`] (`SetWalk(false)` + `MoveWaypoint(0, …)`); the three turn-in NPCs
/// carry no waypoint path, so this faithfully just puts them in run mode where they stand.
///
/// upstream: vmangos `spell_item.cpp` `ReleaseUmisYetiScript::OnSummon` (cmangos inert/missing).
#[derive(Default)]
pub struct UmisYeti;

impl CreatureScript for UmisYeti {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the summon's two arrival lines, played as itself.
        let me = ctx.me();
        ctx.text_emote(YETI_EMOTE_MARCH);
        ctx.say_by(me, YETI_SAY_ROAR);

        // upstream: the per-area `GetAreaId()` switch picking the one quest NPC and its line.
        let Some((npc_entry, line)) = quest_npc_for_area(ctx.area()) else {
            return;
        };
        let Some(npc) = ctx.nearest_creature(npc_entry, QUEST_NPC_SEARCH) else {
            return;
        };
        // upstream: `summon->GetMotionMaster()->MoveFollow(pCreature, 0.6f, M_PI_F)`.
        ctx.follow_at(npc, YETI_FOLLOW_DIST, YETI_FOLLOW_ANGLE);
        // upstream: the found NPC's reaction line (Quixxil says; Sprinkle / Legacki text-emote).
        match line {
            Line::Say(text) => ctx.say_by(npc, text),
            Line::Emote(text) => ctx.text_emote_by(npc, text),
        }
        // upstream: `pCreature->SetWalk(false)` + `MoveWaypoint(0, …)` — the greeted NPC switches to
        // run and resumes its waypoint rounds. (These three turn-in NPCs carry no waypoint path, so
        // this faithfully just puts them in run mode where they stand.)
        ctx.resume_waypoints(npc);
    }
}

/// Which chat form a quest NPC's reaction line takes. upstream: the per-NPC `MonsterSay` /
/// `MonsterTextEmote` choice.
#[derive(Debug, PartialEq, Eq)]
enum Line {
    Say(u32),
    Emote(u32),
}

/// The quest NPC (entry) and its reaction line for the turn-in `area`, or `None` outside the three
/// Extravaganza turn-in areas (the yeti then simply roars and stands). upstream: the `GetAreaId()`
/// switch in `ReleaseUmisYetiScript::OnSummon`.
fn quest_npc_for_area(area: u32) -> Option<(u32, Line)> {
    match area {
        AREA_UNGORO => Some((NPC_QUIXXIL, Line::Say(QUIXXIL_SAY))),
        AREA_TANARIS => Some((NPC_SPRINKLE, Line::Emote(SPRINKLE_EMOTE))),
        AREA_WINTERSPRING => Some((NPC_LEGACKI, Line::Emote(LEGACKI_EMOTE))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AREA_TANARIS, AREA_UNGORO, AREA_WINTERSPRING, COOKED_FLIP_OUT_FEMALE, COOKED_FLIP_OUT_MALE,
        COOKED_YAAARRRR_FEMALE, COOKED_YAAARRRR_MALE, CookedDeviateFish, DEVIATE_FISH_RESULTS,
        ELUNE_OMEN_SPELLS, GENDER_MALE, LEGACKI_EMOTE, Line, LinkensBoomerang, NPC_LEGACKI,
        NPC_QUIXXIL, NPC_SPRINKLE, NoggenfoggerElixir, QUIXXIL_SAY, SPRINKLE_EMOTE,
        ScorpidSurprise, quest_npc_for_area,
    };

    /// The thrown boomerang's damage effect sends it home: the struck creature casts 15713
    /// "Boomerang" back at the thrower. The return template here leaves an aura on whoever it hits
    /// so the flight can be read back; the real 15713 is a bare dummy.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/item_scripts.cpp`
    /// `LinkensBoomerang::OnEffectExecute` (6b2f8e13e) — `if (effIdx != EFFECT_INDEX_0) return;
    /// spell->GetUnitTarget()->CastSpell(spell->GetCaster(), 15713, TRIGGERED_OLD_TRIGGERED);`
    #[tokio::test]
    async fn linkens_boomerang_flies_back_to_the_thrower() {
        use world_core::spells::{SpellTemplate, TARGET_UNIT, TARGET_UNIT_ENEMY};
        use world_core::world::testkit::ScriptHarness;
        /// Linken's Boomerang and its return flight.
        const THROW: u32 = 15_712;
        const RETURN: u32 = 15_713;
        // Arrange: the throw is a plain SCHOOL_DAMAGE (2) at an enemy.
        let mut throw = SpellTemplate::test_zeroed();
        throw.id = THROW;
        throw.effect = [2, 0, 0];
        throw.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        throw.base_points = [9, 0, 0];
        throw.base_dice = [1, 0, 0];
        let mut flight = SpellTemplate::test_zeroed();
        flight.id = RETURN;
        flight.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        flight.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        flight.implicit_target_a = [TARGET_UNIT, 0, 0];
        flight.duration_index = 0;
        let mut map = ScriptHarness::new()
            .with_spells([throw, flight])
            .with_spell_scripts([(THROW, Box::new(LinkensBoomerang) as Box<_>)]);
        let thrower = map.spawn_player();
        let mob = map.spawn_creature(1, |creature| {
            creature.health = 1_000;
            creature.max_health = 1_000;
        });

        // Act
        map.ctx(thrower)
            .creature_cast_triggered(thrower, mob, THROW);

        // Assert
        assert_eq!(
            map.aura_casters(thrower, RETURN),
            vec![mob],
            "the struck creature throws 15713 back at the thrower"
        );
    }

    #[test]
    fn deviate_fish_rolls_six_results_without_the_absent_8069() {
        // upstream: the `PickRandomValue` set (8064-8068, 8070 — 8069 is not a Deviate result).
        assert_eq!(DEVIATE_FISH_RESULTS, [8064, 8065, 8066, 8067, 8068, 8070]);
    }

    #[test]
    fn cooked_deviate_fish_picks_the_gender_matched_transform() {
        // upstream: the `spells[0]`/`spells[1]` gender ternaries (GENDER_MALE = 0).
        const FEMALE: u8 = 1;
        assert_eq!(
            CookedDeviateFish::outcome(true, GENDER_MALE),
            COOKED_FLIP_OUT_MALE
        );
        assert_eq!(
            CookedDeviateFish::outcome(true, FEMALE),
            COOKED_FLIP_OUT_FEMALE
        );
        assert_eq!(
            CookedDeviateFish::outcome(false, GENDER_MALE),
            COOKED_YAAARRRR_MALE
        );
        assert_eq!(
            CookedDeviateFish::outcome(false, FEMALE),
            COOKED_YAAARRRR_FEMALE
        );
    }

    #[test]
    fn noggenfogger_weights_skeleton_sixty_mini_twenty_slowfall_twenty() {
        // upstream: the `urand(1, 10)` switch (1-2 mini, 3-4 slow fall, 5-10 skeleton).
        assert_eq!(NoggenfoggerElixir::outcome(1), super::NOGGENFOGGER_MINI);
        assert_eq!(NoggenfoggerElixir::outcome(2), super::NOGGENFOGGER_MINI);
        assert_eq!(
            NoggenfoggerElixir::outcome(3),
            super::NOGGENFOGGER_SLOW_FALL
        );
        assert_eq!(
            NoggenfoggerElixir::outcome(4),
            super::NOGGENFOGGER_SLOW_FALL
        );
        for roll in 5..=10 {
            assert_eq!(
                NoggenfoggerElixir::outcome(roll),
                super::NOGGENFOGGER_SKELETON
            );
        }
    }

    #[test]
    fn linkens_boomerang_keys_its_two_proc_chances() {
        // upstream: effect 1 ≈ 3 % (1/31), effect 2 ≈ 9 % (1/11); other effects always run.
        assert_eq!(LinkensBoomerang::chance_for(1), Some(3));
        assert_eq!(LinkensBoomerang::chance_for(2), Some(9));
        assert_eq!(LinkensBoomerang::chance_for(0), None);
    }

    #[test]
    fn scorpid_surprise_procs_its_heal_on_effect_one_only() {
        // upstream: effect 1 runs on `!urand(0, 10)` ≈ 9 %.
        assert_eq!(ScorpidSurprise::chance_for(1), Some(9));
        assert_eq!(ScorpidSurprise::chance_for(0), None);
    }

    #[test]
    fn elunes_candle_rolls_five_omen_effects() {
        // upstream: `OmenSpells[] = { 26622, 26623, 26624, 26625, 26649 }`.
        assert_eq!(ELUNE_OMEN_SPELLS, [26_622, 26_623, 26_624, 26_625, 26_649]);
    }

    #[test]
    fn umis_yeti_maps_each_turn_in_area_to_its_quest_npc_and_line() {
        // upstream: the `GetAreaId()` switch — Quixxil says (Un'Goro), Sprinkle and Legacki
        // text-emote (Tanaris, Winterspring).
        assert_eq!(
            quest_npc_for_area(AREA_UNGORO),
            Some((NPC_QUIXXIL, Line::Say(QUIXXIL_SAY)))
        );
        assert_eq!(
            quest_npc_for_area(AREA_TANARIS),
            Some((NPC_SPRINKLE, Line::Emote(SPRINKLE_EMOTE)))
        );
        assert_eq!(
            quest_npc_for_area(AREA_WINTERSPRING),
            Some((NPC_LEGACKI, Line::Emote(LEGACKI_EMOTE)))
        );
    }

    #[test]
    fn umis_yeti_has_no_quest_npc_outside_the_turn_in_areas() {
        // upstream: the switch has no default arm — the yeti just roars and stands.
        assert_eq!(quest_npc_for_area(0), None);
        assert_eq!(quest_npc_for_area(AREA_UNGORO + 1), None);
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{ELUNE_MISS_SPELL, ElunesCandle};
    use shared::ObjectGuid;
    use world_core::scripts::SpellScript;
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// A dummy aura on its own caster with a visual, so its `SMSG_SPELL_GO` reaches clients;
    /// `exclude` adds `SPELL_ATTR_EX_EXCLUDE_CASTER` so a cast that NAMES the caster is refused.
    fn self_aura(id: u32, exclude: bool) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.spell_visual = 1;
        if exclude {
            spell.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        }
        spell
    }

    /// Elune's Candle with no unit target plays its miss visual with
    /// `m_caster->CastSpell(target, …)` where `target` is null: the cast names no unit.
    ///
    /// upstream: vmangos `src/scripts/spells/spell_item.cpp` `ElunesCandleScript::OnCast` (:568)
    #[tokio::test]
    async fn a_targetless_candle_names_no_unit() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_aura(ELUNE_MISS_SPELL, false)]);
        let player = map.spawn_player();
        let _ = map.spell_go_targets(player, ELUNE_MISS_SPELL);

        // Act
        ElunesCandle.on_cast(&mut map.ctx(ObjectGuid::EMPTY), player);

        // Assert
        assert_eq!(
            map.spell_go_targets(player, ELUNE_MISS_SPELL),
            vec![(player.raw(), 0, None)]
        );
    }
}
