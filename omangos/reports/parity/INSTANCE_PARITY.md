---
area: dungeon, raid, and instance parity
status: PARITY
checked: 2026-08-19
upstream: ca0775fe352fb67a0e82dc6051f0563187d569a5
---

# Dungeon, raid, and instance parity matrix

This is the current index for Classic instanced PvE: 27 named instances on 26
maps. It covers instance creation and binding, persistence, encounter credit,
ScriptDevAI map and creature scripts, and the DB-driven mechanics exercised by
those instances. Battlegrounds are tracked separately in
[`BATTLEGROUND_PARITY.md`](BATTLEGROUND_PARITY.md).

`SOURCE-PARITY` is deliberately narrower than a claim that every encounter has
been cleared with a live 1.12.1 client. It means the audited CMaNGOS behavior and
reachable classic-db data have a Rust path, with the remaining runtime-only
questions listed below rather than silently promoted to fixes.

## Oracle precedence

1. `../mangos-classic` at `ca0775fe352fb67a0e82dc6051f0563187d569a5`
   is the primary behavior oracle. Eluna and SoloCraft additions in that
   checkout are excluded.
2. `../classic-db`, and the imported `vanilla` schema derived from it, are the
   primary content-data oracle. A mechanic absent from the active data is not
   made reachable merely because code for it exists.
3. `../vmangos-core` is secondary evidence when CMaNGOS is inert or missing a
   vanilla behavior. It does not override an active CMaNGOS/classic-db path.
4. A data-only conclusion requires checking both oracle families before calling
   the behavior blocked by missing data.

## Current matrix

| Named instance | Map | Current verdict | Primary evidence | Qualification |
| --- | ---: | --- | --- | --- |
| Ragefire Chasm | 389 | DB-ONLY / SOURCE-PARITY | `DUNGEON_AUDIT_low_kalimdor` | No CMaNGOS instance script; generic EventAI/DB path only |
| Wailing Caverns | 43 | SOURCE-PARITY | `DUNGEON_AUDIT_low_kalimdor` | Source/data audit reconciled |
| Blackfathom Deeps | 48 | SOURCE-PARITY | `DUNGEON_AUDIT_low_kalimdor` | Live wave-aggro behavior remains a coverage limit |
| Razorfen Kraul | 47 | SOURCE-PARITY | `DUNGEON_AUDIT_low_kalimdor` | Type-11 elevator animation is a flagged client-runtime check |
| Deadmines | 36 | SOURCE-PARITY | `DUNGEON_AUDIT_low_ek` | Source/data audit reconciled |
| Shadowfang Keep | 33 | SOURCE-PARITY | `DUNGEON_AUDIT_low_ek` | Source/data audit reconciled |
| The Stockade | 34 | DB-ONLY / SOURCE-PARITY | `DUNGEON_AUDIT_low_ek` | No CMaNGOS instance script; generic DB content only |
| Gnomeregan | 90 | SOURCE-PARITY | `DUNGEON_AUDIT_low_ek` | Source/data audit reconciled |
| Scarlet Monastery | 189 | SOURCE-PARITY | `DUNGEON_AUDIT_mid` | All four wings share this map and matrix row |
| Razorfen Downs | 129 | SOURCE-PARITY | `DUNGEON_AUDIT_mid` | Source/data audit reconciled |
| Uldaman | 70 | SOURCE-PARITY | `DUNGEON_AUDIT_mid` | Source/data audit reconciled |
| Zul'Farrak | 209 | SOURCE-PARITY | `DUNGEON_AUDIT_midhigh` | Source/data audit reconciled |
| Maraudon | 349 | SOURCE-PARITY | `DUNGEON_AUDIT_midhigh` | Source/data audit reconciled |
| Sunken Temple | 109 | SOURCE-PARITY | `DUNGEON_AUDIT_midhigh` | Suppression is represented by the documented live-suppressor approximation |
| Blackrock Depths | 230 | SOURCE-PARITY | `DUNGEON_AUDIT_brd` | Flamelash reset and Moira's reached-home portal are resolved in this campaign |
| Lower Blackrock Spire | 229 | SOURCE-PARITY | `DUNGEON_AUDIT_brs` | Shares map 229 with Upper Blackrock Spire |
| Upper Blackrock Spire | 229 | SOURCE-PARITY | `DUNGEON_AUDIT_brs` | Shares map 229 with Lower Blackrock Spire |
| Dire Maul | 429 | SOURCE-PARITY | `DUNGEON_AUDIT_diremaul` | East, West, and North share this matrix row |
| Scholomance | 289 | SOURCE-PARITY | `DUNGEON_AUDIT_scholo_strat` | Source/data audit reconciled |
| Stratholme | 329 | SOURCE-PARITY | `DUNGEON_AUDIT_scholo_strat` | Source/data audit reconciled |
| Molten Core | 409 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_a` | Fire Blossom and Sulfuron targeting resolved; wipe-slot runtime checks remain |
| Onyxia's Lair | 249 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_a` | Source/data audit reconciled |
| Blackwing Lair | 469 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_a` | Four evade-to-FAIL paths and Razorgore's explosion resolved; custom-leash/runtime checks remain |
| Zul'Gurub | 309 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_b` | Source/data audit reconciled |
| Ruins of Ahn'Qiraj | 509 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_b` | Moam mana reset/bookkeeping remains live-runtime qualified |
| Temple of Ahn'Qiraj | 531 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_c` | Whirlwind and skip-tank selectors resolved; Dark Glare remains runtime-qualified |
| Naxxramas | 533 | SOURCE-PARITY | `DUNGEON_AUDIT_raids_c` | Per-encounter custom-leash behavior remains runtime-qualified |

The two Blackrock Spire names account for the one shared map: 27 names, 26
distinct map IDs. Ragefire Chasm and The Stockade are not missing ports; they
have no CMaNGOS instance-script owner and are correctly represented by generic
DB and engine behavior.

## Resolved campaign findings

These are closed evidence items, not an open `# Findings` backlog:

- **Molten Core Fire Blossom:** spell `19636` now has the
  `spell_fire_blossom` DB/native binding, and its periodic trigger redirects the
  unchanged trigger spell to a random living attacker without adding a LoS
  filter. With no attacker, normal trigger targeting remains in force.
- **Molten Core Sulfuron:** Inspire selects a random nearby in-combat friendly
  target that is missing the buff, then falls back to Sulfuron only when no
  eligible ally exists.
- **Blackwing Lair evade state:** Firemaw, Ebonroc, Flamegor, and Broodlord
  Lashlayer each report their encounter slot as `FAIL` on evade.
- **Razorgore wipe explosion:** the invisible room orb converts the wipe
  fireball into the lethal room explosion, with the native explosion target
  filter and script bindings restored.
- **Temple of Ahn'Qiraj Whirlwind:** both AQ Whirlwind trigger spells use the
  native threat-wipe/conditional-retarget behavior for Sartura and her Royal
  Guards.
- **Temple of Ahn'Qiraj skip-tank selection:** Fankriss Entangle and Anubisath
  Defender Plague select from attackers below the top-threat tank as upstream
  does.
- **Blackrock Depths Flamelash:** evade reports `FAIL`, returning the seven rune
  visuals to their reset state for the next pull.
- **Blackrock Depths Moira:** the engine now exposes the true reached-home
  callback, and freed Moira casts the escape portal only after returning home
  when Emperor Dagran is dead.

The former Fire Blossom `F1` is retained here as resolved evidence so this
index contributes no unledgered actionable finding or ledger drift.

## Runtime qualifications

The following remain explicitly flagged and are not claimed fixed by this
matrix:

- Moam's mana reset and power-bookkeeping behavior in AQ20.
- C'Thun's exact swept-cone hit geometry during Dark Glare; the source port uses
  the documented rotating-facing approximation.
- Encounter-specific custom leashes that need live movement/evade validation,
  including the already documented BWL/Naxxramas cases.
- Molten Core wipe-to-slot transitions and related reset behavior that remain
  designated for live encounter validation.

## Coverage limits

- The detailed reports are historical audit evidence. Their early summary
  prose may still say `PARTIAL`, `CONFIRMED`, or `Deferred` even where the same
  report's resolution blocks and the current tree close the item. This matrix
  reconciles that stale summary wording; it does not rewrite those reports.
- Static source comparison, DB reachability checks, and focused unit tests do
  not substitute for complete live clears with a retail 1.12.1 client. Client
  animation, packet presentation, long lockout/restart sequences, and timing
  under a full raid remain bounded by the explicit runtime qualifications.
- Shared engine behavior is imported from `INSTANCE_FRAMEWORK_SWEEP`,
  `DUNGEON_MECHANICS_AUDIT`, and `DUNGEON_AUDIT_engine_sweep`; this matrix does
  not duplicate their symbol-by-symbol proofs.
- Item `startquest` support and generic five-player persistence policy are
  cross-cutting engine surfaces tracked outside the per-instance source verdict
  and are not silently reclassified here as instance-script failures.

## Maintenance rule

When CMaNGOS changes ScriptDevAI instance content, classic-db changes reachable
instance data, or the map/instance framework changes, update this matrix and the
affected detailed report. Promote `SOURCE-PARITY` to an unqualified live parity
claim only when the runtime qualifications for that row have corresponding
live-client evidence.
