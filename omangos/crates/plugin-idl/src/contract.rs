//! The mangos plugin contract, expressed in the [`crate::model`] data model.
//!
//! [`v1`] is the tier-1 de-risking surface from the design (Player, Item, gossip, lifecycle —
//! the boost-plugin's reach). It is the source of truth the WIT, SDK, and docs are generated
//! from. Later tiers (Unit/Creature, Map/Group/Guild, `BattleGround`/…) extend this value; they
//! do not introduce a second contract.

use crate::model::{
    Contract, Enum, Field, Func, IdlType, Interface, Param, Record, Resource, Scope, Use, Variant,
    VariantCase, World,
};

/// Shorthand for a unit variant case with a doc comment.
fn case(name: &'static str, doc: Option<&'static str>) -> VariantCase {
    VariantCase {
        name,
        payload: None,
        doc,
    }
}

/// Shorthand for a payload-carrying variant case.
fn case_with(name: &'static str, payload: IdlType, doc: Option<&'static str>) -> VariantCase {
    VariantCase {
        name,
        payload: Some(payload),
        doc,
    }
}

/// The `game-types` interface: the shared records, enums, variants, and the `player`/`item`
/// resources.
#[expect(
    clippy::too_many_lines,
    reason = "declarative type list; grows with the contract"
)]
fn game_types() -> Interface {
    let position = Record {
        name: "position",
        doc: None,
        fields: vec![
            Field::new("map", IdlType::U32),
            Field::new("x", IdlType::F32),
            Field::new("y", IdlType::F32),
            Field::new("z", IdlType::F32),
            Field::new("o", IdlType::F32),
        ],
    };

    let player_event_kind = Enum {
        name: "player-event-kind",
        doc: Some(
            "Broadcast player events. Commands are NOT here — they are keyed by verb, see the \
             registration variant.",
        ),
        cases: vec![
            "on-login",
            "on-logout",
            "on-learn-spell",
            "on-level-change",
            "on-text-emote",
            "on-update-zone",
            "on-kill-creature",
            "on-kill-player",
            "on-killed-by-creature",
            "on-enter-combat",
            "on-leave-combat",
            "on-resurrect",
            "on-repop",
            "on-save",
            "on-loot-item",
            "on-loot-money",
            "on-equip",
            "on-quest-abandon",
            "on-quest-status-changed",
            "on-duel-request",
            "on-duel-start",
            "on-duel-end",
            "on-discover-area",
            "on-whisper",
            "on-group-chat",
            "on-guild-chat",
            "on-channel-chat",
            "on-first-login",
            "on-can-use-item",
            "on-reputation-change",
            "on-skill-change",
            "on-talents-change",
            "on-talents-reset",
            "on-money-change",
            "on-chat",
            "on-send-mail",
            "on-trade-init",
            "on-trade-accept",
            "on-spell-cast",
            "on-give-xp",
            "on-environmental-death",
            "on-map-player-enter",
            "on-map-player-leave",
            // Appended, never reordered: these are the registration keys the host matches on, so an
            // insertion in the middle would silently re-point every later case.
            "on-modify-money",
            "on-modify-skill-gain",
            "on-modify-reputation",
            "on-modify-honor",
            "on-death",
            "on-can-trade",
            "on-can-send-mail",
            "on-can-take-mail-item",
            "on-can-auction",
            "on-can-resurrect",
            "on-addon-message",
        ],
    };

    let registration = Variant {
        name: "registration",
        doc: Some(
            "Parameterized registration. Gossip and commands are keyed (exclusive-ownership) \
             routes; player-events are broadcast routes.",
        ),
        cases: vec![
            case_with("player-event", IdlType::Named("player-event-kind"), None),
            case_with(
                "command",
                IdlType::String,
                Some("slash-command verb (exclusive route)"),
            ),
            case(
                "any-command",
                Some("Eluna OnCommand parity: every command; capability-gated"),
            ),
            case_with(
                "creature-gossip",
                IdlType::U32,
                Some("creature entry (exclusive)"),
            ),
            case_with("player-gossip", IdlType::U32, Some("menu id (exclusive)")),
            case_with(
                "creature-event",
                IdlType::Named("creature-event-key"),
                Some("a creature entry's keyed event (broadcast among registrants of that entry)"),
            ),
            case_with(
                "game-object-event",
                IdlType::Named("game-object-event-key"),
                Some(
                    "a gameobject entry's keyed event (broadcast among registrants of that entry)",
                ),
            ),
            case_with(
                "item-event",
                IdlType::Named("item-event-key"),
                Some("an item entry's keyed event (broadcast among registrants of that entry)"),
            ),
            case_with(
                "spell-event",
                IdlType::Named("spell-event-key"),
                Some("a spell id's keyed event (broadcast among registrants of that spell)"),
            ),
            case_with(
                "server-event",
                IdlType::Named("server-event-kind"),
                Some(
                    "a broadcast server event (no subject entity), e.g. the per-tick world update",
                ),
            ),
        ],
    };

    let gossip_item = Record {
        name: "gossip-item",
        doc: None,
        fields: vec![
            Field::new("icon", IdlType::U8),
            Field::new("text", IdlType::String),
            Field::new("sender", IdlType::U32),
            Field::new("action", IdlType::U32),
        ],
    };

    let gossip_source = Variant {
        name: "gossip-source",
        doc: None,
        cases: vec![
            case_with("creature", IdlType::U64, Some("guid of the npc")),
            case(
                "self-menu",
                Some("player gossip (e.g. opened via a chat command)"),
            ),
        ],
    };

    let stale = Enum {
        name: "stale",
        doc: Some("An item handle referenced an object that no longer exists."),
        cases: vec!["gone"],
    };

    let quest_status_change = Enum {
        name: "quest-status-change",
        doc: Some(
            "How a quest's status changed, for the on-quest-status-changed player event: taken \
             into the log, objectives met, or turned in for a reward.",
        ),
        cases: vec!["accepted", "completed", "rewarded"],
    };

    let duel_end_type = Enum {
        name: "duel-end-type",
        doc: Some(
            "How a duel ended, for the on-duel-end player event: a knockout/forfeit win, a flee \
             out of bounds, or an interruption before a winner was decided.",
        ),
        cases: vec!["won", "fled", "interrupted"],
    };

    let chat_kind = Enum {
        name: "chat-kind",
        doc: Some("The kind of spoken chat line, for the on-chat player event."),
        cases: vec!["say", "yell", "emote"],
    };

    // The reason enums for the amount-modifying hooks. Each case is a real, distinct call site in
    // the core — a case no site fires would be a placeholder, and a case added later is a breaking
    // change for a guest that matches exhaustively, so these are derived from the call sites rather
    // than from what seems plausible.
    let xp_source = Enum {
        name: "xp-source",
        doc: Some(
            "Where an experience award came from, for on-give-xp. A hunter pet's share derives \
             from the (already modified) kill award and raises no separate event, so there is no \
             `pet` case.",
        ),
        cases: vec!["kill", "quest", "exploration"],
    };

    let money_source = Enum {
        name: "money-source",
        doc: Some(
            "Which reward paid the copper, for on-modify-money. Only reward paths are routed here: \
             a charge (a vendor purchase, a repair, a quest's required money) and a transfer the \
             player already owned (taking money out of a mail, a completed trade) are not rewards \
             and never fire the hook.",
        ),
        cases: vec!["loot-coin", "quest-reward"],
    };

    let skill_source = Enum {
        name: "skill-source",
        doc: Some(
            "Which skill-up rolled, for on-modify-skill-gain: a crafted recipe, a gathered node \
             (mining/herbalism/skinning/lockpicking), a weapon swing, or a blow taken on defense.",
        ),
        cases: vec!["crafting", "gathering", "weapon", "defense"],
    };

    let reputation_source = Enum {
        name: "reputation-source",
        doc: Some(
            "Which path earned the standing, for on-modify-reputation. Absolute sets (a GM's \
             `.modify rep`, a plugin's own set-reputations, the bot factory) are not gains and \
             never fire the hook — otherwise a plugin's multiplier would overshoot a value the \
             operator asked for exactly.",
        ),
        cases: vec!["kill", "quest", "spell", "battleground", "script"],
    };

    let honor_source = Enum {
        name: "honor-source",
        doc: Some(
            "Which path earned the contribution points, for on-modify-honor. Note that the \
             server's Rate.Honor is applied to kill awards only, so an `objective` amount arrives \
             unscaled by config.",
        ),
        cases: vec!["pvp-kill", "dishonorable-kill", "objective"],
    };

    let death_cause = Enum {
        name: "death-cause",
        doc: Some("What killed the player, for on-death."),
        cases: vec!["creature", "player", "environment", "unknown"],
    };

    let trade_stage = Enum {
        name: "trade-stage",
        doc: Some(
            "Which point of a trade is being gated, for on-can-trade: opening the window, or the \
             Accept click that would complete it.",
        ),
        cases: vec!["initiate", "accept"],
    };

    let auction_action = Enum {
        name: "auction-action",
        doc: Some("Which auction-house interaction is being gated, for on-can-auction."),
        cases: vec![
            "open",
            "sell",
            "bid",
            "cancel",
            "browse",
            "list-owner",
            "list-bidder",
        ],
    };

    let resurrect_method = Enum {
        name: "resurrect-method",
        doc: Some(
            "How the player would return to life, for on-can-resurrect. Releasing the spirit to a \
             graveyard is NOT a resurrect and is never gated — a refused player still becomes a \
             ghost.",
        ),
        cases: vec![
            "reclaim-corpse",
            "spirit-healer",
            "accepted-offer",
            "self-res",
            "battleground",
            "dungeon-entrance",
            "gm-revive",
        ],
    };

    let addon_channel = Enum {
        name: "addon-channel",
        doc: Some(
            "The chat channel an addon frame rode in on. 1.12 has no WHISPER addon channel \
             client-side, so a client sending to the server whispers a sentinel name instead; \
             server-to-client frames are party-typed, which is what the 1.12 client reliably \
             routes to CHAT_MSG_ADDON.",
        ),
        cases: vec!["whisper", "party", "raid", "guild"],
    };

    let creature_event_kind = Enum {
        name: "creature-event-kind",
        doc: Some(
            "A keyed creature event a plugin registers for, per creature entry (mirrors the \
             keyed gossip routes).",
        ),
        cases: vec![
            "on-death",
            "on-enter-combat",
            "on-leave-combat",
            "on-spawn",
            "on-target-died",
            "on-reset",
            "on-reach-home",
            "on-just-summoned",
            "on-summoned-despawn",
            "on-summoned-died",
            "on-reach-wp",
            "on-receive-emote",
            "on-quest-accept",
            "on-quest-reward",
            "on-damage-taken",
            "on-corpse-removed",
            "on-spell-hit-target",
            "on-hit-by-spell",
            "on-dummy-effect",
            "on-summoned",
            "on-dialog-status",
            "on-remove",
            "on-ai-update",
        ],
    };

    let creature_event_key = Record {
        name: "creature-event-key",
        doc: Some("Registers a plugin's creature event handler for one creature `entry`."),
        fields: vec![
            Field::new("entry", IdlType::U32),
            Field::new("kind", IdlType::Named("creature-event-kind")),
        ],
    };

    let gameobject_event_kind = Enum {
        name: "game-object-event-kind",
        doc: Some("A keyed gameobject event a plugin registers for, per gameobject entry."),
        cases: vec!["on-use", "on-spawn", "on-quest-accept", "on-dialog-status"],
    };

    let gameobject_event_key = Record {
        name: "game-object-event-key",
        doc: Some("Registers a plugin's gameobject event handler for one gameobject `entry`."),
        fields: vec![
            Field::new("entry", IdlType::U32),
            Field::new("kind", IdlType::Named("game-object-event-kind")),
        ],
    };

    let item_event_kind = Enum {
        name: "item-event-kind",
        doc: Some("A keyed item event a plugin registers for, per item entry."),
        cases: vec!["on-use", "on-expire", "on-remove", "on-equip", "on-unequip"],
    };

    let item_event_key = Record {
        name: "item-event-key",
        doc: Some("Registers a plugin's item event handler for one item `entry`."),
        fields: vec![
            Field::new("entry", IdlType::U32),
            Field::new("kind", IdlType::Named("item-event-kind")),
        ],
    };

    let spell_event_kind = Enum {
        name: "spell-event-kind",
        doc: Some(
            "A keyed spell event a plugin registers for, per spell id (Eluna `RegisterSpellEvent`). \
             Only the notification (fire-and-forget) hooks are exposed; the calc/check hooks that \
             return a value into the spell math are not representable on this broadcast seam.",
        ),
        cases: vec![
            "on-cast",
            "on-hit",
            "on-aura-application",
            "on-periodic-tick",
            "on-proc",
            "on-effect-hit-target",
        ],
    };

    let spell_event_key = Record {
        name: "spell-event-key",
        doc: Some("Registers a plugin's spell event handler for one `spell` id."),
        fields: vec![
            Field::new("spell", IdlType::U32),
            Field::new("kind", IdlType::Named("spell-event-kind")),
        ],
    };

    let server_event_kind = Enum {
        name: "server-event-kind",
        doc: Some(
            "A broadcast server event a plugin registers for (no subject entity), e.g. the \
             per-tick world update, a map task starting up / shutting down, or a character being \
             created / deleted at the character-select screen. Map-scoped kinds fire from the \
             owning map task; world-scoped kinds (character create/delete) fire from the dedicated \
             world plugin host — a plugin's state is isolated between the two, as it already is \
             between maps.",
        ),
        cases: vec![
            "on-world-update",
            "on-map-create",
            "on-map-destroy",
            "on-character-create",
            "on-character-delete",
            "on-config-load",
            "on-world-startup",
            "on-world-shutdown",
            "on-auction-add",
            "on-auction-remove",
            "on-auction-successful",
            "on-auction-expire",
            "on-bg-start",
            "on-bg-end",
            "on-weather-change",
            "on-game-event-start",
            "on-game-event-stop",
            "on-area-trigger",
            "on-guild-create",
            "on-guild-add-member",
            "on-guild-remove-member",
            "on-guild-disband",
            "on-group-create",
            "on-group-member-add",
            "on-group-member-remove",
            "on-group-disband",
        ],
    };

    Interface {
        name: "game-types",
        doc: None,
        uses: Vec::new(),
        records: vec![
            position,
            gossip_item,
            creature_event_key,
            gameobject_event_key,
            item_event_key,
            spell_event_key,
        ],
        enums: vec![
            player_event_kind,
            stale,
            quest_status_change,
            duel_end_type,
            chat_kind,
            xp_source,
            money_source,
            skill_source,
            reputation_source,
            honor_source,
            death_cause,
            trade_stage,
            auction_action,
            resurrect_method,
            addon_channel,
            creature_event_kind,
            gameobject_event_kind,
            item_event_kind,
            spell_event_kind,
            server_event_kind,
        ],
        variants: vec![registration, gossip_source],
        resources: vec![item_resource(), player_resource()],
        funcs: Vec::new(),
    }
}

/// `result<u32, stale>` — the shape every fallible `item` accessor returns.
fn fallible_u32() -> IdlType {
    IdlType::Result {
        ok: Some(Box::new(IdlType::U32)),
        err: Some(Box::new(IdlType::Named("stale"))),
    }
}

/// The `item` resource: a GUID-backed handle whose every accessor is fallible (the item can be
/// deleted mid-callback).
fn item_resource() -> Resource {
    Resource {
        name: "item",
        parent: None,
        doc: Some(
            "Owned handle backed by item GUID. Item handles can be invalidated mid-callback, so \
             every method is fallible.",
        ),
        methods: vec![
            Func::new("entry").returns(fallible_u32()),
            Func::new("count").returns(fallible_u32()),
            Func::new("item-level").returns(fallible_u32()),
            Func::new("sub-class")
                .doc(
                    "The item's `item_template.subclass` — e.g. the weapon type (sword/mace/bow/…) \
                     a script checks before applying a weapon-class-specific enchant.",
                )
                .returns(fallible_u32()),
            Func::new("set-permanent-enchant")
                .doc(
                    "Applies `enchant-id` (a `SpellItemEnchantment.dbc` id) to the item's permanent \
                     slot, replacing any existing one; `0` clears it. The stat/resistance bonuses \
                     apply immediately and persist. Like `Item:SetEnchantment(id, 0)` / \
                     `Item:ClearEnchantment(0)`.",
                )
                .params(vec![Param::new("enchant-id", IdlType::U32)])
                .returns(IdlType::Result {
                    ok: None,
                    err: Some(Box::new(IdlType::Named("stale"))),
                }),
        ],
    }
}

/// The `player` resource: the tier-1 read/write/batch surface from the design (the boost
/// plugin's reach). All methods run host-side against the shuttled `MapState`.
#[expect(
    clippy::too_many_lines,
    reason = "declarative method list; grows with the contract"
)]
fn player_resource() -> Resource {
    Resource {
        name: "player",
        parent: Some("unit"),
        doc: Some(
            "Host-defined resource. All methods execute host-side against real world state (the \
             shuttled MapState). Player methods are infallible: the player is owned by the \
             dispatching map thread for the callback.",
        ),
        methods: vec![
            Func::new("guid").returns(IdlType::U64),
            Func::new("get-location").returns(IdlType::Named("position")),
            Func::new("get-level").returns(IdlType::U32),
            Func::new("get-class").returns(IdlType::U8),
            Func::new("get-faction").returns(IdlType::U32),
            Func::new("get-team")
                .doc("The player's team: 0 = Alliance, 1 = Horde (derived from race, as the core does).")
                .returns(IdlType::U8),
            Func::new("get-race")
                .doc("The player's race id (`Races` / `ChrRaces.dbc`: Human=1, Orc=2, …).")
                .returns(IdlType::U8),
            Func::new("get-name")
                .doc("The character's name — for an announcement or a log line naming them.")
                .returns(IdlType::String),
            Func::new("get-zone-name")
                .doc(
                    "The name of the zone the player is standing in, or an empty string if the area \
                     is unknown to the client database.",
                )
                .returns(IdlType::String),
            Func::new("get-xp")
                .doc(
                    "The player's accumulated experience toward the next level. `0` for a character \
                     that has never earned any — which is the only point at which a permadeath choice \
                     can honestly be offered, at any level.",
                )
                .returns(IdlType::U32),
            Func::new("get-selection")
                .doc(
                    "The raw guid of whatever this player currently has selected, or `0` for nothing. \
                     Any object: resolve it to a player with `host.player-by-guid` if that is what you \
                     need, which also tells you whether it was a creature.",
                )
                .returns(IdlType::U64),
            Func::new("get-gm-level")
                .doc(
                    "The account's security tier: 0 = player, 1 = moderator, 2 = game master, \
                     3 = administrator. A plugin's own chat verbs bypass the core command table's \
                     tier gate entirely, so a verb that must be privileged has to check this \
                     itself.",
                )
                .returns(IdlType::U8),
            Func::new("set-level").params(vec![Param::new("level", IdlType::U32)]),
            Func::new("set-coinage").params(vec![Param::new("copper", IdlType::U64)]),
            Func::new("send-broadcast-message").params(vec![Param::new("msg", IdlType::String)]),
            Func::new("send-addon-message")
                .doc(
                    "Sends an addon frame to this player's client on the addon language; the wire \
                     body is \"PREFIX\\tBODY\", exactly what the client's own SendAddonMessage \
                     builds, so a listening addon sees it as CHAT_MSG_ADDON. A client with no such \
                     addon ignores the line.",
                )
                .params(vec![
                    Param::new("prefix", IdlType::String),
                    Param::new("body", IdlType::String),
                    Param::new("channel", IdlType::Named("addon-channel")),
                ]),
            Func::new("kick")
                .doc(
                    "Disconnects this player's session, sending `reason` as a system message first. \
                     The message and the disconnect ride the same session channel in order, so the \
                     player is told why before the socket closes.",
                )
                .params(vec![Param::new("reason", IdlType::String)]),
            Func::new("teleport").params(vec![Param::new("pos", IdlType::Named("position"))]),
            Func::new("get-equipped-item")
                .params(vec![Param::new("slot", IdlType::U8)])
                .returns(IdlType::Owned("item").option()),
            Func::new("get-item-by-entry")
                .params(vec![Param::new("entry", IdlType::U32)])
                .returns(IdlType::Owned("item").option()),
            Func::new("add-item")
                .params(vec![
                    Param::new("entry", IdlType::U32),
                    Param::new("count", IdlType::U32),
                ])
                .returns(IdlType::Owned("item").option()),
            Func::new("equip-item")
                .params(vec![
                    Param::new("it", IdlType::Borrow("item")),
                    Param::new("slot", IdlType::U8),
                ])
                .returns(IdlType::Bool),
            Func::new("remove-item").params(vec![
                Param::new("it", IdlType::Borrow("item")),
                Param::new("count", IdlType::U32),
            ]),
            Func::new("learn-spells").params(vec![Param::new("spells", IdlType::U32.list())]),
            Func::new("finish-quests").params(vec![Param::new("quests", IdlType::U32.list())]),
            Func::new("set-reputations").params(vec![Param::new(
                "reps",
                IdlType::Tuple(vec![IdlType::U32, IdlType::S32]).list(),
            )]),
            Func::new("set-skill").params(vec![
                Param::new("skill", IdlType::U16),
                Param::new("current", IdlType::U16),
                Param::new("max", IdlType::U16),
            ]),
            Func::new("advance-skills-to-max"),
            Func::new("send-gossip-menu")
                .doc("One batched call replaces clear/add×N/send.")
                .params(vec![
                    Param::new("text-id", IdlType::U32),
                    Param::new("source", IdlType::Named("gossip-source")),
                    Param::new("menu-id", IdlType::U32),
                    Param::new("items", IdlType::Named("gossip-item").list()),
                ]),
            Func::new("close-gossip").doc(
                "Closes the player's open gossip window (`SMSG_GOSSIP_COMPLETE`). Sending a menu \
                 replaces what is on screen; nothing else takes it away, so a handler that ends an \
                 interaction — a choice committed, a teleport taken — has to say so explicitly or \
                 the window sits there looking like the click did nothing.",
            ),
            Func::new("add-aura")
                .doc(
                    "Applies the auras of `spell` to the player directly — no cast, cost, GCD, or \
                     range/line-of-sight check (Eluna's `Player:AddAura`). For self-buffs a vendor \
                     or script hands out (world buffs, flask-style effects).",
                )
                .params(vec![Param::new("spell", IdlType::U32)]),
            Func::new("remove-aura")
                .doc(
                    "Removes `spell`'s aura from the player (Eluna's `Player:RemoveAura`); a no-op \
                     if absent. Pairs with `add-aura` for mutually-exclusive self-buffs — apply one \
                     and strip its siblings.",
                )
                .params(vec![Param::new("spell", IdlType::U32)]),
            Func::new("cast-spell")
                .doc(
                    "Has the player cast `spell` at `target` (`0` = self) through the normal cast \
                     pipeline, so the visual and any cast-side effects play. Use `add-aura` to just \
                     apply an aura without a cast.",
                )
                .params(vec![
                    Param::new("target", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ]),
        ],
    }
}

/// The `host` interface: functions a guest imports to register and to talk back to the core.
fn host() -> Interface {
    let log_level = Enum {
        name: "log-level",
        doc: Some("Severity for `log`, mapped onto the host's `tracing` levels."),
        cases: vec!["trace", "debug", "info", "warn", "error"],
    };

    Interface {
        name: "host",
        doc: None,
        uses: vec![
            Use {
                interface: "game-types",
                items: vec!["player", "registration"],
            },
            Use {
                interface: "lifecycle",
                items: vec!["id-kind", "setting-value"],
            },
        ],
        records: Vec::new(),
        enums: vec![log_level],
        variants: Vec::new(),
        resources: Vec::new(),
        funcs: vec![
            Func::new("register").params(vec![Param::new("reg", IdlType::Named("registration"))]),
            Func::new("get-core-expansion").returns(IdlType::U32),
            Func::new("log")
                .doc("Writes a line to the server log at `level`, tagged with the plugin name.")
                .params(vec![
                    Param::new("level", IdlType::Named("log-level")),
                    Param::new("msg", IdlType::String),
                ]),
            Func::new("player-by-guid")
                .doc(
                    "A handle to the online player `guid`, or `none` if that guid is not a player on \
                     this map (a creature, an object, an offline character, someone elsewhere). The \
                     handle is owned and valid for the rest of this callback only.\n\n\
                     This is how a GM command acts on somebody else: read `player.get-selection`, \
                     resolve it here, and fall back to the issuing character when it yields `none` — \
                     which is the core's own convention for a GM target (selection, else self).",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .returns(IdlType::Owned("player").option()),
            Func::new("server-announce")
                .doc(
                    "Announces `text` to every player on the realm, as the `.announce` GM command \
                     does. For a server-wide event worth telling everyone about; noisy by nature, so \
                     use it for the rare occasion, not per kill.",
                )
                .params(vec![Param::new("text", IdlType::String)]),
            // Durable, plugin-scoped key/value store (the plugin-id is implicit — the host knows
            // who is calling). Backs the SDK's `Persisted<T>`; values are opaque bytes.
            Func::new("kv-get")
                .doc("Reads a durable value by key; `none` if never written.")
                .params(vec![Param::new("key", IdlType::String)])
                .returns(IdlType::U8.list().option()),
            Func::new("kv-set")
                .doc("Writes (overwrites) a durable value.")
                .params(vec![
                    Param::new("key", IdlType::String),
                    Param::new("value", IdlType::U8.list()),
                ]),
            Func::new("kv-delete")
                .doc("Deletes a durable value; a no-op if absent.")
                .params(vec![Param::new("key", IdlType::String)]),
            // Operator-editable settings, declared at install (see `installer.declare-setting`) and read
            // here at runtime. The plugin-id is implicit — the host knows who is calling.
            Func::new("setting")
                .doc(
                    "Reads a setting declared by this plugin: the operator's override if they set \
                     one, otherwise the declared default. `none` only for a key this plugin never \
                     declared, which is a plugin bug — so treat it as such rather than inventing a \
                     fallback silently.",
                )
                .params(vec![Param::new("key", IdlType::String)])
                .returns(IdlType::Named("setting-value").option()),
            // Runtime (outside install) resolution of an installer-allocated `owned("name")` id.
            Func::new("lookup-id")
                .doc("Resolves a plugin-owned id by kind + logical name (allocated at install).")
                .params(vec![
                    Param::new("kind", IdlType::Named("id-kind")),
                    Param::new("logical-name", IdlType::String),
                ])
                .returns(IdlType::U32.option()),
        ],
    }
}

/// `result<ok, install-error>` — the shape every fallible installer method returns.
fn install_result(ok: IdlType) -> IdlType {
    IdlType::Result {
        ok: Some(Box::new(ok)),
        err: Some(Box::new(IdlType::Named("install-error"))),
    }
}

/// The `installer` resource: the db/world handle a plugin gets during install/uninstall. Every
/// method runs host-side and lands in the ownership ledger under this plugin.
fn installer_resource() -> Resource {
    Resource {
        name: "installer",
        parent: None,
        doc: Some(
            "Only valid during on-install / on-uninstall (passed as borrow). Conceptually the \
             db/world handle: every method executes host-side and everything it creates lands in \
             the ownership ledger under this plugin, in the `plugins` schema.",
        ),
        methods: vec![
            Func::new("allocate-id")
                .params(vec![
                    Param::new("kind", IdlType::Named("id-kind")),
                    Param::new("logical-name", IdlType::String),
                ])
                .returns(install_result(IdlType::U32)),
            Func::new("define-creature-template")
                .doc("Declarative: install is a ledger diff; resources not re-declared are swept.")
                .params(vec![
                    Param::new("logical-name", IdlType::String),
                    Param::new("tpl", IdlType::Named("creature-template")),
                ])
                .returns(install_result(IdlType::U32)),
            Func::new("spawn-creature")
                .params(vec![
                    Param::new("logical-name", IdlType::String),
                    Param::new("entry", IdlType::U32),
                    Param::new("pos", IdlType::Named("position")),
                ])
                .returns(install_result(IdlType::U64)),
            Func::new("create-table")
                .doc("Host namespaces the table (plugin_<name>_*) and returns the real name.")
                .params(vec![
                    Param::new("logical-name", IdlType::String),
                    Param::new("ddl", IdlType::String),
                ])
                .returns(install_result(IdlType::String)),
            Func::new("declare-setting")
                .doc(
                    "Declares an operator-editable setting: its default, its type, and one line of \
                     documentation for `plugins config list`. Declarative like the rest of install — \
                     a re-install refreshes the default and the doc but NEVER discards an operator's \
                     override, and a setting the current version stops declaring is swept.",
                )
                .params(vec![
                    Param::new("key", IdlType::String),
                    Param::new("default-value", IdlType::Named("setting-value")),
                    Param::new("doc", IdlType::String),
                ])
                .returns(IdlType::Result {
                    ok: None,
                    err: Some(Box::new(IdlType::Named("install-error"))),
                }),
            Func::new("execute-sql")
                .doc("Capability-gated (`raw-sql` + admin). Host cannot auto-revert; returns rows affected.")
                .params(vec![
                    Param::new("query", IdlType::String),
                    Param::new("params", IdlType::Named("sql-value").list()),
                ])
                .returns(install_result(IdlType::U64)),
            Func::new("query-sql")
                .doc("Capability-gated read, mainly for migrations.")
                .params(vec![
                    Param::new("query", IdlType::String),
                    Param::new("params", IdlType::Named("sql-value").list()),
                ])
                .returns(install_result(IdlType::Named("sql-value").list().list())),
        ],
    }
}

/// The `lifecycle` interface: the install/uninstall surface (creature templates, id allocation,
/// gated SQL). Imported by the guest; the `installer` resource is host-defined.
fn lifecycle() -> Interface {
    let creature_template = Record {
        name: "creature-template",
        doc: Some(
            "Typed core fields + host baseline defaults + a validated `overrides` escape hatch \
             (the real creature_template is ~90 per-core columns).",
        ),
        fields: vec![
            Field::new("name", IdlType::String),
            Field::new("subname", IdlType::String.option()),
            Field::new("min-level", IdlType::U32),
            Field::new("max-level", IdlType::U32),
            Field::new("display-id", IdlType::U32),
            Field::new("faction", IdlType::U32),
            Field::new("npc-flags", IdlType::U32),
            Field::new("unit-flags", IdlType::U32),
            Field::new("scale", IdlType::F32),
            Field::new("equipment-template-id", IdlType::U32.option()),
            Field::new(
                "overrides",
                IdlType::Tuple(vec![IdlType::String, IdlType::Named("sql-value")]).list(),
            ),
        ],
    };

    let install_error = Enum {
        name: "install-error",
        doc: None,
        cases: vec!["conflict", "denied", "database", "invalid"],
    };

    let id_kind = Enum {
        name: "id-kind",
        doc: Some("Kinds of host-allocated identifiers a plugin can own."),
        cases: vec!["creature-entry", "gossip-menu", "game-object-entry"],
    };

    let sql_value = Variant {
        name: "sql-value",
        doc: Some(
            "Typed SQL parameters — the host binds these; plugins never string-format into queries.",
        ),
        cases: vec![
            case("null", None),
            case_with("int", IdlType::S64, None),
            case_with("uint", IdlType::U64, None),
            case_with("float", IdlType::F64, None),
            case_with("text", IdlType::String, None),
            case_with("blob", IdlType::U8.list(), None),
        ],
    };

    let setting_value = Variant {
        name: "setting-value",
        doc: Some(
            "An operator-editable plugin setting's value. Declared with a default during `on-install`, \
             then read at runtime — a plugin's behaviour is tunable without rebuilding its component. \
             The variant carries the type so the host can reject an operator's `plugins config set` at \
             the point they type it, instead of leaving the plugin to cope with nonsense.",
        ),
        cases: vec![
            case_with(
                "flag",
                IdlType::Bool,
                Some("a toggle: offer this option, enable this feature"),
            ),
            case_with(
                "number",
                IdlType::S64,
                Some("a signed integer: a threshold, a level, a count"),
            ),
            case_with(
                "decimal",
                IdlType::F64,
                Some(
                    "a rate or multiplier: 1.0 changes nothing, 2.0 doubles, 0.3 leaves 30%. The \
                     type to reach for whenever an operator would naturally write a fraction — an \
                     integer-only rate quietly rules out every value between 1 and 2.",
                ),
            ),
            case_with("text", IdlType::String, None),
            case_with(
                "list",
                IdlType::String.list(),
                Some(
                    "a set of names — which categories to hide, which options to offer. The operator \
                     edits it as a comma-separated list.",
                ),
            ),
        ],
    };

    Interface {
        name: "lifecycle",
        doc: None,
        uses: vec![Use {
            interface: "game-types",
            items: vec!["position"],
        }],
        records: vec![creature_template],
        enums: vec![install_error, id_kind],
        variants: vec![sql_value, setting_value],
        resources: vec![installer_resource()],
        funcs: Vec::new(),
    }
}

/// The `events` interface: the exports the host calls into. Player arrives by `borrow` so the
/// handle cannot outlive the call.
#[expect(
    clippy::too_many_lines,
    reason = "declarative event list; grows with Eluna parity"
)]
fn events() -> Interface {
    let player = || IdlType::Borrow("player");
    let plugin_metadata = Record {
        name: "plugin-metadata",
        doc: Some(
            "A plugin's static identity, stamped into the component by the SDK. The host reads it \
             from a component on disk — without installing or registering it — to list the plugins \
             available in the plugins directory with their version and description.",
        ),
        fields: vec![
            Field::new("name", IdlType::String),
            Field::new("version", IdlType::String),
            Field::new("description", IdlType::String),
        ],
    };
    Interface {
        name: "events",
        doc: None,
        uses: vec![
            Use {
                interface: "game-types",
                items: vec![
                    "player",
                    "gossip-source",
                    "quest-status-change",
                    "duel-end-type",
                    "chat-kind",
                    "xp-source",
                    "money-source",
                    "skill-source",
                    "reputation-source",
                    "honor-source",
                    "death-cause",
                    "trade-stage",
                    "auction-action",
                    "resurrect-method",
                    "addon-channel",
                ],
            },
            Use { interface: "lifecycle", items: vec!["installer"] },
        ],
        records: vec![plugin_metadata],
        enums: Vec::new(),
        variants: Vec::new(),
        resources: Vec::new(),
        funcs: vec![
            Func::new("init").doc("Called once after instantiation; the guest registers here."),
            Func::new("metadata")
                .doc(
                    "The plugin's static identity (name/version/description). A pure read the host \
                     calls to introspect a component on disk before installing it.",
                )
                .returns(IdlType::Named("plugin-metadata"))
                .scope(Scope::World),
            // Lifecycle events run once at install/uninstall on the control plane, not a map.
            Func::new("on-install")
                .doc("`from-version` none = fresh install, some(v) = upgrade. Declarative ledger diff.")
                .params(vec![
                    Param::new("ctx", IdlType::Borrow("installer")),
                    Param::new("from-version", IdlType::String.option()),
                ])
                .returns(IdlType::Result { ok: None, err: Some(Box::new(IdlType::String)) })
                .scope(Scope::World),
            Func::new("on-uninstall")
                .params(vec![Param::new("ctx", IdlType::Borrow("installer"))])
                .returns(IdlType::Result { ok: None, err: Some(Box::new(IdlType::String)) })
                .scope(Scope::World),
            Func::new("on-player-login")
                .params(vec![Param::new("p", player())])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-logout")
                .doc("The player is logging out; fired while still on the map.")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-level-change")
                .doc("The player's level changed; `old-level` is the level before. The new level is \
                      readable via `get-level`.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("old-level", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-text-emote")
                .doc("The player performed a text emote (`/wave` etc.). `target` is the emote's \
                      target guid (0 = none).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("text-emote", IdlType::U32),
                    Param::new("emote", IdlType::U32),
                    Param::new("target", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-update-zone")
                .doc("The player entered a new zone (`new-zone`). Eluna also passes the sub-area; \
                      this core tracks only the zone, so the area is omitted for now.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("new-zone", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-kill-creature")
                .doc("The player killed a creature (`creature-entry`/`creature-guid`). Dispatched \
                      just after the kill resolves, so the creature may already be a corpse.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("creature-entry", IdlType::U32),
                    Param::new("creature-guid", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-kill-player")
                .doc("`p` (the killer) killed the player `killed-guid` (PvP).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("killed-guid", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-killed-by-creature")
                .doc("`p` (the victim) was killed by the creature `creature-entry`/`creature-guid`.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("creature-entry", IdlType::U32),
                    Param::new("creature-guid", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-enter-combat")
                .doc("The player entered combat. `enemy-guid` is a unit it is engaged with (0 if \
                      not determinable at the transition).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("enemy-guid", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-leave-combat")
                .doc("The player left combat.")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-resurrect")
                .doc("The player returned to life (any resurrect path).")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-map-player-enter")
                .doc(
                    "The player was added to this map (a fresh login or a teleport-in). Fires for \
                     every map add, after the player is placed. upstream Eluna: \
                     MAP_EVENT_ON_PLAYER_ENTER.",
                )
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-map-player-leave")
                .doc(
                    "The player was removed from this map (logout, teleport-out, or a battleground \
                     port). Fires for every map removal. NOTE: it fires just after the player has \
                     been taken off the map, so the player handle is valid only for its guid — \
                     live field accessors return `stale`. upstream Eluna: \
                     MAP_EVENT_ON_PLAYER_LEAVE.",
                )
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-repop")
                .doc("The player released its spirit (became a ghost at the graveyard).")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-save")
                .doc("The player's state was persisted to the database (periodic save / logout).")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-loot-item")
                .doc("The player looted an item (entry and count) into their bags from a corpse.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("item", IdlType::U32),
                    Param::new("count", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-loot-money")
                .doc("The player looted copper (their share of the purse) from a corpse.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("amount", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-equip")
                .doc(
                    "The player equipped item `item` into equipment slot `slot` (the built-in \
                     equipment container; bag slots included).",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("item", IdlType::U32),
                    Param::new("bag", IdlType::U32),
                    Param::new("slot", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-quest-abandon")
                .doc("The player abandoned quest `quest` from their quest log.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("quest", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-quest-status-changed")
                .doc(
                    "Quest `quest`'s status changed for the player: accepted into the log, its \
                     objectives completed, or turned in for a reward.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("quest", IdlType::U32),
                    Param::new("change", IdlType::Named("quest-status-change")),
                ])
                .scope(Scope::Map),
            Func::new("on-duel-request")
                .doc("The player (`p` = the challenged target) was challenged to a duel by `challenger`.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("challenger", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-duel-start")
                .doc("The duel countdown elapsed and the duel went live (`p` = initiator, `opponent`).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("opponent", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-duel-end")
                .doc(
                    "The duel ended. `p` is the winner (the initiator on an interruption), \
                     `opponent` the loser, and `kind` how it ended.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("opponent", IdlType::U64),
                    Param::new("kind", IdlType::Named("duel-end-type")),
                ])
                .scope(Scope::Map),
            Func::new("on-discover-area")
                .doc("The player discovered a new map area (`area` id) by exploring into it.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("area", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-whisper")
                .doc(
                    "The player (`p` = sender) whispered `message` to the character named \
                     `receiver`. Return `false` to suppress delivery.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("receiver", IdlType::String),
                    Param::new("message", IdlType::String),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-group-chat")
                .doc(
                    "The player (`p` = sender) sent `message` to their party (`raid` = false) or \
                     raid (`raid` = true). Return `false` to suppress delivery.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("raid", IdlType::Bool),
                    Param::new("message", IdlType::String),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-guild-chat")
                .doc(
                    "The player (`p` = sender) sent `message` to guild chat (`officer` = false) or \
                     officer chat (`officer` = true). Return `false` to suppress delivery.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("officer", IdlType::Bool),
                    Param::new("message", IdlType::String),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-channel-chat")
                .doc(
                    "The player (`p` = sender) sent `message` to the chat channel named `channel`. \
                     Return `false` to suppress delivery.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("channel", IdlType::String),
                    Param::new("message", IdlType::String),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-first-login")
                .doc("The player logged in for the first time ever (the character's first session).")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-can-use-item")
                .doc(
                    "Gate before the player uses item `item` from their bags. Return `false` to \
                     block the use (after the core's own class/race/level/skill checks).",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("item", IdlType::U32),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-reputation-change")
                .doc(
                    "The player's reputation with faction `faction` changed to `standing` (the new \
                     total standing, base + earned).",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("faction", IdlType::U32),
                    Param::new("standing", IdlType::S32),
                ])
                .scope(Scope::Map),
            Func::new("on-skill-change")
                .doc("The player's skill `skill` changed to the new value `value`.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("skill", IdlType::U32),
                    Param::new("value", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-talents-change")
                .doc("The player learned talent rank `rank` of the talent spell `spell`.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("spell", IdlType::U32),
                    Param::new("rank", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-talents-reset")
                .doc("The player reset their talents (`cost` copper charged, 0 for a free wipe).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("cost", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-money-change")
                .doc("The player's carried money changed; `amount` is the new total copper.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("amount", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-chat")
                .doc(
                    "The player spoke a `kind` (say/yell/emote) line `message`. Return `false` to \
                     suppress the core fan-out to nearby players.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("kind", IdlType::Named("chat-kind")),
                    Param::new("message", IdlType::String),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-send-mail")
                .doc(
                    "The player sent mail to the character named `receiver`, attaching `money` \
                     copper (0 if none). Fired after the send is validated and posted.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("receiver", IdlType::String),
                    Param::new("money", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-trade-init")
                .doc("The player opened a trade with `partner` (a trade window opened on both sides).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("partner", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-trade-accept")
                .doc("The player clicked Accept on its open trade with `partner`.")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("partner", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-death")
                .doc(
                    "A creature this plugin registered (by entry) died. `guid` is the creature, \
                     `killer` the unit that landed the blow (0 if none).",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("killer", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-enter-combat")
                .doc(
                    "A creature this plugin registered (by entry) entered combat. `guid` is the \
                     creature, `target` the unit it engaged (0 if undetermined).",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("target", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-leave-combat")
                .doc("A creature this plugin registered (by entry) left combat. `guid` is the creature.")
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-creature-spawn")
                .doc(
                    "A creature this plugin registered (by entry) was spawned or respawned onto the \
                     map. `guid` is the creature.",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-creature-target-died")
                .doc(
                    "A creature this plugin registered (by entry) had its combat target die. `guid` \
                     is the creature, `victim` the unit that died.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("victim", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-reset")
                .doc(
                    "A creature this plugin registered (by entry) reset its AI: on a fresh \
                     spawn/respawn and when it leaves combat and returns home (evade). `guid` is \
                     the creature.",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-creature-reach-home")
                .doc(
                    "A creature this plugin registered (by entry) reached its home position after \
                     evading. The server commits the home position synchronously during evade (it \
                     does not track the home-run spline), so this fires as the creature leaves \
                     combat, ahead of the client's run-home animation. `guid` is the creature.",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-creature-just-summoned")
                .doc(
                    "A creature this plugin registered (by entry, the SUMMONER) summoned another \
                     creature. `summon` is the summoned creature's guid, `summon_entry` its \
                     template entry. Fires only when the summoner is a creature.",
                )
                .params(vec![
                    Param::new("summon", IdlType::U64),
                    Param::new("summon-entry", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-summoned-despawn")
                .doc(
                    "A creature this plugin registered (by entry, the SUMMONER) had one of its \
                     summoned creatures despawn (timer, replacement, or guardian removal). \
                     `summon` is the summoned creature's guid, `summon_entry` its template entry.",
                )
                .params(vec![
                    Param::new("summon", IdlType::U64),
                    Param::new("summon-entry", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-summoned-died")
                .doc(
                    "A creature this plugin registered (by entry, the SUMMONER) had one of its \
                     summoned creatures die. `summon` is the summoned creature's guid, \
                     `summon_entry` its template entry.",
                )
                .params(vec![
                    Param::new("summon", IdlType::U64),
                    Param::new("summon-entry", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-reach-wp")
                .doc(
                    "A creature this plugin registered (by entry) reached a waypoint on its native \
                     movement path. `guid` is the creature, `point` the 0-based waypoint index in \
                     the path (the node order). upstream Eluna: \
                     CREATURE_EVENT_ON_WAYPOINT_REACHED (WaypointMovementGenerator::OnArrived).",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("point", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-receive-emote")
                .doc(
                    "A creature this plugin registered (by entry) received a targeted text-emote \
                     from a player (e.g. a /wave aimed at it). `guid` is the creature, `player` the \
                     emoting player, `text_emote` the TextEmotes.dbc id.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("text-emote", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-quest-accept")
                .doc(
                    "A player accepted `quest` from a creature questgiver this plugin registered \
                     (by entry). `guid` is the questgiver creature, `player` the accepting player.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("quest", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-quest-reward")
                .doc(
                    "A player turned in `quest` for its reward at a creature questgiver this plugin \
                     registered (by entry). `guid` is the questgiver creature, `player` the player.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("quest", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-damage-taken")
                .doc(
                    "A creature this plugin registered (by entry) took damage. `guid` is the \
                     creature, `attacker` the dealing unit, `damage` the post-absorb amount applied.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("attacker", IdlType::U64),
                    Param::new("damage", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-corpse-removed")
                .doc(
                    "A creature this plugin registered (by entry) had its corpse removed from the \
                     map (decay before respawn). `guid` is the creature.",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-creature-spell-hit-target")
                .doc(
                    "A creature this plugin registered (by entry, the CASTER) landed a spell on a \
                     target. `guid` is the casting creature, `target` the struck unit, `spell` the \
                     spell id. Fires once per struck target.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("target", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-hit-by-spell")
                .doc(
                    "A creature this plugin registered (by entry, the VICTIM) was hit by a spell. \
                     `guid` is the struck creature, `caster` the casting unit, `spell` the spell id.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("caster", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-dummy-effect")
                .doc(
                    "A `SPELL_EFFECT_DUMMY` / `SPELL_EFFECT_SCRIPT_EFFECT` was applied to a creature \
                     this plugin registered (by entry). `guid` is the target creature, `caster` the \
                     casting unit, `spell` the spell id, `effect_index` the 0-based effect slot.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("caster", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                    Param::new("effect-index", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-summoned")
                .doc(
                    "A creature this plugin registered (by entry) was summoned onto the map. `guid` \
                     is the summoned creature, `summoner` the unit that summoned it (a creature or \
                     a player). Fires from the summon's own perspective (cf. on-creature-just-\
                     summoned, which fires on the summoner).",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("summoner", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-dialog-status")
                .doc(
                    "A player queried the questgiver floating-icon status of a creature this plugin \
                     registered (by entry). `guid` is the creature, `player` the querying player, \
                     `status` the computed QuestGiverStatus byte.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("status", IdlType::U8),
                ])
                .scope(Scope::Map),
            Func::new("on-creature-remove")
                .doc(
                    "A creature this plugin registered (by entry) was removed from the world while \
                     alive (a scripted despawn or a temp-summon removal — death uses \
                     on-creature-death and on-creature-corpse-removed instead). `guid` is the \
                     creature.",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-creature-ai-update")
                .doc(
                    "A per-tick AI update for a creature this plugin registered (by entry). `guid` \
                     is the creature, `diff` the milliseconds since the last tick. Fires every map \
                     tick for each live creature of a registered entry; gated at the source to the \
                     registered entries so unregistered creatures cost nothing. upstream Eluna: \
                     CREATURE_EVENT_ON_AIUPDATE.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("diff", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-gameobject-use")
                .doc(
                    "A gameobject this plugin registered (by entry) was used by a player. `guid` is \
                     the gameobject, `user` the player using it.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("user", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-gameobject-spawn")
                .doc(
                    "A gameobject this plugin registered (by entry) was spawned onto the map. \
                     `guid` is the gameobject.",
                )
                .params(vec![Param::new("guid", IdlType::U64)])
                .scope(Scope::Map),
            Func::new("on-gameobject-quest-accept")
                .doc(
                    "A player accepted `quest` from a gameobject questgiver this plugin registered \
                     (by entry). `guid` is the gameobject, `player` the accepting player.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("quest", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-gameobject-dialog-status")
                .doc(
                    "A player queried the questgiver status of a gameobject this plugin registered \
                     (by entry). `guid` is the gameobject, `player` the querying player, `status` \
                     the computed QuestGiverStatus byte.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("status", IdlType::U8),
                ])
                .scope(Scope::Map),
            Func::new("on-item-use")
                .doc(
                    "An item this plugin registered (by entry) was used by a player. `item` is the \
                     item guid, `user` the player using it.",
                )
                .params(vec![
                    Param::new("item", IdlType::U64),
                    Param::new("user", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-item-equip")
                .doc(
                    "An item this plugin registered (by entry) was equipped (moved into an \
                     equipment slot). `item` is the item guid, `player` the wearer, `slot` the \
                     equipment slot it landed in.",
                )
                .params(vec![
                    Param::new("item", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("slot", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-item-unequip")
                .doc(
                    "An item this plugin registered (by entry) was unequipped (moved out of an \
                     equipment slot). `item` is the item guid, `player` the wearer, `slot` the \
                     equipment slot it left.",
                )
                .params(vec![
                    Param::new("item", IdlType::U64),
                    Param::new("player", IdlType::U64),
                    Param::new("slot", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-item-expire")
                .doc(
                    "A time-limited item this plugin registered (by entry) reached its duration and \
                     was destroyed. `item` is the item guid, `owner` the player who held it.",
                )
                .params(vec![
                    Param::new("item", IdlType::U64),
                    Param::new("owner", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-item-remove")
                .doc(
                    "An item this plugin registered (by entry) was removed from a player's bags (a \
                     full destroy — a player `CMSG_DESTROYITEM`, a duration expiry, or any other \
                     full removal through the destroy chokepoint). `item` is the item guid, `owner` \
                     the player it was removed from.",
                )
                .params(vec![
                    Param::new("item", IdlType::U64),
                    Param::new("owner", IdlType::U64),
                ])
                .scope(Scope::Map),
            Func::new("on-cast-spell")
                .doc(
                    "A spell this plugin registered (by spell id) was cast. `caster` is the casting \
                     unit, `spell` the spell id. upstream Eluna: `SPELL_EVENT_ON_CAST` (keyed by \
                     spell id; distinct from the player-event `on-spell-cast`).",
                )
                .params(vec![
                    Param::new("caster", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-hit-spell")
                .doc(
                    "A spell this plugin registered (by spell id) landed on a target. `caster` is \
                     the casting unit, `target` the struck unit, `spell` the spell id. upstream \
                     Eluna: `SPELL_EVENT_ON_HIT`.",
                )
                .params(vec![
                    Param::new("caster", IdlType::U64),
                    Param::new("target", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-aura-application-spell")
                .doc(
                    "An aura from a spell this plugin registered (by spell id) was applied to a \
                     target. `caster` is the applying unit, `target` the unit gaining the aura, \
                     `spell` the spell id. upstream Eluna: `SPELL_EVENT_ON_AURA_APPLICATION`.",
                )
                .params(vec![
                    Param::new("caster", IdlType::U64),
                    Param::new("target", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-periodic-tick-spell")
                .doc(
                    "A periodic aura from a spell this plugin registered (by spell id) ticked. \
                     `holder` is the unit carrying the aura, `caster` the aura's caster, `spell` \
                     the spell id. upstream Eluna: `SPELL_EVENT_ON_PERIODIC_TICK`.",
                )
                .params(vec![
                    Param::new("holder", IdlType::U64),
                    Param::new("caster", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-proc-spell")
                .doc(
                    "A proc aura from a spell this plugin registered (by spell id) fired. `proccer` \
                     is the unit carrying the proc aura, `target` the counterparty, `spell` the \
                     proc aura's spell id. upstream Eluna: `SPELL_EVENT_ON_PROC`.",
                )
                .params(vec![
                    Param::new("proccer", IdlType::U64),
                    Param::new("target", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-effect-hit-target-spell")
                .doc(
                    "One effect of a spell this plugin registered (by spell id) was applied to a \
                     target. `caster` is the caster, `target` the struck unit, `spell` the spell \
                     id, `effect_index` the 0-based effect slot. Fires once per applied effect \
                     (the no-op/silent effect arms are skipped). upstream Eluna: \
                     `SPELL_EVENT_ON_EFFECT_HIT_TARGET`.",
                )
                .params(vec![
                    Param::new("caster", IdlType::U64),
                    Param::new("target", IdlType::U64),
                    Param::new("spell", IdlType::U32),
                    Param::new("effect-index", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-spell-cast")
                .doc("The player started casting spell `spell` (any cast: instant, timed, or item).")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("spell", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-give-xp")
                .doc(
                    "The player is about to be awarded `amount` experience from `source`. Return \
                     the amount to grant — return `amount` unchanged for no effect. Several \
                     subscribed plugins CHAIN in load order: each sees the previous plugin's \
                     result. `amount` already carries the server's Rate.XP.*; the rested bonus is \
                     drawn from the returned value and a hunter pet's share derives from it, so \
                     both scale with a change made here.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("amount", IdlType::U32),
                    Param::new("source", IdlType::Named("xp-source")),
                ])
                .returns(IdlType::U32)
                .scope(Scope::Map),
            Func::new("on-modify-money")
                .doc(
                    "The player is about to be paid `amount` copper by `source`. Return the amount \
                     to pay; chains in load order. Charges and transfers of money the player \
                     already had are never routed here — see `money-source`.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("amount", IdlType::U32),
                    Param::new("source", IdlType::Named("money-source")),
                ])
                .returns(IdlType::U32)
                .scope(Scope::Map),
            Func::new("on-modify-skill-gain")
                .doc(
                    "A skill-up for `skill` succeeded and is worth `gain` points. Return the points \
                     to apply — `0` swallows the skill-up, and the core still clamps the result to \
                     the skill's current maximum. Fires only on a successful roll: a plugin cannot \
                     change the chance of one from here.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("skill", IdlType::U32),
                    Param::new("gain", IdlType::U32),
                    Param::new("source", IdlType::Named("skill-source")),
                ])
                .returns(IdlType::U32)
                .scope(Scope::Map),
            Func::new("on-modify-reputation")
                .doc(
                    "`delta` standing is about to be applied to `faction`, before spillover to \
                     related factions. Return the delta to apply; chains in load order. Distinct \
                     from on-reputation-change, which reports the new total after the fact.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("faction", IdlType::U32),
                    Param::new("delta", IdlType::S32),
                    Param::new("source", IdlType::Named("reputation-source")),
                ])
                .returns(IdlType::S32)
                .scope(Scope::Map),
            Func::new("on-modify-honor")
                .doc(
                    "`honor` contribution points are about to be awarded. Return the amount to \
                     award; chains in load order.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("honor", IdlType::F32),
                    Param::new("source", IdlType::Named("honor-source")),
                ])
                .returns(IdlType::F32)
                .scope(Scope::Map),
            Func::new("on-death")
                .doc(
                    "The player died. `killer` is the unit that landed the blow (0 for an \
                     environmental death) and `killer-name` its name (empty if unknown). Fires once \
                     per death, on the live-to-dead transition only — a corpse taking further \
                     damage raises nothing. The player is dead but has not released their spirit \
                     yet.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("killer", IdlType::U64),
                    Param::new("killer-name", IdlType::String),
                    Param::new("cause", IdlType::Named("death-cause")),
                ])
                .scope(Scope::Map),
            Func::new("on-can-trade")
                .doc(
                    "Gate on a trade between `p` and `partner`. Fired for BOTH participants — once \
                     per side at `initiate`, and again on the Accept click — so a plugin refusing \
                     for one character blocks the trade whichever side opened it. Return `false` to \
                     refuse.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("partner", IdlType::U64),
                    Param::new("stage", IdlType::Named("trade-stage")),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-can-send-mail")
                .doc(
                    "Gate before a mail is validated and posted. `receiver-guid` is the resolved \
                     recipient (0 if no such character), `money` the attached copper and `item` the \
                     attached item's entry (0 if none) — enough to refuse by either party's state. \
                     Return `false` to refuse. Fires BEFORE the point of no return; on-send-mail is \
                     the after-the-fact notice and cannot refuse.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("receiver", IdlType::String),
                    Param::new("receiver-guid", IdlType::U64),
                    Param::new("money", IdlType::U32),
                    Param::new("item", IdlType::U32),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-can-take-mail-item")
                .doc(
                    "Gate before the player takes an attachment out of a mail. `sender-guid` is who \
                     sent it (0 if unknown, e.g. server mail) and `item` the attachment's entry. \
                     Return `false` to leave it in the mailbox. The companion to on-can-send-mail: \
                     gating only the send would let anyone hand an item to a character whose \
                     ruleset forbids receiving one.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("sender-guid", IdlType::U64),
                    Param::new("item", IdlType::U32),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-can-auction")
                .doc(
                    "Gate on an auction-house interaction. Return `false` to refuse `action`; the \
                     player is answered with the house's own generic failure. Gating `open` alone \
                     is not enough — a modified client can send a sell or bid without ever asking \
                     for the window, so every action is gated separately.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("action", IdlType::Named("auction-action")),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-can-resurrect")
                .doc(
                    "Gate before the player returns to life by `method`. Return `false` to leave \
                     them dead. Every path is routed through one core chokepoint, so a refusal \
                     holds for the spirit healer, corpse reclaim, another player's Resurrection, a \
                     soulstone, a battleground spirit guide, a dungeon portal and a GM's `.revive` \
                     alike.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("method", IdlType::Named("resurrect-method")),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-addon-message")
                .doc(
                    "The player's client sent an addon frame: `prefix` and `body` are the two \
                     halves of the client's \"PREFIX\\tBODY\", split on the first tab. Return \
                     `false` to consume it, so the core does not also route it as ordinary chat. \
                     Only frames on the addon language reach this hook.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("prefix", IdlType::String),
                    Param::new("body", IdlType::String),
                    Param::new("channel", IdlType::Named("addon-channel")),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-environmental-death")
                .doc("The player died to environmental damage (fall, lava, slime, drowning, …).")
                .params(vec![Param::new("p", player())])
                .scope(Scope::Map),
            Func::new("on-world-update")
                .doc(
                    "The map ticked: `diff` is the elapsed milliseconds since the last tick. A \
                     broadcast server event with no subject entity (fires once per map per tick).",
                )
                .params(vec![Param::new("diff", IdlType::U32)])
                .scope(Scope::Map),
            Func::new("on-map-create")
                .doc(
                    "A map task started: `map` is the map id, `instance` the instance id (0 for a \
                     continent). A broadcast server event with no subject entity (fires once, \
                     after the map's spawns load, before its first tick).",
                )
                .params(vec![
                    Param::new("map", IdlType::U32),
                    Param::new("instance", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-map-destroy")
                .doc(
                    "A map task is shutting down (all player/world handles dropped): `map` is the \
                     map id, `instance` the instance id. A broadcast server event with no subject \
                     entity (fires once, after the final tick).",
                )
                .params(vec![
                    Param::new("map", IdlType::U32),
                    Param::new("instance", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-bg-start")
                .doc(
                    "A battleground match went live (the start-delay warmup ended and the doors \
                     opened). `map` is the battleground map id (its type), `instance` the match \
                     instance. A map-scoped server event fired from the battleground map task.",
                )
                .params(vec![
                    Param::new("map", IdlType::U32),
                    Param::new("instance", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-bg-end")
                .doc(
                    "A battleground match ended. `map` is the battleground map id, `instance` the \
                     match instance, `winner` the winning team (0 = Alliance, 1 = Horde). A \
                     map-scoped server event fired from the battleground map task.",
                )
                .params(vec![
                    Param::new("map", IdlType::U32),
                    Param::new("instance", IdlType::U32),
                    Param::new("winner", IdlType::U8),
                ])
                .scope(Scope::Map),
            Func::new("on-guild-create")
                .doc(
                    "A guild was created. `guild` is its id, `leader` the founder's guid, `name` the \
                     guild name. A world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("guild", IdlType::U32),
                    Param::new("leader", IdlType::U64),
                    Param::new("name", IdlType::String),
                ])
                .scope(Scope::World),
            Func::new("on-guild-add-member")
                .doc(
                    "A player joined a guild. `guild` is the guild id, `player` the new member. A \
                     world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("guild", IdlType::U32),
                    Param::new("player", IdlType::U64),
                ])
                .scope(Scope::World),
            Func::new("on-guild-remove-member")
                .doc(
                    "A player left or was removed from a guild. `guild` is the guild id, `player` \
                     the member. A world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("guild", IdlType::U32),
                    Param::new("player", IdlType::U64),
                ])
                .scope(Scope::World),
            Func::new("on-guild-disband")
                .doc(
                    "A guild was disbanded. `guild` is the (now gone) guild id. A world-scoped \
                     server event from the world plugin host.",
                )
                .params(vec![Param::new("guild", IdlType::U32)])
                .scope(Scope::World),
            Func::new("on-group-create")
                .doc(
                    "A group (party/raid) was formed. `group` is its id, `leader` the leader's guid. \
                     A world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("group", IdlType::U32),
                    Param::new("leader", IdlType::U64),
                ])
                .scope(Scope::World),
            Func::new("on-group-member-add")
                .doc(
                    "A player joined a group. `group` is the group id, `player` the new member. A \
                     world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("group", IdlType::U32),
                    Param::new("player", IdlType::U64),
                ])
                .scope(Scope::World),
            Func::new("on-group-member-remove")
                .doc(
                    "A player left or was removed from a group. `group` is the group id, `player` \
                     the member. A world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("group", IdlType::U32),
                    Param::new("player", IdlType::U64),
                ])
                .scope(Scope::World),
            Func::new("on-group-disband")
                .doc(
                    "A group was disbanded (it dropped below two members). `group` is the (now gone) \
                     group id. A world-scoped server event from the world plugin host.",
                )
                .params(vec![Param::new("group", IdlType::U32)])
                .scope(Scope::World),
            Func::new("on-weather-change")
                .doc(
                    "The weather in a zone changed. `zone` is the area id, `weather_type` the kind \
                     (0 fine, 1 rain, 2 snow, 3 storm), `grade` the intensity (0.0–1.0). A \
                     map-scoped server event fired from the owning map task.",
                )
                .params(vec![
                    Param::new("zone", IdlType::U32),
                    Param::new("weather-type", IdlType::U32),
                    Param::new("grade", IdlType::F32),
                ])
                .scope(Scope::Map),
            Func::new("on-game-event-start")
                .doc(
                    "A game event was activated. `event` is the game-event id. A map-scoped server \
                     event fired from each map as the event is applied.",
                )
                .params(vec![Param::new("event", IdlType::U32)])
                .scope(Scope::Map),
            Func::new("on-game-event-stop")
                .doc(
                    "A game event was deactivated. `event` is the game-event id. A map-scoped server \
                     event fired from each map as the event is unapplied.",
                )
                .params(vec![Param::new("event", IdlType::U32)])
                .scope(Scope::Map),
            Func::new("on-area-trigger")
                .doc(
                    "A player entered an area-trigger volume. `player` is the player guid, `trigger` \
                     the AreaTrigger.dbc id. A map-scoped server event fired from the owning map \
                     task. upstream Eluna: `SERVER_EVENT_ON_EVENT` / the area-trigger hook.",
                )
                .params(vec![
                    Param::new("player", IdlType::U64),
                    Param::new("trigger", IdlType::U32),
                ])
                .scope(Scope::Map),
            Func::new("on-character-create")
                .doc(
                    "A new character was created at the character-select screen. `guid` is the new \
                     character's guid, `account` the owning account id, `name` the character name, \
                     and `race`/`class`/`gender` its appearance basics. A world-scoped server event \
                     (no map, no live player) — fires from the dedicated world plugin host.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("account", IdlType::U32),
                    Param::new("name", IdlType::String),
                    Param::new("race", IdlType::U8),
                    Param::new("class", IdlType::U8),
                    Param::new("gender", IdlType::U8),
                ])
                .scope(Scope::World),
            Func::new("on-character-delete")
                .doc(
                    "A character was deleted at the character-select screen. `guid` is the deleted \
                     character's guid, `account` the owning account id. A world-scoped server event \
                     (no map, no live player) — fires from the dedicated world plugin host.",
                )
                .params(vec![
                    Param::new("guid", IdlType::U64),
                    Param::new("account", IdlType::U32),
                ])
                .scope(Scope::World),
            Func::new("on-config-load")
                .doc(
                    "The server configuration was loaded. `reload` is `false` for the initial \
                     startup load (this server has no runtime config reload, so it always fires \
                     once with `false`). A world-scoped server event from the world plugin host.",
                )
                .params(vec![Param::new("reload", IdlType::Bool)])
                .scope(Scope::World),
            Func::new("on-world-startup")
                .doc(
                    "The world is up and accepting connections (fires once, right after the world \
                     registry spawns). A world-scoped server event from the world plugin host.",
                )
                .params(Vec::new())
                .scope(Scope::World),
            Func::new("on-world-shutdown")
                .doc(
                    "The server is shutting down (fires once, when the shutdown signal trips, \
                     before the listeners drain). Best-effort: the process may exit before a slow \
                     plugin finishes. A world-scoped server event from the world plugin host.",
                )
                .params(Vec::new())
                .scope(Scope::World),
            Func::new("on-auction-add")
                .doc(
                    "A new auction was listed. `auction` is the auction id, `owner` the seller's \
                     guid, `item` the listed item's template entry, `start_bid`/`buyout` the prices \
                     (buyout 0 = none). A world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("auction", IdlType::U32),
                    Param::new("owner", IdlType::U64),
                    Param::new("item", IdlType::U32),
                    Param::new("start-bid", IdlType::U32),
                    Param::new("buyout", IdlType::U32),
                ])
                .scope(Scope::World),
            Func::new("on-auction-remove")
                .doc(
                    "An auction was cancelled by its owner. `auction` is the auction id, `owner` the \
                     seller's guid, `item` the listed item's entry. A world-scoped server event \
                     from the world plugin host.",
                )
                .params(vec![
                    Param::new("auction", IdlType::U32),
                    Param::new("owner", IdlType::U64),
                    Param::new("item", IdlType::U32),
                ])
                .scope(Scope::World),
            Func::new("on-auction-successful")
                .doc(
                    "An auction sold (a buyout, or a winning bid resolved at expiry). `auction` is \
                     the id, `owner` the seller, `bidder` the winner, `item` the item entry, `price` \
                     the winning amount. A world-scoped server event from the world plugin host.",
                )
                .params(vec![
                    Param::new("auction", IdlType::U32),
                    Param::new("owner", IdlType::U64),
                    Param::new("bidder", IdlType::U64),
                    Param::new("item", IdlType::U32),
                    Param::new("price", IdlType::U32),
                ])
                .scope(Scope::World),
            Func::new("on-auction-expire")
                .doc(
                    "An auction expired with no buyer (the item returns to the owner). `auction` is \
                     the id, `owner` the seller, `item` the item entry. A world-scoped server event \
                     from the world plugin host.",
                )
                .params(vec![
                    Param::new("auction", IdlType::U32),
                    Param::new("owner", IdlType::U64),
                    Param::new("item", IdlType::U32),
                ])
                .scope(Scope::World),
            Func::new("on-command")
                .doc(
                    "One export for all registered commands; the host routes by the registered \
                     verb and passes the argument tail.",
                )
                .params(vec![
                    Param::new("p", player()),
                    Param::new("verb", IdlType::String),
                    Param::new("args", IdlType::String),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-learn-spell")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("spell", IdlType::U32),
                ])
                .returns(IdlType::Bool)
                .scope(Scope::Map),
            Func::new("on-gossip-hello")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("source", IdlType::Named("gossip-source")),
                ])
                .scope(Scope::Map),
            Func::new("on-gossip-select")
                .params(vec![
                    Param::new("p", player()),
                    Param::new("source", IdlType::Named("gossip-source")),
                    Param::new("sender", IdlType::U32),
                    Param::new("action", IdlType::U32),
                    Param::new("code", IdlType::String.option()),
                ])
                .scope(Scope::Map),
        ],
    }
}

/// The tier-1 contract: Player, Item, gossip, lifecycle — the boost-plugin surface.
#[must_use]
pub fn v1() -> Contract {
    Contract {
        package: "mangos:scripting@0.1.0",
        // `lifecycle` is declared before `host`/`events` so their `use lifecycle.{…}` resolve.
        interfaces: vec![game_types(), lifecycle(), host(), events()],
        world: World {
            name: "plugin",
            imports: vec!["game-types", "lifecycle", "host"],
            exports: vec!["events"],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_resource_records_its_unit_parent() {
        // Arrange / Act
        let contract = v1();
        let game = contract
            .interfaces
            .iter()
            .find(|i| i.name == "game-types")
            .expect("game-types interface present");
        let player = game
            .resources
            .iter()
            .find(|r| r.name == "player")
            .expect("player resource present");

        // Assert — the flattened Eluna hierarchy is recorded for the SDK generator.
        assert_eq!(player.parent, Some("unit"));
    }

    #[test]
    fn commands_are_absent_from_the_broadcast_event_enum() {
        // Arrange / Act
        let contract = v1();
        let game = contract
            .interfaces
            .iter()
            .find(|i| i.name == "game-types")
            .expect("game-types");
        let kinds = game
            .enums
            .iter()
            .find(|e| e.name == "player-event-kind")
            .expect("event kinds");

        // Assert — commands are keyed routes, not broadcast events.
        assert!(
            !kinds.cases.iter().any(|c| c.contains("command")),
            "commands must not appear as a broadcast player-event-kind"
        );
    }

    #[test]
    fn events_handing_out_a_live_player_are_map_scoped_in_v1() {
        // Arrange / Act
        let contract = v1();
        let events = contract
            .interfaces
            .iter()
            .find(|i| i.name == "events")
            .expect("events");

        // Assert — the `player` resource lives on the map that owns it and may only be touched
        // from that map's task. So any event that borrows a live `player` MUST dispatch
        // map-scoped; it can never run on the world control plane. Server-wide events
        // (guild/group/auction/character/world lifecycle) carry only plain ids and are
        // world-scoped by design, so this invariant correctly does not constrain them.
        for func in &events.funcs {
            let borrows_player = func
                .params
                .iter()
                .any(|p| matches!(p.ty, IdlType::Borrow("player")));
            if borrows_player {
                assert_eq!(
                    func.scope,
                    Scope::Map,
                    "event `{}` borrows a live `player` and so must be map-scoped",
                    func.name
                );
            }
        }
    }
}
