# Wire-layout audit (server→client packet byte layouts)

Cross-checks the byte layout of outbound `SMSG_*` packets we build (mostly via the
typed `wow_world_messages` vanilla models) against the 1.12.1 reference
(`classic/src/game/...`), with vmangos as a tie-breaker. Scope: combat/aura/chat
combat-log packets, spell/item/loot packets, movement/world packets.

Verdict: **3 real divergences found and fixed (1 critical, 2 minor); the remaining
slices are PARITY.** Two of those "parity" slices are cases where the typed gtker
model is *more* faithful to the live client than CMaNGOS — recorded here so a future
model sync does not regress them.

## Fixed

### M1 — `SMSG_PERIODICAURALOG` DoT-tick `school` width — CRITICAL — `56f5a7d3`
The typed vanilla model serialises the `PERIODIC_DAMAGE` / `PERIODIC_DAMAGE_PERCENT`
arm's `school` as a single byte. The 1.12.1 client reads a `uint32`, as do CMaNGOS
(`Unit::SendPeriodicAuraLog`: `data << uint32(...->School)`) and vmangos. The typed
packet was 3 bytes short, so the client mis-parsed absorb/resist on **every DoT tick**.
Hand-rolled the damage arm (`update::periodic_damage_log_body`, school as a full word)
and emit it from `tick_periodic_damage`; heal/energize/leech arms keep the typed model.
Golden byte test added.

### M2 — `SMSG_MESSAGECHAT` monster-emote trailing guid — minor — `07946a79`
The CHAT_MSG_MONSTER_EMOTE arm carries one trailing guid after the speaker name. The
server writes `targetGuid` there (`ChatHandler::BuildChatPacket`), 0 when untargeted.
gtker mis-names that field `monster`, so every emote site filled it with the creature's
own guid, and the `monster_text`/`monster_say` paths silently dropped a directed emote's
target. Now passes the target guid (0 when none) at all four emote sites.

### M3 — `SMSG_ATTACKSTOP` trailing flag — minor — `083eacf7`
Trailing `uint32` was hardcoded 0; the server writes `IsDead() ? 1 : 0` for the
*attacker*. Threaded an `attacker_dead` flag through `update::attack_stop`: the two
swing-refusal sites pass `false` (attacker provably alive), `end_attack` derives it from
the attacker's health.

## PARITY — do not "fix" on a future model sync

- **`SMSG_LOOT_ROLL` / `SMSG_LOOT_ALL_PASSED`** — the typed gtker model matches the
  1.12.1 client; CMaNGOS's local copy differs. gtker is the more faithful reference here;
  a sync that aligns these to CMaNGOS would be wrong.
- Spell-cast (`SMSG_SPELL_START`/`_GO`), item push, movement, and object-update layouts:
  no divergence found.
