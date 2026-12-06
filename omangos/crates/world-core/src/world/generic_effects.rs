//! The `SPELLFAMILY_GENERIC` by-id arms of `Spell::EffectDummy` and `Spell::EffectScriptEffect`:
//! the item-use toys and trinkets (Lifegiving Gem, Wolfshead Helm, the engineering gadgets, Six
//! Demon Bag, the holiday treats), the raid and world-boss mechanics whose whole effect is one of
//! these arms (Baron Geddon's Inferno, Magmadar's Lava Bomb, Ragnaros' Lava Burst, Azuregos' Arcane
//! Vacuum, Ysondre's druid spirits, the Blackwing Lair brood mechanics, Hourglass Sand), and the
//! script-effect chains (Shadow Flame's cloak check, the Anubisath / Obsidian drain-mana relays,
//! the Zandalarian wear-down, the Hallow's End and Love is in the Air costumes and pledges).
//!
//! Each arm here is a spell whose effect slot is a bare `SPELL_EFFECT_DUMMY` (3) or
//! `SPELL_EFFECT_SCRIPT_EFFECT` (77) with no `spell_scripts` / `dbscripts_on_spell` row: without its
//! arm the spell spends its cooldown or charge and does nothing.
//!
//! upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`SPELLFAMILY_GENERIC`,
//! :350-1260) and `Spell::EffectScriptEffect` (`SPELLFAMILY_GENERIC`, :3667-4146)

use rand::Rng as _;
use shared::ObjectGuid;
use tokio::time::{Duration, Instant};

use super::cast_state::{self, ItemCast};
use super::{Entity, MapState, aura_state, threat_state};
use crate::{auras, spells};

/// `UNIT_NPC_FLAG_GOSSIP`. upstream: classic/src/game/Entities/Unit.h (:510)
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `UNIT_NPC_FLAG_INNKEEPER`. upstream: classic/src/game/Entities/Unit.h (:517)
const UNIT_NPC_FLAG_INNKEEPER: u32 = 0x0000_0080;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: classic/src/game/Entities/UnitDefines.h
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// `EMOTE_ONESHOT_CHEER`. upstream: classic/src/game/Globals/SharedDefines.h (:791)
const EMOTE_ONESHOT_CHEER: u32 = 4;
/// `EMOTE_STATE_DANCE`. upstream: classic/src/game/Globals/SharedDefines.h (:795)
const EMOTE_STATE_DANCE: u32 = 10;
/// `GENDER_MALE`. upstream: classic/src/game/Globals/SharedDefines.h
const GENDER_MALE: u8 = 0;
/// `POWER_MANA`. upstream: classic/src/game/Globals/SharedDefines.h `Powers`
const POWER_MANA: i32 = 0;

/// `urand(0, N-1)` over a fixed spell list — upstream's `spell_list[urand(0, N - 1)]`.
fn pick<const N: usize>(list: [u32; N]) -> u32 {
    let index = rand::rng().random_range(0..N);
    list.get(index).copied().unwrap_or(0)
}

/// `urand(low, high)`, inclusive.
fn urand(low: u32, high: u32) -> u32 {
    rand::rng().random_range(low..=high)
}

/// Baron Geddon's Inferno damage per tick of the 8-second 19695 aura.
/// upstream: `Spell::EffectDummy` (`case 18947`, `damageForTick[8]`)
pub(super) const INFERNO_DAMAGE_FOR_TICK: [i32; 8] = [500, 500, 1000, 1000, 2000, 2000, 3000, 5000];

/// Gift of Life's amount: `int32(GetMaxHealth() * 0.15)`, truncated toward zero.
/// upstream: `Spell::EffectDummy` (`case 23725`)
pub(super) fn gift_of_life_amount(max_health: u32) -> i32 {
    // `uint32 * double` truncated into `int32`: 15% of any real pool fits.
    let amount = u64::from(max_health) * 15 / 100;
    i32::try_from(amount).unwrap_or(i32::MAX)
}

/// The Love is in the Air guard pledge pair `[Pledge of Friendship, Pledge of Adoration]` a guard
/// of `faction` hands out, or `None` for a faction outside upstream's table.
/// upstream: `Spell::EffectScriptEffect` (`case 26663` … `case 27548`, `loveAirSpellsMapForFaction`)
fn guard_pledges(faction: u32) -> Option<[u32; 2]> {
    Some(match faction {
        11 => [27242, 27510],      // Stormwind
        85 => [27247, 27507],      // Orgrimmar
        57 => [27244, 27506],      // Ironforge
        68 | 71 => [27246, 27515], // Undercity Guardian / Seeker
        79 => [27245, 27504],      // Darnassus
        105 => [27248, 27513],     // Thunder Bluff
        _ => return None,
    })
}

/// The Love is in the Air civilian gift pair `[Gift of Friendship, Gift of Adoration]` a civilian
/// of `faction` hands out, or `None` for a faction outside upstream's table.
/// upstream: `Spell::EffectScriptEffect` (`case 27549` / `case 27550`, `loveAirSpellsMapForFaction`)
fn civilian_gifts(faction: u32) -> Option<[u32; 2]> {
    Some(match faction {
        12 => [27525, 27509],       // Stormwind
        29 | 126 => [27523, 27505], // Orgrimmar orcs / trolls
        55 | 875 => [27520, 27503], // Ironforge dwarves / gnomes
        68 => [27529, 27512],       // Undercity
        80 => [27519, 26901],       // Darnassus
        104 => [27524, 27511],      // Thunder Bluff
        _ => return None,
    })
}

impl MapState {
    /// A triggered cast of `spell` by `caster` at `target` — upstream's
    /// `CastSpell(target, spell, TRIGGERED_OLD_TRIGGERED)`.
    fn trigger(&mut self, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
        cast_state::cast_triggered_at_unit(self, caster, spell, target);
    }

    /// A triggered cast of `spell` by `caster` naming no unit — upstream's `CastSpell(nullptr,
    /// spell, TRIGGERED_OLD_TRIGGERED)`; it fills its own targets around `caster`.
    fn trigger_untargeted(&mut self, caster: ObjectGuid, spell: u32) {
        cast_state::cast_triggered_untargeted(self, caster, spell);
    }

    /// An untriggered cast — upstream's `CastSpell(target, spell, TRIGGERED_NONE)`, with its cast
    /// checks, cast bar and cost.
    fn untriggered(&mut self, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
        self.cast_untriggered(caster, spell, target);
    }

    /// A triggered cast carrying the item the current cast came from — upstream's
    /// `CastSpell(target, spell, TRIGGERED_OLD_TRIGGERED, m_CastItem)`. The nested cast spends no
    /// charge and overrides no cooldown: those belong to the item's own use spell.
    fn trigger_with_cast_item(&mut self, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
        let item = self.sim.cast.cast_item.map(|item| ItemCast {
            item,
            base_charges: 0,
        });
        cast_state::mark_next_cast_at_unit(self);
        cast_state::execute_cast(self, caster, spell, target, 0, item, None, true);
    }

    /// `Unit::RemoveAurasDueToSpell(spell)`: every holder of `spell`, whoever cast it.
    fn remove_auras_due_to_spell(&mut self, unit: ObjectGuid, spell: u32) {
        aura_state::remove_all_auras_of_spell(self, unit, spell);
    }

    /// `Unit::RemoveAllAuras`: every holder on `unit`.
    fn remove_every_aura(&mut self, unit: ObjectGuid) {
        let spells: Vec<u32> = self
            .sim
            .aura
            .book
            .of(unit)
            .iter()
            .map(|aura| aura.spell)
            .collect();
        for spell in spells {
            aura_state::remove_aura(self, unit, spell);
        }
    }

    /// `Creature::ForcedDespawn(delay)` on a creature target; anything else is left alone.
    fn forced_despawn(&mut self, creature: ObjectGuid, delay_ms: u64) {
        if !matches!(self.sim.map.get(creature), Some(Entity::Creature(_))) {
            return;
        }
        if delay_ms == 0 {
            self.despawn_creature(creature, Instant::now());
        } else {
            self.sim
                .respawn
                .pending_despawns
                .push((Instant::now() + Duration::from_millis(delay_ms), creature));
        }
    }

    /// The creature entry of `unit`, `0` for anything that is not a creature.
    fn live_entry_or_zero(&self, unit: ObjectGuid) -> u32 {
        match self.sim.map.get(unit) {
            Some(Entity::Creature(creature)) => creature.entry,
            _ => 0,
        }
    }

    /// Temperature Reading's per-spawn answer: the struck spawn (keyed by its database guid, as
    /// upstream's `GetGUIDLow()` switch is) says one of its own `script_texts` lines at the
    /// player, and the quest-completion spawn also credits the player's group with its entry.
    /// Any other spawn is a database error.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 16378`,
    /// :558-604) — `DoScriptText(textIds[urand(...)], unitTarget, m_caster)` and
    /// `RewardPlayerAndGroupAtEventCredit(unitTarget->GetEntry(), unitTarget)`
    fn temperature_reading(&mut self, player: ObjectGuid, spawn: ObjectGuid) {
        let (lines, completes): (&[i32], bool) = match spawn.counter() {
            23712 => (&[-1_010_012, -1_010_013, -1_010_014], false),
            23713 => (&[-1_010_009, -1_010_010, -1_010_011], false),
            23714 | 23715 => (&[-1_010_015, -1_010_016, -1_010_017], false),
            23716 => (&[-1_010_018, -1_010_019, -1_010_020, -1_010_021], true),
            _ => {
                tracing::error!(
                    ?spawn,
                    "Database has wrong data for q.974 - guids do not correspond."
                );
                return;
            }
        };
        let index = rand::rng().random_range(0..lines.len());
        if let Some(&line) = lines.get(index)
            && let Some(text) = self.sim.script_services.texts.get(line)
        {
            let (content, chat_type, language, sound, emote) = (
                text.content.clone(),
                text.chat_type,
                text.language,
                text.sound,
                text.emote,
            );
            self.monster_script_text(
                spawn,
                &content,
                chat_type,
                language,
                sound,
                emote,
                Some(player),
            );
        }
        if completes {
            let entry = i32::try_from(spawn.entry()).unwrap_or(i32::MAX);
            self.group_event_credit(player, entry, Some(spawn));
        }
    }

    /// `Unit::HandleEmoteCommand`: a one-shot `SMSG_EMOTE` to everyone around `unit`.
    fn emote_command(&self, unit: ObjectGuid, emote: u32) {
        if let Some(position) = self.sim.map.get(unit).map(Entity::position) {
            let (opcode, body) = wire::server::emote::emote(emote, unit.raw());
            for observer in self.players_near_pos(&position) {
                self.send_raw(observer, opcode, body.clone());
            }
        }
    }

    /// The `SPELLFAMILY_GENERIC` by-id arms of `Spell::EffectDummy`. Returns whether `spell` is
    /// one of them — the arm then owns the effect, as upstream's `return` does, whether or not its
    /// own guards let it act.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy`
    /// (`SPELLFAMILY_GENERIC`, `switch (m_spellInfo->Id)`, :353-1257)
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per upstream case label, in upstream's order"
    )]
    pub(super) fn generic_dummy_effect(
        &mut self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        target: ObjectGuid,
        slot: usize,
    ) -> bool {
        if spell.family_name != spells::SPELLFAMILY_GENERIC {
            return false;
        }
        let has_target = !target.is_empty() && self.sim.map.get(target).is_some();
        let cast_item = self.sim.cast.cast_item.is_some();
        match spell.id {
            // Curse of the Eye: the gendered curse. upstream: `case 3360`
            3360 => {
                if has_target {
                    let curse = if self.player_gender(target) == GENDER_MALE {
                        10651
                    } else {
                        10653
                    };
                    self.trigger(caster, curse, target);
                }
            }
            // Transformation (human <-> worgen): the transform visual. upstream: `case 7671`
            7671 => {
                if has_target {
                    self.trigger(target, 24085, target);
                }
            }
            // Gnomish Universal Remote (item 7506): control, malfunction or taunt the machine.
            // upstream: `case 8344`
            8344 => {
                if cast_item && has_target {
                    let effect = pick([8345, 8346, 8347]);
                    self.trigger_with_cast_item(caster, effect, target);
                }
            }
            // Summon Cyclonian: the Whirlwind Shredder's spell brings Cyclonian down at its
            // database destination, for 30 s out of combat. upstream: `case 8606`
            // (`if (!(m_targets.m_targetMask & TARGET_FLAG_DEST_LOCATION)) return;` then
            // `SummonCreature(6239, x, y, z, 0.0f, TEMPSPAWN_TIMED_OOC_DESPAWN, 30 * IN_MILLISECONDS)`)
            8606 => {
                const CYCLONIAN: u32 = 6239;
                if let Some(&(x, y, z)) = self.sim.cast.dests.get(&caster)
                    && let Some(at) = self.sim.map.get(caster).map(Entity::position)
                {
                    self.temp_summon_creature(
                        CYCLONIAN,
                        crate::entities::Position {
                            x,
                            y,
                            z,
                            orientation: 0.0,
                            ..at
                        },
                        caster,
                        super::summon_state::TempSpawn::timed_ooc(30_000),
                        None,
                        None,
                        None,
                        None,
                        crate::entities::SummonScaling::default(),
                    );
                }
            }
            // Attract Rift Spawn: a rift spawn held by the Containment Coffer's 9032 fills it.
            // upstream: `case 9012`
            9012 => {
                if has_target && self.holds_aura(target, 9032) {
                    self.untriggered(target, 9010, target);
                }
            }
            // Gnomish Shrink Ray (item 10716): the six outcomes on a 0-99 roll.
            // upstream: `case 13006`
            13006 => {
                if has_target && cast_item {
                    let roll = urand(0, 99);
                    let (effect, at) = match roll {
                        0..3 => (13004, caster),   // the whole party grows
                        3..6 => (13010, caster),   // the whole party shrinks
                        6..9 => (13004, target),   // the enemy grows
                        9..12 => (13010, target),  // the enemy shrinks
                        12..24 => (13003, caster), // the caster shrinks
                        _ => (13003, target),      // the target shrinks
                    };
                    self.trigger(caster, effect, at);
                }
            }
            // Net-o-Matic (item 10720): 2% self root, 2% long root, else the normal net.
            // upstream: `case 13120`
            13120 => {
                if has_target && cast_item {
                    let effect = match urand(0, 99) {
                        0..2 => 16566,
                        2..4 => 13119,
                        _ => 13099,
                    };
                    self.trigger_with_cast_item(caster, effect, target);
                }
            }
            // Gnomish Mind Control Cap (item 10726): 1 in 10 a player target controls the user,
            // 1 in 10 nothing happens, otherwise the user controls the target.
            // upstream: `case 13180`
            13180 => {
                if has_target && cast_item {
                    let roll = urand(0, 9);
                    if roll == 1 && target.is_player() {
                        self.trigger_with_cast_item(target, 13181, caster);
                    } else if roll != 0 {
                        self.trigger_with_cast_item(caster, 13181, target);
                    }
                }
            }
            // Burning Spirit (Lord Incendius' adds). upstream: `case 13489`
            13489 => {
                if has_target {
                    self.trigger(target, 14744, target);
                }
            }
            // Six Demon Bag (item 7734). upstream: `case 14537`
            14537 => {
                if has_target {
                    let roll = urand(0, 99);
                    let (effect, at) = match roll {
                        0..25 => (15662, target),  // Fireball
                        25..50 => (11538, target), // Frostbolt
                        50..70 => (21179, target), // Chain Lightning
                        70..85 => (25189, target), // Enveloping Winds
                        85..90 => (14642, caster), // Summon Felhound Minion
                        90..97 => (14621, target), // Polymorph
                        _ => (14621, caster),      // Polymorph backfire
                    };
                    self.trigger_with_cast_item(caster, effect, at);
                }
            }
            // Capture Worg Pup: the pup is taken. upstream: `case 15998`
            15998 => {
                if has_target {
                    self.forced_despawn(target, 0);
                }
            }
            // Emberseer Growing: each pulse of the 16048 aura tells Pyroguard Emberseer's AI he grew
            // a stack. upstream: `case 16049` — `SendAIEvent(AI_EVENT_CUSTOM_A, m_caster,
            // m_caster)`.
            16049 => {
                self.notify_script(caster, caster, crate::scripts::AI_EVENT_CUSTOM_A);
            }
            // Temperature Reading (q.974): each of the five Charred Vale spawns answers the
            // player's reading with its own lines, and the last one completes the quest for the
            // player's group. upstream: `case 16378`
            16378 => {
                if has_target && caster.is_player() {
                    self.temperature_reading(caster, target);
                }
            }
            // Voodoo (Witch Doctor Zum'rah's voodoo): one of seven hexes on a player, cast with
            // Voodoo as its `triggeredByParent`. upstream: `case 17009` — `CastSpell(unitTarget,
            // spell_list[urand(0, 6)], TRIGGERED_OLD_TRIGGERED, nullptr, nullptr,
            // m_originalCasterGUID, m_spellInfo)`
            17009 => {
                if target.is_player() && has_target {
                    let hex = pick([16707, 16708, 16709, 16711, 16712, 16713, 16716]);
                    self.sim.cast.next_triggered_by = Some(spell.id);
                    self.trigger(caster, hex, target);
                    self.sim.cast.next_triggered_by = None;
                }
            }
            // Spirit Healer Res: the healer's self-cast asks the ghost it was cast for (the affective
            // caster) to confirm the resurrection, naming the healer. upstream: `case 17251` —
            // `WorldPacket data(SMSG_SPIRIT_HEALER_CONFIRM, 8); data << unitTarget->GetObjectGuid();`
            // to `GetAffectiveCaster()`'s session when that is a player.
            17251 => {
                let affective = self
                    .sim
                    .cast
                    .original_caster
                    .get(&(caster, spell.id))
                    .copied()
                    .unwrap_or(caster);
                if has_target && affective.is_player() {
                    let (opcode, body) = wire::server::death::spirit_healer_confirm(target.raw());
                    self.send_raw(affective, opcode, body);
                }
            }
            // Test Fetid Skull: a Resonating Skull or Bone Dust. upstream: `case 17271`
            17271 => {
                if caster.is_player() {
                    let create = if urand(0, 1) == 1 { 17269 } else { 17270 };
                    self.trigger(caster, create, caster);
                }
            }
            // Despawn Spectral Combatants. upstream: `case 17678`
            17678 => {
                if has_target {
                    self.forced_despawn(target, 3000);
                }
            }
            // Wolfshead Helm Energy: a druid shifting to Cat Form gains 20 energy.
            // upstream: `case 17770`
            17770 => self.trigger(caster, 29940, caster),
            // Baron Geddon's Inferno: each tick of the 19695 aura blasts the area for a growing
            // amount. upstream: `case 18947`
            18947 => self.inferno_tick(caster),
            // Gordunni Trap: one of two traps springs on the player. upstream: `case 19395`
            19395 => {
                if target.is_player() && has_target {
                    let trap = if urand(0, 1) == 1 { 19394 } else { 11756 };
                    self.trigger(target, trap, target);
                }
            }
            // Magmadar's Lava Bomb: the struck player summons the fire patch. upstream: `case
            // 19411` / `case 20474`
            19411 => {
                if has_target {
                    self.trigger(target, 20494, target);
                }
            }
            20474 => {
                if has_target {
                    self.trigger(target, 20495, target);
                }
            }
            // Majordomo Teleport Visual: the target turns gossip-able and teleports.
            // upstream: `case 19484`
            19484 => {
                if has_target {
                    self.creature_npc_flag(target, UNIT_NPC_FLAG_GOSSIP, true);
                    self.trigger_untargeted(target, 19527);
                }
            }
            // Dragon Orb (Razorgore's orb): a player without Mind Exhaustion takes control.
            // upstream: `case 19869`
            19869 => {
                if target.is_player() && has_target && !self.holds_aura(target, 23958) {
                    self.trigger_untargeted(target, 19832);
                }
            }
            // Summon Sons of Flame: the eight Ragnaros add summons. upstream: `case 21108`
            21108 => {
                for summon in [21110, 21111, 21112, 21113, 21114, 21115, 21116, 21117] {
                    self.trigger(caster, summon, caster);
                }
            }
            // Azuregos' Arcane Vacuum: the player loses all threat and is summoned to him.
            // upstream: `case 21147`
            21147 => {
                if has_target {
                    let holds_threat = self
                        .sim
                        .threat_state
                        .table
                        .get(&caster)
                        .and_then(|list| list.get(&target))
                        .is_some_and(|&threat| threat != 0.0);
                    if holds_threat {
                        self.modify_threat_percent_for(caster, target, -100);
                    }
                    self.trigger(caster, 21150, target);
                }
            }
            // Ragnaros' Lava Burst Randomizer: one of the nine Lava Burst spells.
            // upstream: `case 21908`
            21908 => {
                let burst = pick([
                    21886, 21900, 21901, 21902, 21903, 21904, 21905, 21906, 21907,
                ]);
                self.trigger(caster, burst, caster);
            }
            // Chromaggus' Elemental Shield and Brood Power: drop the current one, raise a random
            // one. upstream: `case 22276` / `case 22282`
            22276 => self.reroll_self_buff(caster, [22277, 22278, 22279, 22280, 22281]),
            22282 => self.reroll_self_buff(caster, [22283, 22285, 22286, 22287, 22288]),
            // Spawn Drakonid: the spawner's colour picks the drakonid. upstream: `case 22659`
            22659 => {
                let summon = match self.live_entry_or_zero(caster) {
                    14312 => 22658, // Blue
                    14310 => 22656, // Green
                    14311 => 22657, // Bronze
                    14309 => 22655, // Red
                    14307 => 22654, // Black
                    _ => return true,
                };
                self.trigger(caster, summon, caster);
            }
            // Nefarian's Shadowblink: from the second effect only, one of nine blinks.
            // upstream: `case 22664`
            22664 => {
                if slot == 1 {
                    let blink = pick([
                        22668, 22669, 22670, 22671, 22672, 22673, 22674, 22675, 22676,
                    ]);
                    self.trigger_untargeted(caster, blink);
                }
            }
            // Crystal Prison Dummy DND: a living non-pet creature is imprisoned and removed.
            // upstream: `case 23019`
            23019 => {
                let living_creature = matches!(
                    self.sim.map.get(target),
                    Some(Entity::Creature(creature)) if creature.health > 0
                );
                let is_pet = self
                    .sim
                    .controlled
                    .get(target)
                    .is_some_and(crate::pets::Controlled::is_pet);
                if living_creature && !is_pet {
                    self.trigger(target, 23022, target);
                    self.forced_despawn(target, 0);
                }
            }
            // The engineering dragonlings and the Battle Chicken: the item's guardian.
            // upstream: `case 23074` / `case 23075` / `case 23076` / `case 23133`
            23074 | 23075 | 23076 | 23133 => {
                if cast_item {
                    let summon = match spell.id {
                        23074 => 19804,
                        23075 => 12749,
                        23076 => 4073,
                        _ => 13166,
                    };
                    self.trigger_with_cast_item(caster, summon, caster);
                }
            }
            // Chromaggus' Brood Affliction. upstream: `case 23173`
            23173 => self.brood_affliction(caster),
            // Transporter Arrival (Gadgetzan and Everlook): the minor malfunctions — 1 in 6 the
            // polymorph, 2 in 6 the evil twin. upstream: `case 23450`
            23450 => match urand(0, 5) {
                0 => self.trigger(caster, 23444, caster),
                1 | 2 => self.trigger(caster, 23445, caster),
                _ => {}
            },
            // Ultrasafe Transporter: Gadgetzan — a 1 in 6 major malfunction. upstream: `case 23453`
            23453 => {
                let outcome = if urand(0, 5) == 0 { 23446 } else { 23441 };
                self.trigger(caster, outcome, caster);
            }
            // Hourglass Sand: cures Brood Affliction: Bronze. upstream: `case 23645`
            23645 => self.remove_auras_due_to_spell(caster, 23170),
            // Gift of Life (Lifegiving Gem): +15% maximum health and a heal for the same.
            // upstream: `case 23725`
            23725 => {
                let max_health = self.sim.map.get(caster).map_or(0, Entity::max_health);
                let amount = gift_of_life_amount(max_health);
                self.cast_custom_spell(caster, caster, 23782, [Some(amount), None, None]);
                self.cast_custom_spell(caster, caster, 23783, [Some(amount), None, None]);
            }
            // Dispel Drakonids: Nefarian's phase-one drakonids vanish. upstream: `case 23484`
            23484 => {
                if matches!(
                    self.live_entry_or_zero(target),
                    14261 | 14262 | 14263 | 14264 | 14265 | 14302
                ) {
                    self.forced_despawn(target, 0);
                }
            }
            // Gurubashi Axe Thrower's Axe Flurry: only a target in line of sight is hit.
            // upstream: `case 24019`
            24019 => {
                if has_target && self.within_los(caster, target) {
                    self.trigger(caster, 24020, target);
                }
            }
            // Stinger Charge Primer: the charged variant on a target already primed.
            // upstream: `case 24150` / `case 26080`
            24150 => {
                if !has_target {
                    return true;
                }
                let charge = if self.holds_aura(target, 25187) {
                    25191
                } else {
                    25190
                };
                self.trigger(caster, charge, target);
            }
            26080 => {
                if !has_target {
                    return true;
                }
                let charge = if self.holds_aura(target, 26078) {
                    26082
                } else {
                    26081
                };
                self.trigger(caster, charge, target);
            }
            // Ysondre's Summon Demented Druid Spirit: one spirit per player.
            // upstream: `case 24796`
            24796 => {
                if target.is_player() && has_target {
                    self.trigger(caster, 24795, target);
                }
            }
            // The Scepter of the Shifting Sands opening: the dragons' powers.
            // upstream: `case 25145` / `case 25149` / `case 25150` / `case 25158`
            25145 | 25149 | 25150 | 25158 if !has_target => {}
            25145 => self.trigger(target, 25172, target),
            25149 => self.trigger(target, 25168, target),
            25150 => {
                self.trigger(target, 25169, target);
                self.trigger(target, 25170, target);
            }
            25158 => {
                self.set_unit_flag_bit(target, UNIT_FLAG_IMMUNE_TO_NPC, true);
                self.remove_every_aura(target);
                self.trigger(target, 25171, target);
            }
            // Despawn Brood: every Yauj Brood vanishes. upstream: `case 25792`
            25792 => {
                if self.live_entry_or_zero(target) == 15621 {
                    self.forced_despawn(target, 0);
                }
            }
            // Dream Fog: the fog drops its current victim and drifts onto the new target.
            // upstream: `case 24781`
            24781 => self.dream_fog(caster, target, has_target),
            // Despawn Taerar Shades. upstream: `case 24886`
            24886 => {
                if self.live_entry_or_zero(target) == 15302 {
                    self.forced_despawn(target, 0);
                }
            }
            // Hallow's End Treat: one of four transforms. upstream: `case 24930`
            24930 => {
                let treat = pick([24924, 24925, 24926, 24927]);
                self.trigger(caster, treat, caster);
            }
            // Reindeer Transformation: a mounted caster becomes a reindeer of his mount's speed.
            // upstream: `case 25860`
            25860 => self.reindeer_transformation(caster),
            // Holiday Cheer: implemented at client side. upstream: `case 26074`
            26074 => {}
            // Mana Burn Area: every mana-using creature is burned. upstream: `case 26626`
            26626 => {
                if matches!(self.sim.map.get(target), Some(Entity::Creature(_)))
                    && self.unit_power_type(target) == Some(POWER_MANA)
                {
                    self.trigger(caster, 25779, target);
                }
            }
            // Give Friendship Bracers: a heartbroken player is consoled with a bracelet.
            // upstream: `case 26899`
            26899 => {
                let is_creature = matches!(self.sim.map.get(target), Some(Entity::Creature(_)));
                if is_creature || !self.holds_aura(target, 26898) {
                    return true;
                }
                self.remove_auras_due_to_spell(target, 26898);
                self.trigger(target, 26921, target);
            }
            // Land Mine Trigger: the mine detonates and goes away. upstream: `case 28000`
            28000 => {
                if has_target {
                    self.trigger_untargeted(caster, 25099);
                    self.remove_auras_due_to_spell(caster, 27999);
                    self.forced_despawn(caster, 2000);
                }
            }
            // Initialize Tank: the Steam Tank's control and passive. upstream: `case 27749`
            27749 => {
                if has_target {
                    self.trigger_untargeted(target, 24936);
                    self.trigger_untargeted(target, 27747);
                }
            }
            // Call of the Ashbringer: one of twelve whispers, heard by the bearer alone.
            // upstream: `case 28414`
            28414 => {
                if caster.is_player() {
                    let sound = pick([
                        8906, 8907, 8908, 8920, 8921, 8922, 8923, 8924, 8925, 8926, 8927, 8928,
                    ]);
                    let (opcode, body) = wire::server::sound::play_sound(sound);
                    self.send_raw(caster, opcode, body);
                }
            }
            // Forgiveness: the guessed permanent feign death. upstream: `case 28697`
            28697 => {
                if has_target {
                    self.trigger_untargeted(target, 29266);
                }
            }
            _ => return false,
        }
        true
    }

    /// Baron Geddon's Inferno tick: the 19695 aura that triggered this dummy names the tick, and
    /// the tick names the damage of the 19698 blast.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 18947`) —
    /// `GetAura(m_triggeredByAuraSpell->Id, EFFECT_INDEX_0)`, `damageForTick[GetAuraTicks() - 1]`
    fn inferno_tick(&mut self, caster: ObjectGuid) {
        /// The blast every tick casts. upstream: `19698`.
        const INFERNO_BLAST: u32 = 19_698;
        let Some(aura_spell) = self
            .sim
            .cast
            .triggered_by_aura
            .get(&(caster, 18_947))
            .copied()
        else {
            return;
        };
        let Some(ticks) = self
            .sim
            .aura
            .book
            .of(caster)
            .iter()
            .find(|aura| aura.spell == aura_spell)
            .map(crate::auras::ActiveAura::tick_count)
        else {
            return;
        };
        // An index outside the 8-entry table reads past the array upstream; the aura has exactly
        // eight ticks, so a ninth never arrives.
        let Some(&damage) = usize::try_from(ticks)
            .ok()
            .and_then(|tick| tick.checked_sub(1))
            .and_then(|index| INFERNO_DAMAGE_FOR_TICK.get(index))
        else {
            return;
        };
        super::cast_state::mark_next_cast_untargeted(self);
        self.cast_custom_spell(caster, caster, INFERNO_BLAST, [Some(damage), None, None]);
    }

    /// Drops whichever of `buffs` `caster` wears, then raises one at random — Chromaggus' Elemental
    /// Shield and Brood Power.
    ///
    /// upstream: `Spell::EffectDummy` (`case 22276` / `case 22282`)
    fn reroll_self_buff(&mut self, caster: ObjectGuid, buffs: [u32; 5]) {
        for buff in buffs {
            if self.holds_aura(caster, buff) {
                self.remove_auras_due_to_spell(caster, buff);
            }
        }
        self.trigger(caster, pick(buffs), caster);
    }

    /// Chromaggus' Brood Affliction: one of the five colours, applied fifteen times over the threat
    /// list (cycling it when there are fewer than fifteen players), and Chromatic Mutation on a
    /// player who now carries all five.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 23173`)
    fn brood_affliction(&mut self, caster: ObjectGuid) {
        /// Blue / Black / Red / Bronze / Green.
        const AFFLICTIONS: [u32; 5] = [23153, 23154, 23155, 23170, 23169];
        /// Chromatic Mutation.
        const CHROMATIC_MUTATION: u32 = 23_174;
        /// The applications the spell makes.
        const APPLICATIONS: usize = 15;
        let affliction = pick(AFFLICTIONS);
        // `FillGuidsListFromThreatList`: the list in threat order.
        let mut threat: Vec<(ObjectGuid, f32)> = self
            .sim
            .threat_state
            .table
            .get(&caster)
            .map(|list| list.iter().map(|(&guid, &amount)| (guid, amount)).collect())
            .unwrap_or_default();
        threat.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut targets: Vec<ObjectGuid> = Vec::with_capacity(APPLICATIONS);
        while targets.len() < APPLICATIONS {
            for &(guid, _) in &threat {
                let alive_player =
                    guid.is_player() && self.sim.map.get(guid).is_some_and(Entity::is_alive);
                if alive_player && targets.len() < APPLICATIONS {
                    targets.push(guid);
                } else {
                    // upstream's `else break;` — a non-player, a dead player, or a full list ends
                    // this pass over the threat list.
                    break;
                }
            }
            // "Prevent infinite loop: if fifteenTargets is still empty after first iteration"
            if targets.is_empty() {
                return;
            }
        }
        for unit in targets {
            if !self.holds_aura(unit, CHROMATIC_MUTATION) {
                self.trigger(caster, affliction, unit);
            }
            if AFFLICTIONS
                .iter()
                .all(|&colour| self.holds_aura(unit, colour))
            {
                self.remove_every_aura(unit);
                self.trigger(caster, CHROMATIC_MUTATION, unit);
                self.trigger(unit, 23_175, unit);
                self.trigger(unit, 23_177, unit);
            }
        }
    }

    /// Dream Fog: a fog with a victim forgets its threat and stops attacking, then any fog turns
    /// on the struck unit.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 24781`) —
    /// `DeleteThreatList()`, `AttackStop(true, false, false)`, `AI()->AttackStart(unitTarget)`
    fn dream_fog(&mut self, caster: ObjectGuid, target: ObjectGuid, has_target: bool) {
        let has_victim = self
            .sim
            .melee
            .state
            .get(&caster)
            .is_some_and(|state| !state.target.is_empty());
        if has_victim {
            threat_state::clear_threat_for(self, caster);
            self.end_attack(caster);
        }
        if has_target && matches!(self.sim.map.get(caster), Some(Entity::Creature(_))) {
            self.begin_attack(caster, target, Instant::now());
        }
    }

    /// Reindeer Transformation: a mounted caster is dismounted and becomes a reindeer — 100% for
    /// an epic (doubled run speed) mount, 60% otherwise.
    ///
    /// Upstream measures the run speed AFTER removing the mount, when it is always the unmounted
    /// rate; this port measures the mount it is replacing (`docs/porting/UPSTREAM_BUGS.md` U61).
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 25860`)
    fn reindeer_transformation(&mut self, caster: ObjectGuid) {
        let mounted = self.sim.aura.book.of(caster).iter().any(|aura| {
            self.sim
                .spell_store
                .get(aura.spell)
                .is_some_and(|template| template.apply_aura.contains(&auras::AURA_MOUNTED))
        });
        if !mounted {
            return;
        }
        let epic = self.run_speed_rate(caster) >= 2.0;
        self.remove_spells_causing_aura(caster, auras::AURA_MOUNTED);
        // 25859 = 100% ground reindeer | 25858 = 60% ground reindeer
        self.trigger(caster, if epic { 25859 } else { 25858 }, caster);
    }

    /// The `SPELLFAMILY_GENERIC` by-id arms of `Spell::EffectScriptEffect`. Returns whether `spell`
    /// is one of them — the arm then owns the effect, as upstream's `return` does.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectScriptEffect`
    /// (`SPELLFAMILY_GENERIC`, `switch (m_spellInfo->Id)`, :3669-4146)
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per upstream case label, in upstream's order"
    )]
    pub(super) fn generic_script_effect(
        &mut self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        target: ObjectGuid,
    ) -> bool {
        if spell.family_name != spells::SPELLFAMILY_GENERIC {
            return false;
        }
        let has_target = !target.is_empty() && self.sim.map.get(target).is_some();
        let player_target = has_target && target.is_player();
        match spell.id {
            // Ice Lock (Dire Maul's Fixed Trap). upstream: `case 5249`
            5249 => {
                if has_target {
                    self.trigger(target, 22856, target);
                }
            }
            // Bending Shinbone (Dragonmaw Shinbone): 1 in 5 one outcome, else the other.
            // upstream: `case 8856`
            8856 => {
                // `if (!itemTarget && m_caster->GetTypeId() != TYPEID_PLAYER) return;` — the bone
                // is chewed by its player user; a creature caster never carries an item target.
                if !caster.is_player() {
                    return true;
                }
                let outcome = if urand(1, 5) == 1 { 8854 } else { 8855 };
                self.trigger(caster, outcome, caster);
            }
            // Piccolo of the Flaming Fire: the player dances. upstream: `case 17512`
            17512 => {
                if player_target {
                    self.emote_command(target, EMOTE_STATE_DANCE);
                }
            }
            // Shadow Flame: the DoT lands on every living target not wearing Onyxia Scale Cloak.
            // upstream: `case 22539` … `case 22985`
            22539 | 22972 | 22975 | 22976 | 22977 | 22978 | 22979 | 22980 | 22981 | 22982
            | 22983 | 22984 | 22985 => {
                let alive = self.sim.map.get(target).is_some_and(Entity::is_alive);
                if alive && !self.holds_aura(target, 22683) {
                    self.trigger(caster, 22682, target);
                }
            }
            // Jubling Cooldown. upstream: `case 23853`
            23853 => {
                if has_target {
                    self.untriggered(target, 23852, target);
                }
            }
            // Uther's / Grom's Tribute: the race's own blessing. upstream: `case 24194` /
            // `case 24195`
            24194 | 24195 => {
                let race = match self.sim.map.get(caster) {
                    Some(Entity::Player(player)) => player.race,
                    _ => return true,
                };
                let blessing = match (spell.id, race) {
                    (24194, 1) => 24105, // Human
                    (24194, 3) => 24107, // Dwarf
                    (24194, 4) => 24108, // Night Elf
                    (24194, 7) => 24106, // Gnome
                    (24195, 2) => 24104, // Orc
                    (24195, 5) => 24103, // Undead
                    (24195, 6) => 24102, // Tauren
                    (24195, 8) => 24101, // Troll
                    _ => return true,
                };
                self.trigger(caster, blessing, caster);
            }
            // Poisonous Blood. upstream: `case 24320`
            24320 => {
                if has_target {
                    self.trigger(target, 24321, target);
                }
            }
            // The target-only arms below (the trinket wear-down, the drain-mana relays) do nothing
            // without a unit target: upstream's `if (!unitTarget) return;`.
            24590 | 26465 | 25671 | 25755 | 25676 | 26559 | 25754 | 26457 if !has_target => {}
            // Brittle Armor / Mercurial Shield: each hit wears one stack of the trinket buff.
            // upstream: `case 24590` / `case 26465` — `RemoveAuraHolderFromStack`
            24590 => aura_state::remove_aura_stack(self, target, 24575),
            26465 => aura_state::remove_aura_stack(self, target, 26464),
            // Trick: a costume, a lockout, or candy. upstream: `case 24714`
            24714 => {
                if caster.is_player() {
                    let trick = pick([
                        24753, 24713, 24735, 24736, 24710, 24711, 24708, 24709, 24723, 24924,
                        24925, 24926, 24927,
                    ]);
                    self.trigger(caster, trick, caster);
                }
            }
            // The gendered Hallow's End costumes. upstream: `case 24717` / `24718` / `24719` /
            // `24737`
            24717 | 24718 | 24719 | 24737 => {
                if player_target {
                    let male = self.player_gender(target) == GENDER_MALE;
                    let costume = match (spell.id, male) {
                        (24717, true) => 24708,
                        (24717, false) => 24709,
                        (24718, true) => 24711,
                        (24718, false) => 24710,
                        (24719, true) => 24712,
                        (24719, false) => 24713,
                        (_, true) => 24735,
                        (_, false) => 24736,
                    };
                    self.trigger(caster, costume, target);
                }
            }
            // Random Costume. upstream: `case 24720`
            24720 => {
                if player_target {
                    let male = self.player_gender(target) == GENDER_MALE;
                    let costume = match urand(0, 6) {
                        0 => {
                            if male {
                                24708
                            } else {
                                24709
                            }
                        }
                        1 => {
                            if male {
                                24711
                            } else {
                                24710
                            }
                        }
                        2 => {
                            if male {
                                24712
                            } else {
                                24713
                            }
                        }
                        3 => 24723,
                        4 => 24732,
                        5 => {
                            if male {
                                24735
                            } else {
                                24736
                            }
                        }
                        _ => 24740,
                    };
                    self.trigger(caster, costume, target);
                }
            }
            // Darkmoon Faire Cannon Fire: the cannon launches the player. upstream: `case 24731`
            24731 => {
                if has_target && caster.is_player() {
                    self.trigger(target, 24742, caster);
                }
            }
            // Magic Wings: the cannon's root lets go. upstream: `case 24742`
            24742 => {
                if has_target {
                    self.remove_auras_due_to_spell(target, 24754);
                }
            }
            // Trick or Treat: the innkeeper's coin flip. upstream: `case 24751`
            24751 => {
                if player_target {
                    self.trigger(target, 24755, target);
                    let outcome = if urand(0, 99) < 50 { 24714 } else { 24715 };
                    self.trigger(target, outcome, target);
                }
            }
            // Summon RC Tank. upstream: `case 24935`
            24935 => {
                if caster.is_player() {
                    self.trigger(caster, 24934, target);
                }
            }
            // The drain-mana relays: the drained unit answers its drainer with 26639; Moam and the
            // Obsidian Nullifier drain through 25671, the Destroyer and Eradicator through 25755.
            // upstream: `case 25671` / `25755`, `case 25676` / `26559`, `case 25754` / `26457`
            25671 | 25755 => self.trigger(target, 26639, caster),
            25676 | 26559 => self.trigger(caster, 25671, target),
            25754 | 26457 => self.trigger(caster, 25755, target),
            // Mistletoe (the cheer). upstream: `case 26004`
            26004 => {
                if has_target {
                    self.handle_emote(target, EMOTE_ONESHOT_CHEER);
                }
            }
            // Mistletoe (the gift). upstream: `case 26218`
            26218 => {
                if player_target {
                    self.trigger(caster, pick([26206, 26207]), target);
                }
            }
            // Despawn. upstream: `case 26264`
            26264 => self.forced_despawn(target, 0),
            // Summon Reindeer: the actual summoning. upstream: `case 26528`
            26528 => {
                if has_target {
                    self.untriggered(target, 26529, target);
                }
            }
            // Love is in the Air: the city guards' pledges and the civilians' gifts.
            // upstream: `case 26663` … `case 27548`, `case 27549` / `case 27550`
            26663 | 26923 | 26924 | 27541 | 27547 | 27548 => {
                if player_target {
                    let faction = self.unit_faction(caster);
                    if let Some(pair) = guard_pledges(faction) {
                        self.love_is_in_the_air(caster, target, pair);
                    }
                }
            }
            27549 | 27550 => {
                if player_target {
                    let faction = self.unit_faction(caster);
                    if let Some(pair) = civilian_gifts(faction) {
                        self.love_is_in_the_air(caster, target, pair);
                    }
                }
            }
            // Create Heart Candy. upstream: `case 26678`
            26678 => {
                let candy = pick([26668, 26670, 26671, 26672, 26673, 26674, 26675, 26676]);
                self.trigger(caster, candy, caster);
            }
            // Love is in the Air Test: an NPC missing its gossip gains it, and every one but an
            // innkeeper turns amorous. upstream: `case 27654`
            27654 => {
                if let Some(Entity::Creature(creature)) = self.sim.map.get(target) {
                    let innkeeper = creature.npc_flags & UNIT_NPC_FLAG_INNKEEPER != 0;
                    self.creature_npc_flag(target, UNIT_NPC_FLAG_GOSSIP, true);
                    if !innkeeper {
                        self.trigger(target, 26869, caster);
                    }
                }
            }
            // Summon Bone Minions / Summon Bone Mages. upstream: `case 27687` / `case 27695`
            27687 => {
                if has_target {
                    for summon in [27690, 27691, 27692, 27693] {
                        self.trigger(target, summon, target);
                    }
                }
            }
            27695 => {
                if has_target {
                    for summon in [27696, 27697, 27698, 27699] {
                        self.trigger(target, summon, target);
                    }
                }
            }
            // Breath of Sargeras. upstream: `case 28352`
            28352 => {
                if player_target {
                    self.trigger(target, 28342, target);
                }
            }
            _ => return false,
        }
        true
    }

    /// The shared tail of the Love is in the Air pledges and gifts: a 1 in 6 Heartbroken, else the
    /// Adoration half for a first-timer (who also turns Adored) or the Friendship half, then the
    /// giver's Love is in the Air aura drops and one Love Token leaves the player's bags.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectScriptEffect`
    /// (`case 26663` … `case 27550`)
    fn love_is_in_the_air(&mut self, giver: ObjectGuid, player: ObjectGuid, pair: [u32; 2]) {
        /// Heartbroken.
        const HEARTBROKEN: u32 = 26_898;
        /// Adored.
        const ADORED: u32 = 26_680;
        /// The giver's Love is in the Air aura.
        const LOVE_IS_IN_THE_AIR: u32 = 27_741;
        /// Love Token.
        const LOVE_TOKEN: u32 = 21_815;
        let [friendship, adoration] = pair;
        let outcome = if urand(0, 5) == 0 {
            HEARTBROKEN
        } else if !self.holds_aura(player, ADORED) {
            self.trigger(player, ADORED, player);
            adoration
        } else {
            friendship
        };
        self.trigger(player, outcome, player);
        self.remove_auras_due_to_spell(giver, LOVE_IS_IN_THE_AIR);
        self.take_item(player, LOVE_TOKEN, 1);
    }
}
