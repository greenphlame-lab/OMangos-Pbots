//! Combat / spell / cast wire packet builders, extracted from [`super`](super) (the `update.rs`
//! monolith split).
//!
//! Hand-built combat and spell packets: attack start/stop, cast result ok/fail, spell start/go
//! (single, multi-target, miss), the melee attacker-state-update body, and the combat log family
//! (non-melee damage, periodic aura/damage, heal, energize, xp-gain) plus the combo-point update.
//! Byte-identical: the items move verbatim from `update.rs`.

use crate::spells::SpellMiss;
use shared::ObjectGuid;
use wire::server::spell_cast;
use wire::server::update_object::fields as uf;
use wire::server::update_object::values_update;

/// Builds the `SMSG_ATTACKSTART` that puts an attacker into auto-attack against a victim (the client
/// then shows the swinging stance until a matching [`attack_stop`]).
#[must_use]
pub fn attack_start(attacker: ObjectGuid, victim: ObjectGuid) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::attack::attack_start(attacker.raw(), victim.raw())
}

/// Builds the `SMSG_ATTACKSTOP` that ends auto-attack between two units (target died or left range).
///
/// The trailing flag is the *attacker's* death state — set when the swing stops because the attacker
/// itself died, 0 otherwise. upstream: `Unit::SendMeleeAttackStop` writes `uint32(IsDead() ? 1 : 0)`.
#[must_use]
pub fn attack_stop(
    attacker: ObjectGuid,
    victim: ObjectGuid,
    attacker_dead: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::attack::attack_stop(attacker.raw(), victim.raw(), attacker_dead)
}

/// `SMSG_SPELLLOGMISS` — one avoidance line outside a cast's own `SMSG_SPELL_GO`: a traveling
/// spell refused on arrival (immune, no longer attackable, diminished to nothing), a split-damage
/// caster's immunity, a resisted damage shield. A cast's ordinary misses ride `SMSG_SPELL_GO` only.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendSpellMiss`.
#[must_use]
pub fn spell_log_miss(
    spell: u32,
    caster: ObjectGuid,
    misses: &[(ObjectGuid, SpellMiss)],
) -> (wire::ServerOpcode, Vec<u8>) {
    let misses: Vec<(u64, u8)> = misses
        .iter()
        .map(|&(guid, info)| (guid.raw(), info.get()))
        .collect();
    wire::server::combat_log::spell_log_miss(spell, caster.raw(), &misses)
}

/// Re-exported for the tests that match an outgoing packet by opcode; production code takes the
/// opcode from the builders below.
pub use wire::opcodes::SMSG_CAST_RESULT;

/// The `SMSG_CAST_RESULT` packet confirming a successful cast.
///
/// upstream: `Spell::SendCastResult(SPELL_CAST_OK)` — sent to the caster before `SMSG_SPELL_GO`;
/// without it the client's pending-cast state never clears and the spell bar stays locked.
#[must_use]
pub fn cast_result_ok(spell: u32) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::cast_result::cast_result_ok(spell)
}

/// The `SMSG_CAST_RESULT` packet telling the caster why a spell failed.
///
/// The reason arrives as this port's gameplay vocabulary and leaves as the `uint8(result)` the
/// reference writes; `extras` is the per-reason word tail (spell focus id, totems, equipped item
/// class), which the layout in [`wire::server::cast_result`] documents arm by arm.
///
/// upstream: `Spell::SendCastResult` — status `2`, then the reason byte, then the switch.
#[must_use]
pub fn cast_result_fail(
    spell: u32,
    reason: crate::spells::CastFailure,
    extras: &[u32],
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::cast_result::cast_result_fail(spell, reason.get(), extras)
}

/// The packed caster guid a `SMSG_SPELL_START` / `SMSG_SPELL_GO` writes after its cast source:
/// the caster's own guid, or an EMPTY guid when the true caster is a gameobject — the object
/// itself still leads the packet as its cast source.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellStart` (:3922-3925) and
/// `Spell::SendSpellGo` (:3969-3972) — "write empty guid if GO"
const fn caster_unit_guid(caster: ObjectGuid) -> u64 {
    if caster.is_game_object() {
        0
    } else {
        caster.raw()
    }
}

/// A cast's `SpellCastTargets` block as `SMSG_SPELL_START` and `SMSG_SPELL_GO` write it: the cast's
/// `m_targetMask`, the unit (or gameobject) it names, its item target, and its source and
/// destination points. A field the mask does not flag is not written.
///
/// upstream: classic/src/game/Spells/Spell.h `SpellCastTargets` (`m_targetMask`, `m_unitTarget`,
/// `m_GOTarget`, `m_itemTarget`, `m_srcPos`, `m_destPos`), written by
/// classic/src/game/Spells/Spell.cpp `SpellCastTargets::write` (:283-325)
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CastTargets {
    /// `m_targetMask` (`TARGET_FLAG_*`).
    pub mask: u32,
    /// `m_unitTarget`, under `TARGET_FLAG_UNIT`; [`ObjectGuid::EMPTY`] when the mask flags a unit
    /// the cast does not name (an area cast that struck others).
    pub unit: ObjectGuid,
    /// `m_GOTarget`, under `TARGET_FLAG_GAMEOBJECT` / `TARGET_FLAG_LOCKED`.
    pub object: ObjectGuid,
    /// The item under `TARGET_FLAG_ITEM` / `TARGET_FLAG_TRADE_ITEM`.
    pub item: ObjectGuid,
    /// `m_srcPos`, under `TARGET_FLAG_SOURCE_LOCATION`.
    pub source: (f32, f32, f32),
    /// `m_destPos`, under `TARGET_FLAG_DEST_LOCATION`.
    pub dest: (f32, f32, f32),
}

impl CastTargets {
    /// A block naming one unit (`SpellCastTargets::setUnitTarget`).
    #[must_use]
    pub fn unit(unit: ObjectGuid) -> Self {
        Self {
            mask: spell_cast::TARGET_FLAG_UNIT,
            unit,
            ..Self::default()
        }
    }

    /// The wire block.
    fn wire(&self) -> spell_cast::SpellCastTargets<'static> {
        spell_cast::SpellCastTargets {
            target_flags: self.mask,
            unit_target: self.unit.raw(),
            go_target: self.object.raw(),
            item_target: self.item.raw(),
            source: self.source,
            dest: self.dest,
            ..spell_cast::SpellCastTargets::default()
        }
    }
}

/// The `SMSG_SPELL_START` opening a timed cast on nearby clients (shows the cast bar).
///
/// upstream: `Spell::SendSpellStart` — the leading "cast item" guid is the item for item casts and
/// the **caster** otherwise (never zero: the client matches its pending cast by this guid and
/// locks the spell bar forever if no confirmation matches), flags `CAST_FLAG_UNKNOWN2` plus
/// `CAST_FLAG_HIDDEN_COMBATLOG` when `hidden_in_combat_log`
/// ([`spells::hides_cast_in_combat_log`](crate::spells::hides_cast_in_combat_log)).
#[must_use]
pub fn spell_start(
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: u32,
    cast_ms: u32,
    cast_item: Option<ObjectGuid>,
    ammo: Option<(u32, u32)>,
    hidden_in_combat_log: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    spell_start_with_targets(
        caster,
        CastTargets::unit(target),
        spell,
        cast_ms,
        cast_item,
        ammo,
        hidden_in_combat_log,
    )
}

/// [`spell_start`] writing the cast's whole target block, so a ground-targeted cast's destination
/// reaches every observer. upstream: `Spell::SendSpellStart` — `data << m_targets;` (:3931)
#[must_use]
pub fn spell_start_with_targets(
    caster: ObjectGuid,
    targets: CastTargets,
    spell: u32,
    cast_ms: u32,
    cast_item: Option<ObjectGuid>,
    ammo: Option<(u32, u32)>,
    hidden_in_combat_log: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    let mut flags = spell_cast::CAST_FLAG_UNKNOWN2;
    // upstream: `if (m_triggeredByAuraSpell || m_hideInCombatLog) castFlags |=
    // CAST_FLAG_HIDDEN_COMBATLOG;` (`Spell.cpp:3822`).
    if hidden_in_combat_log {
        flags |= spell_cast::CAST_FLAG_HIDDEN_COMBATLOG;
    }
    if ammo.is_some() {
        flags |= spell_cast::CAST_FLAG_AMMO;
    }
    spell_cast::spell_start(
        cast_item.unwrap_or(caster).raw(),
        caster_unit_guid(caster),
        spell,
        flags,
        cast_ms,
        targets.wire(),
        projectile(ammo),
    )
}

/// The `(display id, inventory type)` pair as the wire block, or a zero pair when the cast carries
/// no [`CAST_FLAG_AMMO`](spell_cast::CAST_FLAG_AMMO) — in which case nothing is written at all.
fn projectile(ammo: Option<(u32, u32)>) -> spell_cast::Ammo {
    let (display_id, inventory_type) = ammo.unwrap_or_default();
    spell_cast::Ammo {
        display_id,
        inventory_type,
    }
}

/// The `SMSG_SPELL_GO` announcing a completed cast and its hit target.
///
/// upstream: `Spell::SendSpellGo` — same cast-source guid rule as [`spell_start`]; flags
/// `CAST_FLAG_UNKNOWN9`, plus `CAST_FLAG_UNKNOWN7` for item casts (recast handling).
#[must_use]
pub fn spell_go(
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: u32,
    cast_item: Option<ObjectGuid>,
) -> (wire::ServerOpcode, Vec<u8>) {
    let mut flags = spell_cast::CAST_FLAG_UNKNOWN9;
    if cast_item.is_some() {
        flags |= spell_cast::CAST_FLAG_UNKNOWN7;
    }
    spell_cast::spell_go(
        cast_item.unwrap_or(caster).raw(),
        caster_unit_guid(caster),
        spell,
        flags,
        &[target.raw()],
        &[],
        spell_cast::SpellCastTargets::unit(target.raw()),
        spell_cast::Ammo::default(),
    )
}

pub use wire::opcodes::SMSG_SPELL_GO;

/// A multi-target `SMSG_SPELL_GO` and the cast it announces.
///
/// The packet is built by [`wire::server::spell_cast::spell_go`]; this carries the decision of
/// WHICH cast flags and targets it gets, which is the half that belongs to `world-core`. It stays
/// a struct rather than a call because the persistent-area-aura bit is OR'd on after construction
/// at two call sites, once the spell's effects are known.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` + `Spell::WriteSpellGoTargets`
#[derive(Debug, Clone)]
pub struct SpellGo {
    /// The cast flags word (`CAST_FLAG_*`).
    pub flags: u16,
    /// The projectile pair, written only under
    /// [`CAST_FLAG_AMMO`](spell_cast::CAST_FLAG_AMMO).
    ammo: spell_cast::Ammo,
    /// The leading "cast source" guid: the cast item for item casts, the caster otherwise.
    cast_item: ObjectGuid,
    /// The casting unit.
    caster: ObjectGuid,
    /// The spell id.
    spell: u32,
    /// Struck targets. The wire builder clamps the list to the 255 the count byte can name.
    hits: Vec<ObjectGuid>,
    /// Avoiding targets and their outcomes.
    misses: Vec<(ObjectGuid, SpellMiss)>,
    /// Each reflector's `reflectResult`: what the reflected spell did to the caster.
    reflect_results: Vec<(ObjectGuid, SpellMiss)>,
    /// The cast's `SpellCastTargets` block: [`CastTargets::unit`] of the primary target unless
    /// [`Self::with_targets`] replaces it.
    targets: CastTargets,
}

impl SpellGo {
    /// Carries each reflector's `reflectResult` — the outcome of the reflected spell on the
    /// caster — onto its REFLECT miss entry.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1001-1008,
    /// `reflectResult`) + `Spell::WriteSpellGoTargets` (:4118-4119)
    #[must_use]
    pub fn with_reflect_results(mut self, results: &[(ObjectGuid, SpellMiss)]) -> Self {
        self.reflect_results = results.to_vec();
        self
    }

    /// Writes `targets` as the cast's `SpellCastTargets` block. upstream: `Spell::SendSpellGo` —
    /// `data << m_targets;` (:3978)
    #[must_use]
    pub fn with_targets(mut self, targets: CastTargets) -> Self {
        self.targets = targets;
        self
    }

    /// The serialized packet body.
    ///
    /// The layout is [`wire::server::spell_cast::spell_go`]; what happens here is the mapping of
    /// this port's [`SpellMiss`] to the raw condition byte, and the reflect result that byte
    /// carries with it.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let hits: Vec<u64> = self.hits.iter().map(|hit| hit.raw()).collect();
        let misses: Vec<spell_cast::SpellMiss> = self
            .misses
            .iter()
            .map(|&(guid, miss_info)| spell_cast::SpellMiss {
                target: guid.raw(),
                condition: miss_info.get(),
                // The reflected spell's own outcome on the caster; `SPELL_MISS_NONE` (0) when it
                // connected. upstream: `Spell::WriteSpellGoTargets` — `if (ihit.missCondition ==
                // SPELL_MISS_REFLECT) data << uint8(ihit.reflectResult);`
                reflect_result: self
                    .reflect_results
                    .iter()
                    .find(|&&(reflector, _)| reflector == guid)
                    .map_or(SpellMiss::NONE.get(), |&(_, result)| result.get()),
            })
            .collect();
        spell_cast::spell_go(
            self.cast_item.raw(),
            caster_unit_guid(self.caster),
            self.spell,
            self.flags,
            &hits,
            &misses,
            self.targets.wire(),
            self.ammo,
        )
        .1
    }
}

impl From<SpellGo> for crate::world::Outgoing {
    fn from(go: SpellGo) -> Self {
        Self::Packet {
            opcode: SMSG_SPELL_GO,
            body: go.body(),
        }
    }
}

/// The cast landing packet for a cast with any mix of struck and avoiding targets: every struck
/// unit in the hit list, every avoider in the miss list with its outcome. A fully avoided cast is
/// the same builder with an empty hit list.
///
/// A triggered cast rides `CAST_FLAG_HIDDEN_COMBATLOG` so the visual plays without a combat-log
/// line; a ranged cast carries `CAST_FLAG_AMMO` and the `(display id, inventory type)` projectile
/// block.
///
/// upstream: `Spell::SendSpellGo` over `m_UniqueTargetInfo`.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the SPELL_GO body carries the cast source, targets, and both cast-flag riders"
)]
pub fn spell_go_multi(
    caster: ObjectGuid,
    primary: ObjectGuid,
    spell: u32,
    cast_item: Option<ObjectGuid>,
    hits: &[ObjectGuid],
    misses: &[(ObjectGuid, SpellMiss)],
    triggered: bool,
    ammo: Option<(u32, u32)>,
) -> SpellGo {
    let mut flags = spell_cast::CAST_FLAG_UNKNOWN9;
    if cast_item.is_some() {
        flags |= spell_cast::CAST_FLAG_UNKNOWN7;
    }
    if triggered {
        flags |= spell_cast::CAST_FLAG_HIDDEN_COMBATLOG;
    }
    if ammo.is_some() {
        flags |= spell_cast::CAST_FLAG_AMMO;
    }
    SpellGo {
        flags,
        ammo: projectile(ammo),
        cast_item: cast_item.unwrap_or(caster),
        caster,
        spell,
        hits: hits.to_vec(),
        misses: misses.to_vec(),
        reflect_results: Vec::new(),
        targets: CastTargets::unit(primary),
    }
}

pub use wire::opcodes::SMSG_ATTACKERSTATEUPDATE;

/// What one resolved white swing reports to the client: the hit-table outcome, the hand, the
/// damage line's school and the three amounts the line splits the swing into.
///
/// upstream: the `CalcDamageInfo` `Unit::SendAttackStateUpdate` serializes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeleeSwingReport {
    /// The hit-table outcome.
    pub outcome: crate::combat::MeleeOutcome,
    /// An off-hand swing (`HITINFO_LEFTSWING`) rather than a main-hand one.
    pub offhand: bool,
    /// The damage line's school INDEX (`GetFirstSchoolInMask`), not its mask.
    pub school: u32,
    /// What the victim actually took: after the block and after the absorb.
    pub damage: u32,
    /// What absorb shields soaked (and what a script's damage veto shaved off).
    pub absorb: u32,
    /// What the shield blocked.
    pub blocked: u32,
}

/// The swing log of an unabsorbed physical swing — [`melee_swing_report`] with a zero absorb and
/// the normal school.
#[must_use]
pub fn melee_swing(
    attacker: ObjectGuid,
    victim: ObjectGuid,
    damage: u32,
    blocked: u32,
    outcome: crate::combat::MeleeOutcome,
    offhand: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    melee_swing_report(
        attacker,
        victim,
        &MeleeSwingReport {
            outcome,
            offhand,
            school: 0,
            damage,
            absorb: 0,
            blocked,
        },
    )
}

/// The swing log carrying the hit-table outcome.
///
/// The layout is [`wire::server::attack::attacker_state_update`]; what happens here is the
/// interpretation the wire rule leaves to `world-core` — which `HITINFO_*` bits each
/// [`MeleeOutcome`](crate::combat::MeleeOutcome) accumulates, and which `VictimState` it maps to.
/// A single damage line: this port has no multi-line weapons.
///
/// upstream: `Unit::CalculateMeleeDamage` (the `HitInfo` accumulation) + `Unit::SendAttackStateUpdate`.
#[must_use]
pub fn melee_swing_report(
    attacker: ObjectGuid,
    victim: ObjectGuid,
    report: &MeleeSwingReport,
) -> (wire::ServerOpcode, Vec<u8>) {
    use crate::combat::MeleeOutcome as O;
    use wire::server::attack as hit;
    let MeleeSwingReport {
        outcome,
        offhand,
        school,
        damage,
        absorb,
        blocked,
    } = *report;
    // Base swing bit per hand, then the outcome flag OR'd on top. upstream: Unit.h HITINFO_*.
    let mut hit_info = if offhand {
        hit::HITINFO_LEFTSWING
    } else {
        hit::HITINFO_NORMALSWING2
    };
    match outcome {
        O::Miss => hit_info |= hit::HITINFO_MISS,
        O::Crit => hit_info |= hit::HITINFO_CRITICALHIT,
        O::Block => hit_info |= hit::HITINFO_BLOCK,
        O::Glance => hit_info |= hit::HITINFO_GLANCING,
        O::Crush => hit_info |= hit::HITINFO_CRUSHING,
        // An evaded swing reads to the client as a miss with no hit sound; its victim state below
        // is what actually renders the floating "Evade".
        // upstream: `Unit::CalculateMeleeDamage`'s `case MELEE_HIT_EVADE` (:1990-1998) —
        // `HITINFO_MISS | HITINFO_SWINGNOHITSOUND` (0x10 | 0x00080000, Unit.h:181/:191).
        O::Evade => hit_info |= hit::HITINFO_MISS | hit::HITINFO_SWINGNOHITSOUND,
        // An immune swing ORs in `HITINFO_NORMALSWING`, which is zero: only its victim state marks
        // it. upstream: `Unit::CalculateMeleeDamage`'s physical-immune arm (:1934-1938).
        O::Dodge | O::Parry | O::Hit | O::Immune => {}
    }
    // An absorbed part plays the absorb sound. upstream: `Unit::CalculateMeleeDamage`
    // (`if (subDamage->absorb) ... HitInfo |= HITINFO_ABSORB`, :2140-2145).
    if absorb > 0 {
        hit_info |= hit::HITINFO_ABSORB;
    }
    // VictimState: 0 unaffected (miss), 1 normal, 2 dodge, 3 parry, 5 block, 6 evade, 7 immune.
    // upstream: Unit.h `VictimState`. A miss is VICTIMSTATE_UNAFFECTED (0), not NORMAL. A block only
    // reads as VICTIMSTATE_BLOCKS when the shield covered the *whole* swing — nothing was left over
    // for an absorb shield or for the victim; a partial block still lands damage and stays
    // VICTIMSTATE_NORMAL. upstream: the per-outcome `TargetState` assignments in
    // `Unit::CalculateMeleeDamage` (MELEE_HIT_MISS -> UNAFFECTED; MELEE_HIT_BLOCK -> BLOCKS only
    // when `blocked_amount >= totalDamage`).
    let damage_state = match outcome {
        O::Miss => hit::VICTIMSTATE_UNAFFECTED,
        O::Dodge => hit::VICTIMSTATE_DODGE,
        O::Parry => hit::VICTIMSTATE_PARRY,
        O::Block if blocked > 0 && damage + absorb == 0 => hit::VICTIMSTATE_BLOCKS,
        O::Evade => hit::VICTIMSTATE_EVADES,
        O::Immune => hit::VICTIMSTATE_IS_IMMUNE,
        _ => hit::VICTIMSTATE_NORMAL,
    };
    // The school INDEX, which is what the reference writes; see the wire module's doc for why the
    // MASK (1) would recolour every physical hit as holy.
    let line = hit::MeleeDamageLine {
        school,
        damage,
        absorb,
        resist: 0,
    };
    hit::attacker_state_update(
        hit_info,
        attacker.raw(),
        victim.raw(),
        damage,
        &[line],
        damage_state,
        0, // spell id — the melee path never names one
        blocked,
    )
}

/// The magic-damage log (`SMSG_SPELLNONMELEEDAMAGELOG`).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per wire field of the damage-log packet"
)]
pub fn spell_damage_log(
    attacker: ObjectGuid,
    target: ObjectGuid,
    spell: u32,
    damage: u32,
    school: u8,
    resisted: u32,
    absorbed: u32,
    periodic: bool,
    hit_info: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    // `damage` is the final amount the victim takes (after resist AND absorb); `absorbed` and
    // `resisted` are reported separately so the client's combat log shows the breakdown.
    // upstream: Unit::SendSpellNonMeleeDamageLog (CalculateAbsorbResistBlock runs first).
    //
    // `periodic` labels the line as a tick — leech passes `isPeriodic = true`.
    wire::server::combat_log::spell_non_melee_damage_log(
        target.raw(),
        attacker.raw(),
        spell,
        damage,
        school,
        absorbed,
        i32::try_from(resisted).unwrap_or(i32::MAX),
        periodic,
        0, // blocked — the spell path never blocks
        hit_info,
    )
}

/// The periodic-tick log (`SMSG_PERIODICAURALOG`) — the floating combat-log line a DoT/HoT/
/// energize tick renders.
///
/// `aura_type` is `mod->m_auraname` and must agree with `tail`'s variant: the client parses the
/// tail by that word. The four tails and their widths live in
/// [`wire::server::combat_log::PeriodicAuraTail`].
///
/// upstream: `Unit::SendPeriodicAuraLog`.
#[must_use]
pub fn periodic_aura_log(
    target: ObjectGuid,
    caster: ObjectGuid,
    spell: u32,
    aura_type: u32,
    tail: wire::server::combat_log::PeriodicAuraTail,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::combat_log::periodic_aura_log(target.raw(), caster.raw(), spell, aura_type, tail)
}

/// The heal log (`SMSG_SPELLHEALLOG`).
#[must_use]
pub fn spell_heal_log(
    caster: ObjectGuid,
    victim: ObjectGuid,
    spell: u32,
    amount: u32,
    critical: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::combat_log::spell_heal_log(victim.raw(), caster.raw(), spell, amount, critical)
}

pub use wire::opcodes::SMSG_PERIODICAURALOG;

/// The XP-gain toast (`SMSG_LOG_XPGAIN`).
///
/// The layout — including the tail that rides the KILL rather than the quest, which the typed
/// model had the other way round — lives in [`wire::server::combat_log::log_xp_gain`].
///
/// upstream: `Player::SendLogXPGain`.
#[must_use]
pub fn log_xp_gain(
    target: ObjectGuid,
    total: u32,
    without_rested: u32,
    kill: bool,
    group_rate: f32,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::combat_log::log_xp_gain(target.raw(), total, without_rested, kill, group_rate)
}

/// The energize log (`SMSG_SPELLENERGIZELOG`).
///
/// `power` is the `Powers` id of the pool actually credited — for a direct energize that is the
/// effect's `EffectMiscValue` verbatim, NOT the victim's class pool. Upstream writes
/// `uint32(powertype)` straight from the value handed to `EnergizeBySpell`, so a rage energize on a
/// druid logs `POWER_RAGE`. Reading it off the class was only ever accidentally right, because the
/// gate above it happened to admit nothing else.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnergizeSpellLog` (:7212-7221)
#[must_use]
pub fn spell_energize_log(
    caster: ObjectGuid,
    victim: ObjectGuid,
    spell: u32,
    power: i32,
    amount: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    // The reference writes `uint32(powertype)` with no validation, and `Powers` carries
    // `POWER_HEALTH = 0xFFFFFFFE` outside the ordinary 0..=4 run, so the id is reinterpreted
    // rather than matched against a closed set.
    let power = u32::from_ne_bytes(power.to_ne_bytes());
    wire::server::combat_log::spell_energize_log(victim.raw(), caster.raw(), spell, power, amount)
}

/// A partial update writing the caster's combo target and point count. `PLAYER_FIELD_BYTES` byte 1
/// is the combo count; the other bytes (flags, action-bar toggles, highest honor rank) ride along so
/// the shared field is not clobbered. upstream: `Player::SendComboPoints` (`PLAYER_FIELD_COMBO_TARGET`
/// + `PLAYER_FIELD_BYTES` byte 1).
#[must_use]
pub fn combo_update(
    player: ObjectGuid,
    target: ObjectGuid,
    flags: u8,
    points: u8,
    action_bar: u8,
    highest_rank: u8,
) -> (wire::ServerOpcode, Vec<u8>) {
    let target = target.raw();
    values_update(
        player.raw(),
        &[
            (
                uf::FIELD_PLAYER_FIELD_COMBO_TARGET,
                u32::try_from(target & u64::from(u32::MAX)).unwrap_or(0),
            ),
            (
                uf::FIELD_PLAYER_FIELD_COMBO_TARGET + 1,
                u32::try_from(target >> 32).unwrap_or(0),
            ),
            (
                uf::FIELD_PLAYER_FIELD_BYTES,
                u32::from(flags)
                    | (u32::from(points) << 8)
                    | (u32::from(action_bar) << 16)
                    | (u32::from(highest_rank) << 24),
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::HighGuid;

    /// The heal log's crit flag is the caller's, not a constant.
    ///
    /// The layout itself is pinned in `wire::server::combat_log`; what this covers is the wiring
    /// between the caster's crit roll and that byte. Found missing by mutation — forcing
    /// `critical` to `false` inside the helper left the whole suite green, so a critical heal
    /// could have been logged as an ordinary one undetected.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendHealSpellLog` (:6943) —
    /// `data << uint8(critical ? 1 : 0);`
    #[test]
    fn the_heal_log_forwards_the_crit_flag_it_is_given() {
        // Arrange
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let victim = ObjectGuid::from_high_counter(HighGuid::Player, 2);

        // Act
        let (_, plain) = spell_heal_log(caster, victim, 2050, 300, false);
        let (_, crit) = spell_heal_log(caster, victim, 2050, 300, true);

        // Assert: the trailing byte is the only difference, and it tracks the argument.
        assert_eq!(plain.last(), Some(&0), "an ordinary heal is not flagged");
        assert_eq!(crit.last(), Some(&1), "a critical heal is");
        assert_eq!(
            plain.get(..plain.len() - 1),
            crit.get(..crit.len() - 1),
            "nothing else moves",
        );
    }

    /// Every byte of a main-hand white swing, pinned against `Unit::SendAttackStateUpdate`.
    ///
    /// The sub-damage line's school is the school **index** (`GetFirstSchoolInMask`), not the
    /// school mask: physical melee is `SPELL_SCHOOL_NORMAL` = 0. Writing the mask (1) there
    /// labels every swing `SPELL_SCHOOL_HOLY` in the client's combat log.
    #[test]
    fn melee_swing_matches_the_reference_frame() {
        use crate::combat::MeleeOutcome;

        // Arrange: player counter 1 (raw 0x01) and creature entry 7 counter 2
        // (raw 0xF130_0007_0000_0002).
        let attacker = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let victim = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);

        // Act
        let (_, body) = melee_swing(attacker, victim, 50, 0, MeleeOutcome::Hit, false);

        // Assert
        let mut want = Vec::new();
        want.extend_from_slice(&0x0000_0002_u32.to_le_bytes()); // HITINFO_NORMALSWING2
        want.extend_from_slice(&[0x01, 0x01]); // packed attacker
        want.extend_from_slice(&[0xC9, 0x02, 0x07, 0x30, 0xF1]); // packed victim
        want.extend_from_slice(&50_u32.to_le_bytes()); // total damage
        want.push(1); // one sub-damage line
        want.extend_from_slice(&0_u32.to_le_bytes()); // SPELL_SCHOOL_NORMAL (index, not mask)
        want.extend_from_slice(&50.0_f32.to_le_bytes()); // damage (float)
        want.extend_from_slice(&50_u32.to_le_bytes()); // damage (uint)
        want.extend_from_slice(&0_u32.to_le_bytes()); // absorb
        want.extend_from_slice(&0_u32.to_le_bytes()); // resist
        want.extend_from_slice(&1_u32.to_le_bytes()); // VICTIMSTATE_NORMAL
        want.extend_from_slice(&0_u32.to_le_bytes()); // unknown1
        want.extend_from_slice(&0_u32.to_le_bytes()); // spell id
        want.extend_from_slice(&0_u32.to_le_bytes()); // blocked
        assert_eq!(
            body, want,
            "SMSG_ATTACKERSTATEUPDATE diverges from Unit::SendAttackStateUpdate"
        );
    }

    /// The hit/miss counts are single bytes: upstream writes at most 255 of each and drops the
    /// rest. The typed model derives its count with `len() as u8`, which wraps past 255 while
    /// still writing every entry — a 256-target cast would announce 0 and desync the client.
    #[test]
    fn spell_go_clamps_its_target_lists_to_the_wire_count_byte() {
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let hits: Vec<ObjectGuid> = (1..=300)
            .map(|counter| ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, counter))
            .collect();
        let misses: Vec<(ObjectGuid, SpellMiss)> = (301..=600)
            .map(|counter| {
                (
                    ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, counter),
                    SpellMiss::MISS,
                )
            })
            .collect();

        let go = spell_go_multi(caster, caster, 10, None, &hits, &misses, false, None);
        let body = go.body();

        // The count byte sits after the two packed guids (2 + 2), the spell id (4) and the
        // cast flags (2).
        let hit_count = *body.get(10).expect("hit count byte");
        assert_eq!(hit_count, 255, "the hit list is capped at 255 entries");
        let miss_count = *body
            .get(10 + 1 + 255 * 8)
            .expect("miss count byte after 255 hit guids");
        assert_eq!(miss_count, 255, "the miss list is capped at 255 entries");
    }

    /// Every byte of a reflected cast's `SMSG_SPELL_GO`, pinned against
    /// `Spell::WriteSpellGoTargets`. A `SPELL_MISS_REFLECT` (11) entry carries a SECOND byte after
    /// its condition — `uint8(ihit.reflectResult)` — which the typed `SpellMiss` model has no field
    /// for. Without it the frame is 28 bytes where upstream writes 29, and the missing byte lands
    /// immediately before the `SpellCastTargets` block, so the client reads the `u16` target-flags
    /// word one byte early and mis-parses everything after it.
    ///
    /// Live on 47 static spawns (Blackfathom Sea Witch, Arcane Chimaerok, Obsidian Golem/
    /// Eradicator, Captain Halyndor, Jadespine Basilisk) plus the script-spawned Majordomo Executus
    /// (20619 Magic Reflection) and Arcane Nullifier X-21 (10831 Reflection Field, 100%).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` (:4025-4033)
    #[test]
    fn spell_go_reflect_miss_carries_the_reflect_result_byte() {
        // Arrange — player counter 1 (raw 0x01), creature entry 7 counter 2
        // (raw 0xF130_0007_0000_0002) reflecting spell 133 (Fireball).
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let target = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);

        // Act
        let go = spell_go_multi(
            caster,
            target,
            133,
            None,
            &[],
            &[(target, SpellMiss::REFLECT)],
            false,
            None,
        );
        let body = go.body();

        // Assert
        let mut want = Vec::new();
        want.extend_from_slice(&[0x01, 0x01]); // packed cast source (the caster)
        want.extend_from_slice(&[0x01, 0x01]); // packed caster
        want.extend_from_slice(&133_u32.to_le_bytes()); // spell id
        want.extend_from_slice(&0x0100_u16.to_le_bytes()); // CAST_FLAG_UNKNOWN9
        want.push(0); // no hits
        want.push(1); // one miss
        want.extend_from_slice(&target.raw().to_le_bytes()); // full 8-byte miss guid
        want.push(11); // SPELL_MISS_REFLECT
        want.push(0); // reflectResult = SPELL_MISS_NONE
        want.extend_from_slice(&0x0002_u16.to_le_bytes()); // TARGET_FLAG_UNIT
        want.extend_from_slice(&[0xC9, 0x02, 0x07, 0x30, 0xF1]); // packed unit target
        assert_eq!(
            body, want,
            "SMSG_SPELL_GO diverges from Spell::WriteSpellGoTargets"
        );
        assert_eq!(
            body.len(),
            29,
            "a reflected cast's body is 29 bytes, not 28"
        );
    }

    /// `Spell::SendSpellGo` computes ONE cast-flag word for the packet whether or not every target
    /// avoided the spell: `CAST_FLAG_HIDDEN_COMBATLOG` when triggered, `CAST_FLAG_AMMO` (with its
    /// trailing projectile pair) when ranged, `CAST_FLAG_PERSISTENT_AA` for a persistent-area-aura
    /// spell, `CAST_FLAG_UNKNOWN7` for an item cast. The retired `spell_go_miss` — the second,
    /// all-avoided builder — hardcoded `CAST_FLAG_UNKNOWN9` alone, so a fully avoided ranged cast
    /// drew an arrow-less miss and a fully avoided triggered cast wrote a combat-log line upstream
    /// suppresses. There is now one builder for both, and the zero-hit case is an empty hit list.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` (:3859-3870)
    #[test]
    fn an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags() {
        // Arrange — a triggered, ranged cast that its only target resisted.
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let target = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);

        // Act — the zero-hit announcement, plus the persistent-area-aura rider callers set.
        let mut go = spell_go_multi(
            caster,
            target,
            133,
            None,
            &[],
            &[(target, SpellMiss::RESIST)],
            true,
            Some((1234, 25)),
        );
        go.flags |= wire::server::spell_cast::CAST_FLAG_PERSISTENT_AA;
        let body = go.body();

        // Assert — HIDDEN_COMBATLOG 0x01 | PERSISTENT_AA 0x10 | AMMO 0x20 | UNKNOWN9 0x100.
        let flags_word = u16::from_le_bytes([
            *body.get(8).expect("cast flags low byte"),
            *body.get(9).expect("cast flags high byte"),
        ]);
        assert_eq!(
            flags_word, 0x0131,
            "an all-avoided cast keeps every cast-flag rider"
        );
        // The projectile pair trails the SpellCastTargets block.
        let ammo = body.split_at(body.len().saturating_sub(8)).1;
        let mut want_ammo = Vec::new();
        want_ammo.extend_from_slice(&1234_u32.to_le_bytes());
        want_ammo.extend_from_slice(&25_u32.to_le_bytes());
        assert_eq!(
            ammo, want_ammo,
            "CAST_FLAG_AMMO carries its projectile pair"
        );
    }
}
