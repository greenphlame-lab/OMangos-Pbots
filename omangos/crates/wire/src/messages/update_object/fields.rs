use std::io::{self, Read};

use crate::primitives::{Vector3d, read_u8, read_u32_le};

use super::movement::ObjectType;
pub(crate) use crate::server::update_object::fields::*;

/// Aura slots per unit (vmangos `MAX_AURAS`, `SpellAuraDefines.h:25`).
pub const UNIT_AURA_SLOTS: u8 = 48;
/// Slots `0..UNIT_AURA_POSITIVE_SLOTS` hold **buffs**; the rest hold **debuffs** (vmangos
/// `MAX_POSITIVE_AURAS`, `SpellAuraDefines.h:26`). The server picks the lowest free slot in the
/// matching half (`SpellAuraHolder::_AddSpellAuraHolder`, `SpellAuras.cpp:6715-6736`), and assigns
/// no slot at all to an aura that fails `IsNeedVisibleSlot` — so **passives never reach the wire**
/// and a client renders the array as-is, with no filtering of its own.
pub const UNIT_AURA_POSITIVE_SLOTS: u8 = 32;

/// `AFLAG_CANCELABLE` (vmangos `SpellAuraDefines.h:31`) — the right-click gate. The server sets it
/// iff the aura is positive and its spell lacks `SPELL_ATTR_NO_AURA_CANCEL` (`SpellAuras.cpp:7467`),
/// which is exactly the condition `CMSG_CANCEL_AURA`'s handler re-checks, so honouring this bit is
/// enough — no `Spell.dbc` lookup needed to know whether a buff can be clicked off.
pub const AURA_FLAG_CANCELABLE: u8 = 0x01;
/// `AFLAG_EFF_INDEX_0|1|2` — which of the spell's three effects this holder actually applied. An
/// occupied slot always has at least one set, which is why the real client uses `flags & 0x0E` as
/// its liveness test (wow-re `object-layer/scratch/w2d1.md`), and why [`ObjectFields::unit_aura`]
/// gates on it too: a slot the server clears can keep a **stale spell id** after its flags nibble
/// goes to zero, so `flags & 0x0E` — not "has a spell id" — is what tells a live aura from a husk.
/// Gating on the id alone surfaces the husk as a phantom buff the real client never shows.
pub const AURA_FLAG_EFF_INDEX_MASK: u8 = 0x0E;

/// One **occupied** aura slot, decoded from the four parallel `UNIT_FIELD_AURA*` arrays. Everything
/// the 1.12 wire says about a resident aura is here; note what is missing and cannot be added — the
/// **remaining duration** (self-only, and it arrives out-of-band on `SMSG_UPDATE_AURA_DURATION`) and
/// the **caster** (which no packet ever associates with a slot). Decision 0255.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitAuraSlot {
    /// The slot index it occupies, `0..UNIT_AURA_SLOTS`. Also its buff/debuff class, and the key
    /// `SMSG_UPDATE_AURA_DURATION` uses.
    pub slot: u8,
    /// The `Spell.dbc` id.
    pub spell_id: u32,
    /// The raw `UNIT_FIELD_AURAFLAGS` nibble for this slot.
    pub flags: u8,
    /// The **caster's** level at apply time — the only thing the wire says about who cast this.
    pub level: u8,
    /// Stack count, ≥ 1 (the wire byte holds `stack - 1`).
    pub stacks: u8,
}

impl UnitAuraSlot {
    /// A buff (slot in the positive half) rather than a debuff.
    pub fn is_helpful(&self) -> bool {
        self.slot < UNIT_AURA_POSITIVE_SLOTS
    }
    /// Whether the server will honour a `CMSG_CANCEL_AURA` for this aura.
    pub fn is_cancelable(&self) -> bool {
        self.flags & AURA_FLAG_CANCELABLE != 0
    }
}

/// The number of `PLAYER_QUEST_LOG` slots (vmangos `MAX_QUEST_LOG_SIZE`, `QuestDef.h:34`).
pub const PLAYER_QUEST_LOG_SLOTS: u8 = 20;

/// One decoded `PLAYER_QUEST_LOG` slot — the descriptor's durable quest-log state (the
/// `SMSG_QUESTUPDATE_*` packets are the transient "toast" lines; this is what survives).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestLogSlot {
    /// The quest id occupying the slot (`0` = the server cleared it — an empty slot).
    pub quest_id: u32,
    /// The four 6-bit kill/cast/interact objective counters (counter `i` at bits `6i..6i+6` of the
    /// count-state field — vmangos `Player.h:1100-1106` `SetQuestSlotCounter`). Item-objective
    /// progress is *not* here; the client counts bag items itself.
    pub counters: [u8; 4],
    /// The state byte (byte 3 of the count-state field — `Player.h:1107` `SetQuestSlotState`):
    /// [`quest_slot_state::COMPLETE`] / [`quest_slot_state::FAIL`], `0` = in progress.
    pub state: u8,
    /// The timer field — the absolute end time for a timed quest, else `0`.
    pub timer: u32,
}

/// `QUEST_STATE_*` (vmangos `Player.h:447-451`) — [`QuestLogSlot::state`] bit values.
pub mod quest_slot_state {
    pub const COMPLETE: u8 = 0x01;
    pub const FAIL: u8 = 0x02;
}

/// The bitset's slot count (`Size: 64` in the server enum).
pub const PLAYER_EXPLORED_ZONES_SLOTS: u16 = 64;
// [`PlayerSkillSlot`] for the verified packing.

// (distinct from the appearance `PLAYER_BYTES`(193)):
// flags / comboPoints / actionBars / HIGHEST_HONOR_RANK
// (`Player.h` PLAYER_FIELD_BYTES_OFFSET_*).

/// The number of `PLAYER_SKILL_INFO` slots the descriptor reserves (384 fields ÷ 3 per slot;
/// vmangos `UpdateFields_1_12_1.h`). vmangos itself only ever *populates* `PLAYER_MAX_SKILLS` (127,
/// `Player.h:69`) of these — the last reserved slot is never written; `player_skill` honors the
/// full wire capacity so an out-of-range read is a real bug, not a silently-narrowed one.
pub const PLAYER_SKILL_SLOTS: u8 = 128;

/// One decoded `PLAYER_SKILL_INFO` slot (VERIFIED packing vmangos `Player.cpp:90-99`
/// `PLAYER_SKILL_INDEX`/`_VALUE_INDEX`/`_BONUS_INDEX` + the `MAKE_PAIR32`/`PAIR32_LOPART`/`_HIPART`
/// macros, `shared/Common.h:119-121`, and `Player::SetSkill`, `Player.cpp:5664-5677`): three
/// consecutive dwords per slot — `(id | step<<16)`, `(value | max<<16)`,
/// `(tempBonus | permBonus<<16)`, with the bonus halves **signed** (`SKILL_TEMP_BONUS`/
/// `SKILL_PERM_BONUS` cast to `int16` — a malus reads negative).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerSkillSlot {
    /// The `SkillLine.dbc` id (`0` = an unused slot).
    pub skill_id: u16,
    /// The skill-tier step (`Player::SetSkill`'s `step` — 0 unless a tier-raising effect is live).
    pub step: u16,
    /// Current skill value.
    pub value: u16,
    /// Max skill value (the level/tier cap).
    pub max: u16,
    /// Temporary bonus (auras/consumables/enchants); signed — a malus reads negative.
    pub temp_bonus: i16,
    /// Permanent bonus (talents); signed.
    pub perm_bonus: i16,
}

/// A sparse update-field set: a bitmask of `u32` blocks followed by one `u32` per set bit. We keep
/// the wire's own mask plus a dense value array — not a map — because the ECS-side pollers
/// (animation, equipment, plates) probe thousands of fields **per frame**, so a read must be two
/// array indexings, never a tree walk (decision 1457); the wire's `u8` block count bounds the
/// arrays at 8160 dwords, and a Unit's real footprint is ~800 B. We expose **named** accessors for
/// the descriptor fields consumers read — the raw `get_*(index)` reads stay module-private, so
/// field-index knowledge (a wire fact) never leaves this crate (decision 0061). The ECS mirrors
/// one of these per object and [`Self::merge`]s each `Values` delta into it; the codec itself
/// stays stateless (decision 0006).
///
/// **Absent-field semantics** hinge on [`Self::descriptor_end`]: a CREATE block is a *complete*
/// snapshot — the server masks in only non-zero fields (vmangos `Object::_SetCreateBits`: bit set
/// iff `value != 0`), and the real client reads it into a zero-initialized descriptor buffer — so
/// on a create-seeded store an absent field reads `Some(0)`, the truth. A bare `Values` delta
/// carries only *changed* fields; there an absent field means "not touched", so it reads `None`
/// (and a merge must not clobber it). Director-caught: an item at durability 0 streams its create
/// with `MAXDURABILITY` but no `DURABILITY` word, and the sparse `None` sent the tooltip to the
/// template's max/max — 100% on fully broken gear.
///
/// **…but only within the object's OWN descriptor** (decision 1081). "Absent = 0" is a statement
/// about the *zero-initialized buffer*, and that buffer is exactly [`descriptor_len`] dwords long
/// for this object's type. A creature has no PLAYER block at all, so a PLAYER-block index read off
/// one is not an absent field — it is a question the object cannot answer, and the honest reply is
/// `None`. Conflating the two made every `player_*` accessor answer a confident `0` for any
/// created creature, which is how the pet sheet's damage multiplier came out `0` instead of the
/// unstreamed default `1.0` and the tooltip read `inf - inf` / `nan` (director, 2026-08-07).
#[derive(Debug, Clone, Default)]
pub struct ObjectFields {
    /// Presence bitmask, one bit per field index (`index = word * 32 + bit`) — the wire's block
    /// mask, kept verbatim.
    present: Vec<u32>,
    /// Dense value array, invariant `values.len() == present.len() * 32`; a slot is meaningful
    /// iff its `present` bit is set (unset slots hold `0` but must be read through the mask —
    /// absent-vs-zero is exactly the distinction the struct doc is about).
    values: Vec<u32>,
    /// How long this object's descriptor is, in dwords — [`descriptor_len`] of the CREATE block's
    /// own `ObjectType` (set by the parser via [`Self::into_created`]). Every index **below** it is
    /// known: absent = `0`. `0` marks a bare `Values` delta (or a hand-built fixture), where no
    /// index is known and absent = `None`.
    descriptor_end: u16,
}

/// The length of an object's descriptor buffer, in dwords — the `*_END` of the innermost block its
/// `ObjectType` names (vmangos `UpdateFields_1_12_1.h`, build 5875, **by enum arithmetic**: the
/// trailing comments in that header's CONTAINER and PLAYER blocks are stale by a constant and are
/// not the numbers here).
///
/// The type hierarchy is inclusive — a Player's buffer spans OBJECT+UNIT+PLAYER, a Container's
/// OBJECT+ITEM+CONTAINER — so each entry is the outermost end, not a block size.
fn descriptor_len(object_type: ObjectType) -> u16 {
    match object_type {
        ObjectType::Object => 6,         // OBJECT_END = 0x6
        ObjectType::Item => 48,          // ITEM_END = OBJECT_END + 0x2A
        ObjectType::Container => 122,    // CONTAINER_END = ITEM_END + 0x4A
        ObjectType::Unit => 188,         // UNIT_END = OBJECT_END + 0xB6
        ObjectType::Player => 1282,      // PLAYER_END = UNIT_END + 0x446
        ObjectType::GameObject => 26,    // GAMEOBJECT_END = OBJECT_END + 0x14
        ObjectType::DynamicObject => 16, // DYNAMICOBJECT_END = OBJECT_END + 0xA
        ObjectType::Corpse => 38,        // CORPSE_END = OBJECT_END + 0x20
    }
}

impl ObjectFields {
    pub(super) fn read(r: &mut impl Read) -> io::Result<Self> {
        let amount_of_blocks = read_u8(r)?;
        let mut present = Vec::with_capacity(amount_of_blocks as usize);
        for _ in 0..amount_of_blocks {
            present.push(read_u32_le(r)?);
        }
        let mut values = vec![0u32; present.len() * 32];
        for (word, block) in present.iter().enumerate() {
            for bit in 0..32 {
                if block & (1u32 << bit) != 0 {
                    values[word * 32 + bit] = read_u32_le(r)?;
                }
            }
        }
        Ok(Self {
            present,
            values,
            descriptor_end: 0,
        })
    }

    /// Mark this set as a CREATE snapshot of `object_type` (see the struct doc's absent-field
    /// semantics) — the parser calls it on a create block's mask with the type off the same block's
    /// header; a `Values` delta never gets it. The type is what bounds "absent = 0" to the
    /// object's own descriptor.
    pub fn into_created(mut self, object_type: ObjectType) -> Self {
        self.descriptor_end = descriptor_len(object_type);
        self
    }

    /// Build a field set directly from `(index, value)` pairs — the fixture constructor (unit
    /// tests, the capture harness's synthetic self-player, probes). The wire path is
    /// [`Self::read`]; live code never builds fields by hand. Chain [`Self::into_created`] when
    /// the fixture stands in for a create snapshot.
    pub fn from_pairs(pairs: &[(u16, u32)]) -> Self {
        let mut this = Self::default();
        for &(index, value) in pairs {
            this.insert(index, value);
        }
        this
    }

    /// A 2-field guid: `lo | hi << 32`, present iff the low half is (the wire always sends guid
    /// halves together; an absent slot reads `None`, a sent-empty slot reads `Some(0)`).
    /// `CORPSE_FIELD_OWNER` (field 6, `OBJECT_END + 0x0`, a 2-field guid — VERIFIED vmangos
    /// `UpdateFields_1_12_1.h:339`): the dead player this corpse belongs to. Only meaningful on a
    /// TYPEID_CORPSE (7) object; the net bridge uses it to recognize OUR corpse for the reclaim
    /// send (decision 0308 §5). `None`/0 when absent.
    pub fn corpse_owner(&self) -> Option<u64> {
        self.get_guid(6).filter(|&g| g != 0)
    }

    /// `DYNAMICOBJECT_CASTER` (fields 6–7, `OBJECT_END + 0x0`, a 2-field guid — vmangos
    /// `UpdateFields_1_12_1.h:325`): the unit whose ground cast anchored this object.
    /// Index-twin of [`Self::corpse_owner`] — each TYPEID reuses `OBJECT_END`; the TypeId (or
    /// [`Self::dynamicobject_spell_id`]'s presence) decides which name applies.
    pub fn dynamicobject_caster(&self) -> Option<u64> {
        self.get_guid(6).filter(|&g| g != 0)
    }
    /// `DYNAMICOBJECT_BYTES` (field 8): the dynobj type byte — vmangos sends `1` (area spell)
    /// for every persistent-area cast (`DynamicObject::Create`; captured live 2026-07-30 for
    /// Blizzard 10 and Flamestrike 2120).
    pub fn dynamicobject_bytes(&self) -> Option<u32> {
        self.get_u32(8)
    }
    /// `DYNAMICOBJECT_SPELLID` (field 9): the anchoring spell — the root of the dest-anchored
    /// visual chain (B132 follow-up). `None`/0 when absent.
    pub fn dynamicobject_spell_id(&self) -> Option<u32> {
        self.get_u32(9).filter(|&s| s != 0)
    }
    /// `DYNAMICOBJECT_RADIUS` (field 10): the area's radius in yards (live: Blizzard 8.0,
    /// Flamestrike 5.0 — the server's `SpellRadius.dbc` resolve).
    pub fn dynamicobject_radius(&self) -> Option<f32> {
        self.get_f32(10)
    }
    /// `DYNAMICOBJECT_POS_X/Y/Z` + `FACING` (fields 11–14): the anchored point in raw WoW
    /// coords. Duplicates the create's movement-block position on the vmangos wire (both
    /// captured identical live); the accessor exists for `Values`-delta reads and tests.
    pub fn dynamicobject_position(&self) -> Option<([f32; 3], f32)> {
        Some((
            [self.get_f32(11)?, self.get_f32(12)?, self.get_f32(13)?],
            self.get_f32(14).unwrap_or(0.0),
        ))
    }

    /// Whether the wire genuinely carried this field (mask bit set) — the raw presence probe
    /// under every accessor, bypassing the created-store absent-is-zero fold.
    fn contains(&self, index: u16) -> bool {
        self.present
            .get(usize::from(index / 32))
            .is_some_and(|w| w & (1u32 << (index % 32)) != 0)
    }

    /// The carried value, `None` when the mask bit is unset — [`Self::contains`]'s value twin.
    fn get_raw(&self, index: u16) -> Option<u32> {
        self.contains(index)
            .then(|| self.values[usize::from(index)])
    }

    fn insert(&mut self, index: u16, value: u32) {
        let word = usize::from(index / 32);
        if word >= self.present.len() {
            self.present.resize(word + 1, 0);
            self.values.resize(self.present.len() * 32, 0);
        }
        self.present[word] |= 1u32 << (index % 32);
        self.values[usize::from(index)] = value;
    }

    fn get_guid(&self, index: u16) -> Option<u64> {
        // Raw read on purpose: a guid slot stays "present iff the low half is" even on a
        // created store — every consumer already treats a sent-empty `Some(0)` as no-guid, so the
        // absent-is-zero fallback would only blur the two identical cases.
        let lo = self.get_raw(index)?;
        let hi = self.get_u32(index + 1).unwrap_or(0);
        Some(u64::from(lo) | (u64::from(hi) << 32))
    }

    fn get_u32(&self, index: u16) -> Option<u32> {
        self.get_raw(index)
            .or((index < self.descriptor_end).then_some(0))
    }
    fn get_f32(&self, index: u16) -> Option<f32> {
        self.get_u32(index).map(f32::from_bits)
    }
    fn get_i32(&self, index: u16) -> Option<i32> {
        self.get_u32(index).map(|v| v as i32)
    }
    /// Split a `u32` field into its low/high 16-bit halves — a `TWO_SHORT`/`PAIR32` field
    /// (`MAKE_PAIR32`/`PAIR32_LOPART`/`_HIPART`, vmangos `shared/Common.h:119-121`).
    fn get_u16_pair(&self, index: u16) -> Option<(u16, u16)> {
        self.get_u32(index).map(|v| (v as u16, (v >> 16) as u16))
    }

    /// One slot's nibble out of a 8-slots-per-`u32` array (`UNIT_FIELD_AURAFLAGS`). An absent word
    /// reads `0`, matching the client's zero-initialized descriptor array.
    fn get_aura_nibble(&self, slot: u8) -> u8 {
        let word = self
            .get_u32(FIELD_UNIT_AURAFLAGS + u16::from(slot >> 3))
            .unwrap_or(0);
        ((word >> ((slot & 7) * 4)) & 0x0F) as u8
    }

    /// One slot's byte out of a 4-slots-per-`u32` array (`UNIT_FIELD_AURALEVELS`,
    /// `UNIT_FIELD_AURAAPPLICATIONS`). An absent word reads `0`, as above.
    fn get_aura_byte(&self, base: u16, slot: u8) -> u8 {
        let word = self.get_u32(base + u16::from(slot >> 2)).unwrap_or(0);
        (word >> ((slot & 3) * 8)) as u8
    }

    /// Fold an update into this store. A `Values` delta overlays: every field it carries replaces
    /// ours (WoW only resends *changed* fields, and a field going to `0` is an explicit `0`, never
    /// a removal), so the ECS accumulates the object's full descriptor set across packets
    /// (decision 0061). A re-CREATE snapshot *replaces* instead: it is the complete descriptor
    /// (absent = 0), and overlaying it would keep stale non-zero values for every field that
    /// dropped to zero since the last stream (an aura that expired out of view, durability that
    /// broke) — exactly the absent-vs-zero bug the `created` flag exists to kill.
    pub fn merge(&mut self, delta: ObjectFields) {
        if delta.descriptor_end != 0 {
            *self = delta;
        } else {
            for (index, value) in delta.raw_fields() {
                self.insert(index, value);
            }
        }
    }

    /// Whether this carried no fields — the codec skips emitting an empty `Values` delta.
    pub fn is_empty(&self) -> bool {
        self.present.iter().all(|&w| w == 0)
    }
    /// Every present `(index, value)` pair in ascending index order — the debug/probe affordance
    /// for descriptor archaeology (named accessors stay the consumer surface; decision 0061).
    pub fn raw_fields(&self) -> impl Iterator<Item = (u16, u32)> + '_ {
        self.present.iter().enumerate().flat_map(move |(word, &w)| {
            (0..32u16)
                .filter(move |bit| w & (1u32 << bit) != 0)
                .map(move |bit| {
                    let index = word as u16 * 32 + bit;
                    (index, self.values[usize::from(index)])
                })
        })
    }
}

mod player;
mod unit;

pub use unit::OwnerFallback;

#[cfg(test)]
mod tests;
