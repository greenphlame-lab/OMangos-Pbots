//! The login pass that trains a character's spells from the skills it loaded with, and the
//! spellbook rank bookkeeping it shares with the in-world `learn_spell`.
//!
//! A character's `character_spell` rows are not the whole truth about what it knows: every skill
//! line also auto-teaches the `SkillLineAbility` spells flagged `learnOnGetSkill` (a race's
//! language spells, a profession's starter recipes). Upstream re-derives those at EVERY login, so a
//! character saved before such a spell was granted — or whose row was lost — gets it back the next
//! time it enters the world. Without this pass an old Undead with Orcish and Gutterspeak at 300
//! knows neither Language spell, so the client's chat-language menu is empty and their own chat
//! comes back garbled.

use std::collections::HashSet;

use db::PgPool;
use dbc::Dbc;

use crate::entities::{Player, SkillRank, delete_spell, save_spell, set_spell_active};
use crate::spells::{SpellStore, SpellTemplate};

/// `SPELL_EFFECT_SKILL`. upstream: classic/src/game/Spells/SpellAuraDefines.h `SpellEffects`.
const SPELL_EFFECT_SKILL: i32 = 118;

/// What the login training pass changed in a spellbook, for persistence. Each list is in the order
/// the change happened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginSkillTraining {
    /// Spells added to the book (new `character_spell` rows).
    pub learned: Vec<u32>,
    /// Known or newly added spells that became inactive — a lower rank a newly added spell
    /// supersedes, a new rank a known higher one supersedes, or a dependent spell taught inactive
    /// (`active = false` on their rows).
    pub deactivated: Vec<u32>,
    /// Spells removed from the book (their rows deleted).
    pub removed: Vec<u32>,
}

impl LoginSkillTraining {
    /// Whether the pass changed nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.learned.is_empty() && self.deactivated.is_empty() && self.removed.is_empty()
    }
}

/// The `(skill, step)` a spell's first `SPELL_EFFECT_SKILL` effect with both a skill and a step
/// teaches — the spell's `SpellLearnSkill` node, if it has one.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellLearnSkills` (`skill =
/// EffectMiscValue`, `step = CalculateSimpleValue`, first effect with both non-zero) +
/// `SpellMgr::GetSpellLearnSkill`
#[must_use]
pub(crate) fn spell_learn_skill(template: &SpellTemplate) -> Option<(u16, u16)> {
    (0..3).find_map(|slot| {
        if template.effect.get(slot) != Some(&SPELL_EFFECT_SKILL) {
            return None;
        }
        let skill = template.misc_value.get(slot).copied().unwrap_or(0);
        // upstream: `SpellEntry::CalculateSimpleValue` — `EffectBasePoints + EffectBaseDice`.
        let step = template.base_points.get(slot).copied().unwrap_or(0)
            + template.base_dice.get(slot).copied().unwrap_or(0);
        match (u16::try_from(skill), u16::try_from(step)) {
            (Ok(skill), Ok(step)) if skill != 0 && step != 0 => Some((skill, step)),
            _ => None,
        }
    })
}

/// The known, still-active rank `spell` replaces in the book: the one whose
/// `SkillLineAbility.forward_spellid` names `spell`. `0` when none. That linkage is the only key
/// upstream uses; the spell chain is deliberately not consulted, because it also carries the talent
/// ranks (built from `Talent.dbc`), and a talent rank never supersedes — it unlearns its lower ranks
/// instead.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::addSpell` — the
/// `GetSpellBookSuccessorSpellId(m_spell.first) == spell_id` sweep (:3321-3346)
#[must_use]
pub(crate) fn book_rank_replaced_by(
    dbc: &Dbc,
    spells: &[u32],
    inactive: &[u32],
    spell: u32,
) -> u32 {
    spells
        .iter()
        .copied()
        .find(|known| !inactive.contains(known) && dbc.spellbook_successor(*known) == spell)
        .unwrap_or(0)
}

/// The known, still-active HIGHER rank that supersedes `spell`, reached by walking `spell`'s own
/// `forward_spellid` links. `0` when none. A rank learned under it joins the book inactive.
///
/// Upstream intends exactly this (the `else if` arm "mark new spell as disable (not learned yet for
/// client and will not learned)") but tests `m_spell.first == spell_id`, which a spell not yet in
/// `m_spells` can never satisfy, so the arm is dead and the lower rank is stored active. Fixed here:
/// see `UPSTREAM_BUGS.md` (A lower rank learned under a known higher one stays active beside it).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::addSpell` (:3347-3363)
#[must_use]
pub(crate) fn book_rank_superseding(
    dbc: &Dbc,
    spells: &[u32],
    inactive: &[u32],
    spell: u32,
) -> u32 {
    let mut next = dbc.spellbook_successor(spell);
    // Bounded: a chain is at most a handful of ranks, and a malformed cyclic link must not spin.
    for _ in 0..64 {
        if next == 0 || next == spell {
            return 0;
        }
        if spells.contains(&next) && !inactive.contains(&next) {
            return next;
        }
        next = dbc.spellbook_successor(next);
    }
    0
}

/// Whether the previous rank about to be back-filled is TAUGHT by a talent rank the player has not
/// bought — in which case upstream refuses the back-fill ("We do not learn previous rank if its owned
/// by a talent we don't know").
///
/// The scan is upstream's, shape for shape: walk every talent whose tab admits the class, take the
/// FIRST rank spell that `spell_learn_spell`-teaches `prev`, and stop at the first talent that yields
/// one — the verdict is then simply "does the book hold that rank".
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::addSpell` (the `IsSpellLearnToSpell`
/// parent scan, :3274-3312) -> classic/src/game/Spells/SpellMgr.h `IsSpellLearnToSpell`
#[must_use]
pub(crate) fn prev_rank_owned_by_an_unknown_talent(
    dbc: &Dbc,
    spell_store: &SpellStore,
    class: u8,
    spells: &[u32],
    prev: u32,
) -> bool {
    let class_mask = 1_u32 << u32::from(class).saturating_sub(1).min(31);
    for (_, talent) in dbc.talents() {
        if dbc.talent_tab_class_mask(talent.tab) & class_mask == 0 {
            continue;
        }
        let parent = talent.ranks.iter().copied().find(|&rank| {
            rank != 0
                && spell_store
                    .learned_spells(rank)
                    .iter()
                    .any(|learn| learn.spell == prev)
        });
        if let Some(parent) = parent {
            // The reference breaks out of the talent loop on the FIRST talent with a parent, so a
            // later talent teaching the same spell never overrides this verdict.
            return !spells.contains(&parent);
        }
    }
    false
}

/// Trains the spells a character's loaded skills teach, exactly as the reference does at the end
/// of `_LoadSpells`: for every skill line still held (in skill-id order, `mSkillStatus` being a
/// `std::map`), `UpdateSkillTrainedSpells(skill, value)` with the line's base value.
///
/// Per race/class-fitting `SkillLineAbility` row of the line:
/// - a `learnOnGetSkill` spell whose `req_skill_value` the value reaches is added to the book;
/// - one the value falls short of is removed — but `removeSpell` only finds what `m_spells` already
///   holds at that point of the load: the talent ranks `_LoadSpells` adds BEFORE this pass, and the
///   spells this pass itself added. The stored ordinary spells are added AFTER it, so a stored spell
///   is never removed here (and is re-added right after upstream);
/// - a trainer-taught row that is the line's original profession spell (its `SpellLearnSkill` node
///   teaches this line at a step below the one the character holds) is restored if missing — the
///   "we miss it somehow - repair" arm.
///
/// Adding is `addSpell(spell, true, true, true, false)` — the load-time, no-packet form that still
/// marks the row `PLAYERSPELL_NEW` so `_SaveSpells` writes it. Its load-time side effects are
/// carried here: a talent rank drops its talent's lower ranks, any other spell back-fills its
/// previous chain rank first (unless an unbought talent owns it), the spellbook successor links
/// deactivate whichever rank is superseded, and the `spell_learn_spell` dependents follow. A passive
/// among the new spells takes effect when the character is added to its map, like every other spell
/// in the book. Nothing is sent: the caller's `SMSG_INITIAL_SPELLS` carries the result.
///
/// `skills` are the post-`_LoadSkills` ranks (the caller normalises them first); a zeroed rank is
/// upstream's `SKILL_DELETED` slot and is skipped. Returns what changed, for
/// [`persist_login_skill_training`].
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSpells` ("train spells by loaded
/// skills", :15270-15275) → `Player::UpdateSkillTrainedSpells` (:5641-5698) → `Player::addSpell` /
/// `Player::removeSpell`
#[must_use]
pub fn train_spells_by_loaded_skills(
    dbc: &Dbc,
    spell_store: &SpellStore,
    player: &mut Player,
    skills: &[SkillRank],
) -> LoginSkillTraining {
    let (race, class) = (player.race, player.class);
    let mut book = LoadingBook {
        dbc,
        spell_store,
        class,
        spells: &mut player.spells,
        inactive: &mut player.disabled_spells,
        // `m_spells` at this point of `_LoadSpells`: the talent ranks it has already added.
        loaded: HashSet::new(),
        adding: HashSet::new(),
        changes: LoginSkillTraining::default(),
    };
    book.loaded = book
        .spells
        .iter()
        .copied()
        .filter(|&spell| dbc.talent_rank_position(spell).is_some())
        .collect();
    let mut held: Vec<SkillRank> = skills
        .iter()
        .copied()
        .filter(|rank| rank.value != 0)
        .collect();
    held.sort_by_key(|rank| rank.skill);
    for rank in held {
        // upstream: `GetSkillStep(id)` — the step the line's cap stands for.
        let step = dbc.skill_step_for_max(rank.skill, rank.max, race, class);
        for ability in dbc.skill_abilities(rank.skill, race, class) {
            if !ability.learn_on_get_skill {
                // An original profession spell the character somehow lost: its learn-skill node
                // teaches this very line at a lower step than the one held. upstream: the
                // `!pAbility->learnOnGetSkill` repair arm.
                let repairs = spell_store
                    .get(ability.spell)
                    .and_then(spell_learn_skill)
                    .is_some_and(|(skill, learn_step)| skill == rank.skill && learn_step < step);
                if repairs && !book.spells.contains(&ability.spell) {
                    book.add(ability.spell, true);
                }
                continue;
            }
            if u32::from(rank.value) < ability.required {
                book.remove_loaded(ability.spell);
            } else {
                book.add(ability.spell, true);
            }
        }
    }
    book.backfill_lower_ranks();
    book.changes
}

/// The session's half of the login pass: trains `player`'s spells from its skills as
/// `_LoadSkills` leaves them (normalised here on a copy — the world registry normalises and persists
/// the skill rows themselves when the player is handed over) and persists the result, so the
/// enter-world `SMSG_INITIAL_SPELLS` built next carries them. The client builds its chat-language
/// menu from that list.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` → `_LoadSkills` →
/// `_LoadSpells` ("train spells by loaded skills") → `SendInitialPacketsBeforeAddToMap`
pub fn train_login_spells(dbc: &Dbc, spell_store: &SpellStore, pool: &PgPool, player: &mut Player) {
    let (skills, _) = crate::entities::normalize_loaded_skills(
        dbc,
        player.level,
        player.race,
        player.class,
        player.skills.clone(),
    );
    let trained = train_spells_by_loaded_skills(dbc, spell_store, player, &skills);
    persist_login_skill_training(pool, player.guid.counter(), &trained);
}

/// Persists what [`train_spells_by_loaded_skills`] changed: the new rows (then their `active`
/// flags), the deactivations of known rows, and the deletions — through the character's persistence
/// shard, so the writes stay ordered with the rest of its writes. upstream: `_SaveSpells` writing
/// the `PLAYERSPELL_NEW` / `PLAYERSPELL_CHANGED` / `PLAYERSPELL_REMOVED` states the pass left.
pub fn persist_login_skill_training(pool: &PgPool, counter: u32, changes: &LoginSkillTraining) {
    if changes.is_empty() {
        return;
    }
    let (pool, changes) = (pool.clone(), changes.clone());
    crate::persist::submit(u64::from(counter), async move {
        for &spell in &changes.learned {
            if let Err(err) = save_spell(&pool, counter, spell).await {
                tracing::error!(
                    counter,
                    spell,
                    ?err,
                    "could not persist a skill-trained spell"
                );
            }
        }
        for &spell in &changes.deactivated {
            if let Err(err) = set_spell_active(&pool, counter, spell, false).await {
                tracing::error!(counter, spell, ?err, "could not persist a superseded rank");
            }
        }
        for &spell in &changes.removed {
            if let Err(err) = delete_spell(&pool, counter, spell).await {
                tracing::error!(counter, spell, ?err, "could not delete an untrained spell");
            }
        }
    });
}

/// The spellbook as `_LoadSpells` holds it while the skill pass runs.
struct LoadingBook<'a> {
    dbc: &'a Dbc,
    spell_store: &'a SpellStore,
    class: u8,
    spells: &'a mut Vec<u32>,
    inactive: &'a mut Vec<u32>,
    /// What upstream's `m_spells` holds so far: the talent ranks added before the pass, plus what
    /// the pass itself added. Only these can be removed.
    loaded: HashSet<u32>,
    /// Spells whose `add` is on the stack — a malformed cyclic chain or dependency must not spin.
    adding: HashSet<u32>,
    changes: LoginSkillTraining,
}

impl LoadingBook<'_> {
    /// `addSpell(spell, active, learning = true, dependent = true, disabled = false)` before the
    /// character is in the world. upstream: classic/src/game/Entities/Player.cpp `Player::addSpell`
    fn add(&mut self, spell: u32, active: bool) {
        // Known — `addSpell` on a known spell in the state asked for changes nothing; the stored
        // row's own `active` flag stands.
        if self.spells.contains(&spell) || !self.adding.insert(spell) {
            return;
        }
        self.add_new(spell, active);
        self.adding.remove(&spell);
    }

    /// [`Self::add`] for a spell the book does not hold.
    fn add_new(&mut self, spell: u32, active: bool) {
        // upstream: the `sSpellTemplate.LookupEntry` refusal ("nonexistent in SpellStore").
        if self.spell_store.get(spell).is_none() {
            tracing::error!(spell, "skill-trained spell is not in the spell store");
            return;
        }
        if let Some((talent, weight)) = self.dbc.talent_rank_position(spell) {
            // A talent rank unlearns every lower rank of its talent. upstream: the `talentPos` arm.
            let lower: Vec<u32> = self.dbc.talent_info(talent).map_or_else(Vec::new, |info| {
                info.ranks
                    .iter()
                    .copied()
                    .take(usize::try_from(weight.saturating_sub(1)).unwrap_or(0))
                    .filter(|&rank| rank != 0)
                    .collect()
            });
            for rank in lower {
                self.remove_loaded(rank);
            }
        } else if let Some(prev) = self
            .spell_store
            .chain_node(spell)
            .map(|node| node.prev)
            .filter(|&prev| prev != 0)
            && !prev_rank_owned_by_an_unknown_talent(
                self.dbc,
                self.spell_store,
                self.class,
                self.spells,
                prev,
            )
        {
            // Back-fill the previous rank first. upstream: `addSpell(prev_spell, active, true,
            // true, disabled)` "at spells loading, no output, but allow save".
            self.add(prev, active);
        }
        // The rank bookkeeping only runs for an active spell. upstream: `if (newspell.active &&
        // !newspell.disabled)` around the successor sweep.
        let (replaced, superseded_by) = if active {
            let replaced = book_rank_replaced_by(self.dbc, self.spells, self.inactive, spell);
            let superseded_by = if replaced == 0 {
                book_rank_superseding(self.dbc, self.spells, self.inactive, spell)
            } else {
                0
            };
            (replaced, superseded_by)
        } else {
            (0, 0)
        };
        self.spells.push(spell);
        self.loaded.insert(spell);
        if let Some(index) = self.changes.removed.iter().position(|&gone| gone == spell) {
            // Removed earlier in this pass and back now: its row was never deleted.
            self.changes.removed.remove(index);
        } else {
            self.changes.learned.push(spell);
        }
        if !active || superseded_by != 0 {
            self.deactivate(spell);
        }
        if replaced != 0 {
            self.deactivate(replaced);
        }
        // The dependent spells taught with this one. upstream: the `GetSpellLearnSpellMapBounds`
        // loop — `addSpell(spellLearn.spell, spellLearn.active, true, true, false)` at loading.
        for dependent in self.spell_store.learned_spells(spell).to_vec() {
            self.add(dependent.spell, dependent.active);
        }
    }

    /// Back-fills every stored ranked spell's missing lower ranks, inactive under the rank above.
    /// Upstream's `_LoadSpells` runs each stored row through `addSpell`, whose non-talent arm
    /// learns the previous rank first ("at spells loading, no output, but allow save"), so a
    /// character never holds Heroic Strike 4 without ranks 1-3. Silvermoon books had lost those
    /// lower rows, and every trainer then offered rank 1 of the character's abilities as new
    /// ("all my spells, even ones I already have, are available at the trainer").
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSpells` → `Player::addSpell`
    /// (the `GetPrevSpellInChain` back-fill)
    fn backfill_lower_ranks(&mut self) {
        let stored: Vec<u32> = self.spells.clone();
        for spell in stored {
            // A talent rank unlearns its lower ranks rather than back-filling them.
            if self.dbc.talent_rank_position(spell).is_some() {
                continue;
            }
            let Some(prev) = self
                .spell_store
                .chain_node(spell)
                .map(|node| node.prev)
                .filter(|&prev| prev != 0)
            else {
                continue;
            };
            if self.spells.contains(&prev)
                || prev_rank_owned_by_an_unknown_talent(
                    self.dbc,
                    self.spell_store,
                    self.class,
                    self.spells,
                    prev,
                )
            {
                continue;
            }
            self.add(prev, true);
        }
    }

    /// Marks a book entry inactive (`active = false`).
    fn deactivate(&mut self, spell: u32) {
        if !self.inactive.contains(&spell) {
            self.inactive.push(spell);
            self.changes.deactivated.push(spell);
        }
    }

    /// `removeSpell(spell)` during the load: it finds only what `m_spells` already holds — the
    /// talent ranks and this pass's own additions. Higher chain ranks need no sweep: a talent's are
    /// talents (upstream skips those), and a pass-added spell's are stored spells, which are not
    /// loaded yet.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::removeSpell` (the `m_spells.find`
    /// early return, the dependent sweep, `PLAYERSPELL_NEW` erase vs `PLAYERSPELL_REMOVED`, and the
    /// lesser-rank arm: a talent re-learns its previous rank, an active ranked spell re-activates the
    /// lesser rank it had superseded)
    fn remove_loaded(&mut self, spell: u32) {
        if !self.loaded.contains(&spell) {
            return;
        }
        // Always try to remove all dependent spells first (needed to reset some talents properly).
        for dependent in self.spell_store.learned_spells(spell).to_vec() {
            if dependent.spell != spell {
                self.remove_loaded(dependent.spell);
            }
        }
        // Re-search: the dependent sweep may have taken it already.
        if !self.loaded.remove(&spell) {
            return;
        }
        let was_active = !self.inactive.contains(&spell);
        self.spells.retain(|&known| known != spell);
        self.inactive.retain(|&known| known != spell);
        self.changes.deactivated.retain(|&known| known != spell);
        if let Some(index) = self.changes.learned.iter().position(|&new| new == spell) {
            // A `PLAYERSPELL_NEW` entry is erased outright: it never had a row.
            self.changes.learned.remove(index);
        } else {
            self.changes.removed.push(spell);
        }
        let prev = self
            .spell_store
            .chain_node(spell)
            .map_or(0, |node| node.prev);
        if prev == 0 {
            return;
        }
        if self.dbc.talent_rank_position(spell).is_some() {
            // A talent's lesser rank is a talent too, and is learned back (`learn_low_rank`).
            self.add(prev, true);
        } else if was_active
            && self.dbc.spellbook_successor(prev) == spell
            && self.loaded.contains(&prev)
            && self.inactive.contains(&prev)
        {
            // The lesser rank this one had superseded is shown again.
            self.inactive.retain(|&known| known != prev);
            if let Some(index) = self.changes.deactivated.iter().position(|&off| off == prev) {
                self.changes.deactivated.remove(index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::world::Outgoing;

    /// Undead. upstream: `RACE_UNDEAD`.
    const UNDEAD: u8 = 5;
    /// Rogue. upstream: `CLASS_ROGUE`.
    const ROGUE: u8 = 4;
    /// `Language: Orcish`.
    const SKILL_ORCISH: u16 = 109;
    /// `Language Orcish`, the spell the skill teaches.
    const LANGUAGE_ORCISH: u32 = 669;
    /// `Language: Gutterspeak`.
    const SKILL_GUTTERSPEAK: u16 = 673;
    /// `Language Gutterspeak`, the spell the skill teaches.
    const LANGUAGE_GUTTERSPEAK: u32 = 17_737;
    /// `ABILITY_LEARNED_ON_GET_RACE_OR_CLASS_SKILL` — the `AcquireMethod` the language rows carry.
    const ON_GET_RACE_OR_CLASS_SKILL: i32 = 2;
    /// `SPELL_EFFECT_TRADE_SKILL`, effect 0 of a profession rank.
    const SPELL_EFFECT_TRADE_SKILL: i32 = 47;
    /// Tailoring.
    const SKILL_TAILORING: u16 = 197;
    /// Apprentice Tailoring (teaches step 1).
    const APPRENTICE_TAILORING: u32 = 3908;
    /// Journeyman Tailoring (teaches step 2).
    const JOURNEYMAN_TAILORING: u32 = 3909;

    fn rank(skill: u16, value: u16, max: u16) -> SkillRank {
        SkillRank {
            skill,
            value,
            max,
            temp_bonus: 0,
            perm_bonus: 0,
        }
    }

    fn spell(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell
    }

    /// A profession rank: `TRADE_SKILL` then `SKILL` teaching `step` of `skill`, the shape of
    /// 3908/3909 in `spell_template` (`EffectBasePoints + EffectBaseDice` is the step).
    fn profession_rank(id: u32, skill: u16, step: i32) -> SpellTemplate {
        let mut spell = spell(id);
        spell.effect = [SPELL_EFFECT_TRADE_SKILL, SPELL_EFFECT_SKILL, 0];
        spell.misc_value = [0, i32::from(skill), 0];
        spell.base_points = [0, step - 1, 0];
        spell.base_dice = [0, 1, 0];
        spell
    }

    fn undead_rogue(skills: Vec<SkillRank>, spells: Vec<u32>) -> Player {
        let mut player = Player::test_dummy();
        player.race = UNDEAD;
        player.class = ROGUE;
        player.level = 60;
        player.skills = skills;
        player.spells = spells;
        player.disabled_spells = Vec::new();
        player
    }

    /// The spell ids `SMSG_INITIAL_SPELLS` carries in the enter-world burst built for `player`.
    fn initial_spells(player: &Player, dbc: &Dbc) -> Vec<u32> {
        let body = crate::session::worldport_packets(player, dbc, [0; 8])
            .into_iter()
            .find_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_INITIAL_SPELLS =>
                {
                    Some(body)
                }
                _ => None,
            })
            .expect("the enter-world burst carries SMSG_INITIAL_SPELLS");
        let word = |at: usize| {
            u16::from_le_bytes([
                *body.get(at).expect("in the body"),
                *body.get(at + 1).expect("in the body"),
            ])
        };
        (0..usize::from(word(1)))
            .map(|index| u32::from(word(3 + index * 4)))
            .collect()
    }

    /// Psil, live in prod: an Undead rogue saved before the port granted language spells at create
    /// holds Orcish and Gutterspeak at 300/300 but neither Language spell, so the client's chat
    /// language menu is empty and their own chat comes back garbled. Upstream re-trains both from
    /// the skills at every login, before the spellbook is sent, and saves the new rows.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSpells` ("train spells by
    /// loaded skills") → `Player::UpdateSkillTrainedSpells` → `addSpell(spell, true, true, true,
    /// false)` (`learning` = true, so `_SaveSpells` writes the `PLAYERSPELL_NEW` rows)
    #[test]
    fn a_character_saved_without_its_language_spells_learns_them_from_its_language_skills() {
        // Arrange
        let mut dbc = Dbc::empty();
        dbc.push_skill_line_ability_acquired(
            LANGUAGE_ORCISH,
            SKILL_ORCISH,
            ON_GET_RACE_OR_CLASS_SKILL,
            1,
        );
        dbc.push_skill_line_ability_acquired(
            LANGUAGE_GUTTERSPEAK,
            SKILL_GUTTERSPEAK,
            ON_GET_RACE_OR_CLASS_SKILL,
            1,
        );
        let store =
            SpellStore::from_templates([spell(LANGUAGE_ORCISH), spell(LANGUAGE_GUTTERSPEAK)]);
        let skills = vec![
            rank(SKILL_GUTTERSPEAK, 300, 300),
            rank(SKILL_ORCISH, 300, 300),
        ];
        let mut psil = undead_rogue(skills.clone(), vec![1752]);

        // Act
        let trained = train_spells_by_loaded_skills(&dbc, &store, &mut psil, &skills);

        // Assert — both are known, in skill-id order, saved as new rows, and in the spellbook the
        // client builds its language menu from.
        assert_eq!(
            trained.learned,
            vec![LANGUAGE_ORCISH, LANGUAGE_GUTTERSPEAK],
            "skill 109 trains first (`mSkillStatus` is ordered by skill id)"
        );
        assert!(trained.removed.is_empty() && trained.deactivated.is_empty());
        let sent = initial_spells(&psil, &dbc);
        for language in [LANGUAGE_ORCISH, LANGUAGE_GUTTERSPEAK] {
            assert!(psil.spells.contains(&language), "{language} joins the book");
            assert!(
                sent.contains(&language),
                "{language} reaches SMSG_INITIAL_SPELLS"
            );
        }
        assert!(sent.contains(&1752), "the stored spells are still sent");

        // …and a second pass (the world registry's, after the session's) changes nothing.
        let again = train_spells_by_loaded_skills(&dbc, &store, &mut psil, &skills);
        assert!(again.is_empty(), "the pass is idempotent: {again:?}");
    }

    /// The below-threshold arm, as it runs at login: `removeSpell` only finds what `m_spells` holds
    /// at that point of `_LoadSpells` — the talent ranks it added before the pass. A stored ordinary
    /// spell is added after the pass and survives; a talent rank the skill no longer reaches is
    /// removed and its row deleted.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateSkillTrainedSpells`
    /// (`if (currVal < pAbility->req_skill_value) removeSpell(pAbility->spellId)`) +
    /// `Player::_LoadSpells` (talents `addSpell`ed in the row loop, the rest after the pass) +
    /// `Player::removeSpell` (the `m_spells.find` early return)
    #[test]
    fn a_requirement_above_the_skill_removes_only_what_the_load_has_already_added() {
        // Arrange — two auto-taught abilities of one line needing 200, a character holding 100.
        const SKILL: u16 = 633;
        const STORED: u32 = 5001;
        const TALENT_RANK: u32 = 5002;
        let mut dbc = Dbc::empty();
        dbc.push_skill_line_ability_acquired(STORED, SKILL, 1, 200);
        dbc.push_skill_line_ability_acquired(TALENT_RANK, SKILL, 1, 200);
        dbc.push_talent_tab(1, 1 << (ROGUE - 1));
        dbc.push_talent(1, 1, [TALENT_RANK, 0, 0, 0, 0]);
        let store = SpellStore::from_templates([spell(STORED), spell(TALENT_RANK)]);
        let skills = vec![rank(SKILL, 100, 300)];
        let mut player = undead_rogue(skills.clone(), vec![STORED, TALENT_RANK]);

        // Act
        let trained = train_spells_by_loaded_skills(&dbc, &store, &mut player, &skills);

        // Assert
        assert_eq!(
            trained.removed,
            vec![TALENT_RANK],
            "only the loaded talent rank goes"
        );
        assert!(
            trained.learned.is_empty(),
            "nothing reaches its requirement"
        );
        assert_eq!(
            player.spells,
            vec![STORED],
            "the stored ordinary spell stays"
        );
    }

    /// The repair arm: an original profession spell (trainer-taught, so not `learnOnGetSkill`)
    /// whose learn-skill node teaches a LOWER step of the line than the one held is restored when
    /// missing. Journeyman Tailoring stays the active rank, so the restored Apprentice rank joins
    /// the book superseded and is not sent.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateSkillTrainedSpells` (the
    /// `!pAbility->learnOnGetSkill` → `GetSpellLearnSkill` → `training->step < step` repair) +
    /// `Player::addSpell`'s spellbook-successor bookkeeping
    /// A book holding a high rank of a trainer ability without its lower ranks gets them back,
    /// saved and inactive under the rank above — so a trainer no longer offers rank 1 as new.
    /// upstream: `Player::_LoadSpells` → `Player::addSpell`'s previous-rank back-fill.
    #[test]
    fn a_rank_saved_without_its_lower_ranks_gets_them_back_inactive() {
        // Heroic Strike ranks 1-4.
        const RANKS: [u32; 4] = [78, 284, 285, 1608];
        let mut dbc = Dbc::empty();
        let links = || RANKS.iter().copied().zip(RANKS.iter().copied().skip(1));
        for (lower, higher) in links() {
            dbc.insert_spellbook_successor(lower, higher);
        }
        let mut store = SpellStore::from_templates(RANKS.map(spell));
        store.augment_ability_chains(links());
        let mut player = undead_rogue(Vec::new(), vec![78, 1608]);
        player.disabled_spells = vec![78];

        let trained = train_spells_by_loaded_skills(&dbc, &store, &mut player, &[]);

        for rank in [78, 284, 285, 1608] {
            assert!(player.spells.contains(&rank), "rank {rank} known");
        }
        assert_eq!(trained.learned, vec![284, 285]);
        assert!(trained.deactivated.contains(&284) && trained.deactivated.contains(&285));
        assert!(
            !player.disabled_spells.contains(&1608),
            "the top rank stays active"
        );
        let sent = initial_spells(&player, &dbc);
        assert!(sent.contains(&1608) && !sent.contains(&285) && !sent.contains(&284));
    }

    #[test]
    fn a_lost_original_profession_spell_is_repaired_below_the_held_rank() {
        // Arrange — Tailoring at Journeyman (step 2, cap 150), knowing Journeyman but not
        // Apprentice.
        let mut dbc = Dbc::empty();
        dbc.push_skill_line_ability(APPRENTICE_TAILORING, SKILL_TAILORING);
        dbc.push_skill_line_ability(JOURNEYMAN_TAILORING, SKILL_TAILORING);
        dbc.insert_spellbook_successor(APPRENTICE_TAILORING, JOURNEYMAN_TAILORING);
        dbc.push_skill_race_class_info(SKILL_TAILORING, 1 << (UNDEAD - 1), 1 << (ROGUE - 1), 0, 1);
        let mut value = [0_i32; 16];
        value[..4].copy_from_slice(&[75, 150, 225, 300]);
        dbc.skill_tiers
            .rows
            .push(wow_dbc::vanilla_tables::skill_tiers::SkillTiersRow {
                id: wow_dbc::vanilla_tables::skill_tiers::SkillTiersKey::new(1),
                cost: [0; 16],
                value,
            });
        let store = SpellStore::from_templates([
            profession_rank(APPRENTICE_TAILORING, SKILL_TAILORING, 1),
            profession_rank(JOURNEYMAN_TAILORING, SKILL_TAILORING, 2),
        ]);
        let skills = vec![rank(SKILL_TAILORING, 120, 150)];
        let mut player = undead_rogue(skills.clone(), vec![JOURNEYMAN_TAILORING]);

        // Act
        let trained = train_spells_by_loaded_skills(&dbc, &store, &mut player, &skills);

        // Assert — Apprentice is back, saved, and inactive under Journeyman; Journeyman (step 2,
        // not below the held step) is never a repair candidate.
        assert_eq!(trained.learned, vec![APPRENTICE_TAILORING]);
        assert_eq!(trained.deactivated, vec![APPRENTICE_TAILORING]);
        assert!(player.spells.contains(&APPRENTICE_TAILORING));
        let sent = initial_spells(&player, &dbc);
        assert!(sent.contains(&JOURNEYMAN_TAILORING));
        assert!(
            !sent.contains(&APPRENTICE_TAILORING),
            "the superseded rank is not sent"
        );
    }
}
