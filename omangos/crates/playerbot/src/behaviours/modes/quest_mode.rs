//! Quest mode — a human ordered the bot to quest (the `quest` mode command): accept quests from
//! nearby givers, work objectives (kill quest mobs / use quest objects), and hand in finished ones.
//! Self-gates to Failure when there's no quest work in reach.
//!
//! This is the only place a bot works its quest log: an ungrouped bot never quests on its own (D25,
//! `docs/design/bot-autonomy-deletion-list.md` §1).

use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::engine::bt::Setting;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `quest_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "quest_mode",
        placements: &[(Tree::Modes, 400)],
        build: |_| Node::new(quest_subtree()).when(Bt::ModeIs(BehaviorMode::Quest)),
    }
}

/// Quest behaviour — accept, work on, and turn in quests.
#[must_use]
fn quest_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::InCombat.not(),
        Sel!(
            // Active escort — keep pace with the escort NPC (this is
            // time-sensitive, so it comes first; combat handles ambushes).
            Bt::EscortQuestNpc,
            // Turn in completed quests.
            Bt::throttle(5_000, Bt::TurnInQuest),
            // Drop grey (no-XP) quests so the bot stops carrying / working
            // trivial low-level quests after it out-levels a zone.
            Bt::throttle(15_000, Bt::AbandonGreyQuests),
            // Accept new quests from nearby quest givers.
            Seq!(
                Bt::SettingEnabled(Setting::AutoAcceptQuest),
                Bt::throttle(10_000, Bt::AcceptQuests),
            ),
            // Work on quest objectives — use any nearby "use object" target,
            // talk to a "speak to" objective NPC, then kill quest mobs.
            // (UseQuestObject/TalkToQuestNpc are throttled; they scan the log.)
            Bt::throttle(3_000, Bt::UseQuestObject),
            Bt::throttle(3_000, Bt::TalkToQuestNpc),
            // Loot gameobject containers (boxes/chests) for "collect item from
            // container" objectives, e.g. Scavenging Deathknell's Equipment
            // Boxes. Self-fails when none are nearby.
            Bt::LootQuestContainer,
            // Buy still-needed quest items a nearby vendor sells (Coarse Thread,
            // etc.). Self-fails when no vendor in range stocks a needed item.
            Bt::throttle(3_000, Bt::BuyQuestItems),
            // Loot our kills BEFORE engaging the next mob, so the bot clears
            // every corpse it has rights to (a caster's ranged kills land well
            // away from it). LootNearest self-fails when nothing is lootable,
            // so it's transparent once corpses are cleared.
            Bt::LootNearest,
            Bt::AttackQuestMob,
        ),
    )
}
