---
status: OPEN — every row below needs a user decision
---

# Divergence register

**Divergence from upstream is the user's call.** Neither I nor any agent may decide one. This file
exists because I broke that twice in one session: I accepted a mail-subsystem divergence an agent
chose, and I decided `GridUnload` unilaterally and wrote it into the audit as "RESOLVED".

Nothing here is settled. Each row is a decision to be made, with the argument on both sides.

**"The schema does not support it" is never a reason** — this project is not live anywhere, so new
columns, tables and migrations are all available. Same for "that subsystem is missing": per the
standing rule on this project, a missing subsystem is the work item.

## Reopened — I decided these without asking

| # | Divergence | My reasoning (not a decision) | Status |
|---|---|---|---|
| ~~D1~~ | **RESOLVED — ported faithfully** (`d53f00a1`, migration 0085 adds `has_items`). Was: mail `prepareTemplateItems` not ported — generation happens at send, not deferred to `_LoadMails` | Agent argued our `mail` table has no `has_items` column so deferred generation would re-mint attachments on every inbox open. But the column can simply be added | **REJECTED — being ported faithfully** on `fix/mail-prepare-template-items` |
| D2 | **`GridUnload` not ported** — lifecycle state machine now merged (`e22f45de`); full port sized at ~4 weeks in 4 stages. **My original argument was partly WRONG:** `MOVEMENT_ACTIVE_RANGE_SQ` is a partition, not a filter — nothing is skipped, every creature still regenerates and stays in threat/aura tables. Also `grid_clean_up_delay` is declared and documented with zero readers, and 48 creature templates carry `EXTRA_FLAG_ACTIVE`, not 6 — no grid-unload path at all | I argued the port loads eagerly per map (`WHERE c.map = $1`), so memory is a fixed ceiling rather than growth; nav already evicts; `MOVEMENT_ACTIVE_RANGE_SQ` gates tick cost; measured ~2.8 GiB for two continents. The evidence stands, but the *decision* was never mine | **REOPENED — needs your call** |

## Divergences chosen by agents, accepted by me — all need your call

| # | Divergence | Argument for | Argument against |
|---|---|---|---|
| ~~D3~~ | **RESOLVED — session-scoped now.** Upstream's true scope is subtler than my brief: `PLAYER_EXTRA_TAXICHEAT` is written to `extra_flags` but never read back (only GM_ON/GM_INVISIBLE/GM_ACCEPT_TICKETS/GM_CHAT/ACCEPT_WHISPERS are), so it survives a teleport and dies at logout. Was: taxi cheat flag map-scoped (dropped on leaving a map); upstream's `m_ExtraFlags` survives a teleport within the session | Matches how this port already treats `gm.unkillable` / `gm.invisible` | Carrying it faithfully needs `entry.gm_mode` registry plumbing the agent chose not to touch — implementation convenience, not a real constraint |
| ~~D4~~ | **RESOLVED — legacy reader removed.** Upstream's `Tracker::Load` splits on `#` only; the older formats were converted to orphan node records by a DB update, so a space-separated chain was never a second format it reads. Was: taxi persistence reads the legacy format alongside upstream's `resumenode#pathid` | Backward compatibility | **0 live rows** in `character.taxi_path` — it is compatibility with nothing. Dead code |
| ~~D5~~ | **RESOLVED — wired, user decision 2026-08-06.** My brief was INVERTED: `HandleQuestComplete` has zero call sites in classic (verified), so upstream's rank is pinned at 0 too and no AV quest pays reputation. The port's pin was accidentally faithful. User chose to wire it anyway per 'document upstream bugs, do a correct fix' — filed as U15. Was: AV guard tier pinned at 0 | `m_teamQuestStatus` (armour-scrap turn-ins) is unported, and tier 0 is every match's starting value, so only an unreachable upgrade is suppressed | It is a missing subsystem, which by the standing rule is the work item |
| ~~D6~~ | **RESOLVED** — new `MapCommand::BattlegroundHoldExpired`, map-owned state and channels | Was: | The world router drains those holds and has no handle on the instance's map task | Needs a new cross-task command — again a missing piece, not a reason to skip |
| D3 | **Taxi cheat flag is map-scoped** (dropped on leaving a map); upstream's `m_ExtraFlags` survives a teleport within the session | Matches how this port already treats `gm.unkillable` / `gm.invisible` | Carrying it faithfully needs `entry.gm_mode` registry plumbing the agent chose not to touch — implementation convenience, not a real constraint |
| D4 | **Taxi persistence still reads the legacy space-separated format** alongside upstream's `resumenode#pathid` | Backward compatibility | **0 live rows** in `character.taxi_path` — it is compatibility with nothing. Dead code |
| D5 | ~~**AV graveyard-guard tier pinned at 0**~~ | — | **CLOSED — ported** on `fix/bg-quest-status-and-left-notice`. `m_teamQuestStatus` is on `AlteracValley`, the rank drives `PopulateNode`, and the turn-in path feeds it. Note the oracle never calls `HandleQuestComplete` at all, so the rank is stuck at 0 *there* too — filed as U15 and fixed on our side, which is the one judgement call in the row |
| D6 | ~~**BG five-minute offline hold does not send `PLAYER_LEFT`**~~ | — | **CLOSED — ported** on `fix/bg-quest-status-and-left-notice` via `MapCommand::BattlegroundHoldExpired` (world registry → the match's map task) |
| ~~D7~~ | **REFUTED — not a divergence at all.** `WorldModel::modelFlags` defaults to 0, is not persisted in the `.vmo`, and its only writers are `StaticMapTree::LoadMapTile` for STATIC spawns; `GameObjectModel::initialize` never sets it. Upstream's dynamic tree also blocks unconditionally — that is what makes Sapphiron's ice blocks shelter the raid. Building it would have MADE us diverge. Was: | `gameobject_models.navgo` records no `MOD_M2` flag; needs an artifact format bump + re-extract | Real work, already queued as `fix/dynamic-model-m2-flag` paired with the WMO area-info bump. Confirm the pairing is what you want |
| ~~D8~~ | **RESOLVED** — spell mod applied between ladder and roll; found Improved Poisons was inert. Was: enchant proc omits `ApplySpellMod(SPELLMOD_CHANCE_OF_SUCCESS)`** before the roll | Left out of scope to keep the PPM fix narrow | Pre-existing, still divergent. Queued |
| ~~D9~~ | **RESOLVED** — default rung now tracks the hasted attack time, PPM rung keeps `proto->Delay`. Was: enchant default branch ignores haste — upstream uses haste-modified `GetAttackTime(hand)` there, the port uses item `delay_ms` | Pre-dates the PPM fix | Still divergent. Queued |
| ~~D11~~ | **RESOLVED — ported faithfully** on `fix/mail-receiver-and-gm-scope`. `expiry_action` now branches on the stored `has_items` column, so a mail whose attachment was already taken bounces back (empty, marked RETURNED) instead of being deleted. `load_expired` became a runtime `sqlx::query_as` over a dedicated `ExpiredMail` — the decision columns upstream's reaper `SELECT`s and nothing else — guarded by `the_expired_mail_reaper_queries_decodes_against_the_live_schema`. Was: the reaper gated its bounce on `item_guid.is_some()` | — | — | **CLOSED** |
| ~~D12~~ | **RESOLVED — ported faithfully** on `fix/loot-names-and-bot-gates`, taking option (a). `mass_mail::roll_attachment` no longer rolls a template letter at all: the registry writes the row in upstream's **offline** shape (`mailTemplateId` set, nothing attached, `has_items = 0`) and `mail::owes_template_items` routes the roll to a place that holds the receiver. Offline receivers take the existing sign-on arm (upstream's `_LoadMails`); an online receiver's owning map is handed a new `MapCommand::GenerateTemplateMail` — upstream's `if (pReceiver) prepareItems(pReceiver)` — sent from inside the deferred write *after* the `INSERT`, which is the race option (a) worried about. Both arms end in the same receiver-gated `generate_pending_template_mail`, so no attachment appears a sign-on late. Also fixed the `has_items = 1` that template letters were forced to carry, which had been suppressing the deferred generation. Pinned by `a_template_mass_mail_is_posted_owing_its_items` + `a_written_out_mass_mail_attachment_still_rides_along`. Was: `roll_mail` admits every condition | **CLOSED** |
| ~~D10~~ | **RESOLVED** — queue, paced drain, `game_event_mail`, `.send mass *`; also consolidated the duplicate inserters and caught a quest-id sentinel bug that would have mailed the whole realm. Was: MassMailMgr absent | Dormant reach; needs `SendEventMails` raised from per-map `apply_event` to the world loop | Missing subsystem = work item |

## Same defect, found in passing — reported, not yet fixed

The taxi-cheat fix establishes the session-scoping pattern. These are one-field repeats of it:

All four are **CLOSED** on `fix/mail-receiver-and-gm-scope`, through the same chain the taxi-cheat
fix established: map-side toggle → `WorldCommand::Set*` → `OnlinePlayer` field → `EnterState` →
`MapCommand::Enter`. Pinned by `the_session_gm_flags_survive_a_map_change_and_die_with_the_session`
and `the_gm_visible_config_decides_whether_a_gm_signs_on_hidden`.

| Item | Defect | Status |
|---|---|---|
| `gm.unkillable` | `PLAYER_EXTRA_GM_UNKILLABLE` is in the same `m_ExtraFlags` word and never restored at login — survives teleport, dies at logout upstream. The port's `GmState::unkillable` is map-local and dropped in `drop_session_state`, so `.gm unkillable on` silently lapses on any map change | **CLOSED** |
| `gm.invisible` | Same, **plus** a missing login arm | **CLOSED for the carry and for `GM.Visible` 0/1**; the `== 2` ("last state") arm resolves to *visible* because this port persists no `extra_flags` — the same place `GM.LoginState == 2` and `GM.Chat == 2` already stand. Restoring all three needs a `character.extra_flags` column plus the five-bit read-back, which is its own item and changes GM defaults realm-wide. **Your call.** The `SetGMVisible(false)` side effects (force GM mode on, whispers off) are ported for the login arm; the `.gm visible off` command path forces GM mode but still does not clear whisper acceptance — one line, unported, noted here rather than smuggled in |
| `auction_access_mode` | `PLAYER_EXTRA_AUCTION_*` — map-local here, session-scoped upstream. It was also never removed in `drop_session_state`, so a departed guid's mode leaked into the map's table forever | **CLOSED** (carry + leak) |
| `recall_points` | Upstream's `m_recallMap` is a `Player` member — map-local here, so `.recall` forgot the point across the very teleport that saved it | **CLOSED** |

## Not divergences — recorded so they are not mistaken for any

- **No 10-second PvP DR cap.** `IsDiminishingReturnsGroupDurationLimited` has exactly two hits in the
  oracle — its definition and declaration, zero callers. Porting a cap would *add* behaviour upstream
  does not have.
- **Creature-cast CC does not diminish.** `CanSpellDiminish` requires a player-controlled caster or
  one of `IsCreatureDRSpell`'s two ids (31480, 36924 — both TBC, absent from 1.12). Faithful.
- **Taxi relog restores only the route being flown** with `LongFlightPathsPersistence` off. That is
  upstream's default and ours; the port previously kept the whole chain unconditionally. This is a
  move *toward* upstream.
- **Cross-map taxi still absent.** Unchanged by the taxi work, not introduced by it.

## Refuted at the oracle — the brief was wrong, and porting it would be a regression

- **`CreatureStaticFlags::CAN_WIELD_LOOT` (0x80) / `Loot::GetQualifiedWeapons` — NOT PORTED, and it
  should not be ported as written.** The premise ("upstream prepares body loot at spawn and sets
  `VIRTUAL_ITEM_SLOT_0..2` from the first qualifying weapons in the loot table") does not hold at
  oracle HEAD. `Creature::InitEntry` calls `PrepareBodyLootState(nullptr)`, which builds
  `Loot(nullptr, creature, LOOT_CORPSE)`, whose `FillLoot(..., lootOwner = nullptr, ...)` returns
  `false` on its very first line (`if (!lootOwner) return false;`). `m_lootItems` is therefore empty,
  `GetQualifiedWeapons` returns `{0,0,0}`, and **no `SetVirtualItem` call is ever made**. The feature
  commit (`9cb5d4a5b`, Dec 2024) relaxed the `Loot` constructor's null-player guard but not
  `FillLoot`'s, which predates it.

  Worse, the same commit added an early return to `PrepareBodyLootState` for this flag, so at death
  the killer is never added to the (empty) `m_ownerSet` and the item roll never happens. On upstream
  today all 38 flagged templates / 233 spawns — including Rhahk'Zor (644) — drop **money only**.
  Before `9cb5d4a5b` they rolled `creature_loot_template` normally. Written up as **U30** in
  `docs/porting/UPSTREAM_BUGS.md` with a suggested fix for both halves.

  This port has no `CAN_WIELD_LOOT` handling: it loads `staticflags1..4` raw and honours a named
  subset that does not include `0x80`, so it rolls corpse loot at death with a proper owner set —
  which is correct, and strictly better than the oracle. **Nothing is broken on our side to fix.**

  What is genuinely missing here is only the cosmetic half: the weapon models. Implementing it means
  designing behaviour that has never run anywhere (when to roll, what happens across respawn, how it
  interacts with pickpocket replacing the stored loot, whether a live creature sparkles) with no
  oracle to be faithful to. **That is a divergence decision, so it is yours.** The options:
  (a) leave it — matches upstream's *observable* result (no weapon models) without inheriting its
  broken looting, and costs nothing; (b) implement the intended feature ahead of upstream: roll the
  body loot ownerless at grid load, set the virtual items, keep that loot for the corpse and
  establish the owner set from the killer at death — i.e. ship U30's suggested fix on our side;
  (c) wait for upstream to fix U30 and port whatever they land.
