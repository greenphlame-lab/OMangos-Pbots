//! Environmental survival: the breath / fatigue / lava mirror timers and the liquid-driven
//! environment flags that gate them.
//!
//! upstream: classic/src/game/Entities/Player.cpp — the `MirrorTimer` class, `EnvironmentalDamage`,
//! `UpdateMirrorTimers`, `CheckMirrorTimer{Activation,Deactivation}`, `OnMirrorTimerExpirationPulse`,
//! `GetMirrorTimerMaxDuration`, `SetEnvironmentFlags`, `UpdateTerainEnvironmentFlags`, and the
//! `SendMirrorTimer{Start,Stop}` encoders — plus `Unit::SendEnvironmentalDamageLog`.
//!
//! The per-liquid `LiquidType.dbc` `SpellId` aura (Naxxramas slime) is decided here
//! ([`PlayerEnvironment::update_liquid_spell`]) and applied by the map. The feign-death bar is a
//! buff-driven timer: it follows the longest `SPELL_AURA_FEIGN_DEATH` holder the map hands in
//! ([`TimerContext::feign_buff`]), and its expiry pulse is the map's instakill.
//!
//! Not modelled (documented gaps): the `HIGH_LIQUID` aura-interrupt and `IN_LIQUID` threat-table
//! side effects, and the Spirit-of-Redemption timer drop. Slime damage is disabled upstream.

use shared::ObjectGuid;
use terrain::{LiquidState, LiquidStatus};

pub use wire::opcodes::SMSG_ENVIRONMENTALDAMAGELOG;

/// `EnvironmentalDamageType`. upstream: Player.h.
pub mod damage_type {
    /// Fatigue (deep-sea exhaustion).
    pub const EXHAUSTED: u8 = 0;
    /// Drowning (out of breath underwater).
    pub const DROWNING: u8 = 1;
    /// A fall impact.
    pub const FALL: u8 = 2;
    /// Lava (fire).
    pub const LAVA: u8 = 3;
    /// Slime (nature) — disabled upstream, kept for completeness.
    pub const SLIME: u8 = 4;
    /// A bonfire / fire trap burn (`SPELL_EFFECT_ENVIRONMENTAL_DAMAGE`): every 1.12 carrier is
    /// fire school.
    pub const FIRE: u8 = 5;
    /// Falling out of the world below the `-500` floor: logged to the client as [`FALL`], but it
    /// costs no durability (the server-side-only "custom case for fall without durability loss").
    pub const FALL_TO_VOID: u8 = 6;
}

/// `EnvironmentFlags`. upstream: Player.h.
pub mod flag {
    /// Swimming or standing in water.
    pub const IN_WATER: u32 = 0x01;
    /// Swimming or standing in magma.
    pub const IN_MAGMA: u32 = 0x02;
    /// Swimming or standing in slime.
    pub const IN_SLIME: u32 = 0x04;
    /// Inside a deep-water (high-sea) area.
    pub const HIGH_SEA: u32 = 0x08;
    /// Fully submerged in any liquid.
    pub const UNDERWATER: u32 = 0x10;
    /// In liquid deep enough to swim.
    pub const HIGH_LIQUID: u32 = 0x20;
    /// Anywhere with any liquid.
    pub const LIQUID: u32 = 0x40;

    /// The hazardous liquids (magma + slime) that drive the environmental timer.
    pub const MASK_LIQUID_HAZARD: u32 = IN_MAGMA | IN_SLIME;
    /// Every liquid-derived flag — cleared in one shot when there is no liquid.
    pub const MASK_LIQUID_FLAGS: u32 =
        UNDERWATER | IN_WATER | MASK_LIQUID_HAZARD | HIGH_SEA | LIQUID | HIGH_LIQUID;
}

/// The most common dbc collision height; the breath threshold uses it for every player (per-model
/// `CreatureModelData.dbc` heights are not plumbed). upstream: `DEFAULT_COLLISION_HEIGHT`.
pub const DEFAULT_COLLISION_HEIGHT: f32 = 2.031_28;

/// The collision width of a unit whose model gives none, "most common value in dbc".
/// upstream: classic/src/game/Entities/ObjectDefines.h `DEFAULT_COLLISION_WIDTH` (:48).
pub const DEFAULT_COLLISION_WIDTH: f32 = 0.5097;

/// Lava pulse damage range. upstream: `CONFIG_UINT32_ENVIRONMENTAL_DAMAGE_{MIN,MAX}`.
pub const ENVIRONMENTAL_DAMAGE_MIN: u32 = 605;
/// Upper bound of the lava pulse damage range.
pub const ENVIRONMENTAL_DAMAGE_MAX: u32 = 610;
/// Milliseconds in a second. upstream: `IN_MILLISECONDS`.
const IN_MILLISECONDS: u32 = 1000;
/// The sub-timer between pulse ticks once a draining timer has expired. upstream:
/// `MirrorTimer::Start` (`m_pulse.SetInterval(2 * IN_MILLISECONDS)`).
const PULSE_INTERVAL_MS: u32 = 2 * IN_MILLISECONDS;

/// The mirror timers, in `MirrorTimer::Type` order. The first three are sent to the client; the
/// environmental timer is server-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerType {
    /// Deep-sea exhaustion.
    Fatigue = 0,
    /// Underwater breath.
    Breath = 1,
    /// Feign death: counts the feign aura down; running out of it kills.
    FeignDeath = 2,
    /// Hazardous-liquid (lava/slime) pulse — not sent to the client.
    Environmental = 3,
}

/// Number of client-visible timers (`Fatigue`/`Breath`/`FeignDeath`). upstream:
/// `MirrorTimer::NUM_CLIENT_TIMERS`.
const NUM_CLIENT_TIMERS: usize = 3;
/// Total number of timers including the server-only environmental one.
const NUM_TIMERS: usize = 4;

/// What `MirrorTimer::FetchStatus` reports the client needs. upstream: `MirrorTimer::Status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::enum_variant_names,
    reason = "FullUpdate/StatusUpdate mirror the upstream FULL_UPDATE/STATUS_UPDATE names"
)]
enum Status {
    /// Nothing to send.
    Unchanged,
    /// Resend the whole bar (start/remaining/duration/scale).
    FullUpdate,
    /// The active/frozen state changed (sent as a full resend per the client UI bug).
    StatusUpdate,
}

/// A count-up interval pair (`current` toward `interval`). upstream: `ShortIntervalTimer`.
#[derive(Debug, Clone, Copy, Default)]
struct Interval {
    interval: u32,
    current: u32,
}

impl Interval {
    fn passed(self) -> bool {
        self.current >= self.interval
    }
    fn reset(&mut self) {
        if self.current >= self.interval {
            self.current -= self.interval;
        }
    }
}

/// One mirror timer's state machine. A negative `scale` drains (toward expiry), a positive one
/// regenerates; `frozen` only counts while draining. upstream: `MirrorTimer`.
#[derive(Debug, Clone, Copy)]
struct MirrorTimer {
    scale: i32,
    spell_id: u32,
    tracker: Interval,
    pulse: Interval,
    status: Status,
    active: bool,
    frozen: bool,
}

impl Default for MirrorTimer {
    fn default() -> Self {
        // upstream: the constructor seeds scale = -1 (draining) and everything else cleared.
        Self {
            scale: -1,
            spell_id: 0,
            tracker: Interval::default(),
            pulse: Interval::default(),
            status: Status::Unchanged,
            active: false,
            frozen: false,
        }
    }
}

impl MirrorTimer {
    fn is_regenerating(self) -> bool {
        self.scale > 0
    }

    fn is_frozen(self) -> bool {
        self.frozen && !self.is_regenerating()
    }

    fn remaining(self) -> u32 {
        self.tracker.interval.saturating_sub(self.tracker.current)
    }

    fn duration(self) -> u32 {
        self.tracker.interval
    }

    /// Reads and clears the pending client status. upstream: `MirrorTimer::FetchStatus`.
    fn fetch_status(&mut self) -> Status {
        std::mem::replace(&mut self.status, Status::Unchanged)
    }

    fn stop(&mut self) {
        if self.active {
            self.active = false;
            self.pulse.current = 0;
            self.tracker.current = 0;
            self.status = Status::StatusUpdate;
        }
    }

    /// Begins a fresh `interval`-ms timer (only while draining; a regenerating timer stops instead),
    /// tagged with the buff `spell_id` that drives it (`0` for an environmental timer).
    /// upstream: `MirrorTimer::Start(uint32 interval, uint32 spellId)`.
    fn start(&mut self, interval: u32, spell_id: u32) {
        if self.scale < 0 {
            self.active = true;
            self.pulse.current = 0;
            self.pulse.interval = PULSE_INTERVAL_MS;
            self.tracker.current = 0;
            self.tracker.interval = interval;
            self.spell_id = spell_id;
            self.status = Status::FullUpdate;
        } else {
            self.stop();
        }
    }

    /// Begins a buff-driven timer `max` ms long with `current` ms of it left, unfrozen.
    /// upstream: `MirrorTimer::Start(uint32 current, uint32 max, uint32 spellId)`.
    fn start_buff(&mut self, buff: MirrorTimerBuff) {
        self.start(buff.max_ms, buff.spell_id);
        if self.active {
            self.tracker.current = buff.max_ms.saturating_sub(buff.remaining_ms);
            self.set_frozen(false);
        }
    }

    /// Resynchronises the remaining time with the driving buff's; zero stops the bar.
    /// upstream: `MirrorTimer::SetRemaining`.
    fn set_remaining(&mut self, duration: u32) {
        if duration == 0 {
            self.stop();
            return;
        }
        if self.active && duration != self.remaining() {
            self.status = Status::FullUpdate;
        }
        self.tracker.current = self.duration().saturating_sub(duration);
    }

    /// Retimes a running bar to a new full length, leaving the elapsed part where it is. A zero
    /// duration stops the bar instead. upstream: `MirrorTimer::SetDuration`.
    fn set_duration(&mut self, duration: u32) {
        if duration == 0 {
            self.stop();
            return;
        }
        if self.active && duration != self.duration() {
            self.status = Status::FullUpdate;
        }
        self.tracker.interval = duration;
    }

    fn set_frozen(&mut self, state: bool) {
        if self.active && state != self.is_frozen() {
            self.status = Status::StatusUpdate;
        }
        self.frozen = state;
    }

    /// upstream: `MirrorTimer::SetScale` — a zero scale freezes instead.
    fn set_scale(&mut self, scale: i32) {
        if scale == 0 {
            self.set_frozen(true);
            return;
        }
        if self.active && scale != self.scale {
            self.status = Status::FullUpdate;
        }
        self.scale = scale;
    }

    /// Advances by `diff` ms; returns `false` exactly on a pulse/expiration tick. upstream:
    /// `MirrorTimer::Update`.
    fn update(&mut self, diff: u32) -> bool {
        if !self.active || self.is_frozen() {
            return true;
        }
        let diff = diff * self.scale.unsigned_abs();
        if self.scale < 0 {
            // Draining: count up to the interval, then pulse.
            self.tracker.current += diff;
            if !self.tracker.passed() {
                return true;
            }
            let interval = self.tracker.interval;
            let overflow = self.tracker.current - interval;
            self.tracker.current = interval;
            // The first crossing fires instantly; subsequent ticks (overflow == diff, i.e. the
            // tracker sat exactly at the interval) pace through the 2s pulse sub-timer.
            if overflow == diff {
                self.pulse.current += overflow;
                if !self.pulse.passed() {
                    return true;
                }
                self.pulse.reset();
            }
            false
        } else {
            // Regenerating: count the tracker back down, stopping at zero.
            if self.tracker.current > diff {
                self.tracker.current -= diff;
                self.pulse.current = 0;
            } else {
                self.stop();
            }
            true
        }
    }
}

/// The aura a buff-driven mirror timer mirrors: its remaining and full durations in ms (a permanent
/// holder's `-1` reads as `1`, as upstream's `std::abs` makes it) and its spell id.
/// upstream: the `SpellAuraHolder` `Player::GetMirrorTimerBuff` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MirrorTimerBuff {
    /// `abs(GetAuraDuration())`.
    pub remaining_ms: u32,
    /// `abs(GetAuraMaxDuration())`.
    pub max_ms: u32,
    /// `GetId()`.
    pub spell_id: u32,
}

/// The externals the activation/deactivation checks read off the owning player each tick.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "six distinct upstream predicates (IsAlive/ghost/taxi/transport/IsFeigningDeath/the \
              Spirit of Redemption form), not a state flag set"
)]
pub struct TimerContext {
    /// `IsFeigningDeath()` — a feign that took (a resisted one sets no feign state).
    pub feigning: bool,
    /// The longest-lasting `SPELL_AURA_FEIGN_DEATH` holder while feigning, `None` otherwise.
    /// upstream: `Player::GetMirrorTimerBuff(MirrorTimer::FEIGNDEATH)`.
    pub feign_buff: Option<MirrorTimerBuff>,
    /// `IsAlive()` — has health and is not a ghost.
    pub alive: bool,
    /// Released-spirit (ghost) form.
    pub ghost: bool,
    /// On a taxi flight (fatigue does not accrue while flying).
    pub taxi_flying: bool,
    /// Aboard a transport (fatigue does not accrue on a boat).
    pub on_transport: bool,
    /// In the Spirit of Redemption form (`FORM_SPIRITOFREDEMPTION`), which drops every mirror
    /// timer at once. upstream: `CheckMirrorTimerDeactivation`'s shapeshift-form arm.
    pub spirit_of_redemption: bool,
    /// Full breath timer, seconds (`MirrorTimer.Breath.Max`).
    pub breath_max_secs: u32,
    /// Full fatigue timer, seconds (`MirrorTimer.Fatigue.Max`).
    pub fatigue_max_secs: u32,
    /// Seconds between hazardous-liquid (lava/slime) pulses (`MirrorTimer.Environmental.Max`).
    /// Server-only — this timer is never sent to the client.
    pub environmental_max_secs: u32,
}

/// A player's environmental state: the four mirror timers, the liquid flag bitset, and the breath
/// interval multiplier. Owned by the player; reset on login (transient, not persisted).
#[derive(Debug, Clone)]
pub struct PlayerEnvironment {
    timers: [MirrorTimer; NUM_TIMERS],
    flags: u32,
    breathing_multiplier: f32,
    /// The `LiquidType.dbc` entry of the liquid last stood in (`0`: none). upstream: `m_lastLiquid`.
    last_liquid: u32,
    /// That liquid's `SpellId`, `0` when it names none. upstream: `m_lastLiquid->SpellId`.
    last_liquid_spell: u32,
}

impl Default for PlayerEnvironment {
    fn default() -> Self {
        Self {
            timers: [MirrorTimer::default(); NUM_TIMERS],
            flags: 0, // ENVIRONMENT_FLAG_NONE
            breathing_multiplier: 1.0,
            last_liquid: 0,
            last_liquid_spell: 0,
        }
    }
}

/// The `LiquidType.dbc` `SpellId` aura changes one liquid probe calls for: the spells to take off
/// (a liquid left, or one stood on rather than in) and the one to put on if it is not already held.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LiquidSpellChange {
    /// `RemoveAurasDueToSpell` these.
    pub remove: Vec<u32>,
    /// `CastSpell(this, spell, TRIGGERED_OLD_TRIGGERED)` unless the player already has the aura.
    pub apply: Option<u32>,
}

impl PlayerEnvironment {
    /// The current liquid flag bitset.
    #[must_use]
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// The full underwater-breath duration in ms. upstream: `GetWaterBreathingInterval`.
    fn breathing_interval(&self, breath_max_secs: u32) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "breath_max_secs * 1000 * ~1.0 is a small positive duration"
        )]
        {
            ((breath_max_secs * IN_MILLISECONDS) as f32 * self.breathing_multiplier) as u32
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "TimerType discriminants are 0..NUM_TIMERS by construction"
    )]
    fn timer(&mut self, t: TimerType) -> &mut MirrorTimer {
        &mut self.timers[t as usize]
    }

    /// Sets the breath-interval multiplier the water-breathing auras derive, and retimes the breath
    /// bar for it: a non-zero interval keeps (or resumes) the drain while submerged, and a zero one
    /// — unlimited breath, `SPELL_AURA_WATER_BREATHING` — flips the bar to the regenerating scale so
    /// a player already drowning refills and stops.
    ///
    /// `breath_max_secs` is the configured full bar (`MirrorTimer.Breath.Max`), which upstream reads
    /// off the world config inside `GetWaterBreathingInterval`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetWaterBreathingIntervalMultiplier`
    pub fn set_breathing_multiplier(&mut self, multiplier: f32, breath_max_secs: u32) {
        self.breathing_multiplier = multiplier;
        let interval = self.breathing_interval(breath_max_secs);
        if interval == 0 {
            self.timer(TimerType::Breath).set_scale(10);
            return;
        }
        let underwater = self.flags & flag::UNDERWATER != 0;
        self.timer(TimerType::Breath).set_duration(interval);
        self.timer(TimerType::Breath)
            .set_scale(if underwater { -1 } else { 10 });
    }

    /// Applies (or clears) an environment `flag` (which may be a mask), adjusting the timers whose
    /// drain/regen state it gates. upstream: `Player::SetEnvironmentFlags` (the timer-scale arms;
    /// the aura-interrupt and threat-table side effects are not modelled).
    fn set_flag(&mut self, flag: u32, apply: bool) {
        if (self.flags & flag != 0) == apply {
            return;
        }
        if apply {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
        // High sea drains the fatigue timer; leaving it regenerates.
        if flag & flag::HIGH_SEA != 0 {
            let scale = if apply { -1 } else { 10 };
            self.timer(TimerType::Fatigue).set_scale(scale);
        }
        // Going fully under drains breath (if breathing is limited); surfacing regenerates.
        if flag & flag::UNDERWATER != 0 {
            let scale = if apply && self.breathing_multiplier > 0.0 {
                -1
            } else {
                10
            };
            self.timer(TimerType::Breath).set_scale(scale);
        }
        // Entering any hazard drains the environmental timer; leaving all hazards regenerates.
        if flag & flag::MASK_LIQUID_HAZARD != 0 {
            let scale = if self.flags & flag::MASK_LIQUID_HAZARD != 0 {
                -1
            } else {
                10
            };
            self.timer(TimerType::Environmental).set_scale(scale);
        }
    }

    /// Recomputes the liquid flags from a terrain `status` probe. upstream:
    /// `Player::UpdateTerainEnvironmentFlags`.
    pub fn apply_liquid_status(&mut self, status: Option<LiquidStatus>, collision_height: f32) {
        let Some(status) = status else {
            self.set_flag(flag::MASK_LIQUID_FLAGS, false);
            return;
        };
        self.set_flag(flag::LIQUID, true);

        let under = status.state == LiquidState::Under;
        let in_or_under = matches!(status.state, LiquidState::In | LiquidState::Under);
        // On, under, or slightly above the surface (the "water walk" band for hazards).
        let on_surface_band = matches!(
            status.state,
            LiquidState::In | LiquidState::Under | LiquidState::WalkOn
        );
        let kind = status.kind;

        // Under surface level, for any liquid.
        if kind
            & (terrain::LIQUID_WATER
                | terrain::LIQUID_OCEAN
                | terrain::LIQUID_MAGMA
                | terrain::LIQUID_SLIME)
            != 0
        {
            self.set_flag(flag::UNDERWATER, under);
        }
        // In water: on or under the surface.
        if kind & (terrain::LIQUID_WATER | terrain::LIQUID_OCEAN) != 0 {
            self.set_flag(flag::IN_WATER, in_or_under);
        }
        // In magma / slime: on, under, or slightly above.
        if kind & terrain::LIQUID_MAGMA != 0 {
            self.set_flag(flag::IN_MAGMA, on_surface_band);
        }
        if kind & terrain::LIQUID_SLIME != 0 {
            self.set_flag(flag::IN_SLIME, on_surface_band);
        }
        // Deep water (high sea) is area-wide regardless of submersion.
        self.set_flag(flag::HIGH_SEA, kind & terrain::LIQUID_DARK != 0);
        // Deep enough to swim.
        self.set_flag(
            flag::HIGH_LIQUID,
            in_or_under && status.surface > status.ground + collision_height * 0.75,
        );
    }

    /// Follows the liquid under the player for its `LiquidType.dbc` `SpellId`: a player in or under
    /// a liquid that names a spell gets it, standing on the surface or leaving takes it off, and
    /// stepping into a different liquid drops the old one's. `spell_of` is the DBC lookup
    /// ([`dbc::Dbc::liquid_spell`]).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateTerainEnvironmentFlags`
    /// (:19118-19153)
    pub fn update_liquid_spell(
        &mut self,
        status: Option<LiquidStatus>,
        spell_of: impl Fn(u32) -> Option<u32>,
    ) -> LiquidSpellChange {
        let mut change = LiquidSpellChange::default();
        match status {
            None => {
                if self.last_liquid_spell != 0 {
                    change.remove.push(self.last_liquid_spell);
                }
                self.last_liquid = 0;
                self.last_liquid_spell = 0;
            }
            Some(status) if status.entry != 0 => {
                if self.last_liquid_spell != 0 && self.last_liquid != status.entry {
                    change.remove.push(self.last_liquid_spell);
                }
                let spell = spell_of(status.entry).unwrap_or(0);
                if spell != 0 {
                    if matches!(status.state, LiquidState::In | LiquidState::Under) {
                        change.apply = Some(spell);
                    } else {
                        change.remove.push(spell);
                    }
                }
                self.last_liquid = status.entry;
                self.last_liquid_spell = spell;
            }
            Some(_) => {
                if self.last_liquid_spell != 0 {
                    change.remove.push(self.last_liquid_spell);
                    self.last_liquid = 0;
                    self.last_liquid_spell = 0;
                }
            }
        }
        change
    }

    fn check_activation(&self, t: TimerType, ctx: TimerContext) -> bool {
        match t {
            TimerType::Fatigue => {
                self.flags & flag::HIGH_SEA != 0 && !ctx.taxi_flying && !ctx.on_transport
            }
            TimerType::Breath => {
                self.flags & flag::UNDERWATER != 0 && self.breathing_multiplier > 0.0
            }
            TimerType::FeignDeath => ctx.feigning,
            // A liquid whose `LiquidType.dbc` row names a spell hurts through that aura, never
            // through the lava/slime pulse. upstream: `CheckMirrorTimerActivation`'s
            // `!(m_lastLiquid && m_lastLiquid->SpellId)`.
            TimerType::Environmental => {
                self.flags & flag::MASK_LIQUID_HAZARD != 0 && self.last_liquid_spell == 0
            }
        }
    }

    fn check_deactivation(&self, t: TimerType, ctx: TimerContext) -> bool {
        // "Spirit of redemption: just drop all mirror timers at once". upstream:
        // `CheckMirrorTimerDeactivation`'s `GetShapeshiftForm() == FORM_SPIRITOFREDEMPTION`.
        if ctx.spirit_of_redemption {
            return true;
        }
        let no_liquid = self.flags & flag::LIQUID == 0;
        match t {
            // A corpse (dead, not a ghost) stops fatigue; a ghost keeps it (to repop on pulse).
            TimerType::Fatigue => no_liquid || (!ctx.alive && !ctx.ghost),
            TimerType::Breath | TimerType::Environmental => no_liquid || !ctx.alive,
            TimerType::FeignDeath => !ctx.feigning,
        }
    }

    /// The aura driving timer `t`, if it is a buff-driven one. upstream: `Player::GetMirrorTimerBuff`
    /// (only `FEIGNDEATH` has one).
    fn buff(t: TimerType, ctx: TimerContext) -> Option<MirrorTimerBuff> {
        match t {
            TimerType::FeignDeath => ctx.feign_buff,
            TimerType::Fatigue | TimerType::Breath | TimerType::Environmental => None,
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "TimerType discriminants are 0..NUM_TIMERS by construction"
    )]
    fn max_duration(&self, t: TimerType, ctx: TimerContext) -> u32 {
        match t {
            TimerType::Fatigue => ctx.fatigue_max_secs * IN_MILLISECONDS,
            TimerType::Breath => self.breathing_interval(ctx.breath_max_secs),
            TimerType::Environmental => ctx.environmental_max_secs * IN_MILLISECONDS,
            TimerType::FeignDeath => self.timers[TimerType::FeignDeath as usize].duration(),
        }
    }

    /// Advances every timer by `diff` ms and returns the timers that pulsed (expired this tick). A
    /// buff-driven timer is resynchronised to its aura before it advances, and stopped once the
    /// aura is gone. upstream: `Player::UpdateMirrorTimers`.
    #[expect(
        clippy::indexing_slicing,
        reason = "TimerType discriminants are 0..NUM_TIMERS by construction"
    )]
    pub fn step(&mut self, diff: u32, ctx: TimerContext) -> Vec<TimerType> {
        let mut pulsed = Vec::new();
        for t in [
            TimerType::Fatigue,
            TimerType::Breath,
            TimerType::FeignDeath,
            TimerType::Environmental,
        ] {
            let active = self.timers[t as usize].active;
            if !(active || self.check_activation(t, ctx)) {
                continue;
            }
            if self.check_deactivation(t, ctx) {
                self.timer(t).stop();
            } else if active {
                if self.timers[t as usize].spell_id != 0 {
                    match Self::buff(t, ctx) {
                        Some(buff) => self.timer(t).set_remaining(buff.remaining_ms),
                        None => self.timer(t).stop(),
                    }
                }
                if !self.timer(t).update(diff) {
                    pulsed.push(t);
                }
            } else if let Some(buff) = Self::buff(t, ctx) {
                self.timer(t).start_buff(buff);
            } else {
                let duration = self.max_duration(t, ctx);
                self.timer(t).start(duration, 0);
            }
        }
        pulsed
    }

    /// Drains the pending client-timer updates into ready-to-send `(opcode, body)` packets.
    /// upstream: `Player::SendMirrorTimers`.
    #[expect(
        clippy::indexing_slicing,
        reason = "index ranges over 0..NUM_CLIENT_TIMERS < NUM_TIMERS"
    )]
    pub fn drain_client_packets(&mut self) -> Vec<(wire::ServerOpcode, Vec<u8>)> {
        let mut packets = Vec::new();
        for index in 0..NUM_CLIENT_TIMERS {
            let timer = &mut self.timers[index];
            let status = timer.fetch_status();
            let (active, remaining, duration, scale, frozen, spell_id) = (
                timer.active,
                timer.remaining(),
                timer.duration(),
                timer.scale,
                timer.is_frozen(),
                timer.spell_id,
            );
            #[expect(clippy::cast_possible_truncation, reason = "index < NUM_CLIENT_TIMERS")]
            let type_id = index as u32;
            match status {
                // A stop only when the active flag actually cleared; otherwise (a full update, or an
                // active status change — the client pause handler is bugged) resend the whole bar.
                Status::StatusUpdate if !active => {
                    packets.push(wire::server::mirror_timer::stop_mirror_timer(type_id));
                }
                Status::FullUpdate | Status::StatusUpdate => {
                    packets.push(wire::server::mirror_timer::start_mirror_timer(
                        type_id, remaining, duration, scale, frozen, spell_id,
                    ));
                }
                Status::Unchanged => {}
            }
        }
        packets
    }
}

/// The `SMSG_ENVIRONMENTALDAMAGELOG` packet. The layout — including the SIGNED resist — lives in
/// [`wire::server::chat_notices::environmental_damage_log`]; the `damage_type` remap
/// ([`damage_type::FALL_TO_VOID`] is reported as [`damage_type::FALL`]) is made here, inside the
/// sender, exactly where upstream makes it.
///
/// upstream: `Unit::SendEnvironmentalDamageLog`.
#[must_use]
pub fn environmental_damage(
    victim: ObjectGuid,
    damage_type: u8,
    damage: u32,
    absorb: u32,
    resist: i32,
) -> (wire::ServerOpcode, Vec<u8>) {
    // upstream: `Unit::SendEnvironmentalDamageLog` — `type != DAMAGE_FALL_TO_VOID ? type :
    // DAMAGE_FALL`; the void type is a server-side marker the client has no line for.
    let logged_type = if damage_type == damage_type::FALL_TO_VOID {
        damage_type::FALL
    } else {
        damage_type
    };
    wire::server::chat_notices::environmental_damage_log(
        victim.raw(),
        logged_type,
        damage,
        absorb,
        resist,
    )
}

#[cfg(test)]
mod tests {
    use wire::opcodes::SMSG_START_MIRROR_TIMER;

    use super::*;

    fn submerged() -> PlayerEnvironment {
        let mut env = PlayerEnvironment::default();
        // A deep-water status fully submerging the player.
        let status = LiquidStatus {
            kind: terrain::LIQUID_WATER | terrain::LIQUID_DARK,
            surface: 10.0,
            ground: -10.0,
            state: LiquidState::Under,
            entry: 0,
        };
        env.apply_liquid_status(Some(status), DEFAULT_COLLISION_HEIGHT);
        env
    }

    #[test]
    fn full_submersion_sets_the_breath_and_high_sea_flags() {
        // Arrange + Act
        let env = submerged();

        // Assert
        assert!(env.flags() & flag::UNDERWATER != 0, "underwater");
        assert!(env.flags() & flag::IN_WATER != 0, "in water");
        assert!(env.flags() & flag::HIGH_SEA != 0, "deep water is high sea");
        assert!(env.flags() & flag::LIQUID != 0, "has liquid");
    }

    #[test]
    fn leaving_the_water_clears_every_liquid_flag() {
        // Arrange
        let mut env = submerged();

        // Act: a dry probe.
        env.apply_liquid_status(None, DEFAULT_COLLISION_HEIGHT);

        // Assert
        assert_eq!(env.flags() & flag::MASK_LIQUID_FLAGS, 0);
    }

    #[test]
    fn the_breath_timer_drains_then_pulses_drowning() {
        // Arrange: submerged, alive — the breath timer should be activated and draining.
        let mut env = submerged();
        let ctx = TimerContext {
            feigning: false,
            feign_buff: None,
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };

        // Act: the first step activates the timer; stepping for the whole 60s interval expires it.
        let first = env.step(1000, ctx);
        assert!(
            first.is_empty(),
            "the timer arms, it does not pulse immediately"
        );
        let mut pulsed = false;
        for _ in 0..70 {
            if env.step(1000, ctx).contains(&TimerType::Breath) {
                pulsed = true;
                break;
            }
        }

        // Assert
        assert!(pulsed, "breath runs out within ~60s and pulses");
    }

    /// Entering the Spirit of Redemption form drops every running mirror timer at once — a
    /// priest whose spirit floats underwater stops drowning — however the per-timer rules read.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CheckMirrorTimerDeactivation`
    /// (:1273-1275, "Spirit of redemption: just drop all mirror timers at once")
    #[test]
    fn the_spirit_of_redemption_form_drops_every_mirror_timer() {
        // Arrange: submerged and alive, the breath bar armed and draining.
        let mut env = submerged();
        let ctx = TimerContext {
            feigning: false,
            feign_buff: None,
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };
        env.step(1000, ctx);
        assert!(breath(&env).active, "arrange: the breath bar runs");

        // Act: the spirit form takes over, still underwater.
        let spirit = TimerContext {
            spirit_of_redemption: true,
            ..ctx
        };
        let mut pulsed = Vec::new();
        for _ in 0..70 {
            pulsed.extend(env.step(1000, spirit));
        }

        // Assert
        assert!(!breath(&env).active, "the breath bar is stopped");
        assert!(pulsed.is_empty(), "and the spirit never drowns");
    }

    /// The breath timer's live state.
    fn breath(env: &PlayerEnvironment) -> MirrorTimer {
        *env.timers
            .get(TimerType::Breath as usize)
            .expect("the breath timer")
    }

    /// The `duration` word of a `SMSG_START_MIRROR_TIMER` body (offset 4+4).
    fn start_duration(body: &[u8]) -> u32 {
        let word = body
            .get(8..12)
            .expect("duration word")
            .try_into()
            .expect("4 bytes");
        u32::from_le_bytes(word)
    }

    /// A `SPELL_AURA_WATER_BREATHING` (82) aura sets the multiplier to 0, which zeroes the breath
    /// interval: upstream then flips the bar to the regenerating scale, so a player already drowning
    /// refills and never pulses again while the buff holds.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetWaterBreathingIntervalMultiplier`
    #[test]
    fn unlimited_breathing_stops_the_draining_breath_bar() {
        // Arrange: submerged and draining.
        let mut env = submerged();
        let ctx = TimerContext {
            feigning: false,
            feign_buff: None,
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };
        env.step(1000, ctx);
        assert!(breath(&env).active, "armed");

        // Act: Water Breathing lands.
        env.set_breathing_multiplier(0.0, ctx.breath_max_secs);

        // Assert: the bar regenerates instead of draining, and never pulses drowning again.
        for _ in 0..200 {
            assert!(
                !env.step(1000, ctx).contains(&TimerType::Breath),
                "unlimited breath never drowns"
            );
        }
    }

    /// A `SPELL_AURA_MOD_WATER_BREATHING` (155) aura multiplies the breath interval — the night elf
    /// racial Underwater Breathing (5227) carries `+300`, i.e. a 4.0 multiplier, so the 60s bar
    /// becomes 240s and the client is re-sent the longer bar.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetWaterBreathingIntervalMultiplier`
    #[test]
    fn the_breathing_multiplier_scales_the_breath_bar() {
        // Arrange: submerged and draining on the default 60s bar.
        let mut env = submerged();
        let ctx = TimerContext {
            feigning: false,
            feign_buff: None,
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };
        env.step(1000, ctx);
        let armed = env.drain_client_packets();
        let (_, body) = armed
            .iter()
            .find(|&&(opcode, _)| opcode == SMSG_START_MIRROR_TIMER)
            .expect("the armed bar");
        assert_eq!(start_duration(body), 60_000, "the unmodified bar");

        // Act: the racial's 4.0 multiplier.
        env.set_breathing_multiplier(4.0, ctx.breath_max_secs);

        // Assert: the client is re-sent a 240s bar, still draining.
        let packets = env.drain_client_packets();
        let (_, body) = packets
            .iter()
            .find(|&&(opcode, _)| opcode == SMSG_START_MIRROR_TIMER)
            .expect("the rescaled bar");
        assert_eq!(start_duration(body), 240_000, "60s x 4");
        assert_eq!(breath(&env).scale, -1, "draining");
    }

    /// Losing the unlimited-breath aura while still underwater puts the player back on a draining
    /// bar — upstream's remove arm falls back to the aura-155 total, and a non-zero interval
    /// re-arms the drain.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleWaterBreathing`
    #[test]
    fn losing_unlimited_breathing_underwater_drains_again() {
        // Arrange: submerged with Water Breathing up.
        let mut env = submerged();
        let ctx = TimerContext {
            feigning: false,
            feign_buff: None,
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };
        env.set_breathing_multiplier(0.0, ctx.breath_max_secs);
        env.step(1000, ctx);
        assert!(!breath(&env).active, "no bar while breathing is unlimited");

        // Act: the buff falls off a night elf, leaving the racial's 4.0.
        env.set_breathing_multiplier(4.0, ctx.breath_max_secs);

        // Assert: the bar re-arms at 240s and drains to a drowning pulse.
        let mut pulsed = false;
        for _ in 0..260 {
            if env.step(1000, ctx).contains(&TimerType::Breath) {
                pulsed = true;
                break;
            }
        }
        assert!(pulsed, "the 240s bar runs out");
    }

    /// While feigning, the FEIGNDEATH bar starts from the feign aura (remaining, full duration and
    /// spell id on the wire), follows it down, and pulses — the instakill — on the last tick before
    /// the aura would run out. Ending the feign stops the bar.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateMirrorTimers` (:1213-1240),
    /// `CheckMirrorTimerActivation`/`Deactivation` (`IsFeigningDeath`), `MirrorTimer::Start(current,
    /// max, spellId)` + `SetRemaining`
    #[test]
    fn the_feign_death_bar_follows_the_aura_and_pulses_before_it_runs_out() {
        const FEIGN_DEATH: u32 = 5384;
        let feigning = |remaining_ms| TimerContext {
            feigning: true,
            feign_buff: Some(MirrorTimerBuff {
                remaining_ms,
                max_ms: 360_000,
                spell_id: FEIGN_DEATH,
            }),
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };
        let mut env = PlayerEnvironment::default();

        assert!(env.step(500, feigning(359_000)).is_empty(), "arms");
        let packets = env.drain_client_packets();
        let (_, body) = packets
            .iter()
            .find(|&&(opcode, _)| opcode == SMSG_START_MIRROR_TIMER)
            .expect("the feign bar is shown");
        let word = |at: usize| {
            u32::from_le_bytes(
                body.get(at..at + 4)
                    .expect("word")
                    .try_into()
                    .expect("4 bytes"),
            )
        };
        assert_eq!(word(0), TimerType::FeignDeath as u32, "mirror timer type 2");
        assert_eq!(word(4), 359_000, "remaining, from the aura");
        assert_eq!(
            start_duration(body),
            360_000,
            "full duration, from the aura"
        );
        assert_eq!(
            body.get(body.len() - 4..)
                .map(|w| u32::from_le_bytes(w.try_into().expect("4 bytes"))),
            Some(FEIGN_DEATH),
            "the spell id rides the bar"
        );

        assert!(
            env.step(500, feigning(1_000)).is_empty(),
            "a second left: no pulse yet"
        );
        assert_eq!(
            env.step(500, feigning(300)),
            vec![TimerType::FeignDeath],
            "the last tick before the aura runs out kills"
        );

        let stopped = TimerContext {
            feigning: false,
            feign_buff: None,
            ..feigning(0)
        };
        let _ = env.drain_client_packets();
        assert!(env.step(500, stopped).is_empty());
        assert!(
            env.drain_client_packets()
                .iter()
                .any(|&(opcode, _)| opcode == wire::opcodes::SMSG_STOP_MIRROR_TIMER),
            "standing up stops the bar"
        );
    }

    #[test]
    fn the_environmental_damage_log_carries_the_victim_and_type() {
        // Arrange
        let victim = ObjectGuid::from_high_counter(shared::HighGuid::Player, 7);

        // Act
        let (_, body) = environmental_damage(victim, damage_type::DROWNING, 300, 0, 0);

        // Assert: 8+1+4+4+4 = 21 bytes; guid then type.
        assert_eq!(body.len(), 21);
        let guid_word = body
            .get(0..8)
            .expect("guid word")
            .try_into()
            .expect("8 bytes");
        assert_eq!(u64::from_le_bytes(guid_word), victim.raw());
        assert_eq!(body.get(8).copied(), Some(damage_type::DROWNING));
    }

    /// Naxxramas slime is `LiquidType.dbc` entry 21, whose `SpellId` 28801 ("Slime": -91% total
    /// stats plus a damage-over-time) is the whole hazard. A player wading in it gets the aura, standing on the
    /// surface or stepping out takes it off — and the lava/slime pulse never fires for a liquid that
    /// hurts through its spell.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateTerainEnvironmentFlags`
    /// (:19118-19153) + `CheckMirrorTimerActivation` (:1265)
    #[test]
    fn a_liquid_that_names_a_spell_applies_it_while_in_and_drops_it_on_leaving() {
        const NAXX_SLIME: u32 = 21;
        const SLIME: u32 = 28801;
        let spell_of = |entry: u32| (entry == NAXX_SLIME).then_some(SLIME);
        let slime = |state| LiquidStatus {
            kind: terrain::LIQUID_SLIME,
            surface: 10.0,
            ground: 0.0,
            state,
            entry: NAXX_SLIME,
        };
        let mut env = PlayerEnvironment::default();

        let wading = env.update_liquid_spell(Some(slime(LiquidState::In)), spell_of);
        assert_eq!(wading.apply, Some(SLIME), "in the slime: the aura goes on");
        env.apply_liquid_status(Some(slime(LiquidState::In)), DEFAULT_COLLISION_HEIGHT);
        let ctx = TimerContext {
            feigning: false,
            feign_buff: None,
            alive: true,
            ghost: false,
            taxi_flying: false,
            on_transport: false,
            spirit_of_redemption: false,
            breath_max_secs: 60,
            fatigue_max_secs: 60,
            environmental_max_secs: 1,
        };
        assert!(
            !env.check_activation(TimerType::Environmental, ctx),
            "the slime hurts through its spell, not the hazard pulse"
        );

        let surface = env.update_liquid_spell(Some(slime(LiquidState::WalkOn)), spell_of);
        assert_eq!(
            surface,
            LiquidSpellChange {
                remove: vec![SLIME],
                apply: None
            },
            "on the surface the aura comes off"
        );

        let _ = env.update_liquid_spell(Some(slime(LiquidState::Under)), spell_of);
        let ashore = env.update_liquid_spell(None, spell_of);
        assert_eq!(
            ashore.remove,
            vec![SLIME],
            "out of the liquid the aura comes off"
        );
        assert_eq!(
            env.update_liquid_spell(None, spell_of),
            LiquidSpellChange::default(),
            "and only once"
        );
    }
}
