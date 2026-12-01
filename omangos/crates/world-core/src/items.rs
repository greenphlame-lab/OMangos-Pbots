//! Item use: which spell an item casts and what using it costs.
//!
//! upstream: classic/src/game/Spells/SpellHandler.cpp (`HandleUseItemOpcode`) and Player.cpp
//! (`CastItemUseSpell`, `AddCooldown`'s item-override rules).
//!
//! `item_template` carries up to five `(spell, trigger)` pairs; the on-use ones are cast through
//! the regular spell pipeline with the item attached. The item's own cooldown columns override the
//! spell's recovery values when they are non-negative, and a negative charge count marks the item
//! as expendable (one consumed per use).

use std::collections::HashMap;

use db::PgPool;

/// `ITEM_SPELLTRIGGER_ON_USE`. upstream: ItemPrototype.h.
const TRIGGER_ON_USE: i16 = 0;
/// `ITEM_SPELLTRIGGER_ON_EQUIP`: a passive cast on the wearer while the item is worn.
const TRIGGER_ON_EQUIP: i16 = 1;
/// `ITEM_SPELLTRIGGER_CHANCE_ON_HIT`: a weapon proc rolled on each landed swing — Thunderfury's
/// chain lightning and the other 231 proc weapons in 1.12. upstream: ItemPrototype.h.
const TRIGGER_CHANCE_ON_HIT: i16 = 2;
/// `ITEM_SPELLTRIGGER_ON_NO_DELAY_USE` (also cast on use; vanilla scrolls).
const TRIGGER_ON_NO_DELAY_USE: i16 = 5;

/// One usable spell slot on an item.
#[derive(Debug, Clone, Copy)]
pub struct ItemUseSpell {
    /// The slot index the client references in `CMSG_USE_ITEM`.
    pub index: u8,
    /// The spell to cast.
    pub spell: u32,
    /// Negative marks the item expendable (consume one per use). upstream: `Spell::TakeCastItem`.
    pub charges: i32,
    /// Overrides the spell's recovery time when non-negative. upstream: `Player::AddCooldown`.
    pub cooldown_ms: i32,
    /// Overrides the spell's category when non-zero.
    pub category: u32,
    /// Overrides the spell's category recovery time when non-negative.
    pub category_cooldown_ms: i32,
    /// `ITEM_SPELLTRIGGER_ON_NO_DELAY_USE` rather than `ITEM_SPELLTRIGGER_ON_USE`. Both cast on
    /// use; only a plain on-use slot takes the 30 s equip cooldown.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ApplyEquipCooldown`
    /// ("`ITEM_SPELLTRIGGER_ON_NO_DELAY_USE` not have cooldown").
    pub no_delay: bool,
}

/// One chance-on-hit weapon proc (`ITEM_SPELLTRIGGER_CHANCE_ON_HIT`).
#[derive(Debug, Clone, Copy)]
pub struct ItemCombatSpell {
    /// The spell the swing rolls to cast on the victim.
    pub spell: u32,
    /// Procs-per-minute rate. When non-zero the chance is derived from it and the weapon's speed
    /// rather than from the spell's own `procChance`. upstream: `spellData.SpellPPMRate`.
    pub ppm_rate: f32,
    /// The item slot's `spellcategory`, which replaces the spell's own category when non-zero —
    /// both when the proc asks whether the spell is ready and when its cooldown is recorded.
    /// upstream: `WorldObject::IsSpellReady(spellEntry, itemProto)`, `Player::AddCooldown`
    /// (`if (Spell.SpellCategory)`)
    pub category: u32,
    /// The item slot's `spellcooldown`: the proc's recovery when non-negative, in place of the
    /// spell's own. upstream: `Player::AddCooldown` (`if (Spell.SpellCooldown >= 0)`)
    pub cooldown_ms: i32,
    /// The item slot's `spellcategorycooldown`: the proc's category recovery when non-negative.
    /// upstream: `Player::AddCooldown` (`if (Spell.SpellCategoryCooldown >= 0)`)
    pub category_cooldown_ms: i32,
}

/// One of an item's five spell slots as `Player::AddCooldown` reads it: the spell it names and the
/// cooldown overrides it carries, whatever its trigger.
/// upstream: classic/src/game/Entities/Player.cpp `Player::AddCooldown` (`pickCooldowns`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemSlotCooldowns {
    /// The slot's `spellid_N`.
    pub spell: u32,
    /// `spellcooldown_N`: the spell's recovery when non-negative.
    pub cooldown_ms: i32,
    /// `spellcategory_N`: the spell's category when non-zero.
    pub category: u32,
    /// `spellcategorycooldown_N`: the category's recovery when non-negative.
    pub category_cooldown_ms: i32,
}

/// An item's on-use spells.
#[derive(Debug, Clone, Default)]
pub struct ItemUse {
    /// The usable spell slots, in template order.
    pub spells: Vec<ItemUseSpell>,
    /// Spells cast on the wearer while the item is equipped (`ITEM_SPELLTRIGGER_ON_EQUIP`).
    pub equip_spells: Vec<u32>,
    /// Weapon procs rolled per landed swing (`ITEM_SPELLTRIGGER_CHANCE_ON_HIT`).
    pub combat_spells: Vec<ItemCombatSpell>,
}

/// One `item_required_target` row: the item's on-use spell may only fire on a creature of
/// `target_entry` that is alive (`kind` 1) or dead (`kind` 2). upstream: `ItemRequiredTarget`.
#[derive(Debug, Clone, Copy)]
pub struct RequiredTarget {
    /// The `creature_template` entry the target must be.
    pub target_entry: u32,
    /// `ITEM_TARGET_TYPE_CREATURE` (1, must be alive) or `ITEM_TARGET_TYPE_DEAD` (2, must be dead).
    pub kind: u8,
}

/// Every item's on-use spells, loaded once from `item_template` and shared across map tasks.
#[derive(Debug, Default)]
pub struct ItemUseStore {
    uses: HashMap<u32, ItemUse>,
    /// Per-item required-target rows (`item_required_target`): a use whose target fits none is
    /// refused. upstream: `Item::IsTargetValidForItemUse`.
    required_targets: HashMap<u32, Vec<RequiredTarget>>,
    /// Every spell each item's five slots name, in slot order and whatever their trigger (on use,
    /// on equip, chance on hit, soulstone, learn), with the slot's cooldown overrides: what
    /// `ItemPrototype::Spells` holds, which `Player::AddCooldown` searches to decide whether a
    /// cast's cooldown record carries the item and which overrides it recovers by.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::AddCooldown` (`pickCooldowns`)
    slot_spells: HashMap<u32, Vec<ItemSlotCooldowns>>,
}

impl ItemUseStore {
    /// Loads the on-use spell slots of every item that has any.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    // The length is the flat per-slot column mapping (5 spell slots × 6 columns), not branching.
    #[expect(clippy::too_many_lines)]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT entry, \
                    spellid_1, spelltrigger_1, spellcharges_1, spellcooldown_1, \
                    spellcategory_1, spellcategorycooldown_1, spellppmrate_1, \
                    spellid_2, spelltrigger_2, spellcharges_2, spellcooldown_2, \
                    spellcategory_2, spellcategorycooldown_2, spellppmrate_2, \
                    spellid_3, spelltrigger_3, spellcharges_3, spellcooldown_3, \
                    spellcategory_3, spellcategorycooldown_3, spellppmrate_3, \
                    spellid_4, spelltrigger_4, spellcharges_4, spellcooldown_4, \
                    spellcategory_4, spellcategorycooldown_4, spellppmrate_4, \
                    spellid_5, spelltrigger_5, spellcharges_5, spellcooldown_5, \
                    spellcategory_5, spellcategorycooldown_5, spellppmrate_5 \
             FROM vanilla.item_template \
             WHERE spellid_1 <> 0 OR spellid_2 <> 0 OR spellid_3 <> 0 \
                OR spellid_4 <> 0 OR spellid_5 <> 0",
        )
        .fetch_all(pool)
        .await?;
        let mut uses: HashMap<u32, ItemUse> = HashMap::new();
        let mut slot_spells: HashMap<u32, Vec<ItemSlotCooldowns>> = HashMap::new();
        for row in rows {
            let slots = [
                (
                    row.spellid_1,
                    row.spelltrigger_1,
                    row.spellcharges_1,
                    row.spellcooldown_1,
                    row.spellcategory_1,
                    row.spellcategorycooldown_1,
                ),
                (
                    row.spellid_2,
                    row.spelltrigger_2,
                    row.spellcharges_2,
                    row.spellcooldown_2,
                    row.spellcategory_2,
                    row.spellcategorycooldown_2,
                ),
                (
                    row.spellid_3,
                    row.spelltrigger_3,
                    row.spellcharges_3,
                    row.spellcooldown_3,
                    row.spellcategory_3,
                    row.spellcategorycooldown_3,
                ),
                (
                    row.spellid_4,
                    row.spelltrigger_4,
                    row.spellcharges_4,
                    row.spellcooldown_4,
                    row.spellcategory_4,
                    row.spellcategorycooldown_4,
                ),
                (
                    row.spellid_5,
                    row.spelltrigger_5,
                    row.spellcharges_5,
                    row.spellcooldown_5,
                    row.spellcategory_5,
                    row.spellcategorycooldown_5,
                ),
            ];
            slot_spells.insert(
                row.entry.unsigned_abs(),
                slots
                    .iter()
                    .filter(|&&(spell, ..)| spell > 0)
                    .map(|&(spell, _, _, cooldown, category, category_cooldown)| {
                        ItemSlotCooldowns {
                            spell: spell.unsigned_abs(),
                            cooldown_ms: cooldown,
                            category: category.max(0).unsigned_abs(),
                            category_cooldown_ms: category_cooldown,
                        }
                    })
                    .collect(),
            );
            let spells: Vec<ItemUseSpell> = slots
                .into_iter()
                .enumerate()
                .filter(|&(_, (spell, trigger, ..))| {
                    spell > 0 && matches!(trigger, TRIGGER_ON_USE | TRIGGER_ON_NO_DELAY_USE)
                })
                .map(
                    |(index, (spell, trigger, charges, cooldown, category, category_cooldown))| {
                        ItemUseSpell {
                            index: u8::try_from(index).unwrap_or(0),
                            spell: spell.unsigned_abs(),
                            charges: i32::from(charges),
                            cooldown_ms: cooldown,
                            category: category.max(0).unsigned_abs(),
                            category_cooldown_ms: category_cooldown,
                            no_delay: trigger == TRIGGER_ON_NO_DELAY_USE,
                        }
                    },
                )
                .collect();
            let combat_spells: Vec<ItemCombatSpell> = [
                (row.spellid_1, row.spelltrigger_1, row.spellppmrate_1),
                (row.spellid_2, row.spelltrigger_2, row.spellppmrate_2),
                (row.spellid_3, row.spelltrigger_3, row.spellppmrate_3),
                (row.spellid_4, row.spelltrigger_4, row.spellppmrate_4),
                (row.spellid_5, row.spelltrigger_5, row.spellppmrate_5),
            ]
            .into_iter()
            .filter(|&(spell, trigger, _)| spell > 0 && trigger == TRIGGER_CHANCE_ON_HIT)
            .map(|(spell, _, ppm_rate)| {
                // The FIRST slot naming the spell supplies the category and the recoveries,
                // whatever its trigger: upstream's `IsSpellReady` / `AddCooldown` both stop at
                // the first `Spell.SpellId == spellEntry.Id`.
                let (cooldown_ms, category, category_cooldown_ms) =
                    slots.iter().find(|&&(id, ..)| id == spell).map_or(
                        (-1, 0, -1),
                        |&(.., cooldown, category, category_cooldown)| {
                            (cooldown, category.max(0).unsigned_abs(), category_cooldown)
                        },
                    );
                ItemCombatSpell {
                    spell: spell.unsigned_abs(),
                    ppm_rate,
                    category,
                    cooldown_ms,
                    category_cooldown_ms,
                }
            })
            .collect();
            let equip_spells: Vec<u32> = slots
                .iter()
                .filter(|&&(spell, trigger, ..)| spell > 0 && trigger == TRIGGER_ON_EQUIP)
                .map(|&(spell, ..)| spell.unsigned_abs())
                .collect();
            if !spells.is_empty() || !equip_spells.is_empty() || !combat_spells.is_empty() {
                uses.insert(
                    row.entry.unsigned_abs(),
                    ItemUse {
                        spells,
                        equip_spells,
                        combat_spells,
                    },
                );
            }
        }
        Ok(Self {
            uses,
            required_targets: load_required_targets(pool).await?,
            slot_spells,
        })
    }

    /// An empty store (when loading failed; items are then not usable rather than fatal).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// A store built from in-memory rows, for tests that need an on-use item (and its
    /// `item_required_target` rows) without a database.
    #[cfg(test)]
    pub(crate) fn from_rows(
        uses: impl IntoIterator<Item = (u32, ItemUse)>,
        required_targets: impl IntoIterator<Item = (u32, Vec<RequiredTarget>)>,
    ) -> Self {
        let uses: HashMap<u32, ItemUse> = uses.into_iter().collect();
        let slot_spells = uses
            .iter()
            .map(|(&entry, item)| {
                let mut on_use = item.spells.clone();
                on_use.sort_by_key(|slot| slot.index);
                let spells = on_use
                    .iter()
                    .map(|slot| ItemSlotCooldowns {
                        spell: slot.spell,
                        cooldown_ms: slot.cooldown_ms,
                        category: slot.category,
                        category_cooldown_ms: slot.category_cooldown_ms,
                    })
                    .chain(item.equip_spells.iter().map(|&spell| ItemSlotCooldowns {
                        spell,
                        cooldown_ms: -1,
                        category: 0,
                        category_cooldown_ms: -1,
                    }))
                    .chain(item.combat_spells.iter().map(|proc| ItemSlotCooldowns {
                        spell: proc.spell,
                        cooldown_ms: proc.cooldown_ms,
                        category: proc.category,
                        category_cooldown_ms: proc.category_cooldown_ms,
                    }))
                    .collect();
                (entry, spells)
            })
            .collect();
        Self {
            uses,
            required_targets: required_targets.into_iter().collect(),
            slot_spells,
        }
    }

    /// The on-use spells of an item entry.
    #[must_use]
    pub fn get(&self, entry: u32) -> Option<&ItemUse> {
        self.uses.get(&entry)
    }

    /// Whether one of item `entry`'s five spell slots names `spell`, whatever its trigger — the
    /// test `Player::AddCooldown` makes before its record carries the item's id.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::AddCooldown` (`pickCooldowns`,
    /// `if (Spell.SpellId == spellEntry.Id)`)
    #[must_use]
    pub fn lists_spell(&self, entry: u32, spell: u32) -> bool {
        self.slot_cooldowns(entry, spell).is_some()
    }

    /// The first of item `entry`'s five spell slots that names `spell`, whatever its trigger, with
    /// the cooldown overrides it carries; `None` when no slot names it.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::AddCooldown` (`pickCooldowns`:
    /// `if (Spell.SpellId == spellEntry.Id) { … break; }`)
    #[must_use]
    pub fn slot_cooldowns(&self, entry: u32, spell: u32) -> Option<ItemSlotCooldowns> {
        self.slot_spells
            .get(&entry)?
            .iter()
            .find(|slot| slot.spell == spell)
            .copied()
    }

    /// The required-target rows of an item entry (empty when the item may be used on anything).
    #[must_use]
    pub fn required_targets(&self, entry: u32) -> &[RequiredTarget] {
        self.required_targets.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// How many items have on-use spells.
    #[must_use]
    pub fn len(&self) -> usize {
        self.uses.len()
    }

    /// Whether the store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.uses.is_empty()
    }
}

/// Loads `item_required_target` into per-item required-target rows.
async fn load_required_targets(
    pool: &PgPool,
) -> Result<HashMap<u32, Vec<RequiredTarget>>, sqlx::Error> {
    let rows =
        sqlx::query!("SELECT entry, type AS kind, targetentry FROM vanilla.item_required_target")
            .fetch_all(pool)
            .await?;
    let mut required: HashMap<u32, Vec<RequiredTarget>> = HashMap::new();
    for row in rows {
        required
            .entry(row.entry.unsigned_abs())
            .or_default()
            .push(RequiredTarget {
                target_entry: u32::try_from(row.targetentry).unwrap_or(0),
                kind: u8::try_from(row.kind).unwrap_or(0),
            });
    }
    Ok(required)
}
