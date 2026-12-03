//! Trainer opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The trainer-window handlers a player runs at a class/profession/pet trainer — building the
//! offered-spell list with its green/red/gray state, and buying a spell. All fire on the opcode
//! path (or gossip hello), never on the 20 Hz tick. Grouped here as module free functions over
//! `&mut MapState` (the proven free-fn relocation pattern); the shared spell/money/pet helpers they
//! call stay on `MapState`. Byte-identical bodies, doc comments, and `upstream:` provenance tags
//! carried unchanged.

use shared::ObjectGuid;

use super::{MapState, floor_discount, npcflag, trainer_mismatch_text};
use crate::conditions;
use crate::entities::{Creature, Entity, Player};
use crate::npc;
use crate::update;
use wire::server::trainer::{TrainerSpell as WireTrainerSpell, state as trainer_state};

/// Sends the trainer window: every offered spell resolved against this player —
/// green (learnable), red (requirements unmet), or gray (already known).
///
/// upstream: `WorldSession::SendTrainerList`.
pub(crate) fn send_trainer_list(
    world: &mut MapState,
    player_guid: ObjectGuid,
    trainer: ObjectGuid,
) {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // upstream: `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TRAINER)`
    if !world.npc_if_can_interact(player_guid, trainer, npcflag::TRAINER) {
        return;
    }
    let Some(Entity::Creature(creature)) = world.sim.map.get(trainer) else {
        return;
    };
    if !trainer_fits(world, player, creature) {
        // upstream: IsTrainerOf(msg = true) explains the mismatch in a gossip window.
        if let Some(text_id) = trainer_mismatch_text(creature) {
            let (opcode, body) =
                wire::server::gossip::gossip_message(trainer.raw(), text_id, &[], &[]);
            world.send_raw(player_guid, opcode, body);
        }
        return;
    }
    // upstream: SendTrainerList computes `fDiscountMod` once from the trainer's faction.
    let discount = world.reputation_price_discount(player_guid, creature.faction);
    let mut spells = Vec::new();
    for row in world
        .sim
        .npc_store
        .trainer_spells(creature.entry, creature.trainer_template)
    {
        if row.condition_id != 0 && !world.condition_satisfied(row.condition_id, player) {
            continue;
        }
        let Some(resolved) = resolve_trainer_spell(world, player, row, discount) else {
            continue;
        };
        spells.push(resolved);
    }
    // The greeting is resolved in the asking player's session locale. upstream: SendTrainerList
    // takes `data->text` and then `GetTrainerGreetingLocales(entry, GetSessionDbLocaleIndex(), …)`.
    let greeting = world
        .sim
        .npc_store
        .trainer_greeting(creature.entry, player.locale)
        // upstream: LANG_NPC_TAINER_HELLO, the mangos_string fallback.
        .unwrap_or("Hello! Ready for some training?")
        .to_owned();
    let (opcode, body) = wire::server::trainer::trainer_list(
        trainer.raw(),
        trainer_list_type(world, creature),
        &spells,
        &greeting,
    );
    world.send_raw(player_guid, opcode, body);
}

/// The trainer type `SMSG_TRAINER_LIST`'s header carries: `2` (tradeskills) when any row of the
/// creature's `npc_trainer` or `npc_trainer_template` list casts a wrapper whose
/// `EffectTriggerSpell[0]` is a profession spell, else `0` — never the `creature_template` column,
/// so a recipe-only profession trainer sends `0` and the client lays the window out as a class one.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendTrainerList` (:157-158,
/// `cSpells && cSpells->trainerType ? cSpells->trainerType : (tSpells ? tSpells->trainerType :
/// 0)`) over classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadTrainers` (:8967-8968)
fn trainer_list_type(world: &MapState, creature: &Creature) -> u32 {
    /// `TRAINER_TYPE_TRADESKILLS`. upstream: classic/src/game/Entities/Creature.h.
    const TRAINER_TYPE_TRADESKILLS: u32 = 2;
    let teaches_profession =
        world
            .sim
            .npc_store
            .trainer_spells(creature.entry, creature.trainer_template)
            .any(|row| {
                world.sim.spell_store.get(row.spell).is_some_and(|wrapper| {
                    world.is_profession_spell(wrapper.effect_trigger_spell[0])
                })
            });
    if teaches_profession {
        TRAINER_TYPE_TRADESKILLS
    } else {
        0
    }
}

/// One trainer row resolved against the player, or `None` when the taught spell does not
/// fit their race/class at all (such rows are skipped, not shown red).
///
/// upstream: `SendTrainerSpellHelper` + the fit/level resolution in `SendTrainerList`.
pub(crate) fn resolve_trainer_spell(
    world: &MapState,
    player: &Player,
    row: &npc::TrainerSpellRow,
    discount: f32,
) -> Option<WireTrainerSpell> {
    let learned = world.sim.spell_store.learned_spell(row.spell);
    // upstream: SendTrainerSpellHelper derives the displayed chain/first-rank from the
    // wrapper's `EffectTriggerSpell[0]` (the cast/learn target), while the fit and state
    // checks use the load-time `learnedSpell`. These coincide for the standard wrapper whose
    // effect[0] is the LEARN_SPELL effect (the vanilla norm).
    let trigger = world
        .sim
        .spell_store
        .get(row.spell)
        .map_or(learned, |template| template.effect_trigger_spell[0]);
    let fit_level =
        world
            .sim
            .dbc
            .spell_fit_by_class_and_race(learned, player.race, player.class)?;
    // upstream: a zero reqlevel column falls back to the wrapper spell's level at load,
    // an explicitly provided one is used as-is, and the skill table may raise the derived
    // one.
    let req_level = if row.req_level > 0 {
        u32::from(row.req_level)
    } else {
        let wrapper_level = world
            .sim
            .spell_store
            .get(row.spell)
            .map_or(0, |template| template.spell_level);
        wrapper_level.max(fit_level)
    };
    let state = trainer_spell_state(world, player, row, learned, req_level);
    // Display requirements: explicit reqability columns win, then the trigger spell's rank
    // chain fills the first two slots. upstream: SendTrainerSpellHelper keys both off
    // `triggerSpell = EffectTriggerSpell[0]`, not the resolved `learnedSpell`.
    let chain = world.sim.spell_store.chain_node(trigger);
    let required_spells = [
        if row.req_abilities[0] != 0 {
            row.req_abilities[0]
        } else {
            chain.map_or(0, |node| if node.req != 0 { node.req } else { node.prev })
        },
        if row.req_abilities[1] != 0 {
            row.req_abilities[1]
        } else {
            chain.map_or(0, |node| if node.req != 0 { node.prev } else { 0 })
        },
        row.req_abilities[2],
    ];
    Some(WireTrainerSpell {
        spell: row.spell,
        state,
        // upstream: SendTrainerSpellHelper — `floor(spellCost * fDiscountMod)`.
        spell_cost: floor_discount(row.spell_cost, discount),
        talent_point_cost: 0,
        // Primary-profession first ranks flip this so the client warns about the
        // two-professions limit. upstream: `IsPrimaryProfessionFirstRankSpell(triggerSpell)`.
        first_rank: world.primary_profession_first_rank(trigger),
        required_level: u8::try_from(req_level).unwrap_or(u8::MAX),
        // A plain SkillLine.dbc id, exactly as the reference writes it
        // (`data << uint32(tSpell->reqSkill)`) — not routed through a closed Skill enum.
        required_skill: row.req_skill,
        required_skill_value: row.req_skill_value,
        required_spells,
    })
}

/// Green/red/gray for one trainer row. upstream: `Player::GetTrainerSpellState`.
pub(crate) fn trainer_spell_state(
    world: &MapState,
    player: &Player,
    row: &npc::TrainerSpellRow,
    learned: u32,
    req_level: u32,
) -> u8 {
    if player.spells.contains(&learned) {
        return trainer_state::GRAY;
    }
    // A high-security GM may train a profession below its level/skill requirement, gated by the
    // TradeSkill.GMIgnore.* security tiers (default SEC_CONSOLE, so no normal GM bypasses).
    // upstream: GetTrainerSpellState's `!prof || GetSecurity() < CONFIG_TRADE_SKILL_GMIGNORE_*`.
    let prof = world.is_profession_spell(learned);
    let ignore_level =
        prof && u32::from(player.gm_level) >= world.sim.config.gm.trade_skill_gmignore_level;
    let ignore_skill =
        prof && u32::from(player.gm_level) >= world.sim.config.gm.trade_skill_gmignore_skill;
    if !ignore_level && u32::from(player.level) < req_level {
        return trainer_state::RED;
    }
    if let Some(node) = world.sim.spell_store.chain_node(learned) {
        if node.prev != 0 && !player.spells.contains(&node.prev) {
            return trainer_state::RED;
        }
        if node.req != 0 && !player.spells.contains(&node.req) {
            return trainer_state::RED;
        }
    }
    // The requirement reads the skill's BASE value: trained plus the permanent bonus.
    // upstream: `GetSkillValueBase(pSpell->reqSkill) < pSpell->reqSkillValue`.
    if !ignore_skill && row.req_skill != 0 {
        let value = player
            .skills
            .iter()
            .find(|rank| u32::from(rank.skill) == row.req_skill)
            .map_or(0, |rank| u32::from(rank.base_value()));
        if value < row.req_skill_value {
            return trainer_state::RED;
        }
    }
    for &ability in &row.req_abilities {
        if ability != 0 && !player.spells.contains(&ability) {
            return trainer_state::RED;
        }
    }
    trainer_state::GREEN
}

/// Pays for and learns a trainer spell.
///
/// upstream: `WorldSession::HandleTrainerBuySpellOpcode`.
///
/// KNOWN ISSUE (intentional, oracle-faithful): ranked spells taught through a
/// `SPELL_EFFECT_LEARN_SPELL` *wrapper* — rogue poisons are the only ranked-wrapper case — can
/// linger as trainable in the open trainer window after a higher rank supersedes a lower one,
/// until the player reopens it. The server state is correct (the superseded rank is Gray); the
/// stale display is client-side: the client greys an entry by its own *active* spell knowledge,
/// but a wrapper entry's id (e.g. Deadly Poison `2843`) is not the spell the client learns
/// (`2835`), so once `SMSG_SUPERCEDED_SPELL` inactivates `2835` the client can no longer match
/// it. Upstream shares this: its `SendTrainerList`/`HandleTrainerBuySpellOpcode` neither filter
/// known spells nor resend the list after a buy — they rely on the client re-requesting on
/// reopen. Non-wrapper ranks (entry id == learned id) don't hit it. The fix, if ever wanted, is
/// a deliberate deviation: resend `SMSG_TRAINER_LIST` here after a successful purchase.
pub(crate) fn trainer_buy_spell(
    world: &mut MapState,
    player_guid: ObjectGuid,
    trainer: ObjectGuid,
    spell: u32,
) {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // upstream: `HandleTrainerBuySpellOpcode`'s
    // `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TRAINER)`
    if !world.npc_if_can_interact(player_guid, trainer, npcflag::TRAINER) {
        return;
    }
    let Some(Entity::Creature(creature)) = world.sim.map.get(trainer) else {
        return;
    };
    if !trainer_fits(world, player, creature) {
        return;
    }
    // A pet trainer (`TRAINER_TYPE_PETS` = 3) teaches the *pet*, not the player.
    let is_pet_trainer = creature.trainer_type == 3;
    let Some(row) = world
        .sim
        .npc_store
        .trainer_spells(creature.entry, creature.trainer_template)
        .find(|row| row.spell == spell)
        .copied()
    else {
        return;
    };
    if row.condition_id != 0 && !world.condition_satisfied(row.condition_id, player) {
        return;
    }
    // upstream: HandleTrainerBuySpellOpcode — `nSpellCost = floor(spellCost * discount)`.
    let discount = world.reputation_price_discount(player_guid, creature.faction);
    let Some(resolved) = resolve_trainer_spell(world, player, &row, discount) else {
        return;
    };
    let cost = resolved.spell_cost;
    if resolved.state != trainer_state::GREEN || player.money < cost {
        return;
    }
    let learned = world.sim.spell_store.learned_spell(row.spell);
    // The character's primary-profession slots must not be exhausted. Bots always obey the
    // server's primary-profession cap (default 2) even on a GM's account running `.bot self`.
    // upstream: `HandleTrainerBuySpellOpcode`'s `GetFreePrimaryProfessionPoints` gate.
    let max_primaries = if player.is_bot {
        world.sim.config.server.max_primary_trade_skill
    } else {
        update::max_primary_professions(player.gm_level, &world.sim.config)
    };
    let teaches_first_rank = world.primary_profession_first_rank(learned)
        || world
            .sim
            .spell_store
            .wrapper_learned_spells(row.spell)
            .into_iter()
            .any(|s| world.primary_profession_first_rank(s));
    if teaches_first_rank
        && update::free_profession_points(player, &world.sim.dbc, max_primaries) == 0
    {
        return;
    }
    // The training cost runs through the money funnel (coinage + persist + on-money-change).
    world.take_player_money(player_guid, cost);
    // Training flourish on both ends. upstream: the 0xB3/0x016A SpellVisualKit pair.
    let (opcode, body) = wire::server::visuals::play_spell_visual(trainer.raw(), 0xB3);
    world.send_raw(player_guid, opcode, body);
    let (opcode, body) = wire::server::visuals::play_spell_impact(player_guid.raw(), 0x016A);
    world.send_raw(player_guid, opcode, body);
    let (opcode, body) = wire::server::trainer::trainer_buy_succeeded(trainer.raw(), spell);
    world.send_raw(player_guid, opcode, body);
    if is_pet_trainer {
        world.pet_learn_spell(player_guid, spell);
    } else {
        // Casting the wrapper runs SPELL_EFFECT_LEARN_SPELL for *each* of its effects, so a
        // wrapper that teaches several spells (e.g. Paladin Judgement → 20271 + 21084) teaches
        // them all, not just the first. upstream: HandleTrainerBuySpellOpcode casts
        // `trainer_spell->spell` → Spell::EffectLearnSpell per effect index.
        let taught = world.sim.spell_store.wrapper_learned_spells(row.spell);
        // Upstream really casts a learn-wrapper (`_player->CastSpell(_player, spell, ...)`), and
        // that cast's `SMSG_SPELL_GO` is what plays the "learned a spell" glow on the player for
        // everyone nearby. Learning directly skipped it, so the glow never showed (Silvermoon
        // sandbox bug, Nov 30). A non-wrapper row is learned directly upstream too, with no cast.
        // upstream: `HandleTrainerBuySpellOpcode` (`if (trainer_spell->IsCastable())
        // _player->CastSpell(...) else _player->learnSpell(...)`) → `Spell::SendSpellGo`
        if taught != [row.spell] {
            world.play_spell_go_self(player_guid, row.spell);
        }
        for taught in taught {
            world.learn_spell(player_guid, taught);
        }
    }
    // Resend the trainer list so its authoritative colors overwrite the client's own
    // re-derivation. While the window stays open and you train, the 1.12 client recolors each
    // row from its spellbook keyed by the trainer_spell id — but class abilities are taught via
    // LEARN_SPELL *wrapper* spells whose id never enters the book, so every wrapper-taught known
    // rank flips back to green (trainable) and superseded ranks compound it. A fresh
    // SMSG_TRAINER_LIST is the client's last word and restores the correct gray/known state.
    // Sanctioned deviation from CMaNGOS/vmangos (which don't resend): a cold-path extra packet.
    send_trainer_list(world, player_guid, trainer);
}

/// Which of a trainer's spells a bot buys first: `0` deals damage, `1` heals, `2` anything else,
/// judged by the taught spell's effects. upstream: greenbots
/// `playerbot/strategy/actions/TrainerAction.cpp` `[SilvermoonSpellPriority]`
pub(crate) fn bot_spell_priority(effect: &[i32; 3], apply_aura: &[u32; 3]) -> u8 {
    /// `SPELL_EFFECT_SCHOOL_DAMAGE`, `WEAPON_DAMAGE_NOSCHOOL`, `WEAPON_PERCENT_DAMAGE`,
    /// `WEAPON_DAMAGE`, `NORMALIZED_WEAPON_DMG`.
    const DAMAGE_EFFECTS: [i32; 5] = [2, 17, 31, 58, 121];
    /// `SPELL_EFFECT_APPLY_AURA`.
    const APPLY_AURA: i32 = 6;
    /// `SPELL_EFFECT_HEAL`.
    const HEAL: i32 = 10;
    /// `SPELL_AURA_PERIODIC_DAMAGE`.
    const PERIODIC_DAMAGE: u32 = 3;
    /// `SPELL_AURA_PERIODIC_HEAL`.
    const PERIODIC_HEAL: u32 = 8;
    let mut best = 2;
    for (&kind, &aura) in effect.iter().zip(apply_aura) {
        if DAMAGE_EFFECTS.contains(&kind) || (kind == APPLY_AURA && aura == PERIODIC_DAMAGE) {
            return 0;
        }
        if kind == HEAL || (kind == APPLY_AURA && aura == PERIODIC_HEAL) {
            best = 1;
        }
    }
    best
}

/// A bot trains at a class or profession trainer: it buys every green spell it can pay for without
/// dipping into `reserve` (its full repair cost), damage spells first, then heals, then the rest,
/// cheapest first within each. At a profession trainer it never takes up a new primary profession
/// (that choice is the bot's profession plan's, not a passing visit's). Each purchase goes through
/// [`trainer_buy_spell`], so the bot pays the trainer exactly as a player does. Returns the copper
/// spent.
///
/// upstream: greenbots `playerbot/strategy/actions/TrainerAction.cpp` `[TrainerAction::Iterate]`
/// (the Silvermoon priority sort) and `[TrainerAction::Learn]` (`spare = money - max repair cost`)
pub(crate) fn bot_train_at(
    world: &mut MapState,
    player_guid: ObjectGuid,
    trainer: ObjectGuid,
    reserve: u32,
) -> u32 {
    let (start_money, mut rows) = {
        let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
            return 0;
        };
        let Some(Entity::Creature(creature)) = world.sim.map.get(trainer) else {
            return 0;
        };
        // TRAINER_TYPE_CLASS or TRAINER_TYPE_TRADESKILLS; mount and pet trainers are not errands.
        if !matches!(creature.trainer_type, 0 | 2) || !trainer_fits(world, player, creature) {
            return 0;
        }
        // Never let a passing trainer visit pick up a new primary profession (regardless of trainer
        // type or GM security level on `.bot self`); bots keep only the professions they chose.
        let rows: Vec<(u8, npc::TrainerSpellRow)> = world
            .sim
            .npc_store
            .trainer_spells(creature.entry, creature.trainer_template)
            .filter(|row| {
                let store = &world.sim.spell_store;
                let learned = store.learned_spell(row.spell);
                !world.primary_profession_first_rank(learned)
                    && !store
                        .wrapper_learned_spells(row.spell)
                        .into_iter()
                        .any(|s| world.primary_profession_first_rank(s))
            })
            .map(|row| {
                let store = &world.sim.spell_store;
                let taught = store
                    .wrapper_learned_spells(row.spell)
                    .last()
                    .copied()
                    .unwrap_or(row.spell);
                let priority = store
                    .get(taught)
                    .or_else(|| store.get(row.spell))
                    .map_or(2, |spell| {
                        bot_spell_priority(&spell.effect, &spell.apply_aura)
                    });
                (priority, *row)
            })
            .collect();
        (player.money, rows)
    };
    rows.sort_by_key(|(priority, row)| (*priority, row.spell_cost));
    for (_, row) in rows {
        let affordable = {
            let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
                return 0;
            };
            let Some(Entity::Creature(creature)) = world.sim.map.get(trainer) else {
                return 0;
            };
            let discount = world.reputation_price_discount(player_guid, creature.faction);
            resolve_trainer_spell(world, player, &row, discount).is_some_and(|resolved| {
                resolved.state == trainer_state::GREEN
                    && player.money.saturating_sub(reserve) >= resolved.spell_cost
            })
        };
        if affordable {
            trainer_buy_spell(world, player_guid, trainer, row.spell);
        }
    }
    match world.sim.map.get(player_guid) {
        Some(Entity::Player(player)) => start_money.saturating_sub(player.money),
        _ => 0,
    }
}

/// Whether this trainer teaches the player's class/race — the silent menu-filter variant.
///
/// upstream: `Creature::IsTrainerOf` (`msg = false`).
pub(crate) fn trainer_fits(world: &MapState, player: &Player, creature: &Creature) -> bool {
    /// `REP_EXALTED` on the 0-hated…7-exalted scale.
    const REP_EXALTED: u8 = 7;
    if !world
        .sim
        .npc_store
        .has_trainer_spells(creature.entry, creature.trainer_template)
    {
        return false;
    }
    match creature.trainer_type {
        // TRAINER_TYPE_CLASS.
        0 => creature.trainer_class == player.class,
        // TRAINER_TYPE_MOUNTS: a same-race trainer always fits; a different-race trainer still
        // trains a player who is Exalted with the trainer's faction. upstream:
        // `Creature::IsTrainerOf` — `GetReputationRank(faction_template->faction) == REP_EXALTED`.
        1 => {
            creature.trainer_race == 0 || creature.trainer_race == player.race || {
                let faction = world.faction_template_faction(creature.faction);
                let base = world
                    .sim
                    .dbc
                    .faction_base_standing(faction, player.race, player.class);
                let earned = player.reputations.get(&faction).copied().unwrap_or(0);
                faction != 0 && conditions::reputation_rank(base + earned) == REP_EXALTED
            }
        }
        // TRAINER_TYPE_TRADESKILLS: a specialisation trainer (Weaponsmith, Armorsmith, …) teaches
        // only a player who already knows its `TrainerSpell`. upstream: `Creature::IsTrainerOf`
        // (Creature.cpp:1016-1026).
        2 => creature.trainer_spell == 0 || player.spells.contains(&creature.trainer_spell),
        // TRAINER_TYPE_PETS: hunters only.
        3 => player.class == 3,
        // Any other type: `default: return false;` (rejected at `creature_template` load).
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::entities::SkillRank;
    use crate::npc::TrainerSpellRow;
    use crate::world::harness::TestMap;

    use super::{trainer_spell_state, trainer_state};

    /// A bot at its class trainer buys the damage spell before a cheaper buff, never spends its
    /// repair reserve, and pays the trainer for what it learns.
    ///
    /// upstream: greenbots `playerbot/strategy/actions/TrainerAction.cpp` `[TrainerAction::Iterate]`
    #[tokio::test]
    async fn a_bot_trains_damage_first_and_keeps_its_repair_money() {
        const WARRIOR: u8 = 1;
        const TRAINER_ENTRY: u32 = 914;
        const STRIKE: u32 = 90_301;
        const SHOUT: u32 = 90_302;
        let mut strike = crate::spells::SpellTemplate::test_zeroed();
        strike.id = STRIKE;
        strike.effect = [2, 0, 0];
        let mut shout = crate::spells::SpellTemplate::test_zeroed();
        shout.id = SHOUT;
        shout.effect = [6, 0, 0];
        shout.apply_aura = [29, 0, 0];
        let row = |spell: u32, spell_cost: u32| TrainerSpellRow {
            spell,
            spell_cost,
            req_skill: 0,
            req_skill_value: 0,
            req_level: 1,
            req_abilities: [0; 3],
            condition_id: 0,
        };
        let build = |money: u32| {
            let mut fixture = TestMap::new()
                .with_spells([strike.clone(), shout.clone()])
                .with_trainer_spells([(TRAINER_ENTRY, vec![row(SHOUT, 10), row(STRIKE, 100)])]);
            let bot = fixture.spawn_player(|player| {
                player.class = WARRIOR;
                player.level = 10;
                player.money = money;
            });
            let trainer = fixture.spawn_creature(|creature| {
                creature.entry = TRAINER_ENTRY;
                creature.npc_flags = super::npcflag::GOSSIP | super::npcflag::TRAINER;
                creature.trainer_type = 0;
                creature.trainer_class = WARRIOR;
                creature.position.x = 1.0;
            });
            (fixture, bot, trainer)
        };
        let known = |fixture: &mut TestMap, bot| match fixture.map().sim.map.get(bot) {
            Some(crate::entities::Entity::Player(player)) => (player.spells.clone(), player.money),
            _ => (Vec::new(), 0),
        };

        // 105 copper: the strike (100) goes first, the shout (10) no longer fits.
        let (mut fixture, bot, trainer) = build(105);
        assert_eq!(super::bot_train_at(fixture.map(), bot, trainer, 0), 100);
        let (spells, money) = known(&mut fixture, bot);
        assert!(spells.contains(&STRIKE) && !spells.contains(&SHOUT));
        assert_eq!(money, 5);

        // 105 copper but 50 kept for repairs: only the shout fits what is spare.
        let (mut fixture, bot, trainer) = build(105);
        assert_eq!(super::bot_train_at(fixture.map(), bot, trainer, 50), 10);
        let (spells, money) = known(&mut fixture, bot);
        assert!(spells.contains(&SHOUT) && !spells.contains(&STRIKE));
        assert_eq!(money, 95);
    }

    #[test]
    fn damage_outranks_heals_outrank_the_rest() {
        assert_eq!(super::bot_spell_priority(&[2, 0, 0], &[0; 3]), 0);
        assert_eq!(super::bot_spell_priority(&[6, 0, 0], &[3, 0, 0]), 0);
        assert_eq!(super::bot_spell_priority(&[10, 0, 0], &[0; 3]), 1);
        assert_eq!(super::bot_spell_priority(&[6, 2, 0], &[8, 0, 0]), 0);
        assert_eq!(super::bot_spell_priority(&[6, 0, 0], &[29, 0, 0]), 2);
    }

    /// A trainer's skill requirement reads the skill's BASE value — trained value plus the
    /// permanent bonus: a gnome engineer at 210 with Engineering Specialization's +15 meets a
    /// reqskillvalue of 225. The temporary bonus does not count.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetTrainerSpellState` (:3990-3992,
    /// `GetSkillValueBase(reqSkill) < reqSkillValue`)
    #[tokio::test]
    async fn a_trainer_skill_requirement_counts_the_permanent_skill_bonus() {
        let mut fixture = TestMap::new();
        let row = TrainerSpellRow {
            spell: 90_001,
            spell_cost: 0,
            req_skill: 202,
            req_skill_value: 225,
            req_level: 0,
            req_abilities: [0; 3],
            condition_id: 0,
        };
        let rank = |perm_bonus: i16, temp_bonus: i16| SkillRank {
            skill: 202,
            value: 210,
            max: 300,
            temp_bonus,
            perm_bonus,
        };
        let gnome = fixture.spawn_player(|player| player.skills = vec![rank(15, 0)]);
        let buffed = fixture.spawn_player(|player| player.skills = vec![rank(0, 15)]);

        let world = fixture.map();
        let state = |guid| match world.sim.map.get(guid) {
            Some(crate::entities::Entity::Player(player)) => {
                trainer_spell_state(world, player, &row, 90_002, 0)
            }
            _ => u8::MAX,
        };
        assert_eq!(state(gnome), trainer_state::GREEN, "210 + 15 permanent");
        assert_eq!(
            state(buffed),
            trainer_state::RED,
            "a temporary bonus does not count"
        );
    }

    /// The `SMSG_TRAINER_LIST` header's trainer type is derived from the offered spells, not read
    /// from `creature_template`: `2` (tradeskills) only when some row's wrapper teaches a
    /// profession spell (its `EffectTriggerSpell[0]` carries a profession `SPELL_EFFECT_SKILL`),
    /// else `0`. A `trainertype = 2` recipe vendor like Finbus Geargrind (1676) sends `0`.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendTrainerList`
    /// (:157-158) over classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadTrainers`
    /// (:8967-8968, `if (IsProfessionSpell(EffectTriggerSpell[0])) data.trainerType = 2`)
    #[tokio::test]
    async fn the_trainer_list_header_type_comes_from_the_offered_spells() {
        /// `SPELL_EFFECT_SKILL`, carried in effect slot 1 by a profession rank.
        const EFFECT_SKILL: i32 = 118;
        const COOKING: i32 = 185;
        const RECIPE_TRAINER: u32 = 1_676;
        const COOKING_TRAINER: u32 = 1_355;
        let mut cooking_rank = crate::spells::SpellTemplate::test_zeroed();
        cooking_rank.id = 2_550;
        cooking_rank.effect = [0, EFFECT_SKILL, 0];
        cooking_rank.misc_value = [0, COOKING, 0];
        let mut rank_wrapper = crate::spells::SpellTemplate::test_zeroed();
        rank_wrapper.id = 2_551;
        rank_wrapper.effect_trigger_spell = [2_550, 0, 0];
        let mut recipe = crate::spells::SpellTemplate::test_zeroed();
        recipe.id = 3_960;
        let mut recipe_wrapper = crate::spells::SpellTemplate::test_zeroed();
        recipe_wrapper.id = 3_961;
        recipe_wrapper.effect_trigger_spell = [3_960, 0, 0];
        let row = |spell: u32| TrainerSpellRow {
            spell,
            spell_cost: 0,
            req_skill: 0,
            req_skill_value: 0,
            req_level: 0,
            req_abilities: [0; 3],
            condition_id: 0,
        };
        let mut fixture = TestMap::new()
            .with_spells([cooking_rank, rank_wrapper, recipe, recipe_wrapper])
            .with_trainer_spells([
                (RECIPE_TRAINER, vec![row(3_961)]),
                (COOKING_TRAINER, vec![row(3_961), row(2_551)]),
            ]);
        let player = fixture.spawn_player(|_| {});
        let trainer = |fixture: &mut TestMap, entry: u32| {
            fixture.spawn_creature(|creature| {
                creature.entry = entry;
                creature.npc_flags = super::npcflag::GOSSIP | super::npcflag::TRAINER;
                creature.trainer_type = 2;
            })
        };
        let recipes_only = trainer(&mut fixture, RECIPE_TRAINER);
        let teaches_cooking = trainer(&mut fixture, COOKING_TRAINER);
        let header_type = |fixture: &mut TestMap| {
            fixture
                .drain_packets(player)
                .into_iter()
                .find_map(|out| match out {
                    crate::world::Outgoing::Packet { opcode, body }
                        if opcode == wire::SMSG_TRAINER_LIST =>
                    {
                        body.get(8..12)
                            .and_then(|word| <[u8; 4]>::try_from(word).ok())
                            .map(u32::from_le_bytes)
                    }
                    _ => None,
                })
        };

        super::send_trainer_list(fixture.map(), player, recipes_only);
        assert_eq!(header_type(&mut fixture), Some(0), "recipes only");
        super::send_trainer_list(fixture.map(), player, teaches_cooking);
        assert_eq!(header_type(&mut fixture), Some(2), "a profession rank");
    }
}
