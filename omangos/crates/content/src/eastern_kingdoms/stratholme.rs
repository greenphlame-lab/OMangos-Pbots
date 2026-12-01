//! Stratholme boss scripts (the C++ `stratholme/` tree).
//!
//! Ports four standalone bosses:
//! - **Maleki the Pallid** (`boss_maleki_the_pallid`): a frost mage — Frost Armor, Frostbolt, Ice
//!   Tomb, Drain Life, Drain Mana.
//! - **Cannon Master Willey** (`boss_cannon_master_willey`): Pummel, Knock Away, Shoot, and a
//!   Crimson Rifleman summon.
//! - **Dathrohan / Balnazzar** (`boss_dathrohan_balnazzar`): the dreadlord masquerading as Grand
//!   Crusader Dathrohan, who sheds the disguise below 40% and switches to a shadow kit.
//! - **Baroness Anastari** (`boss_baroness_anastari`): a banshee who possesses a raider (the charm
//!   subsystem turns them on their allies) until the puppet is beaten below half health.
//!
//! Plus the **Ghostly Citizen** trash (`mobs_spectral_ghostly_citizen`): Incorporeal-Defense
//! townsfolk freed by Egan's Blaster (Soul Freed → freeze → Summon Freed Soul → despawn) that answer
//! player `/emote`s; and the **Restless Soul** (`mob_restless_soul`): a quest target that morphs into
//! a Freed Soul (`UpdateEntry`) and grants its tagger group credit when freed with Egan's Blaster.
//!
//! All are instance-independent. Approximation (no exact target-selector flag): Willey's Shoot
//! (`SELECT_FLAG_NOT_IN_MELEE_RANGE`) picks any random foe.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stratholme/`
//! [`boss_maleki_the_pallid`], [`boss_cannon_master_willey`], [`boss_dathrohan_balnazzar`],
//! [`boss_baroness_anastari`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, GoUseScript, MapEffect, MapScript,
};
use world_core::world::{EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// upstream: the `SPELL_*` of `boss_maleki_the_pallid`.
const SPELL_FROST_ARMOR: u32 = 12_556;
const SPELL_FROSTBOLT: u32 = 17_503;
const SPELL_DRAIN_LIFE: u32 = 17_238;
const SPELL_DRAIN_MANA: u32 = 17_243;
const SPELL_ICE_TOMB: u32 = 16_869;

/// upstream: `boss_maleki_the_pallidAI`.
#[expect(clippy::struct_field_names)]
pub struct MalekiAi {
    frostbolt_ms: u32,
    ice_tomb_ms: u32,
    drain_life_ms: u32,
    drain_mana_ms: u32,
}

impl Default for MalekiAi {
    fn default() -> Self {
        MalekiAi {
            frostbolt_ms: 0,
            ice_tomb_ms: 15_000,
            drain_life_ms: 20_000,
            drain_mana_ms: 30_000,
        }
    }
}

impl CreatureScript for MalekiAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MalekiAi::default();
        // Frost Armor is (re)applied on reset. upstream: the Reset `CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT` cast.
        ctx.cast_with_flags(
            None,
            SPELL_FROST_ARMOR,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Frostbolt on a random foe.
        if self.frostbolt_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_FROSTBOLT)
            {
                self.frostbolt_ms = urand(3_000, 4_000);
            }
        } else {
            self.frostbolt_ms -= diff;
        }
        // Ice Tomb on a random foe other than the top of the threat list (encases them in ice),
        // and a tomb that lands wipes their threat. upstream: `SelectAttackingTarget(
        // ATTACKING_TARGET_RANDOM, 1)`; `modifyThreatPercent(pTarget, -100)` (7cd99ec83).
        if self.ice_tomb_ms <= diff {
            if let Some(target) = ctx.random_attacker_skip_top()
                && ctx.cast(target, SPELL_ICE_TOMB)
            {
                ctx.modify_threat_pct(target, -100);
                self.ice_tomb_ms = urand(15_000, 20_000);
            }
        } else {
            self.ice_tomb_ms -= diff;
        }
        // Drain Life on a random foe.
        if self.drain_life_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_DRAIN_LIFE)
            {
                self.drain_life_ms = urand(15_000, 20_000);
            }
        } else {
            self.drain_life_ms -= diff;
        }
        // Drain Mana on a random mana user.
        if self.drain_mana_ms <= diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_DRAIN_MANA)
            {
                self.drain_mana_ms = urand(20_000, 30_000);
            }
        } else {
            self.drain_mana_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_cannon_master_willey`.
const SPELL_KNOCK_AWAY: u32 = 10_101;
const SPELL_PUMMEL: u32 = 15_615;
const SPELL_SHOOT: u32 = 16_496;
const SPELL_SUMMON_RIFLEMAN: u32 = 17_279;

/// upstream: `boss_cannon_master_willeyAI`.
#[expect(clippy::struct_field_names)]
pub struct WilleyAi {
    knock_away_ms: u32,
    pummel_ms: u32,
    shoot_ms: u32,
    summon_rifleman_ms: u32,
}

impl Default for WilleyAi {
    fn default() -> Self {
        WilleyAi {
            knock_away_ms: 11_000,
            pummel_ms: 7_000,
            shoot_ms: 1_000,
            summon_rifleman_ms: 15_000,
        }
    }
}

impl CreatureScript for WilleyAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = WilleyAi::default();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // The summoned Rifleman joins on Willey's current target. upstream: `JustSummoned` →
        // `AttackStart`.
        if let Some(victim) = ctx.victim() {
            ctx.start_attack(summon, victim);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Pummel on the tank (an interrupt).
        if self.pummel_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_PUMMEL)
            {
                self.pummel_ms = 12_000;
            }
        } else {
            self.pummel_ms -= diff;
        }
        // Knock Away on the tank.
        if self.knock_away_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_KNOCK_AWAY)
            {
                self.knock_away_ms = 14_000;
            }
        } else {
            self.knock_away_ms -= diff;
        }
        // Shoot a random foe (at range).
        if self.shoot_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SHOOT)
            {
                self.shoot_ms = urand(3_000, 4_000);
            }
        } else {
            self.shoot_ms -= diff;
        }
        // Summon a Crimson Rifleman.
        if self.summon_rifleman_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SUMMON_RIFLEMAN) {
                self.summon_rifleman_ms = 30_000;
            }
        } else {
            self.summon_rifleman_ms -= diff;
        }
    }
}

// ── boss_dathrohan_balnazzar ─────────────────────────────────────────────────────────────────────
// upstream: boss_dathrohan_balnazzar.cpp. The Crusaders' Square boss masquerades as the paladin
// Grand Crusader Dathrohan — Mind Blast plus the Crusader strikes — until he drops below 40%, when
// Balnazzar Transform restores him to full, swaps his entry to the dreadlord's true form (`morph`),
// puts his weapon away and switches to a shadow kit (Shadow Shock, Psychic Scream, Sleep, Mind
// Control). Instance-independent. (Mind Control / Sleep / Psychic Scream are cast faithfully; how
// far the client honours the charm/CC is the engine's concern, not the port's.)

const SAY_BALNAZZAR_AGGRO: i32 = -1_329_016;
const SAY_BALNAZZAR_TRANSFORM: i32 = -1_329_017;
const SAY_BALNAZZAR_DEATH: i32 = -1_329_018;

/// His two entries — the paladin disguise and the revealed dreadlord. upstream: `NPC_DATHROHAN` /
/// `NPC_BALNAZZAR`.
const NPC_DATHROHAN: u32 = 10_812;
const NPC_BALNAZZAR: u32 = 10_813;
/// The Brazier of Beckoning pair (summoned by the Jarien and Sothos Trigger's `EventAI`), and the
/// Large Solid Chest their trigger conjures once both are dead. upstream: `NPC_JARIEN` /
/// `NPC_SOTHOS` / `SPELL_SUMMON_WINNER_BOX` (`stratholme.h`).
const NPC_JARIEN: u32 = 16_101;
const NPC_SOTHOS: u32 = 16_102;
const SPELL_SUMMON_WINNER_BOX: u32 = 27_645;

// Dathrohan (disguise) spells.
const SPELL_CRUSADERS_HAMMER: u32 = 17_286;
const SPELL_CRUSADER_STRIKE: u32 = 17_281;
const SPELL_HOLY_STRIKE: u32 = 17_284;
/// Restores full HP/mana and triggers the reveal stun. upstream: `SPELL_BALNAZZARTRANSFORM`.
const SPELL_BALNAZZAR_TRANSFORM: u32 = 17_288;
// Balnazzar (true form) spells.
const SPELL_SHADOW_SHOCK: u32 = 17_399;
const SPELL_MIND_BLAST: u32 = 17_287;
const SPELL_PSYCHIC_SCREAM: u32 = 13_704;
const SPELL_SLEEP: u32 = 12_098;
const SPELL_MIND_CONTROL: u32 = 15_690;

/// He reveals his demonic form below this health fraction. upstream: `GetHealthPercent() < 40.0f`.
const BALNAZZAR_TRANSFORM_PCT: f32 = 0.40;
/// The main-hand virtual-weapon slot, cleared on transform (Balnazzar wields nothing). upstream:
/// `SetEquipmentSlots` + `SetSheath(SHEATH_STATE_UNARMED)`.
const VIRTUAL_SLOT_MAIN_HAND: u8 = 0;

/// upstream: `boss_dathrohan_balnazzarAI`.
pub struct BalnazzarAi {
    mind_blast_ms: u32,
    crusaders_hammer_ms: u32,
    crusader_strike_ms: u32,
    holy_strike_ms: u32,
    shadow_shock_ms: u32,
    psychic_scream_ms: u32,
    deep_sleep_ms: u32,
    mind_control_ms: u32,
    /// Whether he has shed the Dathrohan disguise. upstream: `m_bTransformed`.
    transformed: bool,
}

impl Default for BalnazzarAi {
    fn default() -> Self {
        BalnazzarAi {
            mind_blast_ms: 6_000,
            crusaders_hammer_ms: 8_000,
            crusader_strike_ms: 12_000,
            holy_strike_ms: 18_000,
            shadow_shock_ms: 4_000,
            psychic_scream_ms: 16_000,
            deep_sleep_ms: 20_000,
            mind_control_ms: 10_000,
            transformed: false,
        }
    }
}

impl CreatureScript for BalnazzarAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        let was_transformed = self.transformed;
        *self = BalnazzarAi::default();
        // A wipe after the reveal restores the Dathrohan disguise. upstream: the
        // `if (GetEntry() == NPC_BALNAZZAR) UpdateEntry(NPC_DATHROHAN)` in `Reset`.
        if was_transformed {
            ctx.morph(NPC_DATHROHAN);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_BALNAZZAR_AGGRO, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_BALNAZZAR_DEATH, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();

        // Mind Blast runs in both forms (the timer carries across the transform).
        if self.mind_blast_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MIND_BLAST)
            {
                self.mind_blast_ms = urand(15_000, 20_000);
            }
        } else {
            self.mind_blast_ms -= diff;
        }

        if self.transformed {
            // Shadow Shock on the tank.
            if self.shadow_shock_ms <= diff {
                if let Some(victim) = ctx.victim()
                    && ctx.cast(victim, SPELL_SHADOW_SHOCK)
                {
                    self.shadow_shock_ms = 11_000;
                }
            } else {
                self.shadow_shock_ms -= diff;
            }
            // Psychic Scream on a random foe.
            if self.psychic_scream_ms <= diff {
                if let Some(target) = ctx.random_attacker()
                    && ctx.cast(target, SPELL_PSYCHIC_SCREAM)
                {
                    self.psychic_scream_ms = 20_000;
                }
            } else {
                self.psychic_scream_ms -= diff;
            }
            // Sleep on a random foe.
            if self.deep_sleep_ms <= diff {
                if let Some(target) = ctx.random_attacker()
                    && ctx.cast(target, SPELL_SLEEP)
                {
                    self.deep_sleep_ms = 15_000;
                }
            } else {
                self.deep_sleep_ms -= diff;
            }
            // Mind Control on the tank.
            if self.mind_control_ms <= diff {
                if let Some(victim) = ctx.victim()
                    && ctx.cast(victim, SPELL_MIND_CONTROL)
                {
                    self.mind_control_ms = 15_000;
                }
            } else {
                self.mind_control_ms -= diff;
            }
            return;
        }

        // Disguise (Dathrohan) kit.
        if self.crusaders_hammer_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_CRUSADERS_HAMMER)
            {
                self.crusaders_hammer_ms = 12_000;
            }
        } else {
            self.crusaders_hammer_ms -= diff;
        }
        if self.crusader_strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_CRUSADER_STRIKE)
            {
                self.crusader_strike_ms = 15_000;
            }
        } else {
            self.crusader_strike_ms -= diff;
        }
        if self.holy_strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_HOLY_STRIKE)
            {
                self.holy_strike_ms = 15_000;
            }
        } else {
            self.holy_strike_ms -= diff;
        }
        // Below 40% he reveals his true form, restored to full health.
        if ctx.health_pct() < BALNAZZAR_TRANSFORM_PCT && ctx.cast(me, SPELL_BALNAZZAR_TRANSFORM) {
            ctx.morph(NPC_BALNAZZAR);
            ctx.script_text(SAY_BALNAZZAR_TRANSFORM, None);
            ctx.clear_virtual_item(VIRTUAL_SLOT_MAIN_HAND);
            self.transformed = true;
        }
    }
}

// ── boss_baroness_anastari ───────────────────────────────────────────────────────────────────────
// upstream: boss_baroness_anastari.cpp. The banshee rains Banshee Wail and Silence and curses
// herself, but her signature is Possess: she seizes a raider's mind (the engine's charm subsystem
// drives the possessed player against their allies), cloaks herself invisible, and rides them until
// the raid beats the puppet below half health — then releases. If her threat empties while she
// possesses (everyone is dead or has fled), the hold breaks. Instance-independent.

const SPELL_BANSHEE_WAIL: u32 = 16_565;
const SPELL_BANSHEE_CURSE: u32 = 16_867;
const SPELL_ANASTARI_SILENCE: u32 = 18_327;
/// Seizes a player's mind — an `AURA_MOD_POSSESS` the charm subsystem turns against their allies.
/// upstream: `SPELL_POSSESS`.
const SPELL_POSSESS: u32 = 17_244;
/// The visual laid on the possessed player. upstream: `SPELL_POSSESSED`.
const SPELL_POSSESSED: u32 = 17_246;
/// Cloaks the Baroness while she rides her puppet. upstream: `SPELL_POSSESS_INV`.
const SPELL_POSSESS_INV: u32 = 17_250;
/// She releases the puppet once it drops to half health (`hp * 2 <= max`). upstream: the
/// `GetHealth() <= GetMaxHealth() * .5f` check.
const ANASTARI_RELEASE_NUMERATOR: u32 = 2;
/// How often she re-checks the possessed player while riding it. upstream: the 1 s
/// `m_uiPossessEndTimer` loop / `ForcePeriodicity(1000)`.
const ANASTARI_POSSESS_POLL_MS: u32 = 1_000;

/// upstream: `boss_baroness_anastariAI`.
pub struct AnastariAi {
    banshee_wail_ms: u32,
    banshee_curse_ms: u32,
    silence_ms: u32,
    possess_ms: u32,
    /// Countdown to the next possessed-player check (`0` = not possessing). upstream:
    /// `m_uiPossessEndTimer`.
    possess_poll_ms: u32,
    /// The raider she currently rides. upstream: `m_possessedPlayer`.
    possessed_player: Option<ObjectGuid>,
}

impl Default for AnastariAi {
    fn default() -> Self {
        AnastariAi {
            banshee_wail_ms: 0,
            banshee_curse_ms: 10_000,
            silence_ms: 25_000,
            possess_ms: 15_000,
            possess_poll_ms: 0,
            possessed_player: None,
        }
    }
}

impl AnastariAi {
    /// Releases the possessed player and uncloaks the Baroness. upstream: removing `POSSESS_INV` /
    /// `POSSESSED` / `POSSESS`.
    fn release_possess(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.remove_aura(SPELL_POSSESS_INV);
        if let Some(player) = self.possessed_player {
            ctx.creature_remove_aura(player, SPELL_POSSESSED);
            ctx.creature_remove_aura(player, SPELL_POSSESS);
        }
        self.possess_poll_ms = 0;
        self.possessed_player = None;
    }
}

impl CreatureScript for AnastariAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = AnastariAi::default();
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe/leash while she rides a puppet frees it. upstream: the leashing-check charm break.
        if self.possess_poll_ms > 0 {
            self.release_possess(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // While riding a puppet she is cloaked and inert — poll for its release.
        if self.possess_poll_ms > 0 {
            if self.possess_poll_ms <= diff {
                if !ctx.has_aura(SPELL_POSSESS_INV) {
                    // The cloak is gone (dispelled / expired) — the hold is over.
                    self.possess_poll_ms = 0;
                    self.possessed_player = None;
                } else if let Some(player) = self.possessed_player {
                    let max = ctx.unit_max_health(player);
                    let hp = ctx.unit_health(player);
                    if max == 0 || hp == 0 {
                        // The puppet died or left — uncloak.
                        ctx.remove_aura(SPELL_POSSESS_INV);
                        self.possess_poll_ms = 0;
                        self.possessed_player = None;
                    } else if hp * ANASTARI_RELEASE_NUMERATOR <= max || ctx.threat_list_size() <= 1
                    {
                        // The raid beat the puppet below half (or her threat emptied) — release.
                        self.release_possess(ctx);
                    } else {
                        self.possess_poll_ms = ANASTARI_POSSESS_POLL_MS;
                    }
                } else {
                    self.possess_poll_ms = 0;
                }
            } else {
                self.possess_poll_ms -= diff;
            }
        }

        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Banshee Wail on a random raider.
        if self.banshee_wail_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_BANSHEE_WAIL)
            {
                self.banshee_wail_ms = urand(2_000, 3_000);
            }
        } else {
            self.banshee_wail_ms -= diff;
        }
        // Banshee Curse on herself.
        if self.banshee_curse_ms <= diff {
            if ctx.cast(me, SPELL_BANSHEE_CURSE) {
                self.banshee_curse_ms = 20_000;
            }
        } else {
            self.banshee_curse_ms -= diff;
        }
        // Silence a random raider.
        if self.silence_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_ANASTARI_SILENCE)
            {
                self.silence_ms = 25_000;
            }
        } else {
            self.silence_ms -= diff;
        }
        // Possess a raider other than the tank — the charm subsystem turns them on their allies
        // while she hides. upstream:
        // `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1, SPELL_POSSESS, SELECT_FLAG_PLAYER)`.
        if self.possess_ms <= diff {
            if self.possessed_player.is_none()
                && let Some(player) = ctx.random_player_attacker_skip_top()
                && ctx.cast(player, SPELL_POSSESS)
            {
                ctx.cast(player, SPELL_POSSESSED);
                ctx.cast(me, SPELL_POSSESS_INV);
                self.possessed_player = Some(player);
                self.possess_poll_ms = ANASTARI_POSSESS_POLL_MS;
                self.possess_ms = 30_000;
            }
        } else {
            self.possess_ms -= diff;
        }
    }
}

// ── mobs_spectral_ghostly_citizen (the haunted Stratholme townsfolk) ──────────────────────────────
// upstream: stratholmeScripts.cpp `mobs_spectral_ghostly_citizenAI`. The ghostly citizens shamble
// about with an Incorporeal Defense buff; an Egan's Blaster hit (the quest device) frees the trapped
// soul — they cast Soul Freed, freeze for two seconds, then summon a Freed Soul and vanish. They also
// answer player emotes: a dance calms them (they evade), a rude gesture earns a slap (or a rude one
// back from afar), and a wave / bow / kiss is returned in kind.

/// The citizen's buff + soul-freeing spells. upstream: the `SPELL_*` enums of the citizen + the
/// shared Egan's Blaster.
const SPELL_INCORPOREAL_DEFENSE: u32 = 16_331;
const SPELL_SOUL_FREED: u32 = 17_370;
const SPELL_SUMMON_FREED_SOUL: u32 = 17_408;
const SPELL_EGAN_BLASTER: u32 = 17_368;
const SPELL_SLAP: u32 = 6_754;
/// How long the freed citizen stands stunned before vanishing. upstream: `m_uiDieTimer` (2000).
const CITIZEN_DIE_MS: u32 = 2_000;
/// A slap only lands in melee reach; farther off the citizen just gestures rudely back. upstream:
/// `IsWithinDistInMap(pPlayer, INTERACTION_DISTANCE)`.
const CITIZEN_INTERACTION_RANGE: f32 = 5.0;
/// The `/emote` ids the citizen answers. upstream: SharedDefines.h `TEXTEMOTE_*`.
const TEXTEMOTE_BOW: u32 = 17;
const TEXTEMOTE_DANCE: u32 = 34;
const TEXTEMOTE_KISS: u32 = 58;
const TEXTEMOTE_RUDE: u32 = 77;
const TEXTEMOTE_WAVE: u32 = 101;
/// The one-shot animations it plays back. upstream: SharedDefines.h `EMOTE_ONESHOT_*`.
const EMOTE_ONESHOT_BOW: u32 = 2;
const EMOTE_ONESHOT_WAVE: u32 = 3;
const EMOTE_ONESHOT_RUDE: u32 = 14;
const EMOTE_ONESHOT_FLEX: u32 = 23;

/// upstream: `mobs_spectral_ghostly_citizenAI` — an Incorporeal-Defense townsperson freed by Egan's
/// Blaster (Soul Freed → 2 s freeze → Summon Freed Soul → despawn) that also answers player emotes.
#[derive(Default)]
pub struct GhostlyCitizenAi {
    /// Counts down once freed; on zero it summons the soul and vanishes. upstream: `m_uiDieTimer`.
    die_ms: u32,
    /// Whether Egan's Blaster has freed this citizen's soul. upstream: `m_bIsTagged`.
    freed: bool,
}

impl CreatureScript for GhostlyCitizenAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.die_ms = CITIZEN_DIE_MS;
        self.freed = false;
        // Re-raise the Incorporeal Defense buff and return to normal movement. upstream: `Reset` +
        // `JustRespawned` (combat-script off, combat movement on).
        ctx.set_combat_script(false);
        ctx.set_combat_movement(true);
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_INCORPOREAL_DEFENSE, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_INCORPOREAL_DEFENSE,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // Egan's Blaster frees the soul: cast Soul Freed and freeze in place for the death countdown.
        // upstream: `SpellHit` — Soul Freed + combat-script on + combat movement off.
        if !self.freed && spell == SPELL_EGAN_BLASTER {
            self.freed = true;
            let me = ctx.me();
            ctx.cast(me, SPELL_SOUL_FREED);
            ctx.set_combat_script(true);
            ctx.set_combat_movement(false);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Once freed, count down then release the Freed Soul and vanish. (Melee otherwise runs in the
        // engine.) upstream: the `m_bIsTagged` arm of `UpdateAI`.
        if !self.freed {
            return;
        }
        if self.die_ms <= diff {
            // upstream: `m_creature->CastSpell(nullptr, SPELL_SUMMON_FREED_SOUL, …)`.
            ctx.cast_triggered_untargeted(SPELL_SUMMON_FREED_SOUL);
            ctx.despawn();
        } else {
            self.die_ms -= diff;
        }
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        // upstream: `ReceiveEmote`.
        match emote {
            // A dance soothes the restless citizen — it calms and resets.
            TEXTEMOTE_DANCE => ctx.enter_evade(),
            // A rude gesture earns a slap up close, or a rude one back from afar.
            TEXTEMOTE_RUDE => {
                if ctx.within_dist(player, CITIZEN_INTERACTION_RANGE) {
                    ctx.cast(player, SPELL_SLAP);
                } else {
                    ctx.emote(EMOTE_ONESHOT_RUDE);
                }
            }
            TEXTEMOTE_WAVE => ctx.emote(EMOTE_ONESHOT_WAVE),
            TEXTEMOTE_BOW => ctx.emote(EMOTE_ONESHOT_BOW),
            TEXTEMOTE_KISS => ctx.emote(EMOTE_ONESHOT_FLEX),
            _ => {}
        }
    }
}

// ── mob_restless_soul (the Restless Soul quest target) ───────────────────────────────────────────
// upstream: stratholmeScripts.cpp `mob_restless_soulAI`. A wandering soul for the quest "Restless
// Soul" (5282): hit it with Egan's Blaster while on the quest and a second later it transforms into a
// Freed Soul (UpdateEntry), thanks you with a random line, hands the tagger group quest credit, and
// fades after a minute.

/// The Restless Soul and the Freed Soul it becomes. upstream: `NPC_RESTLESS_SOUL` / `NPC_FREED_SOUL`.
const NPC_RESTLESS_SOUL: u32 = 11_122;
const NPC_FREED_SOUL: u32 = 11_136;
/// The quest the tagger must be on for the blaster to free the soul. upstream: `QUEST_RESTLESS_SOUL`.
const QUEST_RESTLESS_SOUL: u32 = 5_282;
/// The freed soul's thanks — chosen from these four, or silence (the roll spans seven). upstream:
/// `SAY_ZAPPED0..3` under `urand(0, 6)`.
const SAY_RESTLESS_ZAPPED: [i32; 4] = [-1_329_000, -1_329_001, -1_329_002, -1_329_003];
/// Delay from the blaster hit to the transformation. upstream: `m_uiDieTimer` (1000).
const RESTLESS_FREE_MS: u32 = 1_000;
/// How long the Freed Soul lingers before despawning. upstream: `ForcedDespawn(60000)`.
const FREED_SOUL_DESPAWN_MS: u32 = 60_000;

/// upstream: `mob_restless_soulAI` — freed by a quest-taker's Egan's Blaster, it morphs to a Freed
/// Soul, thanks the tagger (group credit), and fades.
pub struct RestlessSoulAi {
    /// The player who freed it (gets the kill-credit). upstream: `m_taggerGuid`.
    tagger: Option<ObjectGuid>,
    /// Counts down once tagged to the transformation. upstream: `m_uiDieTimer`.
    free_ms: u32,
    /// Whether a valid blaster hit has freed it. upstream: `m_bIsTagged`.
    tagged: bool,
}

impl Default for RestlessSoulAi {
    fn default() -> Self {
        RestlessSoulAi {
            tagger: None,
            free_ms: RESTLESS_FREE_MS,
            tagged: false,
        }
    }
}

impl CreatureScript for RestlessSoulAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = RestlessSoulAi::default();
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // A quest-taker's Egan's Blaster tags it (once). upstream: `SpellHit` — player caster + the
        // blaster + the quest INCOMPLETE.
        if !self.tagged
            && spell == SPELL_EGAN_BLASTER
            && caster.is_player()
            && ctx.quest_incomplete(caster, QUEST_RESTLESS_SOUL)
        {
            self.tagged = true;
            self.tagger = Some(caster);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.tagged || self.free_ms == 0 {
            return;
        }
        if self.free_ms <= diff {
            self.free_ms = 0;
            // Become a Freed Soul, thank the freer (sometimes), credit the tagger's group, and fade.
            // upstream: `UpdateEntry` + a `urand(0, 6)` line + `RewardPlayerAndGroupAtEventCredit` +
            // `ForcedDespawn(60000)`.
            ctx.morph(NPC_FREED_SOUL);
            ctx.despawn_after(FREED_SOUL_DESPAWN_MS);
            if let Some(&line) = SAY_RESTLESS_ZAPPED.get(urand(0, 6) as usize) {
                ctx.script_text(line, None);
            }
            if let Some(tagger) = self.tagger {
                ctx.kill_credit(tagger, NPC_RESTLESS_SOUL);
            }
        } else {
            self.free_ms -= diff;
        }
    }
}

// ── instance_stratholme (the map-329 backbone) ───────────────────────────────────────────────────
// upstream: stratholme.cpp `instance_stratholme`. Ports the encounter-slot state machine and the
// door/gate surface (the ziggurat doors, the Baron door, the gauntlet/slaughter ports), the
// 45-minute Baron run (Ysida rescue), the Ramstein abomination gauntlet + the mindless-undead /
// Black Guard waves, the Barthilas patrol-run, npc_aurius, the postmaster, the ziggurat
// acolyte/crystal SPECIAL chain (each ziggurat's cleared acolytes shatter its Thuzadin crystal;
// all three raise their slots to SPECIAL and open the way to Slaughter Square), and the Scarlet
// Bastion defense chain (defense-point groups, Timmy the Cruel, the scarlet-guard reinforcements,
// the Scourge invader waves). Still missing: the two gate traps + their plagued-critter waves —
// upstream springs them by scanning player/pet positions every `Update` tick, and `MapScript` has
// no player-position surface (no DBC areatrigger exists at either trap square either); see
// reports/parity/DUNGEON_AUDIT_scholo_strat.md SS-3.

/// Encounter slots. upstream: `stratholme.h` `TYPE_*`.
pub const TYPE_BARON_RUN: u32 = 0;
pub const TYPE_BARONESS: u32 = 1;
pub const TYPE_NERUB: u32 = 2;
pub const TYPE_PALLID: u32 = 3;
pub const TYPE_RAMSTEIN: u32 = 4;
pub const TYPE_BARON: u32 = 5;
pub const TYPE_BARTHILAS_RUN: u32 = 6;
pub const TYPE_AURIUS: u32 = 7;
pub const TYPE_BLACK_GUARDS: u32 = 8;
pub const TYPE_POSTMASTER: u32 = 9;
/// The number of encounter slots. upstream: `MAX_ENCOUNTER`.
const MAX_ENCOUNTER: usize = 10;

/// The bosses whose deaths drive the encounter slots. upstream: `NPC_*` (`OnCreatureDeath`).
const NPC_BARONESS_ANASTARI: u32 = 10_436;
const NPC_NERUBENKAN: u32 = 10_437;
const NPC_MALEKI_THE_PALLID: u32 = 10_438;
const NPC_RAMSTEIN: u32 = 10_439;
const NPC_BARON: u32 = 10_440;
/// The slaughter-square abominations; the last one's death looses Ramstein. upstream:
/// `NPC_ABOM_BILE` / `NPC_ABOM_VENOM`.
const NPC_ABOM_BILE: u32 = 10_416;
const NPC_ABOM_VENOM: u32 = 10_417;
/// Where Ramstein the Gorger crashes in. upstream: `stratholmeLocation[2]`.
const RAMSTEIN_POS: (f32, f32, f32, f32) = (4032.643, -3378.546, 119.752, 4.74);
/// The Baron's call announcing Ramstein. upstream: `SAY_ANNOUNCE_RAMSTEIN`.
const SAY_ANNOUNCE_RAMSTEIN: i32 = -1_329_013;
/// The Baron's gloat once the Black Guards fall and the way to his throne opens. upstream:
/// `SAY_UNDEAD_DEFEAT`.
const SAY_UNDEAD_DEFEAT: i32 = -1_329_014;
/// The slaughter port the abominations shamble toward while the gauntlet holds (a random point
/// within 10 yd of it). upstream: `GO_PORT_SLAUGHTER`'s position + `GetRandomPoint(door, 10.0f)`.
const GO_PORT_SLAUGHTER_POS: (f32, f32, f32) = (4037.15, -3469.15, 121.804);
const SLAUGHTER_MARCH_RADIUS: f32 = 10.0;
/// The first idle-abomination march is armed 20 s after the slaughter square opens; each following
/// one 30–45 s later. upstream: the `20 * IN_MILLISECONDS` `m_slaughterSquareTimer` seed and its
/// `urand(30, 45) * IN_MILLISECONDS` reset.
const SLAUGHTER_SQUARE_START_MS: u32 = 20_000;
/// The centre of the slaughter square — where the Mindless Undead flood (within 20 yd) and the
/// released Black Guards (within 10 yd) run. upstream: `stratholmeLocation[5]`.
const SLAUGHTER_SQUARE_CENTER: (f32, f32, f32) = (4033.044, -3431.031, 119.055);
/// How far the Mindless Undead scatter around the square centre as they pour in. upstream: the
/// `GetRandomPoint(stratholmeLocation[5], 20.0f)` in the summon loop.
const MINDLESS_SCATTER: f32 = 20.0;
/// The search radius around the Baron the Black Guard march-out sweeps (only the five summoned
/// guards carry the entry). Native: upstream iterates its stored `m_guardGUIDs` instead of a
/// spatial search.
const BLACK_GUARD_SEARCH_RADIUS: f32 = 80.0;
/// The Slaughterhouse door is opened for Ramstein's entrance, then shut after this delay. upstream:
/// the `10 * IN_MILLISECONDS` `m_slaughterDoorTimer`.
const SLAUGHTER_DOOR_CLOSE_MS: u32 = 10_000;
/// The post-Ramstein zombie flood + its 5 Black Guards. upstream: `NPC_MINDLESS_UNDEAD` /
/// `NPC_BLACK_GUARD`.
const NPC_MINDLESS_UNDEAD: u32 = 11_030;
const NPC_BLACK_GUARD: u32 = 10_394;
/// The Mindless Undead spawn point + the Black Guard spawn point. upstream: `stratholmeLocation[4]`
/// / `stratholmeLocation[6]`.
const MINDLESS_SPAWN: (f32, f32, f32, f32) = (3969.357, -3391.871, 119.116, 5.91);
const BLACK_GUARD_SPAWN: (f32, f32, f32, f32) = (4032.602, -3378.506, 119.752, 4.74);
/// How many Mindless Undead flood in, the spawn cadence, and the Black Guard count + their
/// march-out delay. upstream: the `30` cap / `400 ms` / `5` guards / `60 s` timer.
const MINDLESS_TOTAL: u32 = 30;
const MINDLESS_SPAWN_MS: u32 = 400;
const BLACK_GUARD_COUNT: u32 = 5;
const BLACK_GUARDS_MARCH_MS: u32 = 60_000;

/// Barthilas the Patrol, who flees to warn the Baron. upstream: `NPC_BARTHILAS`.
const NPC_BARTHILAS: u32 = 10_435;
/// Barthilas's warning. upstream: `SAY_WARN_BARON`.
const SAY_WARN_BARON: i32 = -1_329_008;
/// Where Barthilas runs to (the door), then teleports to (his throne). upstream:
/// `stratholmeLocation[0]` / `stratholmeLocation[1]`.
const BARTHILAS_DOOR_POS: (f32, f32, f32) = (3725.577, -3599.484, 142.367);
const BARTHILAS_THRONE_POS: (f32, f32, f32, f32) = (4068.284, -3535.678, 122.771, 2.50);
/// How long his door-run lasts before he teleports to the throne. upstream: the `8 * IN_MILLISECONDS`.
const BARTHILAS_RUN_MS: u32 = 8_000;

/// The three ziggurat doors (Baroness / Nerub'enkan / Maleki). upstream: `GO_ZIGGURAT_DOOR_1..3`.
const GO_ZIGGURAT_DOOR_BARONESS: u32 = 175_380;
const GO_ZIGGURAT_DOOR_NERUB: u32 = 175_379;
const GO_ZIGGURAT_DOOR_PALLID: u32 = 175_381;
/// The Ramstein side gate + the Baron (Slaughterhouse inner) door. upstream: `GO_ZIGGURAT_DOOR_4/5`.
const GO_ZIGGURAT_DOOR_RAMSTEIN: u32 = 175_405;
const GO_ZIGGURAT_DOOR_BARON: u32 = 175_796;
/// The gauntlet→slaughter ports (open once all three ziggurats are cleared). upstream:
/// `GO_PORT_GAUNTLET` / `GO_PORT_SLAUGHTER`.
const GO_PORT_GAUNTLET: u32 = 175_374;
const GO_PORT_SLAUGHTER: u32 = 175_373;
/// The slaughter-square side gate, opened on Ramstein's death. upstream: `GO_PORT_SLAUGHTER_GATE`.
const GO_PORT_SLAUGHTER_GATE: u32 = 175_358;
// The first gauntlet gate (175357) is bound to [`GauntletGate`] by entry in `lib.rs`; using it
// starts the Baron run.
/// The first gauntlet gate — spawned carrying `GO_FLAG_LOCKED` so the client honors its
/// Key-to-the-City lock (the DB template lacks the flag). upstream: `GO_GAUNTLET_GATE1`.
const GO_GAUNTLET_GATE1: u32 = 175_357;
/// `GAMEOBJECT_FLAGS` `GO_FLAG_LOCKED`. upstream: SharedDefines.h (`0x02`).
const GO_FLAG_LOCKED: u32 = 0x02;
/// Ysida's cage, opened when the run resolves. upstream: `GO_YSIDA_CAGE`.
const GO_YSIDA_CAGE: u32 = 181_071;

/// Ysida Harmon, the hostage. upstream: `NPC_YSIDA`.
const NPC_YSIDA: u32 = 16_031;
/// Where the Baron run summons Ysida caged. upstream: `stratholmeLocation[7]`.
const YSIDA_CAGE_POS: (f32, f32, f32, f32) = (4044.78, -3333.68, 115.53, 4.15);
/// Where Ysida walks (or is re-summoned) once the run resolves — just outside the cage. upstream:
/// `stratholmeLocation[8]` ("Ysida move/death loc").
const YSIDA_MOVE_POS: (f32, f32, f32, f32) = (4041.9, -3337.6, 115.06, 3.82);
/// Permanent Feign Death, laid on the Ysida re-summoned after a failed run so re-entrants see the
/// outcome. upstream: the hardcoded `29266` in `OnPlayerEnter` ("Guesswork - Feign Death").
const SPELL_YSIDA_FEIGN_DEATH: u32 = 29_266;

/// The Baron-run aura/spells. upstream: `SPELL_BARON_ULTIMATUM`/`_SOUL_DRAIN`/`SPELL_YSIDA_FREED`.
const SPELL_BARON_ULTIMATUM: u32 = 27_861;
const SPELL_BARON_SOUL_DRAIN: u32 = 27_640;
const SPELL_YSIDA_FREED: u32 = 27_773;
// The run completion credits the *Dead Man's Plea* (8945) kill objective via NPC_YSIDA — the credit
// is keyed on the slain-NPC objective (`RewardMapPlayers { kill_credit_npc: NPC_YSIDA }`), so the
// quest id itself is not referenced here.

/// The Baron-run announcements (`script_texts`). upstream: `SAY_ANNOUNCE_RUN_*` / `SAY_YSIDA_*` /
/// `SAY_EPILOGUE`.
const SAY_ANNOUNCE_RUN_START: i32 = -1_329_009;
const SAY_ANNOUNCE_RUN_10_MIN: i32 = -1_329_010;
const SAY_ANNOUNCE_RUN_5_MIN: i32 = -1_329_011;
const SAY_YSIDA_RUN_5_MIN: i32 = -1_329_019;
const SAY_ANNOUNCE_RUN_FAIL: i32 = -1_329_012;
const SAY_YSIDA_RUN_FAIL: i32 = -1_329_020;
const SAY_EPILOGUE: i32 = -1_329_015;

/// The full run length and its warning marks. upstream: the `45/10/5 * MINUTE` `m_baronRunTimer`.
const BARON_RUN_MS: u32 = 45 * 60_000;
const BARON_RUN_10_MIN_MS: u32 = 10 * 60_000;
const BARON_RUN_5_MIN_MS: u32 = 5 * 60_000;
const BARON_RUN_YSIDA_MS: u32 = 5 * 60_000 - 10_000;
/// The pause between the Baron's failure yell and Ysida's. upstream: the `8 * IN_MILLISECONDS` reset.
const BARON_RUN_FAIL_GAP_MS: u32 = 8_000;

/// Aurius, the ally who joins the Baron fight once given the Medallion of Faith. upstream:
/// `NPC_AURIUS`.
const NPC_AURIUS: u32 = 10_917;
/// *The Medallion of Faith* — turning it in to Aurius enlists him. upstream: `QUEST_MEDALLION_FAITH`.
const QUEST_MEDALLION_FAITH: u32 = 5122;
/// Aurius's three greeting pages: before the Medallion is turned in, after he is enlisted, and
/// after the Baron falls with his help. upstream: `GOSSIP_TEXT_AURIUS_1` / `_2` / `_3`
/// (`stratholmeScripts.cpp:311-313`).
const GOSSIP_TEXT_AURIUS_1: u32 = 3755;
const GOSSIP_TEXT_AURIUS_2: u32 = 3756;
const GOSSIP_TEXT_AURIUS_3: u32 = 3757;
/// Aurius's lines. upstream: `SAY_AURIUS_AGGRO` / `SAY_AURIUS_DEATH`.
const SAY_AURIUS_AGGRO: i32 = -1_329_021;
const SAY_AURIUS_DEATH: i32 = -1_329_022;
/// The escort faction Aurius adopts to fight the Baron. upstream: `FACTION_VICTIM`.
const FACTION_VICTIM: u32 = 42;
/// Where Aurius is teleported to engage the Baron (the Baron's throne spawn). upstream: the
/// `GetRandomPoint` near the Baron in the `m_auriusSummonTimer` block.
const AURIUS_ENGAGE_POS: (f32, f32, f32, f32) = (4035.83, -3336.31, 115.144, 4.677);
/// The delay from the Baron's engage to Aurius joining. upstream: the `5 * IN_MILLISECONDS` timer.
const AURIUS_SUMMON_MS: u32 = 5_000;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: Unit.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: Unit.h.
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// `UNIT_NPC_FLAG_QUESTGIVER | _GOSSIP`, hidden while Aurius fights (restored on the Baron's fall)
/// and while Ysida sits caged (restored only when the run succeeds). upstream: Unit.h.
const NPC_FLAGS_QUESTGIVER_GOSSIP: u32 = NPC_FLAG_QUESTGIVER | NPC_FLAG_GOSSIP;
/// `UNIT_STAND_STATE_STAND` — Aurius rises from his knees when he joins the Baron fight. upstream:
/// Unit.h.
const STAND_STATE_STAND: u8 = 0;
/// `UNIT_STAND_STATE_DEAD` — Aurius feigns death after the Baron falls. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
/// `UNIT_STAND_STATE_KNEEL` — Aurius kneels in the Chapel until he is enlisted. upstream: Unit.h.
const STAND_STATE_KNEEL: u8 = 8;

/// The ziggurat acolytes and the Thuzadin crystals they guard. upstream: `NPC_THUZADIN_ACOLYTE` /
/// `NPC_CRYSTAL`.
const NPC_THUZADIN_ACOLYTE: u32 = 10_399;
const NPC_CRYSTAL: u32 = 10_415;
/// The crystal's self-destruct once its ziggurat's acolytes are dead. upstream: `SPELL_SUICIDE`.
const SPELL_SUICIDE: u32 = 7;
/// The number of ziggurats (Baroness / Nerub'enkan / Maleki). upstream: `MAX_ZIGGURATS`.
const MAX_ZIGGURATS: usize = 3;
/// The zone announcement as each ziggurat's crystal shatters, indexed by ziggurat. upstream:
/// `SAY_ANNOUNCE_ZIGGURAT_1..3`.
const SAY_ANNOUNCE_ZIGGURAT: [i32; MAX_ZIGGURATS] = [-1_329_004, -1_329_005, -1_329_006];
/// Rivendare's call as the way to Slaughter Square opens. upstream: `SAY_ANNOUNCE_RIVENDARE`.
const SAY_ANNOUNCE_RIVENDARE: i32 = -1_329_007;
/// The three ziggurat doors' spawn points (Baroness / Nerub'enkan / Maleki — the `TYPE_BARONESS +
/// i` order), the anchors the acolyte/crystal sort bins against. The C++ sorts against the live
/// door objects at the first ziggurat-boss kill; the doors are static DB spawns (world DB
/// `gameobject` entries 175380 / 175379 / 175381 on map 329), so the port bins each acolyte and
/// crystal as it spawns. upstream: `DoSortZiggurats`.
const ZIGGURAT_DOOR_POS: [(f32, f32); MAX_ZIGGURATS] = [
    (3853.47, -3722.94),
    (3851.70, -3522.96),
    (4038.13, -3649.91),
];
/// An acolyte belongs to the ziggurat whose door is within 35 yd (2D); its crystal binds within
/// 50 yd. The announcer acolyte (spawned high above, outside the map) is farther than both from
/// every door, so it stays unbinned — matching the C++'s explicit exclusion. upstream:
/// `DoSortZiggurats`' `IsWithinDistInMap(pZigguratDoor, 35.0f/50.0f, false)`.
const ACOLYTE_SORT_RANGE: f32 = 35.0;
const CRYSTAL_SORT_RANGE: f32 = 50.0;

/// The ziggurat door for a given ziggurat slot.
fn ziggurat_door(slot: u32) -> Option<u32> {
    match slot {
        TYPE_BARONESS => Some(GO_ZIGGURAT_DOOR_BARONESS),
        TYPE_NERUB => Some(GO_ZIGGURAT_DOOR_NERUB),
        TYPE_PALLID => Some(GO_ZIGGURAT_DOOR_PALLID),
        _ => None,
    }
}

// ── the Scarlet Bastion defense chain ────────────────────────────────────────────────────────────
// upstream: stratholme.cpp `DoScarletBastionDefense` and its `OnCreatureCreate`/`OnCreatureDeath`
// defense-point sort: the Crimson defenders are binned by spawn distance to eight defense points;
// wiping a bin fires its step — defenders falling back, Timmy the Cruel, scarlet-guard
// reinforcements, or a Scourge invader wave (Balnazzar's death fires the Crimson Throne wave).

/// The Crimson defenders the defense-point sort tracks. upstream: `NPC_CRIMSON_*`.
const NPC_CRIMSON_INITIATE: u32 = 10_420;
const NPC_CRIMSON_GALLANT: u32 = 10_424;
const NPC_CRIMSON_GUARDSMAN: u32 = 10_418;
const NPC_CRIMSON_CONJURER: u32 = 10_419;
const NPC_CRIMSON_BATTLE_MAGE: u32 = 10_425;
/// The scarlet-guard reinforcements the Hall of Lights / Inner Bastion steps spawn. upstream:
/// `NPC_CRIMSON_MONK` / `NPC_CRIMSON_SORCERER`.
const NPC_CRIMSON_MONK: u32 = 11_043;
const NPC_CRIMSON_SORCERER: u32 = 10_422;
/// Timmy the Cruel — no static spawn; only the cleared courtyard summons him. upstream:
/// `NPC_TIMMY_THE_CRUEL`.
const NPC_TIMMY_THE_CRUEL: u32 = 10_808;
/// The Scourge invader waves' skeletons. upstream: `NPC_SKELETAL_GUARDIAN` /
/// `NPC_SKELETAL_BERSERKER`.
const NPC_SKELETAL_GUARDIAN: u32 = 10_390;
const NPC_SKELETAL_BERSERKER: u32 = 10_391;

/// The Scarlet Bastion defense steps. upstream: stratholme.h `BARRICADE..MAX_DEFENSE_POINTS`.
const BARRICADE: usize = 0;
const STAIRS: usize = 1;
const TIMMY: usize = 2;
const ENTRANCE: usize = 3;
const HALL_OF_LIGHTS: usize = 4;
const INNER_BASTION_1: usize = 5;
const INNER_BASTION_2: usize = 6;
const CRIMSON_THRONE: usize = 7;
const FIRST_BARRICADES: usize = 7;
const MAX_DEFENSE_POINTS: usize = 8;

/// The defenders' yell per step (`0` = a silent step). upstream: `ScarletEventYells`.
const SCARLET_EVENT_YELLS: [i32; 7] = [
    -1_329_023, -1_329_024, 0, -1_329_025, -1_329_026, -1_329_027, -1_329_028,
];
/// The eight defense points the Crimson defenders are binned around (2D). upstream:
/// `defensePoints`.
const DEFENSE_POINTS: [(f32, f32); MAX_DEFENSE_POINTS] = [
    (3662.84, -3175.15), // Last barricade before the Scarlet Bastion (courtyard)
    (3661.57, -3157.80), // Scarlet Bastion stairs (courtyard)
    (3668.60, -3183.31), // Courtyard mobs sort point (Timmy)
    (3646.49, -3072.84), // Scarlet Bastion entrance corridor
    (3599.28, -3107.91), // Hall of Lights
    (3485.98, -3087.02), // Inner Bastion: first corridor
    (3436.74, -3090.19), // Inner Bastion: second corridor
    (3661.89, -3192.89), // Barricades before the last one (courtyard)
];
/// The courtyard (Timmy) pack binds within 40 yd of its sort point; every other defense point
/// binds within 8 yd. upstream: `OnCreatureCreate`'s `40.0f` / `8.0f`.
const TIMMY_SORT_RANGE: f32 = 40.0;
const DEFENSE_POINT_RANGE: f32 = 8.0;
/// Guard spawn points ([0], [3], with facing) and the flanking posts each pair walks to.
/// upstream: `scarletGuards`.
const SCARLET_GUARDS: [(f32, f32, f32, f32); 6] = [
    (3598.213, -3094.812, 135.657, 5.3425), // Hall of Lights
    (3602.198, -3096.243, 134.120, 0.0),
    (3598.152, -3098.927, 134.120, 0.0),
    (3432.967, -3069.643, 136.529, 5.3425), // Inner Bastion
    (3441.795, -3077.431, 135.000, 0.0),
    (3437.445, -3080.316, 135.000, 0.0),
];
/// Scourge invader spawn points and rush targets, in spawn/target pairs from [1]; [0] is Timmy's
/// spawn point. [2]'s z is 134.18, the walkway's height; upstream's table reads 314.18, a digit
/// swap that sends the entrance wave at a point in the sky. See `UPSTREAM_BUGS.md` (Stratholme's
/// entrance invaders rush a point in the sky). upstream: `scourgeInvaders`.
const SCOURGE_INVADERS: [(f32, f32, f32, f32); 7] = [
    (3614.702, -3187.642, 131.406, 4.024), // Timmy. TIMMYYYYYYY !!!
    (3647.36, -3139.70, 134.78, 2.1962),   // Entrance
    (3642.50, -3106.24, 134.18, 0.5210),
    (3547.85, -3076.46, 135.00, 2.2269), // Inner Bastion
    (3512.21, -3066.85, 135.00, 3.7136),
    (3492.44, -3077.72, 135.00, 2.1680), // Crimson Throne
    (3443.18, -3083.90, 135.01, 2.1563),
];
/// The last-stand posts the surviving defenders fall back to ([0..3] = last barricade, [3..6] =
/// Bastion stairs). upstream: `scarletLastStand`.
const SCARLET_LAST_STAND: [(f32, f32, f32); 6] = [
    (3658.43, -3178.07, 126.696),
    (3665.62, -3173.88, 126.551),
    (3662.84, -3175.15, 126.559),
    (3656.91, -3161.94, 128.359),
    (3664.29, -3157.06, 128.357),
    (3661.57, -3157.80, 128.945),
];
/// How far around the rush anchor each invader scatters. upstream: `GetRandomPoint(…, 6.0f)`.
const INVADER_SCATTER: f32 = 6.0;
/// How many defenders fall back per step. upstream: `DoMoveBackDefenders`' `foundGuards == 3` cap.
const MAX_FALLBACK_DEFENDERS: usize = 3;

/// Whether `position` lies within `range` yards (2D) of a fixed `(x, y)` anchor. upstream:
/// `WorldObject::IsWithinDist2d`.
fn within_2d(position: &world_core::entities::Position, anchor: (f32, f32), range: f32) -> bool {
    let (dx, dy) = (position.x - anchor.0, position.y - anchor.1);
    dx * dx + dy * dy <= range * range
}

/// A map-329 [`Position`](world_core::entities::Position) from an `(x, y, z, o)` table row.
fn strat_pos((x, y, z, orientation): (f32, f32, f32, f32)) -> world_core::entities::Position {
    world_core::entities::Position {
        map: 329,
        zone: 0,
        x,
        y,
        z,
        orientation,
    }
}

// ── The gauntlet gate traps (the "rat traps") ───────────────────────────────────────────────────

/// The two 2×2 portcullis pairs the gate traps slam shut. upstream: `stratholme.h`
/// `GO_PORT_TRAP_GATE_1..4`.
const GO_PORT_TRAP_GATE_1: u32 = 175_351;
const GO_PORT_TRAP_GATE_2: u32 = 175_350;
const GO_PORT_TRAP_GATE_3: u32 = 175_355;
const GO_PORT_TRAP_GATE_4: u32 = 175_354;
/// Each trap's portcullis pair — Scarlet side, then Undead side. upstream: `stratholme.h`
/// `gates[]` (`gates[2 * gate]` / `gates[2 * gate + 1]`).
const GATE_TRAP_GATES: [[u32; 2]; 2] = [
    [GO_PORT_TRAP_GATE_1, GO_PORT_TRAP_GATE_2],
    [GO_PORT_TRAP_GATE_3, GO_PORT_TRAP_GATE_4],
];
/// The two trap squares (Scarlet side, Undead side). upstream: `stratholme.h` `gateTrap[]`
/// (whose first orientation is the literal `3.14159f`).
const GATE_TRAP_POINTS: [(f32, f32, f32, f32); 2] = [
    (3612.29, -3335.39, 124.077, std::f32::consts::PI),
    (3919.88, -3547.34, 134.269, 2.949_61),
];
/// A player (or a player's pet) this close to a trap square (2D) springs it. upstream: the
/// `IsWithinDist2d(…, 5.5f)` proximity scan in `instance_stratholme::Update`.
const GATE_TRAP_RANGE: f32 = 5.5;
/// A sprung trap rearms after 30 minutes. upstream: `m_gateTrapTimers[gate][0]`.
const GATE_TRAP_RESET_MS: u32 = 30 * 60_000;
/// The slammed portcullises swing open again after 20 s. upstream: `m_gateTrapTimers[gate][1]`.
const GATE_TRAP_REOPEN_MS: u32 = 20_000;
/// The plagued critters pour out 2 s after the gates slam. upstream: `m_gateTrapTimers[gate][2]`.
const GATE_TRAP_CRITTERS_MS: u32 = 2_000;
/// 30 critters per wave, scattered within 8 yd of the trap square. upstream:
/// `DoSpawnPlaguedCritters`' 30-iteration loop and `GetRandomPoint(…, 8.0f)`.
const GATE_TRAP_CRITTER_COUNT: u32 = 30;
const GATE_TRAP_CRITTER_RADIUS: f32 = 8.0;
/// The critter types — ONE is rolled per wave. upstream: `stratholme.h` `NPC_PLAGUED_RAT` /
/// `NPC_PLAGUED_MAGGOT` / `NPC_PLAGUED_INSECT` and the `plaguedCritters[]` table.
const NPC_PLAGUED_RAT: u32 = 10_441;
const NPC_PLAGUED_INSECT: u32 = 10_461;
const NPC_PLAGUED_MAGGOT: u32 = 10_536;
const PLAGUED_CRITTERS: [u32; 3] = [NPC_PLAGUED_RAT, NPC_PLAGUED_MAGGOT, NPC_PLAGUED_INSECT];
/// The invisible "Stratholme Trigger" the instance parks on each trap square as its proximity
/// sensor — a vanilla trigger template native to this map (the DB also spawns one at the Crimson
/// Throne; it never gets a gate notify and stays inert).
const NPC_STRATHOLME_TRIGGER: u32 = 14_646;
/// How exactly an arriving watcher must sit on a trap square to be adopted for it (2D yards).
const GATE_TRAP_WATCHER_MATCH: f32 = 1.0;
/// The instance data slots the watchers spring the traps through. Native plumbing, not an upstream
/// `TYPE_*` — upstream drives the traps off raw timers inside `Update`; these sit above
/// `MAX_ENCOUNTER`, so they never touch the persisted encounter slots.
pub const TYPE_GATE_TRAP_SCARLET: u32 = 10;
pub const TYPE_GATE_TRAP_UNDEAD: u32 = 11;
/// The slot the service gate hands the instance its live Barthilas read through: `1` when he is dead
/// or already fighting. Native plumbing for the same reason as the two above — upstream re-reads the
/// `Creature*` inline inside `SetData`, which a pure `MapScript` has no map access to do — and it
/// likewise sits above `MAX_ENCOUNTER`, so it never touches the persisted encounter slots.
pub const DATA_BARTHILAS_BUSY: u32 = 12;

/// The data slot carrying trap square `gate` (0 = Scarlet, anything else = Undead).
fn gate_trap_kind(gate: usize) -> u32 {
    if gate == 0 {
        TYPE_GATE_TRAP_SCARLET
    } else {
        TYPE_GATE_TRAP_UNDEAD
    }
}

/// Advances a running countdown by `diff`; `true` when this tick expired it (`0` = idle). The
/// shared shape of upstream's `if (timer) { if (timer <= diff) { fire; timer = 0; } else timer -=
/// diff; }` blocks, used by the three per-gate trap clocks.
fn tick_timer(timer: &mut u32, diff: u32) -> bool {
    if *timer == 0 {
        false
    } else if *timer <= diff {
        *timer = 0;
        true
    } else {
        *timer -= diff;
        false
    }
}

/// The proximity sensor of a gauntlet gate trap: the invisible Stratholme Trigger (14646) the
/// instance parks on each trap square. Upstream scans every player (and their pet) against the
/// trap squares each `instance_stratholme::Update` tick; this engine's map scripts see no player
/// positions, so the parked watcher's sight hook carries the scan (the hidden-controller idiom —
/// cf. the Darrowshire controller). Any non-GM player, or a non-GM player's pet, within 5.5 yd
/// (2D) of the square springs the trap through the instance's `TYPE_GATE_TRAP_*` slot; the
/// portcullises, timers, and critter wave live in [`InstanceStratholme`].
///
/// upstream: `stratholme.cpp` `instance_stratholme::Update` (the gate-trap proximity scan).
#[derive(Default)]
pub struct GateTrapWatcher {
    /// Which trap square this watcher guards — `None` until the instance's arrival notify (the
    /// DB's own Crimson Throne trigger spawn never gets one and stays inert).
    gate: Option<usize>,
}

impl CreatureScript for GateTrapWatcher {
    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The instance's adoption notify carries the gate index (`on_creature_create`).
        let gate = event as usize;
        if gate < GATE_TRAP_POINTS.len() {
            self.gate = Some(gate);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        self.gate.is_some()
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        let Some(gate) = self.gate else {
            return;
        };
        let Some(&(x, y, ..)) = GATE_TRAP_POINTS.get(gate) else {
            return;
        };
        let kind = gate_trap_kind(gate);
        // The trap is still rearming. upstream: the `m_gateTrapTimers[i][0]` gate on the scan.
        if ctx.map_get_data(kind) != ENCOUNTER_NOT_STARTED {
            return;
        }
        // Players spring it, and so does a player's pet — never a GM (or a GM's pet). upstream:
        // the `!IsGameMaster() && IsWithinDist2d(…)` checks over each player and their `GetPet()`.
        let controller = ctx.controlling_player(who);
        if !controller.is_player() || ctx.is_gamemaster(controller) {
            return;
        }
        let Some((wx, wy, ..)) = ctx.unit_position(who) else {
            return;
        };
        if (wx - x).powi(2) + (wy - y).powi(2) > GATE_TRAP_RANGE * GATE_TRAP_RANGE {
            return;
        }
        ctx.map_set_data(kind, ENCOUNTER_IN_PROGRESS);
    }
}

/// upstream: `instance_stratholme` (`InstanceData` for map 329) — slot + door backbone.
#[derive(Default)]
pub struct InstanceStratholme {
    /// The ten encounter slots. upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// Postboxes opened so far; the second readies the Postmaster. upstream: `m_postboxesUsed`.
    postboxes_used: u8,
    /// Time left in the Baron's 45-minute ultimatum (`0` = not running). upstream: `m_baronRunTimer`.
    baron_run_ms: u32,
    /// How many run warnings have fired (the 10-min / 5-min / Ysida marks). upstream: `m_yellCounter`.
    run_yell_counter: u8,
    /// Ysida's guid once summoned (she speaks + is soul-drained on a failure). upstream:
    /// `m_npcEntryGuidStore[NPC_YSIDA]`.
    ysida: Option<ObjectGuid>,
    /// Baron Rivendare's guid (the soul-drain caster on a failed run). upstream:
    /// `m_npcEntryGuidStore[NPC_BARON]`.
    baron: Option<ObjectGuid>,
    /// Aurius's guid, once he is in the instance. upstream: `m_npcEntryGuidStore[NPC_AURIUS]`.
    aurius: Option<ObjectGuid>,
    /// Countdown to Aurius joining the Baron fight (`0` = idle). upstream: `m_auriusSummonTimer`.
    aurius_summon_ms: u32,
    /// Slaughter-square abominations still alive; the last death looses Ramstein. upstream:
    /// `m_abominationGUIDs`.
    abominations: Vec<ObjectGuid>,
    /// Abominations already sent shambling toward the slaughter port (upstream's "already walking"
    /// `POINT_MOTION_TYPE` skip) — the march never re-picks one until a wipe releases them.
    abominations_marched: Vec<ObjectGuid>,
    /// Countdown to the next idle abomination marching toward the slaughter port (`0` = idle).
    /// upstream: `m_slaughterSquareTimer`.
    slaughter_square_ms: u32,
    /// Countdown to re-shutting the Slaughterhouse door after Ramstein enters (`0` = idle).
    /// upstream: `m_slaughterDoorTimer`.
    slaughter_door_ms: u32,
    /// Countdown to the next Mindless Undead spawn (`0` = idle). upstream: `m_mindlessSummonTimer`.
    mindless_summon_ms: u32,
    /// Mindless Undead summoned so far (the wave stops at 30). upstream: `m_mindlessCount`.
    mindless_summoned: u32,
    /// Mindless Undead still alive; clearing them all sends the Black Guards out. upstream:
    /// `m_undeadGUIDs`.
    mindless_alive: u32,
    /// Black Guards still alive; the last death finishes the slaughter event. upstream:
    /// `m_guardGUIDs`.
    black_guards_alive: u32,
    /// Countdown after the undead are cleared before the Black Guards march out (`0` = idle).
    /// upstream: `m_blackGuardsTimer`.
    black_guards_ms: u32,
    /// Barthilas's guid (he flees to warn the Baron). upstream: `m_npcEntryGuidStore[NPC_BARTHILAS]`.
    barthilas: Option<ObjectGuid>,
    /// Countdown of Barthilas's door-run before he teleports to his throne (`0` = idle). upstream:
    /// `m_barthilasRunTimer`.
    barthilas_run_ms: u32,
    /// Whether Barthilas was dead or already in combat when the service gate was last used — the
    /// gate script's sample of the live reads the C++ makes inside `SetData`, consumed by the very
    /// next `TYPE_BARTHILAS_RUN` raise. upstream: the
    /// `barthilas->IsAlive() && !barthilas->IsInCombat()` gate on the run (stratholme.cpp:427-441).
    barthilas_busy: bool,
    /// Each ziggurat's living acolytes; wiping a bin shatters its crystal. upstream:
    /// `ZigguratStore::m_zigguratAcolyteGuid` (filled by `DoSortZiggurats`).
    ziggurat_acolytes: [Vec<ObjectGuid>; MAX_ZIGGURATS],
    /// Each ziggurat's Thuzadin crystal. upstream: `ZigguratStore::m_crystalGuid`.
    ziggurat_crystals: [Option<ObjectGuid>; MAX_ZIGGURATS],
    /// The announcer acolyte (the highest-spawned one, placed above the map) and its spawn height —
    /// the voice of the ziggurat-cleared yells. upstream: `DoSortZiggurats`' max-height pick into
    /// `m_npcEntryGuidStore[NPC_THUZADIN_ACOLYTE]`.
    acolyte_announcer: Option<(ObjectGuid, f32)>,
    /// The living Crimson defenders at each defense point; wiping a bin fires its step. upstream:
    /// `m_crimsonDefendersLowGuids`.
    crimson_defenders: [Vec<ObjectGuid>; MAX_DEFENSE_POINTS],
    /// Guids already binned once. Upstream bins only in `OnCreatureCreate`, which never re-fires
    /// for a respawn (`OnCreatureRespawn` does); this engine's create hook fires on respawns too,
    /// so without the guard a respawned defender would refill an already-fired bin.
    binned_once: Vec<ObjectGuid>,
    /// Per-gate-trap rearm clock (`0` = armed). upstream: `m_gateTrapTimers[gate][0]`.
    gate_trap_reset_ms: [u32; 2],
    /// Per-gate-trap portcullis-reopen clock (`0` = idle). upstream: `m_gateTrapTimers[gate][1]`.
    gate_trap_reopen_ms: [u32; 2],
    /// Per-gate-trap critter-wave clock (`0` = idle). upstream: `m_gateTrapTimers[gate][2]`.
    gate_trap_critters_ms: [u32; 2],
    /// Whether each trap square's watcher has been parked — a once-latch, since this engine's
    /// object-create hook can re-fire where upstream's `OnObjectCreate` does not.
    gate_trap_watcher_summoned: [bool; 2],
    /// Whether Jarien (`[0]`) and Sothos (`[1]`) have fallen since they were last summoned; once
    /// both have, their trigger conjures the winner box. upstream: `m_jarienKilled` /
    /// `m_sothosKilled`.
    jarien_sothos_killed: [bool; 2],
    /// Effects queued for the map to apply. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

impl InstanceStratholme {
    /// A fresh Jarien or Sothos clears its kill flag, so a new pair must both fall again.
    /// upstream: `OnCreatureRespawn` — `m_jarienKilled = false` / `m_sothosKilled = false` (run by
    /// `AIM_Initialize` for every new creature, the summoned pair included).
    fn jarien_sothos_risen(&mut self, entry: u32) {
        if matches!(entry, NPC_JARIEN | NPC_SOTHOS)
            && let Some(killed) = self
                .jarien_sothos_killed
                .get_mut(usize::from(entry == NPC_SOTHOS))
        {
            *killed = false;
        }
    }

    /// Reads slot `kind`, or `NOT_STARTED` out of range. upstream: `GetData`.
    fn slot(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    /// Stores `value` into slot `kind` (a no-op out of range). upstream: `m_auiEncounter[type] = …`.
    fn store_slot(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
    }

    /// Whether all three ziggurat crystals have been destroyed (every slot raised to `SPECIAL` —
    /// a `DONE` boss with its crystal standing does not count). upstream: the strict
    /// `m_auiEncounter[BARONESS/NERUB/PALLID] == SPECIAL` check (`StartSlaughterSquare` and the
    /// `GO_PORT_GAUNTLET`/`GO_PORT_SLAUGHTER` `OnObjectCreate` arm).
    fn all_ziggurats_special(&self) -> bool {
        [TYPE_BARONESS, TYPE_NERUB, TYPE_PALLID]
            .iter()
            .all(|&z| self.slot(z) == ENCOUNTER_SPECIAL)
    }

    /// Opens the way to Slaughter Square once all three ziggurats are `SPECIAL`: Rivendare's
    /// announcement, then both ports swing. upstream: `StartSlaughterSquare`.
    fn start_slaughter_square(&mut self) {
        if !self.all_ziggurats_special() {
            return;
        }
        self.pending.push(MapEffect::MonsterScriptText {
            entry: NPC_BARON,
            text_id: SAY_ANNOUNCE_RIVENDARE,
        });
        self.pending
            .push(MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET));
        self.pending
            .push(MapEffect::UseDoorOrButton(GO_PORT_SLAUGHTER));
    }

    /// Whether `guid` is spawning for the first time; a respawn (which re-fires the create hook
    /// here, unlike upstream) must not refill the ziggurat/defense bins.
    fn first_bin(&mut self, guid: ObjectGuid) -> bool {
        if self.binned_once.contains(&guid) {
            false
        } else {
            self.binned_once.push(guid);
            true
        }
    }

    /// A Thuzadin acolyte died: pull it from its ziggurat's bin, and when the bin empties announce
    /// the ziggurat cleared, shatter its crystal, and raise the ziggurat's slot to `SPECIAL` (the
    /// third opens Slaughter Square). upstream: `ThazudinAcolyteJustDied`.
    fn thuzadin_acolyte_died(&mut self, guid: ObjectGuid) {
        for i in 0..MAX_ZIGGURATS {
            let Some(acolytes) = self.ziggurat_acolytes.get_mut(i) else {
                continue;
            };
            if acolytes.is_empty() {
                continue; // nothing to do anymore for this ziggurat
            }
            acolytes.retain(|&a| a != guid);
            if !acolytes.is_empty() {
                continue;
            }
            // A zone yell announces the cleared ziggurat. upstream: the
            // `DoOrSimulateScriptTextForThisInstance(aAnnounceSay[i], NPC_THUZADIN_ACOLYTE)`.
            if let Some(&line) = SAY_ANNOUNCE_ZIGGURAT.get(i) {
                match self.acolyte_announcer {
                    Some((announcer, _)) => self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: announcer,
                        text_id: line,
                    }),
                    None => self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_THUZADIN_ACOLYTE,
                        text_id: line,
                    }),
                }
            }
            // Kill the crystal. upstream: the crystal's triggered `SPELL_SUICIDE` self-cast.
            if let Some(crystal) = self.ziggurat_crystals.get(i).copied().flatten() {
                self.pending.push(MapEffect::CreatureCastSpell {
                    caster: crystal,
                    target: crystal,
                    spell: SPELL_SUICIDE,
                });
            }
            // stratholme.h asserts the three ziggurat TYPEs are in this order.
            let kind = match i {
                0 => TYPE_BARONESS,
                1 => TYPE_NERUB,
                _ => TYPE_PALLID,
            };
            self.set_data(kind, ENCOUNTER_SPECIAL);
        }
    }

    /// A Crimson defender died: pull it from every bin holding it, and fire the defense step of
    /// each bin it empties (`FIRST_BARRICADES` is a reserve pool, never a step). upstream: the
    /// `NPC_CRIMSON_*` arm of `OnCreatureDeath`.
    fn crimson_defender_died(&mut self, guid: ObjectGuid) {
        for i in BARRICADE..=FIRST_BARRICADES {
            let Some(group) = self.crimson_defenders.get_mut(i) else {
                continue;
            };
            if group.is_empty() {
                continue;
            }
            group.retain(|&g| g != guid);
            if group.is_empty() && i != FIRST_BARRICADES {
                self.scarlet_bastion_defense(i, guid);
            }
        }
    }

    /// One Scarlet Bastion defense step firing (`dying` is the defender/boss whose death fired
    /// it — it yells the step's line). upstream: `DoScarletBastionDefense`.
    fn scarlet_bastion_defense(&mut self, step: usize, dying: ObjectGuid) {
        match step {
            BARRICADE | STAIRS => self.move_back_defenders(step, dying),
            TIMMY => {
                // TIMMYYYYYYY !!! upstream: the `SummonCreature(NPC_TIMMY_THE_CRUEL,
                // scourgeInvaders[0], …, TEMPSPAWN_DEAD_DESPAWN)` arm.
                if let Some(&spawn) = SCOURGE_INVADERS.first() {
                    self.pending.push(MapEffect::SummonCreatureAt {
                        entry: NPC_TIMMY_THE_CRUEL,
                        position: strat_pos(spawn),
                        despawn_ms: 0,
                    });
                }
            }
            HALL_OF_LIGHTS | INNER_BASTION_2 => {
                self.yell_scarlet(step, dying);
                self.spawn_scarlet_guards(step);
            }
            ENTRANCE | INNER_BASTION_1 => {
                // upstream: these two yell, then fall through into the invader spawn.
                self.yell_scarlet(step, dying);
                self.spawn_scourge_invaders(step);
            }
            CRIMSON_THRONE => self.spawn_scourge_invaders(step),
            _ => {}
        }
    }

    /// The dying defender's yell for a step (`0` = a silent step). upstream:
    /// `DoScriptText(ScarletEventYells[step], creature)`.
    fn yell_scarlet(&mut self, step: usize, dying: ObjectGuid) {
        if let Some(&line) = SCARLET_EVENT_YELLS.get(step)
            && line != 0
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: dying,
                text_id: line,
            });
        }
    }

    /// Two scarlet guards spawn at a cleared door and run to flank it. upstream:
    /// `DoSpawnScarletGuards`.
    fn spawn_scarlet_guards(&mut self, step: usize) {
        let (entries, index) = match step {
            HALL_OF_LIGHTS => ([NPC_CRIMSON_GALLANT, NPC_CRIMSON_GALLANT], 0),
            INNER_BASTION_2 => ([NPC_CRIMSON_MONK, NPC_CRIMSON_SORCERER], 3),
            _ => return,
        };
        let Some(&spawn) = SCARLET_GUARDS.get(index) else {
            return;
        };
        for (i, &entry) in entries.iter().enumerate() {
            let Some(&(x, y, z, _)) = SCARLET_GUARDS.get(index + i + 1) else {
                continue;
            };
            // An exact-point summon running to an exact post (both radii 0). upstream:
            // `SummonCreature` + `SetWalk(false)` + `MovePoint(scarletGuards[index + i + 1])`.
            self.pending.push(MapEffect::SummonCreatureScatter {
                entry,
                spawn: strat_pos(spawn),
                spawn_radius: 0.0,
                destination: strat_pos((x, y, z, 0.0)),
                move_radius: 0.0,
                run: true,
            });
        }
    }

    /// Five Scourge skeletons (two Guardians, two Berserkers, and a coin-flip fifth) spawn and rush
    /// the room the players just cleared. upstream: `DoSpawnScourgeInvaders`.
    fn spawn_scourge_invaders(&mut self, step: usize) {
        let index = match step {
            ENTRANCE => 1,
            INNER_BASTION_1 => 3,
            CRIMSON_THRONE => 5,
            _ => return,
        };
        let (Some(&spawn), Some(&dest)) =
            (SCOURGE_INVADERS.get(index), SCOURGE_INVADERS.get(index + 1))
        else {
            return;
        };
        let fifth = if urand(0, 1) == 0 {
            NPC_SKELETAL_GUARDIAN
        } else {
            NPC_SKELETAL_BERSERKER
        };
        let wave = [
            NPC_SKELETAL_GUARDIAN,
            NPC_SKELETAL_GUARDIAN,
            NPC_SKELETAL_BERSERKER,
            NPC_SKELETAL_BERSERKER,
            fifth,
        ];
        for entry in wave {
            // Each invader runs to its own random point near the rush anchor. upstream:
            // `SummonCreature` + `SetWalk(false)` + `GetRandomPoint(scourgeInvaders[index + 1],
            // 6.0f)` + `MovePoint`.
            self.pending.push(MapEffect::SummonCreatureScatter {
                entry,
                spawn: strat_pos(spawn),
                spawn_radius: 0.0,
                destination: strat_pos(dest),
                move_radius: INVADER_SCATTER,
                run: true,
            });
        }
    }

    /// Falls up to three surviving defenders back to the last-stand posts when a forward position
    /// is lost. The bins hold only living defenders (deaths prune them); upstream also skips
    /// in-combat guards, a read the map script does not have. upstream: `DoMoveBackDefenders`.
    fn move_back_defenders(&mut self, step: usize, dying: ObjectGuid) {
        let (index, threshold) = match step {
            BARRICADE => (FIRST_BARRICADES, 0),
            STAIRS => (BARRICADE, MAX_FALLBACK_DEFENDERS),
            _ => return,
        };
        // No defenders left to fall back: the step is silent. upstream: the empty-list early out
        // ahead of the yell.
        let defenders: Vec<ObjectGuid> = match self.crimson_defenders.get(index) {
            Some(group) if !group.is_empty() => group.clone(),
            _ => return,
        };
        self.yell_scarlet(step, dying);
        for (slot, &guard) in defenders.iter().take(MAX_FALLBACK_DEFENDERS).enumerate() {
            let Some(&(x, y, z)) = SCARLET_LAST_STAND.get(threshold + slot) else {
                continue;
            };
            // upstream: `guard->SetWalk(false)` ahead of its `MovePoint`.
            self.pending.push(MapEffect::SetCreatureWalk {
                guid: guard,
                walk: false,
            });
            self.pending.push(MapEffect::CreatureMoveToPoint {
                guid: guard,
                x,
                y,
                z,
                point_id: 0,
            });
        }
    }

    /// Parks the trap watcher on square `gate`, once per instance — the arriving Stratholme
    /// Trigger is matched back to its square (and told its gate index) in `on_creature_create`.
    /// Native plumbing: the sensor half of upstream's `Update` proximity scan.
    fn summon_gate_trap_watcher(&mut self, gate: usize) {
        let Some(summoned) = self.gate_trap_watcher_summoned.get_mut(gate) else {
            return;
        };
        if *summoned {
            return;
        }
        *summoned = true;
        let Some(&point) = GATE_TRAP_POINTS.get(gate) else {
            return;
        };
        self.pending.push(MapEffect::SummonCreatureAt {
            entry: NPC_STRATHOLME_TRIGGER,
            position: strat_pos(point),
            despawn_ms: 0,
        });
    }

    /// Springs gate trap `gate` (a no-op while it is rearming): both portcullises slam shut and
    /// the three trap clocks start — the 30-min rearm, the 20-s reopen, and the 2-s critter wave.
    /// upstream: `DoGateTrap`.
    fn spring_gate_trap(&mut self, gate: usize) {
        // Sprung a moment ago by another player/pet, or still rearming. upstream: `DoGateTrap`'s
        // `m_gateTrapTimers[gate][0]` early-out.
        if self
            .gate_trap_reset_ms
            .get(gate)
            .copied()
            .unwrap_or(u32::MAX)
            != 0
        {
            return;
        }
        let Some(pair) = GATE_TRAP_GATES.get(gate) else {
            return;
        };
        // Slam both portcullises. upstream: the two `DoUseDoorOrButton(gates[…])` calls.
        for &entry in pair {
            self.pending.push(MapEffect::UseDoorOrButton(entry));
        }
        if let Some(ms) = self.gate_trap_reset_ms.get_mut(gate) {
            *ms = GATE_TRAP_RESET_MS;
        }
        if let Some(ms) = self.gate_trap_reopen_ms.get_mut(gate) {
            *ms = GATE_TRAP_REOPEN_MS;
        }
        if let Some(ms) = self.gate_trap_critters_ms.get_mut(gate) {
            *ms = GATE_TRAP_CRITTERS_MS;
        }
    }

    /// The critter wave of a sprung trap: 30 of ONE randomly-rolled plagued critter type appear
    /// scattered within 8 yd of the trap square. Upstream force-`Attack`s an anchor player
    /// (`GetPlayerInMap`); these hostile critters acquire the party standing on the trap through
    /// normal proximity aggro instead. upstream: `DoSpawnPlaguedCritters`.
    fn spawn_plagued_critters(&mut self, gate: usize) {
        let Some(&(x, y, z, _)) = GATE_TRAP_POINTS.get(gate) else {
            return;
        };
        let Some(&entry) = PLAGUED_CRITTERS.get(urand(0, 2) as usize) else {
            return;
        };
        for _ in 0..GATE_TRAP_CRITTER_COUNT {
            // upstream: `GetRandomPoint(…, 8.0f)` — a random angle and a uniform-in-radius
            // distance (the trap squares are flat corridor floor, so the trap's own z serves).
            let angle = rand::rng().random_range(0.0..std::f32::consts::TAU);
            let dist = GATE_TRAP_CRITTER_RADIUS * rand::rng().random_range(0.0_f32..1.0);
            self.pending.push(MapEffect::SummonCreatureAt {
                entry,
                position: strat_pos((x + dist * angle.cos(), y + dist * angle.sin(), z, 0.0)),
                despawn_ms: 0,
            });
        }
    }

    /// Books a just-spawned Ysida into the run's current state. upstream: the `OnCreatureCreate`
    /// store + the two summon sites' follow-ups.
    fn ysida_spawned(&mut self, guid: ObjectGuid) {
        self.ysida = Some(guid);
        // Summoned caged into a live run: her questgiver/gossip cursor is hidden until the Baron
        // falls in time (the DONE arm restores it; a failed run never does). upstream: the
        // TYPE_BARON_RUN IN_PROGRESS summon's `RemoveFlag(UNIT_NPC_FLAGS,
        // UNIT_NPC_FLAG_QUESTGIVER | UNIT_NPC_FLAG_GOSSIP)`.
        if self.slot(TYPE_BARON_RUN) == ENCOUNTER_IN_PROGRESS {
            self.pending.push(MapEffect::SetCreatureNpcFlags {
                guid,
                flags: NPC_FLAGS_QUESTGIVER_GOSSIP,
                on: false,
            });
        }
        // A Ysida spawning into a failed run (the OnPlayerEnter re-summon) lies feigning
        // death. upstream: OnPlayerEnter's `ysida->CastSpell(nullptr, 29266, TRIGGERED)`.
        if self.slot(TYPE_BARON_RUN) == ENCOUNTER_FAIL {
            self.pending.push(MapEffect::CreatureCastSpell {
                caster: guid,
                target: guid,
                spell: SPELL_YSIDA_FEIGN_DEATH,
            });
        }
    }
}

impl MapScript for InstanceStratholme {
    fn on_creature_create(
        &mut self,
        entry: u32,
        guid: ObjectGuid,
        position: world_core::entities::Position,
    ) {
        // upstream: OnCreatureCreate — remember the Baron, Aurius, (when summoned) Ysida, tally
        // the slaughter-square abominations, and bin the ziggurat acolytes/crystals and the
        // Crimson defenders by spawn position (the C++ `DoSortZiggurats` / defense-point sort).
        // A newly summoned Jarien or Sothos clears its kill flag here: upstream's
        // `OnCreatureRespawn` runs for every new creature, which this engine reports as a create.
        self.jarien_sothos_risen(entry);
        match entry {
            NPC_BARON => self.baron = Some(guid),
            NPC_YSIDA => self.ysida_spawned(guid),
            NPC_AURIUS => {
                self.aurius = Some(guid);
                // Aurius kneels in prayer in the Chapel until he is enlisted. upstream:
                // OnCreatureCreate's `SetStandState(UNIT_STAND_STATE_KNEEL)`.
                self.pending.push(MapEffect::SetCreatureStandState {
                    guid,
                    state: STAND_STATE_KNEEL,
                });
                // An Aurius re-created after the medallion turn-in keeps his questgiver cursor
                // hidden. upstream: OnCreatureCreate's `if (m_auiEncounter[TYPE_AURIUS] == DONE)
                // RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_QUESTGIVER)`.
                if self.slot(TYPE_AURIUS) == ENCOUNTER_DONE {
                    self.pending.push(MapEffect::SetCreatureNpcFlags {
                        guid,
                        flags: NPC_FLAG_QUESTGIVER,
                        on: false,
                    });
                }
            }
            NPC_BARTHILAS => self.barthilas = Some(guid),
            NPC_STRATHOLME_TRIGGER => {
                // A watcher arriving on a trap square is adopted for it: the notify carries the
                // gate index and lazily binds its entry-bound `GateTrapWatcher`. The DB's own
                // Crimson Throne trigger spawn matches neither square and stays inert.
                for (gate, &(x, y, ..)) in GATE_TRAP_POINTS.iter().enumerate() {
                    if within_2d(&position, (x, y), GATE_TRAP_WATCHER_MATCH) {
                        let Ok(event) = u32::try_from(gate) else {
                            continue;
                        };
                        self.pending.push(MapEffect::NotifyCreature {
                            target: guid,
                            sender: ObjectGuid::EMPTY,
                            event,
                        });
                        break;
                    }
                }
            }
            NPC_ABOM_BILE | NPC_ABOM_VENOM => {
                if !self.abominations.contains(&guid) {
                    self.abominations.push(guid);
                }
            }
            NPC_THUZADIN_ACOLYTE => {
                if !self.first_bin(guid) {
                    return;
                }
                // The highest-spawned acolyte (placed above the map) is the announcer. upstream:
                // `DoSortZiggurats`' height sort into `m_npcEntryGuidStore`.
                if self.acolyte_announcer.is_none_or(|(_, z)| position.z > z) {
                    self.acolyte_announcer = Some((guid, position.z));
                }
                for (i, &door) in ZIGGURAT_DOOR_POS.iter().enumerate() {
                    if within_2d(&position, door, ACOLYTE_SORT_RANGE) {
                        if let Some(acolytes) = self.ziggurat_acolytes.get_mut(i) {
                            acolytes.push(guid);
                        }
                        break;
                    }
                }
            }
            NPC_CRYSTAL => {
                if !self.first_bin(guid) {
                    return;
                }
                for (i, &door) in ZIGGURAT_DOOR_POS.iter().enumerate() {
                    if within_2d(&position, door, CRYSTAL_SORT_RANGE) {
                        if let Some(crystal) = self.ziggurat_crystals.get_mut(i) {
                            *crystal = Some(guid);
                        }
                        break;
                    }
                }
            }
            NPC_CRIMSON_INITIATE
            | NPC_CRIMSON_GALLANT
            | NPC_CRIMSON_GUARDSMAN
            | NPC_CRIMSON_CONJURER
            | NPC_CRIMSON_BATTLE_MAGE => {
                if !self.first_bin(guid) {
                    return;
                }
                // The courtyard pack around the Timmy sort point is a wide 40 yd bin…
                if let Some(&timmy_point) = DEFENSE_POINTS.get(TIMMY)
                    && within_2d(&position, timmy_point, TIMMY_SORT_RANGE)
                    && let Some(group) = self.crimson_defenders.get_mut(TIMMY)
                {
                    group.push(guid);
                }
                // …and every other defense point binds tightly (a defender may sit in both the
                // courtyard pack and its own point, like upstream).
                for i in BARRICADE..=FIRST_BARRICADES {
                    if i == TIMMY {
                        continue;
                    }
                    if let Some(&point) = DEFENSE_POINTS.get(i)
                        && within_2d(&position, point, DEFENSE_POINT_RANGE)
                    {
                        if let Some(group) = self.crimson_defenders.get_mut(i) {
                            group.push(guid);
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // A trap-gate pair spawning plants the invisible watcher on its trap square (once per
        // instance) — the sensor half of upstream `Update`'s gate-trap proximity scan.
        match entry {
            GO_PORT_TRAP_GATE_1 => self.summon_gate_trap_watcher(0),
            GO_PORT_TRAP_GATE_3 => self.summon_gate_trap_watcher(1),
            // The client only offers the gate's Key-to-the-City lock while GO_FLAG_LOCKED is up,
            // and the world DB's template carries flags 0, so the script raises it on create.
            // upstream: OnObjectCreate's `SetFlag(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED)` ("unless flag
            // is set, client will not respond as expected. DB bug?").
            GO_GAUNTLET_GATE1 => self.pending.push(MapEffect::SetGameObjectFlag {
                entry: GO_GAUNTLET_GATE1,
                flag: GO_FLAG_LOCKED,
                on: true,
            }),
            _ => {}
        }
        // upstream: OnObjectCreate — a door spawning into an already-progressed instance opens at
        // once (relog past the encounter).
        let open = match entry {
            GO_ZIGGURAT_DOOR_BARONESS => {
                matches!(self.slot(TYPE_BARONESS), ENCOUNTER_DONE | ENCOUNTER_SPECIAL)
            }
            GO_ZIGGURAT_DOOR_NERUB => {
                matches!(self.slot(TYPE_NERUB), ENCOUNTER_DONE | ENCOUNTER_SPECIAL)
            }
            GO_ZIGGURAT_DOOR_PALLID => {
                matches!(self.slot(TYPE_PALLID), ENCOUNTER_DONE | ENCOUNTER_SPECIAL)
            }
            GO_ZIGGURAT_DOOR_RAMSTEIN => {
                self.slot(TYPE_RAMSTEIN) == ENCOUNTER_DONE
                    || self.slot(TYPE_BLACK_GUARDS) == ENCOUNTER_DONE
            }
            GO_ZIGGURAT_DOOR_BARON => self.slot(TYPE_BLACK_GUARDS) == ENCOUNTER_DONE,
            GO_PORT_GAUNTLET | GO_PORT_SLAUGHTER => self.all_ziggurats_special(),
            GO_PORT_SLAUGHTER_GATE => self.slot(TYPE_RAMSTEIN) == ENCOUNTER_DONE,
            _ => return,
        };
        if open {
            self.pending
                .push(MapEffect::SetDoorOpen { entry, open: true });
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureDeath — the encounter bosses report their slots; the acolyte,
        // Crimson-defender, and Balnazzar deaths drive the ziggurat and Scarlet Bastion chains.
        match entry {
            NPC_BARONESS_ANASTARI => self.set_data(TYPE_BARONESS, ENCOUNTER_DONE),
            // Ysida dying (the Baron's soul drain on a failed run, or the dungeon's undead)
            // clears her handle so a later map entry re-summons her. upstream: the
            // `GetSingleCreatureFromStorage` liveness the OnPlayerEnter arm leans on.
            NPC_YSIDA => self.ysida = None,
            NPC_NERUBENKAN => self.set_data(TYPE_NERUB, ENCOUNTER_DONE),
            NPC_MALEKI_THE_PALLID => self.set_data(TYPE_PALLID, ENCOUNTER_DONE),
            NPC_RAMSTEIN => self.set_data(TYPE_RAMSTEIN, ENCOUNTER_DONE),
            NPC_BARON => self.set_data(TYPE_BARON, ENCOUNTER_DONE),
            // Aurius's own death (falling to the Baron before he is beaten) yells his epitaph and
            // clears his handle, so the Baron-DONE finale (feign-death arc) is skipped for a corpse.
            // upstream: the `NPC_AURIUS` arm's `DoScriptText(SAY_AURIUS_DEATH, creature)` + the
            // `aurius->IsAlive()` gate on the finale.
            NPC_AURIUS => {
                if let Some(aurius) = self.aurius {
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: aurius,
                        text_id: SAY_AURIUS_DEATH,
                    });
                }
                self.aurius = None;
            }
            // Barthilas dying clears his handle so his patrol-run move/teleport is skipped for a
            // corpse. upstream: the `barthilas->IsAlive()` gate on the run.
            NPC_BARTHILAS => self.barthilas = None,
            NPC_ABOM_BILE | NPC_ABOM_VENOM => {
                self.abominations.retain(|&a| a != guid);
                self.abominations_marched.retain(|&a| a != guid);
                self.set_data(TYPE_RAMSTEIN, ENCOUNTER_SPECIAL);
            }
            NPC_MINDLESS_UNDEAD => {
                // Clearing the whole zombie flood sends the Black Guards out. upstream: the
                // `m_undeadGUIDs.empty()` check arming the 60s Black Guard timer.
                self.mindless_alive = self.mindless_alive.saturating_sub(1);
                if self.mindless_alive == 0 && self.mindless_summoned == MINDLESS_TOTAL {
                    self.black_guards_ms = BLACK_GUARDS_MARCH_MS;
                }
            }
            NPC_BLACK_GUARD => {
                // The last Black Guard's death finishes the slaughter event. upstream: the
                // `m_guardGUIDs.empty()` → SetData(TYPE_BLACK_GUARDS, DONE).
                self.black_guards_alive = self.black_guards_alive.saturating_sub(1);
                if self.black_guards_alive == 0 {
                    self.set_data(TYPE_BLACK_GUARDS, ENCOUNTER_DONE);
                }
            }
            // Emptying a ziggurat's acolyte bin shatters its crystal (→ SPECIAL). upstream:
            // `ThazudinAcolyteJustDied`.
            NPC_THUZADIN_ACOLYTE => self.thuzadin_acolyte_died(guid),
            // Emptying a defense-point bin fires its Scarlet Bastion defense step. upstream: the
            // `NPC_CRIMSON_*` arm.
            NPC_CRIMSON_INITIATE
            | NPC_CRIMSON_GALLANT
            | NPC_CRIMSON_GUARDSMAN
            | NPC_CRIMSON_CONJURER
            | NPC_CRIMSON_BATTLE_MAGE => self.crimson_defender_died(guid),
            // Balnazzar's fall throws the last Scourge wave at the Crimson Throne. upstream: the
            // `NPC_BALNAZZAR` → `DoScarletBastionDefense(CRIMSON_THRONE, creature)` arm.
            NPC_BALNAZZAR => self.scarlet_bastion_defense(CRIMSON_THRONE, guid),
            // The second of the Brazier of Beckoning pair to fall has their trigger conjure the
            // Large Solid Chest. upstream: the `NPC_JARIEN` / `NPC_SOTHOS` arms — set this one's
            // flag, and once the other's is set too, `spawner->CastSpell(nullptr,
            // SPELL_SUMMON_WINNER_BOX, TRIGGERED_OLD_TRIGGERED)`.
            NPC_JARIEN | NPC_SOTHOS => {
                let me = usize::from(entry == NPC_SOTHOS);
                if let Some(killed) = self.jarien_sothos_killed.get_mut(me) {
                    *killed = true;
                }
                if self.jarien_sothos_killed.get(1 - me).copied() == Some(true) {
                    self.pending.push(MapEffect::SpawnerCastSpellTriggered {
                        creature: guid,
                        spell: SPELL_SUMMON_WINNER_BOX,
                    });
                }
            }
            _ => {}
        }
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // Keyed by NPC entry, like every other instance's store. The service gate is the only
        // caller: it needs the live Barthilas before it may raise the run.
        // upstream: `GetSingleCreatureFromStorage(NPC_BARTHILAS)`.
        match kind {
            NPC_BARTHILAS => self.barthilas,
            _ => None,
        }
    }

    fn on_creature_respawn(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureRespawn — a Barthilas that respawns after his patrol-run has begun
        // belongs at the throne, not his patrol post, so he does not run the service-gate arc a
        // second time; a fresh Jarien or Sothos clears its kill flag.
        self.jarien_sothos_risen(entry);
        if entry == NPC_BARTHILAS {
            self.barthilas = Some(guid);
            if self.slot(TYPE_BARTHILAS_RUN) != ENCOUNTER_NOT_STARTED {
                self.pending.push(MapEffect::TeleportCreature {
                    guid,
                    x: BARTHILAS_THRONE_POS.0,
                    y: BARTHILAS_THRONE_POS.1,
                    z: BARTHILAS_THRONE_POS.2,
                    orientation: BARTHILAS_THRONE_POS.3,
                });
            }
        }
    }

    fn on_player_enter(&mut self, _player: ObjectGuid, _quest_status: &dyn Fn(u32) -> u8) {
        // A player entering after the run resolved finds Ysida gone (her temp-spawn dead or
        // decayed): re-summon her outside the cage — alive after a win so the Dead Man's Plea
        // turn-in can't strand, feign-death after a loss so re-entrants see the outcome (the
        // `on_creature_create` arm lays the feign-death on a FAIL-run spawn). upstream:
        // `OnPlayerEnter` — both `TYPE_BARON_RUN` arms.
        if matches!(self.slot(TYPE_BARON_RUN), ENCOUNTER_DONE | ENCOUNTER_FAIL)
            && self.ysida.is_none()
        {
            self.pending.push(MapEffect::SummonCreatureAt {
                entry: NPC_YSIDA,
                position: world_core::entities::Position {
                    map: 329,
                    zone: 0,
                    x: YSIDA_MOVE_POS.0,
                    y: YSIDA_MOVE_POS.1,
                    z: YSIDA_MOVE_POS.2,
                    orientation: YSIDA_MOVE_POS.3,
                },
                despawn_ms: 0,
            });
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnCreatureEnterCombat — engaging a boss raises its slot (sealing the Baron in
        // with the raid, pausing the run clock), the first abomination aggro starts the slaughter
        // event, and the mindless/Black Guard aggro flags the post-Ramstein wave as engaged.
        match entry {
            NPC_BARONESS_ANASTARI => self.set_data(TYPE_BARONESS, ENCOUNTER_IN_PROGRESS),
            NPC_MALEKI_THE_PALLID => self.set_data(TYPE_PALLID, ENCOUNTER_IN_PROGRESS),
            NPC_NERUBENKAN => self.set_data(TYPE_NERUB, ENCOUNTER_IN_PROGRESS),
            NPC_RAMSTEIN => self.set_data(TYPE_RAMSTEIN, ENCOUNTER_IN_PROGRESS),
            NPC_BARON => self.set_data(TYPE_BARON, ENCOUNTER_IN_PROGRESS),
            // Start the Slaughterhouse event on the FIRST abomination aggro (death also raises it).
            NPC_ABOM_BILE | NPC_ABOM_VENOM => self.set_data(TYPE_RAMSTEIN, ENCOUNTER_SPECIAL),
            NPC_MINDLESS_UNDEAD | NPC_BLACK_GUARD => {
                self.set_data(TYPE_BLACK_GUARDS, ENCOUNTER_IN_PROGRESS);
            }
            _ => {}
        }
    }

    fn on_creature_evade(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnCreatureEvade — every wipe arm fails its slot, unsealing what the engage
        // sealed (the Baron door + run clock resume, the gauntlet port after a slaughter wipe).
        match entry {
            NPC_BARONESS_ANASTARI => self.set_data(TYPE_BARONESS, ENCOUNTER_FAIL),
            NPC_MALEKI_THE_PALLID => self.set_data(TYPE_PALLID, ENCOUNTER_FAIL),
            NPC_NERUBENKAN => self.set_data(TYPE_NERUB, ENCOUNTER_FAIL),
            NPC_BARON => self.set_data(TYPE_BARON, ENCOUNTER_FAIL),
            NPC_RAMSTEIN => {
                self.set_data(TYPE_RAMSTEIN, ENCOUNTER_FAIL);
                // Ramstein will move back inside — open the Slaughterhouse door for him. upstream:
                // the evade arm's `DoOpenSlaughterhouseDoor(true)`.
                self.pending.push(MapEffect::SetDoorOpen {
                    entry: GO_ZIGGURAT_DOOR_RAMSTEIN,
                    open: true,
                });
            }
            // Wipe on the abomination gauntlet before Ramstein.
            NPC_ABOM_BILE | NPC_ABOM_VENOM => self.set_data(TYPE_RAMSTEIN, ENCOUNTER_FAIL),
            // Wipe on the Slaughterhouse waves after Ramstein.
            NPC_MINDLESS_UNDEAD | NPC_BLACK_GUARD => {
                self.set_data(TYPE_BLACK_GUARDS, ENCOUNTER_FAIL);
            }
            _ => {}
        }
    }

    #[expect(clippy::too_many_lines)]
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_BARONESS | TYPE_NERUB | TYPE_PALLID => {
                // A ziggurat boss's death opens its door; its crystal shattering raises the slot
                // to SPECIAL, and the third SPECIAL opens the way to Slaughter Square. upstream:
                // the `DONE` → `DoUseDoorOrButton` and `SPECIAL` → `StartSlaughterSquare` arms.
                self.store_slot(kind, value);
                if value == ENCOUNTER_DONE
                    && let Some(door) = ziggurat_door(kind)
                {
                    self.pending.push(MapEffect::UseDoorOrButton(door));
                }
                if value == ENCOUNTER_SPECIAL {
                    self.start_slaughter_square();
                }
            }
            TYPE_RAMSTEIN => {
                // SPECIAL: the first abomination aggro/death opens the gauntlet port and arms the
                // slaughter-square march (update walks one idle abomination toward the port every
                // 30–45 s); the last abomination's death looses Ramstein. The mindless-undead /
                // Black Guard waves on his death are the next event.
                if value == ENCOUNTER_SPECIAL {
                    if self.slot(kind) != ENCOUNTER_SPECIAL && self.slot(kind) != ENCOUNTER_DONE {
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET));
                        // upstream: the `m_slaughterSquareTimer = 20 * IN_MILLISECONDS` seed.
                        self.slaughter_square_ms = SLAUGHTER_SQUARE_START_MS;
                    }
                    if self.abominations.is_empty() {
                        // No more abominations to march. upstream: the `m_slaughterSquareTimer = 0`.
                        self.slaughter_square_ms = 0;
                        // Open the Slaughterhouse door for Ramstein, then shut it after a delay.
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_ZIGGURAT_DOOR_RAMSTEIN,
                            open: true,
                        });
                        self.slaughter_door_ms = SLAUGHTER_DOOR_CLOSE_MS;
                        self.pending.push(MapEffect::MonsterScriptText {
                            entry: NPC_BARON,
                            text_id: SAY_ANNOUNCE_RAMSTEIN,
                        });
                        // He is summoned inside the Slaughterhouse and walks straight out to the
                        // square centre while the door stands open. upstream: `SummonCreature(
                        // stratholmeLocation[2], TEMPSPAWN_DEAD_DESPAWN)` + `MovePoint(0,
                        // stratholmeLocation[5])`.
                        self.pending.push(MapEffect::SummonCreatureMovePoint {
                            entry: NPC_RAMSTEIN,
                            position: world_core::entities::Position {
                                map: 329,
                                zone: 0,
                                x: RAMSTEIN_POS.0,
                                y: RAMSTEIN_POS.1,
                                z: RAMSTEIN_POS.2,
                                orientation: RAMSTEIN_POS.3,
                            },
                            destination: SLAUGHTER_SQUARE_CENTER,
                            despawn_ms: 0,
                        });
                    }
                    self.store_slot(kind, value);
                    return;
                }
                // A wipe on the abomination gauntlet reopens the gauntlet port and stops the march
                // (the timer disarms; the released abominations become re-marchable when the event
                // restarts — the physical `MovementExpired` has no map-effect primitive). upstream:
                // the `data == FAIL && m_auiEncounter[type] != FAIL` arm.
                if value == ENCOUNTER_FAIL && self.slot(kind) != ENCOUNTER_FAIL {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET));
                    self.slaughter_square_ms = 0;
                    self.abominations_marched.clear();
                }
                // Aggroing Ramstein after a wipe on him seals the port that wipe opened. upstream:
                // the `data == IN_PROGRESS && m_auiEncounter[type] == FAIL` arm.
                if value == ENCOUNTER_IN_PROGRESS && self.slot(kind) == ENCOUNTER_FAIL {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET));
                }
                // Ramstein's death opens the slaughter side gate, shuts the Slaughterhouse door, and
                // looses the zombie flood + five Black Guards.
                self.store_slot(kind, value);
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_PORT_SLAUGHTER_GATE));
                    self.slaughter_door_ms = 0;
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_ZIGGURAT_DOOR_RAMSTEIN,
                        open: false,
                    });
                    // Start the Mindless Undead flood.
                    self.mindless_summon_ms = MINDLESS_SPAWN_MS;
                    self.mindless_summoned = 0;
                    self.mindless_alive = 0;
                    // Summon the five Black Guards.
                    for _ in 0..BLACK_GUARD_COUNT {
                        self.pending.push(MapEffect::SummonCreatureAt {
                            entry: NPC_BLACK_GUARD,
                            position: world_core::entities::Position {
                                map: 329,
                                zone: 0,
                                x: BLACK_GUARD_SPAWN.0,
                                y: BLACK_GUARD_SPAWN.1,
                                z: BLACK_GUARD_SPAWN.2,
                                orientation: BLACK_GUARD_SPAWN.3,
                            },
                            despawn_ms: 0,
                        });
                    }
                    self.black_guards_alive = BLACK_GUARD_COUNT;
                }
            }
            TYPE_BARON => {
                // Engaging the Baron seals the Slaughterhouse door; any other state reopens it (and
                // the gauntlet port).
                if value == ENCOUNTER_IN_PROGRESS {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_ZIGGURAT_DOOR_BARON,
                        open: false,
                    });
                    // A re-pull after a wipe holds the gauntlet port shut again. upstream:
                    // `if (m_auiEncounter[type] == FAIL) DoUseOpenableObject(GO_PORT_GAUNTLET,
                    // false)`.
                    if self.slot(kind) == ENCOUNTER_FAIL {
                        self.pending.push(MapEffect::SetDoorOpen {
                            entry: GO_PORT_GAUNTLET,
                            open: false,
                        });
                    }
                    // If Aurius was enlisted, he joins the fight after a short delay.
                    if self.slot(TYPE_AURIUS) == ENCOUNTER_DONE {
                        self.aurius_summon_ms = AURIUS_SUMMON_MS;
                    }
                } else {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_PORT_GAUNTLET,
                        open: true,
                    });
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_ZIGGURAT_DOOR_BARON,
                        open: true,
                    });
                }
                // Killing the Baron within the ultimatum completes the run: reward the raid and free
                // Ysida. upstream: the `TYPE_BARON` DONE arm's `if (m_auiEncounter[TYPE_BARON_RUN] ==
                // IN_PROGRESS)` block.
                if value == ENCOUNTER_DONE && self.slot(TYPE_BARON_RUN) == ENCOUNTER_IN_PROGRESS {
                    self.set_data(TYPE_BARON_RUN, ENCOUNTER_DONE);
                    self.pending.push(MapEffect::RewardMapPlayers {
                        remove_aura: SPELL_BARON_ULTIMATUM,
                        kill_credit_npc: NPC_YSIDA,
                        cast_spell: SPELL_YSIDA_FREED,
                    });
                    self.pending.push(MapEffect::UseDoorOrButton(GO_YSIDA_CAGE));
                    if let Some(ysida) = self.ysida {
                        self.pending.push(MapEffect::MonsterScriptTextGuid {
                            guid: ysida,
                            text_id: SAY_EPILOGUE,
                        });
                        // She steps out of the opened cage. upstream: the DONE arm's
                        // `MovePoint(0, stratholmeLocation[8])`.
                        self.pending.push(MapEffect::CreatureMoveToPoint {
                            guid: ysida,
                            x: YSIDA_MOVE_POS.0,
                            y: YSIDA_MOVE_POS.1,
                            z: YSIDA_MOVE_POS.2,
                            point_id: 0,
                        });
                        // Freed, her questgiver/gossip cursor returns for the turn-in. upstream:
                        // the DONE arm's `SetFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_QUESTGIVER |
                        // UNIT_NPC_FLAG_GOSSIP)`.
                        self.pending.push(MapEffect::SetCreatureNpcFlags {
                            guid: ysida,
                            flags: NPC_FLAGS_QUESTGIVER_GOSSIP,
                            on: true,
                        });
                    }
                }
                // Aurius's finale: if he helped and survived, he feigns death and his questgiver
                // flags return so the follow-up quest can be turned in. upstream: the `if (GetData
                // (TYPE_AURIUS) == DONE)` arm of the Baron's DONE handling.
                if value == ENCOUNTER_DONE
                    && self.slot(TYPE_AURIUS) == ENCOUNTER_DONE
                    && let Some(aurius) = self.aurius
                {
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: aurius,
                        text_id: SAY_AURIUS_DEATH,
                    });
                    self.pending.push(MapEffect::SetCreatureStandState {
                        guid: aurius,
                        state: STAND_STATE_DEAD,
                    });
                    self.pending.push(MapEffect::SetCreatureNpcFlags {
                        guid: aurius,
                        flags: NPC_FLAGS_QUESTGIVER_GOSSIP,
                        on: true,
                    });
                }
                self.store_slot(kind, value);
            }
            TYPE_AURIUS => {
                // Turning in the Medallion of Faith enlists Aurius; hide his questgiver flag (the
                // gossip cursor stays) so no one else can re-turn-in. upstream: the `TYPE_AURIUS`
                // DONE arm's `RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_QUESTGIVER)`.
                if value == ENCOUNTER_DONE
                    && let Some(aurius) = self.aurius
                {
                    self.pending.push(MapEffect::SetCreatureNpcFlags {
                        guid: aurius,
                        flags: NPC_FLAG_QUESTGIVER,
                        on: false,
                    });
                }
                self.store_slot(kind, value);
            }
            TYPE_BLACK_GUARDS => {
                // The Black Guards falling opens the Baron door; a wipe reopens the gauntlet and a
                // re-engage after it seals the gauntlet again.
                if self.slot(kind) == value {
                    return;
                }
                match value {
                    // A wipe opens the gauntlet; re-engaging after one seals it again. upstream:
                    // the `data == FAIL` and `data == IN_PROGRESS && m_auiEncounter[type] == FAIL`
                    // arms.
                    ENCOUNTER_FAIL => self
                        .pending
                        .push(MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET)),
                    ENCOUNTER_IN_PROGRESS if self.slot(kind) == ENCOUNTER_FAIL => self
                        .pending
                        .push(MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET)),
                    ENCOUNTER_DONE => {
                        // The Baron gloats over the defeated undead, then his door opens. upstream:
                        // the DONE arm's `DoScriptText(SAY_UNDEAD_DEFEAT, baron)` +
                        // `DoUseDoorOrButton(GO_ZIGGURAT_DOOR_5)`.
                        self.pending.push(MapEffect::MonsterScriptText {
                            entry: NPC_BARON,
                            text_id: SAY_UNDEAD_DEFEAT,
                        });
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_ZIGGURAT_DOOR_BARON));
                    }
                    _ => {}
                }
                self.store_slot(kind, value);
            }
            TYPE_POSTMASTER => {
                // Each opened postbox advances the count; the second readies the Postmaster (the
                // GO-use then summons him on the next open). upstream: the TYPE_POSTMASTER arm.
                self.store_slot(kind, value);
                if value == ENCOUNTER_IN_PROGRESS {
                    self.postboxes_used += 1;
                    if self.postboxes_used == 2 {
                        self.store_slot(TYPE_POSTMASTER, ENCOUNTER_SPECIAL);
                    }
                }
            }
            TYPE_BARON_RUN => {
                // Using the gauntlet gate starts the 45-minute ultimatum: summon Ysida caged and
                // announce it. Re-entry while already running or failed is a no-op. upstream: the
                // `TYPE_BARON_RUN` IN_PROGRESS arm.
                if value == ENCOUNTER_IN_PROGRESS
                    && matches!(self.slot(kind), ENCOUNTER_IN_PROGRESS | ENCOUNTER_FAIL)
                {
                    return;
                }
                if value == ENCOUNTER_IN_PROGRESS {
                    self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_BARON,
                        text_id: SAY_ANNOUNCE_RUN_START,
                    });
                    // Every raider gets the 45-minute Baron Ultimatum countdown icon; the DONE
                    // arm's RewardMapPlayers strips it. upstream: the gauntlet gate casting
                    // 27861 on each group member missing it (stratholmeScripts.cpp).
                    self.pending.push(MapEffect::RewardMapPlayers {
                        remove_aura: 0,
                        kill_credit_npc: 0,
                        cast_spell: SPELL_BARON_ULTIMATUM,
                    });
                    self.pending.push(MapEffect::SummonCreatureAt {
                        entry: NPC_YSIDA,
                        position: world_core::entities::Position {
                            map: 329,
                            zone: 0,
                            x: YSIDA_CAGE_POS.0,
                            y: YSIDA_CAGE_POS.1,
                            z: YSIDA_CAGE_POS.2,
                            orientation: YSIDA_CAGE_POS.3,
                        },
                        despawn_ms: 0,
                    });
                    self.baron_run_ms = BARON_RUN_MS;
                    self.run_yell_counter = 0;
                } else if value == ENCOUNTER_DONE {
                    self.baron_run_ms = 0;
                }
                self.store_slot(kind, value);
            }
            TYPE_BARTHILAS_RUN => {
                // Using the service gate sends Barthilas fleeing toward the door to warn the Baron;
                // his run timer (in update) then teleports him to his throne — but only if he is
                // alive and not already fighting the party. Upstream leaves an embattled Barthilas
                // in his fight, and **still spends the slot**, so the gate is consumed either way:
                // `m_auiEncounter[type] = data` sits OUTSIDE that guard, which is what makes the
                // gate one-shot and what lets a later respawn still relocate him.
                // upstream: the `TYPE_BARTHILAS_RUN` IN_PROGRESS arm's
                // `barthilas && barthilas->IsAlive() && !barthilas->IsInCombat()`
                // (stratholme.cpp:427-441).
                if value == ENCOUNTER_IN_PROGRESS {
                    if !self.barthilas_busy
                        && let Some(barthilas) = self.barthilas
                    {
                        self.pending.push(MapEffect::MonsterScriptTextGuid {
                            guid: barthilas,
                            text_id: SAY_WARN_BARON,
                        });
                        // upstream: `barthilas->SetWalk(false)` ahead of the door `MovePoint`.
                        self.pending.push(MapEffect::SetCreatureWalk {
                            guid: barthilas,
                            walk: false,
                        });
                        self.pending.push(MapEffect::CreatureMoveToPoint {
                            guid: barthilas,
                            x: BARTHILAS_DOOR_POS.0,
                            y: BARTHILAS_DOOR_POS.1,
                            z: BARTHILAS_DOOR_POS.2,
                            point_id: 0,
                        });
                        self.barthilas_run_ms = BARTHILAS_RUN_MS;
                    }
                    // The sample belongs to this raise alone — upstream re-reads the creature every
                    // time, so a stale `true` must never survive into the next one.
                    self.barthilas_busy = false;
                }
                self.store_slot(kind, value);
            }
            // The parked watcher reporting a player/pet on its trap square. upstream: the
            // `Update` proximity scan calling `DoGateTrap(i)`.
            TYPE_GATE_TRAP_SCARLET | TYPE_GATE_TRAP_UNDEAD if value == ENCOUNTER_IN_PROGRESS => {
                self.spring_gate_trap(usize::from(kind == TYPE_GATE_TRAP_UNDEAD));
            }
            // The service gate handing over its live `IsAlive()`/`IsInCombat()` read of Barthilas,
            // one call before it raises `TYPE_BARTHILAS_RUN`. upstream: the `Creature*` re-read at
            // the head of the `TYPE_BARTHILAS_RUN` IN_PROGRESS arm (stratholme.cpp:430).
            DATA_BARTHILAS_BUSY => self.barthilas_busy = value != 0,
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            // A gate trap reads IN_PROGRESS while rearming and NOT_STARTED when armed — the
            // watcher's scan gate. Native: upstream reads `m_gateTrapTimers[gate][0]` directly.
            TYPE_GATE_TRAP_SCARLET | TYPE_GATE_TRAP_UNDEAD => {
                let gate = usize::from(kind == TYPE_GATE_TRAP_UNDEAD);
                if self.gate_trap_reset_ms.get(gate).is_some_and(|&ms| ms != 0) {
                    ENCOUNTER_IN_PROGRESS
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            }
            _ => self.slot(kind),
        }
    }

    #[expect(clippy::too_many_lines)]
    fn update(&mut self, diff: u32) {
        // The two gauntlet gate traps: tick each trap's rearm/reopen/critter clocks. The
        // player/pet proximity scan that springs a trap lives on its parked [`GateTrapWatcher`].
        // upstream: `Update`'s `m_gateTrapTimers` loop.
        for gate in 0..GATE_TRAP_GATES.len() {
            // The 30-min rearm — expiry just re-arms the trap. upstream: the `[i][0]` block.
            if let Some(reset) = self.gate_trap_reset_ms.get_mut(gate) {
                tick_timer(reset, diff);
            }
            // The portcullises swing open again. upstream: the `[i][1]` block's
            // `DoUseDoorOrButton` pair.
            if self
                .gate_trap_reopen_ms
                .get_mut(gate)
                .is_some_and(|ms| tick_timer(ms, diff))
                && let Some(pair) = GATE_TRAP_GATES.get(gate)
            {
                for &entry in pair {
                    self.pending.push(MapEffect::UseDoorOrButton(entry));
                }
            }
            // The plagued critters pour out. upstream: the `[i][2]` block's
            // `DoSpawnPlaguedCritters`.
            if self
                .gate_trap_critters_ms
                .get_mut(gate)
                .is_some_and(|ms| tick_timer(ms, diff))
            {
                self.spawn_plagued_critters(gate);
            }
        }
        // Shut the Slaughterhouse door again once Ramstein has had time to move out. upstream: the
        // `m_slaughterDoorTimer` block.
        if self.slaughter_door_ms != 0 {
            if self.slaughter_door_ms <= diff {
                self.slaughter_door_ms = 0;
                self.pending.push(MapEffect::SetDoorOpen {
                    entry: GO_ZIGGURAT_DOOR_RAMSTEIN,
                    open: false,
                });
            } else {
                self.slaughter_door_ms -= diff;
            }
        }
        // The Mindless Undead flood — summon up to 30, one every 400ms, each running to a random
        // point within 20 yd of the square centre. upstream: the `m_mindlessSummonTimer` block's
        // `SummonCreature(stratholmeLocation[4])` + `GetRandomPoint(stratholmeLocation[5], 20.0f)` +
        // `SetWalk(false)` + `MovePoint`.
        if self.mindless_summon_ms != 0 {
            if self.mindless_summoned >= MINDLESS_TOTAL {
                self.mindless_summon_ms = 0;
            } else if self.mindless_summon_ms <= diff {
                self.pending.push(MapEffect::SummonCreatureScatter {
                    entry: NPC_MINDLESS_UNDEAD,
                    spawn: strat_pos(MINDLESS_SPAWN),
                    spawn_radius: 0.0,
                    destination: strat_pos((
                        SLAUGHTER_SQUARE_CENTER.0,
                        SLAUGHTER_SQUARE_CENTER.1,
                        SLAUGHTER_SQUARE_CENTER.2,
                        0.0,
                    )),
                    move_radius: MINDLESS_SCATTER,
                    run: true,
                });
                self.mindless_summoned += 1;
                self.mindless_alive += 1;
                self.mindless_summon_ms = MINDLESS_SPAWN_MS;
            } else {
                self.mindless_summon_ms -= diff;
            }
        }
        // After the flood is cleared, the Black Guards march out: the Slaughterhouse door opens and
        // the five guards run to the square centre. upstream: the `m_blackGuardsTimer` block's
        // `DoOpenSlaughterhouseDoor(true)` + each guard's `GetRandomPoint(stratholmeLocation[5],
        // 10.0f)` + `MovePoint`. (A single rush to the centre stands in for the per-guard scatter,
        // and cannot skip an in-combat guard — the guards are still idle inside when released.)
        if self.black_guards_ms != 0 {
            if self.black_guards_ms <= diff {
                self.black_guards_ms = 0;
                self.pending.push(MapEffect::SetDoorOpen {
                    entry: GO_ZIGGURAT_DOOR_RAMSTEIN,
                    open: true,
                });
                if let Some(baron) = self.baron {
                    self.pending.push(MapEffect::RushCreaturesToPoint {
                        entry: NPC_BLACK_GUARD,
                        anchor: baron,
                        radius: BLACK_GUARD_SEARCH_RADIUS,
                        dest: SLAUGHTER_SQUARE_CENTER,
                    });
                }
            } else {
                self.black_guards_ms -= diff;
            }
        }
        // The slaughter-square march: while the gauntlet holds, one idle abomination shambles
        // toward the slaughter port every 30–45 s (the first 20 s after the square opens). Each is
        // marched once; a wipe (the FAIL arm) releases them. upstream: the `m_slaughterSquareTimer`
        // block (which picks the first alive, not-walking, not-in-combat abomination and breaks).
        if self.slaughter_square_ms != 0 {
            if self.slaughter_square_ms <= diff {
                let next = self
                    .abominations
                    .iter()
                    .copied()
                    .find(|g| !self.abominations_marched.contains(g));
                if let Some(guid) = next {
                    // A random point within 10 yd of the slaughter port. upstream:
                    // `GetRandomPoint(door, 10.0f)` (the square floor is flat, so the port's z serves).
                    let (cx, cy, cz) = GO_PORT_SLAUGHTER_POS;
                    let angle = rand::rng().random_range(0.0..std::f32::consts::TAU);
                    let dist = SLAUGHTER_MARCH_RADIUS * rand::rng().random_range(0.0_f32..1.0);
                    self.pending.push(MapEffect::CreatureMoveToPoint {
                        guid,
                        x: cx + dist * angle.cos(),
                        y: cy + dist * angle.sin(),
                        z: cz,
                        point_id: 0,
                    });
                    self.abominations_marched.push(guid);
                }
                // upstream: `m_slaughterSquareTimer = urand(30, 45) * IN_MILLISECONDS`.
                self.slaughter_square_ms = urand(30, 45) * 1_000;
            } else {
                self.slaughter_square_ms -= diff;
            }
        }
        // Barthilas's door-run ends: he blinks to his throne. upstream: the `m_barthilasRunTimer`
        // block — Clear/MoveIdle + NearTeleportTo(stratholmeLocation[1]).
        if self.barthilas_run_ms != 0 {
            if self.barthilas_run_ms <= diff {
                self.barthilas_run_ms = 0;
                if let Some(barthilas) = self.barthilas {
                    self.pending.push(MapEffect::TeleportCreature {
                        guid: barthilas,
                        x: BARTHILAS_THRONE_POS.0,
                        y: BARTHILAS_THRONE_POS.1,
                        z: BARTHILAS_THRONE_POS.2,
                        orientation: BARTHILAS_THRONE_POS.3,
                    });
                }
                self.set_data(TYPE_BARTHILAS_RUN, ENCOUNTER_DONE);
            } else {
                self.barthilas_run_ms -= diff;
            }
        }
        // Aurius joins the Baron fight after his delay (fires while the Baron is engaged, so it
        // runs before the run-clock gate). upstream: the `m_auriusSummonTimer` block — teleport
        // Aurius to the Baron, turn him hostile, and set him on the Baron.
        if self.aurius_summon_ms != 0 {
            if self.aurius_summon_ms <= diff {
                self.aurius_summon_ms = 0;
                // upstream: `if (Creature* baron = GetSingleCreatureFromStorage(NPC_BARON))` —
                // without the Baron there is nobody to join, and nothing happens.
                if let (Some(aurius), Some(baron)) = (self.aurius, self.baron) {
                    // He rises from his knees before charging in. upstream: the summon block's
                    // `SetStandState(UNIT_STAND_STATE_STAND)` ahead of the teleport.
                    self.pending.push(MapEffect::SetCreatureStandState {
                        guid: aurius,
                        state: STAND_STATE_STAND,
                    });
                    self.pending.push(MapEffect::TeleportCreature {
                        guid: aurius,
                        x: AURIUS_ENGAGE_POS.0,
                        y: AURIUS_ENGAGE_POS.1,
                        z: AURIUS_ENGAGE_POS.2,
                        orientation: AURIUS_ENGAGE_POS.3,
                    });
                    self.pending.push(MapEffect::SetCreatureNpcFlags {
                        guid: aurius,
                        flags: NPC_FLAGS_QUESTGIVER_GOSSIP,
                        on: false,
                    });
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: aurius,
                        text_id: SAY_AURIUS_AGGRO,
                    });
                    // upstream: `SetFactionTemporary(FACTION_VICTIM, TEMPFACTION_RESTORE_RESPAWN)`,
                    // then `aurius->AI()->AttackStart(baron)` — he goes for the Baron, not for
                    // whichever player the zone's combat would hand him.
                    self.pending.push(MapEffect::SetCreatureFactionTemporary {
                        guid: aurius,
                        faction: FACTION_VICTIM,
                        flags: TEMPFACTION_RESTORE_RESPAWN,
                    });
                    self.pending.push(MapEffect::CreatureAttackCreature {
                        attacker: aurius,
                        victim: baron,
                    });
                }
            } else {
                self.aurius_summon_ms -= diff;
            }
        }
        // upstream: Update's Baron-run block — the clock only ticks while the Baron is not engaged
        // (so the run can't expire mid-fight).
        if self.baron_run_ms == 0 || self.slot(TYPE_BARON) == ENCOUNTER_IN_PROGRESS {
            return;
        }
        // Countdown warnings.
        if self.run_yell_counter == 0 && self.baron_run_ms <= BARON_RUN_10_MIN_MS {
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_BARON,
                text_id: SAY_ANNOUNCE_RUN_10_MIN,
            });
            self.run_yell_counter = 1;
        } else if self.run_yell_counter == 1 && self.baron_run_ms <= BARON_RUN_5_MIN_MS {
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_BARON,
                text_id: SAY_ANNOUNCE_RUN_5_MIN,
            });
            self.run_yell_counter = 2;
        } else if self.run_yell_counter == 2 && self.baron_run_ms <= BARON_RUN_YSIDA_MS {
            if let Some(ysida) = self.ysida {
                self.pending.push(MapEffect::MonsterScriptTextGuid {
                    guid: ysida,
                    text_id: SAY_YSIDA_RUN_5_MIN,
                });
            }
            self.run_yell_counter = 3;
        }
        if self.baron_run_ms > diff {
            self.baron_run_ms -= diff;
            return;
        }
        // The clock ran out. The first expiry fails the run + opens the cage; after a short gap (the
        // run is already FAIL) the Baron soul-drains Ysida. upstream: the two-stage branch.
        if self.slot(TYPE_BARON_RUN) == ENCOUNTER_FAIL {
            if let (Some(baron), Some(ysida)) = (self.baron, self.ysida) {
                self.pending.push(MapEffect::CreatureCastSpell {
                    caster: baron,
                    target: ysida,
                    spell: SPELL_BARON_SOUL_DRAIN,
                });
            }
            if let Some(ysida) = self.ysida {
                self.pending.push(MapEffect::MonsterScriptTextGuid {
                    guid: ysida,
                    text_id: SAY_YSIDA_RUN_FAIL,
                });
            }
            self.baron_run_ms = 0;
        } else {
            self.set_data(TYPE_BARON_RUN, ENCOUNTER_FAIL);
            self.pending.push(MapEffect::UseDoorOrButton(GO_YSIDA_CAGE));
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_BARON,
                text_id: SAY_ANNOUNCE_RUN_FAIL,
            });
            self.baron_run_ms = BARON_RUN_FAIL_GAP_MS;
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// The third opener casts this to call Postmaster Malown (11143), readied by the first two
/// postboxes: a `SPELL_EFFECT_SUMMON_WILD` of him at the caster. upstream:
/// `SPELL_SUMMON_POSTMASTER`.
const SPELL_SUMMON_POSTMASTER: u32 = 24_627;
/// The Undead Postman trash — three spawn at each opened postbox. upstream: `NPC_UNDEAD_POSTMAN`.
const NPC_UNDEAD_POSTMAN: u32 = 11_142;
/// How near the opener the postmen appear. upstream: the `GetRandomPoint(..., 3.0f)` scatter.
const POSTMAN_SCATTER: f32 = 3.0;

/// `npc_aurius`: the Argent ally. Turning in the Medallion of Faith (quest 5122) enlists him — the
/// instance then teleports him into the Baron fight and runs his finale — and his greeting tracks
/// that in three states. upstream: `npc_aurius` (`GossipHello_npc_aurius` +
/// `QuestRewarded_npc_aurius`).
pub struct AuriusAi;

/// Which of Aurius's three pages greets the player, from the Baron's and his own encounter states.
/// The order matters: "the Baron fell and Aurius helped" has to be tested BEFORE "Aurius is
/// enlisted", because the third state satisfies the second as well.
/// upstream: `GossipHello_npc_aurius` (`stratholmeScripts.cpp:341-350`).
const fn aurius_greeting(baron: u32, aurius: u32) -> u32 {
    if baron == ENCOUNTER_DONE && aurius == ENCOUNTER_DONE {
        GOSSIP_TEXT_AURIUS_3
    } else if aurius == ENCOUNTER_DONE {
        GOSSIP_TEXT_AURIUS_2
    } else {
        GOSSIP_TEXT_AURIUS_1
    }
}

impl CreatureScript for AuriusAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // The greeting is a page with no rows, so the Medallion turn-in has to ride along with it —
        // which is exactly what `PrepareQuestMenu` before the send is for. Without it this script
        // would replace the default menu and hide the quest, which is why the greeting went
        // unported until the script menu could carry quests.
        // upstream: `GossipHello_npc_aurius`.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        let greeting = aurius_greeting(ctx.map_get_data(TYPE_BARON), ctx.map_get_data(TYPE_AURIUS));
        ctx.send_gossip_menu(player, greeting, &[]);
        true
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // upstream: QuestRewarded_npc_aurius — enlist Aurius once, before the Baron is down.
        if ctx.map_get_data(TYPE_BARON) == ENCOUNTER_DONE
            || ctx.map_get_data(TYPE_AURIUS) == ENCOUNTER_DONE
        {
            return;
        }
        if quest == QUEST_MEDALLION_FAITH {
            ctx.map_set_data(TYPE_AURIUS, ENCOUNTER_DONE);
        }
    }
}

/// `go_service_gate`: using the service entrance sends Barthilas fleeing to warn the Baron.
/// upstream: `GOUse_go_service_gate`.
pub struct ServiceGate;

impl GoUseScript for ServiceGate {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_BARTHILAS_RUN) == ENCOUNTER_NOT_STARTED {
            // Upstream evaluates `barthilas->IsAlive() && !barthilas->IsInCombat()` inside `SetData`
            // itself; a pure `MapScript` has no map to read, so the fact is sampled here — one call
            // earlier, same tick, off the instance's own guid store — and handed over through the
            // native busy slot. A Barthilas the instance has never seen counts as busy, which is the
            // C++ null check. upstream: stratholme.cpp:427-441 + stratholmeScripts.cpp:41-54.
            let busy = ctx
                .map_select_guid(NPC_BARTHILAS)
                .is_none_or(|barthilas| !ctx.is_alive(barthilas) || ctx.in_combat(barthilas));
            ctx.map_set_data(DATA_BARTHILAS_BUSY, u32::from(busy));
            ctx.map_set_data(TYPE_BARTHILAS_RUN, ENCOUNTER_IN_PROGRESS);
        }
        false
    }
}

/// `go_gauntlet_gate`: the first use of the gauntlet gate starts the Baron's 45-minute ultimatum.
/// upstream: `GOUse_go_gauntlet_gate` (the group-wide Baron Ultimatum aura — a visual countdown — is
/// a cosmetic follow-up; it needs a player-cast verb the [`EventCtx`] does not yet have).
pub struct GauntletGate;

impl GoUseScript for GauntletGate {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_BARON_RUN) == ENCOUNTER_NOT_STARTED {
            ctx.map_set_data(TYPE_BARON_RUN, ENCOUNTER_IN_PROGRESS);
        }
        false
    }
}

/// `go_stratholme_postbox`: opening a postbox spawns three Undead Postmen; the third postbox opened
/// (once two have readied the event) instead summons Postmaster Malown. Bound by entry to the six
/// Stratholme postboxes. upstream: `GOUse_go_stratholme_postbox`.
pub struct StratholmePostbox;

impl GoUseScript for StratholmePostbox {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        match ctx.map_get_data(TYPE_POSTMASTER) {
            ENCOUNTER_DONE => return false,
            ENCOUNTER_SPECIAL => {
                // The Postmaster is ready: the opener calls him with the summon spell.
                // upstream: `pPlayer->CastSpell(pPlayer, SPELL_SUMMON_POSTMASTER, …)`.
                ctx.player_cast_triggered_at_self(SPELL_SUMMON_POSTMASTER);
                ctx.map_set_data(TYPE_POSTMASTER, ENCOUNTER_DONE);
            }
            _ => ctx.map_set_data(TYPE_POSTMASTER, ENCOUNTER_IN_PROGRESS),
        }
        // Three Undead Postmen guard every opened postbox, standing until killed.
        for _ in 0..3 {
            ctx.summon_near_source(NPC_UNDEAD_POSTMAN, POSTMAN_SCATTER, TempSpawn::dead());
        }
        false
    }
}

#[cfg(test)]
mod instance_tests {
    use world_core::entities::Position;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_SPECIAL, MapEffect,
        MapScript,
    };

    use super::{
        AURIUS_SUMMON_MS, BARON_RUN_MS, BARTHILAS_RUN_MS, BLACK_GUARDS_MARCH_MS,
        DATA_BARTHILAS_BUSY, ENCOUNTER_NOT_STARTED, ENTRANCE, FACTION_VICTIM,
        GATE_TRAP_CRITTER_COUNT, GATE_TRAP_CRITTER_RADIUS, GATE_TRAP_CRITTERS_MS, GATE_TRAP_GATES,
        GATE_TRAP_POINTS, GATE_TRAP_REOPEN_MS, GATE_TRAP_RESET_MS, GO_FLAG_LOCKED,
        GO_GAUNTLET_GATE1, GO_PORT_GAUNTLET, GO_PORT_SLAUGHTER, GO_PORT_SLAUGHTER_GATE,
        GO_PORT_TRAP_GATE_1, GO_PORT_TRAP_GATE_3, GO_YSIDA_CAGE, GO_ZIGGURAT_DOOR_BARON,
        GO_ZIGGURAT_DOOR_BARONESS, InstanceStratholme, MINDLESS_SPAWN_MS, MINDLESS_TOTAL,
        NPC_ABOM_BILE, NPC_ABOM_VENOM, NPC_AURIUS, NPC_BALNAZZAR, NPC_BARON, NPC_BARONESS_ANASTARI,
        NPC_BARTHILAS, NPC_BLACK_GUARD, NPC_CRIMSON_GALLANT, NPC_CRYSTAL,
        NPC_FLAGS_QUESTGIVER_GOSSIP, NPC_MINDLESS_UNDEAD, NPC_RAMSTEIN, NPC_SKELETAL_BERSERKER,
        NPC_SKELETAL_GUARDIAN, NPC_STRATHOLME_TRIGGER, NPC_THUZADIN_ACOLYTE, NPC_TIMMY_THE_CRUEL,
        NPC_YSIDA, PLAGUED_CRITTERS, RAMSTEIN_POS, SAY_ANNOUNCE_RIVENDARE, SAY_AURIUS_DEATH,
        SAY_UNDEAD_DEFEAT, SLAUGHTER_SQUARE_CENTER, SLAUGHTER_SQUARE_START_MS,
        SPELL_BARON_ULTIMATUM, SPELL_SUICIDE, SPELL_YSIDA_FREED, STAND_STATE_DEAD, TYPE_AURIUS,
        TYPE_BARON, TYPE_BARON_RUN, TYPE_BARONESS, TYPE_BARTHILAS_RUN, TYPE_BLACK_GUARDS,
        TYPE_GATE_TRAP_SCARLET, TYPE_GATE_TRAP_UNDEAD, TYPE_NERUB, TYPE_PALLID, TYPE_POSTMASTER,
        TYPE_RAMSTEIN, ZIGGURAT_DOOR_POS,
    };

    fn origin() -> Position {
        Position {
            map: 329,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// A position at `(x, y, z)` on map 329.
    fn at(x: f32, y: f32, z: f32) -> Position {
        Position {
            x,
            y,
            z,
            ..origin()
        }
    }

    fn unit(entry: u32) -> shared::ObjectGuid {
        shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, entry)
    }

    /// A distinct guid per (entry, counter) pair, for spawns sharing an entry.
    fn unit_n(entry: u32, counter: u32) -> shared::ObjectGuid {
        shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, counter)
    }

    /// Spawns two acolytes and the crystal of ziggurat `i` beside its door, then kills the
    /// acolytes; returns the effects of the last death (the ziggurat-cleared beat).
    fn clear_ziggurat(st: &mut InstanceStratholme, i: usize) -> Vec<MapEffect> {
        let (x, y) = ZIGGURAT_DOOR_POS.get(i).copied().expect("a ziggurat index");
        let n = u32::try_from(i).expect("ziggurat index fits");
        let (a1, a2) = (
            unit_n(NPC_THUZADIN_ACOLYTE, n * 10 + 1),
            unit_n(NPC_THUZADIN_ACOLYTE, n * 10 + 2),
        );
        st.on_creature_create(NPC_THUZADIN_ACOLYTE, a1, at(x + 5.0, y, 140.0));
        st.on_creature_create(NPC_THUZADIN_ACOLYTE, a2, at(x, y + 5.0, 140.0));
        st.on_creature_create(NPC_CRYSTAL, unit_n(NPC_CRYSTAL, n), at(x, y - 5.0, 190.0));
        st.on_creature_death(NPC_THUZADIN_ACOLYTE, a1);
        let _ = st.take_effects();
        st.on_creature_death(NPC_THUZADIN_ACOLYTE, a2);
        st.take_effects()
    }

    /// Maleki entombs a random attacker who is NOT holding aggro, and a tomb that lands wipes that
    /// player's threat: with a tank on 100 and a mage on 50, it is the mage who goes to 0 and the
    /// tank keeps all of his.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stratholme/boss_maleki_the_pallid.cpp`
    /// `UpdateAI` (`SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1)`,
    /// then on `CAST_OK` `getThreatManager().modifyThreatPercent(pTarget, -100)` — 7cd99ec83)
    #[tokio::test]
    async fn malekis_ice_tomb_entombs_a_non_tank_and_wipes_its_threat() {
        use world_core::world::testkit::ScriptHarness;
        /// upstream: `NPC_MALEKI_THE_PALLID`.
        const NPC_MALEKI: u32 = 10_438;
        // Arrange
        let mut ice_tomb = world_core::spells::SpellTemplate::test_zeroed();
        ice_tomb.id = super::SPELL_ICE_TOMB;
        let mut map = ScriptHarness::new().with_spells([ice_tomb]);
        let tank = map.spawn_player();
        let mage = map.spawn_player();
        let maleki = map.spawn_scripted(NPC_MALEKI, Box::new(super::MalekiAi::default()), |_| {});
        map.engage(maleki, tank);
        {
            let mut ctx = map.ctx(maleki);
            ctx.add_threat(tank, 100.0);
            ctx.add_threat(mage, 50.0);
        }

        // Act: the Ice Tomb timer (15 s from reset) comes due.
        map.dispatch(maleki, |script, ctx| script.update(ctx, 15_000));

        // Assert
        assert_eq!(
            map.threat(maleki, mage),
            Some(0.0),
            "the entombed mage's threat is wiped"
        );
        assert!(
            map.threat(maleki, tank)
                .is_some_and(|threat| threat >= 100.0),
            "the tank is never the tomb's target"
        );
    }

    #[test]
    fn a_ziggurat_bosss_death_opens_its_door() {
        // Arrange / Act
        let mut st = InstanceStratholme::default();
        st.on_creature_death(NPC_BARONESS_ANASTARI, shared::ObjectGuid::EMPTY);

        // Assert
        assert_eq!(st.get_data(TYPE_BARONESS), ENCOUNTER_DONE);
        assert!(
            st.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_ZIGGURAT_DOOR_BARONESS))
        );
    }

    #[test]
    fn ramsteins_death_opens_the_slaughter_side_gate() {
        // Arrange / Act
        let mut st = InstanceStratholme::default();
        st.on_creature_death(NPC_RAMSTEIN, shared::ObjectGuid::EMPTY);

        // Assert
        assert!(
            st.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_PORT_SLAUGHTER_GATE))
        );
    }

    #[test]
    fn engaging_the_baron_seals_his_door_and_releasing_reopens_it() {
        // Arrange / Act: engage seals the Baron door.
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_BARON, ENCOUNTER_IN_PROGRESS);

        // Assert
        assert!(st.take_effects().contains(&MapEffect::SetDoorOpen {
            entry: GO_ZIGGURAT_DOOR_BARON,
            open: false,
        }));

        // Act: his death reopens it.
        st.set_data(TYPE_BARON, ENCOUNTER_DONE);
        assert!(st.take_effects().contains(&MapEffect::SetDoorOpen {
            entry: GO_ZIGGURAT_DOOR_BARON,
            open: true,
        }));
    }

    #[test]
    fn the_second_opened_postbox_readies_the_postmaster() {
        // Arrange / Act: two postboxes opened.
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_POSTMASTER, ENCOUNTER_IN_PROGRESS);
        assert_eq!(st.get_data(TYPE_POSTMASTER), ENCOUNTER_IN_PROGRESS);
        st.set_data(TYPE_POSTMASTER, ENCOUNTER_IN_PROGRESS);

        // Assert: the Postmaster is now ready to summon.
        assert_eq!(st.get_data(TYPE_POSTMASTER), ENCOUNTER_SPECIAL);
    }

    /// Starts the Baron run with Ysida spawned.
    fn baron_run_started() -> InstanceStratholme {
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_BARON_RUN, ENCOUNTER_IN_PROGRESS);
        // Ysida spawns from the IN_PROGRESS summon.
        st.on_creature_create(NPC_YSIDA, unit(NPC_YSIDA), origin());
        let _ = st.take_effects();
        st
    }

    #[test]
    fn killing_the_baron_in_time_rewards_the_raid_and_frees_ysida() {
        // Arrange
        let mut st = baron_run_started();
        assert_eq!(st.get_data(TYPE_BARON_RUN), ENCOUNTER_IN_PROGRESS);

        // Act: the Baron dies while the run is live.
        st.set_data(TYPE_BARON, ENCOUNTER_DONE);

        // Assert: the run completes, the raid is rewarded, and Ysida's cage opens.
        assert_eq!(st.get_data(TYPE_BARON_RUN), ENCOUNTER_DONE);
        let effects = st.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::RewardMapPlayers {
                kill_credit_npc: NPC_YSIDA,
                cast_spell: SPELL_YSIDA_FREED,
                ..
            }
        )));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_YSIDA_CAGE)));
    }

    #[test]
    fn the_gauntlet_gate_spawns_carrying_the_locked_flag() {
        // Arrange
        let mut st = InstanceStratholme::default();

        // Act: the gate spawns into the instance.
        st.on_object_create(GO_GAUNTLET_GATE1, shared::ObjectGuid::EMPTY);

        // Assert: the create patch raises GO_FLAG_LOCKED (the DB template lacks it).
        assert!(
            st.take_effects().contains(&MapEffect::SetGameObjectFlag {
                entry: GO_GAUNTLET_GATE1,
                flag: GO_FLAG_LOCKED,
                on: true,
            }),
            "the gauntlet gate must spawn locked or the client bypasses the key"
        );
    }

    #[test]
    fn caged_ysida_loses_her_gossip_until_the_baron_falls_in_time() {
        // Arrange: the run starts and Ysida spawns caged.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_BARON_RUN, ENCOUNTER_IN_PROGRESS);
        st.on_creature_create(NPC_YSIDA, unit(NPC_YSIDA), origin());

        // Assert: her questgiver/gossip cursor is stripped while caged.
        assert!(
            st.take_effects().contains(&MapEffect::SetCreatureNpcFlags {
                guid: unit(NPC_YSIDA),
                flags: NPC_FLAGS_QUESTGIVER_GOSSIP,
                on: false,
            }),
            "the caged summon hides Ysida's questgiver/gossip flags"
        );

        // Act: the Baron dies while the run is live.
        st.set_data(TYPE_BARON, ENCOUNTER_DONE);

        // Assert: freed, she gets her flags back (alongside the walk-out).
        assert!(
            st.take_effects().contains(&MapEffect::SetCreatureNpcFlags {
                guid: unit(NPC_YSIDA),
                flags: NPC_FLAGS_QUESTGIVER_GOSSIP,
                on: true,
            }),
            "a timely Baron kill restores Ysida's flags"
        );
    }

    #[test]
    fn the_service_gate_makes_barthilas_flee_then_teleport() {
        // Arrange: Barthilas present.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARTHILAS, unit(NPC_BARTHILAS), origin());

        // Act: the service gate is used — Barthilas warns the Baron and runs for the door.
        st.set_data(TYPE_BARTHILAS_RUN, ENCOUNTER_IN_PROGRESS);
        assert!(
            st.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::CreatureMoveToPoint { .. }))
        );

        // Act: his run timer elapses — he blinks to his throne and the run is done.
        st.update(BARTHILAS_RUN_MS);
        assert!(
            st.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::TeleportCreature { .. }))
        );
        assert_eq!(st.get_data(TYPE_BARTHILAS_RUN), ENCOUNTER_DONE);
    }

    /// PIN. Upstream guards the service-gate run on `barthilas->IsAlive() && !IsInCombat()`, and the
    /// port rendered that as `self.barthilas.is_some()` — no proxy for combat at all. Clicking the
    /// gate while the party fought him yanked him out of the fight to the door and blinked him
    /// across the instance 8 s later.
    ///
    /// The half that is easy to get wrong the other way is the slot: upstream's
    /// `m_auiEncounter[type] = data` sits OUTSIDE the guard, so an embattled Barthilas still SPENDS
    /// the gate — it is one-shot either way, and a later respawn still relocates him. A port that
    /// "skips the `SetData`" when he is busy is wrong on all three counts.
    ///
    /// Mutation-checked: dropping `!self.barthilas_busy &&` fails the first assert here and nothing
    /// else; dropping the `self.barthilas_busy = false` reset fails only the last.
    ///
    /// upstream: classic/.../stratholme/stratholme.cpp `TYPE_BARTHILAS_RUN` `IN_PROGRESS` (:427-441)
    #[test]
    fn an_embattled_barthilas_stays_in_his_fight_and_still_spends_the_gate() {
        // Arrange: Barthilas present, and the gate's live read says he is already fighting.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARTHILAS, unit(NPC_BARTHILAS), origin());
        let _ = st.take_effects();
        st.set_data(DATA_BARTHILAS_BUSY, 1);

        // Act: the gate is used mid-fight.
        st.set_data(TYPE_BARTHILAS_RUN, ENCOUNTER_IN_PROGRESS);

        // Assert: no door run and no warning yell — he is left in his fight.
        let effects = st.take_effects();
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::CreatureMoveToPoint { .. })),
            "an embattled Barthilas is not yanked to the door"
        );
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::MonsterScriptTextGuid { .. })),
            "an embattled Barthilas does not yell the warning"
        );

        // Assert: the run clock never armed, so the 8 s throne blink never fires either.
        st.update(BARTHILAS_RUN_MS);
        assert!(
            !st.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::TeleportCreature { .. })),
            "no run clock, no throne teleport"
        );

        // Assert: the slot is spent anyway — upstream stores it outside the guard.
        assert_eq!(st.get_data(TYPE_BARTHILAS_RUN), ENCOUNTER_IN_PROGRESS);

        // Assert: the sample is one-shot. Upstream re-reads the creature on every raise, so a stale
        // "busy" must not survive — otherwise one mid-fight click would brick the arc for good.
        st.on_creature_respawn(NPC_BARTHILAS, unit(NPC_BARTHILAS));
        let _ = st.take_effects();
        st.set_data(TYPE_BARTHILAS_RUN, ENCOUNTER_IN_PROGRESS);
        assert!(
            st.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::CreatureMoveToPoint { .. })),
            "the busy sample does not stick past the raise it was taken for"
        );
    }

    #[test]
    fn the_last_abomination_looses_ramstein() {
        // Arrange: the Baron and thirteen distinct slaughter-square abominations.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        let aboms: Vec<_> = (0..13).map(|n| unit_n(NPC_ABOM_BILE, n)).collect();
        for &guid in &aboms {
            st.on_creature_create(NPC_ABOM_BILE, guid, origin());
        }

        // Act: kill the first twelve — the gauntlet opens but Ramstein holds.
        for &guid in aboms.get(..12).expect("twelve abominations") {
            st.on_creature_death(NPC_ABOM_BILE, guid);
        }
        let before = st.take_effects();
        assert!(
            !before.iter().any(|e| matches!(
                e,
                MapEffect::SummonCreatureAt {
                    entry: NPC_RAMSTEIN,
                    ..
                } | MapEffect::SummonCreatureMovePoint {
                    entry: NPC_RAMSTEIN,
                    ..
                }
            )),
            "Ramstein waits while abominations remain"
        );

        // Act: the thirteenth abomination dies.
        st.on_creature_death(
            NPC_ABOM_BILE,
            aboms.last().copied().expect("an abomination"),
        );

        // Assert: Ramstein is loosed inside the Slaughterhouse and walks out to the square centre
        // (upstream's `MovePoint(0, stratholmeLocation[5])`) — standing still behind the door, he
        // is shut in when the 10 s door timer closes it.
        let effects = st.take_effects();
        let ramstein = effects.iter().find_map(|e| match e {
            MapEffect::SummonCreatureMovePoint {
                entry: NPC_RAMSTEIN,
                position,
                destination,
                ..
            } => Some((position.x, position.y, *destination)),
            _ => None,
        });
        assert_eq!(
            ramstein,
            Some((RAMSTEIN_POS.0, RAMSTEIN_POS.1, SLAUGHTER_SQUARE_CENTER)),
            "Ramstein must be summoned at stratholmeLocation[2] and sent to the square centre: \
             {effects:?}"
        );
    }

    #[test]
    fn ramsteins_death_floods_zombies_and_the_black_guards_finish_the_event() {
        // Arrange / Act: Ramstein dies.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_DONE);
        let effects = st.take_effects();

        // Assert: five Black Guards are summoned.
        let guards = effects
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    MapEffect::SummonCreatureAt {
                        entry: NPC_BLACK_GUARD,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(guards, 5);

        // The zombie flood spawns on the timer, each running to the square centre.
        st.update(MINDLESS_SPAWN_MS);
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureScatter {
                entry: NPC_MINDLESS_UNDEAD,
                ..
            }
        )));

        // Killing all five Black Guards finishes the slaughter and opens the Baron door.
        for _ in 0..5 {
            st.on_creature_death(NPC_BLACK_GUARD, unit(NPC_BLACK_GUARD));
        }
        assert_eq!(st.get_data(TYPE_BLACK_GUARDS), ENCOUNTER_DONE);
        assert!(
            st.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_ZIGGURAT_DOOR_BARON))
        );
    }

    #[test]
    fn enlisted_aurius_joins_when_the_baron_is_engaged() {
        // Arrange: Aurius and the Baron present, the medallion turned in.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_AURIUS, unit(NPC_AURIUS), origin());
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_AURIUS, ENCOUNTER_DONE);
        let _ = st.take_effects();

        // Act: the Baron is engaged, then Aurius's join delay elapses.
        st.set_data(TYPE_BARON, ENCOUNTER_IN_PROGRESS);
        let _ = st.take_effects();
        st.update(AURIUS_SUMMON_MS);

        // Assert: Aurius is teleported in and set on the Baron.
        let effects = st.take_effects();
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, MapEffect::TeleportCreature { .. }))
        );
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureFactionTemporary {
                faction: FACTION_VICTIM,
                flags: world_core::world::TEMPFACTION_RESTORE_RESPAWN,
                ..
            }
        )));
        // He attacks the Baron himself, not the zone. upstream: stratholme.cpp
        // `instance_stratholme::Update` (:1126-1128) — `aurius->AI()->AttackStart(baron)`.
        assert!(effects.contains(&MapEffect::CreatureAttackCreature {
            attacker: unit(NPC_AURIUS),
            victim: unit(NPC_BARON),
        }));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::EngageCreature { .. })),
            "no zone engage"
        );
    }

    #[test]
    fn the_run_fails_when_the_ultimatum_timer_expires() {
        // Arrange
        let mut st = baron_run_started();

        // Act: the full 45 minutes pass with the Baron never engaged.
        st.update(BARON_RUN_MS);

        // Assert: the run failed and Ysida's cage opened — but her stripped questgiver/gossip
        // flags stay off (upstream's FAIL walk-out never restores them).
        assert_eq!(st.get_data(TYPE_BARON_RUN), ENCOUNTER_FAIL);
        let effects = st.take_effects();
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_YSIDA_CAGE)));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::SetCreatureNpcFlags { on: true, .. })),
            "a failed run leaves Ysida's cursor stripped"
        );
    }

    #[test]
    fn the_run_clock_pauses_while_the_baron_fights() {
        // Arrange
        let mut st = baron_run_started();

        // Act: the raid engages the Baron and fights him for a full 45 minutes.
        st.on_creature_enter_combat(NPC_BARON, unit(NPC_BARON));
        st.update(BARON_RUN_MS);

        // Assert: the ultimatum has NOT expired mid-fight. upstream: Update gates the clock
        // on `GetData(TYPE_BARON) != IN_PROGRESS`.
        assert_eq!(st.get_data(TYPE_BARON_RUN), ENCOUNTER_IN_PROGRESS);

        // Act: a wipe resumes the clock, and the remaining time runs out.
        st.on_creature_evade(NPC_BARON, unit(NPC_BARON));
        st.update(BARON_RUN_MS);

        // Assert
        assert_eq!(st.get_data(TYPE_BARON_RUN), ENCOUNTER_FAIL);
    }

    #[test]
    fn the_run_start_lays_the_ultimatum_countdown_on_the_raid() {
        // Arrange
        let mut st = InstanceStratholme::default();

        // Act: the gauntlet gate starts the run.
        st.set_data(TYPE_BARON_RUN, ENCOUNTER_IN_PROGRESS);

        // Assert: every raider gets the 45-minute countdown aura.
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::RewardMapPlayers {
                cast_spell: SPELL_BARON_ULTIMATUM,
                ..
            }
        )));
    }

    #[test]
    fn a_late_entrant_finds_ysida_resummoned_after_the_run_resolved() {
        // Arrange: the run failed and Ysida (soul-drained) is gone.
        let mut st = baron_run_started();
        st.update(BARON_RUN_MS);
        st.on_creature_death(NPC_YSIDA, unit(NPC_YSIDA));
        let _ = st.take_effects();

        // Act: a player enters the instance.
        st.on_player_enter(unit(1), &|_| 0);

        // Assert: she is re-summoned outside the cage so the outcome is visible.
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt {
                entry: NPC_YSIDA,
                ..
            }
        )));

        // Act / Assert: while she stands, another entry summons nothing.
        st.on_creature_create(NPC_YSIDA, unit(NPC_YSIDA), origin());
        let _ = st.take_effects();
        st.on_player_enter(unit(1), &|_| 0);
        assert!(!st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt {
                entry: NPC_YSIDA,
                ..
            }
        )));
    }

    #[test]
    fn clearing_a_ziggurats_acolytes_shatters_its_crystal() {
        // Arrange / Act: the Baroness ziggurat's acolytes fall.
        let mut st = InstanceStratholme::default();
        let effects = clear_ziggurat(&mut st, 0);

        // Assert: the crystal suicides and the slot rises to SPECIAL.
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::CreatureCastSpell {
                spell: SPELL_SUICIDE,
                ..
            }
        )));
        assert_eq!(st.get_data(TYPE_BARONESS), ENCOUNTER_SPECIAL);
    }

    #[test]
    fn the_first_cleared_ziggurat_does_not_open_the_slaughter_ports() {
        // Arrange / Act: only the Baroness ziggurat is cleared.
        let mut st = InstanceStratholme::default();
        let effects = clear_ziggurat(&mut st, 0);

        // Assert: the gauntlet port stays shut.
        assert!(!effects.contains(&MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET)));
    }

    #[test]
    fn all_three_shattered_crystals_open_the_slaughter_ports() {
        // Arrange: two ziggurats already cleared.
        let mut st = InstanceStratholme::default();
        let _ = clear_ziggurat(&mut st, 0);
        let _ = clear_ziggurat(&mut st, 1);

        // Act: the third falls.
        let effects = clear_ziggurat(&mut st, 2);

        // Assert: Rivendare announces and both ports toward Slaughter Square swing open.
        assert_eq!(st.get_data(TYPE_NERUB), ENCOUNTER_SPECIAL);
        assert_eq!(st.get_data(TYPE_PALLID), ENCOUNTER_SPECIAL);
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptText {
                entry: NPC_BARON,
                text_id: SAY_ANNOUNCE_RIVENDARE,
            }
        )));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET)));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_PORT_SLAUGHTER)));
    }

    /// Spawns `count` Crimson Gallants in the courtyard pack (Timmy's 40 yd bin).
    fn courtyard_pack(st: &mut InstanceStratholme, count: u32) -> Vec<shared::ObjectGuid> {
        (0..count)
            .map(|n| {
                let guid = unit_n(NPC_CRIMSON_GALLANT, 100 + n);
                st.on_creature_create(NPC_CRIMSON_GALLANT, guid, at(3668.6, -3183.3, 126.2));
                guid
            })
            .collect()
    }

    fn timmy_summons(effects: &[MapEffect]) -> usize {
        effects
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    MapEffect::SummonCreatureAt {
                        entry: NPC_TIMMY_THE_CRUEL,
                        ..
                    }
                )
            })
            .count()
    }

    #[test]
    fn clearing_the_courtyard_pack_summons_timmy_once() {
        // Arrange: three courtyard defenders.
        let mut st = InstanceStratholme::default();
        let pack = courtyard_pack(&mut st, 3);

        // Act: the first two deaths do nothing; the last summons Timmy.
        for &guid in pack.get(..2).expect("two defenders") {
            st.on_creature_death(NPC_CRIMSON_GALLANT, guid);
        }
        assert_eq!(timmy_summons(&st.take_effects()), 0);
        st.on_creature_death(
            NPC_CRIMSON_GALLANT,
            pack.last().copied().expect("a defender"),
        );
        assert_eq!(timmy_summons(&st.take_effects()), 1);

        // Act / Assert: a respawned defender dying again does NOT summon a second Timmy —
        // upstream bins guids only at map load.
        let respawned = pack.first().copied().expect("a defender");
        st.on_creature_create(NPC_CRIMSON_GALLANT, respawned, at(3668.6, -3183.3, 126.2));
        st.on_creature_death(NPC_CRIMSON_GALLANT, respawned);
        assert_eq!(timmy_summons(&st.take_effects()), 0);
    }

    #[test]
    fn balnazzars_death_looses_the_crimson_throne_invaders() {
        // Arrange / Act: Balnazzar falls.
        let mut st = InstanceStratholme::default();
        st.on_creature_death(NPC_BALNAZZAR, unit(NPC_BALNAZZAR));

        // Assert: a five-skeleton Scourge wave rushes the Crimson Throne.
        let wave = st
            .take_effects()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    MapEffect::SummonCreatureScatter {
                        entry: NPC_SKELETAL_GUARDIAN | NPC_SKELETAL_BERSERKER,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(wave, 5);
    }

    #[test]
    fn the_entrance_invaders_rush_a_point_on_the_ground() {
        // Arrange
        let mut st = InstanceStratholme::default();

        // Act: the entrance wave spawns.
        st.spawn_scourge_invaders(ENTRANCE);

        // Assert: every skeleton runs to the walkway between the entrance (z 134.78) and the
        // Inner Bastion (z 135.00). Upstream's table reads z 314.18, 180 yd up; fixed here, see
        // UPSTREAM_BUGS.md (Stratholme's entrance invaders rush a point in the sky).
        let destinations: Vec<f32> = st
            .take_effects()
            .iter()
            .filter_map(|e| match e {
                MapEffect::SummonCreatureScatter { destination, .. } => Some(destination.z),
                _ => None,
            })
            .collect();
        assert_eq!(destinations.len(), 5);
        assert!(
            destinations.iter().all(|&z| (z - 134.18).abs() < 0.01),
            "{destinations:?}"
        );
    }

    /// The Summon-a-Stratholme-Trigger effects (the gate-trap watchers) in `effects`.
    fn watcher_summons(effects: &[MapEffect]) -> Vec<&MapEffect> {
        effects
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    MapEffect::SummonCreatureAt {
                        entry: NPC_STRATHOLME_TRIGGER,
                        ..
                    }
                )
            })
            .collect()
    }

    /// How many `UseDoorOrButton` effects on gate trap `gate`'s portcullis pair `effects` holds.
    fn trap_door_uses(effects: &[MapEffect], gate: usize) -> usize {
        let pair = GATE_TRAP_GATES.get(gate).expect("a trap gate index");
        effects
            .iter()
            .filter(|e| matches!(e, MapEffect::UseDoorOrButton(entry) if pair.contains(entry)))
            .count()
    }

    #[test]
    fn trap_gate_spawns_park_a_watcher_on_each_trap_square_once() {
        // Arrange
        let mut st = InstanceStratholme::default();

        // Act: the Scarlet-side pair's first portcullis spawns (twice — the once-latch).
        st.on_object_create(GO_PORT_TRAP_GATE_1, shared::ObjectGuid::EMPTY);
        let first = st.take_effects();
        st.on_object_create(GO_PORT_TRAP_GATE_1, shared::ObjectGuid::EMPTY);
        let second = st.take_effects();
        st.on_object_create(GO_PORT_TRAP_GATE_3, shared::ObjectGuid::EMPTY);
        let third = st.take_effects();

        // Assert: one watcher per trap square, parked exactly on it, and never twice.
        let (sx, sy, ..) = GATE_TRAP_POINTS[0];
        assert!(matches!(
            watcher_summons(&first).as_slice(),
            [MapEffect::SummonCreatureAt { position, .. }]
                if (position.x - sx).abs() < 0.01 && (position.y - sy).abs() < 0.01
        ));
        assert!(watcher_summons(&second).is_empty(), "once per instance");
        let (ux, uy, ..) = GATE_TRAP_POINTS[1];
        assert!(matches!(
            watcher_summons(&third).as_slice(),
            [MapEffect::SummonCreatureAt { position, .. }]
                if (position.x - ux).abs() < 0.01 && (position.y - uy).abs() < 0.01
        ));
    }

    #[test]
    fn an_arriving_watcher_is_notified_of_its_trap_square() {
        // Arrange
        let mut st = InstanceStratholme::default();
        let (w0, w1, stray) = (
            unit_n(NPC_STRATHOLME_TRIGGER, 1),
            unit_n(NPC_STRATHOLME_TRIGGER, 2),
            unit_n(NPC_STRATHOLME_TRIGGER, 3),
        );
        let (sx, sy, sz, _) = GATE_TRAP_POINTS[0];
        let (ux, uy, uz, _) = GATE_TRAP_POINTS[1];

        // Act: a watcher lands on each trap square; the DB's Crimson Throne trigger also loads.
        st.on_creature_create(NPC_STRATHOLME_TRIGGER, w0, at(sx, sy, sz));
        st.on_creature_create(NPC_STRATHOLME_TRIGGER, w1, at(ux, uy, uz));
        st.on_creature_create(NPC_STRATHOLME_TRIGGER, stray, at(3492.3, -3065.4, 135.6));
        let effects = st.take_effects();

        // Assert: each parked watcher is adopted with its gate index; the stray gets nothing.
        assert!(effects.contains(&MapEffect::NotifyCreature {
            target: w0,
            sender: shared::ObjectGuid::EMPTY,
            event: 0,
        }));
        assert!(effects.contains(&MapEffect::NotifyCreature {
            target: w1,
            sender: shared::ObjectGuid::EMPTY,
            event: 1,
        }));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::NotifyCreature { target, .. } if *target == stray)),
            "the Crimson Throne trigger spawn must stay inert",
        );
    }

    #[test]
    fn springing_a_gate_trap_slams_its_portcullis_pair_and_arms_the_rearm() {
        // Arrange
        let mut st = InstanceStratholme::default();

        // Act: the watcher reports a player on the Scarlet trap square.
        st.set_data(TYPE_GATE_TRAP_SCARLET, ENCOUNTER_IN_PROGRESS);
        let sprung = st.take_effects();
        st.set_data(TYPE_GATE_TRAP_SCARLET, ENCOUNTER_IN_PROGRESS);
        let resprung = st.take_effects();

        // Assert: both Scarlet portcullises slam; the rearming trap ignores a second spring.
        assert_eq!(trap_door_uses(&sprung, 0), 2);
        assert_eq!(st.get_data(TYPE_GATE_TRAP_SCARLET), ENCOUNTER_IN_PROGRESS);
        assert!(resprung.is_empty(), "a rearming trap must not re-spring");
        // The Undead-side trap is independent and still armed.
        assert_eq!(st.get_data(TYPE_GATE_TRAP_UNDEAD), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn a_sprung_trap_pours_thirty_critters_of_one_type_after_two_seconds() {
        // Arrange: the Undead-side trap springs.
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_GATE_TRAP_UNDEAD, ENCOUNTER_IN_PROGRESS);
        let _ = st.take_effects();

        // Act: the 2 s critter delay elapses.
        st.update(GATE_TRAP_CRITTERS_MS);
        let effects = st.take_effects();

        // Assert: 30 critters of ONE plagued type, scattered within 8 yd of the trap square.
        let (x, y, z, _) = GATE_TRAP_POINTS[1];
        let critters: Vec<_> = effects
            .iter()
            .filter_map(|e| match e {
                MapEffect::SummonCreatureAt {
                    entry, position, ..
                } if PLAGUED_CRITTERS.contains(entry) => Some((*entry, *position)),
                _ => None,
            })
            .collect();
        assert_eq!(critters.len(), GATE_TRAP_CRITTER_COUNT as usize);
        let first = critters.first().map(|&(entry, _)| entry).expect("a wave");
        for &(entry, position) in &critters {
            assert_eq!(entry, first, "one critter type per wave");
            let d2 = (position.x - x).powi(2) + (position.y - y).powi(2);
            assert!(
                d2 <= GATE_TRAP_CRITTER_RADIUS * GATE_TRAP_CRITTER_RADIUS + 0.01,
                "critters scatter within 8 yd of the trap square",
            );
            assert!((position.z - z).abs() < 0.01);
        }
        // A later tick does not repeat the wave.
        st.update(GATE_TRAP_CRITTERS_MS);
        assert!(
            st.take_effects()
                .iter()
                .all(|e| !matches!(e, MapEffect::SummonCreatureAt { entry, .. }
                    if PLAGUED_CRITTERS.contains(entry)))
        );
    }

    #[test]
    fn a_sprung_trap_reopens_its_gates_after_twenty_seconds() {
        // Arrange: the Scarlet trap springs and its critter wave has passed.
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_GATE_TRAP_SCARLET, ENCOUNTER_IN_PROGRESS);
        let _ = st.take_effects();
        st.update(GATE_TRAP_CRITTERS_MS);
        let _ = st.take_effects();

        // Act: the rest of the 20 s reopen delay elapses.
        st.update(GATE_TRAP_REOPEN_MS - GATE_TRAP_CRITTERS_MS);

        // Assert: both portcullises swing again (and only once).
        assert_eq!(trap_door_uses(&st.take_effects(), 0), 2);
        st.update(1_000);
        assert_eq!(trap_door_uses(&st.take_effects(), 0), 0);
    }

    #[test]
    fn a_gate_trap_rearms_after_thirty_minutes() {
        // Arrange: a sprung Scarlet trap, its reopen already served.
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_GATE_TRAP_SCARLET, ENCOUNTER_IN_PROGRESS);
        st.update(GATE_TRAP_REOPEN_MS);
        let _ = st.take_effects();
        assert_eq!(st.get_data(TYPE_GATE_TRAP_SCARLET), ENCOUNTER_IN_PROGRESS);

        // Act: the rest of the 30-minute cooldown runs out.
        st.update(GATE_TRAP_RESET_MS);

        // Assert: the trap is armed again and can spring anew.
        assert_eq!(st.get_data(TYPE_GATE_TRAP_SCARLET), ENCOUNTER_NOT_STARTED);
        let _ = st.take_effects();
        st.set_data(TYPE_GATE_TRAP_SCARLET, ENCOUNTER_IN_PROGRESS);
        assert_eq!(trap_door_uses(&st.take_effects(), 0), 2);
    }

    /// Opens the slaughter square with two abominations present (the first aggro arms the march).
    fn slaughter_square_opened() -> InstanceStratholme {
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.on_creature_create(NPC_ABOM_BILE, unit_n(NPC_ABOM_BILE, 1), origin());
        st.on_creature_create(NPC_ABOM_VENOM, unit_n(NPC_ABOM_VENOM, 2), origin());
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_SPECIAL);
        let _ = st.take_effects();
        st
    }

    fn abomination_marches(effects: &[MapEffect]) -> bool {
        effects
            .iter()
            .any(|e| matches!(e, MapEffect::CreatureMoveToPoint { .. }))
    }

    #[test]
    fn an_idle_abomination_marches_toward_the_slaughter_port() {
        // Arrange: the square is open with abominations waiting.
        let mut st = slaughter_square_opened();

        // Act: the 20 s march seed elapses.
        st.update(SLAUGHTER_SQUARE_START_MS);

        // Assert: one abomination is sent shambling toward the port.
        assert!(
            abomination_marches(&st.take_effects()),
            "an abomination marches while the gauntlet holds"
        );
    }

    #[test]
    fn a_gauntlet_wipe_stops_the_slaughter_square_march() {
        // Arrange: the square is open and one abomination has already been marched.
        let mut st = slaughter_square_opened();
        st.update(SLAUGHTER_SQUARE_START_MS);
        assert!(abomination_marches(&st.take_effects()));

        // Act: a wipe fails the gauntlet.
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_FAIL);
        let fail = st.take_effects();

        // Assert: the gauntlet reopens and the march is disarmed — no further marches.
        assert!(fail.contains(&MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET)));
        st.update(60_000);
        assert!(
            !abomination_marches(&st.take_effects()),
            "a failed gauntlet stops the march"
        );
    }

    /// Enlists Aurius with the Baron present (the medallion turned in).
    fn aurius_enlisted() -> InstanceStratholme {
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_AURIUS, unit(NPC_AURIUS), origin());
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_AURIUS, ENCOUNTER_DONE);
        let _ = st.take_effects();
        st
    }

    #[test]
    fn a_surviving_aurius_feigns_death_when_the_baron_falls() {
        // Arrange: Aurius enlisted and still alive.
        let mut st = aurius_enlisted();

        // Act: the Baron falls.
        st.set_data(TYPE_BARON, ENCOUNTER_DONE);

        // Assert: Aurius plays out his feign-death finale.
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureStandState {
                state: STAND_STATE_DEAD,
                ..
            }
        )));
    }

    #[test]
    fn a_slain_aurius_gets_no_baron_finale() {
        // Arrange: Aurius enlisted, then slain during the Baron fight.
        let mut st = aurius_enlisted();
        st.on_creature_death(NPC_AURIUS, unit(NPC_AURIUS));
        let death = st.take_effects();

        // Act: the Baron falls afterward.
        st.set_data(TYPE_BARON, ENCOUNTER_DONE);
        let finale = st.take_effects();

        // Assert: his own death yelled his epitaph, but his corpse gets no feign-death finale.
        assert!(death.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptTextGuid {
                text_id: SAY_AURIUS_DEATH,
                ..
            }
        )));
        assert!(
            !finale
                .iter()
                .any(|e| matches!(e, MapEffect::SetCreatureStandState { .. })),
            "a dead Aurius gets no feign-death finale"
        );
    }

    #[test]
    fn a_respawned_barthilas_relocates_to_the_throne_only_after_the_run_starts() {
        // Arrange: Barthilas present, the run not yet started.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARTHILAS, unit(NPC_BARTHILAS), origin());

        // Act: he respawns before the service gate is ever used.
        st.on_creature_respawn(NPC_BARTHILAS, unit(NPC_BARTHILAS));

        // Assert: no relocation — he keeps his patrol post.
        assert!(
            !st.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::TeleportCreature { .. })),
            "a fresh Barthilas keeps his patrol post"
        );

        // Act: the run starts, then he respawns.
        st.set_data(TYPE_BARTHILAS_RUN, ENCOUNTER_IN_PROGRESS);
        let _ = st.take_effects();
        st.on_creature_respawn(NPC_BARTHILAS, unit(NPC_BARTHILAS));

        // Assert: now he blinks to the throne.
        assert!(
            st.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::TeleportCreature { .. })),
            "a respawned Barthilas relocates once the run has begun"
        );
    }

    #[test]
    fn the_black_guards_defeat_makes_the_baron_gloat() {
        // Arrange: Ramstein's death summons the five Black Guards.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_DONE);
        let _ = st.take_effects();

        // Act: all five Black Guards fall.
        for _ in 0..5 {
            st.on_creature_death(NPC_BLACK_GUARD, unit(NPC_BLACK_GUARD));
        }

        // Assert: the Baron gloats over the defeated undead.
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptText {
                entry: NPC_BARON,
                text_id: SAY_UNDEAD_DEFEAT,
            }
        )));
    }

    #[test]
    fn the_cleared_zombie_flood_marches_the_black_guards_out() {
        // Arrange: Ramstein dies, then the whole 30-strong flood is summoned and cleared.
        let mut st = InstanceStratholme::default();
        st.on_creature_create(NPC_BARON, unit(NPC_BARON), origin());
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_DONE);
        let _ = st.take_effects();
        for _ in 0..MINDLESS_TOTAL {
            st.update(MINDLESS_SPAWN_MS);
        }
        let _ = st.take_effects();
        for n in 0..MINDLESS_TOTAL {
            st.on_creature_death(NPC_MINDLESS_UNDEAD, unit_n(NPC_MINDLESS_UNDEAD, n));
        }

        // Act: the 60 s march delay elapses.
        st.update(BLACK_GUARDS_MARCH_MS);

        // Assert: the surviving guards rush the square centre.
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::RushCreaturesToPoint {
                entry: NPC_BLACK_GUARD,
                ..
            }
        )));
    }
}

#[cfg(test)]
mod aurius_gossip_tests {
    use world_core::scripts::{ENCOUNTER_DONE, ENCOUNTER_NOT_STARTED};

    use super::{
        GOSSIP_TEXT_AURIUS_1, GOSSIP_TEXT_AURIUS_2, GOSSIP_TEXT_AURIUS_3, aurius_greeting,
    };

    /// Aurius has three things to say and they are not interchangeable: he is waiting for the
    /// Medallion, he has been enlisted, or he stood with the raid and the Baron fell. The third
    /// state also satisfies the second, so the arms have to be tested in upstream's order — a
    /// greeting that checks "enlisted" first would leave him thanking nobody forever.
    ///
    /// Mutation: disabling the `baron == ENCOUNTER_DONE && aurius == ENCOUNTER_DONE` arm, or
    /// reordering the two `ENCOUNTER_DONE` arms, fails this and only this test in the workspace.
    ///
    /// upstream: `GossipHello_npc_aurius` (`stratholmeScripts.cpp:341-350`).
    #[test]
    fn aurius_greets_with_the_page_his_state_earned() {
        // Arrange / Act / Assert — before the Medallion.
        assert_eq!(
            aurius_greeting(ENCOUNTER_NOT_STARTED, ENCOUNTER_NOT_STARTED),
            GOSSIP_TEXT_AURIUS_1,
        );
        // Enlisted, Baron still standing.
        assert_eq!(
            aurius_greeting(ENCOUNTER_NOT_STARTED, ENCOUNTER_DONE),
            GOSSIP_TEXT_AURIUS_2,
        );
        // The Baron fell WITH his help — the state that also satisfies the arm above it.
        assert_eq!(
            aurius_greeting(ENCOUNTER_DONE, ENCOUNTER_DONE),
            GOSSIP_TEXT_AURIUS_3,
            "a Baron kill Aurius joined must not read as merely enlisted",
        );
        // The Baron fell without him: he never got the Medallion, so he is still waiting.
        assert_eq!(
            aurius_greeting(ENCOUNTER_DONE, ENCOUNTER_NOT_STARTED),
            GOSSIP_TEXT_AURIUS_1,
        );
    }
}

#[cfg(test)]
mod postbox_tests {
    use shared::ObjectGuid;
    use world_core::scripts::{GoUseScript as _, MapScript as _};
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{InstanceStratholme, NPC_UNDEAD_POSTMAN, StratholmePostbox, TYPE_POSTMASTER};
    use world_core::scripts::ENCOUNTER_IN_PROGRESS;

    /// `SPELL_SUMMON_POSTMASTER` — `SPELL_EFFECT_SUMMON_WILD` (41) of Postmaster Malown at the
    /// caster (`TARGET_LOCATION_CASTER_SRC`, 18).
    const SPELL_SUMMON_POSTMASTER: u32 = 24_627;
    /// Postmaster Malown. upstream: the creature `SPELL_SUMMON_POSTMASTER` summons.
    const NPC_POSTMASTER: u32 = 11_143;

    /// A Stratholme map with `boxes` postboxes already opened.
    fn stratholme_with_boxes_opened(boxes: u32) -> ScriptHarness {
        let mut instance = InstanceStratholme::default();
        for _ in 0..boxes {
            instance.set_data(TYPE_POSTMASTER, ENCOUNTER_IN_PROGRESS);
        }
        let _ = instance.take_effects();
        let mut summon = world_core::spells::SpellTemplate::test_zeroed();
        summon.id = SPELL_SUMMON_POSTMASTER;
        summon.effect = [41, 0, 0];
        summon.misc_value = [i32::try_from(NPC_POSTMASTER).unwrap_or(0), 0, 0];
        summon.implicit_target_a = [18, 0, 0];
        ScriptHarness::new()
            .with_map_id(329, 1)
            .with_map_script(Box::new(instance))
            .with_spells([summon])
    }

    /// Every opened postbox brings three Undead Postmen that stand until killed; a zero-length
    /// out-of-combat window would unsummon them before they engage.
    /// upstream: `stratholmeScripts.cpp` `GOUse_go_stratholme_postbox` — `SummonCreature(
    /// NPC_UNDEAD_POSTMAN, …, TEMPSPAWN_DEAD_DESPAWN, 0)`.
    #[tokio::test]
    async fn the_undead_postmen_stand_until_killed() {
        // Arrange
        let mut map = stratholme_with_boxes_opened(0);
        let player = map.spawn_player();

        // Act
        StratholmePostbox.on_use(&mut map.event_ctx(player, ObjectGuid::EMPTY));

        // Assert
        let postmen: Vec<TempSpawn> = map
            .summon_requests()
            .into_iter()
            .filter(|summon| summon.entry == NPC_UNDEAD_POSTMAN)
            .map(|summon| summon.spawn)
            .collect();
        assert_eq!(postmen, vec![TempSpawn::dead(); 3]);
    }

    /// The third postbox has the opener cast Summon Postmaster Malown, so Malown arrives under the
    /// spell's own summon rules rather than a zero-length script summon.
    /// upstream: `GOUse_go_stratholme_postbox` — `pPlayer->CastSpell(pPlayer,
    /// SPELL_SUMMON_POSTMASTER, TRIGGERED_OLD_TRIGGERED)`.
    #[tokio::test]
    async fn the_third_postbox_casts_the_postmaster_summon() {
        // Arrange — two boxes opened ready the Postmaster.
        let mut map = stratholme_with_boxes_opened(2);
        let player = map.spawn_player();

        // Act
        StratholmePostbox.on_use(&mut map.event_ctx(player, ObjectGuid::EMPTY));

        // Assert
        let malown: Vec<TempSpawn> = map
            .summon_requests()
            .into_iter()
            .filter(|summon| summon.entry == NPC_POSTMASTER)
            .map(|summon| summon.spawn)
            .collect();
        assert_eq!(malown.len(), 1, "Malown is summoned once");
        assert_ne!(
            malown.first().copied(),
            Some(TempSpawn::timed_ooc_or_dead(0)),
            "Malown comes from the summon spell, not a zero-length script summon"
        );
    }
}

#[cfg(test)]
mod gauntlet_port_tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_SPECIAL, MapEffect,
        MapScript,
    };

    use super::{
        GO_PORT_GAUNTLET, InstanceStratholme, TYPE_BARON, TYPE_BLACK_GUARDS, TYPE_RAMSTEIN,
    };

    /// How many times `effects` swing the gauntlet port.
    fn port_toggles(effects: &[MapEffect]) -> usize {
        effects
            .iter()
            .filter(|effect| **effect == MapEffect::UseDoorOrButton(GO_PORT_GAUNTLET))
            .count()
    }

    /// Re-pulling Ramstein after a wipe on him seals the port the wipe opened.
    /// upstream: `stratholme.cpp` `SetData(TYPE_RAMSTEIN)` — `if (data == IN_PROGRESS &&
    /// m_auiEncounter[type] == FAIL) DoUseDoorOrButton(GO_PORT_GAUNTLET)`.
    #[test]
    fn re_pulling_ramstein_after_a_wipe_reseals_the_port() {
        // Arrange — the square opened (one toggle), then a wipe (a second toggle).
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_SPECIAL);
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_FAIL);
        let _ = st.take_effects();

        // Act
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_IN_PROGRESS);

        // Assert
        assert_eq!(port_toggles(&st.take_effects()), 1);
    }

    /// Re-engaging the Black Guards' wave after a wipe on it seals the port again, so the next wipe
    /// opens it rather than shutting the raid out of Slaughter Square.
    /// upstream: `SetData(TYPE_BLACK_GUARDS)` — `if (data == IN_PROGRESS && m_auiEncounter[type] ==
    /// FAIL) DoUseDoorOrButton(GO_PORT_GAUNTLET)`.
    #[test]
    fn re_engaging_the_black_guards_after_a_wipe_reseals_the_port() {
        // Arrange
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_RAMSTEIN, ENCOUNTER_DONE);
        st.set_data(TYPE_BLACK_GUARDS, ENCOUNTER_IN_PROGRESS);
        st.set_data(TYPE_BLACK_GUARDS, ENCOUNTER_FAIL);
        let _ = st.take_effects();

        // Act
        st.set_data(TYPE_BLACK_GUARDS, ENCOUNTER_IN_PROGRESS);

        // Assert
        assert_eq!(port_toggles(&st.take_effects()), 1);
    }

    /// Re-pulling the Baron after a wipe holds the port shut again.
    /// upstream: `SetData(TYPE_BARON)` `IN_PROGRESS` — `if (m_auiEncounter[type] == FAIL)
    /// DoUseOpenableObject(GO_PORT_GAUNTLET, false)`.
    #[test]
    fn re_pulling_the_baron_after_a_wipe_closes_the_port() {
        // Arrange
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_BARON, ENCOUNTER_IN_PROGRESS);
        st.set_data(TYPE_BARON, ENCOUNTER_FAIL);
        let _ = st.take_effects();

        // Act
        st.set_data(TYPE_BARON, ENCOUNTER_IN_PROGRESS);

        // Assert
        assert!(st.take_effects().contains(&MapEffect::SetDoorOpen {
            entry: GO_PORT_GAUNTLET,
            open: false,
        }));
    }

    /// A first Baron pull (no wipe before it) leaves the port alone.
    #[test]
    fn a_first_baron_pull_leaves_the_port_alone() {
        let mut st = InstanceStratholme::default();
        st.set_data(TYPE_BARON, ENCOUNTER_IN_PROGRESS);
        assert!(!st.take_effects().contains(&MapEffect::SetDoorOpen {
            entry: GO_PORT_GAUNTLET,
            open: false,
        }));
    }
}

#[cfg(test)]
mod winner_box_tests {
    use shared::ObjectGuid;
    use world_core::scripts::{MapEffect, MapScript};
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{InstanceStratholme, NPC_JARIEN, NPC_SOTHOS, SPELL_SUMMON_WINNER_BOX};
    use world_core::entities::Position;

    fn origin() -> Position {
        Position {
            map: 329,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// The Jarien and Sothos Trigger, whose `EventAI` summons the pair.
    const NPC_JARIEN_SOTHOS_TRIGGER: u32 = 16_046;

    fn winner_box(effects: &[MapEffect]) -> Vec<ObjectGuid> {
        effects
            .iter()
            .filter_map(|e| match e {
                MapEffect::SpawnerCastSpellTriggered {
                    creature,
                    spell: SPELL_SUMMON_WINNER_BOX,
                } => Some(*creature),
                _ => None,
            })
            .collect()
    }

    /// Once both Jarien and Sothos have fallen, their trigger conjures the winner box — once, and
    /// again only for a freshly summoned pair. upstream: `stratholme.cpp` `OnCreatureDeath`
    /// (`NPC_JARIEN` / `NPC_SOTHOS` → `spawner->CastSpell(nullptr, SPELL_SUMMON_WINNER_BOX, …)` once
    /// both flags are set) and `OnCreatureRespawn` (the flags reset).
    #[test]
    fn the_second_of_jarien_and_sothos_to_fall_has_the_trigger_cast_the_winner_box() {
        // Arrange — the pair is summoned.
        let mut st = InstanceStratholme::default();
        let jarien = ObjectGuid::from_raw(1);
        let sothos = ObjectGuid::from_raw(2);
        st.on_creature_create(NPC_JARIEN, jarien, origin());
        st.on_creature_create(NPC_SOTHOS, sothos, origin());
        let _ = st.take_effects();

        // Act / Assert — the first death conjures nothing, the second does, through its spawner.
        st.on_creature_death(NPC_JARIEN, jarien);
        assert!(winner_box(&st.take_effects()).is_empty());
        st.on_creature_death(NPC_SOTHOS, sothos);
        assert_eq!(winner_box(&st.take_effects()), vec![sothos]);

        // A fresh pair starts the count again.
        let jarien_2 = ObjectGuid::from_raw(3);
        st.on_creature_create(NPC_JARIEN, jarien_2, origin());
        st.on_creature_create(NPC_SOTHOS, ObjectGuid::from_raw(4), origin());
        let _ = st.take_effects();
        st.on_creature_death(NPC_JARIEN, jarien_2);
        assert!(winner_box(&st.take_effects()).is_empty());
    }

    /// End to end: the trigger summons the pair, both die, and the trigger itself casts the box.
    /// upstream: `Creature::GetSpawner()` + `Unit::CastSpell(nullptr, spell, TRIGGERED_OLD_TRIGGERED)`.
    #[tokio::test]
    async fn the_winner_box_is_cast_by_the_summoning_trigger() {
        // Arrange — the box spell is a self aura for the test; the trigger summons the pair.
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_SUMMON_WINNER_BOX;
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.apply_aura = [4, 0, 0];
        let mut map = ScriptHarness::new()
            .with_spells([spell])
            .with_map_script(Box::<InstanceStratholme>::default());
        let trigger = map.spawn_creature(NPC_JARIEN_SOTHOS_TRIGGER, |_| {});
        let mut pair = Vec::new();
        for entry in [NPC_JARIEN, NPC_SOTHOS] {
            let guid = map.next_summon_guid(entry);
            map.ctx(trigger).summon_at(
                entry,
                (0.0, 0.0, 0.0, 0.0),
                world_core::world::TempSpawn::dead(),
                None,
                None,
            );
            map.land_summon(guid, trigger);
            pair.push(guid);
        }

        // Act
        for guid in pair {
            map.kill(guid, trigger);
        }

        // Assert
        assert!(
            !map.aura_casters(trigger, SPELL_SUMMON_WINNER_BOX)
                .is_empty()
        );
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{
        ENCOUNTER_IN_PROGRESS, InstanceStratholme, MalekiAi, SPELL_FROST_ARMOR,
        SPELL_SUMMON_POSTMASTER, StratholmePostbox, TYPE_POSTMASTER,
    };
    use world_core::scripts::{CreatureScript, GoUseScript, MapScript};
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

    /// Maleki's Frost Armor is `DoCastSpellIfCan(nullptr, …, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`:
    /// the cast names no unit (its `SMSG_SPELL_GO` carries a zero mask), and a reset while the armor
    /// is still up casts nothing.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stratholme/boss_maleki_the_pallid.cpp`
    /// `boss_maleki_the_pallidAI::Reset` (:53) → `classic/src/game/AI/BaseAI/UnitAI.cpp`
    /// `UnitAI::DoCastSpellIfCan`
    #[tokio::test]
    async fn malekis_frost_armor_names_no_unit_and_waits_for_the_aura_to_lapse() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_FROST_ARMOR, false)]);
        let watcher = map.spawn_player();
        let maleki = map.spawn_creature(10_438, |_| {});
        let _ = map.spell_go_targets(watcher, SPELL_FROST_ARMOR);

        // Act
        MalekiAi::default().reset(&mut map.ctx(maleki));

        // Assert
        assert_eq!(
            map.spell_go_targets(watcher, SPELL_FROST_ARMOR),
            vec![(maleki.raw(), 0, None)],
            "DoCastSpellIfCan(nullptr) names no unit"
        );
        MalekiAi::default().reset(&mut map.ctx(maleki));
        assert!(
            map.spell_go_targets(watcher, SPELL_FROST_ARMOR).is_empty(),
            "CAST_AURA_NOT_PRESENT: the armor is still up"
        );
    }

    /// The postbox's opener calls the Postmaster with `pPlayer->CastSpell(pPlayer, …)`: the cast
    /// NAMES the opener, so an exclude-caster template is refused at him.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stratholme/stratholmeScripts.cpp`
    /// `GOUse_go_stratholme_postbox` (:110) → `classic/src/game/Spells/Spell.cpp` `Spell::CheckCast`
    /// (:4902-4908)
    #[tokio::test]
    async fn the_postbox_opener_names_himself() {
        // Arrange: two postboxes already opened, so the Postmaster is ready.
        let mut instance = InstanceStratholme::default();
        instance.set_data(TYPE_POSTMASTER, ENCOUNTER_IN_PROGRESS);
        instance.set_data(TYPE_POSTMASTER, ENCOUNTER_IN_PROGRESS);
        let mut map = ScriptHarness::new()
            .with_map_id(329, 1)
            .with_map_script(Box::new(instance))
            .with_spells([self_aura(SPELL_SUMMON_POSTMASTER, true)]);
        let opener = map.spawn_player();

        // Act
        StratholmePostbox.on_use(&mut map.event_ctx(opener, opener));

        // Assert
        assert!(
            map.aura_casters(opener, SPELL_SUMMON_POSTMASTER).is_empty(),
            "CastSpell(pPlayer) of an exclude-caster spell is refused BAD_TARGETS"
        );
    }
}
