//! Profession-specialization trainers: blacksmithing (weaponsmith/armorsmith, then
//! hammer/axe/sword) and leatherworking (dragonscale/elemental/tribal). The gossip menu a trainer
//! shows depends on the player's skill, level, reputation, known specializations, and which trainer
//! entry it is; learning casts the trainer's learn-spell (the engine's `SPELL_EFFECT_LEARN_SPELL`
//! grants the specialization), and unlearning a leatherworking spec charges a level-scaled fee.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npc_professions.cpp`
//! [`npc_prof_blacksmith`, `npc_prof_leather`].
//!
//! Faithful-port notes: the upstream learn/unlearn item costs and box texts are not carried by the
//! 1.12 `SMSG_GOSSIP_MESSAGE` wire (no per-item money/box fields), so the fee is enforced
//! server-side on selection. The unlearn-wrapper spells (`S_UNLEARN_*`, 36328–41559) and their
//! recipe spells are TBC ids absent from the vanilla spell data the upstream `CastSpell` /
//! `ProfessionUnlearnSpells` / `EquippedOk` rely on; we therefore remove the specialization spell
//! directly. Blacksmith specialization *unlearn* is left as the upstream no-op — its action menu has
//! no case for those actions, so the confirmation simply closes.

use std::collections::HashMap;

use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GossipRow, gossip_action, gossip_icon, gossip_sender};
use world_core::world::ScriptCtx;

// Specialization spells the player ends up knowing. upstream: enum SpecializationSpells.
const S_WEAPON: u32 = 9787;
const S_ARMOR: u32 = 9788;
const S_HAMMER: u32 = 17040;
const S_AXE: u32 = 17041;
const S_SWORD: u32 = 17039;
const S_LEARN_WEAPON: u32 = 9789;
const S_LEARN_ARMOR: u32 = 9790;
const S_LEARN_HAMMER: u32 = 17044;
const S_LEARN_AXE: u32 = 17043;
const S_LEARN_SWORD: u32 = 17042;
const REP_ARMOR: u32 = 46;
const REP_WEAPON: u32 = 289;

const S_DRAGON: u32 = 10656;
const S_ELEMENTAL: u32 = 10658;
const S_TRIBAL: u32 = 10660;
const S_LEARN_DRAGON: u32 = 10657;
const S_LEARN_ELEMENTAL: u32 = 10659;
const S_LEARN_TRIBAL: u32 = 10661;

// Specialization quests gating leatherworking re-learn. upstream: enum SpecializationQuests.
const Q_DRAGON_ALLY: u32 = 5141;
const Q_DRAGON_HORDE: u32 = 5145;
const Q_ELEMENTAL_ALLY: u32 = 5144;
const Q_ELEMENTAL_HORDE: u32 = 5146;
const Q_TRIBAL_ALLY: u32 = 5143;
const Q_TRIBAL_HORDE: u32 = 5148;

// Trainer creature entries. upstream: enum SpecializationTrainers.
const N_TRAINER_SMITHOMNI1: u32 = 11145;
const N_TRAINER_SMITHOMNI2: u32 = 11176;
const N_TRAINER_WEAPON1: u32 = 11146;
const N_TRAINER_WEAPON2: u32 = 11178;
const N_TRAINER_ARMOR1: u32 = 5164;
const N_TRAINER_ARMOR2: u32 = 11177;
const N_TRAINER_HAMMER: u32 = 11191;
const N_TRAINER_AXE: u32 = 11192;
const N_TRAINER_SWORD: u32 = 11193;
const N_TRAINER_DRAGON1: u32 = 7866;
const N_TRAINER_DRAGON2: u32 = 7867;
const N_TRAINER_ELEMENTAL1: u32 = 7868;
const N_TRAINER_ELEMENTAL2: u32 = 7869;
const N_TRAINER_TRIBAL1: u32 = 7870;
const N_TRAINER_TRIBAL2: u32 = 7871;

/// `SKILL_BLACKSMITHING` / `SKILL_LEATHERWORKING`. upstream: SharedDefines.h.
const SKILL_BLACKSMITHING: u16 = 164;
const SKILL_LEATHERWORKING: u16 = 165;
/// `REP_FRIENDLY` on the 0-hated … 7-exalted rank scale. upstream: SharedDefines.h `ReputationRank`.
const REP_FRIENDLY: u8 = 4;

// Gossip row texts. upstream: the GOSSIP_* #defines.
const GOSSIP_ARMOR_LEARN: &str = "Please teach me how to become an Armorsmith";
const GOSSIP_WEAPON_LEARN: &str = "Please teach me how to become a Weaponsmith";
const GOSSIP_WEAPON_UNLEARN: &str = "I wish to unlearn the art of Weaponsmithing";
const GOSSIP_ARMOR_UNLEARN: &str = "I wish to unlearn the art of Armorsmithing";
const GOSSIP_LEARN_HAMMER: &str = "Please teach me how to become a Hammersmith, Lilith";
const GOSSIP_UNLEARN_HAMMER: &str = "I wish to unlearn Hammersmithing";
const GOSSIP_LEARN_AXE: &str = "Please teach me how to become an Axesmith, Kilram";
const GOSSIP_UNLEARN_AXE: &str = "I wish to unlearn Axesmithing";
const GOSSIP_LEARN_SWORD: &str = "Please teach me how to become a Swordsmith, Seril";
const GOSSIP_UNLEARN_SWORD: &str = "I wish to unlearn Swordsmithing";
const GOSSIP_UNLEARN_SMITH_SPEC: &str = "I wish to unlearn my blacksmith specialty";
const GOSSIP_UNLEARN_DRAGON: &str =
    "I wish to unlearn my Dragonscale Leatherworking specialization!";
const GOSSIP_LEARN_DRAGON: &str = "Please teach me how to become a Dragonscale leatherworker.";
const GOSSIP_UNLEARN_ELEMENTAL: &str =
    "I wish to unlearn my Elemental Leatherworking specialization!";
const GOSSIP_LEARN_ELEMENTAL: &str = "Please teach me how to become an Elemental leatherworker.";
const GOSSIP_UNLEARN_TRIBAL: &str = "I wish to unlearn my Tribal Leatherworking specialization!";
const GOSSIP_LEARN_TRIBAL: &str = "Please teach me how to become a Tribal leatherworker.";

/// The level-scaled unlearn fee (copper) for a blacksmith/leatherworking specialization.
/// upstream: `GetUnlearnCostMedium`.
fn unlearn_cost_medium(level: u8) -> u32 {
    if level < 51 {
        250_000
    } else if level < 66 {
        500_000
    } else {
        1_000_000
    }
}

/// Whether the player already holds a blacksmith weapon sub-specialization. upstream: `HasWeaponSub`.
fn has_weapon_sub(ctx: &ScriptCtx<'_>, player: ObjectGuid) -> bool {
    ctx.player_has_spell(player, S_HAMMER)
        || ctx.player_has_spell(player, S_AXE)
        || ctx.player_has_spell(player, S_SWORD)
}

/// The two service rows every profession trainer offers when it also sells or trains. Upstream
/// hardcodes both strings; there is no `gossip_texts` id for either.
/// upstream: `sc_gossip.h:12-13` [`GOSSIP_TEXT_BROWSE_GOODS`] / [`GOSSIP_TEXT_TRAIN`].
const GOSSIP_TEXT_BROWSE_GOODS: &str = "I'd like to browse your goods.";
const GOSSIP_TEXT_TRAIN: &str = "Train me!";

/// The two script-local `sender` ids these trainers route on, beside `gossip_sender::MAIN`.
/// upstream: `npc_professions.cpp:56-58` [`GOSSIP_SENDER_LEARN`] / [`GOSSIP_SENDER_UNLEARN`] /
/// [`GOSSIP_SENDER_CHECK`] — file-local `#define`s, not `sc_gossip.h` ids.
const GOSSIP_SENDER_LEARN: u32 = 50;
const GOSSIP_SENDER_UNLEARN: u32 = 51;
const GOSSIP_SENDER_CHECK: u32 = 52;

/// One offered gossip row's effect, looked up by the `(sender, action)` the row carries — never by
/// where it landed, since every row here is individually conditional.
#[derive(Clone, Copy)]
enum Action {
    /// Learn a specialization by casting its learn-spell (engine grants the spec).
    Learn(u32),
    /// First click of the two-step blacksmith weapon-spec learn: re-show a one-row confirm.
    ConfirmLearn(u32),
    /// Charge the fee and remove a leatherworking specialization (+ its recipes).
    UnlearnSpec { spec: u32, cost: u32 },
    /// Open the vendor window (the "browse your goods" row).
    /// upstream: `SendActionMenu_*`'s `GOSSIP_ACTION_TRADE` -> `SEND_VENDORLIST`.
    OpenVendor,
    /// Open the trainer window (the "Train me!" row).
    /// upstream: `SendActionMenu_*`'s `GOSSIP_ACTION_TRAIN` -> `SEND_TRAINERLIST`.
    OpenTrainer,
    /// An upstream no-op (blacksmith spec unlearn has no action handler): just close.
    Close,
}

/// The "browse your goods" row: a brown bag routed to `GOSSIP_ACTION_TRADE`. A chat bubble or an
/// `INFO_DEF` action here would draw a shop as one more line of dialogue and open nothing.
/// upstream: `ADD_GOSSIP_ITEM(GOSSIP_ICON_VENDOR, GOSSIP_TEXT_BROWSE_GOODS, GOSSIP_SENDER_MAIN,
/// GOSSIP_ACTION_TRADE)` (`npc_professions.cpp:283`, `:500`).
const fn vendor_row() -> Row<'static> {
    (
        GOSSIP_TEXT_BROWSE_GOODS,
        gossip_icon::VENDOR,
        (gossip_sender::MAIN, gossip_action::TRADE),
        Action::OpenVendor,
    )
}

/// The "Train me!" row: the trainer book routed to `GOSSIP_ACTION_TRAIN`.
/// upstream: `ADD_GOSSIP_ITEM(GOSSIP_ICON_TRAINER, GOSSIP_TEXT_TRAIN, GOSSIP_SENDER_MAIN,
/// GOSSIP_ACTION_TRAIN)` (`npc_professions.cpp:304`, `:313`, `:513`, `:525`, `:536`).
const fn trainer_row() -> Row<'static> {
    (
        GOSSIP_TEXT_TRAIN,
        gossip_icon::TRAINER,
        (gossip_sender::MAIN, gossip_action::TRAIN),
        Action::OpenTrainer,
    )
}

/// Adds the "browse your goods" row when this trainer also sells. It leads the menu because
/// upstream adds it before every conditional row. upstream: the `if (pCreature->isVendor())` at the
/// top of `GossipHello_npc_prof_blacksmith` (:283) and `GossipHello_npc_prof_leather` (:500).
fn push_vendor_row(ctx: &ScriptCtx<'_>, rows: &mut Vec<Row<'_>>) {
    if ctx.is_vendor() {
        rows.push(vendor_row());
    }
}

/// Blacksmithing specialization trainer. upstream: `npc_prof_blacksmith`.
#[derive(Default)]
pub struct ProfBlacksmithAi {
    /// What each `(sender, action)` currently offered to a player does. upstream: the implicit
    /// `GossipMenu` state between `GossipHello`/`GossipSelect`.
    menus: HashMap<ObjectGuid, Vec<(Route, Action)>>,
}

impl CreatureScript for ProfBlacksmithAi {
    // One `rows.push` per upstream `ADD_GOSSIP_ITEM`, in upstream's order — the length is the row
    // count, not branching complexity, and splitting it would hide the one-for-one correspondence
    // this port is checked against.
    #[expect(clippy::too_many_lines)]
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        let entry = ctx.entry();
        // upstream: the `if (creature->isQuestGiver()) PrepareQuestMenu(...)` this hello opens with.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        let mut rows: Vec<Row<'_>> = Vec::new();
        push_vendor_row(ctx, &mut rows);

        // WEAPONSMITH & ARMORSMITH (omni trainers grant the branch; spec trainers unlearn it).
        if ctx.player_skill_value(player, SKILL_BLACKSMITHING) >= 225 {
            match entry {
                N_TRAINER_SMITHOMNI1 | N_TRAINER_SMITHOMNI2 => {
                    let has_branch = ctx.player_has_spell(player, S_ARMOR)
                        || ctx.player_has_spell(player, S_WEAPON);
                    if !has_branch && ctx.player_reputation_rank(player, REP_ARMOR) == REP_FRIENDLY
                    {
                        rows.push((
                            GOSSIP_ARMOR_LEARN,
                            gossip_icon::CHAT,
                            (gossip_sender::MAIN, gossip_action::INFO_DEF + 1),
                            Action::Learn(S_LEARN_ARMOR),
                        ));
                    }
                    if !has_branch && ctx.player_reputation_rank(player, REP_WEAPON) == REP_FRIENDLY
                    {
                        rows.push((
                            GOSSIP_WEAPON_LEARN,
                            gossip_icon::CHAT,
                            (gossip_sender::MAIN, gossip_action::INFO_DEF + 2),
                            Action::Learn(S_LEARN_WEAPON),
                        ));
                    }
                }
                N_TRAINER_WEAPON1 | N_TRAINER_WEAPON2 if ctx.player_has_spell(player, S_WEAPON) => {
                    rows.push((
                        GOSSIP_WEAPON_UNLEARN,
                        gossip_icon::CHAT,
                        (GOSSIP_SENDER_UNLEARN, gossip_action::INFO_DEF + 3),
                        Action::Close,
                    ));
                    if ctx.is_trainer() {
                        rows.push(trainer_row());
                    }
                }
                N_TRAINER_ARMOR1 | N_TRAINER_ARMOR2 if ctx.player_has_spell(player, S_ARMOR) => {
                    rows.push((
                        GOSSIP_ARMOR_UNLEARN,
                        gossip_icon::CHAT,
                        (GOSSIP_SENDER_UNLEARN, gossip_action::INFO_DEF + 4),
                        Action::Close,
                    ));
                    if ctx.is_trainer() {
                        rows.push(trainer_row());
                    }
                }
                _ => {}
            }
        }

        // WEAPONSMITH SUB-SPEC (hammer/axe/sword): learn is a two-step confirm; unlearn is a no-op.
        if ctx.player_has_spell(player, S_WEAPON)
            && ctx.player_level(player) > 49
            && ctx.player_skill_value(player, SKILL_BLACKSMITHING) >= 250
        {
            match entry {
                N_TRAINER_HAMMER => {
                    if !has_weapon_sub(ctx, player) {
                        rows.push((
                            GOSSIP_LEARN_HAMMER,
                            gossip_icon::CHAT,
                            (GOSSIP_SENDER_LEARN, gossip_action::INFO_DEF + 5),
                            Action::ConfirmLearn(S_LEARN_HAMMER),
                        ));
                    }
                    if ctx.player_has_spell(player, S_HAMMER) {
                        rows.push((
                            GOSSIP_UNLEARN_HAMMER,
                            gossip_icon::CHAT,
                            (GOSSIP_SENDER_UNLEARN, gossip_action::INFO_DEF + 8),
                            Action::Close,
                        ));
                    }
                }
                N_TRAINER_AXE => {
                    if !has_weapon_sub(ctx, player) {
                        rows.push((
                            GOSSIP_LEARN_AXE,
                            gossip_icon::CHAT,
                            (GOSSIP_SENDER_LEARN, gossip_action::INFO_DEF + 6),
                            Action::ConfirmLearn(S_LEARN_AXE),
                        ));
                    }
                    if ctx.player_has_spell(player, S_AXE) {
                        rows.push((
                            GOSSIP_UNLEARN_AXE,
                            gossip_icon::CHAT,
                            (GOSSIP_SENDER_UNLEARN, gossip_action::INFO_DEF + 9),
                            Action::Close,
                        ));
                    }
                }
                N_TRAINER_SWORD => {
                    if !has_weapon_sub(ctx, player) {
                        rows.push((
                            GOSSIP_LEARN_SWORD,
                            gossip_icon::CHAT,
                            (GOSSIP_SENDER_LEARN, gossip_action::INFO_DEF + 7),
                            Action::ConfirmLearn(S_LEARN_SWORD),
                        ));
                    }
                    if ctx.player_has_spell(player, S_SWORD) {
                        rows.push((
                            GOSSIP_UNLEARN_SWORD,
                            gossip_icon::CHAT,
                            (GOSSIP_SENDER_UNLEARN, gossip_action::INFO_DEF + 10),
                            Action::Close,
                        ));
                    }
                }
                _ => {}
            }
        }

        send_menu(ctx, player, &mut self.menus, &rows);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        sender: u32,
        action: u32,
    ) {
        let Some(chosen) = take_route(&mut self.menus, player, sender, action) else {
            ctx.close_gossip(player);
            return;
        };
        match chosen {
            // upstream: `SendActionMenu_npc_prof_blacksmith`'s TRADE / TRAIN arms open their window
            // and `break` — they do not close the menu themselves.
            Action::OpenVendor => ctx.send_vendor_list(player),
            Action::OpenTrainer => ctx.send_trainer_list(player),
            Action::Learn(spell) => {
                // upstream: `pPlayer->CastSpell(pPlayer, spell, TRIGGERED_OLD_TRIGGERED)` — the
                // player self-casts the learn spell; the armor / weapon branches only while the
                // player does not already hold that branch (`if (!pPlayer->HasSpell(S_ARMOR))`).
                let held = match spell {
                    S_LEARN_ARMOR => ctx.player_has_spell(player, S_ARMOR),
                    S_LEARN_WEAPON => ctx.player_has_spell(player, S_WEAPON),
                    _ => false,
                };
                if !held {
                    ctx.creature_cast_triggered_at_self(player, spell);
                }
                ctx.close_gossip(player);
            }
            Action::ConfirmLearn(spell) => {
                // Two-step confirm: re-show a single confirm row that, when clicked, learns. The
                // re-shown row keeps the action it was reached by and switches sender to CHECK,
                // exactly as upstream's `SendConfirmLearn_npc_prof_blacksmith` does.
                let label = confirm_label(spell);
                let route = (GOSSIP_SENDER_CHECK, action);
                self.menus
                    .insert(player, vec![(route, Action::Learn(spell))]);
                ctx.send_gossip_menu(
                    player,
                    0,
                    &[GossipRow::new(gossip_icon::CHAT, label, route.0, route.1)],
                );
            }
            Action::UnlearnSpec { .. } | Action::Close => ctx.close_gossip(player),
        }
    }
}

/// Leatherworking specialization trainer. upstream: `npc_prof_leather`.
#[derive(Default)]
pub struct ProfLeatherAi {
    menus: HashMap<ObjectGuid, Vec<(Route, Action)>>,
}

/// Whether the player may re-learn a leatherworking spec: none known and a spec quest completed.
/// upstream: `IsEligibleSpecializeLW`.
fn eligible_specialize_lw(ctx: &ScriptCtx<'_>, player: ObjectGuid) -> bool {
    if ctx.player_has_spell(player, S_DRAGON)
        || ctx.player_has_spell(player, S_ELEMENTAL)
        || ctx.player_has_spell(player, S_TRIBAL)
    {
        return false;
    }
    [
        Q_DRAGON_ALLY,
        Q_DRAGON_HORDE,
        Q_ELEMENTAL_ALLY,
        Q_ELEMENTAL_HORDE,
        Q_TRIBAL_ALLY,
        Q_TRIBAL_HORDE,
    ]
    .iter()
    .any(|&quest| ctx.quest_rewarded(player, quest))
}

impl CreatureScript for ProfLeatherAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        let entry = ctx.entry();
        // upstream: the `if (creature->isQuestGiver()) PrepareQuestMenu(...)` this hello opens with.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        let mut rows: Vec<Row<'_>> = Vec::new();
        push_vendor_row(ctx, &mut rows);

        if ctx.player_skill_value(player, SKILL_LEATHERWORKING) >= 225
            && ctx.player_level(player) > 39
        {
            let cost = unlearn_cost_medium(ctx.player_level(player));
            // Each specialization owns a fixed pair of actions (unlearn, learn), both on
            // `GOSSIP_SENDER_CHECK`. upstream: `GossipHello_npc_prof_leather`'s
            // `GOSSIP_ACTION_INFO_DEF + 1..6`.
            let (spec, unlearn_text, learn_text, actions) = match entry {
                N_TRAINER_DRAGON1 | N_TRAINER_DRAGON2 => (
                    S_DRAGON,
                    GOSSIP_UNLEARN_DRAGON,
                    (GOSSIP_LEARN_DRAGON, S_LEARN_DRAGON),
                    (gossip_action::INFO_DEF + 1, gossip_action::INFO_DEF + 2),
                ),
                N_TRAINER_ELEMENTAL1 | N_TRAINER_ELEMENTAL2 => (
                    S_ELEMENTAL,
                    GOSSIP_UNLEARN_ELEMENTAL,
                    (GOSSIP_LEARN_ELEMENTAL, S_LEARN_ELEMENTAL),
                    (gossip_action::INFO_DEF + 3, gossip_action::INFO_DEF + 4),
                ),
                N_TRAINER_TRIBAL1 | N_TRAINER_TRIBAL2 => (
                    S_TRIBAL,
                    GOSSIP_UNLEARN_TRIBAL,
                    (GOSSIP_LEARN_TRIBAL, S_LEARN_TRIBAL),
                    (gossip_action::INFO_DEF + 5, gossip_action::INFO_DEF + 6),
                ),
                _ => (0, "", ("", 0), (0, 0)),
            };
            if spec != 0 {
                if ctx.player_has_spell(player, spec) {
                    rows.push((
                        unlearn_text,
                        gossip_icon::CHAT,
                        (GOSSIP_SENDER_CHECK, actions.0),
                        Action::UnlearnSpec { spec, cost },
                    ));
                    if ctx.is_trainer() {
                        rows.push(trainer_row());
                    }
                } else if eligible_specialize_lw(ctx, player) {
                    rows.push((
                        learn_text.0,
                        gossip_icon::CHAT,
                        (GOSSIP_SENDER_CHECK, actions.1),
                        Action::Learn(learn_text.1),
                    ));
                }
            }
        }

        send_menu(ctx, player, &mut self.menus, &rows);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        sender: u32,
        action: u32,
    ) {
        let Some(chosen) = take_route(&mut self.menus, player, sender, action) else {
            ctx.close_gossip(player);
            return;
        };
        match chosen {
            // upstream: `SendActionMenu_npc_prof_leather`'s TRADE / TRAIN arms, which open their
            // window and `break` before the shared `CLOSE_GOSSIP_MENU` at the end of the fee arms.
            Action::OpenVendor => {
                ctx.send_vendor_list(player);
                return;
            }
            Action::OpenTrainer => {
                ctx.send_trainer_list(player);
                return;
            }
            Action::Learn(spell) => ctx.cast_triggered(player, spell),
            Action::UnlearnSpec { spec, cost } => {
                // upstream: the money check then CastSpell(S_UNLEARN_*) + ProfessionUnlearnSpells.
                // The unlearn-wrapper + recipe spells are TBC ids absent from vanilla data, so we
                // remove the specialization spell directly; the recipe removals are no-ops here.
                if ctx.player_money(player) >= cost {
                    ctx.unlearn_player_spell(player, spec);
                    ctx.take_player_money(player, cost);
                }
            }
            Action::ConfirmLearn(_) | Action::Close => {}
        }
        ctx.close_gossip(player);
    }
}

/// The confirmation row label for a two-step blacksmith weapon-spec learn.
fn confirm_label(learn_spell: u32) -> &'static str {
    match learn_spell {
        S_LEARN_HAMMER => GOSSIP_LEARN_HAMMER,
        S_LEARN_AXE => GOSSIP_LEARN_AXE,
        S_LEARN_SWORD => GOSSIP_LEARN_SWORD,
        _ => GOSSIP_UNLEARN_SMITH_SPEC,
    }
}

/// A row's `(sender, action)` routing pair. upstream: the `GossipMenuItem`'s `m_gSender` /
/// `m_gOptionId`.
type Route = (u32, u32);

/// One offered row: its label, the `gossip_icon` it wears, its routing pair, and what picking it
/// does. The icon is the row's own — a service row that inherited the chat bubble would draw a shop
/// or a trainer as one more line of dialogue. upstream: `ADD_GOSSIP_ITEM`'s first argument.
type Row<'a> = (&'a str, u8, Route, Action);

/// Turns the offered rows into the wire rows the engine sends, each keeping ITS OWN icon and
/// routing pair. Separated from [`send_menu`] only so a test can reach it: the alternative is a
/// mapping whose per-row icon nothing can observe, which is how a service row ends up drawn as a
/// chat bubble. upstream: the `ADD_GOSSIP_ITEM(icon, text, sender, action)` run.
fn wire_rows<'a>(rows: &[Row<'a>]) -> Vec<GossipRow<'a>> {
    rows.iter()
        .map(|&(label, icon, (sender, action), _)| GossipRow::new(icon, label, sender, action))
        .collect()
}

/// Records the offered rows for `player` (keyed by their routing pairs) and sends the menu, on the
/// trainer's default text page. upstream: the `ADD_GOSSIP_ITEM` run + `SEND_GOSSIP_MENU`.
fn send_menu(
    ctx: &mut ScriptCtx<'_>,
    player: ObjectGuid,
    menus: &mut HashMap<ObjectGuid, Vec<(Route, Action)>>,
    rows: &[Row<'_>],
) {
    let items = wire_rows(rows);
    menus.insert(
        player,
        rows.iter()
            .map(|&(_, _, route, act)| (route, act))
            .collect(),
    );
    ctx.send_gossip_menu(player, 0, &items);
}

/// Consumes `player`'s open menu and resolves the row they clicked by its `(sender, action)`.
/// upstream: the `GossipSelect_*` switch on `uiSender` then `uiAction`.
fn take_route(
    menus: &mut HashMap<ObjectGuid, Vec<(Route, Action)>>,
    player: ObjectGuid,
    sender: u32,
    action: u32,
) -> Option<Action> {
    menus
        .remove(&player)?
        .into_iter()
        .find_map(|(route, act)| (route == (sender, action)).then_some(act))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use shared::ObjectGuid;
    use world_core::scripts::{gossip_action, gossip_icon, gossip_sender};

    use super::{
        Action, GOSSIP_ARMOR_LEARN, GOSSIP_SENDER_LEARN, GOSSIP_SENDER_UNLEARN,
        GOSSIP_TEXT_BROWSE_GOODS, GOSSIP_TEXT_TRAIN, Route, S_LEARN_ARMOR, S_LEARN_HAMMER,
        S_LEARN_WEAPON, take_route, trainer_row, unlearn_cost_medium, vendor_row, wire_rows,
    };

    /// A profession trainer that also sells and trains offers those as SERVICE rows — a brown bag
    /// routed to `GOSSIP_ACTION_TRADE` and a book routed to `GOSSIP_ACTION_TRAIN`. Both were absent
    /// from this port entirely; giving them a chat bubble or an `INFO_DEF` action instead would draw
    /// a shop and a trainer as two more lines of dialogue that open nothing.
    ///
    /// Mutation: giving either constructor `gossip_icon::CHAT`, or swapping either action for
    /// `gossip_action::INFO_DEF`, fails this test and
    /// `a_rows_icon_survives_the_trip_to_the_wire` — two tests, nothing else. (That test builds on
    /// these constructors, so it moves with them; it is the one that also catches the wire mapping
    /// throwing the icon away afterwards.)
    ///
    /// upstream: `ADD_GOSSIP_ITEM(GOSSIP_ICON_VENDOR, GOSSIP_TEXT_BROWSE_GOODS, GOSSIP_SENDER_MAIN,
    /// GOSSIP_ACTION_TRADE)` (`npc_professions.cpp:283`, `:500`) and
    /// `ADD_GOSSIP_ITEM(GOSSIP_ICON_TRAINER, GOSSIP_TEXT_TRAIN, GOSSIP_SENDER_MAIN,
    /// GOSSIP_ACTION_TRAIN)` (:304, :313, :513, :525, :536).
    #[test]
    fn the_service_rows_wear_their_own_icons_and_open_their_own_windows() {
        // Arrange / Act
        let (shop_label, shop_icon, shop_route, shop_action) = vendor_row();
        let (train_label, train_icon, train_route, train_action) = trainer_row();

        // Assert — the shop row.
        assert_eq!(shop_label, GOSSIP_TEXT_BROWSE_GOODS);
        assert_eq!(shop_icon, gossip_icon::VENDOR, "brown bag, not chat bubble");
        assert_eq!(shop_route, (gossip_sender::MAIN, gossip_action::TRADE));
        assert!(matches!(shop_action, Action::OpenVendor));

        // Assert — the trainer row.
        assert_eq!(train_label, GOSSIP_TEXT_TRAIN);
        assert_eq!(train_icon, gossip_icon::TRAINER, "book, not chat bubble");
        assert_eq!(train_route, (gossip_sender::MAIN, gossip_action::TRAIN));
        assert!(matches!(train_action, Action::OpenTrainer));
    }

    /// Building the wire rows must carry each row's OWN icon through. A mapping that substitutes one
    /// icon for every row compiles, sends a menu, and routes every click correctly — and still draws
    /// the shop and the trainer as two more chat bubbles, which is the whole bug.
    ///
    /// Mutation: making `wire_rows` pass `gossip_icon::CHAT` instead of `icon` fails this and only
    /// this test in the workspace.
    #[test]
    fn a_rows_icon_survives_the_trip_to_the_wire() {
        // Arrange: the two service rows and one ordinary dialogue row.
        let rows = [
            vendor_row(),
            trainer_row(),
            (
                GOSSIP_ARMOR_LEARN,
                gossip_icon::CHAT,
                (gossip_sender::MAIN, gossip_action::INFO_DEF + 1),
                Action::Learn(S_LEARN_ARMOR),
            ),
        ];

        // Act
        let wire = wire_rows(&rows);

        // Assert
        assert_eq!(
            wire.iter().map(|row| row.icon).collect::<Vec<_>>(),
            vec![gossip_icon::VENDOR, gossip_icon::TRAINER, gossip_icon::CHAT],
            "three rows, three different icons — none inherited from a neighbour",
        );
        assert_eq!(
            wire.iter().map(|row| row.action).collect::<Vec<_>>(),
            vec![
                gossip_action::TRADE,
                gossip_action::TRAIN,
                gossip_action::INFO_DEF + 1
            ],
        );
    }

    #[test]
    fn unlearn_fee_steps_up_at_levels_51_and_66() {
        // Arrange / Act / Assert: the three level bands the trainer charges.
        assert_eq!(unlearn_cost_medium(50), 250_000);
        assert_eq!(unlearn_cost_medium(51), 500_000);
        assert_eq!(unlearn_cost_medium(65), 500_000);
        assert_eq!(unlearn_cost_medium(66), 1_000_000);
    }

    /// A blacksmith trainer reuses one `sender` across several rows and one `action` number across
    /// several senders, so BOTH halves of the pair must match before a row is taken. Half a match is
    /// the wrong row: `(SENDER_LEARN, INFO_DEF + 5)` is "teach me Hammersmithing" while
    /// `(SENDER_UNLEARN, INFO_DEF + 5)` is nothing this menu offered.
    ///
    /// Mutation: relaxing `take_route`'s predicate to `route.0 == sender` (sender only) or
    /// `route.1 == action` (action only) fails this and only this test in the workspace.
    ///
    /// upstream: `GossipSelect_npc_prof_blacksmith` switches on `uiSender` and *then* on `uiAction`.
    #[test]
    fn a_profession_row_is_taken_only_when_sender_and_action_both_match() {
        // Arrange: two rows that share nothing but their shape.
        let player = ObjectGuid::from_raw(1);
        let learn: Route = (GOSSIP_SENDER_LEARN, gossip_action::INFO_DEF + 5);
        let branch: Route = (gossip_sender::MAIN, gossip_action::INFO_DEF + 2);
        let offered = vec![
            (learn, Action::ConfirmLearn(S_LEARN_HAMMER)),
            (branch, Action::Learn(S_LEARN_WEAPON)),
        ];
        let mut menus: HashMap<ObjectGuid, Vec<(Route, Action)>> = HashMap::new();

        // Act / Assert: the right pair resolves…
        menus.insert(player, offered.clone());
        assert!(matches!(
            take_route(&mut menus, player, learn.0, learn.1),
            Some(Action::ConfirmLearn(S_LEARN_HAMMER)),
        ));

        // …the right sender with the wrong action does not…
        menus.insert(player, offered.clone());
        assert!(
            take_route(&mut menus, player, GOSSIP_SENDER_LEARN, branch.1).is_none(),
            "a sender-only match must not pick a row this menu never offered",
        );

        // …and the right action with the wrong sender does not either.
        menus.insert(player, offered);
        assert!(
            take_route(&mut menus, player, GOSSIP_SENDER_UNLEARN, learn.1).is_none(),
            "an action-only match must not pick the learn row off the unlearn sender",
        );
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{Action, ProfBlacksmithAi, S_LEARN_HAMMER};
    use world_core::scripts::{CreatureScript, gossip_action, gossip_sender};
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// A dummy aura on its own caster with a visual, so its `SMSG_SPELL_GO` reaches clients;
    /// `exclude` adds `SPELL_ATTR_EX_EXCLUDE_CASTER` so a cast that NAMES the caster is refused.
    fn self_aura(id: u32, exclude: bool) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.spell_visual = 1;
        if exclude {
            spell.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        }
        spell
    }

    /// Choosing a specialization makes the PLAYER cast its learn spell on himself
    /// (`pPlayer->CastSpell(pPlayer, S_LEARN_HAMMER, …)`), not the trainer cast it at him.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npc_professions.cpp`
    /// `SendActionMenu_npc_prof_blacksmith` (`GOSSIP_ACTION_INFO_DEF + 5`, :377)
    #[tokio::test]
    async fn the_player_casts_his_own_specialization() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_aura(S_LEARN_HAMMER, false)]);
        let player = map.spawn_player();
        let trainer = map.spawn_creature(11_177, |_| {});
        let route = (gossip_sender::MAIN, gossip_action::INFO_DEF + 5);
        let mut ai = ProfBlacksmithAi::default();
        ai.menus
            .insert(player, vec![(route, Action::Learn(S_LEARN_HAMMER))]);

        // Act
        ai.on_gossip_select(&mut map.ctx(trainer), player, route.0, route.1);

        // Assert
        assert_eq!(map.aura_casters(player, S_LEARN_HAMMER), vec![player]);
        assert!(map.aura_casters(trainer, S_LEARN_HAMMER).is_empty());
    }
}
