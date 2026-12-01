//! The per-cast `SMSG_SPELLLOGEXECUTE` accumulator — upstream's `SpellLog` class.
//!
//! Upstream keeps one `SpellLog` on the `Spell` object for the cast's lifetime: `Initialize`
//! writes the header, every effect with something worth showing calls `AddLog(effect, …)`, and
//! `_handle_finish_phase` flushes the whole thing once with `SendToSet`. The port has no per-cast
//! object — effect handlers are `&mut MapState` methods — so the accumulator lives on
//! [`CastState`](super::cast_state::CastState) and is scoped with the same save/restore discipline
//! the port already uses for `cast_item` / `triggered_by` / `triggered`: [`apply_landings`]
//! `mem::take`s the parent's blocks on entry, runs the cast, flushes its own, and restores. That
//! reproduces the C++ lifetime exactly — a triggered cast builds a `Spell` of its own, so its log
//! entries can never land in the parent's packet.
//!
//! The wire bytes are assembled in [`wire::server::spell_log`]; nothing here knows the layout.
//!
//! # Two flush points, as upstream has
//!
//! [`MapState::finish_spell_log`] is `_handle_finish_phase`: it runs once per cast and honours the
//! `SPELL_ATTR_DO_NOT_LOG | SPELL_ATTR_DO_NOT_DISPLAY` gate (`m_needSpellLog`).
//! [`MapState::send_spell_log`] is bare `SendToSet`, used by the two effects that must flush
//! mid-cast: `EffectFeedPet` sends "before remove it from player inventory" and `EffectDismissPet`
//! "before remove it from map to avoid 'unknown' name". Upstream calls `SendToSet` *directly* at
//! both sites, with no `m_needSpellLog` test — so the early flush is deliberately ungated here too.
//! `SendToSet` re-`Initialize`s afterwards, which is why both take the whole accumulator: a later
//! effect in the same cast starts a fresh packet.
//!
//! # Audience
//!
//! `SendToSet` is `GetTrueCaster()->SendMessageToSet(m_spellLogData, true)` — the caster sees its
//! own log. The port's self-including helper is
//! [`players_near_pos`](MapState::players_near_pos); [`players_near`](MapState::players_near)
//! filters the origin out and would silently drop the caster's own combat-log line.
//!
//! upstream: classic/src/game/Spells/Spell.h [`SpellLog`] (:229-247),
//! classic/src/game/Spells/Spell.cpp [`SpellLog::Initialize`] (:330-338),
//! [`SpellLog::FinalizePrevious`] (:340-348), [`SpellLog::SetCurrentEffect`] (:350-366),
//! [`SpellLog::SendToSet`] (:368-382), [`Spell::_handle_finish_phase`] (:3496-3501).

use shared::ObjectGuid;
use wire::server::spell_log::{SpellLogEffect, SpellLogTarget, spell_log_execute};

use super::{Entity, MapState};
use crate::spells;

/// One effect block under construction: the `SPELL_EFFECT_*` id and every target that logged it,
/// in the order the effects processed them.
///
/// upstream: the span of `m_spellLogData` between two `SetCurrentEffect` headers, whose target
/// counter `FinalizePrevious` back-patches.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpellLogBlock {
    /// The `SPELL_EFFECT_*` id this block reports.
    pub(crate) effect: u32,
    /// The per-target payloads, all of the variant this effect's `AddLog` call passes.
    pub(crate) targets: Vec<SpellLogTarget>,
}

/// The parent cast's log state, stashed by [`MapState::open_cast_spell_log`] while a cast holds its
/// own log open, and handed back to [`MapState::close_cast_spell_log`].
#[must_use]
pub(crate) struct HeldSpellLog {
    /// The parent cast's accumulated blocks.
    blocks: Vec<SpellLogBlock>,
    /// Whether the parent held its own log open.
    held: bool,
}

/// One pass or landing batch's log scope, from [`MapState::begin_pass_spell_log`] to
/// [`MapState::end_pass_spell_log`].
#[must_use]
pub(crate) struct PassSpellLog {
    /// The pass joined its cast's open log, which the cast flushes.
    joined: bool,
    /// The parent's blocks, stashed while the pass logs into a packet of its own.
    parent: Option<Vec<SpellLogBlock>>,
}

impl MapState {
    /// Records one `AddLog(effect, …)` against the in-flight cast.
    ///
    /// Consecutive entries for the same effect id share one block and bump its target count, which
    /// is upstream's `SetCurrentEffect` fold — an area taunt logs one `SPELL_EFFECT_ATTACK_ME`
    /// block naming every unit it pulled, not one block each.
    ///
    /// Only the *last* block is a fold candidate, exactly as upstream (`effect == m_currentEffect`
    /// compares against the open block alone), so an A/B/A effect order yields three blocks.
    ///
    /// upstream: classic/src/game/Spells/Spell.h [`SpellLog::AddLog`] (:241-247),
    /// classic/src/game/Spells/Spell.cpp [`SpellLog::SetCurrentEffect`] (:350-366).
    pub(crate) fn log_spell_effect(&mut self, effect: i32, entry: SpellLogTarget) {
        let Ok(effect) = u32::try_from(effect) else {
            return; // not a real SPELL_EFFECT_* id; upstream's uint32 cast never sees one
        };
        let blocks = &mut self.sim.cast.spell_log;
        match blocks.last_mut() {
            Some(block) if block.effect == effect => block.targets.push(entry),
            _ => blocks.push(SpellLogBlock {
                effect,
                targets: vec![entry],
            }),
        }
    }

    /// Sends the accumulated blocks as `SMSG_SPELLLOGEXECUTE` to everyone who can see `caster`,
    /// the caster included, and empties the accumulator — upstream's `SendToSet` plus the
    /// `Initialize()` it ends with.
    ///
    /// A cast that logged nothing sends nothing: [`spell_log_execute`] returns `None` on an
    /// empty block list, mirroring `if (!m_spellLogDataEffectsCounter) return;`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp [`SpellLog::SendToSet`] (:368-382).
    pub(crate) fn send_spell_log(&mut self, caster: ObjectGuid, spell_id: u32) {
        let blocks = std::mem::take(&mut self.sim.cast.spell_log);
        let effects: Vec<SpellLogEffect<'_>> = blocks
            .iter()
            .map(|block| SpellLogEffect {
                effect: block.effect,
                targets: &block.targets,
            })
            .collect();
        let Some((opcode, body)) = spell_log_execute(caster.raw(), spell_id, &effects) else {
            return;
        };
        // `GetTrueCaster()`'s visibility set. The port has no true-caster indirection (a
        // gameobject-cast spell is attributed to the unit that owns the cast), so the cast's own
        // caster is the origin.
        let Some(position) = self.sim.map.get(caster).map(Entity::position) else {
            return; // the caster left the world mid-cast; upstream's IsInWorld() guard
        };
        for observer in self.players_near_pos(&position) {
            self.send_raw(observer, opcode, body.clone());
        }
    }

    /// Opens the cast's own `SpellLog` and holds it open for the passes the cast runs next — its
    /// targetless pass and its unit landings — so they all log into ONE accumulator. Returns the
    /// parent cast's state, to hand back to [`Self::close_cast_spell_log`].
    ///
    /// upstream: `SpellLog::Initialize` (`m_spellLog` is per `Spell`), shared by
    /// `Spell::DoAllTargetlessEffects` and `Spell::DoAllEffectOnTarget`
    pub(crate) fn open_cast_spell_log(&mut self) -> HeldSpellLog {
        HeldSpellLog {
            blocks: std::mem::take(&mut self.sim.cast.spell_log),
            held: std::mem::replace(&mut self.sim.cast.spell_log_held, true),
        }
    }

    /// Flushes the log a cast held open with [`Self::open_cast_spell_log`], once, and restores the
    /// parent cast's. upstream: `Spell::_handle_finish_phase` (:3496-3501)
    pub(crate) fn close_cast_spell_log(
        &mut self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        parent: HeldSpellLog,
    ) {
        self.sim.cast.spell_log_held = parent.held;
        self.finish_spell_log(caster, spell);
        self.sim.cast.spell_log = parent.blocks;
    }

    /// Begins one pass or landing batch's logging: when the cast holds its log open, the pass
    /// joins it (`None`, no flush of its own); otherwise it opens its own, stashing the parent's
    /// blocks. Either way the hold is cleared for the pass's duration, so a cast nested inside it
    /// opens a log of its own. Paired with [`Self::end_pass_spell_log`].
    pub(crate) fn begin_pass_spell_log(&mut self) -> PassSpellLog {
        let joined = std::mem::replace(&mut self.sim.cast.spell_log_held, false);
        let parent = (!joined).then(|| std::mem::take(&mut self.sim.cast.spell_log));
        PassSpellLog { joined, parent }
    }

    /// Ends a pass begun with [`Self::begin_pass_spell_log`]: a pass with its own log flushes it
    /// and restores the parent's; a joined pass leaves the blocks to the cast's flush.
    pub(crate) fn end_pass_spell_log(
        &mut self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        pass: PassSpellLog,
    ) {
        if let Some(parent) = pass.parent {
            self.finish_spell_log(caster, spell);
            self.sim.cast.spell_log = parent;
        }
        self.sim.cast.spell_log_held = pass.joined;
    }

    /// The cast's single end-of-life flush: sends the accumulated log unless the spell is marked
    /// `SPELL_ATTR_DO_NOT_LOG` or `SPELL_ATTR_DO_NOT_DISPLAY`, in which case the blocks are
    /// dropped unsent.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp [`Spell::_handle_finish_phase`] (:3496-3501) —
    /// `if (m_needSpellLog) m_spellLog.SendToSet();`, with `m_needSpellLog` set once at cast time
    /// from `(m_spellInfo->Attributes & (SPELL_ATTR_DO_NOT_LOG | SPELL_ATTR_DO_NOT_DISPLAY)) == 0`
    /// (:492).
    pub(crate) fn finish_spell_log(&mut self, caster: ObjectGuid, spell: &spells::SpellTemplate) {
        const NO_LOG: u32 = spells::SPELL_ATTR_DO_NOT_LOG | spells::SPELL_ATTR_DO_NOT_DISPLAY;
        if spell.attributes & NO_LOG != 0 {
            self.sim.cast.spell_log.clear();
            return;
        }
        self.send_spell_log(caster, spell.id);
    }
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;
    use tokio::time::Instant;
    use wire::opcodes::SMSG_SPELLLOGEXECUTE;
    use wire::server::spell_log::{SpellLogEffect, SpellLogTarget, spell_log_execute};

    use crate::spells::{self, SpellTemplate};
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// `SPELL_EFFECT_DISPEL_MECHANIC` — logs a bare target guid, unconditionally, with no world
    /// state to arrange. upstream: SharedDefines.h.
    const DISPEL_MECHANIC: i32 = 108;
    /// `SPELL_EFFECT_MODIFY_THREAT_PERCENT` — likewise. upstream: SharedDefines.h.
    const MODIFY_THREAT_PERCENT: i32 = 125;

    /// A spell whose effect slots are `effects`, with no implicit targets so every slot lands on
    /// the packet target.
    fn spell_with(id: u32, effects: [i32; 3]) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = effects;
        spell
    }

    /// The `SMSG_SPELLLOGEXECUTE` bodies sent to `who` since the last drain, oldest first.
    fn spell_logs(fixture: &mut TestMap, who: ObjectGuid) -> Vec<Vec<u8>> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body } if opcode == SMSG_SPELLLOGEXECUTE => Some(body),
                _ => None,
            })
            .collect()
    }

    /// One cast produces ONE packet holding every effect it logged, in effect-slot order — not one
    /// packet per effect. Upstream accumulates into a single `SpellLog` across the whole cast and
    /// flushes it once in `_handle_finish_phase`; a packet per effect is a different wire stream
    /// and the client renders it differently.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_finish_phase` (:3496-3501).
    #[tokio::test]
    async fn a_cast_sends_one_packet_holding_every_effect_it_logged() {
        // Arrange
        let spell = spell_with(4321, [DISPEL_MECHANIC, MODIFY_THREAT_PERCENT, 0]);
        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act
        fixture.map().apply_landings(
            caster,
            &spell,
            victim,
            0,
            None,
            &[(victim, 0)],
            Instant::now(),
        );

        // Assert
        let dispel = [SpellLogTarget::Guid(victim.raw())];
        let threat = [SpellLogTarget::Guid(victim.raw())];
        let expected = spell_log_execute(
            caster.raw(),
            4321,
            &[
                SpellLogEffect {
                    effect: 108,
                    targets: &dispel,
                },
                SpellLogEffect {
                    effect: 125,
                    targets: &threat,
                },
            ],
        )
        .expect("two logged effects make a body")
        .1;
        assert_eq!(
            spell_logs(&mut fixture, caster),
            vec![expected],
            "both effects ride one packet, as two blocks"
        );
    }

    /// One effect logged against several targets is ONE effect block whose target counter says how
    /// many — upstream's `SetCurrentEffect` folds a repeat of the open effect instead of writing a
    /// second header. An area taunt or a swept dispel is the shape that exercises this.
    ///
    /// The fold looks at the OPEN block only, so this also pins that the three guids arrive in the
    /// order the targets were struck.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `SpellLog::SetCurrentEffect` (:350-366).
    #[tokio::test]
    async fn one_effect_over_three_targets_is_one_block_counting_three() {
        // Arrange
        let spell = spell_with(4322, [DISPEL_MECHANIC, 0, 0]);
        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let first = fixture.spawn_creature(|_| {});
        let second = fixture.spawn_creature(|_| {});
        let third = fixture.spawn_creature(|_| {});

        // Act
        fixture.map().apply_landings(
            caster,
            &spell,
            first,
            0,
            None,
            &[(first, 0), (second, 0), (third, 0)],
            Instant::now(),
        );

        // Assert
        let struck = [
            SpellLogTarget::Guid(first.raw()),
            SpellLogTarget::Guid(second.raw()),
            SpellLogTarget::Guid(third.raw()),
        ];
        let expected = spell_log_execute(
            caster.raw(),
            4322,
            &[SpellLogEffect {
                effect: 108,
                targets: &struck,
            }],
        )
        .expect("one logged effect makes a body")
        .1;
        assert_eq!(
            spell_logs(&mut fixture, caster),
            vec![expected],
            "three targets fold into one block, not three blocks"
        );
    }

    /// `SendToSet` is `SendMessageToSet(m_spellLogData, true)`: the caster sees its own combat-log
    /// line. The port has two nearby helpers and only one of them includes the origin —
    /// `players_near_pos` does, `players_near` filters it out — so this pins the choice.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `SpellLog::SendToSet` (:378),
    /// classic/src/game/Entities/Player.cpp `Player::SendMessageToSet` (:6092-6101).
    #[tokio::test]
    async fn the_casting_player_receives_its_own_spell_log() {
        // Arrange
        let spell = spell_with(4323, [DISPEL_MECHANIC, 0, 0]);
        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let onlooker = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act
        fixture.map().apply_landings(
            caster,
            &spell,
            victim,
            0,
            None,
            &[(victim, 0)],
            Instant::now(),
        );

        // Assert
        assert_eq!(
            spell_logs(&mut fixture, caster).len(),
            1,
            "the caster is inside its own visibility set"
        );
        assert_eq!(
            spell_logs(&mut fixture, onlooker).len(),
            1,
            "and so is every bystander"
        );
    }

    /// `m_needSpellLog` is `(Attributes & (SPELL_ATTR_DO_NOT_LOG | SPELL_ATTR_DO_NOT_DISPLAY)) == 0`,
    /// tested at the finish flush: a spell carrying either bit accumulates as usual and then sends
    /// nothing at all. Both bits are checked because either alone suppresses the packet.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp (:492) + `Spell::_handle_finish_phase` (:3499).
    #[tokio::test]
    async fn a_spell_marked_do_not_log_or_do_not_display_sends_no_packet() {
        for attribute in [
            spells::SPELL_ATTR_DO_NOT_LOG,
            spells::SPELL_ATTR_DO_NOT_DISPLAY,
        ] {
            // Arrange
            let mut spell = spell_with(4324, [DISPEL_MECHANIC, 0, 0]);
            spell.attributes = attribute;
            let mut fixture = TestMap::new().with_spells([spell.clone()]);
            let caster = fixture.spawn_player(|_| {});
            let victim = fixture.spawn_creature(|_| {});

            // Act
            fixture.map().apply_landings(
                caster,
                &spell,
                victim,
                0,
                None,
                &[(victim, 0)],
                Instant::now(),
            );

            // Assert
            assert!(
                spell_logs(&mut fixture, caster).is_empty(),
                "attribute {attribute:#x} suppresses the whole packet"
            );
        }
    }

    /// A cast whose effects logged nothing sends no packet at all, rather than a header claiming
    /// zero blocks — `SendToSet` bails on an empty counter.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `SpellLog::SendToSet` (:370-371).
    #[tokio::test]
    async fn a_cast_that_logged_nothing_sends_no_packet() {
        // Arrange — SPELL_EFFECT_SCHOOL_DAMAGE (2) has no `AddLog` call anywhere upstream.
        let spell = spell_with(4325, [2, 0, 0]);
        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act
        fixture.map().apply_landings(
            caster,
            &spell,
            victim,
            0,
            None,
            &[(victim, 0)],
            Instant::now(),
        );

        // Assert
        assert!(spell_logs(&mut fixture, caster).is_empty());
    }

    /// A nested cast gets its own `Spell` upstream and therefore its own `SpellLog`: its entries
    /// must never appear in the packet of the cast that triggered it. The accumulator is stashed
    /// and restored around every `apply_landings`, which is what makes that true here.
    ///
    /// Both casts log the same effect id, so a leak would show up as one packet with a two-target
    /// block instead of two packets with one each.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp — `m_spellLog(this)` is per-`Spell` (:390).
    #[tokio::test]
    async fn a_triggered_cast_keeps_its_entries_out_of_the_parents_packet() {
        // Arrange — the parent logs, then triggers a spell that logs the same effect.
        /// `SPELL_EFFECT_TRIGGER_SPELL`. upstream: SharedDefines.h.
        const TRIGGER_SPELL: i32 = 64;
        let mut parent = spell_with(4326, [DISPEL_MECHANIC, TRIGGER_SPELL, 0]);
        parent.effect_trigger_spell = [0, 4327, 0];
        // The trigger slot names the victim, so it runs inside the victim's landing (a trigger
        // naming no mode would run targetless, outside `apply_landings`).
        parent.implicit_target_a = [0, 6, 0];
        let mut child = spell_with(4327, [DISPEL_MECHANIC, 0, 0]);
        // Like the live `DISPEL_MECHANIC` rows (Escape Artist), aimed at the caster.
        child.implicit_target_a = [1, 0, 0];
        let mut fixture = TestMap::new().with_spells([parent.clone(), child]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act
        fixture.map().apply_landings(
            caster,
            &parent,
            victim,
            0,
            None,
            &[(victim, 0)],
            Instant::now(),
        );

        // Assert — the parent's packet holds exactly its own one-target block. Had the child's
        // entry bled in, this same block would carry two targets and there would be one packet,
        // not two. (The triggered cast resolves onto the caster, not the parent's victim; which
        // unit it picks is the trigger-forwarding rule's business, not this log's.)
        let mine = [SpellLogTarget::Guid(victim.raw())];
        let from_parent = spell_log_execute(
            caster.raw(),
            4326,
            &[SpellLogEffect {
                effect: 108,
                targets: &mine,
            }],
        )
        .expect("the parent cast logged an effect")
        .1;
        let logs = spell_logs(&mut fixture, caster);
        assert_eq!(
            logs.len(),
            2,
            "two casts, two packets — the child flushes first, inside the parent's effect"
        );
        assert_eq!(
            logs.get(1),
            Some(&from_parent),
            "the parent's packet names spell 4326 and holds only the target IT struck"
        );
        assert_ne!(
            logs.first(),
            Some(&from_parent),
            "the child's packet is its own, naming spell 4327"
        );
    }

    /// `SPELL_EFFECT_POWER_BURN` must NOT emit a `SPELL_EFFECT_POWER_DRAIN` block. Upstream
    /// removed that entry from `EffectPowerBurn` (`cec5d348b`, "Remove drain spell log from power
    /// burn based on evidence"); drain logs, burn is silent. Both are cast here off one fixture so
    /// the difference cannot be an accident of setup.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerDrain` (:1788) vs
    /// `Spell::EffectPowerBurn` (:1801-1826, no `AddLog`).
    #[tokio::test]
    async fn power_drain_logs_its_block_and_power_burn_logs_nothing() {
        /// upstream: SharedDefines.h `SPELL_EFFECT_POWER_DRAIN` / `SPELL_EFFECT_POWER_BURN`.
        const POWER_DRAIN: i32 = 8;
        const POWER_BURN: i32 = 62;
        /// `CLASS_MAGE`. The fixture player is a warrior, whose pool is rage — both handlers refuse
        /// a pool that is not the target's own. upstream: SharedDefines.h `Classes`.
        const MAGE: u8 = 8;

        let arrange = |effect: i32, id: u32| {
            let mut spell = spell_with(id, [effect, 0, 0]);
            spell.misc_value = [0, 0, 0]; // POWER_MANA
            spell.base_points = [50, 0, 0];
            spell
        };

        // Act / Assert — the drain logs the drained unit, the amount, the pool and the multiplier.
        let drain = arrange(POWER_DRAIN, 4328);
        let mut fixture = TestMap::new().with_spells([drain.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_player(|player| {
            player.class = MAGE; // a mana pool, so POWER_MANA (0) matches the drained type
            player.power = 500;
            player.max_power = 500;
        });
        fixture.map().apply_landings(
            caster,
            &drain,
            victim,
            0,
            None,
            &[(victim, 0)],
            Instant::now(),
        );
        let drained = [SpellLogTarget::PowerDrain {
            target: victim.raw(),
            amount: 50,
            power: 0,
            multiplier: 1.0,
        }];
        let expected = spell_log_execute(
            caster.raw(),
            4328,
            &[SpellLogEffect {
                effect: 8,
                targets: &drained,
            }],
        )
        .expect("the drain logged an effect")
        .1;
        assert_eq!(spell_logs(&mut fixture, caster), vec![expected]);

        // Act / Assert — the burn takes the same power and says nothing.
        let burn = arrange(POWER_BURN, 4329);
        let mut fixture = TestMap::new().with_spells([burn.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_player(|player| {
            player.class = MAGE; // a mana pool, so POWER_MANA (0) matches the drained type
            player.power = 500;
            player.max_power = 500;
        });
        fixture.map().apply_landings(
            caster,
            &burn,
            victim,
            0,
            None,
            &[(victim, 0)],
            Instant::now(),
        );
        assert!(
            spell_logs(&mut fixture, caster).is_empty(),
            "power burn is silent on SMSG_SPELLLOGEXECUTE"
        );
    }

    /// The targetless pass and the unit landings are ONE `Spell`, so they share ONE `SpellLog`:
    /// a cast whose targetless slot logs and whose unit slot logs too sends a single
    /// `SMSG_SPELLLOGEXECUTE`, the targetless block first (`DoAllTargetlessEffects` runs ahead of
    /// every `DoAllEffectOnTarget`), flushed once at `_handle_finish_phase`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::_handle_immediate_phase` (:3459-3463,
    /// the targetless passes) → `Spell::handle_immediate` (the unit walk) →
    /// `Spell::_handle_finish_phase` (:3496-3501)
    #[tokio::test]
    async fn the_targetless_pass_and_the_unit_landings_share_one_packet() {
        // Arrange — slot 0 plants a totem at the destination (a targetless slot that logs a
        // `SPELL_EFFECT_SUMMON` block), slot 1 aims at the enemy.
        /// `TARGET_UNIT_ENEMY`. upstream: SpellTargetDefines.h.
        const TARGET_UNIT_ENEMY: u32 = 6;
        /// `SPELL_EFFECT_SUMMON_TOTEM_SLOT1`. upstream: SharedDefines.h.
        const SUMMON_TOTEM_SLOT1: i32 = 87;
        /// Searing Totem I's creature.
        const SEARING_TOTEM: i32 = 2523;
        let mut spell = spell_with(4330, [SUMMON_TOTEM_SLOT1, MODIFY_THREAT_PERCENT, 0]);
        spell.implicit_target_a = [0, TARGET_UNIT_ENEMY, 0];
        spell.misc_value = [SEARING_TOTEM, 0, 0];
        let mut fixture = TestMap::new().with_spells([spell.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let _ = spell_logs(&mut fixture, caster);

        // Act
        crate::world::cast_state::execute_cast(
            fixture.map(),
            caster,
            4330,
            victim,
            0,
            None,
            None,
            true,
        );

        // Assert
        let logs = spell_logs(&mut fixture, caster);
        assert_eq!(logs.len(), 1, "one cast, one packet: {logs:?}");
        let totem = *fixture
            .map()
            .sim
            .totem_owner
            .keys()
            .next()
            .expect("the targetless slot planted the totem");
        let targetless = [SpellLogTarget::PackedGuid(totem.raw())];
        let threat = [SpellLogTarget::Guid(victim.raw())];
        let expected = spell_log_execute(
            caster.raw(),
            4330,
            &[
                SpellLogEffect {
                    effect: 28,
                    targets: &targetless,
                },
                SpellLogEffect {
                    effect: 125,
                    targets: &threat,
                },
            ],
        )
        .expect("two logged effects make a body")
        .1;
        assert_eq!(logs, vec![expected], "the targetless block rides first");
    }
}
