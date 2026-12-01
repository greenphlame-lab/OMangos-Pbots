//! Partial field-update packet builders, extracted from [`super`](super) (the `update.rs` monolith
//! split).
//!
//! Small `SMSG_UPDATE_OBJECT` builders that rewrite one player/item field group at a time (max
//! vitals, health/power, xp/level, coinage, duel/farsight/guild fields, item stack/charges/dyn-flags,
//! inventory + visible-item + weapon slots, profession points, durability, unit bytes, item push).
//! Byte-identical: the items move verbatim from `update.rs`.

use dbc::Dbc;
use shared::ObjectGuid;
use wire::server::update_object;
use wire::server::update_object::fields as uf;
use wire::server::update_object::values_update;

use crate::entities::{OwnedItem, Player, PowerKind, power_id, power_kind};

use super::{
    BASE_ATTACK_TIME_MS, BuildError, attack_time_field, float_to_int, item_block,
    player_melee_attack_power, player_ranged_attack_power, prop_enchants, to_f32,
};

/// How many slots `PLAYER_FIELD_INV_SLOT_HEAD + slot * 2` can address.
///
/// Upstream indexes every carried item that way — `SetGuidValue(PLAYER_FIELD_INV_SLOT_HEAD +
/// (slot * 2), …)` — and never bounds `slot` against the 23-entry `INV_SLOT_HEAD` array, because
/// it does not have to: the descriptor's guid arrays are laid out back to back, so the arithmetic
/// walks straight on into the backpack (`PACK_SLOT_1`), the bank, the bank bags, the buyback
/// window and the keyring. The run ends where the next non-guid field begins, `PLAYER_FARSIGHT`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::EquipItem` (:10217) /
/// `Player::VisualizeItem`; classic/src/game/Entities/UpdateFields.h (the guid-array run)
const INV_SLOTS: u16 = (uf::FIELD_PLAYER_FARSIGHT - uf::FIELD_PLAYER_INV_SLOT_HEAD) / 2;

/// One equipment slot's twelve `PLAYER_VISIBLE_ITEM_x` dwords.
///
/// upstream: classic/src/game/Entities/Item.h `MAX_VISIBLE_ITEM_OFFSET` (12)
const VISIBLE_ITEM_STRIDE: u16 = 12;

/// The equipment slots `PLAYER_VISIBLE_ITEM_1_CREATOR` covers.
///
/// upstream: classic/src/game/Entities/UpdateFields.h (`Size:2, count = 19`)
const VISIBLE_ITEM_SLOTS: u8 = 19;

/// The enchant slots the client inspects, written at `VisibleBase + 1 + i`.
///
/// upstream: classic/src/game/Entities/Item.h `MAX_INSPECTED_ENCHANTMENT_SLOT` (2)
const INSPECTED_ENCHANT_SLOTS: usize = 2;

/// A guid as the two dwords a descriptor slot pair holds, low then high.
pub(crate) fn guid_fields(base: u16, guid: u64) -> [(u16, u32); 2] {
    let [low, high] = [guid & u64::from(u32::MAX), guid >> 32];
    [
        (base, u32::try_from(low).unwrap_or(0)),
        (base + 1, u32::try_from(high).unwrap_or(0)),
    ]
}

/// The `UNIT_FIELD_POWER1 + power` / `UNIT_FIELD_MAXPOWER1 + power` slot a pool writes to.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::SetPower` / `Unit::SetMaxPower`
fn power_slot(kind: PowerKind) -> u16 {
    u16::try_from(power_id(kind)).unwrap_or(0)
}

/// A partial update rewriting a player's maximum (and clamped current) health, and — for a mana
/// class — maximum and current mana, after a stamina/intellect change. upstream: `UpdateMaxHealth`
/// / `UpdateMaxPower` re-sending the vital fields.
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
#[must_use]
pub fn max_vitals_update(
    guid: ObjectGuid,
    max_health: u32,
    health: u32,
    power: Option<(PowerKind, u32, u32)>,
) -> (wire::ServerOpcode, Vec<u8>) {
    let mut fields = vec![
        (uf::FIELD_UNIT_MAXHEALTH, max_health),
        (uf::FIELD_UNIT_HEALTH, health),
    ];
    // The pool decides the SLOT: rage is `UNIT_FIELD_*POWER2` and energy `*POWER4`. This function
    // alone hardcoded slot 1, so a rage or energy change was computed server-side and then written
    // to the mana word, where no client reads it.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::SetMaxPower` —
    // `SetStatInt32Value(UNIT_FIELD_MAXPOWER1 + power, val)`
    if let Some((kind, max_power, power)) = power {
        let slot = power_slot(kind);
        fields.push((uf::FIELD_UNIT_MAXPOWER1 + slot, max_power));
        fields.push((uf::FIELD_UNIT_POWER1 + slot, power));
    }
    values_update(guid.raw(), &fields)
}

/// Builds a partial `SMSG_UPDATE_OBJECT` that updates only a unit's current health on nearby clients
/// (so health bars track combat without resending the whole create-block).
///
/// The old `is_player` parameter chose between the typed `Player` and `Unit` masks. That choice
/// never reached the wire — `UNIT_FIELD_HEALTH` is index 22 for both — and the object's class rides
/// the mask width `values_update` derives from the guid.
#[must_use]
pub fn health_update(guid: ObjectGuid, health: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(guid.raw(), &[(uf::FIELD_UNIT_HEALTH, health)])
}

/// Builds a partial `SMSG_UPDATE_OBJECT` writing ONE of a player's five power fields, chosen by
/// `Powers` id (`UNIT_FIELD_POWER1 + power`) rather than by the player's class — a player owns all
/// five slots, and a rage or energy energize aimed at a mana class writes the slot the effect names.
///
/// An id outside `[0, MAX_POWERS)` falls back to the mana slot, as the typed builder's own
/// catch-all arm did; `Player::max_power_of` already reports 0 for those, so the energize path
/// never reaches here with one.
///
/// upstream: classic/src/game/Entities/Unit.h `Unit::SetPower` (`UNIT_FIELD_POWER1 + power`).
#[must_use]
pub fn power_update_of(guid: ObjectGuid, power: i32, value: u32) -> (wire::ServerOpcode, Vec<u8>) {
    let slot = u16::try_from(power).unwrap_or(0).min(4);
    values_update(guid.raw(), &[(uf::FIELD_UNIT_POWER1 + slot, value)])
}

/// [`power_update_of`] for a player's own class pool (mana, rage or energy by class).
#[must_use]
pub fn power_update(guid: ObjectGuid, class: u8, power: u32) -> (wire::ServerOpcode, Vec<u8>) {
    power_update_of(guid, power_id(power_kind(class)), power)
}

/// A partial update advancing a player's experience bar on their own client.
#[must_use]
pub fn xp_update(guid: ObjectGuid, xp: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(guid.raw(), &[(uf::FIELD_PLAYER_XP, xp)])
}

/// A partial update applying a level-up: new level, reset experience bar, and full vitals.
///
/// Stats and attack power follow separately through the aura-modifier refresh, which already
/// broadcasts them.
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
#[expect(
    clippy::too_many_arguments,
    reason = "the distinct level-up fields the oracle re-sends in GiveLevel; a struct would only \
              indirect them"
)]
#[must_use]
pub fn level_up_update(
    guid: ObjectGuid,
    level: u8,
    xp: u32,
    next_level_xp: u32,
    health: u32,
    max_power: u32,
    base_health: u32,
    base_mana: u32,
    class: u8,
) -> (wire::ServerOpcode, Vec<u8>) {
    let kind = power_kind(class);
    let mut fields = vec![
        (uf::FIELD_UNIT_LEVEL, u32::from(level)),
        (uf::FIELD_PLAYER_XP, xp),
        (uf::FIELD_PLAYER_NEXT_LEVEL_XP, next_level_xp),
        (uf::FIELD_UNIT_HEALTH, health),
        (uf::FIELD_UNIT_MAXHEALTH, health),
        // The stamina-free class create-health grows per level; the oracle re-runs SetCreateHealth
        // in GiveLevel, so re-send it (and base mana for mana users) here too.
        // upstream: Player::GiveLevel.
        (uf::FIELD_UNIT_BASE_HEALTH, base_health),
        (uf::FIELD_UNIT_MAXPOWER1 + power_slot(kind), max_power),
    ];
    if kind == PowerKind::Mana {
        fields.push((uf::FIELD_UNIT_BASE_MANA, base_mana));
    }
    values_update(guid.raw(), &fields)
}

/// A partial update showing a player's new money total on their own client.
#[must_use]
pub fn coinage_update(guid: ObjectGuid, money: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(guid.raw(), &[(uf::FIELD_PLAYER_FIELD_COINAGE, money)])
}

/// A partial update setting a player's duel fields: `PLAYER_DUEL_ARBITER` (the flag object both
/// duelists watch) and `PLAYER_DUEL_TEAM` (0 while pending, 1/2 once the countdown fires). Clearing
/// a duel sends a zero guid and team `0`. upstream: `Player::SetGuidValue(PLAYER_DUEL_ARBITER, …)` +
/// `SetUInt32Value(PLAYER_DUEL_TEAM, …)`.
#[must_use]
pub fn duel_fields_update(
    guid: ObjectGuid,
    arbiter: ObjectGuid,
    team: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    let [low, high] = guid_fields(uf::FIELD_PLAYER_DUEL_ARBITER, arbiter.raw());
    values_update(guid.raw(), &[low, high, (uf::FIELD_PLAYER_DUEL_TEAM, team)])
}

/// A partial update writing a player's `PLAYER_FARSIGHT` to the object it sees from — the
/// viewpoint's guid while a farsight/bind-sight binding is active, or a zero guid on reset (view
/// from self). The 1.12.1 client reads this field to centre its camera on the viewpoint.
/// upstream: `Camera::SetView`'s `SetGuidValue(PLAYER_FARSIGHT, …)`.
#[must_use]
pub fn farsight_update(player: ObjectGuid, viewpoint: ObjectGuid) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(
        player.raw(),
        &guid_fields(uf::FIELD_PLAYER_FARSIGHT, viewpoint.raw()),
    )
}

/// A partial update setting a player's `PLAYER_GUILDID` and `PLAYER_GUILDRANK` (guild join/leave/
/// rank change). A `guild_id` of `0` clears membership. upstream: `Player::SetInGuild` /
/// `SetRank`.
#[must_use]
pub fn guild_fields_update(
    guid: ObjectGuid,
    guild_id: u32,
    rank: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(
        guid.raw(),
        &[
            (uf::FIELD_PLAYER_GUILDID, guild_id),
            (uf::FIELD_PLAYER_GUILDRANK, rank),
        ],
    )
}

/// A partial update changing an existing item's stack count (loot merged onto a carried stack).
#[must_use]
pub fn stack_count_update(item: ObjectGuid, count: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(item.raw(), &[(uf::FIELD_ITEM_STACK_COUNT, count)])
}

/// A partial update rewriting an item's remaining spell charges (`ITEM_FIELD_SPELL_CHARGES`),
/// so a multi-charge consumable (a triage bandage) shows its count ticking down.
#[must_use]
pub fn spell_charges_update(item: ObjectGuid, charges: i32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(
        item.raw(),
        &[(uf::FIELD_ITEM_SPELL_CHARGES, charges.cast_unsigned())],
    )
}

/// A partial update rewriting a unit's dynamic flags (the loot sparkle on a fresh corpse).
#[must_use]
pub fn dynamic_flags_update(guid: ObjectGuid, flags: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(guid.raw(), &[(uf::FIELD_UNIT_DYNAMIC_FLAGS, flags)])
}

/// The raw indexed-field pairs (`CONTAINER_FIELD_SLOT_*`) that link an equipped bag to the items it
/// holds, one guid (two fields) per slot — an empty slot is a zero guid. Sent on the bag's object so
/// the bag UI populates. upstream: `Bag::SetSlot` writes to `CONTAINER_FIELD_SLOT_1 + slot*2`.
#[must_use]
pub fn container_slot_fields(contents: &[Option<ObjectGuid>]) -> Vec<(u16, u32)> {
    let mut fields = Vec::with_capacity(contents.len() * 2);
    for (slot, item) in contents.iter().enumerate() {
        let base = uf::FIELD_CONTAINER_SLOT_1 + u16::try_from(slot * 2).unwrap_or(0);
        fields.extend(guid_fields(base, item.map_or(0, ObjectGuid::raw)));
    }
    fields
}

/// The update that creates a freshly looted item object and points the owner's built-in inventory
/// slot (`PLAYER_FIELD_INV_SLOT_*`) at it, as a raw `SMSG_UPDATE_OBJECT` **body** for the raw send
/// lane.
///
/// Hand-assembled rather than typed because the item's create block carries field indices the typed
/// `UpdateItem` mask cannot name — `ITEM_FIELD_ENCHANTMENT`'s temp slot (25/26/27) and the three
/// `PROP_ENCHANTMENT_SLOT_*` ids (31/34/37); see [`item_block`]. The owner's inventory-slot
/// rewrite rides the same body as an ordinary `UPDATETYPE_VALUES` block, exactly as the typed
/// two-object message did.
///
/// # Errors
/// Returns [`BuildError`] if an item field does not fit the wire or the slot index is not a
/// built-in slot.
pub fn new_item_update(
    owner: ObjectGuid,
    item: &OwnedItem,
    dbc: &Dbc,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    let inv = inv_slot_fields(item.slot, item.guid.raw())?;
    Ok(update_object::update_object(
        false,
        &[
            item_block(item, owner, owner, prop_enchants(dbc, item.random_prop))?,
            update_object::values_block(owner.raw(), &update_object::fields_block(&inv)),
        ],
    ))
}

/// The update that creates a freshly stored item object held inside an equipped bag (`bag_guid` is
/// the container), as a raw `SMSG_UPDATE_OBJECT` body. The bag's slot link is sent separately.
/// upstream: `Item::Create` with the container as `ITEM_FIELD_CONTAINED`.
///
/// # Errors
/// Returns [`BuildError`] if an item field does not fit the wire.
pub fn new_bag_item_update(
    owner: ObjectGuid,
    bag_guid: ObjectGuid,
    item: &OwnedItem,
    dbc: &Dbc,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    Ok(update_object::update_object(
        false,
        &[item_block(
            item,
            owner,
            bag_guid,
            prop_enchants(dbc, item.random_prop),
        )?],
    ))
}

/// A partial update rewriting an item's current durability.
#[must_use]
pub fn durability_update(item: ObjectGuid, durability: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(item.raw(), &[(uf::FIELD_ITEM_DURABILITY, durability)])
}

/// A create block for an item object alone, without touching any inventory slot — buyback
/// entries exist client-side but sit in no bag. A raw `SMSG_UPDATE_OBJECT` body, for the same
/// reason as [`new_item_update`].
///
/// # Errors
/// Returns [`BuildError`] if an item field is out of range.
pub fn unplaced_item_update(
    owner: ObjectGuid,
    item: &OwnedItem,
    dbc: &Dbc,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    Ok(update_object::update_object(
        false,
        &[item_block(
            item,
            owner,
            owner,
            prop_enchants(dbc, item.random_prop),
        )?],
    ))
}

/// A partial update rewriting a player's stand state (`UNIT_FIELD_BYTES_1` byte 0) for everyone
/// nearby (the sit/stand animation, shapeshift forms, the stealth creep).
///
/// The whole `UNIT_FIELD_BYTES_1` word is written: stand state, shapeshift form, and the
/// visibility flags travel together (byte 1 is the pet loyalty slot, unused).
///
#[must_use]
pub fn unit_bytes1_update(
    guid: ObjectGuid,
    stand_state: u8,
    form: u8,
    vis_flags: u8,
) -> (wire::ServerOpcode, Vec<u8>) {
    let word = u32::from(stand_state) | (u32::from(form) << 16) | (u32::from(vis_flags) << 24);
    values_update(guid.raw(), &[(uf::FIELD_UNIT_BYTES_1, word)])
}

/// One built-in inventory slot's guid pair (`PLAYER_FIELD_INV_SLOT_HEAD + slot * 2`).
///
/// # Errors
/// Returns [`BuildError`] if `slot` is past the 23 built-in slots (19 equipment + 4 bag).
///
/// upstream: classic/src/game/Entities/Player.cpp — `SetGuidValue(PLAYER_FIELD_INV_SLOT_HEAD +
/// (slot * 2), …)`
pub(crate) fn inv_slot_fields(slot: u8, item: u64) -> Result<[(u16, u32); 2], BuildError> {
    if u16::from(slot) >= INV_SLOTS {
        return Err(BuildError::InvalidEnum {
            field: "inventory slot",
            value: slot,
        });
    }
    Ok(guid_fields(
        uf::FIELD_PLAYER_INV_SLOT_HEAD + u16::from(slot) * 2,
        item,
    ))
}

/// A self-only partial update rewriting the given built-in inventory-slot guids (the paper doll
/// and bag layout after items move). A zero guid empties the slot.
///
/// # Errors
/// Returns [`BuildError`] if a slot index is not a built-in slot.
pub fn inv_slots_update(
    owner: ObjectGuid,
    slots: &[(u8, u64)],
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    let mut fields = Vec::with_capacity(slots.len() * 2);
    for &(slot, item) in slots {
        fields.extend(inv_slot_fields(slot, item)?);
    }
    Ok(values_update(owner.raw(), &fields))
}

/// The public `PLAYER_VISIBLE_ITEM_x` words for one equipment slot: the item's creator guid, its
/// entry, **both** inspected enchant slots — `PERM_ENCHANTMENT_SLOT` then `TEMP_ENCHANTMENT_SLOT`,
/// the two `MAX_INSPECTED_ENCHANTMENT_SLOT` slots the reference loops over — the rolled random
/// property id and the suffix factor.
///
/// `None` is the reference's `pItem == nullptr` arm and zeroes every word. A slot that still holds
/// an item never takes that arm: letting a temporary enchant expire rewrites the words from the
/// live item, it does not clear the permanent enchant or the suffix.
///
/// The suffix factor stays `0`: `GetItemSuffixFactor` reads `ITEM_FIELD_PROPERTY_SEED`, which only
/// random-*suffix* items (a negative property id) carry, and this port models neither the seed nor
/// negative property ids — `Item::Create` never writes the seed either.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot`
#[must_use]
pub fn visible_item_fields(item: Option<&OwnedItem>) -> VisibleGear {
    let Some(item) = item else {
        return VisibleGear::default();
    };
    VisibleGear {
        creator: item.creator.raw(),
        item: item.entry,
        enchants: [
            item.perm_enchant,
            item.temp_enchant.map_or(0, |enchant| enchant.id),
        ],
        random_property_id: item.random_prop,
        item_suffix_factor: 0,
    }
}

/// The seven `PLAYER_VISIBLE_ITEM_x` words for one equipment slot, as this port names them.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VisibleGear {
    /// `PLAYER_VISIBLE_ITEM_x_CREATOR` — who crafted it (a guid, two dwords).
    pub creator: u64,
    /// `PLAYER_VISIBLE_ITEM_x_0` — the item entry.
    pub item: u32,
    /// The two `MAX_INSPECTED_ENCHANTMENT_SLOT` enchant ids: permanent, then temporary.
    pub enchants: [u32; INSPECTED_ENCHANT_SLOTS],
    /// `PLAYER_VISIBLE_ITEM_x_PROPERTIES` — the rolled random-property id.
    pub random_property_id: u32,
    /// `PLAYER_VISIBLE_ITEM_x_PAD` — the suffix factor.
    pub item_suffix_factor: u32,
}

impl VisibleGear {
    /// The slot's twelve-dword window, as the seven `(index, value)` pairs upstream writes.
    ///
    /// The creator guid is at `+0`/`+1`, the entry at `+2`, the inspected enchants at `+3`/`+4`,
    /// and — skipping the four unwritten enchant words the vanilla client ignores — the property
    /// id at `+10` and the suffix factor at `+11`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot` (:10173-10201)
    pub(crate) fn slot_fields(self, slot: u8) -> Option<[(u16, u32); 7]> {
        if slot >= VISIBLE_ITEM_SLOTS {
            return None;
        }
        let slot = u16::from(slot);
        let [creator_low, creator_high, item, perm, temp, property] = self.mask_fields(slot);
        let base = uf::FIELD_PLAYER_VISIBLE_ITEM_1_CREATOR + slot * VISIBLE_ITEM_STRIDE;
        Some([
            creator_low,
            creator_high,
            item,
            perm,
            temp,
            property,
            // The pad word rides along so an unequip clears it, matching the `pItem == nullptr`
            // arm.
            (base + 11, self.item_suffix_factor),
        ])
    }

    fn mask_fields(self, slot: u16) -> [(u16, u32); 6] {
        let base = uf::FIELD_PLAYER_VISIBLE_ITEM_1_CREATOR + slot * VISIBLE_ITEM_STRIDE;
        let [creator_low, creator_high] = guid_fields(base, self.creator);
        [
            creator_low,
            creator_high,
            (base + 2, self.item),
            (base + 3, self.enchants[0]),
            (base + 4, self.enchants[1]),
            (base + 10, self.random_property_id),
        ]
    }
}

/// A public partial update showing (or, with the [`visible_item_fields`] `None` arm, clearing) a
/// worn equipment slot on the player model.
///
/// The words come from [`visible_item_fields`], the one `SetVisibleItemSlot` mapping the create
/// block also goes through, so an equip, an unequip, a temporary enchant and its expiry all publish
/// the same seven words the create did — the permanent enchant and the random property included.
///
/// upstream: `Player::SetVisibleItemSlot`.
///
/// # Errors
/// Returns [`BuildError`] if `slot` is not an equipment slot.
pub fn visible_item_update(
    owner: ObjectGuid,
    slot: u8,
    gear: VisibleGear,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    if slot >= VISIBLE_ITEM_SLOTS {
        return Err(BuildError::InvalidEnum {
            field: "visible item slot",
            value: slot,
        });
    }
    let mut fields = gear.mask_fields(u16::from(slot)).to_vec();
    // The pad word rides along so an unequip clears it, matching the `pItem == nullptr` arm.
    let base = uf::FIELD_PLAYER_VISIBLE_ITEM_1_CREATOR + u16::from(slot) * VISIBLE_ITEM_STRIDE;
    fields.push((base + 11, gear.item_suffix_factor));
    Ok(values_update(owner.raw(), &fields))
}

/// The number of primary-profession slots a character with GM tier `gm_level` gets:
/// `MaxPrimaryTradeSkill` (2 on retail) normally, or 10 for an account at or above
/// `TradeSkill.GMIgnore.MaxPrimarySkillsCount` — the bypass that lets an operator `.learn` every
/// profession on one character. That tier defaults to `SEC_CONSOLE` (4), which no in-game session
/// holds, so by default nobody bypasses.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::InitPrimaryProfessions` (:18022) —
/// `GetSession()->GetSecurity() < AccountTypes(getConfig(TRADE_SKILL_GMIGNORE_MAX_PRIMARY_COUNT))
///  ? getConfig(MAX_PRIMARY_TRADE_SKILL) : 10`
#[must_use]
pub fn max_primary_professions(gm_level: u8, config: &crate::config::ServerConfig) -> u32 {
    /// The slot count the bypass grants. Upstream's literal `10`, not a config key.
    const GM_PRIMARY_PROFESSIONS: u32 = 10;
    if u32::from(gm_level) < config.gm.trade_skill_gmignore_max_primary_skills_count {
        config.server.max_primary_trade_skill
    } else {
        GM_PRIMARY_PROFESSIONS
    }
}

/// Primary-profession slots left, out of `max_primaries` (see [`max_primary_professions`]).
/// upstream: `Player::GetFreePrimaryProfessionPoints` (`PLAYER_CHARACTER_POINTS2`).
#[must_use]
pub fn free_profession_points(player: &Player, dbc: &Dbc, max_primaries: u32) -> u32 {
    let primaries = player
        .skills
        .iter()
        .filter(|rank| dbc.is_primary_profession(rank.skill))
        .count();
    max_primaries.saturating_sub(u32::try_from(primaries).unwrap_or(u32::MAX))
}

/// A private partial update of the remaining primary-profession slots.
///
/// upstream: `Player::SetFreePrimaryProfessions` (`PLAYER_CHARACTER_POINTS2`).
#[must_use]
pub fn profession_points_update(owner: ObjectGuid, points: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(owner.raw(), &[(uf::FIELD_PLAYER_CHARACTER_POINTS2, points)])
}

/// The loaded ammo's contribution to the ranged damage range, as a `(min, max)` pair of per-second
/// values: the ammo stack's own damage when it is a projectile the equipped ranged weapon can fire,
/// and `(0, 0)` otherwise (no ammo loaded, no ranged weapon, arrows in a gun). Each side is
/// multiplied by the weapon's swing time by the caller, as upstream does.
///
/// upstream: `Player::_ApplyAmmoBonuses` (+ `Player::CheckAmmoCompatibility`)
#[must_use]
pub fn ammo_damage_bonus(player: &Player) -> (f32, f32) {
    if player.ammo_id == 0 {
        return (0.0, 0.0);
    }
    let Some(weapon) = player.ranged_weapon() else {
        return (0.0, 0.0);
    };
    let Some(ammo) = player
        .items
        .iter()
        .find(|item| item.entry == player.ammo_id)
    else {
        return (0.0, 0.0);
    };
    if crate::world::combat_math::ammo_compatible(
        weapon.item_subclass,
        ammo.item_class,
        ammo.item_subclass,
    ) {
        (ammo.min_damage, ammo.max_damage)
    } else {
        (0.0, 0.0)
    }
}

/// A partial update telling the client which ammo stack is loaded (`PLAYER_AMMO_ID` — what fills the
/// paperdoll's ammo slot) and the ranged damage range that stack produces. Without it a selection
/// made in-world is invisible until the next login, because the ammo id only ever rode the create
/// block.
///
/// upstream: `Player::SetAmmo` / `Player::RemoveAmmo` (`SetUInt32Value(PLAYER_AMMO_ID, …)` +
/// `_ApplyAmmoBonuses` → `UpdateDamagePhysical(RANGED_ATTACK)`)
///
#[must_use]
pub fn ammo_update(owner: ObjectGuid, player: &Player) -> (wire::ServerOpcode, Vec<u8>) {
    let mut fields = vec![(uf::FIELD_PLAYER_AMMO_ID, player.ammo_id)];
    // Only the ranged half of the paperdoll moves: upstream's `UpdateDamagePhysical(RANGED_ATTACK)`
    // touches nothing else. An empty ranged slot has no damage range to restate.
    if let Some(ranged) = player.ranged_weapon().filter(|item| item.max_damage > 0.0) {
        let ranged_ap = player_ranged_attack_power(player);
        let speed = to_f32(ranged.delay_ms) / 1000.0;
        let ranged_bonus = ranged_ap / 14.0 * speed;
        let (ammo_min, ammo_max) = ammo_damage_bonus(player);
        fields.push((
            uf::FIELD_UNIT_MINRANGEDDAMAGE,
            (ranged.min_damage + ranged_bonus + ammo_min * speed).to_bits(),
        ));
        fields.push((
            uf::FIELD_UNIT_MAXRANGEDDAMAGE,
            (ranged.max_damage + ranged_bonus + ammo_max * speed).to_bits(),
        ));
    }
    values_update(owner.raw(), &fields)
}

/// A public partial update recomputing the displayed melee damage range and swing time after a
/// weapon change.
///
/// upstream: `Player::UpdateAttackPowerAndDamage` / `SetAttackTime` on equip.
#[must_use]
pub fn weapon_stats_update(owner: ObjectGuid, player: &Player) -> (wire::ServerOpcode, Vec<u8>) {
    let attack_power = player_melee_attack_power(player);
    // A cat / bear / dire bear shows the form's swing time and feral damage range, not the held
    // weapon's. upstream: `Player::InitDataForForm` `SetAttackTime` + `CalculateMinMaxDamage`.
    let (weapon_min, weapon_max, delay_ms) =
        if let Some(form_ms) = crate::entities::form_attack_time_ms(player.shapeshift_form) {
            let (min, max) =
                crate::entities::feral_weapon_damage(player.level, to_f32(form_ms) / 1000.0);
            (min, max, form_ms)
        } else {
            player
                .main_hand()
                .map_or((1.0, 2.0, BASE_ATTACK_TIME_MS), |weapon| {
                    (weapon.min_damage, weapon.max_damage, weapon.delay_ms)
                })
        };
    let ap_bonus = attack_power / 14.0 * (to_f32(delay_ms) / 1000.0);
    let mut fields = vec![
        (
            uf::FIELD_UNIT_BASEATTACKTIME,
            attack_time_field(delay_ms).cast_unsigned(),
        ),
        (uf::FIELD_UNIT_MINDAMAGE, (weapon_min + ap_bonus).to_bits()),
        (uf::FIELD_UNIT_MAXDAMAGE, (weapon_max + ap_bonus).to_bits()),
    ];
    // The ranged paperdoll mirrors the main hand: a held bow/gun/crossbow drives its attack power,
    // swing time, and damage range; an empty ranged slot resets the fields. Equipping a ranged
    // weapon in-world reaches here through the equip handler's ranged-slot check — without this the
    // ranged fields keep their create-block (login) values. upstream:
    // Player::UpdateAttackPowerAndDamage(ranged) + CalculateMinMaxDamage(RANGED_ATTACK).
    let (ranged_ap, ranged_delay, ranged_min, ranged_max) =
        match player.ranged_weapon().filter(|item| item.max_damage > 0.0) {
            Some(ranged) => {
                let ranged_ap = player_ranged_attack_power(player);
                let speed = to_f32(ranged.delay_ms) / 1000.0;
                let ranged_bonus = ranged_ap / 14.0 * speed;
                // The loaded ammo rides the ranged range too — swapping the bow re-checks whether
                // the arrows still fit it.
                // upstream: `CalculateMinMaxDamage`'s `GetAmmoDPS() * att_speed`.
                let (ammo_min, ammo_max) = ammo_damage_bonus(player);
                (
                    float_to_int(ranged_ap),
                    ranged.delay_ms,
                    ranged.min_damage + ranged_bonus + ammo_min * speed,
                    ranged.max_damage + ranged_bonus + ammo_max * speed,
                )
            }
            None => (0, BASE_ATTACK_TIME_MS, 0.0, 0.0),
        };
    fields.extend([
        (
            uf::FIELD_UNIT_RANGED_ATTACK_POWER,
            ranged_ap.cast_unsigned(),
        ),
        (
            uf::FIELD_UNIT_RANGEDATTACKTIME,
            attack_time_field(ranged_delay).cast_unsigned(),
        ),
        (uf::FIELD_UNIT_MINRANGEDDAMAGE, ranged_min.to_bits()),
        (uf::FIELD_UNIT_MAXRANGEDDAMAGE, ranged_max.to_bits()),
    ]);
    values_update(owner.raw(), &fields)
}

/// A partial update emptying a built-in inventory slot (the last of a consumable was used).
///
/// # Errors
/// Returns [`BuildError`] if the slot index is not a built-in slot.
pub fn inv_slot_clear(
    owner: ObjectGuid,
    slot: u8,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    Ok(values_update(owner.raw(), &inv_slot_fields(slot, 0)?))
}

/// The `SMSG_ITEM_PUSH_RESULT` announcing an item landing in a bag.
///
/// `item_slot` is the wire's slot-or-stack marker: the slot index for a fresh item,
/// [`wire::server::loot::ITEM_PUSH_MERGED_INTO_STACK`] when the loot merged onto an existing stack.
/// `show_in_chat` chooses whether the client prints the "You receive…" chat line (a loot pickup
/// shows it; a quest reward stays silent because the quest system announces the reward itself).
/// upstream: `Player::SendNewItem`'s `showInChat`.
///
/// The suffix factor and random property id go out as zeroes. The reference sends the item's own
/// (`GetItemSuffixFactor()` / `GetItemRandomPropertyId()`); this port does not carry either on a
/// bagged item yet, so the fields are the reference's width with a placeholder value.
#[must_use]
pub fn item_push(
    owner: ObjectGuid,
    bag_slot: u8,
    item_slot: u32,
    item: u32,
    item_count: u32,
    show_in_chat: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::loot::item_push_result(
        owner.raw(),
        // `received`: 0 looted, 1 from an NPC. Every path through here is a pickup.
        false,
        // `created`: 0 received, 1 created — see `item_push_created`.
        false,
        show_in_chat,
        bag_slot,
        item_slot,
        item,
        0,
        0,
        item_count,
    )
}

/// As [`item_push`], but flagged `created` so the client prints the "You create item: [X]." line
/// instead of "You receive…". The one caller is `.additem` giving to another player: upstream sends
/// the issuing GM a confirmation with `created=true` (`pl->SendNewItem(item, count, false, true)`)
/// even though the item landed in the target's bags. upstream: `Player::SendNewItem`.
#[must_use]
pub fn item_push_created(
    owner: ObjectGuid,
    bag_slot: u8,
    item_slot: u32,
    item: u32,
    item_count: u32,
    show_in_chat: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::loot::item_push_result(
        owner.raw(),
        false,
        true,
        show_in_chat,
        bag_slot,
        item_slot,
        item,
        0,
        0,
        item_count,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::TempEnchant;
    use shared::HighGuid;

    /// A hunter with a bow and a stack of arrows, arrows loaded — the fixture behind the ammo tests.
    #[cfg(test)]
    fn hunter_with_loaded_arrows() -> Player {
        let mut player = Player::test_dummy();
        player.class = 3;
        // A Worn Shortbow in the ranged slot: subclass 2 (bow), 1.4 s of swing.
        let mut bow = OwnedItem::test_dummy(1);
        bow.entry = 2504;
        bow.slot = 17;
        bow.item_class = 2;
        bow.item_subclass = 2;
        bow.min_damage = 3.0;
        bow.max_damage = 5.0;
        bow.delay_ms = 2000;
        bow.inventory_type = 15;
        // A stack of Rough Arrow in the backpack: class 6 (projectile), subclass 2 (arrow).
        let mut arrows = OwnedItem::test_dummy(2);
        arrows.entry = 2512;
        arrows.slot = 23;
        arrows.count = 200;
        arrows.item_class = 6;
        arrows.item_subclass = 2;
        arrows.min_damage = 1.5;
        arrows.max_damage = 1.5;
        arrows.inventory_type = 24;
        player.items = vec![bow, arrows];
        player.ammo_id = 2512;
        player
    }

    /// Selecting ammo in-world must tell the client, or the paperdoll ammo slot stays visibly empty
    /// until the next login: `PLAYER_AMMO_ID` is the only thing that draws the stack there, and it
    /// used to ride the login create block alone. That is what a fresh hunter reported as "it says
    /// ammo needs to be in the paperdoll ammo slot" after dragging arrows into it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetAmmo` (`SetUInt32Value(PLAYER_AMMO_ID, item)`)
    #[test]
    fn the_ammo_update_carries_the_selected_stack() {
        // Arrange
        let player = hunter_with_loaded_arrows();

        // Act
        let (opcode, body) = ammo_update(player.guid, &player);

        // Assert
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
        assert_eq!(
            values_body_field(&body, uf::FIELD_PLAYER_AMMO_ID),
            Some(2512),
            "PLAYER_AMMO_ID must carry the newly selected ammo entry"
        );
    }

    /// The loaded ammo's own damage rides the ranged paperdoll range, scaled by the weapon's swing
    /// time — a 1.5-damage arrow in a 2.0 s bow is worth 3.0 at each end. Incompatible ammo (bullets
    /// in a bow) contributes nothing.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_ApplyAmmoBonuses` +
    /// classic/src/game/Entities/StatSystem.cpp `Player::CalculateMinMaxDamage`
    /// (`weapon_mindamage += ammoDps.first * att_speed`)
    #[test]
    fn ammo_damage_rides_the_ranged_range_only_when_it_fits_the_weapon() {
        // Arrange
        let mut player = hunter_with_loaded_arrows();

        // Act
        let with_arrows = ammo_damage_bonus(&player);
        // A bullet (subclass 3) cannot be fired from a bow.
        player
            .items
            .iter_mut()
            .find(|item| item.entry == 2512)
            .expect("the fixture holds arrows")
            .item_subclass = 3;
        let with_bullets = ammo_damage_bonus(&player);

        // Assert
        assert_eq!(with_arrows, (1.5, 1.5), "arrows feed a bow");
        assert_eq!(with_bullets, (0.0, 0.0), "bullets do not feed a bow");
    }

    /// A worn item's public gear words mirror the item, both inspected enchant slots included:
    /// slot 0 is the permanent enchant, slot 1 the temporary one, and the rolled random property
    /// rides `PLAYER_VISIBLE_ITEM_x_PROPERTIES`. The reference writes all of them from `pItem` on
    /// every equip and every enchant change; only a genuinely empty slot zeroes them.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot`
    #[test]
    fn visible_item_fields_mirror_the_worn_item() {
        // Arrange: a permanently enchanted, randomly suffixed, crafted weapon carrying a live
        // sharpening stone.
        let mut item = OwnedItem::test_dummy(11);
        item.entry = 2488;
        item.slot = 15;
        item.perm_enchant = 1900;
        item.random_prop = 863;
        item.creator = ObjectGuid::from_high_counter(HighGuid::Player, 42);
        item.temp_enchant = Some(TempEnchant {
            id: 2504,
            expires_at: 0,
            modifier: 0,
        });

        // Act
        let visible = visible_item_fields(Some(&item));

        // Assert
        let [perm, temp] = visible.enchants;
        assert_eq!(visible.item, 2488, "the item entry");
        assert_eq!(perm, 1900, "PERM_ENCHANTMENT_SLOT");
        assert_eq!(temp, 2504, "TEMP_ENCHANTMENT_SLOT");
        assert_eq!(visible.random_property_id, 863, "the random property id");
        assert_eq!(visible.creator, item.creator.raw(), "ITEM_FIELD_CREATOR");
        // `GetItemSuffixFactor` reads ITEM_FIELD_PROPERTY_SEED, which this port never sets.
        assert_eq!(visible.item_suffix_factor, 0, "the suffix factor");
    }

    /// An item created MID-SESSION must carry its temporary enchant, exactly as the login path's
    /// create does — `Item::Create` writes every set enchant slot, and the client reads the
    /// sharpening stone / poison / shaman weapon buff out of `ITEM_FIELD_ENCHANTMENT`'s
    /// `TEMP_ENCHANTMENT_SLOT` (fields 25 = id, 26 = remaining ms, 27 = charges).
    ///
    /// This is the regression the typed create route could not fix: `UpdateItem`'s builder has one
    /// enchant setter (the permanent slot) and no raw-index escape, so an item that arrived while
    /// the player was in the world — looted, bought, taken from mail, restored from buyback — was
    /// sent without its temp enchant, and the tooltip line and weapon glow only appeared after a
    /// relog rebuilt the item through `create_player`. Both paths now go through `item_block`.
    ///
    /// Mutation-checked: point `new_item_update` back at a create that skips `item_raw_fields`, or
    /// drop the `TEMP_ENCHANT_*` push from `item_raw_fields`, and this fails.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::Create` (`SetEnchantment`) /
    /// classic/src/game/Entities/Item.h `TEMP_ENCHANTMENT_SLOT`
    #[test]
    fn a_mid_session_item_create_carries_the_temp_enchant() {
        /// `ITEM_FIELD_ENCHANTMENT` + `TEMP_ENCHANTMENT_SLOT`(1) * 3: id, duration, charges.
        const TEMP_ENCHANT_ID: u16 = 25;
        const TEMP_ENCHANT_DURATION: u16 = 26;
        const TEMP_ENCHANT_CHARGES: u16 = 27;

        // Arrange: a mainhand weapon carrying a 10-minute sharpening stone, landing in a built-in
        // inventory slot. An empty DBC is enough — the item rolls no random property, so the
        // `PROP_ENCHANTMENT_SLOT_*` lookup has nothing to resolve.
        let dbc = dbc::Dbc::empty();
        let owner = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut item = OwnedItem::test_dummy(11);
        item.entry = 2488;
        item.slot = 23;
        let expires_at = jiff::Timestamp::now().as_second() + 600;
        item.temp_enchant = Some(TempEnchant {
            id: 2504,
            expires_at,
            modifier: 0,
        });

        // Act
        let (opcode, body) =
            new_item_update(owner, &item, &dbc).expect("the new-item create builds");
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);

        // Assert: two blocks — the item create, then the owner's inventory-slot values block.
        let (blocks, values) = create_body_values(&body, item.guid);
        assert_eq!(blocks, 2, "the item create plus the owner's slot rewrite");
        let fields = values_block_fields(&values);
        let word = |index: u16| {
            fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };
        assert_eq!(
            word(TEMP_ENCHANT_ID),
            Some(2504),
            "TEMP_ENCHANTMENT_SLOT id"
        );
        let remaining = word(TEMP_ENCHANT_DURATION).expect("the temp slot's duration word");
        assert!(
            (595_000..=600_000).contains(&remaining),
            "the client counts the temp enchant down from the remaining ms: {remaining}"
        );
        assert_eq!(
            word(TEMP_ENCHANT_CHARGES),
            Some(0),
            "TEMP_ENCHANTMENT_SLOT charges"
        );
    }

    /// The bag-stored and buyback create paths carry the temp enchant too — they build the same
    /// block, so a create that regains a typed route on any one of them is caught here.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::Create` (`SetEnchantment`)
    #[test]
    fn the_bag_and_unplaced_creates_carry_the_temp_enchant() {
        /// `ITEM_FIELD_ENCHANTMENT` + `TEMP_ENCHANTMENT_SLOT`(1).
        const TEMP_ENCHANT_ID: u16 = 25;

        // Arrange
        let dbc = dbc::Dbc::empty();
        let owner = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let bag = ObjectGuid::from_high_counter(HighGuid::Item, 99);
        let mut item = OwnedItem::test_dummy(11);
        item.entry = 2488;
        item.temp_enchant = Some(TempEnchant {
            id: 2504,
            expires_at: jiff::Timestamp::now().as_second() + 600,
            modifier: 0,
        });

        // Act
        let in_bag = new_bag_item_update(owner, bag, &item, &dbc)
            .expect("the bag create builds")
            .1;
        let unplaced = unplaced_item_update(owner, &item, &dbc)
            .expect("the buyback create builds")
            .1;

        // Assert
        for (name, body) in [("bag", in_bag), ("unplaced", unplaced)] {
            let (blocks, values) = create_body_values(&body, item.guid);
            assert_eq!(blocks, 1, "{name}: one create block, no slot rewrite");
            let fields = values_block_fields(&values);
            assert!(
                fields.contains(&(TEMP_ENCHANT_ID, 2504)),
                "{name}: the create must carry TEMP_ENCHANTMENT_SLOT's id"
            );
        }
    }

    /// The `pItem == nullptr` arm: an empty equipment slot zeroes every word.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot`
    #[test]
    fn visible_item_fields_zero_an_empty_slot() {
        let visible = visible_item_fields(None);
        assert_eq!(visible, VisibleGear::default(), "every word is cleared");
    }

    /// The value a single-object values-update body assigns descriptor field `index`.
    fn values_body_field(body: &[u8], index: u16) -> Option<u32> {
        // `[count u32][has_transport u8][update_type u8][packed guid][values block]`
        let packed_mask = u32::from(*body.get(6)?);
        let at = 6 + 1 + packed_mask.count_ones() as usize;
        values_block_fields(body.get(at..)?)
            .into_iter()
            .find(|&(field, _)| field == index)
            .map(|(_, value)| value)
    }

    /// Splits a raw `SMSG_UPDATE_OBJECT` body into `(block count, the bytes of the first block's
    /// values block)`. The first block of every item-create body is the item's
    /// `UPDATETYPE_CREATE_OBJECT`: update type, packed guid, type id, the `ALL`-only movement block
    /// (flag byte + the 4-byte constant), then the values. Trailing blocks are left in the slice;
    /// [`values_block_fields`] stops at the last set mask bit, so they are simply ignored.
    fn create_body_values(body: &[u8], guid: ObjectGuid) -> (u32, Vec<u8>) {
        let (count, rest) = body.split_at(4);
        let count = u32::from_le_bytes(count.try_into().expect("the 4-byte block count"));
        let (&has_transport, rest) = rest.split_first().expect("the has-transport byte");
        assert_eq!(has_transport, 0, "an item batch involves no transport");
        let (&update_type, rest) = rest.split_first().expect("the update-type byte");
        assert_eq!(update_type, 2, "UPDATETYPE_CREATE_OBJECT");
        let packed = 1 + guid.raw().to_le_bytes().iter().filter(|&&b| b != 0).count();
        // packed guid, TYPEID byte, then UPDATEFLAG_ALL's flag byte + its 4-byte constant.
        let values = rest
            .get(packed + 1 + 1 + 4..)
            .expect("the values block follows");
        (count, values.to_vec())
    }

    /// Decodes a values block (a `values_block_bytes` body: block-count byte, mask words, then one
    /// word per set mask bit) into its `(field index, word)` pairs.
    fn values_block_fields(block: &[u8]) -> Vec<(u16, u32)> {
        let (&count, rest) = block.split_first().expect("the block-count byte");
        let (mask, values) = rest.split_at(usize::from(count) * 4);
        let mut values = values.as_chunks::<4>().0.iter();
        let mut fields = Vec::new();
        for (word_index, mask_word) in mask.as_chunks::<4>().0.iter().enumerate() {
            let mask_word = u32::from_le_bytes(*mask_word);
            let base = u16::try_from(word_index).expect("a mask word index fits a u16") * 32;
            for bit in 0..32_u16 {
                if mask_word & (1_u32 << bit) == 0 {
                    continue;
                }
                let value = values.next().expect("one value word per set mask bit");
                fields.push((base + bit, u32::from_le_bytes(*value)));
            }
        }
        fields
    }

    /// Pins the `PLAYER_VISIBLE_ITEM_x` wire layout against `UpdateFields.h`: `UNIT_END` is
    /// `0xb6 + OBJECT_END(6)` = 188, so `PLAYER_VISIBLE_ITEM_1_CREATOR` = `0x46 + 188` = 258 and
    /// `MAX_VISIBLE_ITEM_OFFSET` is 12. Within a slot: creator is two words, `..._1_0` (the entry)
    /// is at +2, the two inspected enchant slots at +3/+4 (`VisibleBase + 1 + i`),
    /// `..._1_PROPERTIES` at +10 and `..._1_PAD` — where `SetVisibleItemSlot` writes the suffix
    /// factor — at +11.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot`
    #[test]
    fn visible_item_partial_matches_the_reference_field_layout() {
        /// `PLAYER_VISIBLE_ITEM_1_CREATOR`.
        const BASE: u16 = 258;
        /// `MAX_VISIBLE_ITEM_OFFSET`.
        const STRIDE: u16 = 12;

        // Arrange: the main hand (slot 15), so a non-zero slot index pins the stride too — worn by
        // a permanently enchanted, randomly suffixed, crafted weapon carrying a sharpening stone.
        let owner = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let slot = 15_u8;
        let creator = ObjectGuid::from_high_counter(HighGuid::Player, 42);
        let mut item = OwnedItem::test_dummy(11);
        item.entry = 2488;
        item.slot = slot;
        item.perm_enchant = 1900;
        item.random_prop = 863;
        item.creator = creator;
        item.temp_enchant = Some(TempEnchant {
            id: 2504,
            expires_at: 0,
            modifier: 0,
        });

        // Act
        let (opcode, body) = visible_item_update(owner, slot, visible_item_fields(Some(&item)))
            .expect("the visible-item partial builds");
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
        let word = |index: u16| values_body_field(&body, index);

        // Assert: the seven words land on the reference's indices for slot 15.
        let base = BASE + u16::from(slot) * STRIDE;
        assert_eq!(base, 438, "PLAYER_VISIBLE_ITEM_16_CREATOR");
        let (creator_low, creator_high) = (
            u32::try_from(creator.raw() & u64::from(u32::MAX)).expect("the guid's low word"),
            u32::try_from(creator.raw() >> 32).expect("the guid's high word"),
        );
        assert_eq!(word(base), Some(creator_low), "the creator's low word");
        assert_eq!(
            word(base + 1),
            Some(creator_high),
            "the creator's high word"
        );
        assert_eq!(word(base + 2), Some(2488), "the item entry");
        assert_eq!(word(base + 3), Some(1900), "PERM_ENCHANTMENT_SLOT");
        assert_eq!(word(base + 4), Some(2504), "TEMP_ENCHANTMENT_SLOT");
        assert_eq!(word(base + 10), Some(863), "the random property id");
        assert_eq!(word(base + 11), Some(0), "the suffix factor (PAD)");
    }
}
