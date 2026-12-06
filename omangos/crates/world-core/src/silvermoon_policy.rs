//! Silvermoon policies: the standing rules a player sets for their own characters in the
//! `SilvermoonBrain` addon (the Policies window and the bag window's item rules), sent as
//! `.bot pol <command>` and echoed back as the `"SMPOL"` addon message.
//!
//! This module is the pure half: the policy record, its wire/storage encoding (one string,
//! `key=value;...`, the same text the addon parses and the old server stored), and the command
//! parser. Storage and the in-game effects live in `world/silvermoon_policy_ops.rs`.
//!
//! upstream (the Silvermoon C++ playerbots fork): `strategy/silvermoon/Policies.cpp`
//! (`Encode`, `Decode`, `SilvermoonPolicyCommand`, `SilvermoonSendPolicyPanel`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// What an item rule does with the item. upstream: `SilvermoonPolicy::items` action codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemAction {
    /// 1: sold at the next vendor in reach.
    Sell,
    /// 2: taken to the auction house.
    Auction,
    /// 3: destroyed as soon as it is in the bags.
    Destroy,
    /// 4: never sold, auctioned or destroyed by the character's own rules.
    Keep,
    /// 5: put in the bank.
    Bank,
}

impl ItemAction {
    /// The numeric code used on the wire and in storage.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Sell => 1,
            Self::Auction => 2,
            Self::Destroy => 3,
            Self::Keep => 4,
            Self::Bank => 5,
        }
    }

    /// The action for a numeric code, `None` for an unknown one.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Sell),
            2 => Some(Self::Auction),
            3 => Some(Self::Destroy),
            4 => Some(Self::Keep),
            5 => Some(Self::Bank),
            _ => None,
        }
    }

    /// The action for the addon's command word (`sell`, `ah`, `destroy`, `keep`, `bank`).
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "sell" => Some(Self::Sell),
            "ah" => Some(Self::Auction),
            "destroy" => Some(Self::Destroy),
            "keep" => Some(Self::Keep),
            "bank" => Some(Self::Bank),
            _ => None,
        }
    }
}

/// One item rule: what to do, and whether it stays (`always`) or ends once none of the item is
/// left (`once`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemRule {
    /// What happens to the item.
    pub action: ItemAction,
    /// `true` = always; `false` = once (removed when none is left, or right after a destroy).
    pub always: bool,
}

/// A character's policies. Field meanings follow upstream `SilvermoonPolicy`; a zero value means
/// "the character's own default" unless noted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilvermoonPolicy {
    /// Zone allow-list (empty = the character picks zones itself).
    pub allowed_zones: BTreeSet<u32>,
    /// Eat until this % health (0 = full).
    pub eat_to: u8,
    /// Drink until this % mana (0 = full).
    pub drink_to: u8,
    /// Bit 1: avoid mobs while travelling; bit 2: grey mobs allowed while travelling.
    pub travel: u8,
    /// Class abilities (first-rank spell id) never to train.
    pub blocked_spells: BTreeSet<u32>,
    /// Flee from this many mobs (0 = default).
    pub flee_mobs: u8,
    /// Flee below this % health (0 = default).
    pub flee_health: u8,
    /// Drink a healing potion below this % health (0 = default).
    pub potion_at: u8,
    /// Disenchant green gear it won't wear.
    pub disenchant: bool,
    /// Trade goods: 2 keep what its professions use (default), 1 keep all, 0 none.
    pub trade_goods: u8,
    /// Copper worth of auction items that sends it on an AH trip (0 = off).
    pub ah_gold: u32,
    /// Share of its money it may spend on one upgrade (0 = default).
    pub upgrade_pct: u8,
    /// Weapon skill -> 1 train, 2 avoid.
    pub weapons: BTreeMap<u32, u8>,
    /// Bit 1: don't buy bags; bit 2: replace small bags with bigger ones.
    pub bags: u8,
    /// Go to a vendor when this many bag slots or fewer are free (0 = off).
    pub vendor_slots: u8,
    /// Ask before equipping upgrades.
    pub ask_equip: bool,
    /// Item rules by item template id.
    pub items: BTreeMap<u32, ItemRule>,
    /// Custom rotation: ability name and condition bits, in priority order (empty = class default).
    pub rotation: Vec<(String, u16)>,
}

impl Default for SilvermoonPolicy {
    fn default() -> Self {
        Self {
            allowed_zones: BTreeSet::new(),
            eat_to: 0,
            drink_to: 0,
            travel: 0,
            blocked_spells: BTreeSet::new(),
            flee_mobs: 0,
            flee_health: 0,
            potion_at: 0,
            disenchant: false,
            trade_goods: 2,
            ah_gold: 0,
            upgrade_pct: 0,
            weapons: BTreeMap::new(),
            bags: 0,
            vendor_slots: 0,
            ask_equip: false,
            items: BTreeMap::new(),
            rotation: Vec::new(),
        }
    }
}

/// Most rotation entries a list may hold. upstream: `SilvermoonPolicyCommand` (`list.size() < 24`).
pub const MAX_ROTATION: usize = 24;
/// Highest rotation condition value. upstream: `std::min(1535, ...)`.
const MAX_COND: u16 = 1535;
/// Characters of `"SMPOL"` state per addon message (the client drops lines over 255).
pub const PANEL_PIECE: usize = 200;

fn join<T: std::fmt::Display>(items: impl IntoIterator<Item = T>) -> String {
    items
        .into_iter()
        .map(|item| item.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn clamp_u8(text: &str, min: i64, max: i64) -> u8 {
    let value = text.trim().parse::<i64>().unwrap_or(0).clamp(min, max);
    u8::try_from(value).unwrap_or(0)
}

fn parse_u32(text: &str) -> u32 {
    text.trim().parse::<u32>().unwrap_or(0)
}

/// Parses one rotation entry `Name:cond` (a bare name is condition 0). `None` for an empty name or
/// one that would break the encoding.
fn rotation_entry(entry: &str) -> Option<(String, u16)> {
    let (name, cond) = match entry.rfind(':') {
        Some(at) => (
            entry.get(..at).unwrap_or(""),
            entry
                .get(at + 1..)
                .unwrap_or("")
                .trim()
                .parse::<i64>()
                .unwrap_or(0)
                .clamp(0, i64::from(MAX_COND)),
        ),
        None => (entry, 0),
    };
    let name = name.trim();
    if name.is_empty() || name.contains([';', '=', ',']) {
        return None;
    }
    Some((name.to_owned(), u16::try_from(cond).unwrap_or(0)))
}

impl SilvermoonPolicy {
    /// The state string the addon parses (and the storage format). Key order and spelling are
    /// upstream's `Encode`.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = String::new();
        let items =
            join(self.items.iter().map(|(id, rule)| {
                format!("{id}:{}:{}", rule.action.code(), u8::from(rule.always))
            }));
        let weapons = join(
            self.weapons
                .iter()
                .map(|(skill, mode)| format!("{skill}:{mode}")),
        );
        let rotation = join(
            self.rotation
                .iter()
                .map(|(name, cond)| format!("{name}:{cond}")),
        );
        let _ = write!(
            out,
            "za={};et={};dt={};tv={};pt={};ds={};tg={};sb={};it={};ae={};bg={};fm={};fh={};ah={};up={};vs={};ws={};rb={}",
            join(&self.allowed_zones),
            self.eat_to,
            self.drink_to,
            self.travel,
            self.potion_at,
            u8::from(self.disenchant),
            self.trade_goods,
            join(&self.blocked_spells),
            items,
            u8::from(self.ask_equip),
            self.bags,
            self.flee_mobs,
            self.flee_health,
            self.ah_gold,
            self.upgrade_pct,
            self.vendor_slots,
            weapons,
            rotation,
        );
        out
    }

    /// Reads a stored state string. Unknown keys and malformed entries are skipped, as upstream.
    #[must_use]
    pub fn decode(data: &str) -> Self {
        let mut p = Self::default();
        for part in data.split(';') {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            let num = || value.trim().parse::<i64>().unwrap_or(0);
            let byte = || u8::try_from(num().clamp(0, 255)).unwrap_or(0);
            match key {
                "fm" => p.flee_mobs = byte(),
                "bg" => p.bags = byte(),
                "vs" => p.vendor_slots = byte(),
                "ae" => p.ask_equip = num() != 0,
                "fh" => p.flee_health = byte(),
                "et" => p.eat_to = byte(),
                "dt" => p.drink_to = byte(),
                "tv" => p.travel = byte(),
                "pt" => p.potion_at = byte(),
                "ds" => p.disenchant = num() != 0,
                "tg" => p.trade_goods = byte(),
                "ah" => p.ah_gold = parse_u32(value),
                "up" => p.upgrade_pct = byte(),
                "sb" => {
                    p.blocked_spells = value
                        .split(',')
                        .map(parse_u32)
                        .filter(|&v| v != 0)
                        .collect();
                }
                "za" => {
                    p.allowed_zones = value
                        .split(',')
                        .map(parse_u32)
                        .filter(|&v| v != 0)
                        .collect();
                }
                "ws" => {
                    for entry in value.split(',') {
                        if let Some((skill, mode)) = entry.split_once(':') {
                            p.weapons.insert(parse_u32(skill), clamp_u8(mode, 0, 255));
                        }
                    }
                }
                "it" => {
                    for entry in value.split(',') {
                        let mut fields = entry.split(':').map(parse_u32);
                        if let (Some(id), Some(code), Some(always)) =
                            (fields.next(), fields.next(), fields.next())
                            && id != 0
                            && let Some(action) =
                                u8::try_from(code).ok().and_then(ItemAction::from_code)
                        {
                            p.items.insert(
                                id,
                                ItemRule {
                                    action,
                                    always: always != 0,
                                },
                            );
                        }
                    }
                }
                "rb" => {
                    p.rotation = value
                        .split(',')
                        .filter_map(rotation_entry)
                        .take(MAX_ROTATION)
                        .collect();
                }
                _ => {}
            }
        }
        p
    }

    /// The state as `"SMPOL"` message bodies, `<i>/<n>:<piece>` of at most [`PANEL_PIECE`]
    /// characters each (the encoding is ASCII apart from rotation names, which are cut on a char
    /// boundary). upstream: `SilvermoonSendPolicyPanel`.
    #[must_use]
    pub fn panel_pieces(&self) -> Vec<String> {
        let data = self.encode();
        let mut pieces: Vec<&str> = Vec::new();
        let mut rest = data.as_str();
        while !rest.is_empty() {
            let mut cut = rest.len().min(PANEL_PIECE);
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            let (head, tail) = rest.split_at(cut);
            pieces.push(head);
            rest = tail;
        }
        if pieces.is_empty() {
            pieces.push("");
        }
        let n = pieces.len();
        pieces
            .iter()
            .enumerate()
            .map(|(i, piece)| format!("{}/{n}:{piece}", i + 1))
            .collect()
    }
}

/// What a `.bot pol` command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyChange {
    /// The policy changed and must be saved; the text is the character's confirmation.
    Changed(String),
    /// The rotation changed (saved like any change; the bot host's copy must follow too).
    Rotation(String),
    /// Not a policy-changing command (or malformed): nothing to save.
    Unhandled,
}

/// Applies one `.bot pol` command to `p`. upstream: `SilvermoonPolicyCommand` (minus the
/// `equip yes|no` answer, which belongs to the unported ask-before-equipping flow).
#[must_use]
#[expect(clippy::too_many_lines)]
pub fn apply_command(p: &mut SilvermoonPolicy, param: &str) -> PolicyChange {
    let param = param.trim();
    // "rot clear" / "rot Name:cond,..." / "rot+ ..." — names have spaces, so read before splitting.
    if let Some(rest) = param
        .strip_prefix("rot+ ")
        .or_else(|| param.strip_prefix("rot "))
    {
        let append = param.starts_with("rot+ ");
        let list: Vec<(String, u16)> = if rest.trim() == "clear" {
            Vec::new()
        } else {
            rest.split(',')
                .filter_map(rotation_entry)
                .take(MAX_ROTATION)
                .collect()
        };
        if append {
            for entry in list {
                if p.rotation.len() < MAX_ROTATION {
                    p.rotation.push(entry);
                }
            }
        } else {
            p.rotation = list;
        }
        return PolicyChange::Rotation(if p.rotation.is_empty() {
            "Rotation cleared: I fight with my class's own rotation.".to_owned()
        } else {
            format!(
                "Rotation set: {} abilities, in your order.",
                p.rotation.len()
            )
        });
    }
    let words: Vec<&str> = param.split_whitespace().collect();
    let k = words.first().copied().unwrap_or("");
    let v1 = words.get(1).copied().unwrap_or("");
    let v2 = words.get(2).copied().unwrap_or("");
    let n = words.len();
    let reply: String = match (k, n) {
        ("zone", 2) if v1 == "clear" => {
            p.allowed_zones.clear();
            "Zone list off: I pick zones myself.".to_owned()
        }
        ("zone", 3) => {
            let zone = parse_u32(v1);
            if v2 == "on" {
                p.allowed_zones.insert(zone);
            } else {
                p.allowed_zones.remove(&zone);
            }
            if p.allowed_zones.is_empty() {
                "Zone list off: I pick zones myself.".to_owned()
            } else {
                "Zones updated: I'll stay in ticked zones from my next move.".to_owned()
            }
        }
        ("spell", 3) => {
            let first = parse_u32(v1);
            if first == 0 {
                return PolicyChange::Unhandled;
            }
            if v2 == "off" {
                p.blocked_spells.insert(first);
                "That skill: I won't train it.".to_owned()
            } else {
                p.blocked_spells.remove(&first);
                "That skill: I'll train it.".to_owned()
            }
        }
        ("travel", 3) if v1 == "avoid" => {
            p.travel = if v2 == "on" {
                p.travel | 1
            } else {
                p.travel & !1
            };
            if v2 == "on" {
                "I'll leave mobs alone while travelling.".to_owned()
            } else {
                "I may fight mobs on the way again.".to_owned()
            }
        }
        ("travel", 3) if v1 == "grey" => {
            p.travel = if v2 == "on" {
                p.travel & !2
            } else {
                p.travel | 2
            };
            if v2 == "on" {
                "I'll ignore grey mobs while travelling.".to_owned()
            } else {
                "I may fight grey mobs on the way.".to_owned()
            }
        }
        ("eat", 2) => {
            p.eat_to = clamp_u8(v1, 25, 100);
            format!("Eating until health {}%.", p.eat_to)
        }
        ("drink", 2) => {
            p.drink_to = clamp_u8(v1, 25, 100);
            format!("Drinking until mana {}%.", p.drink_to)
        }
        ("flee", 3) if v1 == "mobs" => {
            p.flee_mobs = clamp_u8(v2, 1, 9);
            format!("I'll flee from {} or more mobs.", p.flee_mobs)
        }
        ("flee", 3) if v1 == "health" => {
            p.flee_health = clamp_u8(v2, 5, 90);
            format!("I'll flee below {}% health.", p.flee_health)
        }
        ("tradegoods", 2) => {
            p.trade_goods = match v1 {
                "all" => 1,
                "prof" => 2,
                _ => 0,
            };
            match p.trade_goods {
                1 => "I'll keep all trade goods.",
                2 => "I'll keep trade goods my professions use.",
                _ => "I'll sell or auction trade goods.",
            }
            .to_owned()
        }
        ("disenchant", 2) => {
            p.disenchant = v1 == "on";
            if p.disenchant {
                "I'll disenchant green gear I won't wear (with Enchanting).".to_owned()
            } else {
                "I won't disenchant gear.".to_owned()
            }
        }
        ("potion", 2) => {
            p.potion_at = clamp_u8(v1, 5, 90);
            format!("I'll drink a healing potion below {}% health.", p.potion_at)
        }
        ("ah", 2) => {
            let gold = v1.trim().parse::<i64>().unwrap_or(0).clamp(0, 400_000);
            p.ah_gold = u32::try_from(gold * 10_000).unwrap_or(0);
            "Auction house trip updated.".to_owned()
        }
        ("vendorslots", 2) => {
            p.vendor_slots = clamp_u8(v1, 0, 20);
            if p.vendor_slots == 0 {
                "I'll go to a vendor when I decide to.".to_owned()
            } else {
                format!(
                    "I'll go to a vendor when {} or fewer bag slots are free.",
                    p.vendor_slots
                )
            }
        }
        ("upgrade", 2) => {
            p.upgrade_pct = clamp_u8(v1, 0, 100);
            "Upgrade budget updated.".to_owned()
        }
        ("weapon", 3) => {
            let skill = parse_u32(v1);
            match v2 {
                "train" => {
                    p.weapons.insert(skill, 1);
                }
                "avoid" => {
                    p.weapons.insert(skill, 2);
                }
                _ => {
                    p.weapons.remove(&skill);
                }
            }
            "Weapon skills updated.".to_owned()
        }
        ("askequip", 2) => {
            p.ask_equip = v1 == "on";
            if p.ask_equip {
                "I'll ask before equipping upgrades (an hour, then I decide).".to_owned()
            } else {
                "I'll equip upgrades myself.".to_owned()
            }
        }
        ("bags", 3) => {
            match v1 {
                // the bit means "don't buy"
                "buy" => p.bags = if v2 == "off" { p.bags | 1 } else { p.bags & !1 },
                "bigger" => p.bags = if v2 == "on" { p.bags | 2 } else { p.bags & !2 },
                _ => return PolicyChange::Unhandled,
            }
            "Bag rules updated.".to_owned()
        }
        // pol item <id> sell|ah|destroy|keep|bank|clear [once|always]
        ("item", 2..) => {
            let item = parse_u32(v1);
            if item == 0 {
                return PolicyChange::Unhandled;
            }
            let freq = words.get(3).copied().unwrap_or("");
            match ItemAction::from_word(v2) {
                None => {
                    p.items.remove(&item);
                    "Item rule cleared.".to_owned()
                }
                Some(action) => {
                    let always = freq != "once";
                    p.items.insert(item, ItemRule { action, always });
                    format!(
                        "Item rule set: {v2}{}",
                        if always { " always." } else { " once." }
                    )
                }
            }
        }
        ("reset", 1) => {
            *p = SilvermoonPolicy::default();
            return PolicyChange::Rotation("Policies reset.".to_owned());
        }
        _ => return PolicyChange::Unhandled,
    };
    PolicyChange::Changed(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode_round_trips_every_field() {
        let mut p = SilvermoonPolicy::default();
        for cmd in [
            "zone 40 on",
            "zone 12 on",
            "eat 80",
            "drink 60",
            "travel avoid on",
            "travel grey off",
            "spell 133 off",
            "flee mobs 3",
            "flee health 25",
            "potion 30",
            "disenchant on",
            "tradegoods all",
            "ah 5",
            "upgrade 40",
            "weapon 43 train",
            "weapon 44 avoid",
            "bags buy off",
            "bags bigger on",
            "vendorslots 4",
            "askequip on",
            "item 2589 sell always",
            "item 4306 keep once",
            "item 6948 destroy",
            "rot Sinister Strike:0,Eviscerate:1280",
        ] {
            assert_ne!(apply_command(&mut p, cmd), PolicyChange::Unhandled, "{cmd}");
        }
        let text = p.encode();
        assert_eq!(SilvermoonPolicy::decode(&text), p);
        assert!(text.contains("it=2589:1:1,4306:4:0,6948:3:1"), "{text}");
        assert!(text.contains("vs=4"), "{text}");
        assert!(text.contains("bg=3"), "{text}");
        assert!(
            text.ends_with("rb=Sinister Strike:0,Eviscerate:1280"),
            "{text}"
        );
    }

    #[test]
    fn decodes_the_old_servers_stored_text() {
        let p = SilvermoonPolicy::decode(
            "za=;et=0;dt=0;tv=0;pt=0;ds=0;tg=2;sb=;it=159:1:1,2287:3:0;ae=0;bg=0;fm=0;fh=0;ah=0;up=0;vs=6;ws=;rb=",
        );
        assert_eq!(p.vendor_slots, 6);
        assert_eq!(
            p.items.get(&2287),
            Some(&ItemRule {
                action: ItemAction::Destroy,
                always: false
            })
        );
        assert!(p.rotation.is_empty());
    }

    #[test]
    fn item_clear_removes_the_rule() {
        let mut p = SilvermoonPolicy::default();
        let _ = apply_command(&mut p, "item 2589 ah always");
        assert_eq!(p.items.len(), 1);
        assert!(matches!(
            apply_command(&mut p, "item 2589 clear"),
            PolicyChange::Changed(_)
        ));
        assert!(p.items.is_empty());
    }

    #[test]
    fn rotation_commands_are_reported_as_rotation_changes() {
        let mut p = SilvermoonPolicy::default();
        assert!(matches!(
            apply_command(&mut p, "rot Fireball:0"),
            PolicyChange::Rotation(_)
        ));
        assert!(matches!(
            apply_command(&mut p, "rot+ Frost Nova:64"),
            PolicyChange::Rotation(_)
        ));
        assert_eq!(p.rotation.len(), 2);
        assert!(matches!(
            apply_command(&mut p, "rot clear"),
            PolicyChange::Rotation(_)
        ));
        assert!(p.rotation.is_empty());
    }

    #[test]
    fn non_policy_commands_are_unhandled() {
        let mut p = SilvermoonPolicy::default();
        for cmd in [
            "show",
            "log",
            "spells",
            "market",
            "rotdefault",
            "item x sell",
            "bags odd on",
        ] {
            assert_eq!(apply_command(&mut p, cmd), PolicyChange::Unhandled, "{cmd}");
        }
        assert_eq!(p, SilvermoonPolicy::default());
    }

    #[test]
    fn panel_pieces_stay_under_the_addon_limit_and_rejoin() {
        let mut p = SilvermoonPolicy::default();
        for id in 1..60 {
            p.items.insert(
                id * 101,
                ItemRule {
                    action: ItemAction::Sell,
                    always: true,
                },
            );
        }
        let pieces = p.panel_pieces();
        assert!(pieces.len() > 1);
        let mut whole = String::new();
        for (i, piece) in pieces.iter().enumerate() {
            let (head, body) = piece.split_once(':').expect("i/n prefix");
            assert_eq!(head, format!("{}/{}", i + 1, pieces.len()));
            assert!(body.len() <= PANEL_PIECE);
            whole.push_str(body);
        }
        assert_eq!(whole, p.encode());
    }
}
