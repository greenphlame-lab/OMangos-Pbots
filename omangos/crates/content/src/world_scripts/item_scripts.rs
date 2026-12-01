//! Ports of the item-use spell scripts in `scripts/world/item_scripts.cpp` — `SpellScript`s bound
//! by the spell id the item casts (the Rust counterpart of `RegisterSpellScript<…>`).
//!
//! Only the vanilla-valid scripts whose concrete 1.12 spell id is known and whose behaviour the
//! current [`ScriptCtx`](world_core::world::ScriptCtx) verb surface expresses are ported here; the
//! remainder are documented at the foot of this module with the precise reason each is held back.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/item_scripts.cpp`.

use rand::Rng as _;
use shared::ObjectGuid;
use world_core::auras::AURA_MOUNTED;
use world_core::scripts::{AuraRemoveMode, AuraScript, CastDenied, SpellScript};
use world_core::world::ScriptCtx;

/// The exile-banish line each totem rune speaks. upstream: `item_scripts.cpp` `DoScriptText(-1010004,
/// target, caster)`.
const SAY_BANISH_EXILE: i32 = -1_010_004;
/// The shared banish spell each elemental exile is sent home with. upstream: `item_scripts.cpp`
/// `target->CastSpell(nullptr, 3617, …)`.
const SPELL_BANISH_EXILE: u32 = 3_617;

/// Banish (Burning/Cresting/Thundering) Exile (4130/4131/4132): banishes a specific elemental exile
/// — refusing any other target — then has it speak its line and cast its self-banish home. One
/// binding per rune, each carrying the exile entry it is keyed to.
///
/// upstream: `item_scripts.cpp` `BanishExile` (`RegisterSpellScript("spell_banish_exile")`).
pub struct BanishExile {
    /// The creature entry this rune banishes (Burning 2760 / Cresting 2761 / Thundering 2762).
    pub exile_entry: u32,
}

impl BanishExile {
    /// Burning Exile (spell 4130 → creature 2760). upstream: `case 4130: entry = 2760;`.
    #[must_use]
    pub const fn burning() -> Self {
        Self { exile_entry: 2_760 }
    }
    /// Cresting Exile (spell 4131 → creature 2761). upstream: `case 4131: entry = 2761;`.
    #[must_use]
    pub const fn cresting() -> Self {
        Self { exile_entry: 2_761 }
    }
    /// Thundering Exile (spell 4132 → creature 2762). upstream: `case 4132: entry = 2762;`.
    #[must_use]
    pub const fn thundering() -> Self {
        Self { exile_entry: 2_762 }
    }
}

impl SpellScript for BanishExile {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // upstream: OnCheckCast — can only land on the matching exile.
        let target = ctx.me();
        if !target.is_empty() && ctx.unit_entry(target) != self.exile_entry {
            return Err(CastDenied::BadTargets);
        }
        Ok(())
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: OnEffectExecute — the exile bemoans its banishment, then sends itself home.
        let target = ctx.me();
        if target.is_empty() {
            return;
        }
        ctx.script_text(SAY_BANISH_EXILE, Some(caster));
        // upstream: `target->CastSpell(nullptr, 3617, TRIGGERED_OLD_TRIGGERED)` — `ctx.me()` is
        // the target.
        ctx.cast_triggered_untargeted(SPELL_BANISH_EXILE);
    }
}

/// Goblin Bomb misfire on the bomb's own death. upstream: `item_scripts.cpp` `SPELL_MALFUNCTION_EXPLOSION`.
const SPELL_MALFUNCTION_EXPLOSION: u32 = 13_261;
/// The bomb pet the dispenser conjures. upstream: `item_scripts.cpp` `SPELL_SUMMON_GOBLIN_BOMB`.
const SPELL_SUMMON_GOBLIN_BOMB: u32 = 13_258;

/// Goblin Bomb Dispenser (23134): a 10% chance to blow up in the user's face (the bomb detonates on
/// the caster) and otherwise to dispense a Goblin Bomb pet.
///
/// upstream: `item_scripts.cpp` `GoblinBomb` (`RegisterSpellScript("spell_goblin_bomb")`).
pub struct GoblinBomb;

impl SpellScript for GoblinBomb {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        if target.is_empty() || caster.is_empty() {
            return;
        }
        // upstream: `urand(0, 99) < 10` → malfunction, else dispense the bomb.
        // upstream: `target->CastSpell(caster, …)` / `caster->CastSpell(caster, …)` — both name a
        // unit, and the Dispenser's target is its own caster (`TARGET_UNIT_CASTER`).
        if ctx.random_percent() < 10 {
            if target == caster {
                ctx.creature_cast_triggered_at_self(target, SPELL_MALFUNCTION_EXPLOSION);
            } else {
                ctx.creature_cast_triggered(target, caster, SPELL_MALFUNCTION_EXPLOSION);
            }
        } else {
            ctx.creature_cast_triggered_at_self(caster, SPELL_SUMMON_GOBLIN_BOMB);
        }
    }
}

/// The Black Qiraji Battle Tank mount used inside Ahn'Qiraj. upstream: `item_scripts.cpp` `case 3428:
/// CastSpell(25863)`.
const SPELL_BLACK_QIRAJI_TANK_AQ: u32 = 25_863;
/// The Black Qiraji Battle Tank mount used everywhere else. upstream: `item_scripts.cpp` `default:
/// CastSpell(26655)`.
const SPELL_BLACK_QIRAJI_TANK_OPEN: u32 = 26_655;
/// The Ahn'Qiraj (Temple) area id that selects the instance-only mount. upstream: `item_scripts.cpp`
/// `case 3428:`.
const AREA_AHN_QIRAJ_TEMPLE: u32 = 3_428;

/// Summon Black Qiraji Battle Tank (26656): drops any existing mount, then summons the AQ-specific
/// or the open-world tank depending on the rider's area (both forms work in and out of the temple).
///
/// upstream: `item_scripts.cpp` `SummonBlackQirajiBattleTank`
/// (`RegisterSpellScript("spell_summon_black_qiraji_battle_tank")`).
pub struct SummonBlackQirajiBattleTank;

impl SpellScript for SummonBlackQirajiBattleTank {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        if target.is_empty() {
            return;
        }
        // upstream: prevent mount stacking.
        ctx.remove_unit_auras_of_type(target, AURA_MOUNTED);
        // upstream: two mounts depending on area id (both castable in and out of the temple).
        let spell = if ctx.area() == AREA_AHN_QIRAJ_TEMPLE {
            SPELL_BLACK_QIRAJI_TANK_AQ
        } else {
            SPELL_BLACK_QIRAJI_TANK_OPEN
        };
        // upstream: `unitTarget->CastSpell(nullptr, 25863 / 26655, TRIGGERED_NONE)`.
        ctx.creature_cast_untargeted(target, spell);
    }
}

/// Transporter Arrival — the successful-trip animation both Gadgetzan and Everlook share. upstream:
/// `item_scripts.cpp` `23450` (Transporter Arrival).
const SPELL_TRANSPORTER_ARRIVAL: u32 = 23_450;
/// Everlook Transporter Malfunction — the rider is set afire on the 1/6 major failure. upstream:
/// `item_scripts.cpp` `23449`.
const SPELL_EVERLOOK_MALFUNCTION: u32 = 23_449;

/// Gadgetzan Transporter (23441): the wrong-destination roll already happened, so a successful trip
/// only plays the arrival animation on the caster.
///
/// upstream: `item_scripts.cpp` `GadgetzanTransporter` (`RegisterSpellScript("spell_gadgetzan_transporter")`).
pub struct GadgetzanTransporter;

impl SpellScript for GadgetzanTransporter {
    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: OnSuccessfulFinish — `caster->CastSpell(nullptr, 23450, …)`.
        ctx.creature_cast_triggered_untargeted(caster, SPELL_TRANSPORTER_ARRIVAL);
    }
}

/// Everlook Transporter (23442): a 1/6 major malfunction sets the rider afire (23449); otherwise the
/// trip arrives normally (23450).
///
/// upstream: `item_scripts.cpp` `EverlookTransporter` (`RegisterSpellScript("spell_everlook_transporter")`).
pub struct EverlookTransporter;

impl SpellScript for EverlookTransporter {
    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `urand(0, 5) ? 23450 : 23449` — a 1/6 chance of the fiery malfunction.
        let spell = if ctx.random_percent().is_multiple_of(6) {
            SPELL_EVERLOOK_MALFUNCTION
        } else {
            SPELL_TRANSPORTER_ARRIVAL
        };
        // upstream: `spell->GetCaster()->CastSpell(nullptr, …)`.
        ctx.creature_cast_triggered_untargeted(caster, spell);
    }
}

/// The Ashbringer faction-reaction effect the item buff casts on its wielder. upstream:
/// `item_scripts.cpp` `SPELL_ASHBRINGER_EFFECT_001`.
const SPELL_ASHBRINGER_EFFECT_001: u32 = 28_442;
/// `REP_FRIENDLY` — the reputation rank passed as the effect's base points. upstream:
/// `item_scripts.cpp` `ReputationRank(REP_FRIENDLY)` (`HATED..FRIENDLY` = 0..4).
const REP_FRIENDLY: i32 = 4;

/// The Ashbringer item aura (28282): while equipped, it casts the faction-reaction effect (28442)
/// onto its wielder with a Friendly base-rank, and removes that effect when unequipped.
///
/// upstream: `item_scripts.cpp` `AshbringerItemAura` (`RegisterSpellScript("spell_ashbringer_item")`).
pub struct AshbringerItemAura;

impl AuraScript for AshbringerItemAura {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // upstream: `target->CastCustomSpell(nullptr, 28442, &basepoints=REP_FRIENDLY, …)`.
        let target = ctx.me();
        ctx.cast_custom_triggered(target, target, SPELL_ASHBRINGER_EFFECT_001, REP_FRIENDLY);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // upstream: `aura->GetTarget()->RemoveAurasDueToSpell(28442)`.
        let target = ctx.me();
        ctx.remove_unit_aura(target, SPELL_ASHBRINGER_EFFECT_001);
    }
}

/// The periodic-damage aura the GDR channel triggers. upstream: `item_scripts.cpp`
/// `SPELL_GDR_PERIODIC_DAMAGE`.
const SPELL_GDR_PERIODIC_DAMAGE: u32 = 13_493;
/// The on-expire burst the periodic damage releases. upstream: `item_scripts.cpp`
/// `SPELL_GDR_DAMAGE_HIT`.
const SPELL_GDR_DAMAGE_HIT: u32 = 13_279;

/// Gnomish Death Ray channel (13278): the channel's dummy effect (slot 1) makes the caster cast the
/// periodic-damage aura (13493) on itself, which ramps and then bursts on expiry.
///
/// upstream: `item_scripts.cpp` `GDRChannel` (`RegisterSpellScript("spell_gdr_channel")`). The dummy
/// is effect slot 1 in the spell data, so the single `on_effect` dispatch already matches the C++
/// `if (effIdx == EFFECT_INDEX_1)` gate.
pub struct GdrChannel;

impl SpellScript for GdrChannel {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `spell->GetCaster()->CastSpell(nullptr, 13493, …)` — self-cast the periodic.
        ctx.creature_cast_triggered_untargeted(caster, SPELL_GDR_PERIODIC_DAMAGE);
    }
}

/// The lower / upper bound of the GDR periodic tick (and the burst that the accumulated tick fires
/// on expiry). upstream: `item_scripts.cpp` `GDRPeriodicDamage::OnAuraValueCalculate` returning
/// `urand(100, 500)`.
const GDR_PERIODIC_MIN: i32 = 100;
const GDR_PERIODIC_MAX: i32 = 500;

/// Gnomish Death Ray periodic damage (13493): each application rolls its tick amount in
/// `[100, 500]`, and when the aura expires (rather than being removed early) it fires that rolled
/// amount as a single burst (13279) onto the holder's target.
///
/// upstream: `item_scripts.cpp` `GDRPeriodicDamage` (`RegisterSpellScript("spell_gdr_periodic")`).
pub struct GdrPeriodicDamage;

impl AuraScript for GdrPeriodicDamage {
    fn calc_amount(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _aura_spell: u32,
        _eff_index: usize,
        _cast_item: Option<ObjectGuid>,
        amount: &mut i32,
    ) {
        // upstream: `OnAuraValueCalculate` returns `urand(100, 500)` — the per-application tick.
        *amount = rand::rng().random_range(GDR_PERIODIC_MIN..=GDR_PERIODIC_MAX);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // upstream: only the natural expiry releases the stored burst.
        if mode != AuraRemoveMode::Expire {
            return;
        }
        // upstream: `dmg = aura->GetScriptValue()` — here the rolled tick amount the aura carries.
        let holder = ctx.me();
        let Some(dmg) = ctx.unit_aura_amount(holder, SPELL_GDR_PERIODIC_DAMAGE) else {
            return;
        };
        // upstream: `aura->GetTarget()->CastCustomSpell(aura->GetTarget()->GetTarget(), 13279,
        // &dmg, …)` — the burst lands on the holder's current target.
        let victim = ctx.creature_victim(holder).unwrap_or(holder);
        ctx.cast_custom_triggered(holder, victim, SPELL_GDR_DAMAGE_HIT, dmg);
    }
}

/// The Orb of Draconic Energy (item 12300) and its Emberstrife enslavement. upstream:
/// `item_scripts.cpp` `SPELL_DOMINION_SOUL` / `NPC_EMBERSTRIFE`.
const SPELL_DOMINION_SOUL: u32 = 16_053;
/// Emberstrife — the only valid target. upstream: `NPC_EMBERSTRIFE`.
const NPC_EMBERSTRIFE: u32 = 10_321;
/// How close Emberstrife must be for the Orb to look at him. upstream:
/// `GetClosestCreatureWithEntry(pPlayer, NPC_EMBERSTRIFE, 20.0f)`.
const EMBERSTRIFE_RANGE: f32 = 20.0;
/// Emberstrife must be at or below this health percent to be enslaved. A genuine 0-100 percent,
/// not the 0.0-1.0 fraction the creature-AI `ScriptCtx::health_pct()` returns: the accessor used
/// below is `EventCtx::health_pct(guid)`, which is `Unit::GetHealthPercent` unscaled. upstream:
/// `pEmberstrife->GetHealthPercent() > 10.0f`.
const EMBERSTRIFE_ENSLAVE_PCT: f32 = 10.0;

/// Orb of Draconic Energy (item 12300): an item-use that enslaves Emberstrife with Dominion Soul, but
/// only once he is at or below 10% health and not already mind-controlled. While he is too healthy or
/// already enslaved, the use is consumed and the client is told the cast failed (wrong aura state) so
/// it clears the pending cast; otherwise the default on-use cast (Dominion Soul) proceeds normally.
///
/// upstream: `item_scripts.cpp` `ItemUse_item_orb_of_draconic_energy`.
pub struct OrbOfDraconicEnergy;

impl world_core::scripts::ItemUseScript for OrbOfDraconicEnergy {
    fn on_use(&self, ctx: &mut world_core::world::EventCtx<'_>, _item: ObjectGuid) -> bool {
        // upstream: `if (!pEmberstrife) return false;` — no nearby Emberstrife: let the default cast run.
        let Some(emberstrife) = ctx.nearest_creature(NPC_EMBERSTRIFE, EMBERSTRIFE_RANGE) else {
            return false;
        };
        // upstream: already enslaved or above 10% → fail the cast (wrong aura state) and consume the use.
        if ctx.unit_has_aura(emberstrife, SPELL_DOMINION_SOUL)
            || ctx.health_pct(emberstrife) > EMBERSTRIFE_ENSLAVE_PCT
        {
            ctx.fail_cast_target_aurastate(SPELL_DOMINION_SOUL);
            return true;
        }
        // upstream: `return false` — Emberstrife is enslavable, so the item's Dominion Soul cast fires.
        false
    }
}

/// The race/gender model the Orb of Deception turns its holder into. upstream: `item_scripts.cpp`
/// `OrbOfDeception::GetAuraScriptCustomizationValue` — keyed on the holder's *native* display id.
fn orb_of_deception_model(native_display: u32) -> Option<u32> {
    // upstream: the `switch (orbModel)` mapping each race/gender native model to its opposite-faction
    // lookalike (the `resultingModel` column; `resultingTemplate` is upstream's research note only).
    let model = match native_display {
        1479 => 10_134, // Troll Female
        1478 => 10_135, // Troll Male
        59 => 10_136,   // Tauren Male
        49 => 10_137,   // Human Male
        50 => 10_138,   // Human Female
        51 => 10_139,   // Orc Male
        52 => 10_140,   // Orc Female
        53 => 10_141,   // Dwarf Male
        54 => 10_142,   // Dwarf Female
        55 => 10_143,   // NightElf Male
        56 => 10_144,   // NightElf Female
        58 => 10_145,   // Undead Female
        57 => 10_146,   // Undead Male
        60 => 10_147,   // Tauren Female
        1563 => 10_148, // Gnome Male
        1564 => 10_149, // Gnome Female
        _ => return None,
    };
    Some(model)
}

/// Orb of Deception (16739): a `SPELL_AURA_TRANSFORM` whose morph model is chosen from the holder's
/// own race/gender — turning the player into the matching opposite-faction lookalike for the aura's
/// duration. An unrecognised native model leaves the engine's default transform path.
///
/// upstream: `item_scripts.cpp` `OrbOfDeception` (`RegisterSpellScript("spell_orb_of_deception")`).
pub struct OrbOfDeception;

impl AuraScript for OrbOfDeception {
    fn model_customization_value(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> Option<u32> {
        // upstream: `uint32 orbModel = aura->GetTarget()->GetNativeDisplayId();` then the switch.
        orb_of_deception_model(ctx.native_display_id())
    }
}

/// The Engineering skill id that scales the goblin bomb's level. upstream: `item_scripts.cpp`
/// `SKILL_ENGINEERING`.
const SKILL_ENGINEERING: u16 = 202;
/// `REACT_AGGRESSIVE` — the fresh bomb seeks a target at once. upstream: `item_scripts.cpp`
/// `REACT_AGGRESSIVE`.
const REACT_AGGRESSIVE: u8 = 2;
/// The passive that arms the bomb's melee detonation. upstream: `item_scripts.cpp`
/// `SPELL_PET_BOMB_PASSIVE`.
const SPELL_PET_BOMB_PASSIVE: u32 = 13_260;
/// The divisor from Engineering skill to the bomb's level. upstream: `GetSkillValue(SKILL_ENGINEERING)
/// / 5`.
const GOBLIN_BOMB_LEVEL_DIVISOR: u16 = 5;

/// Summon Goblin Bomb (13258): the conjured bomb's level scales with the user's Engineering skill
/// (skill / 5), it is made aggressive so it charges a foe, and it self-casts the passive that detonates
/// it on a melee hit.
///
/// upstream: `item_scripts.cpp` `SummonGoblinBomb` (`RegisterSpellScript("spell_summon_goblin_bomb")`).
pub struct SummonGoblinBomb;

impl SpellScript for SummonGoblinBomb {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: `summon->SelectLevel(player->GetSkillValue(SKILL_ENGINEERING) / 5)` (player only).
        if caster.is_player() {
            let skill = ctx.player_skill_value(caster, SKILL_ENGINEERING);
            let level = u8::try_from(skill / GOBLIN_BOMB_LEVEL_DIVISOR).unwrap_or(u8::MAX);
            ctx.select_summon_level(summon, level);
        }
        // upstream: `summon->AI()->SetReactState(REACT_AGGRESSIVE)`.
        ctx.set_summon_react_state(summon, REACT_AGGRESSIVE);
        // upstream: `summon->CastSpell(summon, SPELL_PET_BOMB_PASSIVE, …)`.
        ctx.creature_cast_triggered_at_self(summon, SPELL_PET_BOMB_PASSIVE);
    }
}

/// The Dream Vision wisp the farsight spell summons. upstream: `item_scripts.cpp` `if (summon->GetEntry()
/// != 7863) return;`.
const NPC_DREAM_VISION: u32 = 7863;

/// Dream Vision (11403): the farsight wisp it summons hovers, walks on water and drifts on a feather
/// fall so it can scout freely. Only the wisp (7863) is adjusted.
///
/// The fixed radius Dream Vision forces on its effect-0 farsight. upstream: `item_scripts.cpp`
/// `DreamVision::OnRadiusCalculate` `radius = 2.f`.
const DREAM_VISION_RADIUS: f32 = 2.0;

/// Dream Vision (11403): the farsight wisp it summons hovers, walks on water and drifts on a feather
/// fall so it can scout freely (only the wisp 7863 is adjusted); its effect-0 farsight radius is
/// pinned to 2 yd.
///
/// upstream: `item_scripts.cpp` `DreamVision` (`RegisterSpellScript("spell_dream_vision")`).
pub struct DreamVision;

impl SpellScript for DreamVision {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: only the Dream Vision wisp gets the free-roam movement flags.
        if ctx.unit_entry(summon) != NPC_DREAM_VISION {
            return;
        }
        ctx.set_summon_hover(summon, true);
        ctx.set_summon_water_walk(summon, true);
        ctx.set_summon_feather_fall(summon, true);
    }

    fn on_radius_calculate(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
        _base_radius: f32,
    ) -> Option<f32> {
        // upstream: `if (effIdx != EFFECT_INDEX_0) return; radius = 2.f;`.
        (eff_index == 0).then_some(DREAM_VISION_RADIUS)
    }
}

/// The marker [`set_cast_value`](ScriptCtx::set_cast_value) seeds in `on_cast` for Goblin Jumper
/// Cables — cleared to [`JUMPER_CABLES_REVIVED`] only when the resurrect effect lands. upstream:
/// `GoblinJumperCables` `SetScriptValue(1)`.
const JUMPER_CABLES_PENDING: u64 = 1;
/// The value the resurrect effect writes once it runs — no malfunction. upstream:
/// `GoblinJumperCables::OnEffectExecute` `SetScriptValue(0)`.
const JUMPER_CABLES_REVIVED: u64 = 0;

/// Goblin Jumper Cables (8342) and Major Recombobulator / Jumper Cables XL (22999): a Defibrillate
/// item-cast that resurrects another player, but with a chance to fizzle. On cast it seeds a pending
/// marker and gives the resurrect effect a trigger chance (8342: 67 %, 22999: 50 % to succeed); if
/// the resurrect lands the marker is cleared, and on finish a still-pending cast (the resurrect was
/// skipped) casts the matching malfunction spell (8342 → 8338 "Defibrillated!", 22999 → 23055).
///
/// upstream: `item_scripts.cpp` `GoblinJumperCables`
/// (`RegisterSpellScript("spell_goblin_jumper_cables")`). The resurrect offer itself is the spell's
/// own `SPELL_EFFECT_RESURRECT`; this script only handles the fizzle bookkeeping. Note: upstream
/// names the value `failChance`, but `SetEffectChance` / `m_effectTriggerChance` is the chance the
/// effect *runs* (`irand(1, 100) <= chance`), so the resurrect *succeeds* that often — the naming is
/// an upstream quirk carried over verbatim in the provenance, not the meaning.
pub struct GoblinJumperCables {
    /// The percent chance the resurrect effect *runs* (rolled on effect 0; the device fizzles the
    /// rest of the time). upstream: the `OnInit` `failChance` switch passed to `SetEffectChance`
    /// (8342 → 67, 22999 → 50).
    trigger_chance: u8,
    /// The malfunction spell cast on a fizzle. upstream: the `OnSuccessfulFinish` `failSpellId` switch
    /// (8342 → 8338, 22999 → 23055).
    fail_spell: u32,
}

impl GoblinJumperCables {
    /// Goblin Jumper Cables (8342): 67 % resurrect-success chance, malfunction 8338. upstream:
    /// `case 8342`.
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            trigger_chance: 67,
            fail_spell: 8_338,
        }
    }
    /// Major Recombobulator / Jumper Cables XL (22999): 50 % resurrect-success chance, malfunction
    /// 23055. upstream: `case 22999`.
    #[must_use]
    pub const fn major() -> Self {
        Self {
            trigger_chance: 50,
            fail_spell: 23_055,
        }
    }
}

impl SpellScript for GoblinJumperCables {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `OnInit` — seed the pending marker (cleared only if the resurrect runs).
        ctx.set_cast_value(JUMPER_CABLES_PENDING);
    }

    fn effect_chance(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
    ) -> Option<u8> {
        // upstream: `SetEffectChance(failChance, EFFECT_INDEX_0)` — the resurrect effect runs this
        // percent of the time (the rest fizzles into the malfunction on finish).
        (eff_index == 0).then_some(self.trigger_chance)
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `OnEffectExecute` runs only when the resurrect effect was not skipped — clear the
        // pending marker so the finish hook does not fire the malfunction.
        ctx.set_cast_value(JUMPER_CABLES_REVIVED);
    }

    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `if (GetScriptValue() == 1) caster->CastSpell(nullptr, failSpellId, …)`.
        if ctx.cast_value() == JUMPER_CABLES_PENDING {
            ctx.creature_cast_triggered_untargeted(caster, self.fail_spell);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Held back from `item_scripts.cpp` (with the precise reason — never a silent omission):
//
//   * spell_toshleys_station_transporter (36941) / spell_area52_transporter (36890) — TBC-only data
//     block: 36941 and 36890 (and every transform spell they roll, 36890–36941) are absent from this
//     server's `vanilla.spell_template` (verified by select — no rows). Genuine 1.12 data block.
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{BanishExile, DREAM_VISION_RADIUS, GoblinJumperCables, orb_of_deception_model};

    #[test]
    fn banish_exile_runes_key_their_exiles() {
        // upstream: `item_scripts.cpp` `BanishExile::OnCheckCast` switch (4130→2760, 4131→2761,
        // 4132→2762).
        assert_eq!(BanishExile::burning().exile_entry, 2_760);
        assert_eq!(BanishExile::cresting().exile_entry, 2_761);
        assert_eq!(BanishExile::thundering().exile_entry, 2_762);
    }

    #[test]
    fn orb_of_deception_maps_each_race_to_its_lookalike() {
        // upstream: `OrbOfDeception::GetAuraScriptCustomizationValue` switch (Human Male 49→10137,
        // Gnome Female 1564→10149); an unknown native model falls through to the engine default.
        assert_eq!(orb_of_deception_model(49), Some(10_137));
        assert_eq!(orb_of_deception_model(1564), Some(10_149));
        assert_eq!(orb_of_deception_model(60), Some(10_147)); // Tauren Female
        assert_eq!(orb_of_deception_model(0), None);
    }

    #[test]
    fn dream_vision_forces_a_two_yard_radius() {
        // upstream: `DreamVision::OnRadiusCalculate` `radius = 2.f` (effect 0 only).
        assert!((DREAM_VISION_RADIUS - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn jumper_cables_key_their_trigger_chance_and_malfunction() {
        // upstream: the `OnInit` failChance (= effect run chance) switch + the `OnSuccessfulFinish`
        // failSpellId switch.
        let standard = GoblinJumperCables::standard();
        assert_eq!((standard.trigger_chance, standard.fail_spell), (67, 8_338));
        let major = GoblinJumperCables::major();
        assert_eq!((major.trigger_chance, major.fail_spell), (50, 23_055));
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{GdrChannel, SPELL_GDR_PERIODIC_DAMAGE};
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

    /// The Goblin Dragon Gun's channel starts its periodic with `GetCaster()->CastSpell(nullptr, …)`:
    /// the cast names no unit.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/item_scripts.cpp`
    /// `GDRChannel::OnEffectExecute` (:93)
    #[tokio::test]
    async fn the_dragon_gun_periodic_names_no_unit() {
        // Arrange
        let mut map =
            ScriptHarness::new().with_spells([self_aura(SPELL_GDR_PERIODIC_DAMAGE, false)]);
        let gunner = map.spawn_player();
        let _ = map.spell_go_targets(gunner, SPELL_GDR_PERIODIC_DAMAGE);

        // Act
        GdrChannel.on_effect(&mut map.ctx(gunner), gunner);

        // Assert
        assert_eq!(
            map.spell_go_targets(gunner, SPELL_GDR_PERIODIC_DAMAGE),
            vec![(gunner.raw(), 0, None)]
        );
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it has something to land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw a cast start since the last read (draining its queue).
    fn announced(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
    }

    /// The Black Qiraji Battle Tank is summoned by an untriggered cast.
    /// upstream: `item_scripts.cpp` `SummonBlackQirajiBattleTank::OnEffectExecute`
    /// (`unitTarget->CastSpell(nullptr, 25863 / 26655, TRIGGERED_NONE)`)
    #[tokio::test]
    async fn the_qiraji_tank_is_summoned_untriggered() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_BLACK_QIRAJI_TANK_OPEN)]);
        let player = map.spawn_player();
        let _ = map.sent_opcodes(player);

        SummonBlackQirajiBattleTank.on_effect(&mut map.ctx(player), player);

        assert!(announced(&mut map, player));
    }
}
