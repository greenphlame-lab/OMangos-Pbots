---
area: deep parity W9 — social and economy
slice: groups/raids, LFG, friends/ignore, guilds/petitions, mail, auction house, trade, chat/channels, GM tickets, GM commands
cpp_root: ../mangos-classic
baseline: 547c55eb9cd6b7795d2951f844d679d3d7f18957
status: FIXED (deep-check minors batch 1, 2026-10-21)
checked: 2026-10-20
---

# Summary

Rust `b7bdf2da`. Three self-verifying finders, about 0.69M tokens. The orchestrator re-read all 3
criticals on both sides, and all held.

**CONFIRMED: 29** (3 critical, 12 major, 14 minor).

The criticals are item and gold loss:
- a traded stack vanishes when the only room is a partial stack inside a bag;
- an enchant in the will-not-be-traded slot never lands but consumes its reagents;
- bid, buyout and cancel act on a stale copy of the auction and ignore the auction actor's answer,
  so gold or items can be duplicated or lost under concurrent bids.

The majors:
- **Groups:** a declined invite strands the inviter in a 1-member group; assistants cannot kick;
  leave and kick inside battlegrounds are not refused; group kill reputation is not split.
- **Economy:** auction deposit and cut are hardcoded (15%/5%) instead of from AuctionHouse.dbc; mail
  actions skip the mailbox check; equipped bags can be mailed or auctioned; an AHbot outbid never
  refunds the player (a mirrored upstream bug).
- **Chat:** /p reaches the whole raid; addon messages are throttled and muted; /afk in a battleground
  does not remove the player.
- **LFG:** the queue never hears about roster changes.

Resolution: the AHbot outbid named above as a mirrored upstream bug is no longer mirrored (F10,
74653581); upstream bug U69 in `docs/porting/UPSTREAM_BUGS.md` (the AHbot outbid never refunds the
displaced bidder).

Raw output: `deep_proofs/w9/w9_results.json`.

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: [trade] A traded stack can vanish when the receiver's only room is a partial stack inside a bag [severity: critical]
- Lead id: `eco-01`
- Difference: The space check counts room on partial stacks anywhere in the bags. The store step only merges onto partial stacks in the backpack. If the receiver has no free slot and their partial stack sits in an equipped bag, the check passes, the item is taken from the giver, then it cannot be placed and is dropped.
- C++: Trade/TradeHandler.cpp HandleAcceptTradeOpcode: `CanStoreItems(hisItems)` and then `moveItems` → `MoveItemToInventory(dest)`. Both use the same `_CanStoreItem` plan, which merges onto partial stacks in the backpack AND in the bags. A trade that passes the check is always stored.
- Rust: crates/world-core/src/world/trade_ops.rs: `carry_slots_fit` builds `existing_capacity` from items where `in_carry` (backpack OR `FIRST_BAG_SLOT..=LAST_BAG_SLOT` bag contents). `store_traded_item` (:785) only merges onto `owned.bag == BUILTIN_BAG && BACKPACK_START..BACKPACK_END`. If the remainder finds no slot (`first_free_slot` returns None), it runs `tracing::error!("no free slot for a traded item after the can-store check"); return;`. This is after `remove_traded_item` already took the item from the giver (`complete_trade` :527) and after `quest_item_gained` already credited the receiver.
- Example: Receiver: 16-slot backpack full, one 6-slot bag full, and the bag holds Linen Cloth x10 (stack 20). Giver trades Linen Cloth x5. can_store_traded_items: existing_capacity=10, so 0 slots are needed → Ok. complete_trade removes the 5 cloth from the giver. store_traded_item finds no partial stack in the backpack, so remaining=5, first_free_slot is None, and it returns. The cloth is in neither inventory, and the receiver got quest credit for 5 cloth they do not have. The giver's DB row was never detached (remove_traded_item only edits memory), so the stack may come back on the giver's relog, while the in-memory slot gets reused in the meantime.
- Reachability: Normal play: any trade of a stackable item to someone whose bags are full but who has a partial stack of that item inside a bag (not the backpack). Full bags with a partial stack of trade goods are common.
- Refutation attempt: Read trade_ops.rs complete_trade, can_store_traded_items, carry_slots_fit, store_traded_item and remove_traded_item, and item_helpers.rs first_free_slot_in. Looked for any other merge pass over bag contents in store_traded_item and found none. Checked the unit tests: a_stackable_item_merges_onto_a_partial_stack_needing_no_free_slot only covers a backpack stack. Nothing in BURNDOWN, UPSTREAM_BUGS or the divergence register.
- Verification: orchestrator: trade_ops.rs:726 capacity counts partial stacks in bags; store_traded_item (:785/:803) merges onto backpack stacks only and returns with an error log (:852) when nothing fits, dropping the item
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-economy @583e7c73c, merged to main): store_traded_item now merges onto partial stacks across the same space the check counts, in upstream's order: the backpack first, then the contents of each equipped bag by bag slot (Player::_CanStoreItem's merge pass). The item push now names the bag the merged stack is in. carry_slots_fit now keeps one running total of merge room across all incoming items (like CanStoreItems' count table), so two same-entry stacks can no longer both claim the same room. Added a with_stackable_items seam to LootStore and TestMap, because every existing seam set stack_size to 1. Commit a7b49a90. Test: world-core world::trade_ops::tests::a_traded_stack_merges_onto_a_partial_stack_inside_a_bag (plus world::trade_ops::tests::two_incoming_stacks_share_one_partial_stacks_room, which a mutation check showed RED without the fix) (RED before, GREEN after).

## F2: [trade] Enchanting an item in the 'will not be traded' slot never lands, but the enchanter's reagents are still used up [severity: critical]
- Lead id: `eco-02`
- Difference: For TARGET_FLAG_TRADE_ITEM the client puts the trade-slot number (6) in the item-guid field, not the item's guid. The port passes that raw value on as an inventory item guid. try_trade_enchant compares it with the partner's real item guid, so it never matches. The cast then runs as a normal enchant: reagents and the cast are consumed, and the enchanting skill-up still fires. But set_permanent_enchant finds no item 6 in the caster's bags and does nothing. Even if the guid were resolved, C++ defers the whole cast, costs included (TRIGGERED_FORCE_COSTS), until the trade completes, while the port charges at offer time, so a cancelled trade would still lose the reagents.
- C++: Spells/Spell.cpp SpellCastTargets::Update (:225-230): `else if (m_targetMask & TARGET_FLAG_TRADE_ITEM) ... if (m_itemTargetGUID.GetRawValue() < TRADE_SLOT_COUNT) m_itemTarget = pTrade->GetTraderData()->GetItem(TradeSlots(m_itemTargetGUID.GetRawValue()))`. CheckCast (:5963-5980): `TradeSlots(guid.GetRawValue()) != TRADE_SLOT_NONTRADED → ITEM_NOT_READY`; otherwise `my_trade->SetSpell(id, m_CastItem); return SPELL_FAILED_DONT_REPORT`, so nothing is cast or consumed. TradeHandler.cpp HandleAcceptTradeOpcode then builds `new Spell(..., TRIGGERED_OLD_TRIGGERED | TRIGGERED_FORCE_COSTS)` and calls SpellStart at completion.
- Rust: bin/vanilla-world/src/server.rs:2412-2419 forwards `targets.item.map(ObjectGuid::from_raw)` and drops the target mask. world.rs:34669-34674 ENCHANT_ITEM: `!trade_ops::try_trade_enchant(self, caster, item_guid, spell.id)` → `enchant_item_permanent` → `set_permanent_enchant` returns early (no item with that guid) → `update_craft_skill` still runs. trade_ops.rs:109 try_trade_enchant compares `item_target` with the partner's NONTRADED slot guid. cast_state.rs has no item-target ownership check, so reagents are consumed.
- Example: An enchanter opens a trade, the customer puts Bracers in the 'will not be traded' slot, and the enchanter casts Enchant Bracer - Minor Stamina on that slot. The client sends CMSG_CAST_SPELL with mask 0x1000 and packed guid 6. The cast completes, the Strange Dust is used, and the enchanter may skill up. Nothing is held on the trade, and the bracers are never enchanted, before or after Accept.
- Reachability: Normal play for every enchanter selling enchants through the trade window, which is the standard way to enchant another player's gear in 1.12. Only the bot path (bot_ops.rs bot_apply_trade_enchant) calls apply_trade_enchant directly with a real guid.
- Refutation attempt: Followed the cast from server.rs CastSpell to MapHandle::cast_spell, begin_cast and the ENCHANT_ITEM arm. Grepped crates/ and bin/ for TARGET_FLAG_TRADE_ITEM, NONTRADED and slot-index translation: the mask is only parsed in wire, and no caller maps the guid to a trade slot. Grepped for a test of try_trade_enchant: none. Checked enchant_item_permanent and set_permanent_enchant: an unknown guid is a silent return. Not in BURNDOWN (trade__TradeHandler#F4 only covers the window refresh).
- Verification: orchestrator: server.rs:2412-2419 forwards targets.item as an ObjectGuid and drops the target mask, so the trade-slot number is treated as an inventory guid
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-economy @583e7c73c, merged to main): CMSG_CAST_SPELL now carries the TARGET_FLAG_TRADE_ITEM bit (MapCommand::CastSpell.trade_item). The new cast_state::client_cast resolves the slot number against the partner's offer (SpellCastTargets::Update). begin_cast (now begin_cast_with_trade_slot) runs the trade-target arms of CheckItems: ITEM_GONE, LOWLEVEL, NOT_TRADEABLE for own-item-only spells or soulbound enchants, and CANT_BE_DISENCHANTED. Last, it runs CheckCast's trade arm: ITEM_NOT_READY for any other slot, NOT_TRADING outside a trade, otherwise set_trade_spell holds the spell with no cast and no cost. complete_trade re-checks eac Test: world-core world::trade_ops::tests::an_enchant_on_the_nontraded_slot_is_held_until_the_trade_completes (plus a_trade_slot_cast_off_the_nontraded_slot_or_outside_a_trade_is_refused, which was also RED, and a_held_spell_whose_reagents_are_gone_stops_the_trade) (RED before, GREEN after).

## F3: [auction] Bid, buyout and cancel act on a stale copy of the auction and ignore the auction-house actor's answer, so gold and items can be duplicated or lost [severity: critical]
- Lead id: `eco-03`
- Difference: auction_place_bid reads the listing with ah.get, then awaits a DB account query and the refund-mail insert, charges the bidder, and refunds the bidder recorded in that copy. Only after that does it call ah.bid, and it throws the BidOutcome away. A buyout then settles from the stale copy. auction_remove also mails the item back and charges the cut before ah.remove, whose result it also ignores. Another map task can change the listing in between (the Alliance, Horde and neutral houses are each shared across both continents), and so can the actor's own expiry sweep. ADR 0012 says side effects must be driven from the outcome the actor returns. C++ handles auction opcodes serially on the world thread, so it never has this window.
- C++: AuctionHouseHandler.cpp HandleAuctionPlaceBid: `GetAuction` → checks → `auction->UpdateBid(price, pl)`, all synchronously on the authoritative AuctionEntry. UpdateBid refunds the current `bidder` (SendAuctionOutbiddedMail) and sets the new one atomically. HandleAuctionRemoveItem does the same with GetAItem and RemoveAuction.
- Rust: crates/world-core/src/world/auction_state.rs auction_place_bid (:467-601): `ah.get(auction_id).await` → sqlx owner-account query `.await` → `charge_money` → `send_auction_mail(listing.bidder, listing.current_bid).await` (refunds the SNAPSHOT bidder) → `ah.bid(auction_id, me, bid).await;` (outcome discarded) → `if bought { resolve_auction_sale(&listing, me, bid) }`, which mails `listing.item_guid` to the winner. auction_remove (:603-676) mails the item to the owner, then `ah.remove(...).await` with the result discarded. auction_house.rs bid() can return Rejected (listing gone) or Accepted{prev_bidder} for a different prior bidder.
- Example: A listing has bid 100 from X. Player A (Ironforge, map 0) and player B (Darnassus, map 1) both bid. Each task takes the same snapshot. A pays 110 and X is refunded 100. B pays 120 and X is refunded 100 AGAIN, so 100 gold is duplicated. The actor ends with B as bidder and A's 110 is never refunded. With two buyouts, both buyers pay, the seller gets two sale mails, and the same item_guid is mailed to both buyers. A last-second snipe that runs into the actor's expiry sweep: the bidder is charged and X is refunded, ah.bid returns Rejected, and the sweep still awards the item to X, who keeps the refund too.
- Reachability: Needs two bids or cancels on the same auction from different map tasks within the await window (a DB round trip plus a mail insert, roughly ms to tens of ms), or a bid racing the 60 s expiry sweep. It is a race, but the shared Alliance and Horde houses span both continents, and town bots also bid through the same auction_place_bid path (bot_ops.rs:1089), which raises the frequency.
- Refutation attempt: Read auction_house.rs AuctionHouses::bid/remove and handle_req, and auction_state.rs auction_place_bid/auction_remove. Confirmed each map's command loop awaits handlers inline (world.rs:23366, 23384), so one map is serialised but different map tasks and the actor sweep are not. Searched for a recheck after ah.bid: there is none. ADR 0012 requires effects to be applied from the returned outcome; the code does not do that. Not in BURNDOWN or the divergence register.
- Verification: orchestrator: auction_state.rs reads with ah.get (:478), charges and refunds from that snapshot, then calls ah.bid (:588) and discards its outcome; auction_remove likewise (:613/:667)
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-economy @583e7c73c, merged to main): Bids and cancels now pass the actor the bid state they were validated against (ListingBid). The actor applies the request only if the listing still has exactly that state; otherwise it answers BidOutcome::Stale or RemoveResult::Stale and changes nothing, and the handler re-reads and re-validates, which gives upstream's serial result. No money, refund or mail moves until the actor has accepted, and settlement uses the actor's answer: the refund and the raise-own-bid difference use the bid the actor displaced. BidOutcome::Bought now reports the bid a buyout displaced, which is refunded as in Upd Test: world-core world::auction_state::tests::a_bid_overtaken_in_the_await_window_moves_no_money, a_buyout_beaten_by_another_maps_buyout_moves_no_money, a_cancel_overtaken_by_a_bid_charges_the_cut_on_that_bid (all three RED before the fix) (RED before, GREEN after).

## F4: [Chat / party chat] Party chat (/p) in a raid reaches the whole raid instead of only the speaker's subgroup [severity: major]
- Lead id: `chat-01`
- Difference: In C++, CHAT_MSG_PARTY is broadcast only to the speaker's raid subgroup. The Rust fan_group_chat sends a Party line to every member of the group, so in a raid /p behaves exactly like /raid.
- C++: mangos-classic/src/game/Chat/ChatHandler.cpp HandleMessagechatOpcode case CHAT_MSG_PARTY: `group->BroadcastPacket(data, false, group->GetMemberGroup(GetPlayer()->GetObjectGuid()));`. Groups/Group.cpp:777 BroadcastPacket sends only when `group == -1 || itr->getSubGroup() == group`. vmangos-core Handlers/ChatHandler.cpp:489 does the same.
- Rust: crates/world-core/src/world/group_state.rs:979-1067 fan_group_chat: `for member in &group.members { ... speaker.line(language, message, tag); p.session.send(..) }`. Nothing filters by subgroup for GroupChatKind::Party. Routing goes server.rs:1213 CHAT_MSG_PARTY -> map.group_chat(Party) -> world.rs:22592 MapCommand::GroupChat -> WorldCommand::Group -> world.rs:16432, where Party is not a battleground kind, so the normal registry is used -> group_state.rs:682 -> fan_group_chat.
- Example: A 40-man raid has the speaker in subgroup 3. They type `/p need heals`. C++: the 4 other members of subgroup 3 see it. Rust: all 39 others see it as [Party] chat.
- Reachability: Every /p line typed in any raid group. Raids are normal play (dungeon raids, world bosses, BG premades in the original group).
- Refutation attempt: Looked for a subgroup filter on Party anywhere in the path: server.rs handle_chat, the world.rs:22592 MapCommand::GroupChat arm, world.rs:16432 WorldCommand::Group (uses_battleground_group is false for Party, group_state.rs:41), and group_state.rs:979 fan_group_chat. `member.subgroup` exists on the roster (group_state.rs:1174) but is never read in fan_group_chat. Checked BURNDOWN.tsv: the only subgroup row for this area is DEEP_W2_partial#F35, which covers area auras, not chat. Nothing in DIVERGENCE_REGISTER or M4I_AUDIT.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): c9e444d7. In fan_group_chat, CHAT_MSG_PARTY now goes only to the speaker's own subgroup, as Group::BroadcastPacket does with GetMemberGroup. In a plain party everyone is in subgroup 0, so nothing changes there. Test: world::group_state::tests::party_chat_in_a_raid_reaches_only_the_speakers_subgroup.

## F5: [Chat / flood control & mute] Addon (LANG_ADDON) messages count toward chat flood control and are blocked by mute [severity: major]
- Lead id: `chat-02`
- Difference: C++ explicitly exempts LANG_ADDON messages from both the mute check (CanSpeak) and the flood counter (UpdateSpeakTime). The Rust session gate checks only the chat type, so addon traffic counts toward ChatFlood. A burst of addon sync messages mutes the player for ChatFlood.MuteTime (10 s by default), which blocks their real chat and their addon traffic.
- C++: ChatHandler.cpp HandleMessagechatOpcode: `if (lang == LANG_ADDON) { if (!CONFIG_BOOL_ADDON_CHANNEL) return; } // LANG_ADDON should not be changed nor be affected by flood control else { ... if (type != CHAT_MSG_AFK && type != CHAT_MSG_DND) { if (!_player->CanSpeak()) {...return;} GetPlayer()->UpdateSpeakTime(); } }`. vmangos ChatHandler.cpp:165-171 behaves the same way.
- Rust: bin/vanilla-world/src/server.rs:3498-3522 MessageChat arm: `if is_flood_controlled_chat(chat.chat_type) && mute_until...` then `if security_level == 0 && is_flood_controlled_chat(chat.chat_type) { if flood.can_speak(now) { flood.record(now, &config.chat); } else { ...notification...; continue; } }`. server.rs:1272 is_flood_controlled_chat looks only at chat_type (AFK/DND). It never reads `chat.language`, which LANG_ADDON (0xFFFFFFFF) would need.
- Example: With the defaults (ChatFlood.MessageCount=10, MessageDelay=1 s, MuteTime=10 s), a raid addon (threat meter, boss-mod sync, or the Mangosbot control protocol over party addon messages) sends 10 party addon frames, each within 1 s of the last. The 10th mutes the player. For the next 10 s, '/s hello' gets 'Wait N seconds before speaking again.' and further addon frames are dropped. C++ never mutes for addon frames.
- Reachability: Any non-GM player running a chatty addon in a group (common in raids), and the repo's own client-addon bot-control protocols, which use LANG_ADDON (memory: client-addon-protocols).
- Refutation attempt: Read server.rs:3498-3522 and FloodFilter (server.rs:961-1008). The language is never consulted before record(). handle_chat (server.rs:1079) runs only after the gate. world.rs:63038 addon_channel handling sits downstream of the gate. Checked BURNDOWN.tsv for 'flood': no OPEN row covers this. The arithmetic of FloodFilter itself matches Player::UpdateSpeakTime.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): b331b58a. is_flood_controlled_chat now also reads the language. LANG_ADDON frames skip both the mute check and the flood counter, as in HandleMessagechatOpcode. Test: server::tests::addon_messages_skip_mute_and_flood_control (vanilla-world).

## F6: [Chat / AFK] Going /afk inside a battleground does not remove the player from the battleground (no deserter) [severity: major]
- Lead id: `chat-03`
- Difference: Player::ToggleAFK in C++ calls LeaveBattleground() when the player turns AFK inside a battleground. That removes them and casts Deserter while the BG is in progress or waiting to start. The Rust AFK path only flips the flag bit and mirrors the auto-reply, so AFK players stay in the battleground indefinitely.
- C++: Entities/Player.cpp:1852 ToggleAFK: `if (isAFK() && InBattleGround() && !IsGameMaster()) LeaveBattleground();`. Player.cpp:17823 LeaveBattleground -> RemovePlayerAtLeave plus the Deserter cast for STATUS_IN_PROGRESS/WAIT_JOIN. vmangos Player.cpp:1731-1745 does the same.
- Rust: server.rs:1203-1210 CHAT_MSG_AFK -> map.set_away + world.set_away. world.rs:56960 set_away calls only next_away_flags and broadcast_player_flags. social_state.rs:787 next_away_flags is a pure bit computation. world.rs:18847 WorldCommand::SetAway only stores AwayMessage. No battleground leave is triggered. A grep for PLAYER_FLAGS_AFK finds only the flag computation, chat tags, bot reads, and world.rs:88082, which clears AFK on BG entry.
- Example: A player in a running Warsong Gulch types /afk. C++: they are teleported out and get Deserter. Rust: they stay in WSG flagged <AFK> and keep a roster slot, so the team plays a person short.
- Reachability: Any player typing /afk (or going auto-AFK client-side, which sends CHAT_MSG_AFK) inside a battleground.
- Refutation attempt: Grepped world/battlegrounds.rs and bg.rs for afk: nothing matches. Read set_away (world.rs:56960) and the world-side SetAway arm (world.rs:18847). Checked BURNDOWN: bg__BattleGround_base#F2 ('AFK / deserter / offline-player removal', FIXED) is about the offline-player roster deadline, not the ToggleAFK leave. DEEP_W8_pvp.md has no afk entry. Not in DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): d4a9b02f. When a non-GM turns AFK on a battleground map, MapState::set_away now calls BgState::leave_battleground. That teleports them out and applies Deserter while the match is running, as Player::ToggleAFK does. Test: world::battlegrounds::tests::going_afk_inside_a_battleground_leaves_it.

## F7: [auction] Auction deposit and cut are hardcoded at 15% and 5% for every house, but AuctionHouse.dbc says 5%/5% for faction houses and 25%/15% for the neutral house [severity: major]
- Lead id: `eco-04`
- Difference: C++ reads depositPercent and cutPercent from the house's AuctionHouse.dbc row. The port uses DEPOSIT_PERCENT=15 and CUT_PERCENT=5 for all three pools. The shipped DBC has (deposit, cut) = (5, 5) for houses 1-6 and (25, 15) for the goblin house 7. Faction-house deposits are therefore 3x too high, and the neutral house under-charges the deposit (15 vs 25%) and takes a third of the cut (5 vs 15%).
- C++: AuctionHouseMgr.cpp GetAuctionDeposit: `deposit = SellPrice*count*(time/MIN_AUCTION_TIME); deposit = deposit * entry->depositPercent / 100.0f;`. AuctionEntry::GetAuctionCut: `auctionHouseEntry->cutPercent * bid * rate / 100`. DBCStructure.h AuctionHouseEntry {houseId, faction, depositPercent, cutPercent}, fmt "niii...".
- Rust: crates/world-core/src/auction.rs:24 `pub const DEPOSIT_PERCENT: u64 = 15;` and :27 `pub const CUT_PERCENT: u64 = 5;`, used by deposit() and cut() with no house argument. Callers: auction_state.rs:392 (sell), :60 (expiry settlement), :623 (cancel), world.rs:84857 (buyout).
- Example: Listing a 24h stack whose vendor value is 1g at Stormwind: C++ deposit = 1g x 12 x 5% = 60s, port = 1g x 12 x 15% = 1g80s. Selling a 100g item at Booty Bay: C++ cut = 15g, port cut = 5g.
- Reachability: Every auction posted, cancelled with a bid, or sold, in normal play. Measured: decoded data/dbc/AuctionHouse.dbc and both mangos-classic run/bin/dbc copies: [(1,1,5,5),(2,3,5,5),(3,4,5,5),(4,5,5,5),(5,6,5,5),(6,2,5,5),(7,369,25,15)].
- Refutation attempt: Checked that the DBC field order matches DBCStructure.h and DBCfmt.h "niiixxxxxxxxx". Grepped crates/dbc for an AuctionHouse loader: none. The prior report auction__AuctionHouseMgr.md calls 15% the faction depositPercent, which the DBC disproves. Not in BURNDOWN, the divergence register or UPSTREAM_BUGS.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): fdb60126. AuctionHouse.dbc is now loaded. Deposit and cut come from the house's row through HouseRates: 5%/5% for faction houses, 25%/15% for goblin house 7, and house 1 under two-side auctions. The auction-house actor carries the rates so the AHbot buyout pays the house cut. Auction.Deposit.Min is now applied before Rate.Auction.Deposit, as in GetAuctionDeposit. Existing deposit, cut, charged-stack and cancel tests were updated. Test: auction::tests::deposit_and_cut_come_from_the_houses_dbc_row; world::auction_state::tests::the_deposit_is_the_houses_dbc_percentage; dbc::tests::the_real_auction_house_dbc_carries_the_deposit_and_cut_percentages (ignored; real data, run green).

## F8: [mail] Taking mail items or money, deleting, returning and copying letters never checks that the player is at a mailbox [severity: major]
- Lead id: `eco-05`
- Difference: C++ starts every mailbox action with CheckMailBox(mailboxGuid): the guid must be a mailbox GameObject the player can interact with. The port's server dispatch drops the mailbox guid for take-item, take-money, mark-read, return, delete and create-text-item, so these work from anywhere in the world. Only send and list check the mailbox.
- C++: Mails/MailHandler.cpp HandleMailTakeItem / HandleMailTakeMoney / HandleMailDelete / HandleMailReturnToSender / HandleMailMarkAsRead / HandleMailCreateTextItem: each one `recv_data >> mailboxGuid; ... if (!CheckMailBox(mailboxGuid)) return;`.
- Rust: bin/vanilla-world/src/server.rs:1639-1662 passes only `action.mail_id` to map.mail_take_money / mail_take_item / mail_mark_read / mail_return / mail_delete / mail_create_text_item. world/mail_ops.rs mail_take_money (:529), mail_take_item (:558), mail_delete (:825), mail_return (:848) and mail_create_text_item (:747) have no valid_mailbox call. valid_mailbox is only called in send_mail and get_mail_list.
- Example: A modified client or packet tool, standing in a dungeon or in combat, sends CMSG_MAIL_TAKE_ITEM {mailbox: 0, mail_id: N} and gets the attachment (or COD item, or gold) without a mailbox. C++ silently drops it.
- Reachability: Needs a crafted packet or a client that sends the opcode outside the mailbox frame. The stock UI only sends from a mailbox, but this is exactly the anti-cheat gate C++ enforces, and the server is the only authority.
- Refutation attempt: Read the wire dispatch in server.rs and the MapCommand arms at world.rs:23266-23313, which carry no mailbox field. Read every mail_ops handler named above. Grepped BURNDOWN, the divergence register and M4I_AUDIT for CheckMailBox/mailbox: nothing.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21: already fixed before batch 6 by eb7081b1 (every mail opcode checks its mailbox the way CheckMailBox does); every mail MapCommand arm is guarded by mail_ops::valid_mailbox.

## F9: [mail/auction] An equipped bag can be mailed or auctioned, leaving its contents stranded in an empty bag slot [severity: major]
- Lead id: `eco-06`
- Difference: C++ Item::CanBeTraded refuses any bag that is in a bag slot (IsBagPos) or not empty. Mail and auction call it, and the C++ comment names the exploit: attach an empty equipped bag, then fill it before sending. The port's mail (attachment_refusal) and auction (auction_sell) gates only check bound, conjured, duration and wrapped. remove_traded_item then removes just the bag; its contents keep `bag = <slot 19..22>` with no container there.
- C++: Entities/Item.cpp Item::CanBeTraded: `if (IsBag() && (Player::IsBagPos(GetPos()) || !((Bag const*)this)->IsEmpty())) return false;`. MailHandler.cpp HandleSendMail: `// prevent sending bag with items (cheat: can be placed in bag after adding equipped empty bag to mail) ... if (!item->CanBeTraded()) → MAIL_ERR_MAIL_ATTACHMENT_INVALID`. AuctionHouseHandler.cpp HandleAuctionSellItem has the same check (→ AUCTION_ERR_INVENTORY/ITEM_NOT_FOUND).
- Rust: world/mail_ops.rs attachment_refusal (:51-70) and send_mail (:150), and world/auction_state.rs auction_sell (:340-465): no `container_slots`/bag-position/non-empty check. Only trade_ops::item_can_be_traded has the bag arm. trade_ops::remove_traded_item retains every item except the bag itself.
- Example: Put an empty Linen Bag (equipped in slot 19) into the mail attachment slot, fill it with items, then click Send. The port mails the bag to the recipient. The sender's items with bag=19 lose their container: the client destroys the bag, so they become unreachable phantom inventory, and they reappear in whatever bag is equipped next (possibly a smaller one). The same sequence works through Create Auction.
- Reachability: Reachable with the stock client per the C++ comment (attach the empty equipped bag first, then fill it). Mailing or auctioning an empty equipped bag also succeeds in the port where C++ refuses it.
- Refutation attempt: Read attachment_refusal, the send_mail attachment lookup (finds any item by guid, equipped included), auction_sell, and remove_traded_item. Confirmed item_can_be_traded (trade only) is the only place with the bag arm. BURNDOWN mail__MailHandler#F1 FIXED only added conjured/duration/wrapped, and entities__Item_bonding#F3 only covers the bound bit, so the bag arm is uncovered.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): 33ff3418. Mail send and auction sell now run trade_ops::item_can_be_traded, which is Item::CanBeTraded. That includes the arm refusing a bag in a bag slot or a bag that still holds items. Test: world::mail_ops::tests::an_equipped_bag_cannot_be_mailed; world::auction_state::tests::an_equipped_bag_cannot_be_auctioned.

## F10: [auction (AHbot)] When the AHbot outbids a player, that player's escrowed bid is never refunded (upstream bug mirrored) [severity: major]
- Lead id: `eco-07`
- Difference: The AHbot bid dispatcher only handles BidOutcome::Bought. On Accepted{prev_bidder, prev_bid}, where prev_bidder is a real player whose gold was taken at bid time, it sends no outbid refund mail and no notification, so the gold is destroyed. Upstream AhBot::Answer overwrites entry->bidder and entry->bid the same way without SendAuctionOutbiddedMail. That is an upstream bug, which this project fixes rather than mirrors, and it is not recorded in UPSTREAM_BUGS.md.
- C++: modules/PlayerBots/ahbot/AhBot.cpp Answer (:361-383): `entry->bidder = bidder; entry->bid = curPrice + ...; ... UPDATE auction SET buyguid, lastbid` with no refund. Compare the core AuctionEntry::UpdateBid: `if (bidder) WorldSession::SendAuctionOutbiddedMail(this);`.
- Rust: crates/playerbot-host/src/random_mgr_world.rs dispatch_ahbot_bid (:1092-1130): `let outcome = ah.bid(...)`; `if let BidOutcome::Bought {..} = outcome { settle_sale_mail }`, with Accepted ignored. playerbot/src/random_mgr/ahbot/buy.rs plan() picks listings with a non-bot `row.bidder` and sets `cur_price = row.current_bid`, so it does outbid players.
- Example: A player bids 50g on a listing. The AHbot later bids 52g on the same listing. The actor records the AHbot as bidder, and the player's 50g is gone: no 'You have been outbid' mail and no refund.
- Reachability: Only when AhBot.Enabled is on (off by default, crates/playerbot/src/config/toml.rs:549). With it on, it happens in normal play on any player-bid listing the AHbot answers.
- Refutation attempt: Read dispatch_ahbot_bid in full, plus the candidate filter in buy.rs (it excludes only bot owners and bot bidders, so player bidders are kept). Read upstream AhBot.cpp Answer: it confirms no refund there either, so this is an upstream bug. grep UPSTREAM_BUGS.md for ahbot/outbid/refund: nothing.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): 74653581. Red was a compile failure only: the host path needs a database and has no harness. New BidOutcome::displaced names the bidder to refund. dispatch_ahbot_bid now mails that bidder's escrowed bid back with the AUCTION_OUTBIDDED letter and routes the outbid popup, for a plain bid and a buyout. Upstream AhBot::Answer has the same hole; documented as 'U?? — the AHbot outbid never refunds the displaced bidder'. Test: auction_house::tests::a_displaced_high_bidder_is_named_for_the_refund.

## F11: [groups/invite] A declined invite leaves the inviter stuck in a one-member group that is never cleaned up, so nobody else can invite them [severity: major]
- Lead id: `grp-01`
- Difference: Rust creates the group and registers the inviter as a member when the invite is sent. On decline, only the invite entry is removed and the inviter stays in a 1-member group. Upstream destroys a pending group once nobody is left to accept. After a decline the inviter therefore stays 'in a group' indefinitely: invites from anyone else answer ERR_ALREADY_IN_GROUP_S, and the LFG pairing refuses them.
- C++: Groups/GroupHandler.cpp:229-248 HandleGroupDeclineOpcode -> Player::UninviteFromGroup (Entities/Player.cpp:2613-2637): when !IsCreated() and GetInviteesCount() <= 1, it calls RemoveAllInvites and deletes the group. While the group is pending the inviter only holds GetGroupInvite(), never GetGroup().
- Rust: crates/world-core/src/groups.rs GroupRegistry::invite (≈l.665-700) inserts groups[id]=Group::new(inviter) and member_of[inviter]=id before anyone accepts. GroupRegistry::decline (≈l.872-876) only does invites.remove(&invitee). No code prunes a 1-member group. apply_invite (world/group_state.rs:920) rejects a target with registry.group_id_of(target).is_some() as AlreadyInGroup, and create_lfg_party refuses any member_of key.
- Example: A invites B and B clicks Decline. C then types /invite A and gets 'A is already in a group'. This persists across A's relogs (registry state is world-wide and in memory) until A forms a real group or the server restarts. If A enters a dungeon, group_id_of(A) is Some for a group with no player_group row, so the group bind written to group_instance (FK group_instance_group_id_fkey -> player_group) has nothing to reference.
- Reachability: Every declined or timed-out party invite. The 1.12 client auto-declines when the invite popup times out, so this happens constantly in normal play.
- Refutation attempt: Read groups.rs invite/accept/decline/leave/remove/update_offline_leaders and world.rs WorldCommand::Group (16431-16550) plus take_dirty/persist. There is no removal of 1-member groups: groups.remove only happens in remove() via leave/kick. The test declining_clears_the_offer_and_names_the_leader asserts only the invitee side. Found nothing in UPSTREAM_BUGS, the divergence register or the ADRs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): 75b6d5b3. When the last pending invite is declined, GroupRegistry::decline now destroys a group that never formed (only its leader, no invites left), as Player::UninviteFromGroup does. The inviter is freed to be invited elsewhere. Test: groups::tests::the_last_decline_destroys_a_group_that_never_formed.

## F12: [groups/kick] Raid assistants cannot remove members; Rust lets only the leader kick [severity: major]
- Lead id: `grp-02`
- Difference: Upstream lets the leader or an assistant uninvite any member except the leader. Rust refuses unless the requester is the leader, so a raid assistant's 'Remove from group' does nothing.
- C++: GroupHandler.cpp:250-293/295-342: CanUninviteFromGroup (Player.cpp:19051-19064) allows IsLeader || IsAssistant, and the 'raid assistant cannot kick leader' check guards only the leader target.
- Rust: groups.rs GroupRegistry::kick (≈l.891-902): `if group.leader != requester || target == requester || !group.is_member(target) { return None; }`. The test only_the_leader_may_kick_and_not_themselves pins leader-only behaviour.
- Example: In a 40-man raid the leader promotes X to assistant (set_assistant works). X right-clicks a member and picks Uninvite. CMSG_GROUP_UNINVITE_GUID arrives, kick() returns None, and nothing happens, with no reply.
- Reachability: Any raid with an assistant: the assistant role is ported and reachable via CMSG_GROUP_ASSISTANT_LEADER.
- Refutation attempt: Followed server.rs:2619-2633 -> GroupRequest::Kick/KickByName -> handle_group_request (group_state.rs:627-641) -> registry.kick. The is_leader_or_assistant helper exists but kick does not use it. No DECISION entry found.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): cfec752e. kick() now allows the leader or an assistant (CanUninviteFromGroup), refuses only the leader as a target, and returns Result<LeaveOutcome, PartyResult>. Red was a compile failure on the new signature. Refusals are now answered with SMSG_PARTY_COMMAND_RESULT under PARTY_OP_LEAVE, and a self-kick is dropped silently. Test: groups::tests::a_raid_assistant_may_kick_anyone_but_the_leader (and updated only_the_leader_may_kick_and_not_themselves).

## F13: [groups/battleground] Leave and kick inside a battleground are not refused; players can quit or be kicked from the BG faction raid [severity: major]
- Lead id: `grp-03`
- Difference: Upstream refuses CMSG_GROUP_DISBAND and both uninvite opcodes while the requester is InBattleGround(). Rust sends Leave/Kick/KickByName for a battleground participant to the BG raid registry and carries them out. The member is then out of the faction raid until they re-enter the battleground.
- C++: GroupHandler.cpp:364-393 HandleGroupDisbandOpcode: `if (player->InBattleGround()) { SendPartyResult(PARTY_OP_INVITE, "", ERR_NOT_LEADER); return; }`. CanUninviteFromGroup (Player.cpp:19060) returns ERR_NOT_IN_GROUP when InBattleGround(), so no kick happens inside a BG.
- Rust: world/group_state.rs:159-165 GroupRequest::uses_battleground_group returns true for Leave/Kick/KickByName (the `_ => true` arm). world.rs:16432-16460 routes them to battleground_groups.registry_mut() -> registry.leave/kick with no InBattleGround gate. Its comment says the member is restored to the original group and 'the battleground itself may add them again only on a later re-entry'. ConvertToRaid is the only request that checks BG placement (group_state.rs:642-653).
- Example: In WSG the first player who entered leads the faction BG raid. They open the raid frame and remove a teammate: the teammate loses raid frames, /bg chat and raid membership for the rest of the match. A player who clicks 'Leave Party' in AB also drops out of the BG raid.
- Reachability: Every battleground match. BG raids are created per instance and faction in BattlegroundGroups::join.
- Refutation attempt: Read BattlegroundGroups (group_state.rs:265-360) and the world.rs routing. Looked for an InBattleGround equivalent in apply_removal/leave/kick and found none. The test only_current_group_operations_route_to_the_battleground_raid pins the routing but not a refusal. Not in the divergence register.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): cfec752e. Red confirmed by disabling the gate. Inside a live battleground instance, Leave is refused with PARTY_OP_INVITE/ERR_NOT_LEADER and Kick/KickByName with ERR_NOT_IN_GROUP, as in HandleGroupDisbandOpcode and CanUninviteFromGroup. Test: world::group_state::tests::leave_and_kick_are_refused_inside_a_battleground.

## F14: [groups/kill rewards] Group kill reputation is not split by the number of eligible members outside dungeons, and dead members at the corpse get none [severity: major]
- Lead id: `grp-04`
- Difference: Upstream gives each group member at reward distance RewardReputation(victim, is_dungeon ? 1.0 : 1.0/count). count is the number of alive members in range plus the tapper, and dead or at-corpse members are rewarded too. Rust gives every alive member in range the full on-kill reputation with no 1/count factor and skips dead members. Open-world group reputation grinding pays N times upstream.
- C++: Groups/Group.cpp:1486-1505 RewardGroupAtKill_helper: `pGroupGuy->RewardReputation(creatureVictim, is_dungeon ? 1.0f : 1.0f / count);` with the comment 'rewarded any alive/dead/near_corpse group member'. Player.cpp:6384-6428 multiplies donerep by rate. count comes from GetDataForXPAtKill (Group.cpp:619-645). Introduced upstream in efb987cd5 (2019).
- Rust: world.rs:66274-66314 reward_kill_reputation: recipients = killer + roster filtered by `!p.is_dead() && (in_dungeon || distance <= group_reward_distance)`, then grant_onkill_reputation(player, reward, level) for each, with no rate argument. apply_onkill_faction (66358+) -> kill_reputation_gain has no group divisor.
- Example: A 5-man party grinds Deadwood Warriors (entry 7153, +5 Timbermaw Hold, faction 576) in Felwood. Upstream each member gets 5*1/5 = 1 per kill (before the level taper). Rust gives each member 5, which is 5x the reputation.
- Reachability: 470 creature_onkill_reputation rows in vanilla. Any grouped open-world kill of one of them (Timbermaw, Cenarion Circle in Silithus, Thorium Brotherhood mobs, etc.).
- Refutation attempt: REPUTATION_SWEEP.md:156 claims 'full (un-split) reward to each at-corpse groupmate — all match'. That claim is wrong against current Group.cpp, which has divided since 2019. Checked UPSTREAM_BUGS.md, DIVERGENCE_REGISTER.md and M4I_AUDIT for an intentional decision and found none. Followed the call down to apply_onkill_faction and kill_reputation_gain, and no scaling exists.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): a9194331. Outside a dungeon, group kill reputation now pays every member in range, alive or dead, RewardReputation(victim, 1/count). count is the alive members plus the tapper, and int32(donerep*rate) truncation is kept. The solo kill path is unchanged. Test: world::tests::group_kill_reputation_is_split_by_the_alive_members_and_reaches_the_dead.

## F15: [lfg/meeting stone] The LFG queue never learns about group roster changes: disbanded groups keep matching, eat solo players and miscount members [severity: major]
- Lead id: `lfg-01`
- Difference: Upstream keeps the queued group in sync with the real group. Disband and leader-change remove it from the queue. AddMember/RemoveMember call UpdateGroup to recompute roles and playerCount. A kicked member is re-queued solo. Rust's LfgQueue has no such hooks. A disbanded or shrunk group stays queued with a stale player_count. find_role_to_group removes the matched solo player from the queue before the world layer tries add_to_group, which fails for a vanished or full group, so that player silently drops out of LFG while their UI still says queued.
- C++: Group.cpp RemoveMember (:402-470): the IsInLFG kick branch re-queues the kicked player, the leader-change branch calls RemoveGroupFromQueue, and other removals call sLFGMgr.UpdateGroup(this,false,guid). AddMember (:345-351) calls UpdateGroup(..., true). Disband (:553-559) calls RemoveGroupFromQueue. LFGQueue::UpdateGroup (LFGQueue.cpp:237-250) replaces the info and removes the group at 5.
- Rust: world/group_state.rs handle_meetingstone_request (1371-1500) is the only writer besides the matcher. rg 'lfg_queue\.' shows no call from the group leave/kick/accept/promote paths (world.rs:16431-16550, group_state.rs:589-716). lfg.rs find_role_to_group (≈l.500-548) does `self.players.remove(&player)` and player_count += 1. execute_lfg_actions FillGroup (group_state.rs:1330-1349) ignores a false add_to_group. FormGroup drops both players if create_lfg_party fails.
- Example: A 3-player party queues at the Scarlet Monastery stone, then two members leave and the group disbands. The ghost entry stays in LfgQueue. A queued solo priest is matched to it: find_role_to_group removes the priest from the queue, add_to_group(group_id) returns false (the group no longer exists), and the priest is out of the queue with no SETQUEUE update.
- Reachability: Any meeting-stone queue (GAMEOBJECT_TYPE_MEETINGSTONE objects at dungeon entrances) where the queued party changes before it fills. That is ordinary play.
- Refutation attempt: Read lfg.rs fully (add/remove/update/fill_groups/find_role_to_group/form_new_group) and every lfg_queue call site (group_state.rs:1312,1412,1430,1450,1452,1465,1481; world.rs:15280,15288,16331). Only logout removes a solo player, and nothing removes a group on disband. No decision documented.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-social @56f734b8, merged to main): cf2881be. New handle_group_request_with_lfg mirrors the IsInLFG arms of Group::AddMember, RemoveMember and Disband. Disband: queue removal plus SETQUEUE NONE to every former member. Kick: PARTY_MEMBER_REMOVED, the group leaves the queue (LEAVE_QUEUE), and the kicked member gets LOOKING_FOR_NEW_PARTY and is re-queued solo through their own map via the new MapCommand::LfgRequeue, so their talent role is used. Leave: NONE to the leaver and PARTY_MEMBER_LEFT_LFG to the party. Leader change: the group leaves the queue. Join or other changes: new LfgQueue::update_group re-reads roles and count, and the group completes at five. A joiner leaves their own solo queue. update_group keeps team, area and timer; upstream overwrites them with uninitialized fields, documented as 'U?? — the LFG roster update overwrites a queued group's area and team'. Test: world::group_state::tests::{leaving_and_disbanding_keep_the_lfg_queue_in_step, a_kick_or_a_leader_change_takes_the_party_out_of_the_queue, an_accepted_invite_joins_the_queued_party}; lfg::tests::a_roster_change_updates_the_queued_group.

## F16: [Chat / text emotes] CMSG_TEXT_EMOTE skips the alive/PREVENT_ANIM gate, the mute check, the EmotesText validation and the ANIM_CANCELS interrupt [severity: minor]
- Lead id: `chat-04`
- Difference: C++ refuses text emotes from dead units or units with UNIT_FLAG_PREVENT_ANIM, refuses them while muted (LANG_WAIT_BEFORE_SPEAKING), and returns without sending anything for an id not in EmotesText.dbc. Otherwise it interrupts ANIM_CANCELS channels and auras. Rust broadcasts SMSG_TEXT_EMOTE unconditionally and never interrupts.
- C++: ChatHandler.cpp HandleTextEmoteOpcode: `if (!IsAlive() || HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PREVENT_ANIM)) return; if (!CanSpeak()) {SendNotification(LANG_WAIT_BEFORE_SPEAKING..); return;} EmotesTextEntry const* em = LookupEntry(textEmote); if (!em) return; ... default: InterruptSpellsAndAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ANIM_CANCELS); HandleEmote(emoteId);`. vmangos ChatHandler.cpp:711-731 matches.
- Rust: server.rs:1578 TextEmote -> map.text_emote with no mute check (the mute and flood gate sits only on MessageChat). world.rs:22664 -> world.rs player_text_emote (~:63140): no is_alive or unit-flag check, SMSG_TEXT_EMOTE is sent before the dbc lookup, and there is no break_spell_channel or interrupt_auras(ANIM_CANCELS). By contrast, client_emote (world.rs:79763) does run client_emote_admitted and the ANIM_CANCELS interrupt.
- Example: A GM-muted player keeps using /rude <target> and /spit, and everyone in range sees them. A ghost can /dance. A priest channelling Mind Control (ChannelInterruptFlags include 0x20) types /wave and keeps the channel, where C++ breaks it.
- Reachability: Any player using standard emotes while dead or muted, or while channelling one of the 119 spells whose ChannelInterruptFlags has bit 0x20 (measured in vanilla.spell_template, e.g. 605 Mind Control, 126 Eye of Kilrogg, 1002 Eyes of the Beast).
- Refutation attempt: Read player_text_emote in full and the MapCommand::TextEmote arm (world.rs:22664). The only other code is the plugin hook. Read the server.rs TextEmote arm (:1578): no mute_until check. Confirmed client_emote has the gate, so the omission is specific to the text-emote path.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: CMSG_TEXT_EMOTE now applies the alive/PREVENT_ANIM gate, the mute check, EmotesText validation and the ANIM_CANCELS interrupt. Commit fccf35c1 is a companion fix: the CanSpeak refusal now uses LANG_WAIT_BEFORE_SPEAKING. Test: tests in commit 6762b983 (text-emote gate); re-verified green in the full workspace nextest run this session.

## F17: [Chat / whisper] Whisper to a player who ignores you is silently dropped, and the whisper restriction (.wr) excludes group members and replies 'player not found' [severity: minor]
- Lead id: `chat-05`
- Difference: Classic C++ has no server-side ignore check on whispers. The line is delivered, the whisperer gets the WHISPER_INFORM echo, and the ignoring client answers CMSG_CHAT_IGNORED, which produces 'X is ignoring you'. Rust drops the whisper with no echo and no notice. For .wr, C++ isAllowedWhisperFrom admits friends, guild AND group members, exempts GM mode (not account tier), and tells the sender '%s did not receive your message because they are currently restricting whispers to their friends, guild, and group.' Rust omits group members and sends SMSG_CHAT_PLAYER_NOT_FOUND. C++ also turns accept_whispers back on when the sender whispers (LANG_COMMAND_WHISPERON); Rust does not.
- C++: ChatHandler.cpp CHAT_MSG_WHISPER case: `if (player->isEnabledWhisperRestriction()) { if (!GetPlayer()->IsGameMaster() && !player->isAllowedWhisperFrom(..)) { PSendSysMessage("%s did not receive your message because they are currently restricting whispers to their friends, guild, and group."..); return; } }`. Player.cpp:2595 isAllowedWhisperFrom covers friend, group IsMember, and guild. Player.cpp:16601 Player::Whisper has no HasIgnore and does `if (!isAcceptWhispers()) { SetAcceptWhispers(true); SendSysMessage(LANG_COMMAND_WHISPERON); }`. vmangos also has no server-side ignore drop.
- Rust: crates/world-core/src/world/chat_state.rs:660 route_whisper: `if receiver.ignores.contains(&from) { return; }` returns with no inform. Then `if !sender.is_gm() { let is_contact = receiver.friends.contains(&from) || (receiver.guild_id != 0 && receiver.guild_id == sender.guild_id); if !receiver.accept_whispers || (receiver.whisper_restriction && !is_contact) { return not_found(); } }`. Group membership is not considered (the code comment admits it), and the sender's accept_whispers is never re-enabled.
- Example: A has `.wr on` (SEC_PLAYER command) and is grouped with B, who is not a friend or guildmate. B whispers A. C++ delivers it. Rust tells B 'No player named A is currently playing.' Separately, C whispers D, who ignores C. C++: C sees 'To D: hi' then 'D is ignoring you.' Rust: C sees nothing at all.
- Reachability: Every whisper to an ignorer (normal play). .wr is a player-tier command (commands.rs:83 row("wr", security::PLAYER)).
- Refutation attempt: Read route_whisper end to end and the MapCommand::Whisper arm (world.rs:22545-22585). No group lookup and no accept-whispers re-enable exist. HandleChatIgnoredOpcode is ported (world.rs:16395), but it can never fire for whispers because the server drops the line before the receiving client sees it. Not in BURNDOWN (grep 'whisper restrict' and 'wr') or DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: whispers to an ignoring player are no longer dropped silently, .wr has its group-member arm and the matching notice, and whisper-on is handled. Test: tests in commit 257b1e41; re-verified green in the full workspace run.

## F18: [GM commands / chat routing] World-routed GM commands (.kick, .mute, .unmute, .announce, .notify, .scourge, .gm ingame/list, .saveall) do nothing when typed in whisper, party, raid or guild chat [severity: minor]
- Lead id: `chat-06`
- Difference: C++ runs ChatHandler::ParseCommands in every chat case (WHISPER, PARTY, GUILD, OFFICER, RAID, RAID_LEADER), so a GM can type .mute X 10 in any chat box. Rust intercepts the world-wide commands only in the SAY/YELL/EMOTE arm of handle_chat. Typed elsewhere, they reach the map-side gm_command, which answers 'That command is handled by the world router.' and does nothing.
- C++: ChatHandler.cpp: each of the WHISPER, PARTY, GUILD, OFFICER, RAID and RAID_LEADER cases calls `if (ChatHandler(this).ParseCommands(msg.c_str())) break;`.
- Rust: server.rs:1092-1167: world-wide commands are matched only under `chat_wire::CHAT_MSG_SAY | CHAT_MSG_YELL | CHAT_MSG_EMOTE`. Whisper, party and guild go to world.rs:22564/22592/22621 try_gm_chat_command -> gm_state::gm_command -> world.rs:70812 `GmCommand::Kick | Notify | Mute | Unmute | GmIngame | GmList => gm_reply("That command is handled by the world router.")`, plus :70755 Announce and Scourge.
- Example: A moderator replies to a spammer's whisper by typing `.mute Spammer 30` in the whisper box. C++ mutes the account. Rust replies 'That command is handled by the world router.' and the spammer stays unmuted.
- Reachability: GM-only; any world-routed command typed outside say, yell or emote.
- Refutation attempt: Read handle_chat (server.rs:1079-1265) and the three map arms that call try_gm_chat_command. None forwards to world.kick_by_name, world.mute_account, etc. The arms at world.rs:70755/70812 explicitly say 'reaching this arm means the routing missed'. ADR 0010 deprecates only the player .account commands, not .kick/.mute in chat.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: world-routed GM commands now run when typed in whisper, party, raid or guild chat. Test: tests in commit bf45d93f; re-verified green.

## F19: [Chat / language] Guild and officer chat keep the typed language instead of LANG_UNIVERSAL, and non-say chat skips the language/skill validation [severity: minor]
- Lead id: `chat-07`
- Difference: C++ validates the language (GetLanguageDescByID plus the HasSkill check) for every chat type before the switch, and sends guild and officer lines as LANG_UNIVERSAL (or LANG_ADDON). Rust validates the language only in player_chat (say/yell/emote). Guild and officer lines go out in whatever language the client sent, and party, guild, whisper and channel lines in an unknown or unlearned language are not refused.
- C++: ChatHandler.cpp top of HandleMessagechatOpcode: `LanguageDesc const* langDesc = GetLanguageDescByID(lang); if (!langDesc) {SendNotification(LANG_UNKNOWN_LANGUAGE); return;} if (langDesc->skill_id != 0 && !_player->HasSkill(...)) {..LANG_NOT_LEARNED_LANGUAGE; return;}`. GUILD and OFFICER cases: `guild->BroadcastToGuild(this, msg, lang == LANG_ADDON ? LANG_ADDON : LANG_UNIVERSAL)`. vmangos:498/508 match.
- Rust: world.rs:63022 player_chat runs chat::language_skill for say/yell/emote only. world.rs:22621 MapCommand::GuildChat -> GuildRequest::Chat { language } -> guild_state.rs:715 fan_guild_chat, which writes `speaker.line(language, message, tag)` with the raw client language. group_state.rs:1064 and the chat_state.rs:422 channel Say also use the raw language with no validation.
- Example: A Night Elf whose chat language is set to Darnassian types in guild chat. C++: Human guildmates read it (universal). Rust: they see Darnassian gibberish. A modified client can also send party or channel lines in a language the character never learned.
- Reachability: Guild chat with a racial language selected (normal, if uncommon); the validation gap only matters to crafted packets.
- Refutation attempt: Followed GuildChat from server.rs:1255 to fan_guild_chat. The language is never rewritten. screen_chat_line and language_skill have no other callers (rg check_chat_message|screen_chat_line shows world.rs:62997 only).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: language and skill validation now runs for every chat type, and guild and officer lines are sent as LANG_UNIVERSAL. Test: tests in commit 3402aabf; re-verified green.

## F20: [Chat / raid & battleground chat] Raid chat has no raid-group gate, RAID_LEADER is collapsed into plain RAID with no leader check, and BG chat outside a BG goes to the party [severity: minor]
- Lead id: `chat-08`
- Difference: C++ drops CHAT_MSG_RAID when the group is not a raid, sends CHAT_MSG_RAID_LEADER only from the raid leader and with that chat type, and requires IsBattleGroup() for BATTLEGROUND and BATTLEGROUND_LEADER. Rust maps RAID_LEADER to GroupChatKind::Raid (re-emitted as CHAT_MSG_RAID, no leader check). fan_group_chat never checks group.kind for Raid. A Battleground line from a player who is not in a BG raid is fanned to their ordinary party.
- C++: ChatHandler.cpp CHAT_MSG_RAID: `if (!group || !group->IsRaidGroup()) return;`. CHAT_MSG_RAID_LEADER: `if (!group || !group->IsRaidGroup() || !group->IsLeader(..)) return; BuildChatPacket(data, CHAT_MSG_RAID_LEADER, ...)`. CHAT_MSG_BATTLEGROUND: `if (!group || !group->IsBattleGroup()) return;`.
- Rust: server.rs:1224-1231 `CHAT_MSG_RAID | CHAT_MSG_RAID_LEADER => map.group_chat(.., GroupChatKind::Raid, ..)`. group_state.rs:979 fan_group_chat checks only the BattlegroundLeader leader and the RaidWarning privileges. world.rs:16433 sends Battleground kinds to the normal registry when `!battleground_groups.contains(player)`.
- Example: The raid leader's lines are sent as [Raid] instead of the client's [Raid Leader] rendering. A crafted /raid in a 5-man party is delivered where C++ drops it.
- Reachability: RAID_LEADER: every leader line, if the 1.12 client sends that type (both oracles handle it as an inbound type). The other gates only matter to crafted packets.
- Refutation attempt: Read fan_group_chat in full and the WorldCommand::Group routing. No group.kind check exists for Raid, and there is no RaidLeader kind in GroupChatKind (group_state.rs:41-51).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: raid chat requires a raid, RAID_LEADER is its own type and only the leader can use it, and BG chat outside a battleground goes nowhere. Test: raid_chat_is_raid_only_and_raid_leader_is_the_leaders_own_type (group_state.rs) + commit e738e989; re-verified green.

## F21: [guilds/petition] Joining a guild does not remove the player's signatures on other charters, so a guild can be founded with fewer members than the signature minimum [severity: minor]
- Lead id: `eco-08`
- Difference: C++ Guild::AddMember calls Player::RemovePetitionsAndSigns for every joining player, deleting their signatures on other charters and their own charters. The port only does this on character deletion. A player who signed two charters keeps counting toward the second one after joining the first. When the second is turned in, the port counts the raw signature rows (passing NEED_MORE_SIGNATURES), but registry.add_member then silently skips the already-guilded signer.
- C++: Guilds/Guild.cpp Guild::AddMember: `Player::RemovePetitionsAndSigns(plGuid);` before inserting the member. Player.cpp:16980 deletes petition_sign rows by playerguid and petitions and signs by ownerguid.
- Rust: crates/world-core/src/guilds.rs add_member (:464) has no petition cleanup. Grep shows remove_petitions_and_signs is called only from character deletion (world.rs:20934, deleted_characters.rs:1044). world/petition_ops.rs petition_turn_in counts `signers.len()` from the DB. guild_state.rs create_guild_from_petition skips signers whose add_member returns Err.
- Example: Nine friends sign charter A and charter B. A is turned in and all nine join guild A. B's owner turns in B: the port still sees 9 signatures, creates guild B with only its leader, and sends PETITION_TURN_OK. C++ would have deleted the nine signatures when they joined A and answered NEED_MORE_SIGNATURES.
- Reachability: Normal play, whenever someone signs more than one charter. Also via /ginvite accept after signing a charter.
- Refutation attempt: Grepped crates and bin for RemovePetitionsAndSigns, remove_petitions and petitions_and_signs: only the delete-character path. Read GuildRequest::Accept, create_guild_from_petition and petition_turn_in. The signer-side in_guild gate in petition_sign only blocks signing after joining, not join-after-sign.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: joining a guild now removes the joiner's charters and their signatures on other charters. Test: tests in commit b12cb1a8; re-verified green.

## F22: [mail] Taking a mailed item does not merge onto existing partial stacks, so it fails with 'inventory full' where C++ succeeds [severity: minor]
- Lead id: `eco-09`
- Difference: C++ checks HandleMailTakeItem with CanStoreItem(NULL_BAG, NULL_SLOT, it), which tops up existing partial stacks. The port only looks for an empty slot (first_free_slot), so a stack that would fit onto a partial stack is refused with EQUIP_ERR INVENTORY_FULL when the bags are full.
- C++: MailHandler.cpp HandleMailTakeItem: `InventoryResult msg = _player->CanStoreItem(NULL_BAG, NULL_SLOT, dest, it, bagSlot, false); if (msg == EQUIP_ERR_OK) ... MoveItemToInventory(dest, it, true)` (a merge-aware plan).
- Rust: world/mail_ops.rs mail_take_item (:558): `let Some((bag, slot)) = world.first_free_slot(player_guid) else { return refuse(world, inventory::fail::INVENTORY_FULL); };` then entities::attach_mail_item always places a fresh slot.
- Example: Bags full, holding Copper Ore x10 (stack 20). Taking a mailed Copper Ore x5 gives 'Inventory is full' in the port; C++ merges it to 15.
- Reachability: Normal play with full bags, for example collecting auction purchases of an item the player already holds.
- Refutation attempt: Read mail_take_item fully and first_free_slot_in. There is no stack-plan call (unlike world.rs store_new_item_plan used elsewhere). No overlapping BURNDOWN row (DEEP_W0#F10 covers wrong-bag store errors, a different path).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: a taken mail attachment tops up existing partial stacks before it needs a free slot. Test: tests in commit 315bfddd; re-verified green.

## F23: [mail] A returned mail with an item is always held for the delivery delay, even between characters on the same account [severity: minor]
- Lead id: `eco-10`
- Difference: C++ SendReturnToSender applies MailDeliveryDelay only when the item goes to a different account (`needItemDelay = sender_acc != rc_account`). The port delays every returned mail that carries an item.
- C++: Mails/Mail.cpp MailDraft::SendReturnToSender: `needItemDelay = sender_acc != rc_account; ... uint32 deliver_delay = needItemDelay ? MAIL_DELIVERY_DELAY : 0;`.
- Rust: world/mail_ops.rs mail_return (:869-874): `let deliver_time = now + if row.item_guid.is_some() { mail_delivery_delay } else { 0 };` with no account comparison.
- Example: Alt A mails a bag to alt B on the same account, and B clicks Return. C++ delivers it back instantly; the port holds it for MailDeliveryDelay (1 h by default).
- Reachability: Normal play, returning item mail between characters on one account.
- Refutation attempt: Read mail_return fully. No account lookup for either party, and there is no other caller.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: a returned item mail is delayed only when it crosses accounts, and the upstream online-sender bug is fixed rather than copied. This session added a clippy fix commit (backticks around UPSTREAM_BUGS.md in the doc comment). Test: tests in commit 5a45889c; re-verified green. Follow-up ae7987f9 fixes a clippy doc_markdown error that this commit introduced..

## F24: [GM commands / .dismount (SEC_PLAYER)] .dismount skips the mounted/taxi checks and only zeroes the display field, leaving the mount aura (and its speed) active [severity: minor]
- Lead id: `gm-01`
- Difference: C++ HandleDismountCommand refuses when the player is not mounted (LANG_CHAR_NON_MOUNTED) or on a taxi (LANG_YOU_IN_FLIGHT), then calls Unmount() and RemoveSpellsCausingAura(SPELL_AURA_MOUNTED). Rust runs set_custom_mount(player, 0). That broadcasts UNIT_FIELD_MOUNTDISPLAYID=0 (also mid-taxi) and clears the custom display, but never removes the AURA_MOUNTED aura or fires the DISMOUNT interrupts.
- C++: Chat/Level0.cpp:111-133 HandleDismountCommand: `if (!player->IsMounted()) {LANG_CHAR_NON_MOUNTED; return false;} if (player->IsTaxiFlying()) {LANG_YOU_IN_FLIGHT; return false;} player->Unmount(); player->RemoveSpellsCausingAura(SPELL_AURA_MOUNTED);`.
- Rust: world.rs:71015 `GmCommand::Dismount => self.set_custom_mount(player_guid, 0)`. world.rs:50137 set_custom_mount only edits custom_mount_display and broadcasts the field. There is no purge_mount_interrupts(false) and no mount-aura removal (compare current_mount_display at :50169, which rebuilds the display from the live aura).
- Example: A player on a spell mount types .dismount. The model drops to foot, but the mount aura and its 60% speed stay. The mount reappears on the next field rebuild. Typed on a flight-master gryphon, the gryphon model vanishes mid-flight; C++ refuses.
- Reachability: .dismount is SEC_PLAYER (commands.rs row("dismount", PLAYER)), so any player can type it.
- Refutation attempt: Read the Dismount arm and set_custom_mount. There is no taxi_flights or mounted check and no aura removal on this path. The parse side adds no gate either.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Done in an earlier session: .dismount checks that the player is mounted and not on a taxi, and removes the mount aura and its speed. Test: tests in commit d3efe389; re-verified green.

## F25: [groups/assistant] Assistant can be granted in a 5-man party, which unlocks invite, ready-check and icon rights there [severity: minor]
- Lead id: `grp-05`
- Difference: Group::SetAssistant is a no-op unless the group is a raid. Rust sets the assistant bit in a party too, and is_leader_or_assistant then grants that member leader-only actions (inviting, starting a ready check, setting raid icons).
- C++: Groups/Group.h:224-229 SetAssistant: `if (!IsRaidGroup()) return;`. GroupHandler.cpp:527-545 is a leader-only gate.
- Rust: groups.rs GroupRegistry::set_assistant (≈l.1024-1042) checks only `group.leader != requester`, with no kind == Raid check. It is called from group_state.rs:701-704.
- Example: A party leader sends CMSG_GROUP_ASSISTANT_LEADER for a party member (e.g. /script PromoteToAssistant("party1")). That member can then invite new players and place raid icons, which upstream refuses.
- Reachability: Needs a scripted or addon call because the stock UI only offers it in raids. Rare.
- Refutation attempt: Read set_assistant and is_leader_or_assistant. Found no raid gate on either side of the call.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): GroupRegistry::set_assistant now refuses non-raid groups, matching Group::SetAssistant's IsRaidGroup gate. Test: groups::tests::assistant_cannot_be_granted_in_a_party.

## F26: [groups/leader] Leadership can be handed to an offline member [severity: minor]
- Lead id: `grp-06`
- Difference: HandleGroupSetLeaderOpcode requires the target to be online (sObjectMgr.GetPlayer) and in the same group. Rust promote() accepts any roster member, online or not, so the group can end up with an offline leader until the offline-leader sweep hands leadership back.
- C++: GroupHandler.cpp:344-362: `Player* player = sObjectMgr.GetPlayer(guid); if (!player || !group->IsLeader(...) || player->GetGroup() != group) return;`
- Rust: groups.rs GroupRegistry::promote (≈l.957-970) uses group.set_leader(target), which only checks is_member. apply_promotion (group_state.rs:949-970) has no online check.
- Example: The leader right-clicks an offline member's frame and promotes them. The party is leaderless (nobody can invite or set loot) for Group.OfflineLeaderDelay.
- Reachability: The client UI offers Promote on offline party members.
- Refutation attempt: Checked apply_promotion and promote. The `online` map is available but not consulted.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): promote() now takes an is_online predicate; apply_promotion passes the live directory, so leadership can only go to an online member (sObjectMgr.GetPlayer). Test: groups::tests::leadership_is_never_handed_to_an_offline_member, world::group_state::tests::an_offline_member_cannot_be_promoted.

## F27: [groups/handlers] Several group handlers drop upstream's SMSG_PARTY_COMMAND_RESULT replies and the uninvite-pending-invitee branch [severity: minor]
- Lead id: `grp-07`
- Difference: Upstream sends PARTY_OP_LEAVE OK on leave (HandleGroupDisband), PARTY_OP_INVITE OK on raid convert, ERR_NOT_LEADER when kicking the leader, and ERR_TARGET_NOT_IN_GROUP_S when the name or guid is not found. It also cancels a pending invitee through uninvite (grp->GetInvited -> UninviteFromGroup). Rust sends none of these replies, and kick() returns None for a pending invitee, so a leader cannot cancel an outstanding invite.
- C++: GroupHandler.cpp:250-293 and 295-342 (GetInvited -> UninviteFromGroup, then ERR_TARGET_NOT_IN_GROUP_S), 380-392 (PARTY_OP_LEAVE OK), 487 (PARTY_OP_INVITE OK before ConvertToRaid).
- Rust: group_state.rs:619-656 Leave/Kick/KickByName/ConvertToRaid arms send no party_command_result. groups.rs kick requires is_member(target).
- Example: /kick Bob where Bob has a pending invite: nothing happens (upstream withdraws the invite). Typing /uninvite Nobody gives no 'Nobody is not in your party' line.
- Reachability: Common UI actions; the effect is cosmetic or feedback only, except the invite cancel.
- Refutation attempt: Read apply_removal (group_state.rs:1085-1135). It sends only SMSG_GROUP_UNINVITE to the kicked member and the cleared list, with no PARTY_OP_LEAVE result.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Leave now answers PARTY_OP_LEAVE OK with the leaver's name, and raid convert answers PARTY_OP_INVITE OK. Uninvite by guid or by name withdraws a pending invite (GetInvited -> UninviteFromGroup) before falling back to ERR_TARGET_NOT_IN_GROUP_S. A pending invitee's leave now gets the battleground answer, and a disbanded group drops its outstanding invites (Disband -> RemoveAllInvites). The not-leader and not-found refusals were already present at this HEAD. Test: world::group_state::tests::leaving_and_converting_answer_ok, uninvite_withdraws_a_pending_invite; groups::tests::the_leader_withdraws_a_pending_invite, a_dissolved_group_drops_its_pending_invites.

## F28: [groups/raid icons] Raid target icons are not cleared when a member joins a non-raid party [severity: minor]
- Lead id: `grp-08`
- Difference: Group::_addMember clears all eight target icons whenever a member is added to a non-raid group. Rust's markers map is touched only by set_marker, so party icons survive roster changes.
- C++: Groups/Group.cpp _addMember (:895-899): `if (!IsRaidGroup()) for (auto& m_targetIcon : m_targetIcons) m_targetIcon.Clear();`
- Rust: groups.rs accept (≈l.765-781) and add_to_group (≈l.737-762) do not touch self.markers, and the disband path in remove() does not drop them either.
- Example: A 3-man party marks Skull on a mob. A 4th member accepts. Upstream clears the icon set, while Rust keeps it and the newcomer's 0xFF query returns the stale skull.
- Reachability: Any party invite while icons are set.
- Refutation attempt: Grepped every `markers` use in groups.rs: set_marker/markers only.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): accept and add_to_group clear the target icons when someone joins a non-raid group (Group::_addMember). Disbanding also drops the group's icons. Test: groups::tests::a_member_joining_a_party_clears_its_target_icons.

## F29: [social] Friend online status ignores the GM-visibility and cross-faction gates [severity: minor]
- Lead id: `soc-01`
- Difference: Upstream reports a friend as online only if the viewer is staff, or the friend is same-team (or AllowTwoSide.WhoList) with security <= GM.InWhoList.Level, and the friend IsVisibleGloballyFor the viewer. The same gate controls who receives login/logout broadcasts. Rust reports and broadcasts online status, zone and level for every online contact.
- C++: Social/SocialMgr.cpp:186-221 GetFriendInfo and :250-275 BroadcastToFriendListers. MiscHandler.cpp:473-477: FRIEND_ADDED_ONLINE only when IsVisibleGloballyFor.
- Rust: world/social_state.rs friend_status (≈l.700-720) maps any Some(contact) to ONLINE/AFK/DND. fan_friend_status (741-752) sends to every online lister. social_add_known reports ADDED_ONLINE for any online target.
- Example: A player friends a GM character (gm_level above GM.InWhoList.Level, hidden from /who). The friend pane shows the GM online with zone and level, and the player gets a 'X has come online' line at each GM login.
- Reachability: Needs a GM account or a cross-faction friend entry; character_social currently has 0 rows, so impact is low.
- Refutation attempt: Read social_state.rs add, list and broadcast paths. respond_who has the GM and faction gate, but the friend paths do not.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.

# Coverage

- find:chat: 18 checked-faithful items, 9 not covered (raw JSON)
- find:eco: 16 checked-faithful items, 10 not covered (raw JSON)
- find:grp: 15 checked-faithful items, 10 not covered (raw JSON)
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-social @e089b028, merged to main): Friend list, add result and login/logout broadcasts now share one gate (GetFriendInfo / BroadcastToFriendListers): GM viewer, or same faction / AllowTwoSide.WhoList within GM.InWhoList.Level, plus IsVisibleGloballyFor. ADDED_ONLINE requires global visibility, and a block refused by the gate is sent as all zeros. The logout OFFLINE fan now runs before the player is removed from the directory. Test: world::social_state::tests::a_friends_online_status_honours_the_who_list_and_visibility_gates, the_presence_broadcast_skips_listers_who_may_not_see_the_player (red confirmed by mutating the gate).
