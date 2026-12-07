//! Blackrock Depths creature scripts (the C++ `blackrock_depths/` tree).
//!
//! Ports five bosses:
//! - **High Interrogator Gerstahn** (`boss_high_interrogator_gerstahn`): a shadow priest with
//!   Shadow Word: Pain, Mana Burn (on a mana user), Psychic Scream, and Shadow Shield.
//! - **General Angerforge** (`boss_general_angerforge`): a warrior who self-buffs Flurry + Enrage
//!   on aggro, Sunders the tank, and at 30% health rings the alarm to summon a wave of Anvilrage
//!   reservists and medics.
//! - **Ambassador Flamelash** (`boss_ambassador_flamelash`): Fire Blast + Fireguard Destroyer adds
//!   on aggro, and a steady stream of Burning Spirits (one per dwarf rune) that drift to him and
//!   empower him on contact ([`BurningSpiritAi`]).
//! - **Emperor Dagran Thaurissan** (`boss_emperor_dagran_thaurissan`): Hand of Thaurissan + Avatar
//!   of Flame, calls for help on the pull, and frees Princess Moira on death.
//! - **Princess Moira Bronzebeard** (`boss_moira_bronzebeard`): a shadow priest who heals the
//!   Emperor and casts Mind Blast / Shadow Word: Pain / Smite. On a repeat run (every player
//!   present has rewarded the princess quest) she is replaced by the High Priestess of Thaurissan;
//!   after the Emperor dies, she returns home and opens the escape portal.
//!
//! Plus **Doomrel** ([`DoomrelAi`]) — the Tomb of the Seven challenge gossip — **Plugger Spazzring**
//! ([`PluggerAi`]) — the Grim Guzzler barkeep (warlock combat + the ale-theft / pickpocket aggro via
//! [`BarAleMug`]) — and the **instance** ([`InstanceBlackrockDepths`], map 230): the 13 encounter
//! slots, the door-on-completion surface (Vault / Lyceum / Iron Hall / Tomb-exit), Flamelash's
//! dwarf-rune toggle, the **Tomb of the Seven dwarf gauntlet** (Doomrel's challenge seals the combat
//! door and wakes the seven dwarves one per round, reopening on a wipe), the **Grim Guzzler riot**
//! (Plugger's death turns the bar patrons hostile + sends **Phalanx** [[`PhalanxAi`]] marching to bar
//! the door), and the **Relic Vault** (the constructs sit inert until all twelve coffer doors are
//! opened — [`RelicCofferDoor`] — which wakes them and summons Watcher Doomgrip; clearing the vault
//! opens the Secret Door), and the **Ring of Law arena** ([`GrimstoneAi`]) — the trigger summons High
//! Justice Grimstone, who walks the ring narrating two trash waves then a random ring boss, marking
//! the event done (or failing it on a wipe). Tripping the Banner-of-Provocation summon
//! ([`SummonThelrinDnd`]) instead arms the gladiator variant — Grimstone's finale looses Warlord
//! Theldren and four rolled gladiators, crediting the challenge quest as they fall. The **Jail Break**
//! ([`WindsorAi`] + the freed prisoners [`DughalAi`] / [`TobiasAi`]) escorts Marshal Windsor out of
//! the Detention Block, pausing at each cell until a jailer's death (or a prisoner's gossip) resumes
//! him, re-equipping at the supply room; a freed prisoner drops his gossip flag (one free per run)
//! and runs his exit path out of the jail, despawning at its end. And Plugger's death sends **Phalanx** ([`PhalanxAi`]) to bar
//! the Grim Guzzler door, whose post-arrival timer calls in the bar patrol (a Fireguard + two
//! Anvilrage Officers that march in and challenge the party).
//!
//! The cross-references between the Emperor and the Princess (heal target, free-on-death) are
//! resolved by a by-entry `nearest_creature` scan rather than the instance's creature store.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_depths/`
//! [`boss_high_interrogator_gerstahn`], [`boss_general_angerforge`], [`boss_ambassador_flamelash`],
//! [`boss_emperor_dagran_thaurissan`], [`boss_moira_bronzebeard`].

use rand::Rng;
use rand::seq::IndexedRandom;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerPlayer, AreaTriggerScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL,
    ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, GoUseScript, GossipRowId,
    MapEffect, MapScript, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_NONE, TEMPFACTION_RESTORE_REACH_HOME,
    TEMPFACTION_RESTORE_RESPAWN, TempSpawn,
};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// upstream: the `SPELL_*` of `boss_high_interrogator_gerstahn`.
const SPELL_SHADOW_WORD_PAIN: u32 = 14_032;
const SPELL_MANA_BURN: u32 = 14_033;
const SPELL_PSYCHIC_SCREAM: u32 = 13_704;
const SPELL_SHADOW_SHIELD: u32 = 12_040;

/// upstream: `boss_high_interrogator_gerstahnAI`.
// Every field is a `_ms` ability timer; the uniform suffix is the clearest naming here.
#[expect(clippy::struct_field_names)]
pub struct GerstahnAi {
    shadow_word_pain_ms: u32,
    mana_burn_ms: u32,
    psychic_scream_ms: u32,
    shadow_shield_ms: u32,
}

impl Default for GerstahnAi {
    fn default() -> Self {
        GerstahnAi {
            shadow_word_pain_ms: 4_000,
            mana_burn_ms: 14_000,
            psychic_scream_ms: 32_000,
            shadow_shield_ms: 8_000,
        }
    }
}

impl CreatureScript for GerstahnAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = GerstahnAi::default();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Shadow Word: Pain on a random foe.
        if self.shadow_word_pain_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SHADOW_WORD_PAIN)
            {
                self.shadow_word_pain_ms = 7_000;
            }
        } else {
            self.shadow_word_pain_ms -= diff;
        }
        // Mana Burn on a random mana user.
        if self.mana_burn_ms <= diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_MANA_BURN)
            {
                self.mana_burn_ms = 10_000;
            }
        } else {
            self.mana_burn_ms -= diff;
        }
        // Psychic Scream (fears nearby foes).
        if self.psychic_scream_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_PSYCHIC_SCREAM) {
                self.psychic_scream_ms = 30_000;
            }
        } else {
            self.psychic_scream_ms -= diff;
        }
        // Shadow Shield (self buff).
        if self.shadow_shield_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SHADOW_SHIELD) {
                self.shadow_shield_ms = 25_000;
            }
        } else {
            self.shadow_shield_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` / `NPC_*` / texts of `boss_general_angerforge`.
const EMOTE_ALARM: i32 = -1_230_035;
const SPELL_FLURRY: u32 = 15_088;
const SPELL_ENRAGE: u32 = 15_097;
const SPELL_SUNDER_ARMOR: u32 = 15_572;
const NPC_ANVILRAGE_MEDIC: u32 = 8_894;
const NPC_ANVILRAGE_RESERVIST: u32 = 8_901;
/// How many of each add the alarm summons. upstream: `NPC_NORMAL_AMOUNT` / `NPC_ELITE_AMOUNT`.
const RESERVIST_COUNT: u8 = 8;
const MEDIC_COUNT: u8 = 2;
/// Where the alarm wave spawns (x, y, z, o). upstream: `aAlarmPoint`.
const ALARM_POINT: (f32, f32, f32, f32) = (717.343, 22.116, -45.4321, std::f32::consts::PI);
/// The alarm adds despawn out of combat / on death after 30s. upstream: the `30 * IN_MILLISECONDS`.
const ALARM_ADD_DESPAWN_MS: u32 = 30_000;
/// The alarm only re-rings every three minutes. upstream: the `3 * MINUTE * IN_MILLISECONDS`.
const ALARM_REARM_MS: u32 = 3 * 60 * 1_000;
/// The alarm rings below this health fraction (`health_pct` is 0.0–1.0). upstream: the
/// `GetHealthPercent() < 30.0f`.
const ALARM_HEALTH_PCT: f32 = 0.30;

/// upstream: `boss_general_angerforgeAI`.
pub struct AngerforgeAi {
    sunder_armor_ms: u32,
    /// Countdown to the next alarm wave; only ticks below 30% health. upstream: `m_uiAlarmTimer`.
    alarm_ms: u32,
}

impl Default for AngerforgeAi {
    fn default() -> Self {
        AngerforgeAi {
            sunder_armor_ms: urand(5_000, 10_000),
            alarm_ms: 0,
        }
    }
}

impl CreatureScript for AngerforgeAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = AngerforgeAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // Self-buff Flurry + Enrage at the pull. upstream: the two `CAST_TRIGGERED` aggro casts.
        // upstream: `DoCastSpellIfCan(m_creature, …, CAST_AURA_NOT_PRESENT | CAST_TRIGGERED)`.
        let flags = cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT;
        let me = ctx.me();
        ctx.cast_with_flags(Some(me), SPELL_FLURRY, flags);
        ctx.cast_with_flags(Some(me), SPELL_ENRAGE, flags);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Sunder Armor on the current tank.
        if self.sunder_armor_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SUNDER_ARMOR)
            {
                self.sunder_armor_ms = urand(5_000, 15_000);
            }
        } else {
            self.sunder_armor_ms -= diff;
        }
        // Below 30% health, ring the alarm: a one-shot wave of reservists + medics, re-armed every
        // three minutes.
        if ctx.health_pct() < ALARM_HEALTH_PCT {
            if self.alarm_ms <= diff {
                ctx.script_text(EMOTE_ALARM, None);
                let victim = ctx.victim();
                for _ in 0..RESERVIST_COUNT {
                    ctx.summon_at(
                        NPC_ANVILRAGE_RESERVIST,
                        ALARM_POINT,
                        TempSpawn::timed_ooc_or_dead(ALARM_ADD_DESPAWN_MS),
                        victim,
                        None,
                    );
                }
                for _ in 0..MEDIC_COUNT {
                    ctx.summon_at(
                        NPC_ANVILRAGE_MEDIC,
                        ALARM_POINT,
                        TempSpawn::timed_ooc_or_dead(ALARM_ADD_DESPAWN_MS),
                        victim,
                        None,
                    );
                }
                self.alarm_ms = ALARM_REARM_MS;
            } else {
                self.alarm_ms -= diff;
            }
        }
    }
}

/// upstream: the `SPELL_*` / `NPC_*` / rune GOs of `boss_ambassador_flamelash`.
const SPELL_FIREBLAST: u32 = 15_573;
const SPELL_BURNING_SPIRIT: u32 = 13_489;
const NPC_BURNING_SPIRIT: u32 = 9_178;
const NPC_FLAMELASH: u32 = 9_156;
const NPC_FIREGUARD_DESTROYER: u32 = 8_911;
/// Flamelash's encounter slot in the (not-yet-ported) BRD instance. upstream: `TYPE_FLAMELASH`.
const TYPE_FLAMELASH: u32 = 8;
/// The seven Dwarf Rune game objects a Burning Spirit can rise from. upstream: `GO_DWARFRUNE_A01`
/// through `GO_DWARFRUNE_G01` (`MAX_DWARF_RUNES`).
const DWARF_RUNES: [u32; 7] = [
    170_578, 170_579, 170_580, 170_581, 170_582, 170_583, 170_584,
];
/// How far Flamelash looks for a rune to raise a spirit from (whole boss room). The runes ring the
/// chamber; the cell broad-phase makes this cheap.
const RUNE_SCAN_RANGE: f32 = 200.0;
/// A summoned spirit lives at most a minute. upstream: the `60000` despawn.
const SPIRIT_DESPAWN_MS: u32 = 60_000;
/// The Fireguard Destroyer adds despawn after five minutes. upstream: the `300000`.
const FIREGUARD_DESPAWN_MS: u32 = 300_000;
/// The four spots Flamelash drops his Fireguard Destroyers on aggro. upstream: the four
/// `SummonCreature` calls.
const FIREGUARD_SPAWNS: [(f32, f32, f32, f32); 4] = [
    (919.21, -231.029, -50.1755, 5.654_87),
    (913.883, -236.914, -49.8527, 6.038_84),
    (924.225, -256.302, -49.8526, 1.169_37),
    (932.524, -252.475, -49.8526, 1.710_42),
];

/// upstream: `boss_ambassador_flamelashAI`.
pub struct FlamelashAi {
    /// One independent summon timer per dwarf rune. upstream: `m_uiSpiritTimer[MAX_DWARF_RUNES]`.
    spirit_ms: [u32; DWARF_RUNES.len()],
}

impl Default for FlamelashAi {
    fn default() -> Self {
        FlamelashAi {
            spirit_ms: std::array::from_fn(|_| urand(0, 1_000)),
        }
    }
}

impl CreatureScript for FlamelashAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = FlamelashAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        let me = ctx.me();
        ctx.cast(me, SPELL_FIREBLAST);
        ctx.map_set_data(TYPE_FLAMELASH, ENCOUNTER_IN_PROGRESS);
        // Drop the four Fireguard Destroyers at their posts (they aggro on their own).
        for &spawn in &FIREGUARD_SPAWNS {
            ctx.summon_at(
                NPC_FIREGUARD_DESTROYER,
                spawn,
                TempSpawn::timed_ooc_or_dead(FIREGUARD_DESPAWN_MS),
                None,
                None,
            );
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_FLAMELASH, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe toggles all seven runes back to their ready state. upstream:
        // classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_depths/
        // boss_ambassador_flamelash.cpp `boss_ambassador_flamelashAI::JustReachedHome`.
        ctx.map_set_data(TYPE_FLAMELASH, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Each rune independently raises a Burning Spirit on its own timer.
        for (timer, &rune) in self.spirit_ms.iter_mut().zip(DWARF_RUNES.iter()) {
            if *timer <= diff {
                if let Some((x, y, z)) = ctx.nearest_gameobject(rune, RUNE_SCAN_RANGE) {
                    ctx.summon_at(
                        NPC_BURNING_SPIRIT,
                        (x, y, z, 0.0),
                        TempSpawn::timed_ooc_or_dead(SPIRIT_DESPAWN_MS),
                        None,
                        None,
                    );
                }
                *timer = urand(15_000, 30_000);
            } else {
                *timer -= diff;
            }
        }
    }
}

/// The empower range — a Burning Spirit fuels Flamelash once it reaches him. upstream:
/// `2 * CONTACT_DISTANCE`, loosened a little so the per-tick chase reliably lands.
const SPIRIT_CONTACT_RANGE: f32 = 3.0;

/// upstream: `npc_spirit`-style add raised by [`FlamelashAi`] — `boss_ambassador_flamelash`'s
/// `NPC_BURNING_SPIRIT` handling (`JustSummoned` `MoveFollow` + the boss's `MoveInLineOfSight`
/// empower), re-expressed as the spirit's own per-tick chase-and-empower.
#[derive(Default)]
pub struct BurningSpiritAi {
    /// Whether the spirit has already fed Flamelash (it then just lingers until it despawns).
    /// upstream: erasure from `m_sSpiritsGuidsSet`.
    empowered: bool,
}

impl CreatureScript for BurningSpiritAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = BurningSpiritAi::default();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if self.empowered {
            return;
        }
        let Some(flamelash) = ctx.nearest_creature(NPC_FLAMELASH, RUNE_SCAN_RANGE) else {
            return;
        };
        if ctx.within_dist(flamelash, SPIRIT_CONTACT_RANGE) {
            // Reached Flamelash: pour the spirit's fire into him. upstream: the `CastSpell` in
            // `MoveInLineOfSight`.
            ctx.cast_triggered(flamelash, SPELL_BURNING_SPIRIT);
            self.empowered = true;
        } else if let Some((x, y, z, _)) = ctx.unit_position(flamelash) {
            ctx.move_to(x, y, z);
        }
    }
}

/// upstream: the texts / `SPELL_*` / `NPC_*` of `boss_emperor_dagran_thaurissan`.
const YELL_DAGRAN_AGGRO_1: i32 = -1_230_001;
const YELL_DAGRAN_AGGRO_2: i32 = -1_230_064;
const YELL_DAGRAN_AGGRO_3: i32 = -1_230_065;
const YELL_DAGRAN_SLAY: i32 = -1_230_002;
const SPELL_HAND_OF_THAURISSAN: u32 = 17_492;
const SPELL_AVATAR_OF_FLAME: u32 = 15_636;
/// Princess Moira — freed (turned neutral) when the Emperor dies. upstream: `NPC_PRINCESS`.
const NPC_PRINCESS: u32 = 8_929;
/// The High Priestess of Thaurissan, who stands in Moira's place once every player present has
/// finished the princess quest. upstream: `NPC_PRIESTESS`.
const NPC_PRIESTESS: u32 = 10_076;
/// The faction-specific princess quests the replacement is gated on. upstream:
/// `QUEST_ROYAL_RESCUE` (Horde) / `QUEST_FATE_KINGDOM` (Alliance).
const QUEST_ROYAL_RESCUE: u32 = 4_003;
const QUEST_FATE_KINGDOM: u32 = 4_362;
/// The Emperor (Moira heals him). upstream: `NPC_EMPEROR`.
const NPC_EMPEROR: u32 = 9_019;
/// The friendly faction Moira adopts once freed. upstream: `FACTION_NEUTRAL`.
const FACTION_NEUTRAL: u32 = 734;
/// Dagran's call-for-help radius (the whole room). upstream: `CallForHelp(VISIBLE_RANGE)`.
const VISIBLE_RANGE: f32 = 166.0;
/// How far the Emperor/Princess look for each other (same throne room). upstream:
/// `GetSingleCreatureFromStorage`, here a by-entry scan.
const THRONE_SCAN_RANGE: f32 = 200.0;

/// upstream: `boss_emperor_dagran_thaurissanAI`.
pub struct DagranAi {
    hand_of_thaurissan_ms: u32,
    avatar_of_flame_ms: u32,
}

impl Default for DagranAi {
    fn default() -> Self {
        DagranAi {
            hand_of_thaurissan_ms: 4_000,
            avatar_of_flame_ms: 25_000,
        }
    }
}

impl CreatureScript for DagranAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = DagranAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        let yell = match urand(0, 2) {
            0 => YELL_DAGRAN_AGGRO_1,
            1 => YELL_DAGRAN_AGGRO_2,
            _ => YELL_DAGRAN_AGGRO_3,
        };
        ctx.script_text(yell, None);
        ctx.call_for_help(VISIBLE_RANGE);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(YELL_DAGRAN_SLAY, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Killing the Emperor frees Princess Moira: she turns neutral and leaves the fight.
        // upstream: `boss_emperor_dagran_thaurissanAI::JustDied`'s
        // `SetFactionTemporary(NEUTRAL)` + `EnterEvadeMode`.
        if let Some(princess) = ctx.nearest_creature(NPC_PRINCESS, THRONE_SCAN_RANGE)
            && ctx.unit_alive(princess)
        {
            ctx.set_creature_faction_temporary(princess, FACTION_NEUTRAL, TEMPFACTION_NONE);
            ctx.evade_creature_home(princess);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Hand of Thaurissan on a random foe.
        if self.hand_of_thaurissan_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_HAND_OF_THAURISSAN)
            {
                self.hand_of_thaurissan_ms = urand(5_000, 10_000);
            }
        } else {
            self.hand_of_thaurissan_ms -= diff;
        }
        // Avatar of Flame on the tank.
        if self.avatar_of_flame_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_AVATAR_OF_FLAME)
            {
                self.avatar_of_flame_ms = 18_000;
            }
        } else {
            self.avatar_of_flame_ms -= diff;
        }
    }
}

/// upstream: the `SPELL_*` of `boss_moira_bronzebeard`.
const SPELL_HEAL: u32 = 15_586;
const SPELL_MIND_BLAST: u32 = 15_587;
const SPELL_MOIRA_SHADOW_WORD_PAIN: u32 = 15_654;
const SPELL_SMITE: u32 = 10_934;
/// The portal Moira opens after returning home from the freed-princess evade. upstream:
/// `boss_emperor_dagran_thaurissan.cpp` `SPELL_OPEN_PORTAL`.
const SPELL_OPEN_PORTAL: u32 = 13_912;

/// How near a player must come before Moira's once-only replacement check runs — the port's stand-in
/// for upstream's grid load (her cell only loads, firing `OnCreatureCreate`, when players approach
/// the Imperial Seat; all spawns load with the map here). upstream: the grid-activation distance
/// implicit in `OnCreatureCreate`.
const PRINCESS_CHECK_RANGE: f32 = 100.0;
/// A radius covering the whole of BRD, to read the full instance roster (`Map::GetPlayers` has no
/// radius; the map's spawns span a few hundred yards).
const WHOLE_MAP_RANGE: f32 = 10_000.0;

/// The quest whose turn-in a player of `team` (0 = Alliance, 1 = Horde) must have rewarded for the
/// princess to be replaced. upstream: `CanReplacePrincess`'s `GetTeam() == ALLIANCE ?
/// QUEST_FATE_KINGDOM : QUEST_ROYAL_RESCUE` split.
fn princess_quest_for_team(team: u8) -> u32 {
    if team == 0 {
        QUEST_FATE_KINGDOM
    } else {
        QUEST_ROYAL_RESCUE
    }
}

/// Whether the princess is replaced by the High Priestess: false for an empty roster, true only
/// when every player present has turned their faction's quest in. upstream:
/// `instance_blackrock_depths::CanReplacePrincess`.
fn can_replace_princess(rewarded: &[bool]) -> bool {
    !rewarded.is_empty() && rewarded.iter().all(|&done| done)
}

/// upstream: `boss_moira_bronzebeardAI` — Moira (Princess) fights as a shadow priest and keeps the
/// Emperor topped up. On a repeat run — every player present has already rewarded the princess
/// quest — she is swapped for the High Priestess of Thaurissan the moment a player nears the throne
/// room (upstream's `OnCreatureCreate` fires on grid load, i.e. on approach; the swap keeps this AI,
/// like `UpdateEntry` keeps upstream's). After Dagran frees her and sends her home, she opens his
/// escape portal on the true home-arrival hook. She is a pure caster: no melee swing, and her chase
/// holds [`MOIRA_ATTACK_DISTANCE`] from her target.
pub struct MoiraAi {
    heal_ms: u32,
    mind_blast_ms: u32,
    shadow_word_pain_ms: u32,
    smite_ms: u32,
    /// Whether the once-only priestess-replacement check has run (upstream evaluates exactly once,
    /// at `OnCreatureCreate`; not cleared by an evade reset).
    replace_checked: bool,
}

impl Default for MoiraAi {
    fn default() -> Self {
        MoiraAi {
            heal_ms: 12_000,
            mind_blast_ms: 16_000,
            shadow_word_pain_ms: 2_000,
            smite_ms: 8_000,
            replace_checked: false,
        }
    }
}

/// How far from her target Moira's chase holds. upstream: `m_attackDistance = 25.0f`.
const MOIRA_ATTACK_DISTANCE: f32 = 25.0;

impl CreatureScript for MoiraAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The replacement check survives combat resets (upstream runs it once, at create).
        *self = MoiraAi {
            replace_checked: self.replace_checked,
            ..MoiraAi::default()
        };
        // She casts from range and never swings. upstream: `Reset` — `m_attackDistance = 25.0f;
        // m_meleeEnabled = false;` (her `UpdateAI` has no `DoMeleeAttackIfReady`).
        ctx.set_attack_distance(MOIRA_ATTACK_DISTANCE);
        ctx.set_melee_enabled(false);
    }

    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Only the post-Dagran evade opens the portal; an ordinary wipe while he lives does not.
        // upstream: classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_depths/
        // boss_emperor_dagran_thaurissan.cpp `boss_moira_bronzebeardAI::JustReachedHome`.
        if ctx
            .nearest_dead_creature(NPC_EMPEROR, THRONE_SCAN_RANGE)
            .is_some()
        {
            ctx.cast(ctx.me(), SPELL_OPEN_PORTAL);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // On a repeat run, the first player to near the throne room finds the High Priestess of
        // Thaurissan in the princess's place. upstream: `OnCreatureCreate`'s `NPC_PRINCESS` arm →
        // `CanReplacePrincess()` → `UpdateEntry(NPC_PRIESTESS)`.
        if !self.replace_checked && ctx.players_within(PRINCESS_CHECK_RANGE) > 0 {
            self.replace_checked = true;
            let rewarded: Vec<bool> = ctx
                .players_within_guids(WHOLE_MAP_RANGE)
                .iter()
                .map(|&player| {
                    ctx.quest_rewarded(player, princess_quest_for_team(ctx.player_team(player)))
                })
                .collect();
            if can_replace_princess(&rewarded) {
                ctx.morph(NPC_PRIESTESS);
            }
        }
        if ctx.victim().is_none() {
            return;
        }
        // Mind Blast on the tank.
        if self.mind_blast_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MIND_BLAST)
            {
                self.mind_blast_ms = 14_000;
            }
        } else {
            self.mind_blast_ms -= diff;
        }
        // Shadow Word: Pain on the tank.
        if self.shadow_word_pain_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MOIRA_SHADOW_WORD_PAIN)
            {
                self.shadow_word_pain_ms = 18_000;
            }
        } else {
            self.shadow_word_pain_ms -= diff;
        }
        // Smite on the tank.
        if self.smite_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SMITE)
            {
                self.smite_ms = 10_000;
            }
        } else {
            self.smite_ms -= diff;
        }
        // Heal the Emperor while he lives and is below full health.
        if self.heal_ms <= diff {
            if let Some(emperor) = ctx.nearest_creature(NPC_EMPEROR, THRONE_SCAN_RANGE)
                && ctx.unit_alive(emperor)
                && ctx.creature_health_pct(emperor) < 1.0
                && ctx.cast(emperor, SPELL_HEAL)
            {
                self.heal_ms = 10_000;
            }
        } else {
            self.heal_ms -= diff;
        }
    }
}

// ── npc_grimstone (the Ring of Law arena event) ──────────────────────────────────────────────────
// upstream: blackrock_depths.cpp `npc_grimstone` + `AreaTrigger_at_ring_of_law`. High Justice
// Grimstone runs the Ring of Law: summoned when a player trips the arena trigger, he walks his
// `script_waypoint` escort path narrating the event, and between waypoints opens the gates to loose
// two trash waves then a random ring boss. Clearing a wave (every combatant dead) advances him;
// reaching the last waypoint marks the event `DONE` and respawns the spoils chest. A wipe (an arena
// creature evading) fails it from the instance, and Grimstone reopens the gates and despawns. If a
// Banner of Provocation armed the arena (the slot is `SPECIAL`), the finale instead looses Warlord
// Theldren and his rolled gladiator band ([`RingPhase::Gladiators`]), crediting the challenge quest.

/// High Justice Grimstone, the arena master of ceremonies. upstream: `NPC_GRIMSTONE`.
const NPC_GRIMSTONE: u32 = 10_096;
/// The two trash waves' templates (one rolled per run) and the count summoned per wave. upstream:
/// `aRingMob`.
const RING_MOBS: [u32; 6] = [8925, 8926, 8927, 8928, 8933, 8932];
const RING_MOB_COUNTS: [u32; 6] = [4, 2, 5, 3, 3, 7];
/// The six possible ring bosses (one rolled for the finale). upstream: `aRingBoss`.
const RING_BOSSES: [u32; 6] = [9027, 9028, 9029, 9030, 9031, 9032];
/// Every arena combatant — a wipe is any of these evading mid-event. upstream: `aArenaNPCs`.
const ARENA_NPCS: [u32; 21] = [
    16_049, 16_050, 16_051, 16_052, 16_053, 16_054, 16_055, 16_058,
    16_059, // gladiators + Theldren
    8925, 8926, 8927, 8928, 8933, 8932, // ring mobs
    9027, 9028, 9029, 9030, 9031, 9032, // ring bosses
];

/// The Ring of Law area trigger (BRD, map 230). upstream: `at_ring_of_law` (`areatrigger` 1526).
const AT_RING_OF_LAW: u32 = 1526;
/// The arena gates Grimstone swings. upstream: `GO_ARENA_1`/`_2`/`_3`/`_4`.
const GO_ARENA_1: u32 = 161_525; // east (the trash gate)
const GO_ARENA_2: u32 = 161_522; // north (the boss gate)
const GO_ARENA_3: u32 = 161_524; // inner
const GO_ARENA_4: u32 = 161_523; // entrance
/// The reward chest, respawned on completion. upstream: `GO_ARENA_SPOILS`.
const GO_ARENA_SPOILS: u32 = 181_074;
/// Reach for finding an arena gate to swing. cmangos addresses the four arena gates by guid from
/// `m_goEntryGuidStore` with no distance cap (`DoUseDoorOrButton`); the port resolves them by a
/// proximity scan from Grimstone, so the reach must clear the farthest gate — the entrance
/// `GO_ARENA_4` (~70.1 yd) and inner `GO_ARENA_3` (~70.2 yd) sit beyond a tighter radius, which
/// left the entrance never sealing when the event started (#63). 100 yd comfortably covers all four.
/// upstream: implicit in `DoUseDoorOrButton` (which addresses gates by guid).
const ARENA_DOOR_REACH: f32 = 100.0;

/// Grimstone's summon spot and the two combatant spawn points. upstream: `aSpawnPositions`.
const GRIMSTONE_SPAWN: Position = Position {
    map: 230,
    zone: 0,
    x: 625.559,
    y: -205.618,
    z: -52.735,
    orientation: 2.609,
};
const RING_SPAWN_EAST: (f32, f32, f32, f32) = (608.960, -235.322, -53.907, 1.857);
const RING_SPAWN_NORTH: (f32, f32, f32, f32) = (644.300, -175.989, -53.739, 3.418);
/// The ring centre a freshly summoned combatant walks to so it engages the raid rather than idling
/// at the release gate. upstream: `JustSummoned`'s `MovePoint` to the arena centre — cmangos fills it
/// from areatrigger 1526 (`SetArenaCenterCoords`), vmangos hardcodes the geometric ring centre
/// (596.285, -188.699, -54.132), ~the Arena Spoils chest. The port has no per-run areatrigger store,
/// so it uses that true centre directly (Grimstone's spawn sits ~35 yd off-centre by the gates).
const ARENA_CENTER: (f32, f32, f32) = (596.285, -188.699, -54.132);

/// Grimstone's announce lines. upstream: `SAY_START_1` … `SAY_OPEN_NORTH_GATE`.
const SAY_START_1: i32 = -1_230_004;
const SAY_START_2: i32 = -1_230_005;
const SAY_OPEN_EAST_GATE: i32 = -1_230_006;
const SAY_SUMMON_BOSS_1: i32 = -1_230_007;
const SAY_SUMMON_BOSS_2: i32 = -1_230_008;
const SAY_OPEN_NORTH_GATE: i32 = -1_230_009;

/// The settle-in delay before the event opens. upstream: `Reset`'s `m_uiEventTimer = 1000`.
const GRIMSTONE_START_MS: u32 = 1_000;
/// The pause Grimstone holds at a narration waypoint. upstream: the `WaypointReached` 5 s timers.
const GRIMSTONE_PAUSE_MS: u32 = 5_000;
/// Fallback before the first wave is force-advanced if the raid stalls. upstream: the case-5 16 s.
const GRIMSTONE_WAVE_FALLBACK_MS: u32 = 16_000;
/// The gap after a wave dies before the next step. upstream: `SummonedCreatureJustDied`'s 5 s.
const GRIMSTONE_WAVE_GAP_MS: u32 = 5_000;

/// Warlord Theldren, the gladiator-variant champion. upstream: `NPC_THELDREN`.
const NPC_THELDREN: u32 = 16_059;
/// The eight possible gladiators; four are rolled to flank Theldren. upstream: `aGladiator`.
const GLADIATORS: [u32; 8] = [
    16_049, 16_050, 16_051, 16_052, 16_053, 16_054, 16_055, 16_058,
];
/// How many gladiators flank Theldren. upstream: `MAX_THELDREN_ADDS`.
const MAX_THELDREN_ADDS: usize = 4;
/// The Banner-of-Provocation challenge quest and its kill-credit token. upstream: `QUEST_THE_CHALLENGE`
/// / `NPC_THELDREN_QUEST_CREDIT`.
const QUEST_THE_CHALLENGE: u32 = 9015;
const NPC_THELDREN_QUEST_CREDIT: u32 = 16_166;
/// The transient slot value a banner sets before the event starts; the trigger promotes it to
/// `SPECIAL`. upstream: `DATA_BANNER_BEFORE_EVENT`. (The banner's summon spell 27517 is bound by id in
/// `lib.rs` to [`SummonThelrinDnd`].)
const DATA_BANNER_BEFORE_EVENT: u32 = 5;
/// Reach for crediting the challenge quest to the arena party. upstream: `GetMap()->GetPlayers()`.
const CHALLENGE_CREDIT_RANGE: f32 = 200.0;

/// Which finale the arena runs. upstream: `RingOfLawPhases`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RingPhase {
    /// Trash waves still running. upstream: `PHASE_MOBS`.
    Mobs,
    /// A single random ring boss. upstream: `PHASE_BOSS`.
    Boss,
    /// Theldren + his rolled gladiators (the banner variant). upstream: `PHASE_GLADIATORS`.
    Gladiators,
}

/// High Justice Grimstone, the Ring of Law master of ceremonies. upstream: `npc_grimstoneAI`.
pub struct GrimstoneAi {
    /// The event step (0..=12), advanced as each timer fires. upstream: `m_uiEventPhase`.
    event_phase: u8,
    /// Time until the next step; 0 halts the machine (waiting on a wave to die). upstream:
    /// `m_uiEventTimer`.
    event_timer_ms: u32,
    /// Which trash template/count this run uses (rolled once in `reset`). upstream: `m_uiMobSpawnId`.
    mob_spawn_id: usize,
    /// Living summoned combatants; a wave is clear at 0. upstream: `m_uiAliveSummonedMob`.
    alive_mobs: u32,
    /// Which finale was loosed (set at the boss step). upstream: `m_uiPhase`.
    ring_phase: RingPhase,
    /// The four gladiators rolled for the banner variant. upstream: `m_uiGladiatorId`.
    gladiators: [u32; MAX_THELDREN_ADDS],
}

impl Default for GrimstoneAi {
    fn default() -> Self {
        GrimstoneAi {
            event_phase: 0,
            event_timer_ms: GRIMSTONE_START_MS,
            mob_spawn_id: 0,
            alive_mobs: 0,
            ring_phase: RingPhase::Mobs,
            gladiators: [0; MAX_THELDREN_ADDS],
        }
    }
}

/// Rolls four of the eight gladiators, forcing the tail when too few remain to fill the slots.
/// upstream: the `npc_grimstoneAI` constructor's selection loop.
fn roll_gladiators() -> [u32; MAX_THELDREN_ADDS] {
    let mut chosen = [0_u32; MAX_THELDREN_ADDS];
    let mut count = 0_usize;
    for (i, &gladiator) in GLADIATORS.iter().enumerate() {
        if count >= MAX_THELDREN_ADDS {
            break;
        }
        // A coin flip, or forced once only just enough gladiators remain. upstream: the
        // `urand(0, 1) || i >= MAX_POSSIBLE - MAX + uiCount` guard.
        if urand(0, 1) == 1 || i >= GLADIATORS.len() - MAX_THELDREN_ADDS + count {
            if let Some(slot) = chosen.get_mut(count) {
                *slot = gladiator;
            }
            count += 1;
        }
    }
    chosen
}

impl GrimstoneAi {
    /// Swings the arena gate of `entry` (Grimstone reaches all four from his walk). upstream:
    /// `m_pInstance->DoUseDoorOrButton`.
    fn open_gate(ctx: &mut ScriptCtx<'_>, entry: u32) {
        if let Some(gate) = ctx.nearest_gameobject_guid(entry, ARENA_DOOR_REACH) {
            ctx.use_door(gate);
        }
    }

    /// Looses one trash wave at `spawn`, scattered. upstream: `SummonRingMob` (the count toward
    /// [`alive_mobs`](Self::alive_mobs) is taken on arrival in `on_summoned`).
    fn summon_wave(&self, ctx: &mut ScriptCtx<'_>, spawn: (f32, f32, f32, f32)) {
        let (Some(&entry), Some(&count)) = (
            RING_MOBS.get(self.mob_spawn_id),
            RING_MOB_COUNTS.get(self.mob_spawn_id),
        ) else {
            return;
        };
        for _ in 0..count {
            // A small scatter so the wave does not stack on one point. upstream: GetRandomPoint(…, 2).
            let jitter = || rand::rng().random_range(-2.0..2.0);
            ctx.summon_at(
                entry,
                (spawn.0 + jitter(), spawn.1 + jitter(), spawn.2, spawn.3),
                TempSpawn::dead(),
                None,
                None,
            );
        }
    }

    /// Counts a freshly arrived arena combatant into the live wave. upstream: the
    /// `++m_uiAliveSummonedMob` in `JustSummoned`.
    fn register_summon(&mut self) {
        self.alive_mobs += 1;
    }

    /// Records a wave death. When it clears the wave (`alive_mobs` reaches 0) it arms the wave-gap
    /// timer that un-halts the phase machine so the next tick advances the event, and reports the
    /// clear so the caller can credit the challenge quest in the gladiator finale. upstream: the
    /// `--m_uiAliveSummonedMob` / `== 0` → `m_uiEventTimer = 5000` in `SummonedCreatureJustDied`.
    fn note_summon_died(&mut self) -> bool {
        self.alive_mobs = self.alive_mobs.saturating_sub(1);
        if self.alive_mobs == 0 {
            self.event_timer_ms = GRIMSTONE_WAVE_GAP_MS;
            true
        } else {
            false
        }
    }

    /// Credits the arena party with the challenge quest once Theldren's band falls. upstream:
    /// `DoChallengeQuestCredit` (every map player with the quest incomplete).
    fn do_challenge_credit(ctx: &mut ScriptCtx<'_>) {
        for player in ctx.players_within_guids(CHALLENGE_CREDIT_RANGE) {
            if ctx.quest_incomplete(player, QUEST_THE_CHALLENGE) {
                ctx.kill_credit(player, NPC_THELDREN_QUEST_CREDIT);
            }
        }
    }

    /// Runs the current event step, mirroring upstream's `m_uiEventPhase` switch. The teleport/flash
    /// casts are cosmetic visuals (omitted); the empty case 6 is preserved so the wave-death gap
    /// re-fires into the second wave. upstream: the `UpdateEscortAI` phase machine.
    // The phases mirror upstream's distinct numbered cases, so some share a body (the two
    // teleport-out delays, the empty case 6) without being mergeable in intent.
    #[expect(clippy::match_same_arms)]
    fn run_phase(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.event_phase {
            0 => {
                // Greet the crowd, open the entrance, and start the walk to the middle.
                ctx.script_text(SAY_START_2, None);
                Self::open_gate(ctx, GO_ARENA_4);
                ctx.start_escort_path(None, 0, 0);
                ctx.set_escort_paused(false);
                self.event_timer_ms = 0;
            }
            1 => {
                // Resume from the middle toward the east wall.
                ctx.set_escort_paused(false);
                self.event_timer_ms = 0;
            }
            2 => self.event_timer_ms = 2_000,
            3 => {
                // Open the east gate (the trash gate).
                Self::open_gate(ctx, GO_ARENA_1);
                self.event_timer_ms = 3_000;
            }
            4 => self.event_timer_ms = 2_500, // upstream: the teleport-out cast time (visual omitted)
            5 => {
                // Hidden, resume along the wall, and loose the first trash wave.
                ctx.set_invisible(true);
                ctx.set_escort_paused(false);
                self.summon_wave(ctx, RING_SPAWN_EAST);
                self.event_timer_ms = GRIMSTONE_WAVE_FALLBACK_MS;
            }
            6 => {} // upstream: the empty case 6 — the wave-death 5 s gap re-fires into case 7
            7 => {
                // The second trash wave.
                self.summon_wave(ctx, RING_SPAWN_EAST);
                self.event_timer_ms = 0;
            }
            8 => {
                // Trash cleared: reappear, reopen the east gate, and resume toward the middle.
                ctx.script_text(SAY_SUMMON_BOSS_2, None);
                ctx.set_invisible(false);
                Self::open_gate(ctx, GO_ARENA_1);
                ctx.set_escort_paused(false);
                self.event_timer_ms = 0;
            }
            9 => {
                // Open the north gate (the boss gate).
                Self::open_gate(ctx, GO_ARENA_2);
                self.event_timer_ms = GRIMSTONE_PAUSE_MS;
            }
            10 => self.event_timer_ms = 2_500, // teleport-out cast time (visual omitted)
            11 => {
                // Hidden, loose the finale: Theldren's band if a banner armed the arena (SPECIAL),
                // else a random ring boss. upstream: the `m_pInstance->GetData() == SPECIAL` branch.
                ctx.set_invisible(true);
                if ctx.map_get_data(TYPE_RING_OF_LAW) == ENCOUNTER_SPECIAL
                    && self.ring_phase == RingPhase::Mobs
                {
                    self.ring_phase = RingPhase::Gladiators;
                    ctx.summon_at(
                        NPC_THELDREN,
                        RING_SPAWN_NORTH,
                        TempSpawn::dead(),
                        None,
                        None,
                    );
                    for &gladiator in &self.gladiators {
                        ctx.summon_at(gladiator, RING_SPAWN_NORTH, TempSpawn::dead(), None, None);
                    }
                } else {
                    self.ring_phase = RingPhase::Boss;
                    let boss = RING_BOSSES.choose(&mut rand::rng()).copied().unwrap_or(0);
                    ctx.summon_at(boss, RING_SPAWN_NORTH, TempSpawn::dead(), None, None);
                }
                self.event_timer_ms = 0;
            }
            12 => {
                // Boss dead: throw the gates open and walk out.
                Self::open_gate(ctx, GO_ARENA_2);
                Self::open_gate(ctx, GO_ARENA_3);
                Self::open_gate(ctx, GO_ARENA_4);
                ctx.set_escort_paused(false);
                self.event_timer_ms = 0;
            }
            _ => {}
        }
    }
}

impl CreatureScript for GrimstoneAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = GrimstoneAi::default();
        self.mob_spawn_id = urand(0, 5) as usize;
        self.gladiators = roll_gladiators();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // A wipe (the instance set FAIL): reopen whatever gates were opened, despawn the combatants,
        // and despawn Grimstone. upstream: the `GetData(TYPE_RING_OF_LAW) == FAIL` arm.
        if ctx.map_get_data(TYPE_RING_OF_LAW) == ENCOUNTER_FAIL {
            // Gate is opened in the case that runs at phase N, after which `event_phase` is
            // incremented to N+1 — so "north gate opened" is `>= 10` (case 9) and "east gate
            // opened" is `>= 4` (case 3). upstream: blackrock_depths.cpp:385,390.
            if self.event_phase >= 10 {
                Self::open_gate(ctx, GO_ARENA_2);
                Self::open_gate(ctx, GO_ARENA_4);
            } else if self.event_phase >= 4 {
                Self::open_gate(ctx, GO_ARENA_1);
                Self::open_gate(ctx, GO_ARENA_4);
            }
            ctx.despawn_summons();
            ctx.despawn();
            return;
        }
        if self.event_timer_ms == 0 {
            return;
        }
        if self.event_timer_ms <= diff {
            // The phase sets its own next timer (an empty case 6 leaves it tiny so it re-fires next
            // tick into the second wave). upstream: the `++m_uiEventPhase` with no timer reset.
            self.run_phase(ctx);
            self.event_phase += 1;
        } else {
            self.event_timer_ms -= diff;
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // Each narration waypoint pauses the walk and hands control back to the phase timer. upstream:
        // `WaypointReached`.
        match point_id {
            1 => {
                ctx.script_text(SAY_START_1, None);
                ctx.set_escort_paused(true);
                self.event_timer_ms = GRIMSTONE_PAUSE_MS;
            }
            2 => {
                ctx.script_text(SAY_OPEN_EAST_GATE, None);
                ctx.set_escort_paused(true);
                self.event_timer_ms = GRIMSTONE_PAUSE_MS;
            }
            3 => ctx.set_escort_paused(true),
            4 => ctx.script_text(SAY_SUMMON_BOSS_1, None),
            5 => {
                ctx.script_text(SAY_OPEN_NORTH_GATE, None);
                ctx.set_escort_paused(true);
                self.event_timer_ms = GRIMSTONE_PAUSE_MS;
            }
            6 => ctx.map_set_data(TYPE_RING_OF_LAW, ENCOUNTER_DONE),
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // A combatant arrived in the arena: count it and walk it to the ring centre so it closes on
        // and engages the raid, rather than idling at the release gate until a player wanders into
        // aggro range. upstream: `JustSummoned` → `MovePoint(1, GetRandomPoint(arena-centre, 10))`.
        self.register_summon();
        ctx.move_summon_to(summon, ARENA_CENTER.0, ARENA_CENTER.1, ARENA_CENTER.2, 1);
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // Clearing a whole wave (every combatant dead) advances the event after a short pause; the
        // gladiator band's fall also credits the challenge quest. upstream: `SummonedCreatureJustDied`
        // → the 5 s `m_uiEventTimer` (+ `DoChallengeQuestCredit` in `PHASE_GLADIATORS`).
        if self.note_summon_died() && self.ring_phase == RingPhase::Gladiators {
            Self::do_challenge_credit(ctx);
        }
    }
}

/// The Banner of Provocation's summon (spell 27517). Its scripted effect arms the arena for the
/// gladiator variant: before the event it primes a banner-pending marker the trigger promotes to
/// `SPECIAL`; during a running event it switches the finale to Theldren directly. upstream:
/// `SummonThelrinDnd::OnEffectExecute` (`spell_summon_thelrin_dnd`).
pub struct SummonThelrinDnd;

impl world_core::scripts::SpellScript for SummonThelrinDnd {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let state = ctx.map_get_data(TYPE_RING_OF_LAW);
        if state == ENCOUNTER_DONE || state == ENCOUNTER_SPECIAL {
            return;
        }
        let primed = if state == ENCOUNTER_IN_PROGRESS {
            ENCOUNTER_SPECIAL
        } else {
            DATA_BANNER_BEFORE_EVENT
        };
        ctx.map_set_data(TYPE_RING_OF_LAW, primed);
    }
}

// ── Five Fat Finger Exploding Heart Technique (Lefty, Theldren's gladiator band) ─────────────────

/// The stack-count the watch aura must reach before it is armed. upstream:
/// `if (aura->GetStackAmount() < 5) return;` — and `vanilla.spell_template` 27673 caps at
/// `stackamount = 5`, which the 5 × 1 s ticks of 27672 (durationindex 28 = 5000 ms) fill exactly.
const EXPLODING_HEART_STACKS: u32 = 5;
/// How far the holder may stray from where the technique landed before the heart bursts: five
/// yards, held squared. Upstream compares `Position::GetDistance` against `5.f`, but that function
/// returns `dx*dx + dy*dy + dz*dz` ("WARNING: Returns squared distance for performance reasons",
/// `Object.h:298`), so its real leash is √5 ≈ 2.24 yd, not the five its own `// 5 steps 5 yards?`
/// comment intends. Fixed here: `UPSTREAM_BUGS.md` (The Exploding Heart leash is √5 yards, not 5).
const EXPLODING_HEART_DIST_SQ: f32 = 5.0 * 5.0;
/// The watch aura (`Five Fat Finger Exploding Heart Technique`) Lefty's 27672 stacks onto its
/// victim. Its own `effecttriggerspell1` is 0 — the script supplies the spell.
const SPELL_FIVE_FAT_FINGER: u32 = 27_673;
/// What the technique detonates into. upstream: `SPELL_EXPLODING_HEART`
/// (`vanilla.spell_template` 27676, effect 2, `effectbasepoints1 = 6649` → 6650 damage).
const SPELL_EXPLODING_HEART: u32 = 27_676;

/// Whether this periodic tick bursts the heart: five stacks up AND the holder has moved off the
/// spot the aura landed on. upstream: the shared guard of `FiveFatFingerExplodingHeartTechnique`'s
/// `OnPeriodicTrigger` / `OnPeriodicTickEnd`.
fn exploding_heart_bursts(stacks: u32, distance_sq: f32) -> bool {
    stacks >= EXPLODING_HEART_STACKS && distance_sq >= EXPLODING_HEART_DIST_SQ
}

/// Five Fat Finger Exploding Heart Technique (27673) — Lefty pins a victim in place: the aura
/// stacks to five over five seconds, and from then on any tick that finds the victim off its mark
/// detonates the heart (27676) and the watch ends.
///
/// Upstream splits the two halves across `OnPeriodicTrigger` (which substitutes 27676 for the
/// aura's absent trigger spell, so the engine casts it) and `OnPeriodicTickEnd` (which removes the
/// aura). Both run inside the same tick, in that order, behind the same guard — so they are folded
/// into the one hook here. The anchor is the holder's position when the aura landed, which the
/// engine records for every script-bound aura in place of the C++ per-aura `ScriptStorage`.
///
/// upstream: `FiveFatFingerExplodingHeartTechnique` (`blackrock_depths.cpp`).
pub struct FiveFatFingerExplodingHeartTechnique;

impl world_core::scripts::AuraScript for FiveFatFingerExplodingHeartTechnique {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let Some((ax, ay, az)) = ctx.aura_apply_position(SPELL_FIVE_FAT_FINGER) else {
            return;
        };
        let (x, y, z, _) = ctx.position();
        let distance_sq = (x - ax).mul_add(x - ax, (y - ay) * (y - ay)) + (z - az) * (z - az);
        if !exploding_heart_bursts(ctx.aura_stack_count(SPELL_FIVE_FAT_FINGER), distance_sq) {
            return;
        }
        // upstream: the periodic trigger rewritten to 27676 is cast at the aura's holder
        // (`Aura::CastTriggeredSpell` → `setUnitTarget(data.target)`).
        ctx.cast_triggered_at_self(SPELL_EXPLODING_HEART);
        ctx.remove_aura(SPELL_FIVE_FAT_FINGER);
    }
}

// ── npc_marshal_windsor (the BRD Jail Break escort) ──────────────────────────────────────────────
// upstream: blackrock_depths.cpp npc_marshal_windsor. Quest 4322: once freed, Windsor escorts the
// player out of the Detention Block, narrating past each cell. He pauses at a cell until a jailer's
// death (Ograbisi/Shill/Crest/Jaz) — or a freed prisoner ([`DughalAi`] / [`TobiasAi`], whose gossip
// signals SPECIAL) — resumes him. At the supply room he re-equips (UpdateEntry to Reginald Windsor +
// Windsor's Frenzy), and the last waypoint completes the quest. The cosmetic per-cell `SetFacingTo`
// turns are the sole omission.

/// The noble Windsor becomes once re-equipped (he is bound by scriptname `npc_marshal_windsor` —
/// entry 9023 — in `lib.rs`). upstream: `NPC_REGINALD_WINDSOR`.
const NPC_REGINALD_WINDSOR: u32 = 9682;
/// The Detention Block jailers whose death resumes the escort. upstream: `NPC_OGRABISI` / `NPC_SHILL`
/// / `NPC_CREST` / `NPC_JAZ`.
const NPC_OGRABISI: u32 = 9677;
const NPC_SHILL: u32 = 9678;
const NPC_CREST: u32 = 9680;
const NPC_JAZ: u32 = 9681;
/// The supply-room door and the equipment crate Windsor opens. upstream: `GO_JAIL_DOOR_SUPPLY` /
/// `GO_JAIL_SUPPLY_CRATE`.
const GO_JAIL_DOOR_SUPPLY: u32 = 170_561;
const GO_JAIL_SUPPLY_CRATE: u32 = 166_872;
/// Reach for finding the supply-room objects from Windsor's walk.
const JAIL_DOOR_REACH: f32 = 40.0;
/// Windsor's combat self-buff once re-equipped, the quest, and its instance slot. upstream:
/// `SPELL_WINDSORS_FRENZY` / `QUEST_JAIL_BREAK` / `TYPE_QUEST_JAIL_BREAK`.
const SPELL_WINDSORS_FRENZY: u32 = 15_167;
const QUEST_JAIL_BREAK: u32 = 4322;
/// The escort faction Windsor walks under. upstream: `FACTION_ESCORT_A_NEUTRAL_ACTIVE`.
const FACTION_ESCORT_A_NEUTRAL_ACTIVE: u32 = 231;
const TYPE_QUEST_JAIL_BREAK: u32 = 7;

/// Windsor's narration. upstream: `SAY_WINDSOR_*`.
const SAY_WINDSOR_AGGRO1: i32 = -1_230_011;
const SAY_WINDSOR_AGGRO2: i32 = -1_230_012;
const SAY_WINDSOR_AGGRO3: i32 = -1_230_013;
const SAY_WINDSOR_START: i32 = -1_230_014;
const SAY_WINDSOR_CELL_DUGHAL_1: i32 = -1_230_015;
const SAY_WINDSOR_CELL_DUGHAL_3: i32 = -1_230_016;
const SAY_WINDSOR_EQUIPMENT_1: i32 = -1_230_017;
const SAY_WINDSOR_EQUIPMENT_2: i32 = -1_230_018;
const SAY_WINDSOR_EQUIPMENT_3: i32 = -1_230_019;
const SAY_WINDSOR_EQUIPMENT_4: i32 = -1_230_020;
const SAY_WINDSOR_CELL_JAZ_1: i32 = -1_230_021;
const SAY_WINDSOR_CELL_JAZ_2: i32 = -1_230_022;
const SAY_WINDSOR_CELL_SHILL_1: i32 = -1_230_023;
const SAY_WINDSOR_CELL_SHILL_2: i32 = -1_230_024;
const SAY_WINDSOR_CELL_SHILL_3: i32 = -1_230_025;
const SAY_WINDSOR_CELL_CREST_1: i32 = -1_230_026;
const SAY_WINDSOR_CELL_CREST_2: i32 = -1_230_027;
const SAY_WINDSOR_CELL_TOBIAS_1: i32 = -1_230_028;
const SAY_WINDSOR_CELL_TOBIAS_2: i32 = -1_230_029;
const SAY_WINDSOR_FREE_1: i32 = -1_230_030;
const SAY_WINDSOR_FREE_2: i32 = -1_230_031;

/// Marshal Windsor, the Jail Break escort. upstream: `npc_marshal_windsorAI`.
#[derive(Default)]
pub struct WindsorAi {
    /// Which cell pause he is held at; the instance's SPECIAL signal resumes the matching step.
    /// upstream: `m_uiEventPhase`.
    event_phase: u8,
}

impl WindsorAi {
    /// Swings the supply-room object of `entry`. upstream: `m_pInstance->DoUseDoorOrButton`.
    fn open_jail_object(ctx: &mut ScriptCtx<'_>, entry: u32) {
        if let Some(go) = ctx.nearest_gameobject_guid(entry, JAIL_DOOR_REACH) {
            ctx.use_door(go);
        }
    }
}

impl CreatureScript for WindsorAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset only zeroes the phase when not mid-escort (a respawn before the quest).
        if !ctx.is_escorting() {
            self.event_phase = 0;
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // Accepting the Jail Break puts him on the escort faction until he respawns and starts the
        // escort out of the Detention Block. upstream: `QuestAccept_npc_marshal_windsor` —
        // `SetFactionTemporary(FACTION_ESCORT_A_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN)` +
        // `Start(false, pPlayer, pQuest)`.
        if quest == QUEST_JAIL_BREAK {
            ctx.set_faction_temporary(FACTION_ESCORT_A_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN);
            ctx.start_escort(Some(player), QUEST_JAIL_BREAK);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — one of three battle cries.
        let line = match urand(0, 2) {
            0 => SAY_WINDSOR_AGGRO1,
            1 => SAY_WINDSOR_AGGRO2,
            _ => SAY_WINDSOR_AGGRO3,
        };
        ctx.script_text(line, None);
    }

    // The waypoint cases mirror upstream's `WaypointReached` switch one-to-one (the cosmetic
    // `SetFacingToObject` calls are omitted).
    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            1 => {
                ctx.map_set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_IN_PROGRESS);
                ctx.script_text(SAY_WINDSOR_START, None);
            }
            7 => {
                ctx.script_text(SAY_WINDSOR_CELL_DUGHAL_1, None);
                self.event_phase += 1;
                ctx.set_escort_paused(true);
            }
            9 => ctx.script_text(SAY_WINDSOR_CELL_DUGHAL_3, None),
            14 => ctx.script_text(SAY_WINDSOR_EQUIPMENT_1, None),
            16 => Self::open_jail_object(ctx, GO_JAIL_DOOR_SUPPLY),
            18 => ctx.script_text(SAY_WINDSOR_EQUIPMENT_2, None),
            20 => Self::open_jail_object(ctx, GO_JAIL_SUPPLY_CRATE),
            21 => ctx.morph(NPC_REGINALD_WINDSOR),
            22 => {
                // upstream: `DoCastSpellIfCan(nullptr, SPELL_WINDSORS_FRENZY, CAST_TRIGGERED | …)`.
                ctx.cast_with_flags(
                    None,
                    SPELL_WINDSORS_FRENZY,
                    cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
                );
                ctx.script_text(SAY_WINDSOR_EQUIPMENT_3, None);
            }
            23 => ctx.script_text(SAY_WINDSOR_EQUIPMENT_4, None),
            30 => {
                ctx.script_text(SAY_WINDSOR_CELL_JAZ_1, None);
                self.event_phase += 1;
                ctx.set_escort_paused(true);
            }
            32 => ctx.script_text(SAY_WINDSOR_CELL_JAZ_2, None),
            35 => {
                ctx.script_text(SAY_WINDSOR_CELL_SHILL_1, None);
                self.event_phase += 1;
                ctx.set_escort_paused(true);
            }
            37 => ctx.script_text(SAY_WINDSOR_CELL_SHILL_2, None),
            38 => ctx.script_text(SAY_WINDSOR_CELL_SHILL_3, None),
            45 => {
                ctx.script_text(SAY_WINDSOR_CELL_CREST_1, None);
                self.event_phase += 1;
                ctx.set_escort_paused(true);
            }
            47 => ctx.script_text(SAY_WINDSOR_CELL_CREST_2, None),
            49 => {
                ctx.script_text(SAY_WINDSOR_CELL_TOBIAS_1, None);
                self.event_phase += 1;
                ctx.set_escort_paused(true);
            }
            51 => ctx.script_text(SAY_WINDSOR_CELL_TOBIAS_2, None),
            57 => ctx.script_text(SAY_WINDSOR_FREE_1, None),
            58 => {
                ctx.script_text(SAY_WINDSOR_FREE_2, None);
                ctx.map_set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_DONE);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_JAIL_BREAK);
                }
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        // The instance signals SPECIAL when a cell's jailer dies (or a prisoner is freed); resume the
        // walk at the matching pause. upstream: the `GetData(...) == SPECIAL` resume switch.
        if ctx.map_get_data(TYPE_QUEST_JAIL_BREAK) == ENCOUNTER_SPECIAL {
            match self.event_phase {
                1 | 3 | 4 | 5 | 6 => ctx.set_escort_paused(false),
                2 => self.event_phase += 1,
                _ => {}
            }
            ctx.map_set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_IN_PROGRESS);
        }
    }
}

// ── npc_dughal_stormwing / npc_tobias_seecher (the freed Jail Break prisoners) ────────────────────
// upstream: blackrock_depths.cpp npc_dughal_stormwing / npc_tobias_seecher. While the Jail Break is
// incomplete, each prisoner offers a "free me" gossip; choosing it signals the instance SPECIAL (so
// Windsor resumes past that cell) and the prisoner thanks the player. The freed prisoner's walk to
// the exit is its own `creature_movement_template` path.

/// The prisoners' gossip greeting (`npc_text`) and free-me option. upstream: `GOSSIP_TEXT_ID_DUGHAL`
/// / `GOSSIP_TEXT_ID_TOBIAS` + `GOSSIP_ID_DUGHAL` / `GOSSIP_ID_TOBIAS`.
const GOSSIP_TEXT_ID_DUGHAL: u32 = 2846;
const GOSSIP_TEXT_ID_TOBIAS: u32 = 2847;
/// The two free-me option rows, as `gossip_texts` ids resolved per session locale.
/// upstream: `GOSSIP_ID_DUGHAL` / `GOSSIP_ID_TOBIAS` in `blackrock_depths.cpp`.
const GOSSIP_OPTION_DUGHAL: i32 = -3_230_000;
const GOSSIP_OPTION_TOBIAS: i32 = -3_230_001;
/// The prisoners' thanks as they are freed. upstream: `SAY_DUGHAL_FREE` / `SAY_TOBIAS_FREE_1`/`_2`.
const SAY_DUGHAL_FREE: i32 = -1_230_010;
const SAY_TOBIAS_FREE_1: i32 = -1_230_032;
const SAY_TOBIAS_FREE_2: i32 = -1_230_033;

/// Dughal Stormwing, freed at the first cell. upstream: `npc_dughal_stormwing`.
pub struct DughalAi;

impl CreatureScript for DughalAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // Offer the free-me option only while the quest is incomplete (which also prevents re-freeing
        // once it completes). upstream: the `QUEST_STATUS_INCOMPLETE` gate before `ADD_GOSSIP_ITEM_ID`.
        let items: &[GossipRowId] = if ctx.quest_incomplete(player, QUEST_JAIL_BREAK) {
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_OPTION_DUGHAL,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu_ids(player, GOSSIP_TEXT_ID_DUGHAL, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // Freeing him resumes Windsor's escort. upstream: `SetData(TYPE_QUEST_JAIL_BREAK, SPECIAL)` +
        // the thanks + the flag drop + `MoveWaypoint` (his exit walk is his
        // `creature_movement_template`).
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        ctx.map_set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_SPECIAL);
        ctx.script_text(SAY_DUGHAL_FREE, Some(player));
        free_prisoner(ctx);
    }
}

/// Sends a just-freed prisoner out of his cell: drops the gossip flag (the one-shot — the client
/// offers no further "free me" click, so a re-free cannot inject extra `SPECIAL`s into Windsor's
/// cell pauses) and runs his `creature_movement_template` exit path; its last point's
/// `dbscripts_on_creature_movement` row (command 18) despawns him. upstream:
/// `GossipSelect_npc_dughal_stormwing` / `_npc_tobias_seecher` — `RemoveFlag(UNIT_NPC_FLAGS,
/// UNIT_NPC_FLAG_GOSSIP)` + `SetWalk(false)` + `MotionMaster::MoveWaypoint()`.
fn free_prisoner(ctx: &mut ScriptCtx<'_>) {
    ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
    ctx.set_walk(false);
    ctx.walk_movement_template();
}

/// Tobias Seecher, freed at the last cell. upstream: `npc_tobias_seecher`.
pub struct TobiasAi;

impl CreatureScript for TobiasAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        let items: &[GossipRowId] = if ctx.quest_incomplete(player, QUEST_JAIL_BREAK) {
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_OPTION_TOBIAS,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu_ids(player, GOSSIP_TEXT_ID_TOBIAS, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: `SetData(..., SPECIAL)` + a random thanks + the flag drop + `MoveWaypoint`.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        ctx.map_set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_SPECIAL);
        let line = if urand(0, 1) == 0 {
            SAY_TOBIAS_FREE_1
        } else {
            SAY_TOBIAS_FREE_2
        };
        ctx.script_text(line, None);
        free_prisoner(ctx);
    }
}

// ── npc_rocknot (the Grim Guzzler ale event) ─────────────────────────────────────────────────────
// upstream: blackrock_depths.cpp npc_rocknot. Quest 4295: each ale handed to Private Rocknot is
// counted by the instance; on the third he is drunk enough to lurch to the big keg, cast Drunken
// Rage, smash it open (shattering the bar's back door), and the bar reacts (Phalanx is roused). The
// Potion-of-Love alternate path (the Nagmara branch from waypoint 10) is a follow-up split — without
// that event the escort runs the standalone keg-smash path (waypoints 1–9).

/// The bar keg Rocknot shatters and its trap, plus his drunken rage. upstream: `GO_BAR_KEG_SHOT` /
/// `GO_BAR_KEG_TRAP` / `SPELL_DRUNKEN_RAGE`.
const GO_BAR_KEG_SHOT: u32 = 170_607;
const GO_BAR_KEG_TRAP: u32 = 171_941;
const SPELL_DRUNKEN_RAGE: u32 = 14_872;
/// The ale quest and its instance slot. upstream: `QUEST_ALE` / `TYPE_ROCKNOT`.
const QUEST_ALE: u32 = 4295;
const TYPE_ROCKNOT: u32 = 3;
/// Ales needed before Rocknot lurches off. upstream: the `m_uiBarAleCount == 3` check.
const ROCKNOT_ALES_TO_SMASH: u32 = 3;
/// A oneshot cheer. upstream: `EMOTE_ONESHOT_CHEER`.
const EMOTE_ONESHOT_CHEER: u32 = 4;
/// The orientation he settles back to at his stool. upstream: `m_fInitialOrientation`.
const ROCKNOT_HOME_ORIENTATION: f32 = 3.211_41;
/// His lines. upstream: `SAY_GOT_BEER` / `SAY_MORE_BEER` / `SAY_BARREL_1`/`_2`/`_3`.
const SAY_GOT_BEER: i32 = -1_230_000;
const SAY_MORE_BEER: i32 = -1_230_036;
const SAY_BARREL_1: i32 = -1_230_044;
const SAY_BARREL_2: i32 = -1_230_045;
const SAY_BARREL_3: i32 = -1_230_046;
/// The keg-smash chain delays. upstream: the `m_uiBreakKegTimer`/`m_uiBreakDoorTimer`/`m_uiBarReactTimer`.
const ROCKNOT_EMOTE_MS: u32 = 1_500;
const ROCKNOT_BREAK_KEG_MS: u32 = 2_000;
const ROCKNOT_BREAK_DOOR_MS: u32 = 1_000;
const ROCKNOT_BAR_REACT_MS: u32 = 5_000;

// Script-local pseudo-kinds (≥ 100, clear of the 13 real slots — the Sunken Temple
// `DATA_PROCESS_STATUE` precedent) routing Rocknot's latched GO work through the instance, which
// owns the bar-door-open latch and queues held GO states. The C++ AI reaches into the instance
// directly (`GetBarDoorIsOpen`/`SetBarDoorIsOpen`, `DoGo(..., GO_STATE_*)`, `DoUseDoorOrButton`),
// which has no `SetData` analog, and a Rust `CreatureScript` has no latched-GO verb of its own.

/// Latch the big keg to its shattered (`GO_STATE_ACTIVE`) state — held, never a toggle. upstream:
/// `npc_rocknotAI`'s `DoGo(GO_BAR_KEG_SHOT, GO_STATE_ACTIVE)` (the `m_uiBreakKegTimer` arm).
const DATA_ROCKNOT_SMASH_KEG: u32 = 101;
/// The keg blast: wreck the bar door to its broken (`GO_STATE_ACTIVE_ALTERNATIVE`) state — only
/// while it is still closed — and spring the keg trap (`GO_STATE_ACTIVE`). Deliberately does *not*
/// mark the door open: upstream's break-door arm never calls `SetBarDoorIsOpen` (the `TYPE_ROCKNOT`
/// `DONE` arm 5 s later does). upstream: `npc_rocknotAI`'s `m_uiBreakDoorTimer` arm.
const DATA_ROCKNOT_BREAK_DOOR: u32 = 102;
/// The Nagmara walk-out: swing the bar door open if it is still closed and mark it open. upstream:
/// `npc_rocknotAI::WaypointReached` case 17 — `GetBarDoorIsOpen` → `DoUseDoorOrButton(GO_BAR_DOOR)`
/// + `SetBarDoorIsOpen`.
const DATA_ROCKNOT_OPEN_BAR_DOOR: u32 = 103;

/// Private Rocknot, the drunkard of the Grim Guzzler. upstream: `npc_rocknotAI`.
#[expect(clippy::struct_field_names)]
#[derive(Default)]
pub struct RocknotAi {
    /// Delay from accepting an ale to his cheer / lurch. upstream: `m_uiEmoteTimer`.
    emote_ms: u32,
    /// After Drunken Rage, the delay to the keg shattering. upstream: `m_uiBreakKegTimer`.
    break_keg_ms: u32,
    /// After the keg shatters, the delay to the back door blowing open. upstream: `m_uiBreakDoorTimer`.
    break_door_ms: u32,
    /// After the smash, the delay to the bar's reaction. upstream: `m_uiBarReactTimer`.
    bar_react_ms: u32,
}

impl CreatureScript for RocknotAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        if !ctx.is_escorting() {
            *self = RocknotAi::default();
        }
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // Each ale is counted by the instance; the third (GetData → SPECIAL) sends him off. upstream:
        // `QuestRewarded_npc_rocknot`.
        if quest != QUEST_ALE {
            return;
        }
        let state = ctx.map_get_data(TYPE_ROCKNOT);
        if state == ENCOUNTER_DONE || state == ENCOUNTER_SPECIAL {
            return; // already lurching off / done
        }
        if state != ENCOUNTER_IN_PROGRESS {
            ctx.map_set_data(TYPE_ROCKNOT, ENCOUNTER_IN_PROGRESS);
        }
        ctx.script_text(SAY_GOT_BEER, Some(player));
        self.emote_ms = ROCKNOT_EMOTE_MS;
        // SPECIAL increments the instance's ale count (it is not stored as the slot value).
        ctx.map_set_data(TYPE_ROCKNOT, ENCOUNTER_SPECIAL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The Potion-of-Love branch: when Nagmara feeds Rocknot the potion (`TYPE_NAGMARA` SPECIAL)
        // he starts his escort and runs the alternate WP10-34 path leading her under the stairs.
        // upstream: the `UpdateEscortAI` SPECIAL→IN_PROGRESS + `Start`.
        if ctx.map_get_data(TYPE_NAGMARA) == ENCOUNTER_SPECIAL {
            ctx.map_set_data(TYPE_NAGMARA, ENCOUNTER_IN_PROGRESS);
            // upstream: `Start(false, nullptr, nullptr, true)` — instant respawn.
            ctx.start_escort_with(None, 0, 0, EscortStart::WALK_INSTANT_RESPAWN);
            return;
        }
        // The cheer / lurch after an ale: once the third is in (GetData → SPECIAL) he heads for the
        // keg, otherwise he just toasts the donor. upstream: the `m_uiEmoteTimer` arm.
        if self.emote_ms > 0 {
            if self.emote_ms <= diff {
                self.emote_ms = 0;
                if ctx.map_get_data(TYPE_ROCKNOT) == ENCOUNTER_SPECIAL {
                    ctx.script_text(SAY_MORE_BEER, None);
                    ctx.start_escort_path(None, 0, 0);
                } else {
                    ctx.emote(EMOTE_ONESHOT_CHEER);
                }
            } else {
                self.emote_ms -= diff;
            }
        }
        // Drunken Rage (cast at waypoint 7) shatters the keg, which wrecks the back door, and the
        // bar then reacts. The GO states are latched via the instance (which owns the door latch).
        // upstream: the keg/door/react timer chain.
        if self.break_keg_ms > 0 {
            if self.break_keg_ms <= diff {
                self.break_keg_ms = 0;
                ctx.map_set_data(DATA_ROCKNOT_SMASH_KEG, 1);
                self.break_door_ms = ROCKNOT_BREAK_DOOR_MS;
                self.bar_react_ms = ROCKNOT_BAR_REACT_MS;
            } else {
                self.break_keg_ms -= diff;
            }
        }
        if self.break_door_ms > 0 {
            if self.break_door_ms <= diff {
                self.break_door_ms = 0;
                // Wrecks the (still-closed) door + springs the trap. upstream: the
                // `GetBarDoorIsOpen` check → `DoGo(GO_BAR_DOOR, GO_STATE_ACTIVE_ALTERNATIVE)`,
                // `DoScriptText(SAY_BARREL_3)`, `DoGo(GO_BAR_KEG_TRAP, GO_STATE_ACTIVE)`.
                ctx.map_set_data(DATA_ROCKNOT_BREAK_DOOR, 1);
                ctx.script_text(SAY_BARREL_3, None);
            } else {
                self.break_door_ms -= diff;
            }
        }
        if self.bar_react_ms > 0 {
            if self.bar_react_ms <= diff {
                self.bar_react_ms = 0;
                // The bar reacts and the event completes (the instance rouses Phalanx). upstream:
                // the bar-react arm → `SetData(TYPE_ROCKNOT, DONE)`.
                ctx.map_set_data(TYPE_ROCKNOT, ENCOUNTER_DONE);
            } else {
                self.bar_react_ms -= diff;
            }
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // The keg-smash path (waypoints 1-9) plus the Potion-of-Love alternate branch (10-34).
        // upstream: `WaypointReached`.
        match point_id {
            1 => {
                // Potion-of-Love: divert onto the alternate branch (waypoint 10) leading Nagmara
                // under the stairs. upstream: the case-1 `SetCurrentWaypoint(10)`.
                if ctx.map_get_data(TYPE_NAGMARA) == ENCOUNTER_IN_PROGRESS {
                    ctx.set_escort_waypoint(10);
                }
            }
            3 | 6 => ctx.script_text(SAY_BARREL_1, None),
            4 | 5 => ctx.script_text(SAY_BARREL_2, None),
            7 => {
                let me = ctx.me();
                ctx.cast(me, SPELL_DRUNKEN_RAGE);
                self.break_keg_ms = ROCKNOT_BREAK_KEG_MS;
            }
            9 => {
                // Home again: stop here facing his stool. upstream: the case-9 pause + `SetFacingTo`.
                ctx.set_escort_paused(true);
                let me = ctx.me();
                ctx.set_creature_facing(me, ROCKNOT_HOME_ORIENTATION);
            }
            10 => {
                // Abort home if Nagmara is gone; otherwise she trails him (she follows from the
                // potion cast). upstream: the case-10 no-Nagmara `SetCurrentWaypoint(9)`.
                if ctx
                    .nearest_creature(NPC_MISTRESS_NAGMARA, NAGMARA_FIND_RANGE)
                    .is_none()
                {
                    ctx.set_escort_waypoint(9);
                }
            }
            17 => {
                // Out the back: swing the bar door open if nothing already has (Nagmara keeps
                // trailing him — her follow never stopped, so upstream's re-issued `MoveChase` has
                // no work here, as at WP10). upstream: case 17 — `GetBarDoorIsOpen` →
                // `DoUseDoorOrButton(GO_BAR_DOOR)` + `SetBarDoorIsOpen`.
                ctx.map_set_data(DATA_ROCKNOT_OPEN_BAR_DOOR, 1);
            }
            34 => {
                // Under the stairs: hand control back to Nagmara (her phase 4) and hold here (the
                // engine keeps a paused escort at its last waypoint). upstream: case-34 notify + pause.
                if let Some(nagmara) =
                    ctx.nearest_creature(NPC_MISTRESS_NAGMARA, NAGMARA_FIND_RANGE)
                {
                    ctx.notify(nagmara, EVENT_NAGMARA_HANDBACK);
                }
                ctx.set_escort_paused(true);
            }
            _ => {}
        }
    }
}

// ── npc_mistress_nagmara (the Potion of Love branch) ─────────────────────────────────────────────
// upstream: blackrock_depths.cpp npc_mistress_nagmara. Given the Love Potion (quest 4201), Nagmara
// chases Private Rocknot, "seduces" him, and feeds him the potion — flipping TYPE_NAGMARA to SPECIAL,
// which routes Rocknot onto his WP10-34 alternate branch (he leads her under the stairs). There he
// hands control back (her phase 4) and the pair kiss endlessly.

/// Mistress Nagmara + Private Rocknot. upstream: `NPC_MISTRESS_NAGMARA` / `NPC_PRIVATE_ROCKNOT`.
const NPC_MISTRESS_NAGMARA: u32 = 9500;
const NPC_PRIVATE_ROCKNOT: u32 = 9503;
/// The Potion-of-Love slot. upstream: `TYPE_NAGMARA`.
const TYPE_NAGMARA: u32 = 13;
/// *The Love Potion* — completing it lets the player hand Nagmara the potion. upstream:
/// `QUEST_POTION_LOVE`.
const QUEST_POTION_LOVE: u32 = 4201;
/// The potion she feeds Rocknot + the kiss aura. upstream: `SPELL_POTION_LOVE` / `SPELL_NAGMARA_ROCKNOT`.
const SPELL_POTION_LOVE: u32 = 14_928;
const SPELL_NAGMARA_ROCKNOT: u32 = 15_064;
/// Her lines + the lovers' kiss emotes (`script_texts`). upstream: `SAY_NAGMARA_*` / `TEXTEMOTE_*`.
const SAY_NAGMARA_1: i32 = -1_230_066;
const SAY_NAGMARA_2: i32 = -1_230_067;
const TEXTEMOTE_NAGMARA: i32 = -1_230_068;
const TEXTEMOTE_ROCKNOT: i32 = -1_230_069;
/// Her gossip pages: the come-on once the quest is done vs the idle greeting. upstream:
/// `GOSSIP_ID_NAGMARA_2` / `GOSSIP_ID_NAGMARA`.
const GOSSIP_ID_NAGMARA: u32 = 2727;
const GOSSIP_ID_NAGMARA_2: u32 = 2729;
/// The come-on option row, as a `gossip_texts` id resolved per session locale.
/// upstream: `GOSSIP_ITEM_NAGMARA` in `blackrock_depths.cpp`.
const GOSSIP_NAGMARA_POTION: i32 = -3_230_003;
/// `UNIT_NPC_FLAG_GOSSIP | _QUESTGIVER`, dropped once the tryst begins. upstream: Unit.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// Rocknot's WP34 hand-back signal to Nagmara (a script-internal `on_notify` code). upstream:
/// the `m_uiPhase = 4` poke `dynamic_cast`.
const EVENT_NAGMARA_HANDBACK: u32 = 1;
/// How near Rocknot is "reached" + how far the pair find each other. upstream: the `5.0f` proximity
/// + the storage lookups.
const NAGMARA_REACH: f32 = 5.0;
const NAGMARA_FIND_RANGE: f32 = 60.0;
/// Phase delays. upstream: the `m_uiPhaseTimer` values.
const NAGMARA_SEDUCE_MS: u32 = 5_000;
const NAGMARA_POTION_MS: u32 = 4_000;
const NAGMARA_KISS_MS: u32 = 12_000;

/// upstream: `npc_mistress_nagmaraAI`. Driven by gossip (the potion hand-in) into a phase machine
/// that chases Rocknot and feeds him the potion; Rocknot's escort then leads her under the stairs and
/// pokes her back to phase 4 for the endless kiss.
#[derive(Default)]
pub struct NagmaraAi {
    /// The current phase (0 idle, 1 chase, 2 seduce, 3 potion, 4 handback, 5 kiss-loop). upstream:
    /// `m_uiPhase`.
    phase: u8,
    /// Time to the next phase step. upstream: `m_uiPhaseTimer`.
    phase_ms: u32,
    /// Rocknot's guid, found when the tryst starts. upstream: the stored `pRocknot`.
    rocknot: Option<ObjectGuid>,
}

impl NagmaraAi {
    /// Starts the tryst: find Rocknot, drop both lovers' menu flags, and chase him. Reached from
    /// the gossip hand-over and directly from the quest turn-in. upstream:
    /// `npc_mistress_nagmaraAI::DoPotionOfLoveIfCan`.
    fn do_potion_of_love(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(rocknot) = ctx.nearest_creature(NPC_PRIVATE_ROCKNOT, NAGMARA_FIND_RANGE) else {
            return;
        };
        self.rocknot = Some(rocknot);
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
        // Rocknot stops taking ale quests while he is being seduced. upstream: the
        // `pRocknot->RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_QUESTGIVER)`.
        ctx.set_creature_npc_flag(rocknot, NPC_FLAG_QUESTGIVER, false);
        ctx.follow(rocknot);
        self.phase = 1;
    }
}

impl CreatureScript for NagmaraAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: the `if (creature->isQuestGiver()) PrepareQuestMenu(...)` this hello opens with.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        // upstream: GossipHello — only a player who finished the potion objectives but has not
        // yet turned the quest in (`QUEST_STATUS_COMPLETE`) is offered the come-on; everyone else
        // (no quest, still brewing, or already rewarded) gets the idle greeting.
        if ctx.quest_status(player, QUEST_POTION_LOVE) == world_core::quests::status::COMPLETE {
            ctx.send_gossip_menu_ids(
                player,
                GOSSIP_ID_NAGMARA_2,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_NAGMARA_POTION,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
        } else {
            ctx.send_gossip_menu(player, GOSSIP_ID_NAGMARA, &[]);
        }
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: handing over the potion → `DoPotionOfLoveIfCan`.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        self.do_potion_of_love(ctx);
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // Turning The Love Potion in starts the tryst directly — no second gossip needed.
        // upstream: `QuestRewarded_npc_mistress_nagmara` → `DoPotionOfLoveIfCan`.
        if quest == QUEST_POTION_LOVE {
            self.do_potion_of_love(ctx);
        }
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // upstream: Rocknot's WP34 poke (`m_uiPhase = 4`) — start the under-the-stairs finale.
        if event == EVENT_NAGMARA_HANDBACK {
            self.phase = 4;
            self.phase_ms = 0;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.phase_ms > 0 {
            if self.phase_ms <= diff {
                self.phase_ms = 0;
            } else {
                self.phase_ms -= diff;
                return;
            }
        }
        let Some(rocknot) = self.rocknot else {
            return;
        };
        let me = ctx.me();
        match self.phase {
            1 => {
                // Chase Rocknot; on reaching him, the lovers face off and she opens. upstream: phase 1.
                if ctx.within_dist(rocknot, NAGMARA_REACH) {
                    ctx.set_follow_paused(true);
                    ctx.set_creature_facing_to(me, rocknot);
                    ctx.set_creature_facing_to(rocknot, me);
                    ctx.script_text(SAY_NAGMARA_1, None);
                    self.phase = 2;
                    self.phase_ms = NAGMARA_SEDUCE_MS;
                } else {
                    ctx.follow(rocknot);
                }
            }
            2 => {
                ctx.script_text(SAY_NAGMARA_2, None);
                self.phase = 3;
                self.phase_ms = NAGMARA_POTION_MS;
            }
            3 => {
                // Feed him the potion → Rocknot's escort takes over (the WP10-34 walk); she trails him.
                if ctx.cast(me, SPELL_POTION_LOVE) {
                    ctx.map_set_data(TYPE_NAGMARA, ENCOUNTER_SPECIAL);
                    ctx.set_follow_paused(false);
                    ctx.follow(rocknot);
                    self.phase = 0;
                }
            }
            4 => {
                // Under the stairs: face him and finish, opening the endless kiss. upstream: phase 4.
                ctx.set_follow_paused(true);
                ctx.set_creature_facing_to(me, rocknot);
                ctx.set_creature_facing_to(rocknot, me);
                ctx.map_set_data(TYPE_NAGMARA, ENCOUNTER_DONE);
                self.phase = 5;
                self.phase_ms = NAGMARA_POTION_MS;
            }
            5 => {
                // The lovers kiss, forever. upstream: phase 5 (repeats).
                ctx.script_text(TEXTEMOTE_NAGMARA, None);
                ctx.creature_text(rocknot, TEXTEMOTE_ROCKNOT, None);
                ctx.cast(me, SPELL_NAGMARA_ROCKNOT);
                ctx.creature_cast(rocknot, rocknot, SPELL_NAGMARA_ROCKNOT);
                self.phase_ms = NAGMARA_KISS_MS;
            }
            _ => {}
        }
    }
}

// ── npc_hurley_blackbreath + the Blackbreath Cronies (the keg-smash brawl) ───────────────────────
// upstream: blackrock_depths.cpp npc_hurley_blackbreath + GOUse_go_bar_beer_keg. Smashing the three
// Thunderbrew Lager Kegs (a GO-use, counted by the instance) brings Hurley Blackbreath and three
// cronies storming in from the back: they march to the keg room held passive (immune), and at the
// last waypoint Hurley turns the brawl live — he and the cronies become attackable and engage,
// Hurley breathing flame and going into a Drunken Rage below a third health.

/// Hurley and his cronies. upstream: `NPC_HURLEY_BLACKBREATH` / `NPC_BLACKBREATH_CRONY`. (The keg
/// `go_bar_beer_keg` 164911 is bound by id in `lib.rs` to [`BarBeerKeg`].)
const NPC_HURLEY_BLACKBREATH: u32 = 9537;
const NPC_BLACKBREATH_CRONY: u32 = 9541;
/// Ribbly's own crony — Hurley's family truce spares both him and Ribbly
/// ([`NPC_RIBBLY_SCREWSPIGGOT`]). upstream: `NPC_RIBBLY_CRONY`.
const NPC_RIBBLY_CRONY: u32 = 10_043;
/// His event slot and the keg count that summons him. upstream: `TYPE_HURLEY` + the `== 3` check.
const TYPE_HURLEY: u32 = 9;
const HURLEY_KEGS_TO_SPAWN: u32 = 3;
/// How many cronies storm in with him. upstream: `MAX_CRONIES`.
const MAX_HURLEY_CRONIES: usize = 3;
/// Hurley's Flame Breath (Drunken Rage is shared with Rocknot). upstream: `SPELL_FLAME_BREATH`.
const SPELL_FLAME_BREATH: u32 = 9573;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER` / `_TO_NPC` — the brawlers march in untargetable until the keg room.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x100;
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x200;
/// Where the gang spawns (behind the bar). upstream: `aHurleyPositions`.
const HURLEY_SPAWN: Position = Position {
    map: 230,
    zone: 0,
    x: 856.0867,
    y: -149.7469,
    z: -49.6719,
    orientation: 0.059_496_3,
};
/// Hurley's lines, his settle-in delay, his Flame Breath cadence, and the cronies' engage cue.
/// upstream: `YELL_HURLEY_SPAWN` / `SAY_HURLEY_AGGRO` + the AI timers.
const YELL_HURLEY_SPAWN: i32 = -1_230_041;
const SAY_HURLEY_AGGRO: i32 = -1_230_042;
const HURLEY_EVENT_START_MS: u32 = 1_000;
const HURLEY_FLAME_BREATH_FIRST_MS: u32 = 7_000;
const HURLEY_FLAME_BREATH_MS: u32 = 10_000;
const HURLEY_ENRAGE_PCT: f32 = 0.31;
/// The notify a crony gets when Hurley turns the brawl live (a local code). upstream: the
/// `SetImmuneToPlayer(false)` loop over the cronies.
const CRONY_ENGAGE: u32 = 1;

/// Where Hurley's march to the keg room stands — the escort states his reset consults. upstream:
/// the `m_uiEventTimer` pre-march arm + `STATE_ESCORT_ESCORTING` / `STATE_ESCORT_PAUSED`.
#[derive(Default, PartialEq, Clone, Copy)]
enum HurleyMarch {
    /// Settling in behind the bar; the event timer runs. upstream: `m_uiEventTimer` armed.
    #[default]
    Pending,
    /// Walking the path. upstream: `STATE_ESCORT_ESCORTING`, not paused.
    Marching,
    /// Holding at the keg room (the WP6 arm is the path's only pause). upstream:
    /// `STATE_ESCORT_PAUSED`.
    AtKegRoom,
}

/// Hurley Blackbreath, who storms the Grim Guzzler when his kegs are smashed. upstream:
/// `npc_hurley_blackbreathAI`.
#[derive(Default)]
pub struct HurleyAi {
    /// Settle-in delay before he starts marching. upstream: `m_uiEventTimer`.
    event_ms: u32,
    /// Flame Breath cooldown while fighting. upstream: `uiFlameBreathTimer`.
    flame_breath_ms: u32,
    /// Whether he has hit his Drunken Rage. upstream: `bIsEnraged`.
    enraged: bool,
    /// Where the keg-room march stands. upstream: the escort states (see [`HurleyMarch`]).
    march: HurleyMarch,
    /// Whether his melee is switched off because the current victim is family (see the Ribbly
    /// truce in [`update`](CreatureScript::update)). upstream: the refused `AttackStart` leaves
    /// him victimless, so no swing timer runs.
    holding_fire: bool,
}

impl CreatureScript for HurleyAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A post-fight reset mid-march resumes the escort where it stands; paused at the keg room
        // he backs up to WP5 and walks back in (re-firing the WP6 arm) rather than re-walking the
        // whole path. Only a pre-march Hurley re-arms the settle-in timer. upstream: `Reset` —
        // `SetCurrentWaypoint(5)` (a no-op unless `STATE_ESCORT_PAUSED`) + `SetEscortPaused(false)`
        // while escorting/paused, else `m_uiEventTimer = 1000`; `bIsEnraged = false` always.
        if ctx.is_escorting() {
            if self.march == HurleyMarch::AtKegRoom {
                ctx.set_escort_waypoint(5);
                ctx.set_escort_paused(false);
                self.march = HurleyMarch::Marching;
            }
        } else {
            *self = HurleyAi::default();
            self.event_ms = HURLEY_EVENT_START_MS;
        }
        self.enraged = false;
        // The engine clears the melee-disable with the fight; drop the stale marker with it.
        self.holding_fire = false;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — arm Flame Breath and bellow.
        self.flame_breath_ms = HURLEY_FLAME_BREATH_FIRST_MS;
        self.enraged = false;
        ctx.script_text(SAY_HURLEY_AGGRO, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if let Some(victim) = ctx.victim() {
            // Everybody loves Ribbly — except his family, and even they hold fire: Hurley refuses
            // to fight Ribbly or Ribbly's Crony (only a player-controlled one can become his
            // victim here), swinging nothing and casting nothing until a real foe holds his
            // attention. upstream: the `AttackStart` entry veto (9543 / 10043) — the refused
            // start leaves him victimless, so the combat arm never runs.
            let entry = ctx.unit_entry(victim);
            if entry == NPC_RIBBLY_SCREWSPIGGOT || entry == NPC_RIBBLY_CRONY {
                if !self.holding_fire {
                    ctx.set_melee_enabled(false);
                    self.holding_fire = true;
                }
                return;
            }
            if self.holding_fire {
                ctx.set_melee_enabled(true);
                self.holding_fire = false;
            }
            // In combat: Flame Breath on cooldown + a one-time Drunken Rage below a third health.
            // upstream: the combat arm of `UpdateEscortAI`.
            if self.flame_breath_ms <= diff {
                if ctx.cast(victim, SPELL_FLAME_BREATH) {
                    self.flame_breath_ms = HURLEY_FLAME_BREATH_MS;
                }
            } else {
                self.flame_breath_ms -= diff;
            }
            if !self.enraged && ctx.health_pct() < HURLEY_ENRAGE_PCT {
                let me = ctx.me();
                if ctx.cast(me, SPELL_DRUNKEN_RAGE) {
                    self.enraged = true;
                }
            }
        } else if self.march == HurleyMarch::Pending {
            // Out of combat, settle in then march to the keg room. upstream: the `m_uiEventTimer` → `Start`.
            if self.event_ms <= diff {
                ctx.start_escort_path(None, 0, 0);
                self.march = HurleyMarch::Marching;
            } else {
                self.event_ms -= diff;
            }
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: `WaypointReached`.
        match point_id {
            2 => {
                ctx.script_text(YELL_HURLEY_SPAWN, None);
                ctx.set_escort_run(true);
            }
            6 => {
                // The keg room: hold here and turn the brawl live — Hurley and every crony nearby
                // drop their immunity. upstream: the case-6 `SetImmuneToPlayer(false)` loop.
                ctx.set_escort_paused(true);
                self.march = HurleyMarch::AtKegRoom;
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
                let cronies = ctx.creatures_near(NPC_BLACKBREATH_CRONY, 30.0);
                for crony in cronies {
                    ctx.notify(crony, CRONY_ENGAGE);
                }
            }
            _ => {}
        }
    }
}

/// A Blackbreath Crony — trails Hurley to the keg room, held passive until he turns the brawl live.
/// upstream: the `NPC_BLACKBREATH_CRONY` summons (`MoveFollow` + the DB-linked engage).
#[derive(Default)]
pub struct BlackbreathCronyAi {
    /// Whether it has latched onto Hurley yet (he may still be arriving when it spawns).
    following: bool,
}

impl CreatureScript for BlackbreathCronyAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.following = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        // Latch onto Hurley once he is in range (both are summoned together; he may arrive first).
        // upstream: `MoveFollow(pHurley, 1.0f, 0)`.
        if !self.following
            && let Some(hurley) = ctx.nearest_creature(NPC_HURLEY_BLACKBREATH, 50.0)
        {
            ctx.follow(hurley);
            self.following = true;
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Hurley reached the keg room: become attackable and join the brawl. upstream: the crony's
        // `SetImmuneToPlayer(false)`.
        if event == CRONY_ENGAGE {
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        }
    }
}

// ── instance_blackrock_depths ────────────────────────────────────────────────────────────────────
// upstream: instance_blackrock_depths.cpp. Ports the 13 encounter slots, the door-on-completion
// surface, Ambassador Flamelash's dwarf-rune toggle, and the **Tomb of the Seven dwarf gauntlet**
// (Doomrel's challenge wakes the seven dwarves one per round, sealing the combat door until they
// fall). It also drives every sub-event off the same `SetData` switch: the Grim Guzzler bar
// (Rocknot/Plugger/Hurley ale + the bar patrol), the Relic Vault construct/Doomgrip summon, the Jail
// Break (`TYPE_QUEST_JAIL_BREAK`, resumed on each jailer's death), the Magmus intro yell + Dagran's
// senator gloats, and the Iron Hall's `IN_PROGRESS` golem-door open (via the `on_creature_enter_combat`
// hook), and the Grim Guzzler patrons' three reactions (`HandleBarPatrons`: the idle emotes, the
// pissed lines at Rocknot's keg, and the riot when Plugger dies).

/// The arena crowd entries: spectators, peasants, citizens, senators and the Anvilrage soldiers,
/// medics and officers. upstream: `NPC_ARENA_SPECTATOR` … `NPC_ANVILRAGE_OFFICER`.
const ARENA_CROWD: [u32; 7] = [8916, 8896, 8902, 8904, 8893, 8894, 8895];
/// The stands: a cylinder centred at `(x, y, z)` with a radius and a height above `z`. upstream:
/// `aArenaCrowdVolume`.
const ARENA_CROWD_VOLUME: (f32, f32, f32, f32, f32) = (595.78, -188.65, -38.63, 69.0, 10.0);
/// The faction the crowd turns once the Ring of Law is won. upstream: `FACTION_ARENA_NEUTRAL`.
const FACTION_ARENA_NEUTRAL: u32 = 15;

/// Whether a spawn at `at` stands in the arena's stands. upstream: `OnCreatureCreate`'s
/// `GetPositionZ()` band + `IsWithinDist2d(center, radius)` test.
fn in_arena_crowd_volume(at: Position) -> bool {
    let (x, y, z, radius, height) = ARENA_CROWD_VOLUME;
    at.z >= z && at.z <= z + height && (at.x - x).hypot(at.y - y) <= radius
}

/// BRD encounter slots (1-based; stored at index `kind - 1`). upstream: `blackrock_depths.h` `TYPE_*`.
/// Only the slots the script acts on are named; the rest store generically.
const TYPE_RING_OF_LAW: u32 = 1;
const TYPE_VAULT: u32 = 2;
const TYPE_TOMB_OF_SEVEN: u32 = 4;
const TYPE_LYCEUM: u32 = 5;
const TYPE_IRON_HALL: u32 = 6;
/// `MAX_ENCOUNTER` — slots 1..=13. upstream: `blackrock_depths.h`.
const MAX_ENCOUNTER: usize = 13;

// ── The Shadowforge bridge ambush (areatrigger 1786) ────────────────────────────────────────────
// upstream: blackrock_depths.cpp `AreaTrigger_at_shadowforge_bridge`.

/// The once-per-instance bridge-ambush latch. upstream: `TYPE_BRIDGE`.
const TYPE_BRIDGE: u32 = 10;
/// The two ambushers. upstream: `NPC_ANVILRAGE_GUARDMAN`.
const NPC_ANVILRAGE_GUARDMAN: u32 = 8_891;
/// The master guard's challenge to the crossing player. upstream: `SAY_GUARD_AGGRO`.
const SAY_GUARD_AGGRO: i32 = -1_230_043;
/// Where the two guards appear, one on each end of the bridge. upstream: `aGuardSpawnPositions`.
const GUARD_SPAWN_POSITIONS: [(f32, f32, f32, f32); 2] = [
    (642.366, -274.515_5, -43.109_18, 0.471_238_9),
    (740.113_7, -283.344_8, -42.750_82, 2.862_34),
];

/// The master guard's template path, run under the dash to the player. upstream: `MoveWaypoint()`
/// (path 0 of `creature_movement_template` 8891).
const GUARD_PATH_ID: u32 = 0;
/// How far behind the master the second guard trails. upstream: `MoveFollow(pMasterGuard, 2.0f, 0)`.
const GUARD_FOLLOW_DIST: f32 = 2.0;

/// The first living, non-GM player crossing the Shadowforge bridge springs a two-Guardman ambush,
/// once per instance: the master guard challenges the player and runs his path with a dash to the
/// player's contact point on top of it, and the second guard trails the master. Both engage on
/// reaching the player. upstream: `AreaTrigger_at_shadowforge_bridge`.
pub struct ShadowforgeBridge;

impl AreaTriggerScript for ShadowforgeBridge {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: the `IsGameMaster() || !IsAlive() || GetData(TYPE_BRIDGE) == DONE` gate.
        if ctx.is_gamemaster(player)
            || !ctx.is_alive(player)
            || ctx.map_get_data(TYPE_BRIDGE) == ENCOUNTER_DONE
        {
            return false;
        }
        // upstream: `SummonCreature(…, TEMPSPAWN_DEAD_DESPAWN)`, `SetWalk(false)`, `MoveWaypoint()`.
        let master = ctx.summon_on_path(
            NPC_ANVILRAGE_GUARDMAN,
            GUARD_SPAWN_POSITIONS[0],
            TempSpawn::dead(),
            GUARD_PATH_ID,
            true,
        );
        ctx.creature_text(master, SAY_GUARD_AGGRO, Some(player));
        // upstream: `pPlayer->GetContactPoint(pMasterGuard, …)` + `MovePoint(1, …)`.
        ctx.move_creature_to_contact_point_of(master, player);
        let slave = ctx.summon_at(
            NPC_ANVILRAGE_GUARDMAN,
            GUARD_SPAWN_POSITIONS[1],
            TempSpawn::dead(),
            None,
            None,
        );
        // upstream: `pSlaveGuard->GetMotionMaster()->MoveFollow(pMasterGuard, 2.0f, 0)`.
        ctx.creature_follow(slave, master, GUARD_FOLLOW_DIST, 0.0);
        ctx.map_set_data(TYPE_BRIDGE, ENCOUNTER_DONE);
        // upstream: every path returns `false`.
        false
    }
}

/// The Chest of the Seven — the tomb dwarves' hoard, a dormant negative-spawntime spawn raised
/// for its window when the tomb falls. upstream: `GO_CHEST_SEVEN`.
const GO_CHEST_SEVEN: u32 = 169_243;

/// Magmus, whose death opens the throne room to Emperor Dagran. upstream: `NPC_MAGMUS`.
const NPC_MAGMUS: u32 = 9938;
/// Doomrel, the last Tomb of the Seven dwarf, whose death completes the tomb. upstream: `NPC_DOOMREL`.
const NPC_DOOMREL: u32 = 9039;
/// The seven Tomb of the Seven dwarves, in the order Doomrel's challenge wakes them. upstream:
/// `aTombDwarfes` (Angerrel, Seethrel, Doperel, Gloomrel, Vilerel, Haterel, Doomrel).
const TOMB_DWARVES: [u32; 7] = [9035, 9038, 9040, 9037, 9036, 9034, NPC_DOOMREL];
/// The hostile faction a woken dwarf assumes. upstream: `FACTION_DWARF_HOSTILE`.
const FACTION_DWARF_HOSTILE: u32 = 754;
/// A new dwarf joins every 30 s even if the current one still lives. upstream: `m_uiDwarfFightTimer`.
const DWARF_FIGHT_MS: u32 = 30_000;

/// Doors opened when their encounter completes. upstream: the `SetData` `DoUseDoorOrButton` calls.
const GO_SECRET_DOOR: u32 = 174_553;
/// The Secret Safe behind the Secret Door — spawned untouchable (template `flags` carries
/// `GO_FLAG_NO_INTERACT`) until the vault event completes. upstream: `GO_SECRET_SAFE`.
const GO_SECRET_SAFE: u32 = 161_495;
/// `GO_FLAG_NO_INTERACT`. upstream: SharedDefines.h.
const GO_FLAG_NO_INTERACT: u32 = 0x10;
const GO_GOLEM_ROOM_N: u32 = 170_573;
const GO_GOLEM_ROOM_S: u32 = 170_574;
const GO_THRONE_ROOM: u32 = 170_575;
/// The Tomb of the Seven combat door (sealed while the gauntlet runs) + its far exit. upstream:
/// `GO_TOMB_ENTER` / `GO_TOMB_EXIT`.
const GO_TOMB_ENTER: u32 = 170_576;
const GO_TOMB_EXIT: u32 = 170_577;
/// The seven Tomb dwarf runes Flamelash toggles (`GO_DWARFRUNE_A01` … `_G01`, consecutive). upstream:
/// `blackrock_depths.h`.
const GO_DWARFRUNE_A01: u32 = 170_578;
const GO_DWARFRUNE_G01: u32 = 170_584;

/// The Grim Guzzler bar (Plugger) encounter slot. upstream: `TYPE_PLUGGER`.
const TYPE_PLUGGER: u32 = 12;
/// Plugger Spazzring, the Dark Iron barkeep. upstream: `NPC_PLUGGER_SPAZZRING`.
const NPC_PLUGGER_SPAZZRING: u32 = 9499;
/// The Grim Guzzler patrons that rise hostile when Plugger dies. upstream: `NPC_GRIM_PATRON` /
/// `NPC_GUZZLING_PATRON` / `NPC_HAMMERED_PATRON`.
const BAR_PATRONS: [u32; 3] = [9545, 9547, 9554];
/// The hostile faction the bar (and an offended Plugger) assumes. upstream: `FACTION_DARK_IRON`.
const FACTION_DARK_IRON: u32 = 54;
/// `UNIT_STAND_STATE_STAND` — the patrons get up off their stools when the bar riots.
const STAND_STATE_STAND: u8 = 0;
/// The patrons' idle reactions, laugh most often and the exclamation least. upstream:
/// `aPatronsEmotes` (`EMOTE_ONESHOT_EXCLAMATION`, `_CHEER` x2, `_LAUGH` x3).
const PATRON_EMOTES: [u32; 6] = [5, 4, 4, 11, 11, 11];
/// The idle-emote beat: the first two seconds in, then every second. upstream: the
/// `m_uiPatronEmoteTimer(2000)` initialiser and its `= 1000` re-arm.
const PATRON_EMOTE_FIRST_MS: u32 = 2_000;
const PATRON_EMOTE_MS: u32 = 1_000;
/// The patrons' lines when Rocknot's rampage shatters the keg. upstream: `SAY_PISSED_PATRON_1..3`.
const SAY_PISSED_PATRON_1: i32 = -1_230_037;
const SAY_PISSED_PATRON_2: i32 = -1_230_038;
const SAY_PISSED_PATRON_3: i32 = -1_230_039;
/// Only patrons this close (2D) to the shattered keg, and not on the floor below it, react.
/// upstream: `IsWithinDist2d(pGo->GetPositionX(), pGo->GetPositionY(), 18.0f)` and
/// `GetPositionZ() > pGo->GetPositionZ() - 1`.
const PISSED_PATRON_RANGE: f32 = 18.0;
/// Rocknot's parting line as the bar riots. upstream: `SAY_ROCKNOT_DESPAWN`.
const SAY_ROCKNOT_DESPAWN: i32 = -1_230_047;
/// Nagmara's exit. upstream: `SPELL_NAGMARA_VANISH`.
const SPELL_NAGMARA_VANISH: u32 = 15_341;
/// Stolen ale mugs / roasted boars that tip Plugger from warning into attacking. upstream: the
/// `m_uiStolenAles == 3` check.
const STOLEN_ALES_TO_AGGRO: u32 = 3;

/// The Grim Guzzler bar-patrol slot: killing Ribbly (or Phalanx's delayed call) sends a guard in to
/// investigate the disturbance. upstream: `TYPE_BAR`.
const TYPE_BAR: u32 = 11;
/// Ribbly Screwspigot, the Grim Guzzler patron whose murder summons the patrol. upstream:
/// `NPC_RIBBLY_SCREWSPIGGOT`.
const NPC_RIBBLY_SCREWSPIGGOT: u32 = 9543;
/// The patrol that marches in: one Fireguard Destroyer (the speaker, [`NPC_FIREGUARD_DESTROYER`])
/// and two Anvilrage Officers. upstream: `NPC_ANVILRAGE_OFFICER` and `aBarPatrolId`.
const NPC_ANVILRAGE_OFFICER: u32 = 8895;
const BAR_PATROL_IDS: [u32; 3] = [
    NPC_FIREGUARD_DESTROYER,
    NPC_ANVILRAGE_OFFICER,
    NPC_ANVILRAGE_OFFICER,
];
/// The Grim Guzzler door the patrol comes through (opened once, then left). upstream: `GO_BAR_DOOR`.
const GO_BAR_DOOR: u32 = 170_571;
/// The Fireguard's two challenges as the patrol enters. upstream: `YELL_PATROL_1` / `YELL_PATROL_2`.
const YELL_PATROL_1: i32 = -1_230_048;
const YELL_PATROL_2: i32 = -1_230_049;
/// Where the patrol is summoned (behind the bar door) and where it then walks (into the Guzzler).
/// upstream: `aBarPatrolPositions[0]` / `[1]` (the 2-yard `GetRandomPoint` jitter is cosmetic and
/// dropped — a fixed point keeps the summons from needing live RNG).
const BAR_PATROL_SPAWN: Position = Position {
    map: 230,
    zone: 0,
    x: 872.7059,
    y: -232.5491,
    z: -43.7525,
    orientation: 2.069_044,
};
const BAR_PATROL_DEST: (f32, f32, f32) = (865.5645, -219.7471, -43.7033);
/// How close to [`BAR_PATROL_SPAWN`] a fresh `NPC_FIREGUARD_DESTROYER` / `NPC_ANVILRAGE_OFFICER` must
/// be (while the bar event runs) to be counted as a patrol summon rather than one of the 45 static
/// Fireguards / 20 arena Officers placed across the instance.
const BAR_PATROL_SPAWN_RADIUS: f32 = 5.0;
/// The patrol's two pauses: walk in for 4 s, then the Fireguard's two yells 2 s apart. upstream:
/// `m_uiPatrolTimer` (4000, then 2000).
const PATROL_STEP1_MS: u32 = 4_000;
const PATROL_STEP2_MS: u32 = 2_000;

/// The four Relic Vault constructs (locked inert until the coffers open) and the wraith they guard.
/// upstream: `NPC_WARBRINGER_CONST` / `NPC_WATCHER_DOOMGRIP`.
const NPC_WARBRINGER_CONST: u32 = 8905;
const NPC_WATCHER_DOOMGRIP: u32 = 9476;
/// Opening all twelve Relic Coffer Doors wakes the constructs and summons Doomgrip. upstream:
/// `MAX_RELIC_DOORS`.
const MAX_RELIC_DOORS: u32 = 12;
/// `UNIT_FLAG_UNINTERACTIBLE` — holds a vault construct inert (the aggro scan skips it) until the
/// coffers free it. upstream: the Stoned aura's inert state, modelled with the flag the engine's
/// aggro scan actually gates on (our `SPELL_STONED` is a cosmetic dummy, as in Uldaman).
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// The Relic Vault centre: the constructs stand here (within `VAULT_RADIUS`) and Doomgrip is summoned
/// here. upstream: `aVaultPositions`.
const VAULT_CENTER: (f32, f32, f32) = (821.905, -338.382, -50.134);
const VAULT_RADIUS: f32 = 20.0;
/// Where Doomgrip is summoned. upstream: `aVaultPositions` (orientation included).
const VAULT_DOOMGRIP_SPAWN: Position = Position {
    map: 230,
    zone: 0,
    x: 821.905,
    y: -338.382,
    z: -50.134,
    orientation: 3.787_36,
};

/// Magmus's warning as the Lyceum opens onto the Iron Hall. upstream: `YELL_MAGMUS_INTRO`.
const YELL_MAGMUS_INTRO: i32 = -1_230_070;
/// Shadowforge Senators in the Throne Room. upstream: `NPC_SHADOWFORGE_SENATOR`.
const NPC_SHADOWFORGE_SENATOR: u32 = 8904;
/// Emperor Dagran's gloats as his senators fall around him. upstream: `YELL_SENATOR_1..4`.
const YELL_SENATOR: [i32; 4] = [-1_230_060, -1_230_061, -1_230_062, -1_230_063];
/// A 30 s gate so a flurry of senator deaths does not spam Dagran's yells. upstream: `m_uiDagranTimer`.
const DAGRAN_YELL_COOLDOWN_MS: u32 = 30_000;

/// upstream: `instance_blackrock_depths` (`InstanceData` for map 230). BRD is a fresh-per-entry
/// 5-man, so no state is persisted (like Scholomance / Zul'Farrak / Uldaman).
#[derive(Default)]
pub struct InstanceBlackrockDepths {
    /// Per-slot encounter state (index `kind - 1`). upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// The seven Tomb dwarves' guids, indexed as [`TOMB_DWARVES`]. upstream: `m_npcEntryGuidStore`.
    dwarf_guids: [Option<ObjectGuid>; 7],
    /// How many Tomb dwarves have been woken (the next to wake is `TOMB_DWARVES[dwarf_round]`).
    /// upstream: `m_uiDwarfRound`.
    dwarf_round: usize,
    /// Counts down to waking the next dwarf while the gauntlet runs (0 = idle). upstream:
    /// `m_uiDwarfFightTimer`.
    dwarf_fight_ms: u32,
    /// The Grim Guzzler patrons, turned hostile when Plugger dies. upstream: `m_sBarPatronNpcGuids`.
    bar_patrons: Vec<ObjectGuid>,
    /// Where each patron stands (they keep their stools until the riot), for the keg-range test of
    /// the pissed reaction. upstream: the live `pPatron->GetPosition*()` reads.
    patron_positions: Vec<(ObjectGuid, Position)>,
    /// Where Rocknot's keg stands. upstream: `GetSingleGameObjectFromStorage(GO_BAR_KEG_SHOT)`.
    bar_keg: Option<Position>,
    /// Time to the next idle-emote beat; `None` before the first one. upstream:
    /// `m_uiPatronEmoteTimer`.
    patron_emote_ms: Option<u32>,
    /// Private Rocknot and Mistress Nagmara, who leave when the bar riots. upstream:
    /// `m_npcEntryGuidStore[NPC_PRIVATE_ROCKNOT / NPC_MISTRESS_NAGMARA]`.
    rocknot: Option<ObjectGuid>,
    nagmara: Option<ObjectGuid>,
    /// The arena crowd in the stands, turned neutral when the Ring of Law is won. upstream:
    /// `m_sArenaCrowdNpcGuids`.
    arena_crowd: Vec<ObjectGuid>,
    /// Ale mugs / boars stolen from the bar; the third tips Plugger into attacking. upstream:
    /// `m_uiStolenAles`.
    stolen_ales: u32,
    /// The Relic Vault constructs (held inert) + Doomgrip once summoned; cleared when all die.
    /// upstream: `m_sVaultNpcGuids`.
    vault_npcs: Vec<ObjectGuid>,
    /// Relic Coffer Doors opened; the twelfth wakes the vault. upstream: `m_uiCofferDoorsOpened`.
    coffer_doors_opened: u32,
    /// Cooldown gating Dagran's senator-death gloats (0 = ready). upstream: `m_uiDagranTimer`.
    dagran_yell_ms: u32,
    /// Phalanx, the golem guard who marches to bar the Grim Guzzler door when Plugger dies. upstream:
    /// `m_npcEntryGuidStore[NPC_PHALANX]`.
    phalanx: Option<ObjectGuid>,
    /// Whether the Grim Guzzler door has already been swung open (so the patrol opens it at most
    /// once). upstream: `m_bIsBarDoorOpen`.
    bar_door_open: bool,
    /// Ales handed to Private Rocknot; the third tips him into smashing the keg. upstream:
    /// `m_uiBarAleCount`.
    bar_ale_count: u32,
    /// Thunderbrew kegs smashed; the third summons Hurley and his cronies. upstream:
    /// `m_uiBrokenKegs`.
    bar_kegs_broken: u32,
    /// The bar patrol's Fireguard Destroyer, who delivers both challenges. upstream: the
    /// `NPC_FIREGUARD_DESTROYER` scan over `m_sBarPatrolGuids`.
    fireguard: Option<ObjectGuid>,
    /// Counts down between the patrol's steps (0 = idle): summon → 4 s → yell 1 → 2 s → yell 2.
    /// upstream: `m_uiPatrolTimer`.
    bar_patrol_ms: u32,
    /// Door effects queued for the map. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

impl InstanceBlackrockDepths {
    fn slot(&self, kind: u32) -> u32 {
        kind.checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.encounter.get(i).copied())
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn store_slot(&mut self, kind: u32, value: u32) {
        if let Some(slot) = kind
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.encounter.get_mut(i))
        {
            *slot = value;
        }
    }

    /// About one patron in twenty-five laughs, cheers or exclaims on each beat — none once the bar
    /// event is over. upstream: `HandleBarPatrons(PATRON_EMOTE)` (`if (urand(0, 100) < 4)` per
    /// patron, `HandleEmote(aPatronsEmotes[urand(0, 5)])`).
    fn patrons_emote(&mut self) {
        if self.slot(TYPE_PLUGGER) == ENCOUNTER_DONE {
            return;
        }
        let mut rng = rand::rng();
        for &guid in &self.bar_patrons {
            if rng.random_range(0..=100_u32) < 4
                && let Some(&emote) = PATRON_EMOTES.choose(&mut rng)
            {
                self.pending
                    .push(MapEffect::CreatureEmoteGuid { guid, emote });
            }
        }
    }

    /// The patrons standing by the keg Rocknot shatters (within 18 yards 2D, and not on the floor
    /// below) shout at him: line 1 twice as often as line 2, line 3 least. upstream:
    /// `HandleBarPatrons(PATRON_PISSED)` (`switch (urand(0, 4))`: 0 → line 3, 1-2 → line 2, else
    /// line 1).
    fn patrons_pissed(&mut self) {
        let Some(keg) = self.bar_keg else {
            return;
        };
        let mut rng = rand::rng();
        for &(guid, at) in &self.patron_positions {
            if at.z > keg.z - 1.0 && (at.x - keg.x).hypot(at.y - keg.y) <= PISSED_PATRON_RANGE {
                let text_id = match rng.random_range(0..=4_u32) {
                    0 => SAY_PISSED_PATRON_3,
                    1 | 2 => SAY_PISSED_PATRON_2,
                    _ => SAY_PISSED_PATRON_1,
                };
                self.pending
                    .push(MapEffect::MonsterScriptTextGuid { guid, text_id });
            }
        }
    }

    /// Plugger is dead and the bar riots: every patron turns Dark Iron, stands up, drops what it
    /// was doing and mills about its stool; Rocknot leaves with a parting line and Nagmara vanishes.
    /// upstream: `HandleBarPatrons(PATRON_HOSTILE)` — `SetFactionTemporary`, `SetStandState(STAND)`,
    /// `HandleEmote(EMOTE_ONESHOT_NONE)`, `MoveRandomAroundPoint(..., 2.0f)`, then Rocknot's
    /// `SAY_ROCKNOT_DESPAWN` + `ForcedDespawn` and Nagmara's `SPELL_NAGMARA_VANISH` + `ForcedDespawn`.
    fn patrons_hostile(&mut self) {
        for &guid in &self.bar_patrons {
            self.pending.push(MapEffect::SetCreatureFactionTemporary {
                guid,
                faction: FACTION_DARK_IRON,
                flags: TEMPFACTION_RESTORE_RESPAWN,
            });
            self.pending.push(MapEffect::SetCreatureStandState {
                guid,
                state: STAND_STATE_STAND,
            });
            self.pending.push(MapEffect::SetCreatureEmoteState {
                guid,
                emote_state: 0,
            });
            self.pending
                .push(MapEffect::CreatureWanderAround { guid, radius: 2.0 });
        }
        if let Some(rocknot) = self.rocknot {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: rocknot,
                text_id: SAY_ROCKNOT_DESPAWN,
            });
            self.pending.push(MapEffect::ForcedDespawnCreature(rocknot));
        }
        if let Some(nagmara) = self.nagmara {
            self.pending.push(MapEffect::CreatureCastSpellTriggered {
                caster: nagmara,
                target: nagmara,
                spell: SPELL_NAGMARA_VANISH,
            });
            self.pending.push(MapEffect::ForcedDespawnCreature(nagmara));
        }
    }

    /// Wakes the next Tomb dwarf hostile and re-arms the 30 s clock. upstream: `DoCallNextDwarf`.
    fn call_next_dwarf(&mut self) {
        if let Some(&Some(dwarf)) = self.dwarf_guids.get(self.dwarf_round) {
            // upstream: `SetFactionTemporary(FACTION_DWARF_HOSTILE, TEMPFACTION_RESTORE_RESPAWN |
            // TEMPFACTION_RESTORE_REACH_HOME)` — a wipe sends him home friendly again.
            self.pending.push(MapEffect::EngageCreature {
                guid: dwarf,
                faction: FACTION_DWARF_HOSTILE,
                flags: TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_RESTORE_REACH_HOME,
            });
        }
        self.dwarf_fight_ms = DWARF_FIGHT_MS;
        self.dwarf_round += 1;
    }

    /// Drives the Grim Guzzler patrol's three beats. upstream: `HandleBarPatrol`. Step 0 (from
    /// `SetData(TYPE_BAR, IN_PROGRESS)`) opens the bar door once and summons the guards behind it
    /// (the summons are matched and marched into the Guzzler in [`on_creature_create`]); steps 1 and
    /// 2 (from the timer) are the Fireguard's two challenges, ending with the bar event DONE.
    ///
    /// [`on_creature_create`]: MapScript::on_creature_create
    fn handle_bar_patrol(&mut self, step: u8) {
        if self.slot(TYPE_BAR) == ENCOUNTER_DONE {
            return; // upstream: the `GetData(TYPE_BAR) == DONE` guard.
        }
        match step {
            0 => {
                if !self.bar_door_open {
                    self.pending.push(MapEffect::UseDoorOrButton(GO_BAR_DOOR));
                    self.bar_door_open = true;
                }
                for &entry in &BAR_PATROL_IDS {
                    self.pending.push(MapEffect::SummonCreatureAt {
                        entry,
                        position: BAR_PATROL_SPAWN,
                        despawn_ms: 0,
                    });
                }
                self.bar_patrol_ms = PATROL_STEP1_MS;
            }
            1 => {
                if let Some(fireguard) = self.fireguard {
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: fireguard,
                        text_id: YELL_PATROL_1,
                    });
                }
                // SPECIAL is a transient marker that the next timer tick is the closing yell.
                self.store_slot(TYPE_BAR, ENCOUNTER_SPECIAL);
                self.bar_patrol_ms = PATROL_STEP2_MS;
            }
            2 => {
                if let Some(fireguard) = self.fireguard {
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: fireguard,
                        text_id: YELL_PATROL_2,
                    });
                }
                self.store_slot(TYPE_BAR, ENCOUNTER_DONE);
                self.bar_patrol_ms = 0;
            }
            _ => {}
        }
    }
}

impl MapScript for InstanceBlackrockDepths {
    // A per-slot dispatcher mirroring upstream's big `SetData` switch; it grows by one branch per
    // ported sub-event (Flamelash runes, Tomb gauntlet, Plugger bar, Relic Vault).
    #[expect(clippy::too_many_lines)]
    fn set_data(&mut self, kind: u32, value: u32) {
        // The Ring of Law: store the slot (incl. the banner-pending marker the trigger reads), and on
        // completion respawn the spoils chest only when the gladiator variant (SPECIAL) was run.
        // A normal win turns the arena crowd neutral. upstream: the `case TYPE_RING_OF_LAW` arm.
        if kind == TYPE_RING_OF_LAW {
            let was_special = self.slot(kind) == ENCOUNTER_SPECIAL;
            self.store_slot(kind, value);
            if value == ENCOUNTER_DONE && was_special {
                // upstream: `DoRespawnGameObject(GO_ARENA_SPOILS, HOUR)`.
                self.pending.push(MapEffect::RespawnGameObject {
                    entry: GO_ARENA_SPOILS,
                    despawn_secs: 3_600,
                });
            } else if value == ENCOUNTER_DONE {
                let crowd: Vec<MapEffect> = self
                    .arena_crowd
                    .iter()
                    .map(|&guid| MapEffect::SetCreatureFactionTemporary {
                        guid,
                        faction: FACTION_ARENA_NEUTRAL,
                        flags: TEMPFACTION_RESTORE_RESPAWN,
                    })
                    .collect();
                self.pending.extend(crowd);
            }
            return;
        }
        // Private Rocknot's ale tally: each SPECIAL is one more ale handed over (counted, not stored —
        // `get_data` reports SPECIAL once three are in); his keg-smash DONE swings the back door open
        // and rouses Phalanx, the bar's bouncer, and the patrons near the keg shout at him. upstream:
        // the `case TYPE_ROCKNOT` arm + the AI's bar-react Phalanx start.
        if kind == TYPE_ROCKNOT {
            match value {
                ENCOUNTER_SPECIAL => self.bar_ale_count += 1,
                ENCOUNTER_DONE => {
                    // upstream: `HandleBarPatrons(PATRON_PISSED)` then `SetBarDoorIsOpen()`.
                    self.patrons_pissed();
                    self.bar_door_open = true;
                    if let Some(phalanx) = self.phalanx {
                        // upstream: `Start(false, nullptr, nullptr, true)` — instant respawn.
                        self.pending.push(MapEffect::StartEscort {
                            guid: phalanx,
                            pathid: 0,
                            start: EscortStart::WALK_INSTANT_RESPAWN,
                        });
                    }
                    self.store_slot(TYPE_ROCKNOT, ENCOUNTER_DONE);
                }
                _ => self.store_slot(TYPE_ROCKNOT, value),
            }
            return;
        }
        // Rocknot's keg-smash GO latches (script-local pseudo-kinds; nothing is stored). The AI
        // routes them here because the instance owns the bar-door latch and can queue held GO
        // states. upstream: `npc_rocknotAI`'s `DoGo(...)` calls + the
        // `GetBarDoorIsOpen`/`SetBarDoorIsOpen` accessor pair.
        if kind == DATA_ROCKNOT_SMASH_KEG {
            // The big keg latches shattered. upstream: `DoGo(GO_BAR_KEG_SHOT, GO_STATE_ACTIVE)`.
            self.pending.push(MapEffect::SetDoorOpen {
                entry: GO_BAR_KEG_SHOT,
                open: true,
            });
            return;
        }
        if kind == DATA_ROCKNOT_BREAK_DOOR {
            // The blast wrecks the back door (its broken ACTIVE_ALTERNATIVE visual) only if
            // nothing already swung it open; the keg trap springs either way. The door is *not*
            // marked open here — upstream defers `SetBarDoorIsOpen` to the `TYPE_ROCKNOT` `DONE`
            // arm 5 s later. upstream: the `m_uiBreakDoorTimer` arm.
            if !self.bar_door_open {
                self.pending.push(MapEffect::BlowDoorOpen(GO_BAR_DOOR));
            }
            self.pending.push(MapEffect::SetDoorOpen {
                entry: GO_BAR_KEG_TRAP,
                open: true,
            });
            return;
        }
        if kind == DATA_ROCKNOT_OPEN_BAR_DOOR {
            // Rocknot leads Nagmara out the back (WP17): open the bar door if it is still closed.
            // upstream: `WaypointReached` case 17.
            if !self.bar_door_open {
                self.pending.push(MapEffect::UseDoorOrButton(GO_BAR_DOOR));
                self.bar_door_open = true;
            }
            return;
        }
        // Hurley's keg tally: each SPECIAL is one smashed keg (counted, not stored); the third storms
        // Hurley + his cronies in from the back (held immune until Hurley turns the brawl live at the
        // keg room — see his AI). upstream: the `case TYPE_HURLEY` arm.
        if kind == TYPE_HURLEY {
            if value == ENCOUNTER_SPECIAL {
                self.bar_kegs_broken += 1;
                if self.bar_kegs_broken == HURLEY_KEGS_TO_SPAWN {
                    self.pending.push(MapEffect::SummonCreatureAt {
                        entry: NPC_HURLEY_BLACKBREATH,
                        position: HURLEY_SPAWN,
                        despawn_ms: 0,
                    });
                    for i in 0..MAX_HURLEY_CRONIES {
                        // Scatter the cronies a little around Hurley's spot. upstream: `GetRandomPoint(…, 2)`.
                        #[expect(clippy::cast_precision_loss)]
                        let offset = i as f32 - 1.0;
                        self.pending.push(MapEffect::SummonCreatureAt {
                            entry: NPC_BLACKBREATH_CRONY,
                            position: Position {
                                x: HURLEY_SPAWN.x + offset,
                                y: HURLEY_SPAWN.y + offset,
                                ..HURLEY_SPAWN
                            },
                            despawn_ms: 0,
                        });
                    }
                    self.store_slot(TYPE_HURLEY, ENCOUNTER_IN_PROGRESS);
                }
            } else {
                self.store_slot(TYPE_HURLEY, value);
            }
            return;
        }
        // Ambassador Flamelash toggles the seven dwarf runes on each state change, and is not stored.
        // upstream: the `case TYPE_FLAMELASH` early-return.
        if kind == TYPE_FLAMELASH {
            for rune in GO_DWARFRUNE_A01..=GO_DWARFRUNE_G01 {
                self.pending.push(MapEffect::UseDoorOrButton(rune));
            }
            return;
        }
        // The Tomb of the Seven dwarf gauntlet: seal the combat door and call the first dwarf on the
        // challenge, reopen + reset the dwarves on a wipe, open the exit on completion. upstream: the
        // `case TYPE_TOMB_OF_SEVEN` arm (skip-if-same, then the IN_PROGRESS/FAIL/DONE branches).
        if kind == TYPE_TOMB_OF_SEVEN {
            if self.slot(kind) == value {
                return; // upstream: "Don't set the same data twice".
            }
            self.store_slot(kind, value);
            match value {
                ENCOUNTER_IN_PROGRESS => {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_TOMB_ENTER,
                        open: false,
                    });
                    self.call_next_dwarf();
                }
                ENCOUNTER_FAIL => {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_TOMB_ENTER,
                        open: true,
                    });
                    // upstream: `if (!pDwarf->IsAlive()) pDwarf->Respawn();` — the engine's
                    // `RespawnCreature` is `Creature::Respawn`, a no-op on a living dwarf, so the
                    // ones still evading home walk there and get their faction back on arrival.
                    for dwarf in self.dwarf_guids.into_iter().flatten() {
                        self.pending.push(MapEffect::RespawnCreature(dwarf));
                    }
                    self.dwarf_round = 0;
                    self.dwarf_fight_ms = 0;
                }
                ENCOUNTER_DONE => {
                    self.pending.push(MapEffect::SetDoorOpen {
                        entry: GO_TOMB_ENTER,
                        open: true,
                    });
                    self.pending.push(MapEffect::UseDoorOrButton(GO_TOMB_EXIT));
                    // The dwarves' hoard stands for the hour. upstream:
                    // `DoRespawnGameObject(GO_CHEST_SEVEN, HOUR)`.
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_CHEST_SEVEN,
                        despawn_secs: 3_600,
                    });
                }
                _ => {}
            }
            return;
        }
        // The Grim Guzzler ale theft: each stolen mug is a SPECIAL; the third tips Plugger from
        // warning into attacking (the slot becomes IN_PROGRESS). upstream: the `case TYPE_PLUGGER` arm.
        if kind == TYPE_PLUGGER {
            if value == ENCOUNTER_SPECIAL {
                self.stolen_ales += 1;
                let stored = if self.stolen_ales >= STOLEN_ALES_TO_AGGRO {
                    ENCOUNTER_IN_PROGRESS
                } else {
                    ENCOUNTER_SPECIAL
                };
                self.store_slot(TYPE_PLUGGER, stored);
            } else {
                self.store_slot(TYPE_PLUGGER, value);
            }
            return;
        }
        // The Grim Guzzler bar patrol: raising the slot IN_PROGRESS summons the patrol; the rest of
        // the state machine (SPECIAL → DONE) runs off the timer. upstream: the `case TYPE_BAR` arm.
        if kind == TYPE_BAR {
            if value == ENCOUNTER_IN_PROGRESS {
                self.handle_bar_patrol(0);
            }
            self.store_slot(TYPE_BAR, value);
            return;
        }
        // The Relic Vault: each opened coffer door is a SPECIAL; the twelfth wakes the constructs and
        // summons Watcher Doomgrip. SPECIAL itself is not stored (upstream returns). upstream: the
        // `case TYPE_VAULT` SPECIAL arm (the DONE arm — opening the Secret Door — falls through below).
        if kind == TYPE_VAULT && value == ENCOUNTER_SPECIAL {
            self.coffer_doors_opened += 1;
            if self.coffer_doors_opened >= MAX_RELIC_DOORS {
                self.store_slot(TYPE_VAULT, ENCOUNTER_IN_PROGRESS);
                let wake: Vec<MapEffect> = self
                    .vault_npcs
                    .iter()
                    .map(|&guid| MapEffect::SetCreatureUnitFlag {
                        guid,
                        flag: UNIT_FLAG_UNINTERACTIBLE,
                        on: false,
                    })
                    .collect();
                self.pending.extend(wake);
                self.pending.push(MapEffect::SummonCreatureAt {
                    entry: NPC_WATCHER_DOOMGRIP,
                    position: VAULT_DOOMGRIP_SPAWN,
                    despawn_ms: 0,
                });
            }
            return;
        }
        // The Iron Hall: pulling Magmus rouses the stone guardians (they read this slot) and opens
        // the golem-room doors; once started it never resets (FAIL keeps them open), and his death
        // also opens the throne room. upstream: the `case TYPE_IRON_HALL` arm — every state opens the
        // golem doors, DONE additionally opens the throne.
        if kind == TYPE_IRON_HALL {
            self.pending
                .push(MapEffect::UseDoorOrButton(GO_GOLEM_ROOM_N));
            self.pending
                .push(MapEffect::UseDoorOrButton(GO_GOLEM_ROOM_S));
            if value == ENCOUNTER_DONE {
                self.pending
                    .push(MapEffect::UseDoorOrButton(GO_THRONE_ROOM));
            }
            self.store_slot(TYPE_IRON_HALL, value);
            return;
        }
        // Store the slot (1-based); ignore out-of-range types.
        if kind
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .is_none_or(|i| i >= MAX_ENCOUNTER)
        {
            return;
        }
        self.store_slot(kind, value);
        // The straightforward door-on-completion arms. upstream: the `DONE` arms of `SetData` (the
        // Iron Hall / Tomb-of-Seven / bar in-fight door arms are handled in their own branches above).
        if value == ENCOUNTER_DONE {
            match kind {
                TYPE_VAULT => {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_SECRET_DOOR));
                    // The vault's completion also unlocks the Secret Safe itself. upstream:
                    // the `TYPE_VAULT` DONE arm's
                    // `DoToggleGameObjectFlags(GO_SECRET_SAFE, GO_FLAG_NO_INTERACT, false)`.
                    self.pending.push(MapEffect::SetGameObjectFlag {
                        entry: GO_SECRET_SAFE,
                        flag: GO_FLAG_NO_INTERACT,
                        on: false,
                    });
                }
                TYPE_LYCEUM => {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_GOLEM_ROOM_N));
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_GOLEM_ROOM_S));
                    // Magmus warns the intruders off as his hall opens. upstream: the Lyceum DONE yell.
                    self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_MAGMUS,
                        text_id: YELL_MAGMUS_INTRO,
                    });
                }
                _ => {}
            }
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        // Rocknot reports SPECIAL once three ales are in (while his event runs) — the cue for him to
        // lurch off and smash the keg. upstream: the `case TYPE_ROCKNOT` GetData arm.
        if kind == TYPE_ROCKNOT
            && self.slot(TYPE_ROCKNOT) == ENCOUNTER_IN_PROGRESS
            && self.bar_ale_count == ROCKNOT_ALES_TO_SMASH
        {
            return ENCOUNTER_SPECIAL;
        }
        self.slot(kind)
    }

    fn on_area_trigger(&mut self, trigger: u32, player: AreaTriggerPlayer) {
        // Tripping the arena trigger summons High Justice Grimstone and starts the Ring of Law (once).
        // upstream: `AreaTrigger_at_ring_of_law` — gated on the event not already running/finished.
        if trigger != AT_RING_OF_LAW {
            return;
        }
        let state = self.slot(TYPE_RING_OF_LAW);
        if matches!(
            state,
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE | ENCOUNTER_SPECIAL
        ) {
            return;
        }
        // A GM never starts it; a dead player does — the script has no alive check.
        // upstream: `if (pPlayer->IsGameMaster()) return false;`.
        if player.game_master {
            return;
        }
        // A banner primed before entry runs the gladiator variant (SPECIAL); otherwise the normal
        // boss event. upstream: `SetData(..., GetData(...) == DATA_BANNER_BEFORE_EVENT ? SPECIAL : …)`.
        let started = if state == DATA_BANNER_BEFORE_EVENT {
            ENCOUNTER_SPECIAL
        } else {
            ENCOUNTER_IN_PROGRESS
        };
        self.store_slot(TYPE_RING_OF_LAW, started);
        self.pending.push(MapEffect::SummonCreatureAt {
            entry: NPC_GRIMSTONE,
            position: GRIMSTONE_SPAWN,
            despawn_ms: 0,
        });
    }

    fn on_object_create_at(&mut self, entry: u32, _guid: ObjectGuid, position: Position) {
        // upstream: OnObjectCreate storing `GO_BAR_KEG_SHOT` for the pissed-patron range test.
        if entry == GO_BAR_KEG_SHOT {
            self.bar_keg = Some(position);
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // Remember each Tomb dwarf so the gauntlet can wake them in order. upstream: OnCreatureCreate
        // → `m_npcEntryGuidStore`.
        if let Some(idx) = TOMB_DWARVES.iter().position(|&dwarf| dwarf == entry)
            && let Some(slot) = self.dwarf_guids.get_mut(idx)
        {
            *slot = Some(guid);
        }
        // Remember the Grim Guzzler patrons so they can rise hostile when Plugger dies. upstream:
        // OnCreatureCreate → `m_sBarPatronNpcGuids`.
        if BAR_PATRONS.contains(&entry) {
            self.bar_patrons.push(guid);
            self.patron_positions.push((guid, position));
            // upstream: `if (m_auiEncounter[11] == DONE) { SetFactionTemporary(FACTION_DARK_IRON,
            // TEMPFACTION_RESTORE_RESPAWN); SetStandState(UNIT_STAND_STATE_STAND); }`.
            if self.slot(TYPE_PLUGGER) == ENCOUNTER_DONE {
                self.pending.push(MapEffect::SetCreatureFactionTemporary {
                    guid,
                    faction: FACTION_DARK_IRON,
                    flags: TEMPFACTION_RESTORE_RESPAWN,
                });
                self.pending.push(MapEffect::SetCreatureStandState {
                    guid,
                    state: STAND_STATE_STAND,
                });
            }
        }
        // Rocknot and Nagmara are gone for good once the bar has rioted; otherwise remembered so the
        // riot can send them off. upstream: OnCreatureCreate's `NPC_PRIVATE_ROCKNOT` /
        // `NPC_MISTRESS_NAGMARA` arm.
        if entry == NPC_PRIVATE_ROCKNOT || entry == NPC_MISTRESS_NAGMARA {
            if self.slot(TYPE_PLUGGER) == ENCOUNTER_DONE {
                self.pending.push(MapEffect::ForcedDespawnCreature(guid));
            } else if entry == NPC_PRIVATE_ROCKNOT {
                self.rocknot = Some(guid);
            } else {
                self.nagmara = Some(guid);
            }
        }
        // The arena's crowd — only the spawns standing inside the stands' cylinder. Once the Ring of
        // Law is won they turn neutral. upstream: OnCreatureCreate's arena-crowd arm
        // (`m_sArenaCrowdNpcGuids`, `aArenaCrowdVolume`).
        if ARENA_CROWD.contains(&entry) && in_arena_crowd_volume(position) {
            self.arena_crowd.push(guid);
            if self.slot(TYPE_RING_OF_LAW) == ENCOUNTER_DONE {
                self.pending.push(MapEffect::SetCreatureFactionTemporary {
                    guid,
                    faction: FACTION_ARENA_NEUTRAL,
                    flags: TEMPFACTION_RESTORE_RESPAWN,
                });
            }
        }
        if entry == NPC_PHALANX {
            self.phalanx = Some(guid);
        }
        // Hurley and his cronies storm in untargetable; the cronies also ignore NPCs until the brawl
        // goes live. upstream: the summon's `SetImmuneToPlayer`/`SetImmuneToNPC`.
        if self.slot(TYPE_HURLEY) == ENCOUNTER_IN_PROGRESS {
            match entry {
                NPC_HURLEY_BLACKBREATH => self.pending.push(MapEffect::SetCreatureUnitFlag {
                    guid,
                    flag: UNIT_FLAG_IMMUNE_TO_PLAYER,
                    on: true,
                }),
                NPC_BLACKBREATH_CRONY => {
                    // upstream: `pSummoned->SetWalk(false)` + `SetImmuneToNPC(true)` +
                    // `SetImmuneToPlayer(true)`.
                    self.pending
                        .push(MapEffect::SetCreatureWalk { guid, walk: false });
                    self.pending.push(MapEffect::SetCreatureUnitFlag {
                        guid,
                        flag: UNIT_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC,
                        on: true,
                    });
                }
                _ => {}
            }
        }
        // A fresh patrol guard (summoned behind the bar door while the event runs): march it into the
        // Guzzler and remember the Fireguard so it can later deliver the challenges. The live-event +
        // spawn-point gate keeps the instance's 45 static Fireguards / 20 arena Officers out. upstream:
        // `HandleBarPatrol(0)`'s `SummonCreature` → `m_sBarPatrolGuids` insert → `MovePoint`.
        if self.slot(TYPE_BAR) == ENCOUNTER_IN_PROGRESS && BAR_PATROL_IDS.contains(&entry) {
            let dx = position.x - BAR_PATROL_SPAWN.x;
            let dy = position.y - BAR_PATROL_SPAWN.y;
            if dx * dx + dy * dy <= BAR_PATROL_SPAWN_RADIUS.powi(2) {
                if entry == NPC_FIREGUARD_DESTROYER {
                    self.fireguard = Some(guid);
                }
                self.pending.push(MapEffect::CreatureMoveToPoint {
                    guid,
                    x: BAR_PATROL_DEST.0,
                    y: BAR_PATROL_DEST.1,
                    z: BAR_PATROL_DEST.2,
                    point_id: 0,
                });
            }
        }
        // The four constructs standing in the Relic Vault are held inert until the coffers open;
        // Doomgrip (summoned later) joins the same set. upstream: OnCreatureCreate's vault arm
        // (`SPELL_STONED` cast + `m_sVaultNpcGuids`).
        if entry == NPC_WARBRINGER_CONST {
            let dx = position.x - VAULT_CENTER.0;
            let dy = position.y - VAULT_CENTER.1;
            if (position.z - VAULT_CENTER.2).abs() < 1.0
                && dx * dx + dy * dy <= VAULT_RADIUS.powi(2)
            {
                self.vault_npcs.push(guid);
                self.pending.push(MapEffect::SetCreatureUnitFlag {
                    guid,
                    flag: UNIT_FLAG_UNINTERACTIBLE,
                    on: true,
                });
            }
        } else if entry == NPC_WATCHER_DOOMGRIP {
            self.vault_npcs.push(guid);
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureDeath. Magmus completes the Iron Hall; Doomrel completes the Tomb; any
        // other Tomb dwarf dying calls the next one if it was the round's most-recently-woken dwarf.
        match entry {
            NPC_MAGMUS => self.set_data(TYPE_IRON_HALL, ENCOUNTER_DONE),
            NPC_DOOMREL => self.set_data(TYPE_TOMB_OF_SEVEN, ENCOUNTER_DONE),
            NPC_PLUGGER_SPAZZRING => {
                // Plugger's death turns the whole Grim Guzzler hostile (the event stays IN_PROGRESS,
                // not DONE — his death triggers the riot) and sends Phalanx marching to bar the door.
                // upstream: `boss_plugger`'s `JustDied` → activate Phalanx + `HandleBarPatrons(HOSTILE)`
                // + `SetData(TYPE_PLUGGER, IN_PROGRESS)`.
                self.store_slot(TYPE_PLUGGER, ENCOUNTER_IN_PROGRESS);
                self.patrons_hostile();
                if let Some(phalanx) = self.phalanx {
                    // upstream: `Start(false, nullptr, nullptr, true)` — instant respawn.
                    self.pending.push(MapEffect::StartEscort {
                        guid: phalanx,
                        pathid: 0,
                        start: EscortStart::WALK_INSTANT_RESPAWN,
                    });
                }
            }
            NPC_RIBBLY_SCREWSPIGGOT => {
                // Murdering Ribbly in the bar brings a guard in to investigate — unless the Guzzler
                // is already roused (the patrol is running/done, or Plugger's riot is under way).
                // upstream: OnCreatureDeath(NPC_RIBBLY_SCREWSPIGGOT) → `SetData(TYPE_BAR, IN_PROGRESS)`.
                let roused = |s| s == ENCOUNTER_IN_PROGRESS || s == ENCOUNTER_DONE;
                if !roused(self.slot(TYPE_BAR)) && !roused(self.slot(TYPE_PLUGGER)) {
                    self.set_data(TYPE_BAR, ENCOUNTER_IN_PROGRESS);
                }
            }
            NPC_SHADOWFORGE_SENATOR => {
                // Dagran gloats as a senator falls near him, gated to 30 s so a wipe of senators does
                // not spam it (the live-Dagran check is implicit: a dead Emperor speaks no line).
                // upstream: OnCreatureDeath(NPC_SHADOWFORGE_SENATOR) → a random Dagran yell.
                if self.dagran_yell_ms == 0 {
                    let line = *YELL_SENATOR
                        .choose(&mut rand::rng())
                        .unwrap_or(&YELL_SENATOR[0]);
                    self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_EMPEROR,
                        text_id: line,
                    });
                    self.dagran_yell_ms = DAGRAN_YELL_COOLDOWN_MS;
                }
            }
            NPC_OGRABISI | NPC_SHILL | NPC_CREST | NPC_JAZ
                if self.slot(TYPE_QUEST_JAIL_BREAK) == ENCOUNTER_IN_PROGRESS =>
            {
                // A Detention Block jailer fell; signal Windsor to resume past that cell. upstream:
                // OnCreatureDeath(jailer) → `SetData(TYPE_QUEST_JAIL_BREAK, SPECIAL)`.
                self.set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_SPECIAL);
            }
            NPC_WARBRINGER_CONST | NPC_WATCHER_DOOMGRIP
                if self.slot(TYPE_VAULT) == ENCOUNTER_IN_PROGRESS =>
            {
                // A vault guardian fell; clearing the last one opens the Secret Door. upstream: the
                // `m_sVaultNpcGuids.empty()` → `SetData(TYPE_VAULT, DONE)` arm.
                self.vault_npcs.retain(|&g| g != guid);
                if self.vault_npcs.is_empty() {
                    self.set_data(TYPE_VAULT, ENCOUNTER_DONE);
                }
            }
            _ if self.slot(TYPE_TOMB_OF_SEVEN) == ENCOUNTER_IN_PROGRESS
                && self.dwarf_round > 0
                && TOMB_DWARVES.get(self.dwarf_round - 1) == Some(&entry) =>
            {
                self.call_next_dwarf();
            }
            _ => {}
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, _guid: ObjectGuid) {
        // Pulling Magmus rouses the Iron Hall: the slot leaves NOT_STARTED, so the Ironhand Guardians
        // shed their stone and start spewing flame. upstream: OnCreatureEnterCombat(NPC_MAGMUS) →
        // `SetData(TYPE_IRON_HALL, IN_PROGRESS)`.
        if entry == NPC_MAGMUS {
            self.set_data(TYPE_IRON_HALL, ENCOUNTER_IN_PROGRESS);
        }
    }

    fn on_creature_evade(&mut self, entry: u32, _guid: ObjectGuid) {
        // A wipe in the arena (a summoned combatant evading) fails the Ring of Law; Grimstone reads
        // the FAIL slot to reopen the gates and despawn. upstream: OnCreatureEvade(arena NPC) →
        // `SetData(TYPE_RING_OF_LAW, FAIL)`.
        if matches!(
            self.slot(TYPE_RING_OF_LAW),
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_SPECIAL
        ) && ARENA_NPCS.contains(&entry)
        {
            self.set_data(TYPE_RING_OF_LAW, ENCOUNTER_FAIL);
        }
        // A wipe during the gauntlet resets the Tomb of the Seven. upstream: OnCreatureEvade →
        // `SetData(TYPE_TOMB_OF_SEVEN, FAIL)`.
        if self.slot(TYPE_TOMB_OF_SEVEN) == ENCOUNTER_IN_PROGRESS && TOMB_DWARVES.contains(&entry) {
            self.set_data(TYPE_TOMB_OF_SEVEN, ENCOUNTER_FAIL);
        }
        // Magmus resetting fails the Iron Hall — but it stays out of NOT_STARTED, so the roused
        // guardians keep flaming. upstream: OnCreatureEvade(NPC_MAGMUS) → `SetData(…, FAIL)`.
        if entry == NPC_MAGMUS {
            self.set_data(TYPE_IRON_HALL, ENCOUNTER_FAIL);
        }
    }

    fn update(&mut self, diff: u32) {
        // Dagran's senator-gloat cooldown ticks down. upstream: the `m_uiDagranTimer` decrement.
        self.dagran_yell_ms = self.dagran_yell_ms.saturating_sub(diff);
        // Every second a few of the patrons laugh, cheer or exclaim. upstream: the
        // `m_uiPatronEmoteTimer` arm → `HandleBarPatrons(PATRON_EMOTE)`.
        let emote_ms = self.patron_emote_ms.unwrap_or(PATRON_EMOTE_FIRST_MS);
        if emote_ms <= diff {
            self.patrons_emote();
            self.patron_emote_ms = Some(PATRON_EMOTE_MS);
        } else {
            self.patron_emote_ms = Some(emote_ms - diff);
        }
        // The bar patrol's step timer: each expiry advances the Fireguard's challenge sequence by the
        // current slot state. upstream: the `m_uiPatrolTimer` arm of `Update`.
        if self.bar_patrol_ms > 0 {
            if self.bar_patrol_ms <= diff {
                match self.slot(TYPE_BAR) {
                    ENCOUNTER_IN_PROGRESS => self.handle_bar_patrol(1),
                    ENCOUNTER_SPECIAL => self.handle_bar_patrol(2),
                    // A finished/aborted event leaves no work; stop the timer rather than busy-loop.
                    _ => self.bar_patrol_ms = 0,
                }
            } else {
                self.bar_patrol_ms -= diff;
            }
        }
        // Wake a fresh dwarf every 30 s while the gauntlet runs and dwarves remain. upstream: the
        // `m_uiDwarfFightTimer` arm of `Update`.
        if self.dwarf_fight_ms == 0 {
            return;
        }
        if self.dwarf_fight_ms <= diff {
            if self.dwarf_round < TOMB_DWARVES.len() {
                self.call_next_dwarf();
            } else {
                self.dwarf_fight_ms = 0;
            }
        } else {
            self.dwarf_fight_ms -= diff;
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

// ── boss_doomrel (the Tomb of the Seven challenge gossip) ────────────────────────────────────────
// upstream: blackrock_depths.cpp `GossipHello_boss_doomrel` / `GossipSelect_boss_doomrel`. Doomrel has
// no combat AI of his own — he is the seventh Tomb dwarf, woken hostile by the instance gauntlet. His
// only script is the gossip that starts the event: while the Tomb is unstarted (or reset), he offers
// a challenge; accepting it sets the Tomb in progress, which wakes the dwarves one by one.

/// Doomrel's challenge gossip page + option. upstream: `GOSSIP_TEXT_ID_CHALLENGE` / `GOSSIP_ITEM_CHALLENGE`.
const GOSSIP_TEXT_ID_DOOMREL_CHALLENGE: u32 = 2601;
/// The challenge option row, as a `gossip_texts` id resolved per session locale.
const GOSSIP_OPTION_DOOMREL_CHALLENGE: i32 = -3_230_002;
/// His shout as the gauntlet begins. upstream: `SAY_DOOMREL_START_EVENT`.
const SAY_DOOMREL_START_EVENT: i32 = -1_230_003;

/// upstream: the `boss_doomrel` gossip script (no AI — combat is the default creature behaviour).
pub struct DoomrelAi;

impl CreatureScript for DoomrelAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // Offer the challenge only while the Tomb has not been started (or has reset). upstream: the
        // `GetData(TYPE_TOMB_OF_SEVEN) == NOT_STARTED || FAIL` guard before `ADD_GOSSIP_ITEM_ID`.
        let tomb = ctx.map_get_data(TYPE_TOMB_OF_SEVEN);
        let items: &[GossipRowId] = if tomb == ENCOUNTER_NOT_STARTED || tomb == ENCOUNTER_FAIL {
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_OPTION_DOOMREL_CHALLENGE,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu_ids(player, GOSSIP_TEXT_ID_DOOMREL_CHALLENGE, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // Accepting the challenge starts the gauntlet. upstream: `GOSSIP_ACTION_INFO_DEF + 1`.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        ctx.script_text(SAY_DOOMREL_START_EVENT, None);
        ctx.map_set_data(TYPE_TOMB_OF_SEVEN, ENCOUNTER_IN_PROGRESS);
    }
}

// ── boss_plugger_spazzring + the Grim Guzzler ale theft ──────────────────────────────────────────
// upstream: blackrock_depths.cpp `boss_plugger_spazzringAI` + `GOUse_go_bar_ale_mug`. Plugger keeps
// the Grim Guzzler bar; looting an ale mug / roasted boar warns him (a yell), and the third theft
// turns him hostile. In combat he is a warlock — Banish, Immolate, Shadow Bolt, Curse of Tongues —
// re-buffing Demon Armor and muttering out of combat; pickpocketing him also turns him hostile. His
// death triggers the bar riot (handled by the instance).

const SAY_PLUGGER_OOC: [i32; 4] = [-1_230_050, -1_230_051, -1_230_052, -1_230_053];
const YELL_PLUGGER_STOLEN: [i32; 3] = [-1_230_054, -1_230_055, -1_230_056];
const YELL_PLUGGER_AGGRO_1: i32 = -1_230_057;
const YELL_PLUGGER_AGGRO_2: i32 = -1_230_058;
const YELL_PLUGGER_PICKPOCKETED: i32 = -1_230_059;

const SPELL_BANISH: u32 = 8_994;
const SPELL_CURSE_OF_TONGUES: u32 = 13_338;
const SPELL_DEMON_ARMOR: u32 = 13_787;
const SPELL_IMMOLATE: u32 = 12_742;
const SPELL_PLUGGER_SHADOW_BOLT: u32 = 12_739;
const SPELL_PICKPOCKET: u32 = 921;

/// The two notify codes the ale-mug GO-use sends Plugger (sender = the thieving player). Local ids.
const EVENT_WARN_THIEF: u32 = 1;
const EVENT_ATTACK_THIEF: u32 = 2;
/// How far the ale mug reaches for the bar's keeper. upstream: the bar-local `GetSingleCreatureFromStorage`.
const BAR_RANGE: f32 = 100.0;

/// upstream: `boss_plugger_spazzringAI`.
#[expect(clippy::struct_field_names)]
pub struct PluggerAi {
    ooc_say_ms: u32,
    demon_armor_ms: u32,
    banish_ms: u32,
    immolate_ms: u32,
    shadow_bolt_ms: u32,
    curse_ms: u32,
    /// Counts down to his outrage after a pickpocket (0 = none pending). upstream: `m_uiPickpocketTimer`.
    pickpocket_ms: u32,
}

impl Default for PluggerAi {
    fn default() -> Self {
        PluggerAi {
            ooc_say_ms: 10_000,
            demon_armor_ms: 1_000,
            banish_ms: 0,
            immolate_ms: 0,
            shadow_bolt_ms: 0,
            curse_ms: 0,
            pickpocket_ms: 0,
        }
    }
}

impl CreatureScript for PluggerAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = PluggerAi::default();
    }

    fn aggro(&mut self, _ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        self.banish_ms = urand(8_000, 12_000);
        self.immolate_ms = urand(18_000, 20_000);
        self.shadow_bolt_ms = 1_000;
        self.curse_ms = 17_000;
    }

    fn spell_hit(&mut self, _ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // Pickpocketing the barkeep arms his delayed outrage. upstream: SpellHit (SPELL_PICKPOCKET).
        if spell == SPELL_PICKPOCKET && caster.is_player() {
            self.pickpocket_ms = 5_000;
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        match event {
            // A stolen mug: warn the thief. upstream: WarnThief (a random stolen-yell + face them).
            EVENT_WARN_THIEF => {
                let line = *YELL_PLUGGER_STOLEN
                    .choose(&mut rand::rng())
                    .unwrap_or(&YELL_PLUGGER_STOLEN[0]);
                ctx.script_text(line, None);
            }
            // The third theft: turn Dark Iron and fall on the thief. upstream: AttackThief.
            EVENT_ATTACK_THIEF => {
                let line = if rand::rng().random_range(0..2) == 0 {
                    YELL_PLUGGER_AGGRO_1
                } else {
                    YELL_PLUGGER_AGGRO_2
                };
                ctx.script_text(line, None);
                ctx.set_faction_temporary(FACTION_DARK_IRON, TEMPFACTION_RESTORE_RESPAWN);
                let me = ctx.me();
                ctx.start_attack(me, sender);
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if let Some(victim) = ctx.victim() {
            if self.banish_ms <= diff {
                if let Some(target) = ctx.random_attacker()
                    && ctx.cast(target, SPELL_BANISH)
                {
                    self.banish_ms = urand(26_000, 28_000);
                }
            } else {
                self.banish_ms -= diff;
            }
            if self.immolate_ms <= diff {
                if ctx.cast(victim, SPELL_IMMOLATE) {
                    self.immolate_ms = 25_000;
                }
            } else {
                self.immolate_ms -= diff;
            }
            if self.shadow_bolt_ms <= diff {
                if ctx.cast(victim, SPELL_PLUGGER_SHADOW_BOLT) {
                    self.shadow_bolt_ms = urand(3_600, 6_300);
                }
            } else {
                self.shadow_bolt_ms -= diff;
            }
            if self.curse_ms <= diff {
                if let Some(target) = ctx.random_mana_attacker()
                    && ctx.cast(target, SPELL_CURSE_OF_TONGUES)
                {
                    self.curse_ms = urand(19_000, 31_000);
                }
            } else {
                self.curse_ms -= diff;
            }
            return;
        }
        // Out of combat: idle mutterings, the delayed pickpocket outrage, and a periodic Demon Armor.
        if self.ooc_say_ms <= diff {
            let line = *SAY_PLUGGER_OOC
                .choose(&mut rand::rng())
                .unwrap_or(&SAY_PLUGGER_OOC[0]);
            ctx.script_text(line, None);
            self.ooc_say_ms = urand(10_000, 20_000);
        } else {
            self.ooc_say_ms -= diff;
        }
        if self.pickpocket_ms != 0 {
            if self.pickpocket_ms <= diff {
                ctx.script_text(YELL_PLUGGER_PICKPOCKETED, None);
                ctx.set_faction_temporary(FACTION_DARK_IRON, TEMPFACTION_RESTORE_RESPAWN);
                self.pickpocket_ms = 0;
            } else {
                self.pickpocket_ms -= diff;
            }
        }
        if self.demon_armor_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_DEMON_ARMOR) {
                self.demon_armor_ms = 30 * 60 * 1_000;
            }
        } else {
            self.demon_armor_ms -= diff;
        }
    }
}

/// `go_bar_ale_mug` (GO 165738 / 165739): looting a Grim Guzzler ale mug / roasted boar is a theft —
/// it counts toward Plugger's patience (via `TYPE_PLUGGER` SPECIAL) and tells him to warn the thief,
/// or — on the third — to attack. upstream: `GOUse_go_bar_ale_mug`.
pub struct BarAleMug;

impl GoUseScript for BarAleMug {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        // Once Plugger is already roused (or the bar is done), the mugs are inert.
        let state = ctx.map_get_data(TYPE_PLUGGER);
        if state == ENCOUNTER_IN_PROGRESS || state == ENCOUNTER_DONE {
            return false;
        }
        // He must be present to take offence. upstream: `GetSingleCreatureFromStorage(PLUGGER)`.
        let Some(plugger) = ctx.nearest_creature(NPC_PLUGGER_SPAZZRING, BAR_RANGE) else {
            return false;
        };
        // Count the theft; the instance flips the slot to IN_PROGRESS on the third.
        ctx.map_set_data(TYPE_PLUGGER, ENCOUNTER_SPECIAL);
        if ctx.map_get_data(TYPE_PLUGGER) == ENCOUNTER_IN_PROGRESS {
            ctx.notify(plugger, EVENT_ATTACK_THIEF);
        } else {
            ctx.notify(plugger, EVENT_WARN_THIEF);
        }
        false
    }
}

/// `go_relic_coffer_door` (GO 174554-174564 / 174566): opening a Relic Vault coffer door counts
/// toward the vault event (`TYPE_VAULT` SPECIAL); the twelfth wakes the constructs and summons Watcher
/// Doomgrip. upstream: `GOUse_go_relic_coffer_door`.
pub struct RelicCofferDoor;

impl GoUseScript for RelicCofferDoor {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let state = ctx.map_get_data(TYPE_VAULT);
        if state != ENCOUNTER_DONE && state != ENCOUNTER_IN_PROGRESS {
            ctx.map_set_data(TYPE_VAULT, ENCOUNTER_SPECIAL);
        }
        false
    }
}

/// `go_bar_beer_keg` (GO 164911): smashing a Thunderbrew Lager Keg counts toward Hurley's event
/// (`TYPE_HURLEY` SPECIAL); the third storms Hurley and his cronies in. upstream: `GOUse_go_bar_beer_keg`.
pub struct BarBeerKeg;

impl GoUseScript for BarBeerKeg {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let state = ctx.map_get_data(TYPE_HURLEY);
        if state != ENCOUNTER_IN_PROGRESS && state != ENCOUNTER_DONE {
            ctx.map_set_data(TYPE_HURLEY, ENCOUNTER_SPECIAL);
        }
        false
    }
}

/// `go_shadowforge_brazier` (GO 174744/174745): lighting a Lyceum brazier toggles the Lyceum event —
/// `DONE` (both lit) opens the golem-room doors onto the Iron Hall and rouses Magmus; extinguishing
/// one drops it back to `IN_PROGRESS`. upstream: `GOUse_go_shadowforge_brazier`.
pub struct ShadowforgeBrazier;

impl GoUseScript for ShadowforgeBrazier {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let next = if ctx.map_get_data(TYPE_LYCEUM) == ENCOUNTER_IN_PROGRESS {
            ENCOUNTER_DONE
        } else {
            ENCOUNTER_IN_PROGRESS
        };
        ctx.map_set_data(TYPE_LYCEUM, next);
        false
    }
}

// ── npc_phalanx (the Grim Guzzler door guard) ────────────────────────────────────────────────────
// upstream: blackrock_depths.cpp `npc_phalanxAI`. The Dark Iron golem the instance sets marching when
// Plugger dies (`MapEffect::StartEscort`): he yells at his first waypoint, and at the second turns to
// bar the door — Ironforge-aligned (so he is hostile to Horde) since Plugger is down — and holds it,
// fighting with Thunderclap, Mighty Blow, and Fireball Volley below half health.

/// Phalanx, the Grim Guzzler door guard. upstream: `NPC_PHALANX`.
const NPC_PHALANX: u32 = 9502;
/// The faction Phalanx assumes at his post once Plugger is down (friendly to Alliance, hostile to
/// Horde — yes, really). upstream: `FACTION_IRONFORGE`.
const FACTION_IRONFORGE: u32 = 122;
/// His battle cry at the first waypoint. upstream: `YELL_PHALANX_AGGRO`.
const YELL_PHALANX_AGGRO: i32 = -1_230_040;
const SPELL_THUNDERCLAP: u32 = 15_588;
const SPELL_MIGHTY_BLOW: u32 = 14_099;
const SPELL_FIREBALL_VOLLEY: u32 = 15_285;
/// He faces the door he guards at the second waypoint. upstream: `m_fKeepDoorOrientation`.
const PHALANX_DOOR_FACING: f32 = 2.060_59;
/// Delay from Phalanx reaching his post to the bar patrol being summoned. upstream: the
/// `uiCallPatrolTimer = 10000`.
const PHALANX_CALL_PATROL_MS: u32 = 10_000;

/// upstream: `npc_phalanxAI` (the escort + combat AI; combat is the data-driven escort defence).
#[expect(clippy::struct_field_names)]
#[derive(Default)]
pub struct PhalanxAi {
    thunderclap_ms: u32,
    mighty_blow_ms: u32,
    fireball_volley_ms: u32,
    /// Counts down (0 = idle) to calling the bar patrol after Plugger's death sends Phalanx to his
    /// post; armed only when he reaches the door with Plugger mid-riot. upstream: `uiCallPatrolTimer`.
    call_patrol_ms: u32,
}

impl CreatureScript for PhalanxAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // If a wipe interrupts his bar-march, restart it from the top so he walks back to re-bar the
        // door. upstream: npc_phalanxAI::Reset's `SetCurrentWaypoint(1); SetEscortPaused(false)`.
        let was_marching = ctx.is_escorting();
        *self = PhalanxAi::default();
        if was_marching {
            ctx.set_escort_waypoint(1);
            ctx.set_escort_paused(false);
        }
    }

    fn aggro(&mut self, _ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        self.thunderclap_ms = 12_000;
        self.mighty_blow_ms = 15_000;
        self.fireball_volley_ms = 1;
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            1 => ctx.script_text(YELL_PHALANX_AGGRO, None),
            2 => {
                // Take up his post: Ironforge-aligned if Plugger is down (else still Dark Iron), face
                // the door, and hold. upstream: WaypointReached(2).
                let plugger = ctx.map_get_data(TYPE_PLUGGER);
                let bar_held = plugger == ENCOUNTER_DONE || plugger == ENCOUNTER_IN_PROGRESS;
                let faction = if bar_held {
                    FACTION_IRONFORGE
                } else {
                    FACTION_DARK_IRON
                };
                ctx.set_faction_temporary(faction, TEMPFACTION_NONE);
                if plugger == ENCOUNTER_IN_PROGRESS {
                    // Plugger has just been killed: arm the patrol call and close his event. (If he
                    // was already DONE — a wipe-reactivation — skip both, so the patrol spawns once.)
                    // upstream: WaypointReached(2)'s `uiCallPatrolTimer = 10000; SetData(…, DONE)`.
                    self.call_patrol_ms = PHALANX_CALL_PATROL_MS;
                    ctx.map_set_data(TYPE_PLUGGER, ENCOUNTER_DONE);
                }
                ctx.set_facing(PHALANX_DOOR_FACING);
                ctx.set_escort_paused(true);
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The patrol call ticks while Phalanx guards the door (out of combat), independent of his
        // combat AI. upstream: the `uiCallPatrolTimer` block at the head of `UpdateEscortAI`.
        if self.call_patrol_ms > 0 {
            if self.call_patrol_ms <= diff {
                self.call_patrol_ms = 0;
                if ctx.map_get_data(TYPE_BAR) != ENCOUNTER_DONE {
                    ctx.map_set_data(TYPE_BAR, ENCOUNTER_IN_PROGRESS);
                }
            } else {
                self.call_patrol_ms -= diff;
            }
        }
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.thunderclap_ms <= diff {
            if ctx.cast(victim, SPELL_THUNDERCLAP) {
                self.thunderclap_ms = 10_000;
            }
        } else {
            self.thunderclap_ms -= diff;
        }
        if self.mighty_blow_ms <= diff {
            if ctx.cast(victim, SPELL_MIGHTY_BLOW) {
                self.mighty_blow_ms = 10_000;
            }
        } else {
            self.mighty_blow_ms -= diff;
        }
        if ctx.health_pct() < 0.51 {
            if self.fireball_volley_ms <= diff {
                let me = ctx.me();
                if ctx.cast(me, SPELL_FIREBALL_VOLLEY) {
                    self.fireball_volley_ms = 15_000;
                }
            } else {
                self.fireball_volley_ms -= diff;
            }
        }
    }
}

// ── npc_ironhand_guardian (the Iron Hall flamethrower statues) ────────────────────────────────────
// upstream: blackrock_depths.cpp `npc_ironhand_guardianAI`. The stone guardians lining the Iron Hall:
// passive and inert (DB `UNIT_FLAG_UNINTERACTIBLE`) until Magmus is pulled (`TYPE_IRON_HALL` leaves
// NOT_STARTED), at which point each sheds its stone (Stoned Visual) and belches Gout of Flame on a
// 20–40 s cycle. Once roused they never stop, even on a Magmus wipe.

/// Gout of Flame, the guardian's periodic fire breath. upstream: `SPELL_GOUT_OF_FLAME`.
const SPELL_GOUT_OF_FLAME: u32 = 15_529;
/// The animate-from-stone visual it plays when it wakes. upstream: `SPELL_STONED_VISUAL`.
const SPELL_STONED_VISUAL: u32 = 15_533;

/// upstream: `npc_ironhand_guardianAI` — a passive two-phase statue keyed on the Iron Hall slot:
/// phase 0 wakes it (drop Stoned, play the visual), phase 1 spews Gout of Flame on a timer.
#[derive(Default)]
pub struct IronhandGuardianAi {
    /// Counts down to the next Gout of Flame (first fired 4–30 s after waking, then every 20–40 s).
    /// upstream: `m_goutOfFlameTimer`.
    gout_ms: u32,
    /// 0 = still stone (wake on the next tick), 1 = roused and flaming. upstream: `m_phase`.
    phase: u8,
}

impl CreatureScript for IronhandGuardianAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.gout_ms = urand(4_000, 30_000);
        self.phase = 0;
        // It never opens combat or chases — it just stands and flames. (It is already unattackable
        // via its DB `UNIT_FLAG_UNINTERACTIBLE`.) upstream: `SetReactState(REACT_PASSIVE)` +
        // `SetCombatMovement(false)` + `SetCanEnterCombat(false)`.
        ctx.set_react_state(0);
        ctx.set_combat_movement(false);
        ctx.set_can_enter_combat(false);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Stay stone until the hall is roused (Magmus pulled). upstream: the `TYPE_IRON_HALL ==
        // NOT_STARTED` early-out resetting the phase.
        if ctx.map_get_data(TYPE_IRON_HALL) == ENCOUNTER_NOT_STARTED {
            self.phase = 0;
            return;
        }
        match self.phase {
            0 => {
                // Wake: shed the stone skin — the aura plus the immunity/root bundle its apply
                // set, which upstream unwinds through the removal recast of 10254 (see
                // `spell_scripts::shed_stoned`) — and play the animate visual. upstream: phase
                // 0's `RemoveAurasDueToSpell(SPELL_STONED)`.
                crate::world_scripts::spell_scripts::shed_stoned(ctx);
                let me = ctx.me();
                if ctx.cast(me, SPELL_STONED_VISUAL) {
                    self.phase = 1;
                }
            }
            1 => {
                // Belch flame on its cycle. upstream: phase 1's `SPELL_GOUT_OF_FLAME`.
                if self.gout_ms <= diff {
                    let me = ctx.me();
                    if ctx.cast(me, SPELL_GOUT_OF_FLAME) {
                        self.gout_ms = urand(20_000, 40_000);
                    }
                } else {
                    self.gout_ms -= diff;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use world_core::entities::Position;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
        ENCOUNTER_SPECIAL, MapEffect, MapScript,
    };
    use world_core::world::{TEMPFACTION_RESTORE_REACH_HOME, TEMPFACTION_RESTORE_RESPAWN};

    use super::{
        ARENA_DOOR_REACH, AT_RING_OF_LAW, BAR_PATROL_SPAWN, BAR_PATRONS, DATA_ROCKNOT_BREAK_DOOR,
        DATA_ROCKNOT_OPEN_BAR_DOOR, DATA_ROCKNOT_SMASH_KEG, DWARF_RUNES, FACTION_DARK_IRON,
        FACTION_DWARF_HOSTILE, GO_ARENA_1, GO_ARENA_2, GO_ARENA_3, GO_ARENA_4, GO_ARENA_SPOILS,
        GO_BAR_DOOR, GO_BAR_KEG_SHOT, GO_BAR_KEG_TRAP, GO_FLAG_NO_INTERACT, GO_GOLEM_ROOM_N,
        GO_SECRET_DOOR, GO_SECRET_SAFE, GO_THRONE_ROOM, GO_TOMB_ENTER, GRIMSTONE_SPAWN,
        GRIMSTONE_WAVE_GAP_MS, GrimstoneAi, InstanceBlackrockDepths, MAX_RELIC_DOORS,
        NPC_ANVILRAGE_OFFICER, NPC_BLACKBREATH_CRONY, NPC_DOOMREL, NPC_EMPEROR,
        NPC_FIREGUARD_DESTROYER, NPC_GRIMSTONE, NPC_HURLEY_BLACKBREATH, NPC_MAGMUS, NPC_OGRABISI,
        NPC_PHALANX, NPC_PLUGGER_SPAZZRING, NPC_RIBBLY_SCREWSPIGGOT, NPC_SHADOWFORGE_SENATOR,
        NPC_WARBRINGER_CONST, NPC_WATCHER_DOOMGRIP, PATROL_STEP1_MS, PATROL_STEP2_MS,
        RING_MOB_COUNTS, RING_MOBS, TOMB_DWARVES, TYPE_BAR, TYPE_FLAMELASH, TYPE_HURLEY,
        TYPE_IRON_HALL, TYPE_PLUGGER, TYPE_QUEST_JAIL_BREAK, TYPE_RING_OF_LAW, TYPE_ROCKNOT,
        TYPE_TOMB_OF_SEVEN, TYPE_VAULT, VAULT_CENTER, YELL_PATROL_1, YELL_PATROL_2,
    };

    fn dagran_yells(effects: &[MapEffect]) -> usize {
        effects
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    MapEffect::MonsterScriptText {
                        entry: NPC_EMPEROR,
                        ..
                    }
                )
            })
            .count()
    }

    /// A throwaway spawn position (the gauntlet ignores where its dwarves stand).
    fn origin() -> Position {
        Position {
            map: 230,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// An instance with all seven Tomb dwarves registered.
    fn with_dwarves() -> InstanceBlackrockDepths {
        let mut brd = InstanceBlackrockDepths::default();
        for (i, &entry) in TOMB_DWARVES.iter().enumerate() {
            brd.on_creature_create(
                entry,
                shared::ObjectGuid::from_raw(100 + i as u64),
                origin(),
            );
        }
        brd
    }

    /// A Ring of Law win turns the crowd in the stands neutral until it respawns — and only the
    /// crowd inside the stands' cylinder; a crowd entry standing elsewhere is left alone. A crowd
    /// member spawning after the win comes in neutral.
    /// upstream: `instance_blackrock_depths.cpp` `SetData(TYPE_RING_OF_LAW, DONE)` and
    /// `OnCreatureCreate`'s arena-crowd arm.
    #[test]
    fn winning_the_ring_of_law_turns_the_arena_crowd_neutral() {
        // Arrange
        let mut brd = InstanceBlackrockDepths::default();
        let at = |x: f32, z: f32| Position {
            map: 230,
            zone: 0,
            x,
            y: -188.65,
            z,
            orientation: 0.0,
        };
        let in_stands = shared::ObjectGuid::from_raw(70);
        let elsewhere = shared::ObjectGuid::from_raw(71);
        brd.on_creature_create(super::ARENA_CROWD[0], in_stands, at(595.78 + 60.0, -35.0));
        brd.on_creature_create(super::ARENA_CROWD[0], elsewhere, at(595.78 + 60.0, -60.0));
        let _ = brd.take_effects();

        // Act
        brd.set_data(TYPE_RING_OF_LAW, ENCOUNTER_DONE);

        // Assert
        let neutral = |effects: &[MapEffect], who| {
            effects.iter().any(|e| {
                matches!(
                    e,
                    MapEffect::SetCreatureFactionTemporary { guid, faction, flags }
                        if *guid == who
                            && *faction == super::FACTION_ARENA_NEUTRAL
                            && *flags == TEMPFACTION_RESTORE_RESPAWN
                )
            })
        };
        let effects = brd.take_effects();
        assert!(neutral(&effects, in_stands));
        assert!(!neutral(&effects, elsewhere));

        let late = shared::ObjectGuid::from_raw(72);
        brd.on_creature_create(super::ARENA_CROWD[1], late, at(595.78, -30.0));
        assert!(neutral(&brd.take_effects(), late));
    }

    fn engage_count(effects: &[MapEffect]) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, MapEffect::EngageCreature { .. }))
            .count()
    }

    #[test]
    fn the_arena_trigger_summons_grimstone_and_starts_the_ring_of_law() {
        // Arrange / Act — a player trips the Ring of Law trigger.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_area_trigger(
            AT_RING_OF_LAW,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );

        // Assert — Grimstone is summoned and the event is under way.
        assert_eq!(brd.get_data(TYPE_RING_OF_LAW), ENCOUNTER_IN_PROGRESS);
        assert!(brd.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_GRIMSTONE
        )));

        // A second trip while it runs is a no-op (no second Grimstone).
        brd.on_area_trigger(
            AT_RING_OF_LAW,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert!(brd.take_effects().is_empty());
    }

    /// The Ring of Law's trigger refuses only a GM: a dead player still starts it, since
    /// `AreaTrigger_at_ring_of_law` has no alive check.
    /// upstream: `blackrock_depths.cpp` `AreaTrigger_at_ring_of_law` (`if (pPlayer->IsGameMaster())
    /// return false;`)
    #[test]
    fn the_ring_of_law_trigger_refuses_a_gm_but_not_the_dead() {
        let gm = world_core::scripts::AreaTriggerPlayer {
            alive: true,
            game_master: true,
        };
        let dead = world_core::scripts::AreaTriggerPlayer {
            alive: false,
            game_master: false,
        };
        let mut brd = InstanceBlackrockDepths::default();

        brd.on_area_trigger(AT_RING_OF_LAW, gm);
        assert!(brd.take_effects().is_empty(), "a GM starts nothing");
        assert_ne!(brd.get_data(TYPE_RING_OF_LAW), ENCOUNTER_IN_PROGRESS);

        brd.on_area_trigger(AT_RING_OF_LAW, dead);
        assert_eq!(brd.get_data(TYPE_RING_OF_LAW), ENCOUNTER_IN_PROGRESS);
    }

    #[test]
    fn all_four_arena_gates_are_within_grimstones_door_reach() {
        // #63: the port resolves the arena gates by a proximity scan from Grimstone's summon spot
        // (cmangos addresses them by guid, no distance cap), so every gate the event swings — the
        // near release pair and the far entrance/inner pair alike — must fall inside
        // ARENA_DOOR_REACH or it never seals. Coords pinned from the DB gameobject rows (map 230).
        // upstream: gameobject rows 161522/161523/161524/161525.
        const GATE_POS: [(u32, f32, f32, f32); 4] = [
            (GO_ARENA_1, 607.668, -229.653, -52.899), // east / trash gate (~30 yd)
            (GO_ARENA_2, 637.640, -177.801, -52.899), // north / boss gate (~30 yd)
            (GO_ARENA_3, 585.739, -147.762, -52.899), // inner             (~70.2 yd)
            (GO_ARENA_4, 555.751, -199.744, -52.908), // entrance          (~70.1 yd)
        ];
        let g = GRIMSTONE_SPAWN;
        let dist = |x: f32, y: f32, z: f32| {
            ((x - g.x).powi(2) + (y - g.y).powi(2) + (z - g.z).powi(2)).sqrt()
        };
        for (entry, x, y, z) in GATE_POS {
            let d = dist(x, y, z);
            assert!(
                d <= ARENA_DOOR_REACH,
                "gate {entry} is {d:.1} yd from Grimstone, beyond the {ARENA_DOOR_REACH} yd reach"
            );
        }
        // Guard the fix: the far pair was the #63 bug — both sit beyond the old 60 yd reach, so a
        // tighter radius would leave the entrance and inner gates unsealed.
        assert!(
            dist(555.751, -199.744, -52.908) > 60.0 && dist(585.739, -147.762, -52.899) > 60.0,
            "the entrance/inner gates sit beyond the old 60 yd reach — that was #63"
        );
    }

    #[test]
    fn clearing_a_wave_zeroes_the_counter_and_advances_the_event() {
        // #64/#65 (content side, on top of the merged summon_at persistence fix): drive a full
        // trash wave through Grimstone's summon/death counters. The engine-ctx side (JustSummoned's
        // MovePoint and the challenge-quest credit) is exercised in integration; here we pin the
        // pure wave-clear state machine that makes the event reach 0 and resume.
        let spawn_id = 2_usize; // RING_MOBS[2] → RING_MOB_COUNTS[2] == 5 combatants
        let mut grim = GrimstoneAi {
            mob_spawn_id: spawn_id,
            ..GrimstoneAi::default()
        };
        let count = *RING_MOB_COUNTS
            .get(spawn_id)
            .expect("spawn id 2 is a valid wave");
        assert!(count > 1, "the chosen wave has several combatants");

        // The wave arrives: each summon counts toward the live tally.
        for _ in 0..count {
            grim.register_summon();
        }
        assert_eq!(grim.alive_mobs, count);

        // The phase machine is halted (timer 0) while the wave lives; a death that does not clear
        // the wave keeps it halted.
        grim.event_timer_ms = 0;
        for _ in 0..count - 1 {
            assert!(!grim.note_summon_died(), "the wave is not yet clear");
        }
        assert_eq!(grim.alive_mobs, 1);
        assert_eq!(
            grim.event_timer_ms, 0,
            "still halted, waiting on the last mob"
        );

        // The final death clears the wave: the counter reaches 0 and the wave-gap timer re-arms so
        // the next update tick advances the event to the following phase.
        assert!(grim.note_summon_died(), "the last death clears the wave");
        assert_eq!(grim.alive_mobs, 0);
        assert_eq!(grim.event_timer_ms, GRIMSTONE_WAVE_GAP_MS);
    }

    #[test]
    fn an_arena_wipe_fails_the_ring_of_law() {
        // Arrange — the event is running.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_area_trigger(
            AT_RING_OF_LAW,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let _ = brd.take_effects();

        // Act — a summoned ring mob evades (a wipe).
        brd.on_creature_evade(RING_MOBS[0], shared::ObjectGuid::EMPTY);

        // Assert — the event fails (Grimstone reads FAIL to tear down).
        assert_eq!(brd.get_data(TYPE_RING_OF_LAW), super::ENCOUNTER_FAIL);
    }

    #[test]
    fn a_primed_banner_runs_the_gladiator_variant_which_respawns_the_spoils() {
        // Arrange — a banner primed the arena before entry, then a player trips the trigger.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_RING_OF_LAW, super::DATA_BANNER_BEFORE_EVENT);
        brd.on_area_trigger(
            AT_RING_OF_LAW,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        // The pending marker is promoted to the gladiator variant.
        assert_eq!(brd.get_data(TYPE_RING_OF_LAW), ENCOUNTER_SPECIAL);
        let _ = brd.take_effects();

        // Act — the gladiator fight completes (Grimstone's final waypoint sets DONE).
        brd.set_data(TYPE_RING_OF_LAW, ENCOUNTER_DONE);

        // Assert — the gladiator path respawns the spoils chest.
        assert!(brd.take_effects().contains(&MapEffect::RespawnGameObject {
            entry: GO_ARENA_SPOILS,
            despawn_secs: 3_600,
        }));
    }

    #[test]
    fn a_normal_ring_boss_win_does_not_respawn_the_spoils_chest() {
        // Arrange — a normal (no-banner) event runs to completion.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_area_trigger(
            AT_RING_OF_LAW,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(brd.get_data(TYPE_RING_OF_LAW), ENCOUNTER_IN_PROGRESS);
        let _ = brd.take_effects();

        // Act
        brd.set_data(TYPE_RING_OF_LAW, ENCOUNTER_DONE);

        // Assert — the spoils chest is Theldren-only; a normal win leaves it alone.
        assert!(brd.take_effects().is_empty());
    }

    #[test]
    fn three_smashed_kegs_storm_in_hurley_and_his_cronies() {
        // Arrange / Act — the first two kegs leave the event dormant.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_HURLEY, ENCOUNTER_SPECIAL);
        brd.set_data(TYPE_HURLEY, ENCOUNTER_SPECIAL);
        assert_eq!(brd.get_data(TYPE_HURLEY), ENCOUNTER_NOT_STARTED);
        let _ = brd.take_effects();

        // The third keg storms in Hurley + three cronies and marks the event in progress.
        brd.set_data(TYPE_HURLEY, ENCOUNTER_SPECIAL);
        assert_eq!(brd.get_data(TYPE_HURLEY), ENCOUNTER_IN_PROGRESS);
        let effects = brd.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_HURLEY_BLACKBREATH
        )));
        let cronies = effects
            .iter()
            .filter(|e| {
                matches!(e, MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_BLACKBREATH_CRONY)
            })
            .count();
        assert_eq!(cronies, 3);
    }

    #[test]
    fn three_ales_make_rocknot_ready_to_smash_the_keg() {
        // Arrange — the ale quest is under way.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_ROCKNOT, ENCOUNTER_IN_PROGRESS);

        // Act / Assert — the first two ales leave him still accepting.
        brd.set_data(TYPE_ROCKNOT, ENCOUNTER_SPECIAL);
        brd.set_data(TYPE_ROCKNOT, ENCOUNTER_SPECIAL);
        assert_eq!(brd.get_data(TYPE_ROCKNOT), ENCOUNTER_IN_PROGRESS);

        // The third tips him over: GetData reports SPECIAL (the cue to lurch off).
        brd.set_data(TYPE_ROCKNOT, ENCOUNTER_SPECIAL);
        assert_eq!(brd.get_data(TYPE_ROCKNOT), ENCOUNTER_SPECIAL);

        // The keg-smash completes the event.
        brd.set_data(TYPE_ROCKNOT, ENCOUNTER_DONE);
        assert_eq!(brd.get_data(TYPE_ROCKNOT), ENCOUNTER_DONE);
    }

    #[test]
    fn rocknots_keg_smash_latches_the_kegs_and_wrecks_a_closed_bar_door() {
        // Arrange / Act — the smash chain fires against an untouched bar (keg beat, then blast).
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(DATA_ROCKNOT_SMASH_KEG, 1);
        brd.set_data(DATA_ROCKNOT_BREAK_DOOR, 1);

        // Assert — keg and trap latch ACTIVE (held, no toggle) and the closed door takes its
        // broken ACTIVE_ALTERNATIVE state; the open-latch waits for the DONE arm 5 s later.
        let effects = brd.take_effects();
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_BAR_KEG_SHOT,
            open: true,
        }));
        assert!(effects.contains(&MapEffect::BlowDoorOpen(GO_BAR_DOOR)));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_BAR_KEG_TRAP,
            open: true,
        }));
        assert!(
            !brd.bar_door_open,
            "the wrecked door is only marked open by the TYPE_ROCKNOT DONE arm"
        );
    }

    #[test]
    fn the_keg_blast_spares_a_bar_door_already_swung_open() {
        // Arrange — the bar patrol opened the door earlier.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_BAR, ENCOUNTER_IN_PROGRESS);
        let _ = brd.take_effects();

        // Act — the keg blast goes off.
        brd.set_data(DATA_ROCKNOT_BREAK_DOOR, 1);

        // Assert — the open door keeps its state (no broken override); the trap still springs.
        let effects = brd.take_effects();
        assert!(!effects.contains(&MapEffect::BlowDoorOpen(GO_BAR_DOOR)));
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_BAR_KEG_TRAP,
            open: true,
        }));
    }

    #[test]
    fn rocknots_walkout_opens_the_bar_door_exactly_once() {
        // Arrange / Act — Rocknot reaches WP17 of the Nagmara branch with the door closed.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(DATA_ROCKNOT_OPEN_BAR_DOOR, 1);

        // Assert — one swing, and the instance latches it open.
        assert!(
            brd.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_BAR_DOOR))
        );
        // Any later opener finds it open and leaves it alone.
        brd.set_data(DATA_ROCKNOT_OPEN_BAR_DOOR, 1);
        assert!(brd.take_effects().is_empty());
    }

    #[test]
    fn a_jailer_death_signals_windsor_to_resume_the_jail_break() {
        // Arrange — the Jail Break escort is under way.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_QUEST_JAIL_BREAK, ENCOUNTER_IN_PROGRESS);

        // Act — a Detention Block jailer dies.
        brd.on_creature_death(NPC_OGRABISI, shared::ObjectGuid::EMPTY);

        // Assert — the instance flips SPECIAL so Windsor resumes past the cell.
        assert_eq!(brd.get_data(TYPE_QUEST_JAIL_BREAK), ENCOUNTER_SPECIAL);
    }

    #[test]
    fn a_jailer_death_outside_the_jail_break_is_inert() {
        // Arrange — the escort is not running.
        let mut brd = InstanceBlackrockDepths::default();

        // Act
        brd.on_creature_death(NPC_OGRABISI, shared::ObjectGuid::EMPTY);

        // Assert — nothing happens (the cell-resume only fires mid-escort).
        assert_eq!(
            brd.get_data(TYPE_QUEST_JAIL_BREAK),
            super::ENCOUNTER_NOT_STARTED
        );
    }

    #[test]
    fn magmus_death_opens_the_throne_room() {
        // Arrange / Act
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_death(NPC_MAGMUS, shared::ObjectGuid::EMPTY);

        // Assert: the Iron Hall completes and the throne-room door opens.
        assert_eq!(brd.get_data(TYPE_IRON_HALL), ENCOUNTER_DONE);
        assert!(
            brd.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_THRONE_ROOM))
        );
    }

    #[test]
    fn doomrels_death_completes_the_tomb() {
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_death(NPC_DOOMREL, shared::ObjectGuid::EMPTY);
        assert_eq!(brd.get_data(TYPE_TOMB_OF_SEVEN), ENCOUNTER_DONE);
    }

    #[test]
    fn pulling_magmus_rouses_the_iron_hall_and_a_wipe_keeps_it_roused() {
        // Arrange / Act: Magmus is engaged.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_enter_combat(NPC_MAGMUS, shared::ObjectGuid::EMPTY);

        // Assert: the hall is in progress (so the guardians wake); the golem doors open but not yet
        // the throne (that waits for Magmus's death).
        assert_eq!(brd.get_data(TYPE_IRON_HALL), ENCOUNTER_IN_PROGRESS);
        let opening = brd.take_effects();
        assert!(opening.contains(&MapEffect::UseDoorOrButton(GO_GOLEM_ROOM_N)));
        assert!(!opening.contains(&MapEffect::UseDoorOrButton(GO_THRONE_ROOM)));

        // A wipe fails the hall but never returns it to NOT_STARTED — the guardians stay roused.
        brd.on_creature_evade(NPC_MAGMUS, shared::ObjectGuid::EMPTY);
        assert_eq!(
            brd.get_data(TYPE_IRON_HALL),
            world_core::scripts::ENCOUNTER_FAIL
        );
        assert_ne!(brd.get_data(TYPE_IRON_HALL), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn flamelash_toggles_the_seven_runes_without_storing() {
        // Arrange / Act: Flamelash engaging toggles all seven dwarf runes.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_FLAMELASH, ENCOUNTER_IN_PROGRESS);

        // Assert: seven rune toggles queued, and the slot itself is never stored.
        assert_eq!(brd.take_effects().len(), 7);
        assert_eq!(brd.get_data(TYPE_FLAMELASH), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn flamelash_evading_toggles_all_seven_runes_back() {
        // Arrange: his pull toggled the runes into their encounter state.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_FLAMELASH, ENCOUNTER_IN_PROGRESS);
        let _ = brd.take_effects();

        // Act: Flamelash's evade hook reports FAIL to the instance.
        brd.set_data(TYPE_FLAMELASH, ENCOUNTER_FAIL);

        // Assert: the non-stored state transition toggles every rune again, resetting the room.
        let effects = brd.take_effects();
        assert_eq!(effects.len(), DWARF_RUNES.len());
        assert!(effects.iter().all(|effect| matches!(
            effect,
            MapEffect::UseDoorOrButton(entry) if DWARF_RUNES.contains(entry)
        )));
        assert_eq!(brd.get_data(TYPE_FLAMELASH), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn the_tomb_challenge_seals_the_door_and_wakes_the_first_dwarf() {
        // Arrange / Act: accepting Doomrel's challenge starts the gauntlet.
        let mut brd = with_dwarves();
        brd.set_data(TYPE_TOMB_OF_SEVEN, ENCOUNTER_IN_PROGRESS);
        let effects = brd.take_effects();

        // Assert: the combat door is sealed and the first dwarf is engaged hostile.
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_TOMB_ENTER,
            open: false,
        }));
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::EngageCreature {
                faction: FACTION_DWARF_HOSTILE,
                flags,
                ..
            } if *flags == TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_RESTORE_REACH_HOME
        )));
        assert_eq!(brd.get_data(TYPE_TOMB_OF_SEVEN), ENCOUNTER_IN_PROGRESS);
    }

    #[test]
    fn the_clock_wakes_one_more_dwarf_each_round() {
        // Arrange: the gauntlet has started (first dwarf already woken).
        let mut brd = with_dwarves();
        brd.set_data(TYPE_TOMB_OF_SEVEN, ENCOUNTER_IN_PROGRESS);
        let _ = brd.take_effects();

        // Act: 30 s pass.
        brd.update(30_000);

        // Assert: exactly one more dwarf is woken.
        assert_eq!(engage_count(&brd.take_effects()), 1);
    }

    #[test]
    fn a_wipe_reopens_the_tomb_and_resets_the_round() {
        // Arrange: gauntlet in progress.
        let mut brd = with_dwarves();
        brd.set_data(TYPE_TOMB_OF_SEVEN, ENCOUNTER_IN_PROGRESS);
        let _ = brd.take_effects();

        // Act: a woken dwarf evades (the raid wiped).
        brd.on_creature_evade(TOMB_DWARVES[0], shared::ObjectGuid::from_raw(100));
        let effects = brd.take_effects();

        // Assert: the door reopens, the dwarves are queued to respawn, and the event is FAIL.
        assert!(effects.contains(&MapEffect::SetDoorOpen {
            entry: GO_TOMB_ENTER,
            open: true,
        }));
        assert_eq!(
            effects
                .iter()
                .filter(|e| matches!(e, MapEffect::RespawnCreature(_)))
                .count(),
            7
        );
        assert_eq!(
            brd.get_data(TYPE_TOMB_OF_SEVEN),
            world_core::scripts::ENCOUNTER_FAIL
        );
    }

    #[test]
    fn pluggers_death_sends_phalanx_marching() {
        // Arrange: Phalanx is in the bar.
        let mut brd = InstanceBlackrockDepths::default();
        let phalanx = shared::ObjectGuid::from_raw(9);
        brd.on_creature_create(NPC_PHALANX, phalanx, origin());

        // Act: Plugger dies.
        brd.on_creature_death(NPC_PLUGGER_SPAZZRING, shared::ObjectGuid::EMPTY);

        // Assert: Phalanx is sent down his escort path.
        assert!(brd.take_effects().contains(&MapEffect::StartEscort {
            guid: phalanx,
            pathid: 0,
            start: world_core::world::EscortStart::WALK_INSTANT_RESPAWN,
        }));
    }

    #[test]
    fn killing_ribbly_summons_the_bar_patrol_which_walks_in_and_challenges() {
        // Arrange / Act: Ribbly is murdered in an undisturbed Grim Guzzler.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_death(NPC_RIBBLY_SCREWSPIGGOT, shared::ObjectGuid::EMPTY);
        let opening = brd.take_effects();

        // Assert: the bar door opens and the three guards are summoned behind it.
        assert_eq!(brd.get_data(TYPE_BAR), ENCOUNTER_IN_PROGRESS);
        assert!(opening.contains(&MapEffect::UseDoorOrButton(GO_BAR_DOOR)));
        let summons: Vec<u32> = opening
            .iter()
            .filter_map(|e| match e {
                MapEffect::SummonCreatureAt { entry, .. } => Some(*entry),
                _ => None,
            })
            .collect();
        assert_eq!(
            summons,
            vec![
                NPC_FIREGUARD_DESTROYER,
                NPC_ANVILRAGE_OFFICER,
                NPC_ANVILRAGE_OFFICER
            ]
        );

        // The summoned Fireguard arrives at the spawn point: it is marched into the Guzzler.
        let fireguard = shared::ObjectGuid::from_raw(500);
        brd.on_creature_create(NPC_FIREGUARD_DESTROYER, fireguard, BAR_PATROL_SPAWN);
        assert!(brd.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::CreatureMoveToPoint { guid, .. } if *guid == fireguard
        )));

        // The first timer beat is the Fireguard's challenge; the slot becomes the transient SPECIAL.
        brd.update(PATROL_STEP1_MS);
        assert!(
            brd.take_effects()
                .contains(&MapEffect::MonsterScriptTextGuid {
                    guid: fireguard,
                    text_id: YELL_PATROL_1,
                })
        );
        assert_eq!(brd.get_data(TYPE_BAR), ENCOUNTER_SPECIAL);

        // The second beat closes the event with the final yell.
        brd.update(PATROL_STEP2_MS);
        assert!(
            brd.take_effects()
                .contains(&MapEffect::MonsterScriptTextGuid {
                    guid: fireguard,
                    text_id: YELL_PATROL_2,
                })
        );
        assert_eq!(brd.get_data(TYPE_BAR), ENCOUNTER_DONE);
    }

    #[test]
    fn ribblys_death_is_inert_once_the_bar_is_already_roused() {
        // Arrange: Plugger's riot is already under way.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_PLUGGER, ENCOUNTER_IN_PROGRESS);
        let _ = brd.take_effects();

        // Act: Ribbly dies.
        brd.on_creature_death(NPC_RIBBLY_SCREWSPIGGOT, shared::ObjectGuid::EMPTY);

        // Assert: no second patrol is raised.
        assert_eq!(brd.get_data(TYPE_BAR), ENCOUNTER_NOT_STARTED);
        assert!(brd.take_effects().is_empty());
    }

    #[test]
    fn three_stolen_ales_rouse_plugger_and_his_death_riots_the_bar() {
        // Arrange: two patrons in the Grim Guzzler.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_create(BAR_PATRONS[0], shared::ObjectGuid::from_raw(1), origin());
        brd.on_creature_create(BAR_PATRONS[1], shared::ObjectGuid::from_raw(2), origin());

        // Act / Assert: the first two thefts only warn (the slot stays out of IN_PROGRESS).
        brd.set_data(TYPE_PLUGGER, ENCOUNTER_SPECIAL);
        brd.set_data(TYPE_PLUGGER, ENCOUNTER_SPECIAL);
        assert_ne!(brd.get_data(TYPE_PLUGGER), ENCOUNTER_IN_PROGRESS);
        // The third theft tips him into attacking.
        brd.set_data(TYPE_PLUGGER, ENCOUNTER_SPECIAL);
        assert_eq!(brd.get_data(TYPE_PLUGGER), ENCOUNTER_IN_PROGRESS);

        // His death turns both patrons hostile.
        let _ = brd.take_effects();
        brd.on_creature_death(NPC_PLUGGER_SPAZZRING, shared::ObjectGuid::EMPTY);
        let riot = brd.take_effects();
        assert_eq!(
            riot.iter()
                .filter(|e| matches!(
                    e,
                    MapEffect::SetCreatureFactionTemporary {
                        faction: FACTION_DARK_IRON,
                        flags: TEMPFACTION_RESTORE_RESPAWN,
                        ..
                    }
                ))
                .count(),
            2
        );
    }

    #[test]
    fn the_relic_vault_wakes_on_twelve_coffers_then_doomgrip_opens_the_door() {
        // Arrange: four constructs standing in the vault.
        let mut brd = InstanceBlackrockDepths::default();
        let vault_pos = Position {
            map: 230,
            zone: 0,
            x: VAULT_CENTER.0,
            y: VAULT_CENTER.1,
            z: VAULT_CENTER.2,
            orientation: 0.0,
        };
        let constructs: Vec<_> = (0..4)
            .map(|i| shared::ObjectGuid::from_raw(200 + i))
            .collect();
        for &guid in &constructs {
            brd.on_creature_create(NPC_WARBRINGER_CONST, guid, vault_pos);
        }
        let _ = brd.take_effects();

        // Act: eleven coffers leave the vault asleep; the twelfth wakes it and summons Doomgrip.
        for _ in 0..MAX_RELIC_DOORS - 1 {
            brd.set_data(TYPE_VAULT, ENCOUNTER_SPECIAL);
        }
        assert_ne!(brd.get_data(TYPE_VAULT), ENCOUNTER_IN_PROGRESS);
        assert!(!brd.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt {
                entry: NPC_WATCHER_DOOMGRIP,
                ..
            }
        )));
        brd.set_data(TYPE_VAULT, ENCOUNTER_SPECIAL);
        assert_eq!(brd.get_data(TYPE_VAULT), ENCOUNTER_IN_PROGRESS);
        assert!(brd.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt {
                entry: NPC_WATCHER_DOOMGRIP,
                ..
            }
        )));

        // Assert: the Secret Door waits for Doomgrip, then opens once every guardian is dead.
        let doomgrip = shared::ObjectGuid::from_raw(300);
        brd.on_creature_create(NPC_WATCHER_DOOMGRIP, doomgrip, vault_pos);
        for &guid in &constructs {
            brd.on_creature_death(NPC_WARBRINGER_CONST, guid);
        }
        assert!(
            !brd.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_SECRET_DOOR)),
            "the door waits while Doomgrip lives"
        );
        brd.on_creature_death(NPC_WATCHER_DOOMGRIP, doomgrip);
        let done_effects = brd.take_effects();
        assert!(done_effects.contains(&MapEffect::UseDoorOrButton(GO_SECRET_DOOR)));
        assert!(
            done_effects.contains(&MapEffect::SetGameObjectFlag {
                entry: GO_SECRET_SAFE,
                flag: GO_FLAG_NO_INTERACT,
                on: false,
            }),
            "the vault's DONE also unlocks the Secret Safe"
        );
    }

    #[test]
    fn the_princess_stays_when_no_player_is_in_the_map() {
        // Arrange — an empty roster (upstream: `players.isEmpty()` → false).
        let rewarded: [bool; 0] = [];

        // Act
        let replace = super::can_replace_princess(&rewarded);

        // Assert
        assert!(!replace, "an empty instance keeps quest-Moira");
    }

    #[test]
    fn the_princess_is_replaced_only_when_every_player_has_rewarded_the_quest() {
        // Arrange — a full group with the quest turned in, and one with a straggler.
        let all_done = [true, true, true, true, true];
        let one_missing = [true, true, false, true, true];

        // Act / Assert — all rewarded swaps her for the High Priestess; one holdout keeps Moira.
        assert!(super::can_replace_princess(&all_done));
        assert!(
            !super::can_replace_princess(&one_missing),
            "one player still on the quest keeps quest-Moira"
        );
    }

    #[test]
    fn each_team_is_gated_on_its_own_princess_quest() {
        // Arrange / Act / Assert — Alliance (0) rides The Fate of the Kingdom, Horde (1) The
        // Royal Rescue. upstream: `CanReplacePrincess`'s per-team `GetQuestRewardStatus` split.
        assert_eq!(super::princess_quest_for_team(0), 4_362);
        assert_eq!(super::princess_quest_for_team(1), 4_003);
    }

    #[test]
    fn dagran_gloats_on_a_senator_death_but_only_once_per_cooldown() {
        // Arrange / Act: a senator dies — Dagran gloats once.
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_death(NPC_SHADOWFORGE_SENATOR, shared::ObjectGuid::from_raw(1));
        assert_eq!(dagran_yells(&brd.take_effects()), 1);

        // A second death inside the cooldown stays silent.
        brd.on_creature_death(NPC_SHADOWFORGE_SENATOR, shared::ObjectGuid::from_raw(2));
        assert_eq!(dagran_yells(&brd.take_effects()), 0);

        // After the 30 s cooldown elapses, he gloats again.
        brd.update(30_000);
        brd.on_creature_death(NPC_SHADOWFORGE_SENATOR, shared::ObjectGuid::from_raw(3));
        assert_eq!(dagran_yells(&brd.take_effects()), 1);
    }

    /// Lefty's technique must be bound BY ID and must burst only on the upstream pair of
    /// conditions. The distance half is the trap: the oracle compares `Position::GetDistance`,
    /// which returns a SQUARED distance, against `5.f`, so upstream's leash is √5 ≈ 2.24 yd and not
    /// the five yards its `// 5 steps 5 yards?` comment intends. That is an upstream bug, fixed here
    /// (`UPSTREAM_BUGS.md` (The Exploding Heart leash is √5 yards, not 5)): the leash is a true 5 yd.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_depths/blackrock_depths.cpp`
    /// `FiveFatFingerExplodingHeartTechnique`
    #[test]
    fn the_exploding_heart_bursts_at_five_stacks_and_a_five_yard_leash() {
        // Arrange / Act / Assert — under five stacks nothing happens however far the victim runs.
        assert!(!super::exploding_heart_bursts(4, 400.0));
        // At five stacks, standing on the mark is safe.
        assert!(!super::exploding_heart_bursts(5, 0.0));
        // A 3 yd sidestep (9.0 squared) bursts upstream's √5 leash but is inside the intended 5 yd.
        assert!(!super::exploding_heart_bursts(5, 3.0 * 3.0));
        assert!(!super::exploding_heart_bursts(5, 4.9 * 4.9));
        // Five yards off the mark bursts.
        assert!(super::exploding_heart_bursts(5, 5.0 * 5.0));
        // And the aura is bound by id, or the whole mechanic is inert.
        assert!(
            crate::registry().aura_script(27_673).is_some(),
            "spell 27673 must carry FiveFatFingerExplodingHeartTechnique",
        );
    }

    #[test]
    fn the_shadowforge_bridge_ambush_is_bound_and_fires_once() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert: areatrigger 1786 must carry the bridge ambush; without it the two
        // Anvilrage Guardmen never spring and the TYPE_BRIDGE slot is dead weight.
        assert!(
            registry.area_trigger_script(1786).is_some(),
            "areatrigger 1786 must carry the ShadowforgeBridge ambush",
        );

        // The once-per-instance latch rides the generically stored TYPE_BRIDGE slot.
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(super::TYPE_BRIDGE, ENCOUNTER_DONE);
        assert_eq!(brd.get_data(super::TYPE_BRIDGE), ENCOUNTER_DONE);
    }
}

#[cfg(test)]
mod bridge_tests {
    use shared::ObjectGuid;
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::scripts::AreaTriggerScript;
    use world_core::world::testkit::ScriptHarness;

    use super::{NPC_ANVILRAGE_GUARDMAN, ShadowforgeBridge};

    /// The bridge ambush does not throw its guards straight at the player: the master runs his
    /// template path with a run to the player's contact point on top of it, and the second guard
    /// trails the master two yards back. The guards engage when they reach the player.
    /// upstream: `blackrock_depths.cpp` `AreaTrigger_at_shadowforge_bridge` — `SetWalk(false)`,
    /// `MoveWaypoint()`, `GetContactPoint` + `MovePoint(1, …)`, and the slave's
    /// `MoveFollow(pMasterGuard, 2.0f, 0)`.
    #[tokio::test]
    async fn the_bridge_master_runs_its_path_to_the_player_and_the_slave_follows_him() {
        // Arrange
        let mut map = ScriptHarness::new();
        map.add_movement_path(
            NPC_ANVILRAGE_GUARDMAN,
            0,
            &[(1, 650.0, -270.0, -43.0), (2, 660.0, -268.0, -43.0)],
        );
        let player = map.spawn_player_at(700.0, -280.0, -43.0);
        let master = map.next_summon_guid(NPC_ANVILRAGE_GUARDMAN);

        // Act
        ShadowforgeBridge.on_trigger(&mut map.event_ctx(player, ObjectGuid::EMPTY));
        let requests = map.summon_requests();
        let slave = requests.get(1).expect("the second guard is summoned").guid;
        let master_runs = map.summon_runs(master);
        let master_path = map.summon_path(master);
        map.land_summon(slave, player);
        map.land_summon(master, player);

        // Assert: neither guard opens on the player at summon time.
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.attack.is_none()), "{requests:?}");
        // The master runs, on his path 0, with the point move to the player on top.
        assert!(master_runs);
        assert_eq!(master_path, Some(0));
        assert_eq!(map.motion_kind(master), Some(GeneratorKind::Point));
        // The slave, which landed first, picks up the follow once the master stands.
        assert_eq!(map.motion_kind(slave), Some(GeneratorKind::Follow));
    }
}

#[cfg(test)]
mod moira_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{MoiraAi, NPC_PRINCESS};

    /// Princess Moira fights as a pure caster: no melee swing, and her chase holds 25 yd from her
    /// target rather than closing to melee.
    /// upstream: `boss_emperor_dagran_thaurissan.cpp` `boss_moira_bronzebeardAI::Reset` —
    /// `m_attackDistance = 25.0f; m_meleeEnabled = false;`.
    #[tokio::test]
    async fn moira_holds_twenty_five_yards_and_never_swings() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let moira = map.spawn_scripted(NPC_PRINCESS, Box::<MoiraAi>::default(), |_| {});

        // Act
        map.engage(moira, player);

        // Assert
        assert!(map.melee_disabled(moira), "Moira never swings");
        assert!(
            (map.chase_distance(moira) - 25.0).abs() < f32::EPSILON,
            "Moira holds 25 yd, not {}",
            map.chase_distance(moira)
        );
    }
}

#[cfg(test)]
mod patron_tests {
    use super::*;

    fn at(x: f32, y: f32, z: f32) -> Position {
        Position {
            map: 230,
            zone: 0,
            x,
            y,
            z,
            orientation: 0.0,
        }
    }

    fn guid(raw: u64) -> ObjectGuid {
        ObjectGuid::from_raw(raw)
    }

    /// Plugger's death riots the bar: every patron turns Dark Iron, stands up, stops its emote
    /// state and mills about within 2 yards; Rocknot says his line and leaves, Nagmara vanishes.
    /// upstream: `instance_blackrock_depths.cpp` `HandleBarPatrons(PATRON_HOSTILE)` (:664-688).
    #[test]
    fn pluggers_death_stands_the_patrons_up_and_sends_rocknot_and_nagmara_off() {
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_creature_create(BAR_PATRONS[0], guid(1), at(0.0, 0.0, 0.0));
        brd.on_creature_create(NPC_PRIVATE_ROCKNOT, guid(2), at(0.0, 0.0, 0.0));
        brd.on_creature_create(NPC_MISTRESS_NAGMARA, guid(3), at(0.0, 0.0, 0.0));
        let _ = brd.take_effects();

        brd.on_creature_death(NPC_PLUGGER_SPAZZRING, ObjectGuid::EMPTY);

        let effects = brd.take_effects();
        for expected in [
            MapEffect::SetCreatureStandState {
                guid: guid(1),
                state: STAND_STATE_STAND,
            },
            MapEffect::SetCreatureEmoteState {
                guid: guid(1),
                emote_state: 0,
            },
            MapEffect::CreatureWanderAround {
                guid: guid(1),
                radius: 2.0,
            },
            MapEffect::MonsterScriptTextGuid {
                guid: guid(2),
                text_id: SAY_ROCKNOT_DESPAWN,
            },
            MapEffect::ForcedDespawnCreature(guid(2)),
            MapEffect::CreatureCastSpellTriggered {
                caster: guid(3),
                target: guid(3),
                spell: SPELL_NAGMARA_VANISH,
            },
            MapEffect::ForcedDespawnCreature(guid(3)),
        ] {
            assert!(effects.contains(&expected), "missing {expected:?}");
        }
    }

    /// A patron spawning after the bar event is over comes in standing and hostile, and Rocknot
    /// and Nagmara do not come back at all. upstream: `OnCreatureCreate` (:107-124).
    #[test]
    fn after_the_riot_patrons_spawn_standing_and_rocknot_is_gone() {
        let mut brd = InstanceBlackrockDepths::default();
        brd.set_data(TYPE_PLUGGER, ENCOUNTER_DONE);
        let _ = brd.take_effects();

        brd.on_creature_create(BAR_PATRONS[1], guid(1), at(0.0, 0.0, 0.0));
        brd.on_creature_create(NPC_PRIVATE_ROCKNOT, guid(2), at(0.0, 0.0, 0.0));

        let effects = brd.take_effects();
        assert!(effects.contains(&MapEffect::SetCreatureStandState {
            guid: guid(1),
            state: STAND_STATE_STAND,
        }));
        assert!(effects.contains(&MapEffect::ForcedDespawnCreature(guid(2))));
    }

    /// Rocknot shattering the keg sets only the patrons standing within 18 yards of it (and not on
    /// the floor below) shouting one of their three lines. upstream:
    /// `HandleBarPatrons(PATRON_PISSED)` (:640-661).
    #[test]
    fn the_shattered_keg_angers_only_the_patrons_beside_it() {
        let mut brd = InstanceBlackrockDepths::default();
        brd.on_object_create_at(GO_BAR_KEG_SHOT, guid(10), at(0.0, 0.0, -43.7));
        brd.on_creature_create(BAR_PATRONS[0], guid(1), at(10.0, 0.0, -42.6));
        brd.on_creature_create(BAR_PATRONS[1], guid(2), at(30.0, 0.0, -42.6));
        brd.on_creature_create(BAR_PATRONS[2], guid(3), at(5.0, 0.0, -49.7));
        let _ = brd.take_effects();

        brd.set_data(TYPE_ROCKNOT, ENCOUNTER_DONE);

        let speakers: Vec<ObjectGuid> = brd
            .take_effects()
            .into_iter()
            .filter_map(|e| match e {
                MapEffect::MonsterScriptTextGuid { guid, text_id }
                    if [
                        SAY_PISSED_PATRON_1,
                        SAY_PISSED_PATRON_2,
                        SAY_PISSED_PATRON_3,
                    ]
                    .contains(&text_id) =>
                {
                    Some(guid)
                }
                _ => None,
            })
            .collect();
        assert_eq!(speakers, vec![guid(1)]);
    }

    /// The patrons' idle emotes start two seconds in and come from the laugh/cheer/exclamation
    /// table, and stop once the bar event is over. upstream: `Update`'s `m_uiPatronEmoteTimer`
    /// arm and `HandleBarPatrons(PATRON_EMOTE)` (:621-638, :786-795).
    #[test]
    fn idle_patrons_laugh_cheer_and_exclaim_until_the_event_is_over() {
        let mut brd = InstanceBlackrockDepths::default();
        for raw in 1..=400 {
            brd.on_creature_create(BAR_PATRONS[0], guid(raw), at(0.0, 0.0, 0.0));
        }
        let _ = brd.take_effects();
        let emotes = |brd: &mut InstanceBlackrockDepths| -> Vec<u32> {
            brd.take_effects()
                .into_iter()
                .filter_map(|e| match e {
                    MapEffect::CreatureEmoteGuid { emote, .. } => Some(emote),
                    _ => None,
                })
                .collect()
        };

        brd.update(1_999);
        assert!(emotes(&mut brd).is_empty(), "not before two seconds");
        brd.update(1);
        let first = emotes(&mut brd);
        assert!(!first.is_empty(), "about 16 of 400 patrons react");
        assert!(first.iter().all(|e| PATRON_EMOTES.contains(e)));
        brd.update(1_000);
        assert!(!emotes(&mut brd).is_empty(), "and again a second later");

        brd.set_data(TYPE_PLUGGER, ENCOUNTER_DONE);
        let _ = brd.take_effects();
        brd.update(1_000);
        assert!(
            emotes(&mut brd).is_empty(),
            "none once the bar event is over"
        );
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// Marshal Windsor's frenzy at the end of the jail break goes out only while he lacks it.
    /// upstream: `blackrock_depths.cpp` `npc_marshal_windsorAI::WaypointReached` `case 22`
    /// (`DoCastSpellIfCan(nullptr, SPELL_WINDSORS_FRENZY, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`)
    #[tokio::test]
    async fn windsors_frenzy_is_cast_only_while_absent() {
        let mut frenzy = SpellTemplate::test_zeroed();
        frenzy.id = SPELL_WINDSORS_FRENZY;
        frenzy.effect = [6, 0, 0];
        frenzy.apply_aura = [4, 0, 0];
        frenzy.implicit_target_a = [1, 0, 0];
        frenzy.spell_visual = 1;
        let mut map = ScriptHarness::new()
            .with_map_id(230, 1)
            .with_spells([frenzy]);
        let player = map.spawn_player();
        let windsor = map.spawn_creature(NPC_REGINALD_WINDSOR, |_| {});
        map.apply_aura(windsor, windsor, SPELL_WINDSORS_FRENZY);
        let _ = map.sent_opcodes(player);

        WindsorAi::default().waypoint_reached(&mut map.ctx(windsor), 22);

        assert!(
            map.spell_go_targets(player, SPELL_WINDSORS_FRENZY)
                .is_empty()
        );
    }
}
