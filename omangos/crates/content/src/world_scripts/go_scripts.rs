//! Ports of the world gameobjects in `scripts/world/go_scripts.cpp`: the capital world-buff
//! trophies, the Andorhal watchtower torches, the Tirisfal containment coffer, and the Darkmoon
//! Faire music doodad.
//!
//! Held back from this file (with the precise reason — never a silent omission):
//!   * `go_bubbly_fissure` / `go_ectoplasmic_distiller_trap` — both bind by `ScriptName` in the C++,
//!     and **no `gameobject_template` row carries either name in the 1.12 classic-db this server
//!     loads** (verified: `SELECT count(*) … WHERE scriptname IN (…) = 0`). The pulsing-trap AI would
//!     never be reached; the bindings live in a later DB revision. Genuine data-block.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/go_scripts.cpp`.

use world_core::scripts::{GameObjectScript, GoUseScript};
use world_core::world::{EventCtx, GoSpawnCtx, TempSpawn};

/// upstream: `go_scripts.cpp` `GetClosestCreatureWithEntry(m_go, …, 30.f)`.
const CASTER_RANGE: f32 = 30.0;

/// upstream: `go_scripts.cpp` `SPELL_RALLYING_CRY_OF_THE_DRAGONSLAYER`.
const SPELL_RALLYING_CRY_OF_THE_DRAGONSLAYER: u32 = 22_888;

// The captains who bellow the dragonslayer buff, one per head trophy.
// upstream: `go_scripts.cpp` `NPC_OVERLORD_RUNTHAK` / `_MAJOR_MATTINGLY` / `_HIGH_OVERLORD_SAURFANG`
// / `_FIELD_MARSHAL_AFRASIABI`.
/// Overlord Runthak — casts for Onyxia's head over Orgrimmar.
pub const NPC_OVERLORD_RUNTHAK: u32 = 14_392;
/// Major Mattingly — casts for Onyxia's head over Stormwind.
pub const NPC_MAJOR_MATTINGLY: u32 = 14_394;
/// High Overlord Saurfang — casts for Nefarian's head over Orgrimmar.
pub const NPC_HIGH_OVERLORD_SAURFANG: u32 = 14_720;
/// Field Marshal Afrasiabi — casts for Nefarian's head over Stormwind.
pub const NPC_FIELD_MARSHAL_AFRASIABI: u32 = 14_721;

/// A mounted dragon head (Onyxia's or Nefarian's, Horde or Alliance trophy): when it goes up over
/// the gates, the nearby city captain bellows Rallying Cry of the Dragonslayer across the capital,
/// buffing every player in range. The four head gameobjects each pick their own captain.
///
/// upstream: `go_scripts.cpp` `go_dragon_head` (`JustSpawned`).
pub struct GoDragonHead {
    /// The captain creature entry that casts the buff for this head.
    pub captain: u32,
}

impl GameObjectScript for GoDragonHead {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        if let Some(captain) = ctx.nearest_creature(self.captain, CASTER_RANGE) {
            ctx.creature_cast_triggered(captain, SPELL_RALLYING_CRY_OF_THE_DRAGONSLAYER);
        }
    }
}

/// upstream: `go_scripts.cpp` `SPELL_WARCHIEFS_BLESSING`.
const SPELL_WARCHIEFS_BLESSING: u32 = 16_609;
/// upstream: `go_scripts.cpp` `NPC_THRALL`.
const NPC_THRALL: u32 = 4_949;

/// The Unadorned Spike in Orgrimmar: when a player mounts Warchief Rend Blackhand's head on it,
/// Thrall blesses the Horde city-wide with Warchief's Blessing.
///
/// upstream: `go_scripts.cpp` `go_unadorned_spike` (`OnLootStateChange` → `GO_ACTIVATED`).
pub struct GoUnadornedSpike;

impl GoUseScript for GoUnadornedSpike {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if let Some(thrall) = ctx.nearest_creature(NPC_THRALL, CASTER_RANGE) {
            ctx.creature_cast_triggered(thrall, SPELL_WARCHIEFS_BLESSING);
        }
        // The buff is an additive side effect of using the spike — do not consume the use.
        false
    }
}

// ───────────────────────────── go_andorhal_tower ─────────────────────────────

/// The two factions' "All Along the Watchtowers" quests (Western Plaguelands). upstream:
/// `go_scripts.cpp` `QUEST_ALL_ALONG_THE_WATCHTOWERS_ALLIANCE` / `_HORDE`.
const QUEST_WATCHTOWERS_ALLIANCE: u32 = 5097;
const QUEST_WATCHTOWERS_HORDE: u32 = 5098;

/// One of the four Andorhal towers: lighting a tower's torch credits the matching hidden
/// "Andorhal Tower N" objective creature, but only while the player is on either faction's "All
/// Along the Watchtowers" quest. Each tower GO carries the kill-credit creature entry for its own
/// torch.
///
/// upstream: `go_scripts.cpp` `GOUse_go_andorhal_tower`.
pub struct GoAndorhalTower {
    /// The hidden objective creature this tower credits. upstream: `NPC_ANDORHAL_TOWER_N`.
    pub kill_credit: u32,
}

impl GoUseScript for GoAndorhalTower {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        // upstream: credit the tower's objective only while either Watchtowers quest is incomplete.
        let player = ctx.source();
        let on_quest = ctx.quest_incomplete(player, QUEST_WATCHTOWERS_ALLIANCE)
            || ctx.quest_incomplete(player, QUEST_WATCHTOWERS_HORDE);
        if on_quest {
            ctx.kill_credit(player, self.kill_credit);
        }
        // upstream: `return true` — the GOUse handler fully accounts for the click.
        true
    }
}

// ───────────────────────────── go_containment_coffer ─────────────────────────────

/// The Rift Spawn (Tirisfal) that must click the coffer to spring its linked trap. upstream:
/// `go_scripts.cpp` `NPC_RIFT_SPAWN`.
const NPC_RIFT_SPAWN: u32 = 6492;
/// How long after spawn the coffer waits before looking for a Rift Spawn. upstream:
/// `m_startTimer(2000)`.
const CONTAINMENT_START_MS: u32 = 2000;
/// Radius within which a Rift Spawn can activate the coffer. upstream: the `5.0f`
/// `GetClosestCreatureWithEntry` range.
const RIFT_SPAWN_RANGE: f32 = 5.0;

/// The Tirisfal Containment Coffer (GO 122088, a `GO_TYPE_BUTTON`): a short while after it spawns it
/// looks for a nearby Rift Spawn and makes that creature *use* it, which fires the coffer's linked
/// trap. A one-shot — once activated it never re-checks. Per-object state lives in the
/// [`GoSpawnCtx`] scratchpad: timer 0 is the start delay, flag 0 latches the one-shot activation.
///
/// upstream: `go_scripts.cpp` `go_containment` (`UpdateAI`).
pub struct GoContainmentCoffer;

impl GameObjectScript for GoContainmentCoffer {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // upstream: the constructor's `m_activated(false), m_startTimer(2000)`.
        ctx.set_flag(0, false);
        ctx.set_timer(0, CONTAINMENT_START_MS);
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        // upstream: once-only — bail after the activation latch is set.
        if ctx.flag(0) {
            return;
        }
        let timer = ctx.timer(0);
        if timer >= diff {
            ctx.set_timer(0, timer - diff);
            return;
        }
        // upstream: the nearest Rift Spawn activates this button, springing the linked trap.
        if let Some(rift_spawn) = ctx.nearest_creature(NPC_RIFT_SPAWN, RIFT_SPAWN_RANGE) {
            ctx.use_by(rift_spawn);
            ctx.set_flag(0, true);
            ctx.set_timer(0, 0);
        }
    }
}

// ───────────────────────────── go_darkmoon_faire_music ─────────────────────────────

/// The Darkmoon Faire ambient track and its 5 s replay cadence. upstream:
/// `go_scripts.cpp` `MUSIC_DARKMOON_FAIRE_MUSIC` / the `m_uiMusicTimer = 5000` loop.
const MUSIC_DARKMOON_FAIRE: u32 = 8440;
const FAIRE_MUSIC_INTERVAL_MS: u32 = 5000;

/// The Darkmoon Faire Music Doodad (GO 180335): replays the faire's track on a 5 s loop so it keeps
/// playing for everyone in earshot. The replay cadence lives in scratchpad timer 0.
///
/// upstream: `go_scripts.cpp` `go_ai_dmf_music` (`UpdateAI`). The C++ uses `GameObject::PlayMusic`
/// (`SMSG_PLAY_MUSIC`, a non-attenuated map-wide track); [`GoSpawnCtx`] currently exposes only the
/// area-attenuated [`GoSpawnCtx::play_distance_sound`] (`SMSG_PLAY_OBJECT_SOUND`), so the doodad's
/// track is replayed positionally to nearby players rather than as the dedicated music opcode — the
/// behaviour (the looping faire audio at the doodad) is preserved; a faithful `SMSG_PLAY_MUSIC`
/// would need a `GoSpawnCtx::play_music` verb in world-core.
pub struct GoDarkmoonFaireMusic;

impl GameObjectScript for GoDarkmoonFaireMusic {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // upstream: the constructor's `m_uiMusicTimer = 5000`.
        ctx.set_timer(0, FAIRE_MUSIC_INTERVAL_MS);
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        let timer = ctx.timer(0);
        if timer <= diff {
            // upstream: `m_go->PlayMusic(MUSIC_DARKMOON_FAIRE_MUSIC)` then re-arm the 5 s loop.
            ctx.play_distance_sound(MUSIC_DARKMOON_FAIRE);
            ctx.set_timer(0, FAIRE_MUSIC_INTERVAL_MS);
        } else {
            ctx.set_timer(0, timer - diff);
        }
    }
}

// ───────────────────────────── go_bells ─────────────────────────────

/// The game event the hourly bells fire on. upstream: `go_scripts.cpp` `EVENT_ID_BELLS = 1024`.
const EVENT_ID_BELLS: u16 = 1024;

// The two bell gameobjects. upstream: `go_scripts.cpp` `BellHourlyObjects`.
/// Horde Bell. upstream: `GO_HORDE_BELL`.
const GO_HORDE_BELL: u32 = 175_885;
/// Alliance Bell. upstream: `GO_ALLIANCE_BELL`.
const GO_ALLIANCE_BELL: u32 = 176_573;

// The per-faction toll sounds. upstream: `go_scripts.cpp` `BellHourlySoundFX`.
const BELLTOLLTRIBAL: u32 = 6595; // Horde, Undercity/Brill/Tarren Mill
const BELLTOLLHORDE: u32 = 6675;
const BELLTOLLALLIANCE: u32 = 6594;
const BELLTOLLNIGHTELF: u32 = 6674; // Darnassus
const BELLTOLLDWARFGNOME: u32 = 7234; // Ironforge

// The areas whose bells toll a special sound (or toll zone-wide). upstream: `go_scripts.cpp`
// `BellHourlySoundAreas`.
const TARREN_MILL_AREA: u32 = 272;
const IRONFORGE_1_AREA: u32 = 809;
const BRILL_AREA: u32 = 2118;
const UNDERCITY_AREA: u32 = 1497;
const IRONFORGE_2_AREA: u32 = 1537;
const DARNASSUS_AREA: u32 = 1657;

/// How long between successive tolls of the hour. upstream: `go_scripts.cpp` `m_bellTimer = 3000`.
const BELL_TOLL_INTERVAL_MS: u32 = 3000;

/// The toll sound this bell plays from its `area_id`. upstream: `go_ai_bell::GetBellSound`.
fn bell_sound(entry: u32, area: u32) -> u32 {
    match entry {
        GO_HORDE_BELL => match area {
            UNDERCITY_AREA | BRILL_AREA | TARREN_MILL_AREA => BELLTOLLTRIBAL,
            _ => BELLTOLLHORDE,
        },
        GO_ALLIANCE_BELL => match area {
            IRONFORGE_1_AREA | IRONFORGE_2_AREA => BELLTOLLDWARFGNOME,
            DARNASSUS_AREA => BELLTOLLNIGHTELF,
            _ => BELLTOLLALLIANCE,
        },
        _ => 0,
    }
}

/// Whether this bell tolls across its whole *zone* (a capital) rather than just its *area*. upstream:
/// `go_ai_bell::GetBellZoneOrArea` (`PlayPacketSettings::ZONE`).
fn bell_tolls_zone_wide(entry: u32, area: u32) -> bool {
    match entry {
        GO_HORDE_BELL => area == UNDERCITY_AREA,
        GO_ALLIANCE_BELL => matches!(area, DARNASSUS_AREA | IRONFORGE_2_AREA),
        _ => false,
    }
}

/// The number of extra tolls after the first when the hourly event fires — the clock chimes the hour.
/// upstream: `go_ai_bell::OnEventHappened` `m_bellTolls = (localTm.tm_hour + 11) % 12`. The first
/// chime plays immediately on the event; this many follow on the 3 s cadence, so `tm_hour` 0/12 (the
/// `% 12 == 0` case) chimes only once.
fn extra_tolls_at(local_hour: u8) -> u32 {
    (u32::from(local_hour) + 11) % 12
}

/// A capital/town clock-tower bell (GO 175885 Horde / 176573 Alliance): on the hourly `EVENT_ID_BELLS`
/// game event it chimes the hour — a first toll immediately, then one more every 3 s for
/// `(hour + 11) % 12` further chimes. The toll sound and whether it carries across the whole zone (a
/// capital) or just the local area are chosen from the bell's terrain area. Per-object state lives in
/// the [`GoSpawnCtx`] scratchpad: timer 0 is the 3 s toll cadence, timer 1 the remaining toll count.
///
/// upstream: `go_scripts.cpp` `go_ai_bell` (`OnEventHappened` / `UpdateAI`).
pub struct GoBell;

impl GoBell {
    /// Plays one toll, zone- or area-wide per the bell's location. upstream: the
    /// `m_go->PlayDistanceSound(m_bellSound, PlayPacketParameters(m_playTo, …))` both hooks make.
    fn toll(ctx: &mut GoSpawnCtx<'_>) {
        let entry = ctx.me().entry();
        let area = ctx.area_id();
        let sound = bell_sound(entry, area);
        if sound == 0 {
            return;
        }
        if bell_tolls_zone_wide(entry, area) {
            ctx.play_zone_sound(sound);
        } else {
            ctx.play_area_sound(sound);
        }
    }
}

impl GameObjectScript for GoBell {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // Seed the scratchpad so this bell joins the per-object update scan (and the game-event
        // dispatch). upstream: the `GameObjectAI` constructor's `m_bellTolls(0)`/`m_bellTimer(0)`.
        ctx.set_timer(0, 0);
        ctx.set_timer(1, 0);
    }

    fn on_event_happened(
        &self,
        ctx: &mut GoSpawnCtx<'_>,
        event_id: u16,
        activate: bool,
        resume: bool,
    ) {
        // upstream: `if (event_id == EVENT_ID_BELLS && activate && !resume)`.
        if event_id != EVENT_ID_BELLS || !activate || resume {
            return;
        }
        // upstream: chime the hour — one toll now, the rest on the 3 s cadence.
        let extra = extra_tolls_at(local_hour());
        Self::toll(ctx);
        if extra > 0 {
            ctx.set_timer(1, extra);
            ctx.set_timer(0, BELL_TOLL_INTERVAL_MS);
        }
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        let timer = ctx.timer(0);
        if timer == 0 {
            return;
        }
        if timer > diff {
            ctx.set_timer(0, timer - diff);
            return;
        }
        // upstream: a toll lands, one fewer remains; re-arm the 3 s cadence until they run out.
        Self::toll(ctx);
        let remaining = ctx.timer(1).saturating_sub(1);
        ctx.set_timer(1, remaining);
        ctx.set_timer(
            0,
            if remaining > 0 {
                BELL_TOLL_INTERVAL_MS
            } else {
                0
            },
        );
    }
}

/// The local wall-clock hour (0–23) the bell chimes against, falling back to 0 if the zone is
/// unknown. upstream: `localtime(&time(nullptr)).tm_hour`.
fn local_hour() -> u8 {
    // The clock-tower bell mirrors the host's local time, exactly like the C++ `localtime` call.
    u8::try_from(jiff::Zoned::now().hour()).unwrap_or(0)
}

// ───────────────────────────── go_elemental_rift ─────────────────────────────

// The four elemental-invasion rifts and the invader each summons. upstream: `go_scripts.cpp`
// `NPC_*_INVADER` / `GO_*_ELEMENTAL_RIFT`.
const GO_EARTH_ELEMENTAL_RIFT: u32 = 179_664;
const GO_WATER_ELEMENTAL_RIFT: u32 = 179_665;
const GO_FIRE_ELEMENTAL_RIFT: u32 = 179_666;
const GO_AIR_ELEMENTAL_RIFT: u32 = 179_667;
const NPC_WHIRLING_INVADER: u32 = 14_455; // Air
const NPC_WATERY_INVADER: u32 = 14_458; // Water
const NPC_BLAZING_INVADER: u32 = 14_460; // Fire
const NPC_THUNDERING_INVADER: u32 = 14_462; // Earth

/// How many invaders the rift keeps alive nearby. upstream: `go_scripts.cpp` `lElementalList.size() >= 3`.
const RIFT_INVADER_CAP: usize = 3;
/// Radius the rift counts its invaders within. upstream: `GetCreatureListWithEntryInGrid(…, 35.0f)`.
const RIFT_COUNT_RANGE: f32 = 35.0;
/// Radius the rift scatters a fresh invader within. upstream: `GetRandomPoint(…, 25.0f, …)`.
const RIFT_SUMMON_RANGE: f32 = 25.0;
/// The rift's invader pulse cadence. upstream: `go_scripts.cpp` `m_uiElementalTimer = 30 * IN_MILLISECONDS`.
const RIFT_PULSE_MS: u32 = 30_000;

/// The invader entry this rift summons. upstream: `go_elemental_rift::DoRespawnElementalsIfCan`.
fn rift_invader(entry: u32) -> Option<u32> {
    match entry {
        GO_EARTH_ELEMENTAL_RIFT => Some(NPC_THUNDERING_INVADER),
        GO_WATER_ELEMENTAL_RIFT => Some(NPC_WATERY_INVADER),
        GO_AIR_ELEMENTAL_RIFT => Some(NPC_WHIRLING_INVADER),
        GO_FIRE_ELEMENTAL_RIFT => Some(NPC_BLAZING_INVADER),
        _ => None,
    }
}

/// An Elemental Invasion rift (GO 179664–179667): every 30 s it keeps three of its element's invaders
/// alive, summoning a fresh one (scattered to a random point within 25 yd, despawning when slain)
/// whenever fewer than three stand within 35 yd. The pulse cadence lives in scratchpad timer 0.
///
/// upstream: `go_scripts.cpp` `go_elemental_rift` (`UpdateAI` / `DoRespawnElementalsIfCan`).
pub struct GoElementalRift;

impl GameObjectScript for GoElementalRift {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // upstream: `m_uiElementalTimer(urand(0, 30 * IN_MILLISECONDS))` — a randomised first pulse so
        // the four rifts do not all fire in lockstep.
        ctx.set_timer(0, fastrand_pulse());
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        let timer = ctx.timer(0);
        if timer > diff {
            ctx.set_timer(0, timer - diff);
            return;
        }
        // upstream: `DoRespawnElementalsIfCan` then re-arm the 30 s pulse.
        if let Some(invader) = rift_invader(ctx.me().entry())
            && ctx.creatures_in_range(invader, RIFT_COUNT_RANGE) < RIFT_INVADER_CAP
        {
            // upstream: `TEMPSPAWN_DEAD_DESPAWN` — the invader lingers until killed (despawn 0).
            ctx.summon_creature_at_random_point(invader, RIFT_SUMMON_RANGE, TempSpawn::dead());
        }
        ctx.set_timer(0, RIFT_PULSE_MS);
    }
}

/// A randomised first-pulse delay in `[0, 30 s]`. upstream: `urand(0, 30 * IN_MILLISECONDS)`.
fn fastrand_pulse() -> u32 {
    use rand::Rng as _;
    rand::rng().random_range(0..=RIFT_PULSE_MS)
}

#[cfg(test)]
mod tests {
    use super::{
        BELLTOLLALLIANCE, BELLTOLLDWARFGNOME, BELLTOLLNIGHTELF, BELLTOLLTRIBAL,
        CONTAINMENT_START_MS, FAIRE_MUSIC_INTERVAL_MS, GO_ALLIANCE_BELL, GO_EARTH_ELEMENTAL_RIFT,
        GO_HORDE_BELL, NPC_THUNDERING_INVADER, QUEST_WATCHTOWERS_HORDE, bell_sound,
        bell_tolls_zone_wide, extra_tolls_at, rift_invader,
    };

    #[test]
    fn watchtower_quest_ids_match_upstream() {
        // upstream: `go_scripts.cpp` enum — a typo'd id would silently break the kill credit.
        assert_eq!(super::QUEST_WATCHTOWERS_ALLIANCE, 5097);
        assert_eq!(QUEST_WATCHTOWERS_HORDE, 5098);
    }

    #[test]
    fn containment_and_faire_use_their_upstream_delays() {
        // upstream: `m_startTimer(2000)` and the 5 s music loop.
        assert_eq!(CONTAINMENT_START_MS, 2000);
        assert_eq!(FAIRE_MUSIC_INTERVAL_MS, 5000);
    }

    #[test]
    fn bell_sound_keys_on_faction_and_area() {
        // upstream: `go_ai_bell::GetBellSound` switch.
        assert_eq!(
            bell_sound(GO_HORDE_BELL, super::UNDERCITY_AREA),
            BELLTOLLTRIBAL
        );
        assert_eq!(bell_sound(GO_HORDE_BELL, super::BRILL_AREA), BELLTOLLTRIBAL);
        assert_eq!(bell_sound(GO_HORDE_BELL, 0), super::BELLTOLLHORDE);
        assert_eq!(
            bell_sound(GO_ALLIANCE_BELL, super::IRONFORGE_2_AREA),
            BELLTOLLDWARFGNOME
        );
        assert_eq!(
            bell_sound(GO_ALLIANCE_BELL, super::DARNASSUS_AREA),
            BELLTOLLNIGHTELF
        );
        assert_eq!(bell_sound(GO_ALLIANCE_BELL, 0), BELLTOLLALLIANCE);
    }

    #[test]
    fn bell_tolls_zone_wide_only_in_the_capitals() {
        // upstream: `go_ai_bell::GetBellZoneOrArea` — Undercity / Darnassus / Ironforge (the 1537 area).
        assert!(bell_tolls_zone_wide(GO_HORDE_BELL, super::UNDERCITY_AREA));
        assert!(!bell_tolls_zone_wide(GO_HORDE_BELL, super::BRILL_AREA));
        assert!(bell_tolls_zone_wide(
            GO_ALLIANCE_BELL,
            super::DARNASSUS_AREA
        ));
        assert!(bell_tolls_zone_wide(
            GO_ALLIANCE_BELL,
            super::IRONFORGE_2_AREA
        ));
        assert!(!bell_tolls_zone_wide(
            GO_ALLIANCE_BELL,
            super::IRONFORGE_1_AREA
        ));
    }

    #[test]
    fn extra_tolls_count_the_hour() {
        // upstream: `(localTm.tm_hour + 11) % 12` — 1 o'clock chimes once (0 extra), noon 12 times.
        assert_eq!(extra_tolls_at(1), 0); // 1am
        assert_eq!(extra_tolls_at(13), 0); // 1pm — same chime as 1am
        assert_eq!(extra_tolls_at(12), 11); // noon — 12 chimes total
        assert_eq!(extra_tolls_at(0), 11); // midnight — 12 chimes total
        assert_eq!(extra_tolls_at(14), 1); // 2pm — 2 chimes
        assert_eq!(extra_tolls_at(23), 10); // 11pm — 11 chimes
    }

    #[test]
    fn rift_summons_its_elements_invader() {
        // upstream: `DoRespawnElementalsIfCan` switch — earth rift → Thundering Invader.
        assert_eq!(
            rift_invader(GO_EARTH_ELEMENTAL_RIFT),
            Some(NPC_THUNDERING_INVADER)
        );
        assert_eq!(rift_invader(0), None);
    }
}
