//! The `UpdateFields.h` descriptor-field indices — the numbers both the writer and the reader of
//! `SMSG_UPDATE_OBJECT` address fields by.
//!
//! A field index is a WIRE fact: `UNIT_FIELD_HEALTH` is 22 whichever direction the packet is
//! travelling. These lived inside the reader, private, so the writer in `world-core` carried its
//! own partial transcription (`world-core::raw::fields`) of the same table — two copies of a
//! number the client will not forgive being wrong.
//!
//! Values are for build 5875 (1.12.1). Where a comment gives the derivation
//! (`UNIT_END + 0x78`), that is the arithmetic the header does, kept so a slot can be re-checked
//! without counting from the top of the block.
//!
//! upstream: `classic/src/game/Server/UpdateFields.h`; vmangos `UpdateFields_1_12_1.h` for the
//! slots the CMaNGOS header names but does not number.

// ObjectFields descriptor-field indices (build 5875), shared across object types.
/// `OBJECT_FIELD_GUID` — the object's own guid, a two-dword pair every create block opens with.
/// upstream: UpdateFields.h `OBJECT_FIELD_GUID` (Size:2).
pub const FIELD_OBJECT_GUID: u16 = 0;
pub const FIELD_OBJECT_TYPE: u16 = 2;
/// `OBJECT_FIELD_ENTRY` — the template id (a creature entry, a gameobject entry, or — for a
/// dynamic object — the spell that spawned it). upstream: UpdateFields.h (`0x03`).
pub const FIELD_OBJECT_ENTRY: u16 = 3;
pub const FIELD_OBJECT_SCALE_X: u16 = 4;
// `OBJECT_FIELD_CREATED_BY` = OBJECT_END(6) + 0x0..0x1 (vmangos `UpdateFields_1_12_1.h`): the
// GameObject block's creator guid pair — the summoning player of a spell-spawned object
// (fishing bobber, ritual portal); zero/absent for a world spawn.
// The `DYNAMICOBJECT_*` block, `OBJECT_END`(6) + 0x00..0x09. A dynamic object is the ground
// visual of a persistent area aura, or a far-sight viewpoint.
// upstream: classic/src/game/Entities/UpdateFields.h `DYNAMICOBJECT_*`
/// `DYNAMICOBJECT_CASTER` — who spawned it (a guid, two dwords).
pub const FIELD_DYNAMICOBJECT_CASTER: u16 = 6;
/// `DYNAMICOBJECT_BYTES` — byte 0 is the `DynamicObjectType`; the rest are unused.
pub const FIELD_DYNAMICOBJECT_BYTES: u16 = 8;
/// `DYNAMICOBJECT_SPELLID`.
pub const FIELD_DYNAMICOBJECT_SPELLID: u16 = 9;
/// `DYNAMICOBJECT_RADIUS` — the circle's radius in yards (FLOAT).
pub const FIELD_DYNAMICOBJECT_RADIUS: u16 = 10;
/// `DYNAMICOBJECT_POS_X` — the anchor position, three FLOATs then the facing.
pub const FIELD_DYNAMICOBJECT_POS_X: u16 = 11;
/// `DYNAMICOBJECT_POS_Y`.
pub const FIELD_DYNAMICOBJECT_POS_Y: u16 = 12;
/// `DYNAMICOBJECT_POS_Z`.
pub const FIELD_DYNAMICOBJECT_POS_Z: u16 = 13;
/// `DYNAMICOBJECT_FACING`.
pub const FIELD_DYNAMICOBJECT_FACING: u16 = 14;

pub const FIELD_GAMEOBJECT_CREATED_BY: u16 = 6;
pub const FIELD_GAMEOBJECT_DISPLAYID: u16 = 8;
pub const FIELD_GAMEOBJECT_FLAGS: u16 = 9;
// `GAMEOBJECT_ROTATION` = OBJECT_END(6) + 0x4 .. +0x7 (vmangos `UpdateFields_1_12_1.h`): the
// spawn's local-rotation quaternion (x, y, z, w), 4 floats. The type-11 transport evaluator
// rotates its keyframe offsets by this (decision 0438 phase 3's second consumer).
pub const FIELD_GAMEOBJECT_ROTATION: u16 = 10;
pub const FIELD_GAMEOBJECT_STATE: u16 = 14;
pub const FIELD_GAMEOBJECT_POS_X: u16 = 15;
pub const FIELD_GAMEOBJECT_POS_Y: u16 = 16;
pub const FIELD_GAMEOBJECT_POS_Z: u16 = 17;
pub const FIELD_GAMEOBJECT_FACING: u16 = 18;
// `OBJECT_END + 0x34` bytes ⇒ `OBJECT_END(6) + field 13` = 19 (wow-re cursor-system §4a byte offset;
// vmangos' `UpdateFields_1_5_1.h` inserts a stray `GAMEOBJECT_TIMESTAMP` that would shift this to 20,
// but that header is not the 5875 layout — STATE@14 / TYPE_ID@21 both work against this same server).
pub const FIELD_GAMEOBJECT_DYN_FLAGS: u16 = 19;
// GAMEOBJECT_FACTION = OBJECT_END(6) + field 14 — the slot between DYN_FLAGS(13) and TYPE_ID(15),
// i.e. the binary's `[go+0x110]+0x38` (wow-re cursor-system §4a's faction term, decision 0764).
pub const FIELD_GAMEOBJECT_FACTION: u16 = 20;
pub const FIELD_GAMEOBJECT_TYPE_ID: u16 = 21;
// GAMEOBJECT_LEVEL = OBJECT_END(6) + 0x10 (vmangos UpdateFields_1_12_1.h:317).
pub const FIELD_GAMEOBJECT_LEVEL: u16 = 22;
/// `GAMEOBJECT_ARTKIT`. upstream: UpdateFields.h (`OBJECT_END + 0x11`).
pub const FIELD_GAMEOBJECT_ARTKIT: u16 = 23;
/// `GAMEOBJECT_ANIMPROGRESS` — the door/chest animation position (0-255).
/// upstream: UpdateFields.h (`OBJECT_END + 0x12`).
pub const FIELD_GAMEOBJECT_ANIMPROGRESS: u16 = 24;

// UNIT descriptor fields (verified against wow-5875-re object-layer node, build 5875; FLAGS /
// COMBATREACH / DYNAMIC_FLAGS / NPC_FLAGS additionally cross-checked against the cursor RE's client
// offsets `+0xa0`/`+0x1f0`/`+0x224`/`+0x234` and vmangos `UpdateFields_1_12_1.h`).
/// `UNIT_FIELD_TARGET` (idx 16, a 2-field guid) — who the unit is attacking/interacting with. The
/// real client turns an idle unit's body to *face* this target (there is no wire facing for a
/// stationary re-face — vmangos `SetInFront` is server-only); benilla mirrors that (`face_target`).
pub const FIELD_UNIT_TARGET: u16 = 16;
/// `UNIT_FIELD_SUMMON` (idx 8, `OBJECT_END(6) + 0x2`, a 2-field guid, PUBLIC — VERIFIED vmangos
/// `UpdateFields_1_12_1.h:42`) — the **inverse** of [`FIELD_UNIT_SUMMONEDBY`] below: the unit this
/// one has summoned. On our own descriptor it is the pet, and so the anchor of the `"pet"` unit
/// token; the pet action bar reads its own guid off `SMSG_PET_SPELLS` instead, which is why the
/// two can legitimately disagree for a beat around a summon (decision 0982).
pub const FIELD_UNIT_SUMMON: u16 = 8;
/// `UNIT_FIELD_CHARMEDBY` (idx 10, `OBJECT_END(6) + 0x4`, a 2-field guid — vmangos
/// `UpdateFields_1_12_1.h`) — whoever is currently charming this unit, `0` when nobody is.
/// Byte-verified client-side as `[unit+0x110]+0x10`: the shared attack-start validator
/// `0x612df0` reads it at `0x612e33` and refuses the swing when it is nonzero and is **not** the
/// active player's own guid (`ERR_ATTACK_CHARMED`), and the owner-guid pair in both `0x5ee5a0`
/// and the `PET_ATTACK_*` callback `0x5ff580` prefers it over their respective fallbacks
/// (wow-re `object-layer/scratch/pet-command-validators.md` §1/§2/§4).
pub const FIELD_UNIT_CHARMEDBY: u16 = 10;
/// `UNIT_FIELD_SUMMONEDBY` (idx 12, `OBJECT_END(6) + 0x6`, a 2-field guid — vmangos
/// `UpdateFields_1_12_1.h`) — the summoner of a pet/guardian/totem. With CREATEDBY below, the
/// combat-text source-ownership classifier's "owned by me" test (wow-re `0x5efea0`).
pub const FIELD_UNIT_SUMMONEDBY: u16 = 12;
/// `UNIT_FIELD_CREATEDBY` (idx 14, a 2-field guid) — the creator (totems, summoned objects).
pub const FIELD_UNIT_CREATEDBY: u16 = 14;
/// `UNIT_FIELD_CHANNEL_OBJECT` (idx 20, `OBJECT_END(6) + 0xE`, a 2-field guid, PUBLIC — VERIFIED
/// vmangos `UpdateFields_1_12_1.h:48`) — the object a channeled spell is aimed at (may be the
/// caster itself). Public, so an **observer** renders another unit's channel loop from this field
/// pair, not from the self-only `MSG_CHANNEL_START`/`UPDATE` UI packets (decision 0099 phase 1).
pub const FIELD_UNIT_CHANNEL_OBJECT: u16 = 20;
pub const FIELD_UNIT_HEALTH: u16 = 22;
/// `UNIT_FIELD_POWER1` — first of 5 consecutive power slots (mana, rage, focus, energy, happiness);
/// `MAXPOWER1..5` sit symmetrically after `MAXHEALTH` (vmangos `UpdateFields_1_12_1.h`).
pub const FIELD_UNIT_POWER1: u16 = 23;
pub const FIELD_UNIT_MAXHEALTH: u16 = 28;
pub const FIELD_UNIT_MAXPOWER1: u16 = 29;
pub const FIELD_UNIT_LEVEL: u16 = 34;
pub const FIELD_UNIT_FACTIONTEMPLATE: u16 = 35;
pub const FIELD_UNIT_BYTES_0: u16 = 36;
pub const FIELD_UNIT_BYTES_1: u16 = 138;
pub const FIELD_UNIT_FLAGS: u16 = 46;
// The aura block — four parallel arrays, all PUBLIC, so every unit we can see streams its full set
// (vmangos `UpdateFields_1_12_1.h:67-70`, `OBJECT_END(6) + 0x29/0x59/0x5F/0x6B`). wow-re places the
// same arrays in the client at `descriptor + 0xa4` / `+0x164` (= `0x29`/`0x59` × 4 — the same field
// indices, derived independently from the binary: `object-layer/scratch/w2d1.md`, VERIFIED).
// Duration and caster are NOT here and are not in any other field: duration reaches only the aura's
// own target, over `SMSG_UPDATE_AURA_DURATION`; a caster guid never reaches anyone (decision 0255).
pub const FIELD_UNIT_AURA: u16 = 47;
/// Nibble-packed, 8 slots per `u32` (`SpellAuraHolder::SetAuraFlag`, `SpellAuras.cpp:7456-7462`).
pub const FIELD_UNIT_AURAFLAGS: u16 = 95;
/// Byte-packed, 4 slots per `u32` — the *caster's level* (`SetAuraLevel`, `SpellAuras.cpp:7484`).
pub const FIELD_UNIT_AURALEVELS: u16 = 101;
/// Byte-packed, 4 slots per `u32`, holding `stack - 1` ("field expect count-1 for proper amount
/// show" — `UpdateAuraApplication`, `SpellAuras.cpp:7500-7507`).
pub const FIELD_UNIT_AURAAPPLICATIONS: u16 = 113;
/// `UNIT_FIELD_AURASTATE` (`OBJECT_END(6) + 0x77` = 125 — vmangos `UpdateFields_1_12_1.h`) — the
/// aura-state bit set the usable walk's CasterAuraState/TargetAuraState legs test with
/// `1 << (state-1)` (wow-re §2a; the client reads its parsed-descriptor copy at
/// `[unit+0x110]+0x1dc`, the update-field identity corroborated by the bit-test semantics +
/// vmangos `Unit::ModifyAuraState`).
pub const FIELD_UNIT_AURASTATE: u16 = 125;
/// `UNIT_FIELD_BOUNDINGRADIUS` (`OBJECT_END(6) + 0x7B` = 129, right before COMBATREACH — vmangos
/// `UpdateFields_1_12_1.h`) — the unit's horizontal bounding radius (yd).
pub const FIELD_UNIT_BOUNDINGRADIUS: u16 = 129;
pub const FIELD_UNIT_COMBATREACH: u16 = 130;
/// `UNIT_FIELD_BASE_HEALTH` — the class create-health, re-sent on level-up.
/// upstream: UpdateFields.h `UNIT_FIELD_BASE_HEALTH` (`0x9d + OBJECT_END`).
pub const FIELD_UNIT_BASE_HEALTH: u16 = 163;
pub const FIELD_UNIT_BASE_MANA: u16 = 162;
pub const FIELD_UNIT_DISPLAYID: u16 = 131;
/// `UNIT_FIELD_NATIVEDISPLAYID` (`OBJECT_END(6) + 0x7E` = 132, INT — classic
/// `Entities/UpdateFields.h:120`) — the model the unit reverts to when a shapeshift, mount or
/// `MOD_MODEL` aura ends, sitting directly between `DISPLAYID` 131 and `MOUNTDISPLAYID` 133.
pub const FIELD_UNIT_NATIVEDISPLAYID: u16 = 132;
/// `UNIT_FIELD_MOUNTDISPLAYID` (`OBJECT_END(6) + 0x7F` = 133, PUBLIC — vmangos
/// `UpdateFields_1_12_1.h:78`; byte-verified client-side at `[unit+0x110]+0x1fc` = index 0x85,
/// wow-re `rf39-field-index-map.md`/`d1.md`, HARD). A raw `CreatureDisplayInfo` id: the mount the
/// unit is riding, `0`/absent = not mounted. The server writes it on aura-78 apply and zeroes it
/// on every dismount path (`Unit::Mount`/`Unmount`) — this field, not the aura, IS the mounted
/// state (`Unit::IsMounted` reads it back; no flag or bytes field accompanies it). Decision 0441.
pub const FIELD_UNIT_MOUNTDISPLAYID: u16 = 133;
/// `UNIT_FIELD_PETNUMBER` (`OBJECT_END(6) + 0x85` = 139, PUBLIC — vmangos
/// `UpdateFields_1_12_1.h:84`; byte-verified client-side as `[unit+0x110]+0x214` = relative index
/// `0x85`, the second gate inside the rank getter `0x605620` — decision 0782). Non-zero ⇒ this
/// unit is somebody's pet or charm, which is exactly how the
/// client decides a creature has **no** classification (rank forced to 0), so no elite dragon, no
/// ELITE/BOSS tooltip word and no world-boss skull on an enslaved mob.
pub const FIELD_UNIT_PETNUMBER: u16 = 139;
/// `UNIT_FIELD_PET_NAME_TIMESTAMP` (`OBJECT_END(6) + 0x86` = 140, PUBLIC — vmangos
/// `UpdateFields_1_12_1.cpp:80`) — the unix second at which this pet's name was last set.
///
/// It matters because a pet's name does **not** ride its descriptor: it is answered once by
/// `CMSG_PET_NAME_QUERY` and cached by pet NUMBER, so a rename would otherwise stay invisible until
/// relog. The server bumps this on every `SetName` (`Pet.cpp:285`, and `HandlePetRename`'s last
/// line `PetHandler.cpp:344`), which makes a **change** here the cache's one invalidation signal.
pub const FIELD_UNIT_PET_NAME_TIMESTAMP: u16 = 140;
/// `UNIT_FIELD_PETEXPERIENCE` (idx 141) / `UNIT_FIELD_PETNEXTLEVELEXP` (142) — a hunter pet's XP
/// bar, the `(currXP, nextXP)` pair `GetPetExperience 0x4be840` returns in that order.
/// Byte-verified client-side at `[unit+0x110]+0x21c` / `+0x220` (wow-re
/// `ui/scratch/pet-action-bar-api.md` §11b); the client converts each with `fild qword` off a
/// **zero-extended** dword, so neither can read negative however large it gets.
pub const FIELD_UNIT_PETEXPERIENCE: u16 = 141;
pub const FIELD_UNIT_PETNEXTLEVELEXP: u16 = 142;
/// `UNIT_TRAINING_POINTS` (idx 149) — **two `u16`s packed into one dword**, byte-verified at
/// `[unit+0x110]+0x23c` / `+0x23e`: `GetPetTrainingPoints 0x4be790` pushes the **high** word first
/// and the low word second, which `PetPaperDollFrame.lua` names `totalPoints, spent`.
pub const FIELD_UNIT_TRAINING_POINTS: u16 = 149;
pub const FIELD_UNIT_DYNAMIC_FLAGS: u16 = 143;
/// `UNIT_CHANNEL_SPELL` (idx 144, `OBJECT_END(6) + 0x8A`, PUBLIC — VERIFIED vmangos
/// `UpdateFields_1_12_1.h:89`) — the spell id a unit is channeling (`0` = not channeling).
pub const FIELD_UNIT_CHANNEL_SPELL: u16 = 144;
/// `UNIT_CREATED_BY_SPELL` (idx 146, `OBJECT_END(6) + 0x8C`, PUBLIC — vmangos
/// `UpdateFields_1_12_1.h`) — the spell that summoned this unit (`0` = not summoned by one). The
/// **first** of the three gates on the reference's feed-pet path `0x6ea1e0`: a unit with no
/// creating spell is not a pet you can feed, whatever else it is.
///
/// The index is fixed by construction rather than asserted from a header we don't ship: this table
/// already pins both ends of a contiguous run — `PETEXPERIENCE` 141, `PETNEXTLEVELEXP` 142,
/// `DYNAMIC_FLAGS` 143, `CHANNEL_SPELL` 144, `MOD_CAST_SPEED` 145, then this, then `NPC_FLAGS` 147.
pub const FIELD_UNIT_CREATED_BY_SPELL: u16 = 146;
/// `UNIT_MOD_CAST_SPEED` (`OBJECT_END(6) + 0x8B` = 145, FLOAT — classic
/// `Entities/UpdateFields.h:133`) — the casting-speed MULTIPLIER, `1.0` on a unit with no haste.
/// It is the divisor the client applies to every cast bar, so a create that leaves it `0` draws
/// instant casts. Named in the run pinned two lines above.
pub const FIELD_UNIT_MOD_CAST_SPEED: u16 = 145;
pub const FIELD_UNIT_NPC_FLAGS: u16 = 147;
/// `UNIT_NPC_EMOTESTATE` (`OBJECT_END + 0x8E`; PUBLIC — VERIFIED vmangos `UpdateFields_1_12_1.h:93`)
/// — the unit's looping **state emote** as an `Emotes.dbc` id (dance, NPC cooking/working flavor).
/// For a player it's the server echo of a state-class text emote (`HandleEmote`,
/// `ChatHandler.cpp:738`); `0` = none.
pub const FIELD_UNIT_NPC_EMOTESTATE: u16 = 148;
/// `UNIT_VIRTUAL_ITEM_SLOT_DISPLAY` (`OBJECT_END(6) + 0x1F`) — 3 consecutive dwords, one per
/// `WeaponAttackType` slot (0 mainhand / 1 offhand / 2 ranged): a creature's virtual-weapon
/// **display id**, written straight from `creature_equip_template`'s item's `DisplayInfoID`
/// (VERIFIED vmangos `Creature.cpp` `Creature::SetVirtualItem`, `Creature.cpp:4158-4181`) — there's
/// no item guid behind it, purely a render hint the client never resolves through the item system.
pub const FIELD_UNIT_VIRTUAL_ITEM_SLOT_DISPLAY: u16 = 37;
/// `UNIT_VIRTUAL_ITEM_INFO` (`OBJECT_END + 0x22`) — 6 dwords, 2 per slot. Dword 0 of a slot's pair
/// packs `(class, subclass, material, inventoryType)` bytes (VERIFIED vmangos
/// `CreatureDefines.h:621-627` `VirtualItemInfoByteOffset`); dword 1's byte 0 is the slot's Sheath
/// (`CreatureDefines.h:628` `VIRTUAL_ITEM_INFO_1_OFFSET_SHEATH`), the rest of that dword unused.
pub const FIELD_UNIT_VIRTUAL_ITEM_INFO: u16 = 40;
/// `UNIT_FIELD_BYTES_2` (`OBJECT_END + 0x9E`; PUBLIC) — byte 0 is the sheath state (VERIFIED vmangos
/// `UnitDefines.h:93` `UNIT_BYTES_2_OFFSET_SHEATH_STATE = 0`, written by `Unit::SetSheath`; for a
/// player it's purely client-volunteered via `CMSG_SETSHEATHED` — the server has no other way to
/// know a weapon is drawn). **Not** [`FIELD_PLAYER_BYTES_2`] (194, facialHair) — an unrelated,
/// differently-indexed field; this UNIT-block index was cross-checked clean of the a783a5b
/// PLAYER-block hex-comment drift (vmangos's own enum arithmetic and its stale hex comment agree
/// here: `UNIT_END + 0x9E` both ways).
pub const FIELD_UNIT_BYTES_2: u16 = 164;
// UNIT combat/stat block (decision 0208 phase 1a — the paper-doll stats pane). VERIFIED against
// vmangos `UpdateFields_1_12_1.h` **enum arithmetic** this session (`OBJECT_END` = 6; unlike the
// CONTAINER-onward block below, this block's own `//0x..` hex comments agree with the arithmetic —
// no staleness here). Every index below chain-locks to the file's already-tested
// `FIELD_PLAYER_INV_SLOT_HEAD` (486) anchor through `UNIT_END` (188) — see the tests.
pub const FIELD_UNIT_BASEATTACKTIME: u16 = 126; // OBJECT_END+0x78; 2 slots [main, offhand], ms, INT
pub const FIELD_UNIT_RANGEDATTACKTIME: u16 = 128; // +0x7A, INT
pub const FIELD_UNIT_MINDAMAGE: u16 = 134; // +0x80, FLOAT
pub const FIELD_UNIT_MAXDAMAGE: u16 = 135; // +0x81, FLOAT
pub const FIELD_UNIT_MINOFFHANDDAMAGE: u16 = 136; // +0x82, FLOAT
pub const FIELD_UNIT_MAXOFFHANDDAMAGE: u16 = 137; // +0x83, FLOAT
pub const FIELD_UNIT_STAT0: u16 = 150; // +0x90 ×5, INT (`Unit::SetStat`→`SetStatInt32Value`)
pub const FIELD_UNIT_RESISTANCES: u16 = 155; // +0x95 ×7, INT; [0] = armor (`Unit::SetArmor` writes +0)
pub const FIELD_UNIT_ATTACK_POWER: u16 = 165; // +0x9F, INT
/// `UNIT_FIELD_ATTACK_POWER_MODS` (166, +0xA0, `TWO_SHORT`) — `(positiveMods, negativeMods)` as
/// **signed 16-bit halves**, lo = positive, hi = negative (VERIFIED vmangos
/// `StatSystem.cpp:335-336`, `Player::UpdateAttackPowerAndDamage`: `SetInt16Value(index_mod, 0,
/// (int16)attackPowerModPositive)` / `SetInt16Value(index_mod, 1, (int16)attackPowerModNegative)`;
/// `Object::SetUInt16Value`'s `offset*16` shift confirms offset 0 = the low half). The negative
/// half is stored **already negative-or-zero** — `Unit::HandleAttackPowerModifier`'s
/// `AP_MOD_NEGATIVE_FLAT` branch accumulates `apply ? amount : -amount`, and its caller
/// (`SpellAuras.cpp:5116`) only routes there when `!IsPositive()`, i.e. `amount` is already ≤ 0.
pub const FIELD_UNIT_ATTACK_POWER_MODS: u16 = 166;
pub const FIELD_UNIT_ATTACK_POWER_MULTIPLIER: u16 = 167; // +0xA1, FLOAT: (multiplier − 1.0), StatSystem.cpp:339-340
pub const FIELD_UNIT_RANGED_ATTACK_POWER: u16 = 168; // +0xA2, INT
pub const FIELD_UNIT_RANGED_ATTACK_POWER_MODS: u16 = 169; // +0xA3, same TWO_SHORT packing as melee above
pub const FIELD_UNIT_RANGED_ATTACK_POWER_MULTIPLIER: u16 = 170; // +0xA4, FLOAT
pub const FIELD_UNIT_MINRANGEDDAMAGE: u16 = 171; // +0xA5, FLOAT
pub const FIELD_UNIT_MAXRANGEDDAMAGE: u16 = 172; // +0xA6, FLOAT
// PLAYER descriptor fields — player customization (RF-0056, byte-verified against the client's own
// appearance decode `0x5fb200` + corpse cross-check). The PLAYER block starts at field 188.
pub const FIELD_PLAYER_BYTES: u16 = 193;
pub const FIELD_PLAYER_BYTES_2: u16 = 194;
// PLAYER_BYTES_3 = UNIT_END(188) + 0x7: the low u16 packs `gender | (drunk & 0xFFFE)` (vmangos
// `Player::SetDrunkValue`), so byte 1 is the drunk value's high byte — exactly the byte the
// reference client reads at `[[unit+0xe68]+0x1d]` (wow-re `drunk_fraction_5e2a90`).
pub const FIELD_PLAYER_BYTES_3: u16 = 195;
// PLAYER_QUEST_LOG_1_1 = UNIT_END(188) + 0xA = 198 (vmangos `UpdateFields_1_12_1.h:128`; this block
// precedes the CONTAINER-onward hex-comment drift — enum arithmetic and hex comment agree here, and
// decision 0088 §4 live-verified an accepted quest id landing on 198 + 3·slot). 20 slots
// (MAX_QUEST_LOG_SIZE, vmangos `QuestDef.h:34`) × 3 fields (MAX_QUEST_OFFSET, `Player.h:439-444`):
// +0 quest id, +1 packed objective counters + state byte, +2 timer. The `_1` id field is GROUP_ONLY
// and the `_2` pair PRIVATE — both always stream for our own player, the exact consumer (the log).
pub const FIELD_PLAYER_QUEST_LOG_1_1: u16 = 198;
// ITEM/CONTAINER/PLAYER inventory fields (VERIFIED vmangos `UpdateFields_1_12_1.h` **enum
// arithmetic** — never its hex comments; see below) — the T2 container groundwork. The PLAYER
// slot arrays are PRIVATE-flagged: the server sends them only for our own player, which is
// exactly the consumer (our bags). Each slot is a 2-field guid.
// The `CORPSE_*` block, `OBJECT_END`(6) + 0x00..0x1E.
// upstream: classic/src/game/Entities/UpdateFields.h `CORPSE_FIELD_*`
/// `CORPSE_FIELD_OWNER` — the dead player (a guid, two dwords).
pub const FIELD_CORPSE_OWNER: u16 = 6;
/// `CORPSE_FIELD_FACING`.
pub const FIELD_CORPSE_FACING: u16 = 8;
/// `CORPSE_FIELD_POS_X` — then Y and Z.
pub const FIELD_CORPSE_POS_X: u16 = 9;
/// `CORPSE_FIELD_DISPLAY_ID` — the body's model.
pub const FIELD_CORPSE_DISPLAY_ID: u16 = 12;
/// `CORPSE_FIELD_ITEM` — 19 slots of worn-gear display words.
pub const FIELD_CORPSE_ITEM: u16 = 13;
/// `CORPSE_FIELD_BYTES_1` — byte 1 race, byte 2 gender, byte 3 skin.
pub const FIELD_CORPSE_BYTES_1: u16 = 32;
/// `CORPSE_FIELD_BYTES_2` — face, hair style, hair colour, facial hair.
pub const FIELD_CORPSE_BYTES_2: u16 = 33;
/// `CORPSE_FIELD_GUILD`.
pub const FIELD_CORPSE_GUILD: u16 = 34;
/// `CORPSE_FIELD_FLAGS` — `CORPSE_FLAG_*`.
pub const FIELD_CORPSE_FLAGS: u16 = 35;
/// `CORPSE_FIELD_DYNAMIC_FLAGS` — the lootable bit on strippable battleground bones.
pub const FIELD_CORPSE_DYNAMIC_FLAGS: u16 = 36;

// The ITEM block, `OBJECT_END`(6) + the offsets classic's `Entities/UpdateFields.h` spells out.
// Its own hex comments are still true here (the 6-low drift starts at CONTAINER, below).
pub const FIELD_ITEM_OWNER: u16 = 6; // +0x00, a two-dword guid
pub const FIELD_ITEM_CONTAINED: u16 = 8; // +0x02, a two-dword guid
pub const FIELD_ITEM_CREATOR: u16 = 10; // +0x04, a two-dword guid
pub const FIELD_ITEM_GIFTCREATOR: u16 = 12; // +0x06, a two-dword guid
pub const FIELD_ITEM_STACK_COUNT: u16 = 14; // +0x08
pub const FIELD_ITEM_DURATION: u16 = 15; // +0x09, seconds left on a timed item
/// `ITEM_FIELD_SPELL_CHARGES` — five slots, one per `ITEM_FIELD_ENCHANTMENT` spell.
/// upstream: UpdateFields.h `ITEM_FIELD_SPELL_CHARGES` (`OBJECT_END + 0x0A`, Size:5).
pub const FIELD_ITEM_SPELL_CHARGES: u16 = 16;
/// `ITEM_FIELD_DURABILITY` — current durability. upstream: UpdateFields.h (`OBJECT_END + 0x28`).
pub const FIELD_ITEM_DURABILITY: u16 = 46;
/// `ITEM_FIELD_MAXDURABILITY`. upstream: UpdateFields.h (`OBJECT_END + 0x29`).
pub const FIELD_ITEM_MAXDURABILITY: u16 = 47;
/// `ITEM_FIELD_FLAGS` — the item's dynamic flags (`ITEM_DYNFLAG_WRAPPED`).
/// upstream: UpdateFields.h (`OBJECT_END + 0x0F`).
pub const FIELD_ITEM_FLAGS: u16 = 21;
pub const FIELD_ITEM_ENCHANTMENT: u16 = 22; // OBJECT_END + 0x10, Size 21 = 7 slots × 3 (id/duration/charges)
/// `ITEM_FIELD_RANDOM_PROPERTIES_ID` — the rolled random property, which drives the client's
/// "of the …" suffix. upstream: UpdateFields.h (`OBJECT_END + 0x26`).
pub const FIELD_ITEM_RANDOM_PROPERTIES_ID: u16 = 44;
/// `ITEM_FIELD_ITEM_TEXT_ID` — the body-text id of a letter copied out of mail.
/// upstream: UpdateFields.h (`OBJECT_END + 0x27`).
pub const FIELD_ITEM_ITEM_TEXT_ID: u16 = 45;
pub const FIELD_CONTAINER_NUM_SLOTS: u16 = 48; // ITEM_END = 6 + 0x2A (comment says 42 — stale, 6 low)
pub const FIELD_CONTAINER_SLOT_1: u16 = 50; // ITEM_END + 0x2; 36 slots × 2
// CORRECTED 2026-07-03: vmangos's UpdateFields_1_12_1.h hex COMMENTS go stale from the CONTAINER
// block on (6 low vs its own enum arithmetic, which is what the server compiles): INV_SLOT_HEAD =
// UNIT_END(0xBC) + 0x12A = 0x1E6 = 486, not the commented 0x1E0. VERIFIED against a live
// descriptor dump: with these bases One's shirt/legs/feet/mainhand/offhand/bags land on exactly
// the slots the character visibly wears (visible-item cross-check below).
pub const FIELD_PLAYER_VISIBLE_ITEM_1_CREATOR: u16 = 258; // UNIT_END + 0x46; 12 fields per slot
pub const FIELD_PLAYER_INV_SLOT_HEAD: u16 = 486; // 23 slots × 2 (equipment 0–18, bag bags 19–22)
pub const FIELD_PLAYER_PACK_SLOT_1: u16 = 532; // 16 slots × 2 (the backpack)
pub const FIELD_PLAYER_BANK_SLOT_1: u16 = 564; // 24 slots × 2
pub const FIELD_PLAYER_BANK_BAG_SLOT_1: u16 = 612; // 564 + 24×2; 6 bag slots × 2 (item guids)
// The buyback trio (VERIFIED two ways: the slot array is chain-locked between the tested BANK
// anchor and the tested XP anchor — 564 +48 bank = 612 bankbags, +12 = 624 buyback, +24 keyring
// 648, +64 farsight 712, +2 combo 714, +2 = XP 716 ✓ — and price/timestamp are wow-re byte
// anchors (ui/scratch/buyback-data-path.md: playerBlock +0x1038/+0x1068) rebased through the
// tested COINAGE anchor: block base = 1176 − 0xf70/4 = 188 → 188+1038 = 1226, 188+1050 = 1238).
pub const FIELD_PLAYER_VENDORBUYBACK_SLOT_1: u16 = 624; // 12 slots × 2 (item guids)
// PLAYER_FIELD_KEYRING_SLOT_1 — the next link of the same chain the buyback comment walks
// (624 + 12×2 = 648; +32×2 = 712 = FARSIGHT ✓, which the chain's far end already pins).
pub const FIELD_PLAYER_KEYRING_SLOT_1: u16 = 648; // 32 slots × 2 (item guids), wire slots 81–112
// PLAYER_FARSIGHT — the object our view is anchored to (Mind Vision, Sentry Totem, the Ornate
// Spyglass), or 0 for "my own body". A 2-field guid, PRIVATE, so it only ever arrives on our own
// descriptor — exactly the consumer. Its index needs no fresh derivation: it is the next link of
// the same chain the two comments above walk, and both ends of that chain are tested anchors
// (648 + 32×2 = 712; +2 combo 714, +2 = XP 716 ✓). vmangos's hex comment reads 0x2C2 = 706 — the
// same 6-low drift as COINAGE/XP, and not what the server compiles: its enum arithmetic says
// UNIT_END(0xBC = 188) + 0x20C(524) = 712.
pub const FIELD_PLAYER_FARSIGHT: u16 = 712;
pub const FIELD_PLAYER_BUYBACK_PRICE_1: u16 = 1226; // 12 × u32 copper, indexed slot−69
pub const FIELD_PLAYER_BUYBACK_TIMESTAMP_1: u16 = 1238; // 12 × u32 — the client's sort key only
// PLAYER_FIELD_COINAGE, our purse in copper (INT, PRIVATE — sent only for our own player, the exact
// consumer). Same comment drift as the slot arrays above: from the CONTAINER block on, vmangos's
// UpdateFields_1_12_1.h hex comments run 6 low vs its own enum arithmetic (which is what the server
// compiles). Derived by that arithmetic: COINAGE = UNIT_END(0xBC = 188) + 0x3DC(988) = 1176; the
// stale hex comment reads 0x492 = 1170 (decision 0081 quoted "field 1170" from it — 6 low).
// Cross-checked against the corrected neighbours: 486 (INV_SLOT_HEAD) + (0x3DC − 0x12A = 690) = 1176;
// 564 (BANK_SLOT_1) + (0x3DC − 0x178 = 612) = 1176. Both agree.
pub const FIELD_PLAYER_FIELD_COINAGE: u16 = 1176;
// PLAYER_XP / PLAYER_NEXT_LEVEL_XP (INT, PRIVATE — sent only for our own player, the exact consumer:
// the MainMenuBar XP bar). Derived by the same server enum arithmetic as COINAGE above:
// PLAYER_XP = UNIT_END(0xBC = 188) + 0x210(528) = 716; PLAYER_NEXT_LEVEL_XP = 717. Cross-checked
// against COINAGE: 1176 − 716 = 460 = (0x3DC − 0x210). (vmangos UpdateFields_1_12_1.h lists them at
// UNIT_END + 0x210 / 0x211; its stale hex comments read 0x2C6/0x2C7, the same 6-low drift as COINAGE.)
pub const FIELD_PLAYER_XP: u16 = 716;
pub const FIELD_PLAYER_NEXT_LEVEL_XP: u16 = 717;
// PLAYER_FIELD_WATCHED_FACTION_INDEX (INT, PRIVATE — self only): the reputation-list slot whose bar
// rides the main menu bar, or -1 for none. SIGNED, and that matters — slot 0 is a real faction (the
// Bloodsail Buccaneers), so -1 is the only "watch nothing" (vmangos writes it with `SetInt32Value`
// in `HandleSetWatchedFactionOpcode`). Derived by the same server enum arithmetic as COINAGE above:
// UNIT_END(0xBC = 188) + 0x431(1073) = 1261. Cross-checked against the tested COINAGE anchor:
// 1176 + (0x431 − 0x3DC = 85) = 1261 ✓. (vmangos UpdateFields_1_12_1.h's stale hex comment reads
// 0x4E7 = 1255, the usual 6-low drift.)
// The PvP honor block, `0x426..=0x430 + UNIT_END` (188). Every one is a single dword; the four
// "kills" slots are read as two `u16` halves (`SetUInt16Value(…, 0, hk)` / `(…, 1, dk)`), which is
// why upstream's own accessors index them.
// upstream: classic/src/game/Entities/UpdateFields.h:252-262
/// `PLAYER_FIELD_SESSION_KILLS` — this session's honorable (low half) and dishonorable (high).
pub const FIELD_PLAYER_FIELD_SESSION_KILLS: u16 = 1250;
/// `PLAYER_FIELD_YESTERDAY_KILLS`.
pub const FIELD_PLAYER_FIELD_YESTERDAY_KILLS: u16 = 1251;
/// `PLAYER_FIELD_LAST_WEEK_KILLS`.
pub const FIELD_PLAYER_FIELD_LAST_WEEK_KILLS: u16 = 1252;
/// `PLAYER_FIELD_THIS_WEEK_KILLS`.
pub const FIELD_PLAYER_FIELD_THIS_WEEK_KILLS: u16 = 1253;
/// `PLAYER_FIELD_THIS_WEEK_CONTRIBUTION` — contribution points, an INT.
pub const FIELD_PLAYER_FIELD_THIS_WEEK_CONTRIBUTION: u16 = 1254;
/// `PLAYER_FIELD_LIFETIME_HONORABLE_KILLS`.
pub const FIELD_PLAYER_FIELD_LIFETIME_HONORABLE_KILLS: u16 = 1255;
/// `PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS`.
pub const FIELD_PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS: u16 = 1256;
/// `PLAYER_FIELD_YESTERDAY_CONTRIBUTION`.
pub const FIELD_PLAYER_FIELD_YESTERDAY_CONTRIBUTION: u16 = 1257;
/// `PLAYER_FIELD_LAST_WEEK_CONTRIBUTION`.
pub const FIELD_PLAYER_FIELD_LAST_WEEK_CONTRIBUTION: u16 = 1258;
/// `PLAYER_FIELD_LAST_WEEK_RANK`.
pub const FIELD_PLAYER_FIELD_LAST_WEEK_RANK: u16 = 1259;
/// `PLAYER_FIELD_BYTES2` — byte 0 carries the honor rank bar. upstream: `Player::UpdateHonor`.
pub const FIELD_PLAYER_FIELD_BYTES2: u16 = 1260;

pub const FIELD_PLAYER_WATCHED_FACTION_INDEX: u16 = 1261;
// PLAYER_REST_STATE_EXPERIENCE (INT, PRIVATE — self only): the rested-XP pool, in BASE kill-XP
// units — the server drains it 1:1 against a kill's base XP while granting +100%
// (vmangos `Player::GetXPRestBonus`), and caps it at NEXT_LEVEL_XP × 1.5 / 2 (`SetRestBonus`), so
// the on-screen doubled-XP span is 2× this field (the exhaustion tick's math; decision 1082).
// Derived by the same server enum arithmetic as COINAGE above: UNIT_END(0xBC = 188) +
// 0x3DB(987) = 1175 — exactly one below the tested COINAGE anchor (1175 + 1 = 1176 ✓).
pub const FIELD_PLAYER_REST_STATE_EXPERIENCE: u16 = 1175;
// PLAYER_EXPLORED_ZONES_1 (BYTES ×64, PRIVATE — self only): the discovery bitset, 2048 bits
// indexed by AreaTable's exploreFlag column; the world map's exploration overlays key off it
// (decision 0203 phase 3). Derived by the same server enum arithmetic as COINAGE/XP above:
// UNIT_END(0xBC = 188) + 0x39B(923) = 1111. Cross-checked against COINAGE: 0x3DC − 0x39B = 65 =
// the 64 bitset slots + PLAYER_REST_STATE_EXPERIENCE between them (1111 + 64 = 1175, then
// 1176 ✓); the stale hex comment reads 0x451 — the usual 6-low drift.
// The four avoidance/crit percentages the spell tooltip's chance-to-X line reads (law §3-CHANCE),
// consecutive and immediately below EXPLORED_ZONES_1: UNIT_END(188) + 0x396..0x399. FLOAT, and the
// header agrees for once. Anchored on EXPLORED_ZONES_1 = UNIT_END + 0x39B = 1111 just below.
pub const FIELD_PLAYER_BLOCK_PERCENTAGE: u16 = 1106;
pub const FIELD_PLAYER_DODGE_PERCENTAGE: u16 = 1107;
pub const FIELD_PLAYER_PARRY_PERCENTAGE: u16 = 1108;
pub const FIELD_PLAYER_CRIT_PERCENTAGE: u16 = 1109;
/// `PLAYER_RANGED_CRIT_PERCENTAGE` (`UNIT_END(188) + 0x39A` = 1110, FLOAT — classic
/// `Entities/UpdateFields.h:225`) — the next slot after the melee crit above, which the four
/// indices before it already pin.
pub const FIELD_PLAYER_RANGED_CRIT_PERCENTAGE: u16 = 1110;
pub const FIELD_PLAYER_EXPLORED_ZONES_1: u16 = 1111;
// PLAYER stat/skill block (decision 0208 phase 1a). Derived the same way as the buyback trio above:
// `UNIT_END`(188) + vmangos's own symbolic offset, in **decimal** (never the hex `//` comments, stale
// from the CONTAINER block on) — chain-verified against the already-tested COINAGE(1176) and
// BUYBACK_PRICE_1(1226) anchors (see the tests).
// **These four families are INT on the wire, and the server's own storage type is not the wire
// type** (decision 1397). The header's "Type: INT" tag is right and the earlier "FLOAT" reading
// here was wrong: it was taken from vmangos's *internal* accessors (`Player.h:1505,1511-1514`
// really do route through `ApplyModSignedFloatValue`/`GetFloatValue`), which is one layer below
// the question. `Object::BuildValuesUpdate` (`Objects/Object.cpp`) carries an explicit special
// case — comment *"there are some float values which may be negative or can't get negative due to
// other checks"* — that sends exactly `NEGSTAT0..4`, `POSSTAT0..4`,
// `RESISTANCEBUFFMODSPOSITIVE+0..6` and `…NEGATIVE+0..6` as `*data << uint32(m_floatValues[index])`,
// the same float→int narrowing it already applies to `UNIT_FIELD_BASEATTACKTIME`. Live-confirmed on
// a level-60 warrior in preraid-BiS gear: fields 1177..1181 arrive as `105, 76, 68, 4, 4` (the
// gear's own +105 str / +76 agi / …), and 1215 `MOD_DAMAGE_DONE_PCT` in the same packet arrives as
// `0x3F800000` — genuine f32 — so the two encodings sit side by side in one block.
//
// Read **signed**: the server's cast of a negative float to `uint32` is UB, and the two
// architectures disagree. On x86 it wraps to the two's-complement word; on aarch64 `fcvtzu`
// saturates and a stat *debuff* arrives as a flat `0` (measured on this deploy's arm64 container:
// a −5 agility debuff moved `UNIT_FIELD_STAT1` but sent `NEGSTAT1 = 0`). `i32` is right for both.
pub const FIELD_PLAYER_POSSTAT0: u16 = 1177; // UNIT_END+0x3DD ×5, INT
pub const FIELD_PLAYER_NEGSTAT0: u16 = 1182; // ×5, INT; negative-or-zero where the wire can carry it
pub const FIELD_PLAYER_RESISTANCEBUFFMODSPOSITIVE: u16 = 1187; // ×7, INT
pub const FIELD_PLAYER_RESISTANCEBUFFMODSNEGATIVE: u16 = 1194; // ×7, INT; negative-or-zero
pub const FIELD_PLAYER_MOD_DAMAGE_DONE_POS: u16 = 1201; // ×7 schools ([0]=physical), INT (VERIFIED
// `StatSystem.cpp:87` `SetStatInt32Value` for the magic
// schools, `SpellAuras.cpp:5208-5210`
// `ApplyModUInt32Value` for school 0/physical).
pub const FIELD_PLAYER_MOD_DAMAGE_DONE_NEG: u16 = 1208; // ×7, INT; negative-or-zero (VERIFIED
// `SpellAuras.cpp:5211-5213,5244-5247`
// `ApplyModInt32Value(..., m_modifier.m_amount, apply)`
// with an already-negative `m_amount` on the debuff branch).
pub const FIELD_PLAYER_MOD_DAMAGE_DONE_PCT: u16 = 1215; // ×7, **FLOAT despite the header's "Type: INT"
// tag** (VERIFIED vmangos `Player.cpp:3336`
// `SetFloatValue(PLAYER_FIELD_MOD_DAMAGE_DONE_PCT + i,
// 1.00f)` init and `Player.cpp:7274`
// `SetFloatValue(PLAYER_FIELD_MOD_DAMAGE_DONE_PCT +
// school, multiplier)` — decision 0208's flagged
// question, now closed: a true float, default 1.0.
pub const FIELD_PLAYER_SKILL_INFO_1_1: u16 = 718; // UNIT_END+0x212, ×384 (128 skills × 3 dwords) — see
// PLAYER_CHARACTER_POINTS1/2 (INT, PRIVATE — self only): unspent talent points / free primary
// professions — the reference's `UnitCharacterPoints("player")` pair (decision 0304). Derived by
// the same server enum arithmetic as the anchors above: UNIT_END(188) + 0x392(914) = 1102 and
// +0x393 = 1103 — exactly one past the skill array (718 + 384 = 1102 ✓, the tests' chain).
pub const FIELD_PLAYER_CHARACTER_POINTS1: u16 = 1102;
pub const FIELD_PLAYER_CHARACTER_POINTS2: u16 = 1103;
// PLAYER_TRACK_CREATURES / PLAYER_TRACK_RESOURCES (INT, PRIVATE — self only): the active tracking
// bitmasks the minimap dot classifier tests — bit `1 << (n − 1)` where `n` is a creature type
// (TRACK_CREATURES) or a `LockType.dbc` id (TRACK_RESOURCES); the server sets one bit per active
// tracking aura from the aura's MiscValue (vmangos `SpellAuras.cpp` `HandleAuraTrackCreatures`/
// `HandleAuraTrackResources`, `1 << (m_miscvalue − 1)`). Derived by the same server enum
// arithmetic as the anchors above: UNIT_END(188) + 0x394(916) = 1104 and +0x395 = 1105 —
// contiguous past the CHARACTER_POINTS pair (1103 + 1 = 1104 ✓).
pub const FIELD_PLAYER_TRACK_CREATURES: u16 = 1104;
pub const FIELD_PLAYER_TRACK_RESOURCES: u16 = 1105;
pub const FIELD_PLAYER_AMMO_ID: u16 = 1223; // UNIT_END+0x40B, INT — the equipped ammo item id
// (`Player.cpp:7656` etc., `Player::SetUInt32Value`).
// PLAYER_FLAGS = UNIT_END(188) + 0x2 (VERIFIED vmangos `UpdateFields_1_12_1.h:120`; the duel
// arbiter guid takes +0x0/+0x1). Bit 0x10 = PLAYER_FLAGS_GHOST (`Player.h:319`), set/cleared by
// the ghost aura 8326's HandleAuraGhost at release/resurrect (decision 0308 §1).
pub const FIELD_PLAYER_FLAGS: u16 = 190;
// PLAYER_DUEL_ARBITER = UNIT_END(188) + 0x0 (GUID, PUBLIC), PLAYER_DUEL_TEAM = UNIT_END + 0x8
// (INT, PUBLIC) — VERIFIED vmangos `UpdateFields_1_12_1.h:119,126`. The arbiter opens the player
// block, which is why the real client caches a pointer to that base (`[player+0xe68]`) and indexes
// both off it: `+0x00/+0x04` the arbiter halves, `+0x08` PLAYER_FLAGS, `+0x20` the duel team — the
// three reads `UnitReaction 0x6061e0`'s duel leg makes (decision 0633).
pub const FIELD_PLAYER_DUEL_ARBITER: u16 = 188;
pub const FIELD_PLAYER_DUEL_TEAM: u16 = 196;
// PLAYER_GUILDID = UNIT_END(188) + 0x3, PLAYER_GUILDRANK = UNIT_END + 0x4 — both INT and both
// **PUBLIC** (VERIFIED vmangos `UpdateFields_1_12_1.h:120-121`), the same arithmetic that pins
// PLAYER_FLAGS = 190 at +0x2 above. Independently VERIFIED in the binary off the very player-block
// base the duel pair is read through: `GetGuildInfo 0x4c9330` takes the guild id at `[+0xe68]+0xc`
// (`0x4c93a9`, whose `test ecx,ecx` IS the guildless→nil path) and the rank at `+0x10` (`0x4c93e4`,
// `shl edx,0x6` — the 0x40-byte rank-name slot in the cached guild record). 0xc/4 + 188 = 191 and
// 0x10/4 + 188 = 192, with `+0x8` = PLAYER_FLAGS(190) as the third point on the same line.
//
// PUBLIC is the load-bearing half: these stream for *every visible player*, not just for us, which
// is what makes `GetGuildInfo(unit)` answerable for an arbitrary unit — and why the guild query
// response carries a fixed ten rank names to decode another player's rank against (decision 1257).
pub const FIELD_PLAYER_GUILDID: u16 = 191;
pub const FIELD_PLAYER_GUILDRANK: u16 = 192;
// PLAYER_FIELD_COMBO_TARGET = UNIT_END(188) + 0x20E (GUID, PRIVATE) — VERIFIED vmangos
// `UpdateFields_1_12_1.h:251`, and independently by the binary: `GetComboPoints 0x51a190` reads the
// pair at `[player+0xe68]+0x838/+0x83c`, and 0x838/4 + 188 = 714 (decision 0875). The same player-
// block base that puts the combo-point byte at `+0x1029` (0x1029/4 + 188 = 1222) — two offsets off
// one pointer landing on two independently-known field indices is what pins the base itself.
pub const FIELD_PLAYER_FIELD_COMBO_TARGET: u16 = 714;
pub const FIELD_PLAYER_FIELD_BYTES: u16 = 1222; // UNIT_END+0x40A, BYTES — vmangos `PLAYER_FIELD_BYTES`
