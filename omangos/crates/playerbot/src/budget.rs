//! Bot money budgeting — the faithful port of `BudgetValues` (how much gold a bot reserves for each
//! need, and how much is therefore "free" to spend on a given purpose).
//!
//! The item valuation uses [`free_money_for`] to gate disenchanting and auction-house listing: a bot
//! only spends on a lower-priority need (e.g. tradeskill reagents, AH deposits) once it has set aside
//! enough for the higher-priority needs ahead of it (repair, ammo, …).
//!
//! This module ports the *chain* logic — [`total_money_needed_for`] and [`free_money_for`] — purely
//! over a `money_needed` closure that supplies each individual need's cost. The per-need costs
//! ([`money_needed_for_formula`] for the level/class formulas, plus host reads for repair / train
//! cost / AH deposits) are supplied by the caller.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/BudgetValues.{h,cpp}

/// What a bot might need to reserve money for. upstream: `enum class NeedMoneyFor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum NeedMoneyFor {
    None = 0,
    Repair = 1,
    Ammo = 2,
    Spells = 3,
    Travel = 4,
    Consumables = 5,
    Gear = 6,
    Guild = 7,
    SkillTraining = 8,
    TradeSkill = 9,
    Ah = 10,
    Mount = 11,
    Anything = 12,
}

/// The priority-ordered needs a bot saves money for before spending on anything lower. A need's
/// "total needed" is its own cost plus every need *ahead of it in this list* (or all of them when the
/// need is not itself a saved need). upstream: `TotalMoneyNeededForValue::saveMoneyFor`.
const SAVE_MONEY_FOR: [NeedMoneyFor; 6] = [
    NeedMoneyFor::Repair,
    NeedMoneyFor::Ammo,
    NeedMoneyFor::Ah,
    NeedMoneyFor::Guild,
    NeedMoneyFor::Spells,
    NeedMoneyFor::Travel,
];

/// `GOLD` in copper.
const GOLD: u32 = 10_000;

/// The money a bot wants for `need` *plus* every higher-priority saved need ahead of it (or all saved
/// needs when `need` is not itself one). `money_needed` supplies each need's standalone cost.
/// upstream: `TotalMoneyNeededForValue::Calculate`.
#[must_use]
pub fn total_money_needed_for(
    need: NeedMoneyFor,
    money_needed: impl Fn(NeedMoneyFor) -> u32,
) -> u32 {
    let mut total = money_needed(need);
    // upstream walks back from `find(need)` to begin(); a missing need (`find == end`) sums all.
    let before = SAVE_MONEY_FOR
        .iter()
        .position(|&n| n == need)
        .unwrap_or(SAVE_MONEY_FOR.len());
    for &also in SAVE_MONEY_FOR.iter().take(before) {
        total = total.saturating_add(money_needed(also));
    }
    total
}

/// How much of the bot's `money` is free to spend on `need` after reserving for higher-priority
/// needs. A bot with an active player master treats all its money as free. `money_needed` supplies
/// each need's standalone cost. upstream: `FreeMoneyForValue::Calculate` (the `BotCheatMask::gold`
/// cheat — which returns a huge constant — is omitted; bots do not cheat on gold here).
#[must_use]
pub fn free_money_for(
    need: NeedMoneyFor,
    money: u32,
    has_master: bool,
    money_needed: impl Fn(NeedMoneyFor) -> u32 + Copy,
) -> u32 {
    if has_master {
        return money;
    }
    let saved = total_money_needed_for(need, money_needed).saturating_sub(money_needed(need));
    money.saturating_sub(saved)
}

/// The level/class-formula component of `money_needed for` — the needs whose cost is a pure function
/// of the bot's class and level. Returns `None` for needs whose cost comes from elsewhere (repair =
/// gear durability, spells/skilltraining/mount = trainer costs, AH = pending-listing deposits, guild =
/// charter/tabard) — the caller supplies those. upstream: the `MoneyNeededForValue::Calculate`
/// formula arms.
#[must_use]
// Distinct needs that happen to share the level^3 formula are kept as separate, commented arms.
#[expect(clippy::match_same_arms)]
pub fn money_needed_for_formula(
    need: NeedMoneyFor,
    bot_class: u8,
    level: u32,
    is_taxi_cheater: bool,
) -> Option<u32> {
    use crate::itempool::equip_filter::class;
    // level^3, used by several arms (overflow-saturating).
    let level_cubed = level.saturating_mul(level).saturating_mul(level);
    match need {
        NeedMoneyFor::None => Some(0),
        // Hunter ammo ≈ level^3 / 10; other classes buy none.
        NeedMoneyFor::Ammo => Some(if bot_class == class::HUNTER {
            level_cubed / 10
        } else {
            0
        }),
        // 15s to cross half a continent, unless the bot rides taxis free.
        NeedMoneyFor::Travel => Some(if is_taxi_cheater { 0 } else { 1500 }),
        NeedMoneyFor::Gear => Some(level_cubed),
        NeedMoneyFor::Consumables => Some(level_cubed / 10),
        NeedMoneyFor::TradeSkill => Some(level_cubed),
        // These need host data the caller supplies.
        NeedMoneyFor::Repair
        | NeedMoneyFor::Spells
        | NeedMoneyFor::SkillTraining
        | NeedMoneyFor::Mount
        | NeedMoneyFor::Ah
        | NeedMoneyFor::Guild
        | NeedMoneyFor::Anything => None,
    }
}

/// The basic-riding training + mount purchase a bot wants once it can ride and lacks a fast enough
/// mount. `train_cost` is the mount-trainer cost ([`NeedMoneyFor::Mount`] also pays training);
/// `max_mount_speed` is the bot's fastest ground mount. Vanilla: basic riding at 40 (40g), epic at
/// 60 (1000g); no flying. upstream: the `NeedMoneyFor::mount` arm of `MoneyNeededForValue`.
#[must_use]
pub fn money_needed_for_mount(level: u32, max_mount_speed: u32, train_cost: u32) -> u32 {
    const BASIC_RIDING_LEVEL: u32 = 40;
    const EPIC_RIDING_LEVEL: u32 = 60;
    const BASIC_MOUNT_COST: u32 = 40 * GOLD;
    const EPIC_MOUNT_COST: u32 = 1000 * GOLD;
    let mut wanted = train_cost;
    if level >= BASIC_RIDING_LEVEL && max_mount_speed < 59 {
        wanted = wanted.saturating_add(BASIC_MOUNT_COST);
    }
    if level >= EPIC_RIDING_LEVEL && max_mount_speed < 99 {
        wanted = wanted.saturating_add(EPIC_MOUNT_COST);
    }
    wanted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::itempool::equip_filter::class;

    /// A money-needed function with a fixed cost per need (so the chain logic is observable).
    fn fixed(
        repair: u32,
        ammo: u32,
        ah: u32,
        guild: u32,
        spells: u32,
        travel: u32,
    ) -> impl Fn(NeedMoneyFor) -> u32 + Copy {
        move |need| match need {
            NeedMoneyFor::Repair => repair,
            NeedMoneyFor::Ammo => ammo,
            NeedMoneyFor::Ah => ah,
            NeedMoneyFor::Guild => guild,
            NeedMoneyFor::Spells => spells,
            NeedMoneyFor::Travel => travel,
            _ => 0,
        }
    }

    #[test]
    fn total_for_a_saved_need_sums_the_higher_priority_ones() {
        // ah is at index 2 → total = ah + repair + ammo.
        let needed = fixed(10, 20, 30, 40, 50, 60);
        assert_eq!(
            total_money_needed_for(NeedMoneyFor::Ah, needed),
            30 + 10 + 20
        );
        // repair is first → total = repair only.
        assert_eq!(total_money_needed_for(NeedMoneyFor::Repair, needed), 10);
    }

    #[test]
    fn total_for_an_unsaved_need_sums_all_saved_needs() {
        // tradeskill is not a saved need → total = tradeskill(0 here) + all six saved.
        let needed = fixed(10, 20, 30, 40, 50, 60);
        assert_eq!(
            total_money_needed_for(NeedMoneyFor::TradeSkill, needed),
            10 + 20 + 30 + 40 + 50 + 60
        );
    }

    #[test]
    fn free_money_is_money_minus_the_reservations() {
        let needed = fixed(10, 20, 30, 40, 50, 60);
        // free for ah = money - (total_ah - ah) = money - (repair+ammo) = 1000 - 30.
        assert_eq!(free_money_for(NeedMoneyFor::Ah, 1000, false, needed), 970);
        // A player-mastered bot has all its money free.
        assert_eq!(free_money_for(NeedMoneyFor::Ah, 1000, true, needed), 1000);
        // Reservations exceeding money clamp to zero.
        assert_eq!(
            free_money_for(NeedMoneyFor::TradeSkill, 100, false, needed),
            0
        );
    }

    #[test]
    fn ammo_budget_is_hunter_only() {
        assert_eq!(
            money_needed_for_formula(NeedMoneyFor::Ammo, class::HUNTER, 60, false),
            Some(60 * 60 * 60 / 10)
        );
        assert_eq!(
            money_needed_for_formula(NeedMoneyFor::Ammo, class::WARRIOR, 60, false),
            Some(0)
        );
    }

    #[test]
    fn travel_budget_respects_the_taxi_cheat() {
        assert_eq!(
            money_needed_for_formula(NeedMoneyFor::Travel, class::MAGE, 30, false),
            Some(1500)
        );
        assert_eq!(
            money_needed_for_formula(NeedMoneyFor::Travel, class::MAGE, 30, true),
            Some(0)
        );
    }

    #[test]
    fn host_supplied_needs_have_no_formula() {
        assert_eq!(
            money_needed_for_formula(NeedMoneyFor::Repair, class::WARRIOR, 60, false),
            None
        );
        assert_eq!(
            money_needed_for_formula(NeedMoneyFor::Spells, class::WARRIOR, 60, false),
            None
        );
    }

    #[test]
    fn mount_budget_adds_basic_then_epic_riding() {
        // Level 40 with no mount → wants basic riding cost (+ train cost).
        assert_eq!(money_needed_for_mount(40, 0, 100), 100 + 40 * GOLD);
        // Level 60 with no mount → basic + epic.
        assert_eq!(money_needed_for_mount(60, 0, 0), 40 * GOLD + 1000 * GOLD);
        // Level 60 already on an epic (100%) mount → nothing extra.
        assert_eq!(money_needed_for_mount(60, 100, 0), 0);
    }
}
