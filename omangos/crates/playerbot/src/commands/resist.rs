//! `resist <fire|frost|nature|shadow|none|?>` — a resistance order: the bot switches its class's
//! resistance aura / totem / aspect to the school, and out of combat puts on a resist outfit named
//! for it (saving what it wore as `noresist` first). `none` undoes both.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/OutfitAction.cpp
//! `ResistAction::Execute` (`ResistStrategyFor`, `FindResistOutfit`, `ChangeResistStrategy`).

use super::{PendingCommand, outfit, reply};
use crate::bot::class_prefs::{ClassPrefs, HunterAspect, PaladinAura, TotemRole};
use crate::bot::settings::ResistOrder;
use crate::bot::state::BotState;
use playerbot_world::World;

/// The outfit a resist order's gear is restored from. upstream: `"noresist"`.
const BACKUP_OUTFIT: &str = "noresist";
/// The schools a resist order may name.
const SCHOOLS: [&str; 4] = ["fire", "frost", "nature", "shadow"];

/// Handle `resist …`.
pub(crate) fn apply<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, text: &str) {
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() || text == "?" {
        let msg = bot.settings.resist.as_ref().map_or_else(
            || "No resist order.".to_owned(),
            |order| match &order.outfit {
                Some(outfit) => format!("Resisting {} (outfit {outfit}).", order.school),
                None => format!("Resisting {}.", order.school),
            },
        );
        reply(bot, pc, &msg);
        return;
    }
    let school = text.strip_prefix("resist").map_or(text.as_str(), str::trim);
    let school = match school {
        "none" | "clear" | "reset" | "off" => None,
        named => {
            let Some(&s) = SCHOOLS.iter().find(|&&s| s == named) else {
                reply(bot, pc, "Usage: resist <fire|frost|nature|shadow|none>");
                return;
            };
            Some(s)
        }
    };
    let previous = bot.settings.resist.take();
    if school.is_none() && previous.is_none() {
        reply(bot, pc, "No resist order.");
        return;
    }

    // The class's resistance spell: restore what the order replaced, then switch to the new school.
    let restore = previous
        .as_ref()
        .map_or(bot.settings.class_prefs, |order| order.restore);
    bot.settings.class_prefs = restore;
    let strategy = school.and_then(|s| switch_to_school(&mut bot.settings.class_prefs, s));

    // The gear: only out of combat.
    let in_combat = bot.self_in_combat();
    let mut backup_missing = false;
    let worn_outfit = if in_combat {
        previous.as_ref().and_then(|order| order.outfit.clone())
    } else {
        let outfit = school.and_then(|s| resist_outfit(bot, s));
        let had_outfit = previous.as_ref().and_then(|order| order.outfit.clone());
        match &outfit {
            Some(name) => {
                if had_outfit.is_none() {
                    outfit::store_worn_as(&bot.interface, BACKUP_OUTFIT);
                } else if had_outfit.as_deref() != Some(name.as_str()) {
                    outfit::equip_named(bot, BACKUP_OUTFIT);
                }
                outfit::equip_named(bot, name);
            }
            None if had_outfit.is_some() => {
                if outfit::has_named(bot, BACKUP_OUTFIT) {
                    outfit::equip_named(bot, BACKUP_OUTFIT);
                } else {
                    backup_missing = true;
                }
            }
            None => {}
        }
        outfit
    };

    let mut msg = match school {
        None => "Resist order cleared".to_owned(),
        Some(s) => {
            let mut msg = format!(
                "Resisting {s}: {}",
                strategy.map_or_else(
                    || format!("no {s} resist spell for my class"),
                    |name| format!("using {name}")
                )
            );
            if !in_combat {
                msg.push_str(&worn_outfit.as_ref().map_or_else(
                    || format!(", no resist outfit (name one {s} or {s}res)"),
                    |name| format!(", equipped outfit {name}"),
                ));
            }
            msg
        }
    };
    if in_combat {
        msg.push_str(", gear will not change in combat");
    }
    if backup_missing {
        msg.push_str(", could not restore my normal gear (no noresist outfit)");
    }
    msg.push('.');

    bot.settings.resist = school.map(|s| ResistOrder {
        school: s,
        outfit: worn_outfit,
        restore,
    });
    reply(bot, pc, &msg);
}

/// Switch `prefs` to the class's resistance spell for `school`, naming it; `None` when the class
/// has none for that school. upstream: `ResistStrategyFor` — paladin `aura <school>` (fire, frost,
/// shadow), shaman the resistance totems (fire, frost, nature), hunter `aspect wild` (nature).
fn switch_to_school(prefs: &mut ClassPrefs, school: &str) -> Option<&'static str> {
    match prefs {
        ClassPrefs::Paladin(paladin) => {
            let (aura, name) = match school {
                "fire" => (PaladinAura::FireResistance, "aura fire"),
                "frost" => (PaladinAura::FrostResistance, "aura frost"),
                "shadow" => (PaladinAura::ShadowResistance, "aura shadow"),
                _ => return None,
            };
            paladin.aura = Some(aura);
            Some(name)
        }
        ClassPrefs::Shaman(shaman) => {
            let (role, name) = match school {
                "fire" => (TotemRole::FireResistance, "totem fire resistance"),
                "frost" => (TotemRole::FrostResistance, "totem frost resistance"),
                "nature" => (TotemRole::NatureResistance, "totem nature resistance"),
                _ => return None,
            };
            shaman.set(role.slot(), Some(role));
            Some(name)
        }
        ClassPrefs::Hunter(hunter) if school == "nature" => {
            hunter.aspect = Some(HunterAspect::Wild);
            Some("aspect wild")
        }
        _ => None,
    }
}

/// The bot's stored outfit for `school`, by the names upstream looks for: `<school>`,
/// `<school>res`, `resist<school>`, `<school>resist`. upstream: `FindResistOutfit`.
fn resist_outfit<W: World + 'static>(bot: &BotState<W>, school: &str) -> Option<String> {
    [
        school.to_owned(),
        format!("{school}res"),
        format!("resist{school}"),
        format!("{school}resist"),
    ]
    .into_iter()
    .find(|name| outfit::has_named(bot, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::class_prefs::{HunterPrefs, PaladinPrefs};

    #[test]
    fn each_class_takes_its_own_resistance_spell() {
        let mut paladin = ClassPrefs::Paladin(PaladinPrefs::default());
        assert_eq!(switch_to_school(&mut paladin, "fire"), Some("aura fire"));
        assert!(
            matches!(paladin, ClassPrefs::Paladin(p) if p.aura == Some(PaladinAura::FireResistance))
        );
        assert_eq!(switch_to_school(&mut paladin, "nature"), None);

        let mut hunter = ClassPrefs::Hunter(HunterPrefs::default());
        assert_eq!(switch_to_school(&mut hunter, "nature"), Some("aspect wild"));
        assert_eq!(switch_to_school(&mut hunter, "fire"), None);

        let mut rogue = ClassPrefs::None;
        assert_eq!(switch_to_school(&mut rogue, "shadow"), None);
    }
}
