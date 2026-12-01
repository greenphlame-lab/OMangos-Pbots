//! Uldaman instance script (map 70): the two altar events, their doors, and Archaedas's treasure.
//!
//! **Altar of the Keepers** (GO 130511, ritual spell 11568 → `SEND_EVENT` 2228,
//! [`EventAltarKeeper`]): completing the ritual hands every Stone Keeper the activating player and
//! starts the altar event. The instance then rouses one petrified keeper every 5 s (the map pulse
//! notifies [`StoneKeeperAi`], which sheds its Stoned immunity and falls on the starter — or a
//! living player within 50 yd, or resets the whole event when nobody is left). Each keeper death
//! re-arms the 5 s pulse; any keeper evade resets the event (dead keepers respawn); the temple
//! doors open when the last keeper dies. The **Ancient Treasure** chest respawns for the hour
//! after Archaedas dies (its `spawntimesecs` is negative — script-raised only).
//!
//! Also ports **Archaedas** ([`ArchaedasAi`]) — the stone titan watcher who stands frozen and
//! untouchable until a player activates the **Altar of Archaedas** ([`EventAltarArchaedas`], the
//! independent `event_spell_altar_boss_aggro` path, driven by his own AI rather than the
//! entity-blind instance `Update`): he breaks free, charges the activator, and through the fight
//! rouses his stoned vault guard ([`AwakenVaultWarder`] / [`AwakenEarthenArchaedas`]).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/uldaman/`
//! [`instance_uldaman`], [`boss_archaedas`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, EventScript, MapEffect, MapScript, SpellScript,
};
use world_core::world::{EventCtx, ScriptCtx};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// The Stone Keeper altar event slot. upstream: `uldaman.h` `TYPE_ALTAR_EVENT`.
pub const TYPE_ALTAR_EVENT: u32 = 1;
/// The Archaedas slot. upstream: `TYPE_ARCHAEDAS`.
pub const TYPE_ARCHAEDAS: u32 = 2;

/// A Stone Keeper guarding the altar; the doors open when all are dead. upstream: `NPC_STONE_KEEPER`.
const NPC_STONE_KEEPER: u32 = 4857;
/// Archaedas, whose death opens the Ancient Vault. upstream: `NPC_ARCHAEDAS`.
const NPC_ARCHAEDAS: u32 = 2748;

/// The two temple doors opened by the altar event. upstream: `GO_TEMPLE_DOOR_UPPER` / `_LOWER`.
const GO_TEMPLE_DOOR_UPPER: u32 = 124_367;
const GO_TEMPLE_DOOR_LOWER: u32 = 141_869;
/// The Ancient Vault opened on Archaedas's death. upstream: `GO_ANCIENT_VAULT`.
const GO_ANCIENT_VAULT: u32 = 124_369;
/// The chest raised for an hour when Archaedas dies (`spawntimesecs` -14400 — script-raised only).
/// upstream: `GO_ANCIENT_TREASURE`.
const GO_ANCIENT_TREASURE: u32 = 141_979;

/// The 5 s beat between keeper awakenings. upstream: the `m_uiKeeperCooldown = 5000` arms.
const KEEPER_AWAKEN_PULSE_MS: u32 = 5_000;

/// upstream: `instance_uldaman` (`InstanceData` for map 70).
#[derive(Default)]
pub struct InstanceUldaman {
    /// Altar-event slot state. upstream: `m_auiEncounter[0]`.
    altar_event: u32,
    /// Archaedas slot state. upstream: `m_auiEncounter[1]`.
    archaedas: u32,
    /// Stone Keepers spawned on the altar, in creation order. upstream: `m_lKeepers`.
    keepers: Vec<ObjectGuid>,
    /// Keepers currently dead — the pulse skips them, a reset respawns them. upstream: the
    /// `!pKeeper->IsAlive()` checks made against the live `Creature*`s.
    dead_keepers: Vec<ObjectGuid>,
    /// Keepers already roused and fighting — the pulse skips them too. Maintained from the
    /// enter-combat/evade hooks (this script has no live-entity reads). upstream: the
    /// `pKeeper->GetVictim()` check.
    engaged_keepers: Vec<ObjectGuid>,
    /// Stone Keepers slain. upstream: `m_uiStoneKeepersFallen`.
    keepers_fallen: u32,
    /// Countdown to the next keeper awakening (`0` = disarmed). upstream: `m_uiKeeperCooldown`.
    keeper_cooldown_ms: u32,
    /// Effects queued for the map. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

/// The ten Cleft Scorpids' spawn group; wiping it out releases Annora. upstream: the `700000` in
/// `OnCreatureGroupDespawn`.
const SPAWN_GROUP_CLEFT_SCORPIDS: u32 = 700_000;
/// The custom worldstate variable that gates Annora's (Master Enchanter) spawn group 700001.
/// upstream: WorldStateDefines.h `WORLD_STATE_CUSTOM_SPAWN_ANNORA`.
const WORLD_STATE_CUSTOM_SPAWN_ANNORA: i32 = 700_001;

impl InstanceUldaman {
    /// Respawns every dead keeper, restoring the altar line-up. upstream:
    /// `instance_uldaman::DoResetKeeperEvent`.
    fn reset_keeper_event(&mut self) {
        for &keeper in &self.dead_keepers {
            self.pending.push(MapEffect::RespawnCreature(keeper));
        }
        self.dead_keepers.clear();
    }
}

impl MapScript for InstanceUldaman {
    fn on_creature_group_despawn(&mut self, group_id: u32, _worldstate_condition: u32) {
        // The Cleft Scorpids are wiped out: Annora's gate opens and she spawns. upstream:
        // `instance_uldaman::OnCreatureGroupDespawn`.
        if group_id == SPAWN_GROUP_CLEFT_SCORPIDS {
            self.pending.push(MapEffect::SetWorldStateVariable {
                id: WORLD_STATE_CUSTOM_SPAWN_ANNORA,
                value: 1,
            });
        }
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_ALTAR_EVENT => {
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_TEMPLE_DOOR_UPPER));
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_TEMPLE_DOOR_LOWER));
                } else if value == ENCOUNTER_IN_PROGRESS {
                    // upstream: "Also do a reset before starting the event - this will respawn
                    // dead Keepers", then arm the first 5 s awaken pulse.
                    self.reset_keeper_event();
                    self.keeper_cooldown_ms = KEEPER_AWAKEN_PULSE_MS;
                } else if value == ENCOUNTER_NOT_STARTED {
                    self.reset_keeper_event();
                    self.keepers_fallen = 0;
                }
                self.altar_event = value;
            }
            TYPE_ARCHAEDAS => {
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_ANCIENT_VAULT));
                    // Raise the Ancient Treasure for the hour after the kill; holding the
                    // negative-`spawntimesecs` chest dormant until now is the engine's
                    // dormant-at-load half (finding G-6).
                    // upstream: `DoRespawnGameObject(GO_ANCIENT_TREASURE, HOUR)`.
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_ANCIENT_TREASURE,
                        despawn_secs: 3_600,
                    });
                }
                self.archaedas = value;
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            TYPE_ALTAR_EVENT => self.altar_event,
            TYPE_ARCHAEDAS => self.archaedas,
            _ => ENCOUNTER_NOT_STARTED,
        }
    }

    fn on_creature_create(
        &mut self,
        entry: u32,
        guid: ObjectGuid,
        _position: world_core::entities::Position,
    ) {
        // upstream: OnCreatureCreate collects the altar's Stone Keepers (`m_lKeepers`). A keeper
        // spawning back in (respawn) is alive and idle again.
        if entry == NPC_STONE_KEEPER {
            if !self.keepers.contains(&guid) {
                self.keepers.push(guid);
            }
            self.dead_keepers.retain(|&keeper| keeper != guid);
            self.engaged_keepers.retain(|&keeper| keeper != guid);
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // A door spawning into an already-cleared instance opens at once (reload).
        match entry {
            GO_TEMPLE_DOOR_UPPER | GO_TEMPLE_DOOR_LOWER if self.altar_event == ENCOUNTER_DONE => {
                self.pending.push(MapEffect::UseDoorOrButton(entry));
            }
            GO_ANCIENT_VAULT if self.archaedas == ENCOUNTER_DONE => {
                self.pending.push(MapEffect::UseDoorOrButton(entry));
            }
            _ => {}
        }
    }

    fn on_creature_enter_combat(&mut self, entry: u32, guid: ObjectGuid) {
        // A roused keeper is fighting — the awaken pulse must not pick it again. upstream: the
        // `pKeeper->GetVictim()` skip in `Update`.
        if entry == NPC_STONE_KEEPER && !self.engaged_keepers.contains(&guid) {
            self.engaged_keepers.push(guid);
        }
    }

    fn on_creature_evade(&mut self, entry: u32, guid: ObjectGuid) {
        // Any keeper resetting home unwinds the whole altar event (dead keepers respawn, the
        // tally clears; the keeper's own EventAI re-stones it as it arrives). upstream:
        // `OnCreatureEvade` → `SetData(TYPE_ALTAR_EVENT, NOT_STARTED)`.
        if entry == NPC_STONE_KEEPER {
            self.engaged_keepers.retain(|&keeper| keeper != guid);
            self.set_data(TYPE_ALTAR_EVENT, ENCOUNTER_NOT_STARTED);
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        match entry {
            NPC_STONE_KEEPER => {
                // upstream: the last keeper's death completes the altar event (opens the doors);
                // any earlier death re-arms the 5 s pulse for the next awakening.
                self.engaged_keepers.retain(|&keeper| keeper != guid);
                if !self.dead_keepers.contains(&guid) {
                    self.dead_keepers.push(guid);
                }
                self.keepers_fallen += 1;
                if !self.keepers.is_empty()
                    && self.keepers_fallen >= u32::try_from(self.keepers.len()).unwrap_or(u32::MAX)
                {
                    self.set_data(TYPE_ALTAR_EVENT, ENCOUNTER_DONE);
                } else {
                    self.keeper_cooldown_ms = KEEPER_AWAKEN_PULSE_MS;
                }
            }
            NPC_ARCHAEDAS => self.set_data(TYPE_ARCHAEDAS, ENCOUNTER_DONE),
            _ => {}
        }
    }

    fn update(&mut self, diff: u32) {
        // The keeper-awaken pulse, live only while the altar event runs. upstream:
        // `instance_uldaman::Update`.
        if self.altar_event != ENCOUNTER_IN_PROGRESS || self.keeper_cooldown_ms == 0 {
            return;
        }
        if self.keeper_cooldown_ms > diff {
            self.keeper_cooldown_ms -= diff;
            return;
        }
        self.keeper_cooldown_ms = 0;
        // Rouse the first alive, out-of-combat keeper; its AI sheds the petrification and picks
        // the victim (or resets the event when no player is left). upstream: the keeper loop
        // (`IsAlive() && !GetVictim()`) → `RemoveAurasDueToSpell(SPELL_STONED)` + `AttackStart`.
        let stoned = self.keepers.iter().copied().find(|keeper| {
            !self.dead_keepers.contains(keeper) && !self.engaged_keepers.contains(keeper)
        });
        if let Some(keeper) = stoned {
            self.pending.push(MapEffect::NotifyCreature {
                target: keeper,
                sender: ObjectGuid::EMPTY,
                event: KEEPER_EVENT_AWAKEN,
            });
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

// ── the Altar of the Keepers ───────────────────────────────────────────────────────────────────
// upstream: instance_uldaman.cpp StartEvent(EVENT_ID_ALTAR_KEEPER) + Update. The ritual on the
// Altar of The Keepers starts the event; the instance then rouses the petrified Stone Keepers one
// at a time — each sheds its Stoned immunity and attacks the player who lit the altar.

/// Tells a keeper who completed the altar ritual (the sender is the activating player). A local
/// action id (only [`StoneKeeperAi`] reads it). upstream: `m_playerGuid` (`DATA_EVENT_STARTER`),
/// held per keeper here — the map's data slots carry only `u32`.
const KEEPER_EVENT_RITUAL: u32 = 1;
/// The instance's 5 s pulse telling one keeper to awaken. A local action id. upstream: the
/// `Update` keeper-loop body.
const KEEPER_EVENT_AWAKEN: u32 = 2;

/// How far around the altar's activator the ritual reaches the keepers. upstream: the instance's
/// whole-map keeper list (`m_lKeepers`); all four stand in the Temple Hall within this.
const KEEPER_ALTAR_RANGE: f32 = 100.0;
/// The reach of the awakening keeper's fallback player search. upstream:
/// `pPlayer->IsWithinDistInMap(pKeeper, 50.0f)`.
const KEEPER_PLAYER_RANGE: f32 = 50.0;

/// `event_spell_altar_boss_aggro` for the Altar of The Keepers (`SEND_EVENT` 2228, ritual spell
/// 11568): completing the ritual hands every Stone Keeper the activating player, then starts the
/// altar event — re-armable only while it has not started. upstream:
/// `ProcessEventId_event_spell_altar_boss_aggro` → `instance_uldaman::StartEvent`.
pub struct EventAltarKeeper;

impl EventScript for EventAltarKeeper {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // The starter is recorded regardless of the event state (upstream overwrites
        // `m_playerGuid` before the NOT_STARTED gate).
        for keeper in ctx.creatures_near_source(&[NPC_STONE_KEEPER], KEEPER_ALTAR_RANGE) {
            ctx.notify(keeper, KEEPER_EVENT_RITUAL);
        }
        if ctx.map_get_data(TYPE_ALTAR_EVENT) == ENCOUNTER_NOT_STARTED {
            ctx.map_set_data(TYPE_ALTAR_EVENT, ENCOUNTER_IN_PROGRESS);
        }
    }
}

/// A petrified Stone Keeper (4857): inert under its Stoned addon aura (its Trample and death
/// Self Destruct stay EventAI-driven) until the instance's awaken pulse rouses it. upstream: the
/// keeper half of `instance_uldaman::Update` (the keepers carry no C++ AI of their own).
#[derive(Default)]
pub struct StoneKeeperAi {
    /// The player who lit the altar, attacked on awakening. upstream: `m_playerGuid`.
    starter: Option<ObjectGuid>,
}

impl CreatureScript for StoneKeeperAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.starter = None;
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        match event {
            KEEPER_EVENT_RITUAL => self.starter = Some(sender),
            KEEPER_EVENT_AWAKEN => {
                // The starter if still alive on the map, else a living non-GM player close by —
                // and when nobody is left, the whole event resets. upstream: the
                // `GetPlayer(m_playerGuid)` / `GetPlayerInMap(true, false)` + 50 yd fallback in
                // `Update`, ending in `SetData(TYPE_ALTAR_EVENT, NOT_STARTED)`.
                let target = self
                    .starter
                    .filter(|&player| ctx.unit_alive(player))
                    .or_else(|| {
                        ctx.players_within_guids(KEEPER_PLAYER_RANGE)
                            .into_iter()
                            .find(|&player| ctx.unit_alive(player) && !ctx.is_gamemaster(player))
                    });
                let Some(target) = target else {
                    ctx.map_set_data(TYPE_ALTAR_EVENT, ENCOUNTER_NOT_STARTED);
                    return;
                };
                shed_stoned(ctx);
                let me = ctx.me();
                ctx.start_attack(me, target);
            }
            _ => {}
        }
    }
}

// ── boss_archaedas ─────────────────────────────────────────────────────────────────────────────
// upstream: boss_archaedas.cpp. The stone titan watcher stands frozen and uninteractible (so the
// engine's proximity aggro leaves him be) until a player activates the Altar of Archaedas; he then
// breaks free over three beats, charges the activator, and through the fight rouses his stoned vault
// guard — every Earthen Guardian at two-thirds health, the Vault Warders at one-third, and a steady
// trickle of stoned wardens until none remain — while Ground Tremor shakes the hall.

/// His combat + awaken lines. upstream: `SAY_*` / `EMOTE_*` in `boss_archaedas.cpp`.
const SAY_AGGRO: i32 = -1_070_001;
const SAY_AWAKE_GUARDIANS: i32 = -1_070_002;
const SAY_AWAKE_WARDERS: i32 = -1_070_003;
const SAY_UNIT_SLAIN: i32 = -1_070_004;
const EMOTE_BREAKS_FREE: i32 = -1_070_005;

/// upstream: the `SPELL_*` block in `boss_archaedas.cpp` / `uldaman.h`.
const SPELL_ARCHAEDAS_AWAKEN_VISUAL: u32 = 10_347;
const SPELL_GROUND_TREMOR: u32 = 6_524;
/// Rouses every stoned Earthen Guardian (7076) near him (a script-target `AoE`). upstream:
/// `SPELL_AWAKEN_EARTHEN_GUARDIAN`.
const SPELL_AWAKEN_EARTHEN_GUARDIAN: u32 = 10_252;
/// Rouses the two stoned Vault Warders (10120). upstream: `SPELL_AWAKEN_VAULT_WARDER`.
const SPELL_AWAKEN_VAULT_WARDER: u32 = 10_258;
/// Rouses the single nearest stoned warden (7077 / 7309). upstream: `SPELL_AWAKEN_EARTHEN_DWARF`.
const SPELL_AWAKEN_EARTHEN_DWARF: u32 = 10_259;
/// The petrification the statues wear until roused. upstream: `SPELL_STONED`.
const SPELL_STONED: u32 = 10_255;
/// His own freeze-in-place animation while dormant. upstream: `SPELL_FREEZE_ANIM`.
const SPELL_FREEZE_ANIM: u32 = 16_245;

/// The stoned wardens Archaedas rouses one at a time. upstream: `NPC_HALLSHAPER` / `NPC_CUSTODIAN`.
const NPC_HALLSHAPER: u32 = 7_077;
const NPC_CUSTODIAN: u32 = 7_309;

/// Cleared when he breaks free so players can fight him. upstream: `UNIT_FLAG_UNINTERACTIBLE`.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: `UnitDefines.h`.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: `UnitDefines.h`.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// The rooting `UNIT_FIELD_FLAGS` bit the Stoned aura script uses for its `UNIT_STAT_ROOT`.
/// upstream: `UNIT_FLAG_DISABLE_MOVE` / the `clearUnitState(UNIT_STAT_ROOT)` of spell 10254.
const UNIT_FLAG_DISABLE_MOVE: u32 = 0x0000_0004;

/// Sheds a statue's (`ctx.me`) petrification: strips the Stoned aura and unwinds the immunity /
/// uninteractible flags and root its aura script set. Upstream that unwind rides Stoned's removal
/// recast of 10254, whose `EffectDummy` case this engine does not script — so it is applied
/// directly here. upstream: `Unit::RemoveAurasDueToSpell(SPELL_STONED)` +
/// `Spell::EffectDummy` case 10254 ("Stone Dwarf Awaken Visual", `SpellEffects.cpp`).
fn shed_stoned(ctx: &mut ScriptCtx<'_>) {
    ctx.remove_aura(SPELL_STONED);
    ctx.set_unit_flag(
        UNIT_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC | UNIT_FLAG_UNINTERACTIBLE,
        false,
    );
    ctx.set_unit_flag(UNIT_FLAG_DISABLE_MOVE, false);
}

/// How far Archaedas reaches to rouse a stoned warden. upstream: the instance's whole-room warden
/// list (`m_lWardens`); they all stand within this of him.
const ARCHAEDAS_WARDEN_RANGE: f32 = 100.0;

/// The notify code the Altar of Archaedas event sends the boss, carrying the activating player as
/// the sender so the awakened boss knows whom to charge. A local action id (this script alone reads it).
const EVENT_ARCHAEDAS_AWAKEN: u32 = 1;

/// Whether the next mass awaken is due: the thresholds walk down in thirds — Earthen Guardians at
/// 66.6% (`hp_phase` 1), Vault Warders at 33.2% (`hp_phase` 2), and nothing after that (the third
/// threshold is negative, so it can never be met). `health_pct` is a 0.0–1.0 fraction, so upstream's
/// 0–100 threshold is scaled here rather than in the literals. upstream:
/// `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/uldaman/boss_archaedas.cpp`
/// `boss_archaedasAI::UpdateAI`'s `GetHealthPercent() < 100.0f - 33.4f * (float)m_uiHpPhaseCheck`.
fn archaedas_phase_due(health_pct: f32, hp_phase: u8) -> bool {
    health_pct < (100.0 - 33.4 * f32::from(hp_phase)) / 100.0
}

/// Whether he still rouses stoned wardens — he stops once he is down to a third. upstream:
/// `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/uldaman/boss_archaedas.cpp`
/// `boss_archaedasAI::UpdateAI`'s `!m_bDwarvesAwaken && GetHealthPercent() >= 33.0f`.
fn archaedas_rouses_dwarves(health_pct: f32) -> bool {
    health_pct >= ARCHAEDAS_DWARF_MIN_PCT
}

/// He only rouses wardens while at or above this health fraction (`health_pct` is 0.0–1.0).
/// upstream: the `GetHealthPercent() >= 33.0f`.
const ARCHAEDAS_DWARF_MIN_PCT: f32 = 0.33;

/// upstream: `boss_archaedasAI`.
pub struct ArchaedasAi {
    /// Beat timer for the break-free sequence. upstream: `m_uiAwakeningTimer`.
    awakening_ms: u32,
    /// Which break-free beat is next (0 visual → 1 emote → 2 aggro). upstream: `m_uiSubevent`.
    subevent: u8,
    awaken_dwarf_ms: u32,
    tremor_ms: u32,
    /// Which health-gated awaken is next (1 → Earthen Guardians at 66%, 2 → Vault Warders at 33%).
    /// upstream: `m_uiHpPhaseCheck`.
    hp_phase: u8,
    /// Set once no stoned warden remains to rouse. upstream: `m_bDwarvesAwaken`.
    dwarves_awaken: bool,
    /// The player who activated the altar, charged when he breaks free. upstream:
    /// `m_pInstance->GetGuid(DATA_EVENT_STARTER)`.
    starter: Option<ObjectGuid>,
}

impl Default for ArchaedasAi {
    fn default() -> Self {
        ArchaedasAi {
            awakening_ms: 1_000,
            subevent: 0,
            awaken_dwarf_ms: 10_000,
            tremor_ms: urand(7_000, 14_000),
            hp_phase: 1,
            dwarves_awaken: false,
            starter: None,
        }
    }
}

/// The nearest alive, out-of-combat stoned warden (7077 / 7309) in the hall, or `None` when all
/// have been roused. upstream: `instance_uldaman::GetClosestDwarfNotInCombat`.
fn closest_stoned_warden(ctx: &ScriptCtx<'_>) -> Option<ObjectGuid> {
    let me = ctx.position();
    [NPC_HALLSHAPER, NPC_CUSTODIAN]
        .into_iter()
        .flat_map(|entry| ctx.creatures_near(entry, ARCHAEDAS_WARDEN_RANGE))
        .filter(|&warden| ctx.creature_victim(warden).is_none())
        .filter_map(|warden| {
            ctx.unit_position(warden).map(|p| {
                let d2 = (me.0 - p.0).powi(2) + (me.1 - p.1).powi(2) + (me.2 - p.2).powi(2);
                (warden, d2)
            })
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(warden, _)| warden)
}

impl CreatureScript for ArchaedasAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = ArchaedasAi::default();
        // Freeze him in place and untouchable until the altar wakes him — the UNINTERACTIBLE flag is
        // what keeps the engine's proximity aggro from pulling him early. upstream: Reset's
        // freeze-anim self-cast + the UNINTERACTIBLE flag.
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_FREEZE_ANIM)`.
        let me = ctx.me();
        ctx.cast_with_flags(Some(me), SPELL_FREEZE_ANIM, 0);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        // The altar tells him who pulled it; his break-free beat then charges that player.
        if event == EVENT_ARCHAEDAS_AWAKEN {
            self.starter = Some(sender);
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_UNIT_SLAIN, None);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_ARCHAEDAS, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_ARCHAEDAS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_ARCHAEDAS, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The out-of-combat break-free sequence, driven while the altar holds his slot at SPECIAL.
        // upstream: the `GetData(TYPE_ARCHAEDAS) == SPECIAL` block in UpdateAI.
        if ctx.map_get_data(TYPE_ARCHAEDAS) == ENCOUNTER_SPECIAL {
            if self.awakening_ms <= diff {
                let me = ctx.me();
                match self.subevent {
                    0 => {
                        ctx.cast(me, SPELL_ARCHAEDAS_AWAKEN_VISUAL);
                        self.awakening_ms = 2_000;
                    }
                    1 => {
                        ctx.script_text(EMOTE_BREAKS_FREE, None);
                        self.awakening_ms = 3_000;
                    }
                    2 => {
                        ctx.script_text(SAY_AGGRO, None);
                        ctx.remove_aura(SPELL_FREEZE_ANIM);
                        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
                        // Charge the activator. (If they died / left during the 5 s break-free, he is
                        // simply free and hostile — the engine's sight aggro pulls the next player; the
                        // upstream EnterEvadeMode re-freeze is unreachable from a re-entrant `update`.)
                        if let Some(starter) = self.starter.filter(|&p| ctx.unit_alive(p)) {
                            ctx.start_attack(me, starter);
                        }
                        // The fight is on. Set IN_PROGRESS here rather than leaning on the `aggro`
                        // hook: that hook fires from `start_attack` re-entrantly inside this `update`
                        // and is swallowed by the script re-entrancy guard, so it would never run for
                        // the awaken engage. This also flips the slot off SPECIAL, ending this block.
                        ctx.map_set_data(TYPE_ARCHAEDAS, ENCOUNTER_IN_PROGRESS);
                    }
                    _ => {}
                }
                self.subevent = self.subevent.saturating_add(1);
            } else {
                self.awakening_ms -= diff;
            }
        }

        let Some(_victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();

        // Health-gated mass awaken: Earthen Guardians at 66%, Vault Warders at 33%.
        // upstream: the `GetHealthPercent() < 100 - 33.4 * m_uiHpPhaseCheck` arm.
        if archaedas_phase_due(ctx.health_pct(), self.hp_phase) {
            let (spell, line) = if self.hp_phase == 1 {
                (SPELL_AWAKEN_EARTHEN_GUARDIAN, SAY_AWAKE_GUARDIANS)
            } else {
                (SPELL_AWAKEN_VAULT_WARDER, SAY_AWAKE_WARDERS)
            };
            if ctx.cast(me, spell) {
                ctx.script_text(line, None);
                self.hp_phase += 1;
            }
        }

        // Rouse one more stoned warden every ~10 s until none remain (and only above one-third).
        // upstream: the `!m_bDwarvesAwaken && GetHealthPercent() >= 33` arm.
        if !self.dwarves_awaken && archaedas_rouses_dwarves(ctx.health_pct()) {
            if self.awaken_dwarf_ms <= diff {
                if let Some(warden) = closest_stoned_warden(ctx) {
                    if ctx.cast(warden, SPELL_AWAKEN_EARTHEN_DWARF) {
                        self.awaken_dwarf_ms = urand(9_000, 12_000);
                    }
                } else {
                    self.dwarves_awaken = true;
                }
            } else {
                self.awaken_dwarf_ms -= diff;
            }
        }

        if self.tremor_ms <= diff {
            if ctx.cast(me, SPELL_GROUND_TREMOR) {
                self.tremor_ms = urand(8_000, 17_000);
            }
        } else {
            self.tremor_ms -= diff;
        }
    }
}

/// `spell_awaken_vault_warder` (10258): the dummy effect rouses each struck Vault Warder.
/// upstream: `AwakenVaultWarder::OnEffectExecute`.
pub struct AwakenVaultWarder;

impl SpellScript for AwakenVaultWarder {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        awaken_statue(ctx, caster);
    }
}

/// `spell_awaken_earthen_archaedas` (10252 Awaken Earthen Guardians + 10259 Awaken Earthen Dwarf):
/// the dummy aura's application rouses each struck statue. upstream: `AwakenEarthenArchaedas::OnApply`.
pub struct AwakenEarthenArchaedas;

impl AuraScript for AwakenEarthenArchaedas {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, _eff_index: usize) {
        awaken_statue(ctx, caster);
    }
}

/// Rouses a statue (`ctx.me`): it sheds its Stoned petrification and falls on whatever Archaedas
/// (the spell's `caster`) is fighting. upstream: both scripts'
/// `RemoveAurasDueToSpell(SPELL_STONED)` + `AttackStart(archaedas->GetVictim())`.
fn awaken_statue(ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
    shed_stoned(ctx);
    if let Some(victim) = ctx.creature_victim(caster) {
        let me = ctx.me();
        ctx.start_attack(me, victim);
    }
}

/// `event_spell_altar_boss_aggro` for the Altar of Archaedas (`SEND_EVENT` 2268): activating the
/// altar rouses Archaedas — it hands him the activating player and flips his slot to SPECIAL so his
/// AI runs the break-free sequence. Re-armable only while the encounter has not started or has reset.
/// upstream: `ProcessEventId_event_spell_altar_boss_aggro` → `instance_uldaman::StartEvent`.
pub struct EventAltarArchaedas;

impl EventScript for EventAltarArchaedas {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        let state = ctx.map_get_data(TYPE_ARCHAEDAS);
        if state != ENCOUNTER_NOT_STARTED && state != ENCOUNTER_FAIL {
            return;
        }
        // He is a fixed spawn beside the altar; hand him the starter, then arm SPECIAL.
        if let Some(archaedas) = ctx.nearest_creature(NPC_ARCHAEDAS, ARCHAEDAS_WARDEN_RANGE) {
            ctx.notify(archaedas, EVENT_ARCHAEDAS_AWAKEN);
            ctx.map_set_data(TYPE_ARCHAEDAS, ENCOUNTER_SPECIAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, MapEffect, MapScript,
    };

    use super::{
        GO_ANCIENT_TREASURE, GO_ANCIENT_VAULT, GO_TEMPLE_DOOR_LOWER, GO_TEMPLE_DOOR_UPPER,
        InstanceUldaman, KEEPER_AWAKEN_PULSE_MS, KEEPER_EVENT_AWAKEN, NPC_ARCHAEDAS,
        NPC_STONE_KEEPER, TYPE_ALTAR_EVENT, TYPE_ARCHAEDAS, archaedas_phase_due,
        archaedas_rouses_dwarves,
    };

    /// Archaedas (2748) is a fixed level-47 boss pool — `creature_template.minlevelhealth` checked
    /// by number in `vanilla`.
    const ARCHAEDAS_HEALTH: u32 = 29_850;

    #[expect(
        clippy::cast_precision_loss,
        reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
    )]
    fn archaedas_pct(health: u32) -> f32 {
        health as f32 / ARCHAEDAS_HEALTH as f32
    }

    /// The two mass awakens are thirds of the fight, not free adds on the pull: the Earthen
    /// Guardians come at 66.6% and the Vault Warders at 33.2%, and the (negative) third threshold
    /// can never be met.
    ///
    /// upstream:
    /// `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/uldaman/boss_archaedas.cpp`
    /// `boss_archaedasAI::UpdateAI`
    #[test]
    fn archaedas_awakens_his_statues_in_thirds() {
        // Phase 1 (Earthen Guardians) waits for 66.6%.
        assert!(
            !archaedas_phase_due(archaedas_pct(ARCHAEDAS_HEALTH), 1),
            "the guardians must not rise the instant he is pulled"
        );
        // 66.6% of 29_850 is 19_880.1: at 19_881 he holds, at 19_880 they rise.
        assert!(!archaedas_phase_due(archaedas_pct(19_881), 1));
        assert!(archaedas_phase_due(archaedas_pct(19_880), 1));
        // Phase 2 (Vault Warders) waits for 33.2%; 66.6% is nowhere near it.
        assert!(!archaedas_phase_due(archaedas_pct(19_880), 2));
        // 33.2% of 29_850 is 9910.2: at 9911 he holds, at 9910 the warders rise.
        assert!(!archaedas_phase_due(archaedas_pct(9_911), 2));
        assert!(archaedas_phase_due(archaedas_pct(9_910), 2));
        // Phase 3's threshold is -0.2% — unreachable even at one hit point.
        assert!(!archaedas_phase_due(archaedas_pct(1), 3));
    }

    /// He rouses one stoned warden every ~10 s, but only in the top two thirds of his pool.
    ///
    /// upstream:
    /// `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/uldaman/boss_archaedas.cpp`
    /// `boss_archaedasAI::UpdateAI`
    #[test]
    fn archaedas_stops_rousing_wardens_below_a_third() {
        assert!(
            archaedas_rouses_dwarves(archaedas_pct(ARCHAEDAS_HEALTH)),
            "a full-health Archaedas must still rouse wardens"
        );
        // A third of 29_850 is 9850.5: at 9851 he rouses, at 9850 he stops.
        assert!(archaedas_rouses_dwarves(archaedas_pct(9_851)));
        assert!(!archaedas_rouses_dwarves(archaedas_pct(9_850)));
    }

    /// A throwaway spawn position (this instance ignores where its keepers stand).
    fn origin() -> world_core::entities::Position {
        world_core::entities::Position {
            map: 0,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// The `n`th Stone Keeper's guid.
    fn keeper(n: u32) -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, NPC_STONE_KEEPER, n)
    }

    /// The instance's awaken pulse aimed at `keeper`.
    fn awaken_pulse(keeper: ObjectGuid) -> MapEffect {
        MapEffect::NotifyCreature {
            target: keeper,
            sender: ObjectGuid::EMPTY,
            event: KEEPER_EVENT_AWAKEN,
        }
    }

    /// A fresh instance with four Stone Keepers spawned.
    fn with_keepers() -> InstanceUldaman {
        let mut uld = InstanceUldaman::default();
        for n in 1..=4 {
            uld.on_creature_create(NPC_STONE_KEEPER, keeper(n), origin());
        }
        uld
    }

    #[test]
    fn the_temple_doors_open_only_after_every_keeper_dies() {
        // Arrange: four Stone Keepers spawned.
        let mut uld = with_keepers();

        // Act: kill three — no doors yet; the fourth opens both temple doors.
        for n in 1..=3 {
            uld.on_creature_death(NPC_STONE_KEEPER, keeper(n));
        }
        let before = uld.take_effects();
        uld.on_creature_death(NPC_STONE_KEEPER, keeper(4));
        let on_last = uld.take_effects();

        // Assert
        assert!(
            !before
                .iter()
                .any(|effect| matches!(effect, MapEffect::UseDoorOrButton(_))),
            "doors stay shut while keepers remain"
        );
        assert!(on_last.contains(&MapEffect::UseDoorOrButton(GO_TEMPLE_DOOR_UPPER)));
        assert!(on_last.contains(&MapEffect::UseDoorOrButton(GO_TEMPLE_DOOR_LOWER)));
        assert_eq!(uld.get_data(TYPE_ALTAR_EVENT), ENCOUNTER_DONE);
    }

    #[test]
    fn the_altar_event_rouses_one_stoned_keeper_per_pulse() {
        // Arrange: the ritual completed (event 2228 flipped the slot to IN_PROGRESS).
        let mut uld = with_keepers();
        uld.set_data(TYPE_ALTAR_EVENT, ENCOUNTER_IN_PROGRESS);
        let _ = uld.take_effects();

        // Act: 5 s elapse — the first keeper is told to awaken, and only once.
        uld.update(KEEPER_AWAKEN_PULSE_MS - 1);
        let early = uld.take_effects();
        uld.update(1);
        let first = uld.take_effects();
        uld.update(60_000);
        let idle = uld.take_effects();

        // Assert: one pulse at exactly 5 s, disarmed until the next keeper death.
        assert!(early.is_empty(), "the pulse waits the full 5 s");
        assert_eq!(first, vec![awaken_pulse(keeper(1))]);
        assert!(idle.is_empty(), "no re-pulse before a keeper dies");
    }

    #[test]
    fn a_keeper_death_arms_the_next_awakening_skipping_the_fallen_and_fighting() {
        // Arrange: event running, first keeper roused and fighting.
        let mut uld = with_keepers();
        uld.set_data(TYPE_ALTAR_EVENT, ENCOUNTER_IN_PROGRESS);
        uld.update(KEEPER_AWAKEN_PULSE_MS);
        uld.on_creature_enter_combat(NPC_STONE_KEEPER, keeper(1));
        let _ = uld.take_effects();

        // Act: it dies — 5 s later the next stoned keeper is roused.
        uld.on_creature_death(NPC_STONE_KEEPER, keeper(1));
        uld.update(KEEPER_AWAKEN_PULSE_MS);

        // Assert
        assert_eq!(uld.take_effects(), vec![awaken_pulse(keeper(2))]);
    }

    #[test]
    fn a_keeper_evade_resets_the_altar_event_and_respawns_the_fallen() {
        // Arrange: event running, first keeper awakened and slain.
        let mut uld = with_keepers();
        uld.set_data(TYPE_ALTAR_EVENT, ENCOUNTER_IN_PROGRESS);
        uld.update(KEEPER_AWAKEN_PULSE_MS);
        uld.on_creature_enter_combat(NPC_STONE_KEEPER, keeper(1));
        uld.on_creature_death(NPC_STONE_KEEPER, keeper(1));
        let _ = uld.take_effects();

        // Act: the second keeper evades home.
        uld.on_creature_enter_combat(NPC_STONE_KEEPER, keeper(2));
        uld.on_creature_evade(NPC_STONE_KEEPER, keeper(2));
        let on_reset = uld.take_effects();

        // Assert: the event unwinds and the dead keeper respawns; a full fresh run (all four
        // deaths) is needed again for the doors.
        assert_eq!(uld.get_data(TYPE_ALTAR_EVENT), ENCOUNTER_NOT_STARTED);
        assert!(on_reset.contains(&MapEffect::RespawnCreature(keeper(1))));
        uld.on_creature_create(NPC_STONE_KEEPER, keeper(1), origin());
        uld.set_data(TYPE_ALTAR_EVENT, ENCOUNTER_IN_PROGRESS);
        for n in 1..=3 {
            uld.on_creature_death(NPC_STONE_KEEPER, keeper(n));
        }
        let _ = uld.take_effects();
        uld.on_creature_death(NPC_STONE_KEEPER, keeper(4));
        assert_eq!(uld.get_data(TYPE_ALTAR_EVENT), ENCOUNTER_DONE);
    }

    #[test]
    fn archaedas_death_opens_the_ancient_vault_and_raises_the_treasure() {
        // Arrange
        let mut uld = InstanceUldaman::default();

        // Act
        uld.on_creature_death(NPC_ARCHAEDAS, ObjectGuid::EMPTY);
        let effects = uld.take_effects();

        // Assert: the vault door swings and the Ancient Treasure chest is raised.
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_ANCIENT_VAULT)));
        assert!(effects.contains(&MapEffect::RespawnGameObject {
            entry: GO_ANCIENT_TREASURE,
            despawn_secs: 3_600,
        }));
        assert_eq!(uld.get_data(TYPE_ARCHAEDAS), ENCOUNTER_DONE);
    }
}

#[cfg(test)]
mod annora_tests {
    use world_core::scripts::{MapEffect, MapScript};

    use super::InstanceUldaman;

    /// Wiping out the ten Cleft Scorpids (spawn group 700000) raises the custom worldstate that
    /// gates Annora's spawn group, so the Master Enchanter appears.
    /// upstream: `instance_uldaman.cpp` `OnCreatureGroupDespawn` — `if (pGroup->GetGroupId() ==
    /// 700000) SetVariable(WORLD_STATE_CUSTOM_SPAWN_ANNORA, 1)`.
    #[test]
    fn wiping_the_cleft_scorpids_releases_annora() {
        // Arrange
        let mut uldaman = InstanceUldaman::default();

        // Act
        uldaman.on_creature_group_despawn(700_000, 0);

        // Assert
        assert_eq!(
            uldaman.take_effects(),
            vec![MapEffect::SetWorldStateVariable {
                id: 700_001,
                value: 1,
            }]
        );
    }

    /// Any other group's despawn leaves Annora's gate alone.
    #[test]
    fn another_group_despawning_leaves_annora_gated() {
        let mut uldaman = InstanceUldaman::default();
        uldaman.on_creature_group_despawn(700_001, 700_001);
        assert!(uldaman.take_effects().is_empty());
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

    /// Archaedas's freeze animation is an untriggered cast.
    /// upstream: `boss_archaedas.cpp` `Reset` (`DoCastSpellIfCan(m_creature, SPELL_FREEZE_ANIM)`)
    #[tokio::test]
    async fn archaedas_freezes_with_an_untriggered_cast() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_FREEZE_ANIM)]);
        let player = map.spawn_player();
        let archaedas = map.spawn_creature(NPC_ARCHAEDAS, |_| {});
        let _ = map.sent_opcodes(player);

        ArchaedasAi::default().reset(&mut map.ctx(archaedas));

        assert!(announced(&mut map, player));
    }
}
