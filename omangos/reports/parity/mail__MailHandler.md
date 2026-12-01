---
area: mail
slice: MailHandler.cpp (HandleSendMail, MarkAsRead, TakeItem, TakeMoney, Delete, ReturnToSender, GetMailList, ItemTextQuery, QueryNextMailTime) + Mail.cpp (SendMailTo, deposit/delay/expiry)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1 attachment conjured/duration/wrapped-COD gates landed 2026-08-01)
checked: 2026-08-01
---

# Summary
HEAD matches the baseline SHA. The mail subsystem is a faithful, DB-backed port of
`MailHandler.cpp` + `Mail.cpp`. Every load-bearing constant (30c fee, HOUR delivery
delay, 3-day COD / 30-day normal expiry, stationery 41/62, the five `MailCheckMask`
bits, the cap-100 boundary) was verified against the actual upstream headers and
matches by value. The observable flows — send gating, mark-read, take-money,
take-item with COD-paid-back-to-sender, delete (refused for COD), return-to-sender,
item-text body query, query-next-mail-time, inbox assembly (delivered-only, capped at
50, days-remaining float) — all reproduce the C++ behavior. The documented-absent
items (expiry sweep, MailTemplate.dbc, create-text-item, multi-item) are correctly
DEFERRED. The only genuine finding is a narrow attachment-validation gap: the Rust
send path checks only BoP/quest bonding, omitting C++'s conjured / item-duration /
wrapped-with-COD rejections (none of these is on the KNOWN absent list). The 3 inbox
unit tests pass. The ledger TABLE row (line 57) is stale ("not started").

# Findings
## F1: Send-attachment validation omits conjured / duration / wrapped-COD gates [severity: minor]
- C++: `MailHandler.cpp:196-212` (`HandleSendMail`) — after `CanBeTraded()`
  (`Item.cpp:797`, rejects soulbound/non-empty-bag/generated-loot/enchant-bound), it
  additionally rejects `ITEM_FLAG_CONJURED` items and items with a non-zero
  `ITEM_FIELD_DURATION` (`MAIL_ERR_MAIL_ATTACHMENT_INVALID`), and rejects a
  COD attachment that is wrapped (`MAIL_ERR_CANT_SEND_WRAPPED_COD`).
- Rust: `crates/world-core/src/world.rs:27306-27314` (`send_mail`) — the attachment
  check is only `bonding == 1 (BoP) || bonding == 4 (quest)` -> `ErrMailAttachmentInvalid`.
  No conjured-flag, no item-duration, no wrapped-COD check.
- Difference: a conjured item (e.g. a Mage-made Conjured Croissant), a time-limited item
  (e.g. a 2-hour summon-stone style duration item), or a gift-wrapped item attached to a
  COD mail would be accepted by the Rust port where C++ refuses it. Concrete input:
  send-mail with an attached conjured-food item guid -> C++ returns
  `MAIL_ERR_MAIL_ATTACHMENT_INVALID`; Rust posts the mail. The duration case also lets a
  decaying item survive in the mail table indefinitely.
- Suggested fix: extend the attachment gate in `send_mail` to also reject conjured-flagged
  items, items carrying a duration, and wrapped items when `cod > 0`, mirroring
  `HandleSendMail:202-212`. Do NOT apply.
- Resolution (2026-08-01): the whole attachment ladder moved into one pure predicate
  `attachment_refusal(item, bonding, cod) -> Option<MailResultTwo>`
  (`crates/world-core/src/world/mail_ops.rs:62`; call site `:143`, replacing the inline
  bonding-only check). Order matches `HandleSendMail`: `CanBeTraded` (soulbound
  instance / bind-on-pickup / quest) → `ITEM_FLAG_CONJURED` (0x2) or a non-zero item
  duration → `MAIL_ERR_MAIL_ATTACHMENT_INVALID` (19) → wrapped
  (`ITEM_DYNFLAG_WRAPPED` 0x8) with `cod > 0` → `MAIL_ERR_CANT_SEND_WRAPPED_COD` (16).
  Both error ids checked **by number** against `SharedDefines.h:1836-1847` and against
  `SMSG_SEND_MAIL_RESULT_MailResultTwo::as_int` in wow_world_messages (16 / 19 —
  they agree). `OwnedItem` already carries `flags`, `duration` and `dyn_flags`, so no
  shared type changed.
- Reachability (measured on the live DB, 21,811 characters): `item_template` has **64
  conjured** rows (`flags & 2`) and **64 duration** rows; players are holding **751
  conjured item instances across 573 distinct owners** and **68 duration instances**
  right now. Every one of those was mailable before this change and is refused now,
  as upstream refuses it. 0 wrapped instances exist at this snapshot, so the COD arm
  is legal-but-unexercised.
- Not a second spelling: `bot_ops.rs:5437`'s conjured check is upstream's *separate*
  `item->IsConjuredConsumable()` gate inside the playerbot mail command (it also
  requires `ITEM_CLASS_CONSUMABLE`), not a duplicate of the handler's flag test.
- Fail-first transcript (the conjured/duration/wrapped arms stubbed out,
  `cargo nextest run -p world-core -E 'test(mail_ops)'`):

  ```
  FAIL [0.003s] (1/3) world::mail_ops::tests::a_wrapped_attachment_only_blocks_a_cod_mail
  PASS [0.003s] (2/3) world::mail_ops::tests::the_soulbound_and_bind_on_pickup_refusals_still_stand
  FAIL [0.003s] (3/3) world::mail_ops::tests::a_conjured_or_time_limited_attachment_is_refused
  Summary [0.004s] 3 tests run: 1 passed, 2 failed, 1184 skipped
  ```

  After the fix:

  ```
  PASS [0.002s] (1/3) world::mail_ops::tests::the_soulbound_and_bind_on_pickup_refusals_still_stand
  PASS [0.002s] (2/3) world::mail_ops::tests::a_wrapped_attachment_only_blocks_a_cod_mail
  PASS [0.002s] (3/3) world::mail_ops::tests::a_conjured_or_time_limited_attachment_is_refused
  Summary [0.003s] 3 tests run: 3 passed, 1184 skipped
  ```
- Resolution: FIXED — re-verified 2026-08-03, with both error codes checked BY NUMBER on both
  sides rather than by name.
  Port: `attachment_refusal` at crates/world-core/src/world/mail_ops.rs:62, called at :143
  (`if let Some(refusal) = attachment_refusal(&item, bonding, cod)`), returning through
  `mail_send_status(...)`. The two arms are :77-78
  `if item.flags & ITEM_FLAG_CONJURED != 0 || item.duration != 0 { return
  Some(R::ErrMailAttachmentInvalid); }` and :80-81
  `if cod > 0 && item.dyn_flags & ITEM_DYNFLAG_WRAPPED != 0 { return
  Some(R::ErrCantSendWrappedCod); }`.
  Numbers verified on both sides: oracle `Globals/SharedDefines.h:1844`
  `MAIL_ERR_CANT_SEND_WRAPPED_COD = 16` and :1847 `MAIL_ERR_MAIL_ATTACHMENT_INVALID = 19`; the Rust
  enum resolves to the same values (`ErrCantSendWrappedCod => 16`, `ErrMailAttachmentInvalid => 19`
  in wow_world_messages' smsg_send_mail_result). (Small correction to the ledger row: the header is
  `Globals/SharedDefines.h`, not `Server/`; the ~1836-1847 range is right.)
  Oracle behaviour matches arm for arm — MailHandler.cpp:202-205
  `if ((item->GetProto()->Flags & ITEM_FLAG_CONJURED) || item->GetUInt32Value(ITEM_FIELD_DURATION))`
  -> `MAIL_ERR_MAIL_ATTACHMENT_INVALID`, and :208-210
  `if (COD && item->HasFlag(ITEM_FIELD_FLAGS, ITEM_DYNFLAG_WRAPPED))` ->
  `MAIL_ERR_CANT_SEND_WRAPPED_COD` — and so does the ORDER: `CanBeTraded` at :196, then the
  conjured/duration arm, then wrapped-COD, which is the port's ladder.
  The three tests are `a_conjured_or_time_limited_attachment_is_refused` (mail_ops.rs:701),
  `a_wrapped_attachment_only_blocks_a_cod_mail` (:721) and
  `the_soulbound_and_bind_on_pickup_refusals_still_stand` (:737).
  Live measurement carried from the ledger: 751 conjured item instances held by 573 characters, plus
  68 duration instances — all of them mailable before this landed.

# Acknowledged divergences
- Singleton -> map-task/services + DB-as-source-of-truth (no in-memory `Mail` model):
  intentional architecture per KNOWN; observable behavior (inbox query on each
  interaction, owner reassigned on send, no inventory row until taken) verified.
- ByteBuffer/opcodes -> `wow_world_messages` typed `SMSG_MAIL_LIST_RESULT` /
  `SMSG_SEND_MAIL_RESULT` / `MSG_QUERY_NEXT_MAIL_TIME_Server` / `SMSG_ITEM_TEXT_QUERY_RESPONSE`:
  field order in `MailRow::to_wire` (mail.rs:148-187) matches the `HandleGetMailList`
  loop (MailHandler.cpp:584-625), including item_text_id keyed on mail id and the
  `(expire_time - now)/DAY` float.
- `time(nullptr)` "log and continue" / `MANGOS_ASSERT` -> `Result` + `tracing::error!`:
  error paths propagate without continuing past a failed DB op; player-facing result
  matches (e.g. internal-error code).
- Team gate via `is_alliance_race` (world.rs:6749, races 1/3/4/7) reproduces the vanilla
  Alliance/Horde split; vanilla has no neutral race. The C++ config bypass
  (`CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_MAIL`) and GM-security bypass are not modeled
  (server config / GM security not represented) — config-translation idiom, not a behavior
  divergence for a default-config SEC_PLAYER sender.

# Verified constants & math (opened upstream, compared by value)
- Send fee `money + 30`: `MailHandler.cpp:137` == `mail::SEND_COST = 30` (mail.rs:20),
  applied as `money.saturating_add(SEND_COST)` (world.rs:27290).
- Delivery delay = HOUR: `World.cpp:621` default `HOUR`, `Common.h:114` HOUR=3600 ==
  `DELIVERY_DELAY_SECS = 3600` (mail.rs:23); applied to every send (world.rs:27355),
  faithful to "delay even own/text-only mail".
- Expiry ladder: COD>0 -> 3*DAY, else 30*DAY (`Mail.cpp:311`); DAY=86400 (`Common.h:115`)
  == `EXPIRE_COD_SECS = 259200`, `EXPIRE_NORMAL_SECS = 2592000` (mail.rs:26-28);
  `expire_time = deliver_time + (cod>0 ? COD : NORMAL)` (world.rs:27356-27361). Match.
- COD-back-to-sender: C++ `MailDraft(subject).SetMoney(COD).SendMailTo(sender, _player,
  MAIL_CHECK_MASK_COD_PAYMENT)` with default `deliver_delay = 0` (`Mail.h:254`,
  `MailHandler.cpp:488-490`), money mail so expire = 30 days. Rust: fresh `OutgoingMail`
  money=cod, checked=COD_PAYMENT, `deliver_time = now` (delay 0), expire = now+NORMAL
  (world.rs:27600-27617). Match, including the `ModifyMoney(-COD)` charge to the taker
  (world.rs:27601).
- Return-to-sender: gate `!m || deleted || deliver_time > now` (`MailHandler.cpp:373`) ==
  `is_delivered(now)` guard (world.rs:27693); only bounced for `MAIL_NORMAL && sender`
  (`MailHandler.cpp:389`) == `message_type==NORMAL && sender != 0` (world.rs:27702);
  draft keeps subject/body+id and money, no COD; `SendReturnToSender` item-delay is
  `sender_acc != rc_account` (`Mail.cpp:246,261`) and Rust uses delay only when an item
  is present (world.rs:27709-27714). See "Ledger & tag discrepancies" for the nuance.
- Stationery 41/62, check masks 0x01/0x02/0x04/0x08/0x10, MAIL_NORMAL=0/MAIL_AUCTION=2:
  `Mail.h:56-84` == mail.rs:35,46,51-59,40-42. All match by value.
- Cap-100: `mails_count > 100` (`MailHandler.cpp:166`) == `count > MAX_MAILBOX (100)`
  (world.rs:27333, mail.rs:33) — same strict `>` boundary (101+ refused).

# Deferred (tracked)
KNOWN "Phase 2 (full parity): mail (2026-06-14)" STILL ABSENT list:
- Expiry-return sweep (expired mail not auto-purged) — owner: KNOWN note.
- Mail templates (`MailTemplate.dbc`) — owner: KNOWN note. (`HandleMailCreateTextItem`
  template path and `prepareTemplateItems` are part of this.)
- Create-text-item (`HandleMailCreateTextItem`, copy body to a letter item) — owner: KNOWN.
- Multi-item mail (`MAX_MAIL_ITEMS`; vanilla is single-item) — owner: KNOWN.

# Ledger & tag discrepancies
- STALE TABLE ROW: `docs/porting/UPSTREAM_SYNC.md:57` — "| Mail / auction / trade | (future)
  | `game/Mails/*` ... | not started |". The per-entry note at line 678 ("Phase 2 (full
  parity): mail (2026-06-14)") is the truth; the table row should be updated to ported
  (matching the auction row which is also actually implemented). Doc-only fix.
- Return-to-sender item-delay nuance: C++ applies the 1h item-delivery delay only when the
  sender is on a *different account* than the original receiver (`Mail.cpp:246`,
  `needItemDelay = sender_acc != rc_account`). The Rust port (world.rs:27709-27714) applies
  the 1h delay whenever an item is present, regardless of account. Same-account returns
  therefore get a 1h delay in Rust where C++ delivers immediately. This is a behavior
  nuance, not a tag/doc error; flagged here as the cross-account distinction was dropped.
  Effect is cosmetic (a 1h wait on a self-account returned item) — recorded for awareness;
  borderline minor, not promoted to a finding since account identity is not modeled in the
  mail path.

# Out of scope
- Eluna `OnSendMail` hook (`MailHandler.cpp:215-224`) — MAPPING.md "Do NOT port".
- Anticheat `m_anticheat->Mail(...)` / `IsSilenced()` (`MailHandler.cpp:226-231`) — Do NOT port.
  (Note: the silenced-branch charges only 30c and drops the mail; not modeled, correctly so.)

# Coverage
- C++ symbols in slice: 9 handlers + SendMailTo/SendReturnToSender/deposit-delay-expiry math.
  Mapped via `upstream:` tags / direct port: send_mail, get_mail_list, mail_mark_read,
  mail_take_money, mail_take_item, mail_delete, mail_return, mail_body_query (ItemTextQuery),
  mail_query_next_time (QueryNextMailTime), MailRow::to_wire/list_result (GetMailList loop),
  OutgoingMail/insert + expiry/delay math (SendMailTo). Missing/deferred: HandleMailCreateTextItem,
  prepareTemplateItems, MailTemplate path (all on KNOWN absent list).
- Delegated (wow_srp/gtker): SMSG_MAIL_LIST_RESULT / SMSG_SEND_MAIL_RESULT /
  SMSG_ITEM_TEXT_QUERY_RESPONSE / MSG_QUERY_NEXT_MAIL_TIME_Server via wow_world_messages.
  Field order verified by reading to_wire against HandleGetMailList. No dedicated golden
  byte test for these opcodes (mail is not movement/auth) — covered by the 3 inbox-builder
  unit tests asserting field values; layout is the typed crate's responsibility.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib mail::` -> 3 passed, 0 failed.
