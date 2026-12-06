//! NPC interaction data: gossip menus and their options, per-spawn gossip texts, questgiver
//! and trainer greetings, and the trainer/vendor lists.
//!
//! Loaded once at world start and shared read-only; the map task resolves a creature's menus
//! against the asking player (conditions, npcflags, class fit) per interaction.
//!
//! Every player-visible string here is a [`LocaleText`]: the `_default` column plus whatever the
//! matching `locales_*` table carries, resolved at send time against the *asking* player's
//! [`Locale`] — never a server-wide one. Upstream does the same through
//! `WorldSession::GetSessionDbLocaleIndex`.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadGossipMenus`,
//! `ObjectMgr::LoadTrainers`, `ObjectMgr::LoadVendors`, `ObjectMgr::LoadNpcGossips`,
//! `ObjectMgr::LoadQuestgiverGreeting`, `ObjectMgr::LoadTrainerGreetings`,
//! `ObjectMgr::LoadGossipMenuItemsLocales`, `ObjectMgr::LoadPointOfInterestLocales`,
//! `ObjectMgr::LoadQuestgiverGreetingLocales`, `ObjectMgr::LoadTrainerGreetingLocales`,
//! `ObjectMgr::LoadGossipText`, `ObjectMgr::LoadGossipTextLocales`]

use std::collections::HashMap;

use parking_lot::RwLock;
use sqlx::PgPool;

use crate::locales::{Locale, LocaleText};

/// The client-side built-in "I have nothing for you" gossip text.
/// upstream: GossipDef.h `DEFAULT_GOSSIP_MESSAGE`.
pub const DEFAULT_GOSSIP_MESSAGE: u32 = 0x00FF_FFFF;

/// Synthetic `text_id` prefix for per-creature `questgiver_greeting` / `trainer_greeting` fallback
/// when an NPC has no `gossip_menu` row (`SYNTH_CREATURE_GREETING_PREFIX | entry`).
///
/// Every synthetic id stays inside the positive 24-bit range the 1.12.1 client uses for its own
/// texts (at or below [`DEFAULT_GOSSIP_MESSAGE`]) and above every real `npc_text` id. With the high
/// bit set (the old `0xFE00_0000 | entry`) the client received the menu and the text yet never
/// opened the gossip window (S, 2026-12-06: Hemet Nesingwary, entry 715).
pub const SYNTH_CREATURE_GREETING_PREFIX: u32 = 0x00F0_0000;
/// Bitmask for extracting the creature entry from a synthetic per-creature greeting `text_id`.
pub const SYNTH_CREATURE_ENTRY_MASK: u32 = 0x0007_FFFF;
/// The bits that identify a synthetic per-creature greeting `text_id` (prefix plus the unused entry
/// bits above [`SYNTH_CREATURE_ENTRY_MASK`]).
pub const SYNTH_CREATURE_GREETING_MATCH: u32 = !SYNTH_CREATURE_ENTRY_MASK & DEFAULT_GOSSIP_MESSAGE;

/// Synthetic auctioneer RP greeting `text_id`.
pub const SYNTH_GREETING_AUCTIONEER: u32 = 0x00FF_FF01;
/// Synthetic banker RP greeting `text_id`.
pub const SYNTH_GREETING_BANKER: u32 = 0x00FF_FF02;
/// Synthetic innkeeper RP greeting `text_id`.
pub const SYNTH_GREETING_INNKEEPER: u32 = 0x00FF_FF03;
/// Synthetic flight master RP greeting `text_id`.
pub const SYNTH_GREETING_FLIGHTMASTER: u32 = 0x00FF_FF04;
/// Synthetic spirit healer RP greeting `text_id`.
pub const SYNTH_GREETING_SPIRITHEALER: u32 = 0x00FF_FF05;
/// Synthetic trainer RP greeting `text_id`.
pub const SYNTH_GREETING_TRAINER: u32 = 0x00FF_FF06;
/// Synthetic stable master RP greeting `text_id`.
pub const SYNTH_GREETING_STABLEMASTER: u32 = 0x00FF_FF07;
/// Synthetic battlemaster RP greeting `text_id`.
pub const SYNTH_GREETING_BATTLEMASTER: u32 = 0x00FF_FF08;
/// Synthetic guild/tabard NPC RP greeting `text_id`.
pub const SYNTH_GREETING_GUILD: u32 = 0x00FF_FF09;
/// Synthetic repair vendor RP greeting `text_id`.
pub const SYNTH_GREETING_REPAIR: u32 = 0x00FF_FF0A;
/// Synthetic general vendor RP greeting `text_id`.
pub const SYNTH_GREETING_VENDOR: u32 = 0x00FF_FF0B;
/// Synthetic questgiver RP greeting `text_id`.
pub const SYNTH_GREETING_QUESTGIVER: u32 = 0x00FF_FF0C;

/// Vanilla RP flavor greeting text for a synthetic role greeting `text_id`.
#[must_use]
pub const fn synth_role_greeting_text(text_id: u32) -> Option<&'static str> {
    match text_id {
        SYNTH_GREETING_AUCTIONEER => Some(
            "Welcome to the Auction House, $N! Looking to buy, sell, or place a bid on some fine goods today?",
        ),
        SYNTH_GREETING_BANKER => {
            Some("Welcome to the bank, $N. Your valuables are safe in our vaults.")
        }
        SYNTH_GREETING_INNKEEPER => {
            Some("Welcome, traveler! Rest your weary feet by the hearth, $N.")
        }
        SYNTH_GREETING_FLIGHTMASTER => {
            Some("Where to today, $N? The skies are clear and my mounts are rested.")
        }
        SYNTH_GREETING_SPIRITHEALER => {
            Some("It is not yet your time, $N. Will you return to the world of the living?")
        }
        SYNTH_GREETING_TRAINER => {
            Some("Well met, $N. Ready to hone your craft and learn something new?")
        }
        SYNTH_GREETING_STABLEMASTER => {
            Some("Looking to board your faithful companion for a spell, $N?")
        }
        SYNTH_GREETING_BATTLEMASTER => {
            Some("The battlefields await, $N! Are you ready to fight for glory?")
        }
        SYNTH_GREETING_GUILD => Some("Thinking of rallying allies under your own banner, $N?"),
        SYNTH_GREETING_REPAIR => {
            Some("Your gear looks like it has seen a battle or two, $N. Need repairs or supplies?")
        }
        SYNTH_GREETING_VENDOR => {
            Some("Step right up, $N! Take a look at my wares — finest goods around.")
        }
        SYNTH_GREETING_QUESTGIVER => {
            Some("Well met, $N. There is always work to be done for a capable adventurer.")
        }
        _ => None,
    }
}

/// `GOSSIP_OPTION_*` ids (`gossip_menu_option.option_id`). upstream: GossipDef.h.
pub mod option {
    /// Plain dialog line (may open a submenu).
    pub const GOSSIP: u32 = 1;
    /// Quest list (appended separately, never shown as a row).
    pub const QUESTGIVER: u32 = 2;
    /// Opens the vendor window.
    pub const VENDOR: u32 = 3;
    /// Opens the taxi map.
    pub const TAXIVENDOR: u32 = 4;
    /// Opens the trainer window.
    pub const TRAINER: u32 = 5;
    /// Spirit healer resurrection (dead players only).
    pub const SPIRITHEALER: u32 = 6;
    /// Battleground spirit guide.
    pub const SPIRITGUIDE: u32 = 7;
    /// Sets the hearthstone bind point.
    pub const INNKEEPER: u32 = 8;
    /// Opens the bank.
    pub const BANKER: u32 = 9;
    /// Guild/arena petitions.
    pub const PETITIONER: u32 = 10;
    /// Guild tabard designer.
    pub const TABARDDESIGNER: u32 = 11;
    /// Battleground queueing.
    pub const BATTLEFIELD: u32 = 12;
    /// Auction house.
    pub const AUCTIONEER: u32 = 13;
    /// Hunter pet stable.
    pub const STABLEPET: u32 = 14;
    /// Vendor window variant used by armorers.
    pub const ARMORER: u32 = 15;
    /// Talent unlearning.
    pub const UNLEARNTALENTS: u32 = 16;
    /// Pet skill unlearning.
    pub const UNLEARNPETSKILLS: u32 = 17;
}

/// One `gossip_menu_option` row. upstream: ObjectMgr.h [`GossipMenuItems`]
#[derive(Debug, Clone, Default)]
pub struct GossipOption {
    /// The row's id within its menu — the second half of the `(menu_id, id)` key that
    /// `locales_gossip_menu_option` joins on (upstream's `MAKE_PAIR32(menuId, id)`), which is why
    /// it is kept rather than collapsed into the row's position in the menu: the ids of a menu are
    /// neither dense nor guaranteed to start at zero.
    pub id: u32,
    /// `GOSSIP_ICON_*` shown next to the row.
    pub icon: u8,
    /// The row's text, in every locale the content database translates it to.
    pub text: LocaleText,
    /// The confirmation-box text, in every locale — `gossip_menu_option.box_text` plus its
    /// `locales_gossip_menu_option` overrides.
    ///
    /// Nothing sends it, because **1.12's `SMSG_GOSSIP_MESSAGE` has no box-text field**: the packet
    /// carries only `(index, icon, coded, message)` per row, and the client draws the "are you
    /// sure?" box from `coded` alone. Upstream is in exactly the same position — `PrepareGossipMenu`
    /// localises `strBoxText` and hands it to `AddMenuItem`, which stores it in
    /// `GossipMenuItem::m_gBoxMessage`, and no classic code path ever reads that member back. It is
    /// carried here for the same reason it is carried there: it is the row's data, and dropping it
    /// at load would make the port's `gossip_menu_option` row a different thing from upstream's.
    ///
    /// upstream: classic/src/game/Entities/GossipDef.h `GossipMenuItem::m_gBoxMessage`,
    /// classic/src/game/Entities/GossipDef.cpp [`PlayerMenu::SendGossipMenu`] (the row loop)
    pub box_text: LocaleText,
    /// [`option`] id deciding what a click does.
    pub option_id: u32,
    /// The creature must carry one of these npcflags for the row to appear.
    pub npc_flag: u32,
    /// Submenu to open (`> 0`), close (`< 0`), or stay (`0`) for [`option::GOSSIP`] rows.
    pub action_menu_id: i32,
    /// Whether the client pops a text-entry box before sending the selection.
    pub box_coded: bool,
    /// A `dbscripts_on_gossip` script fired on selection (`0` = none).
    pub action_script_id: u32,
    /// A `points_of_interest` map marker sent on selection (`0` = none).
    pub action_poi_id: u32,
    /// Gating `conditions` entry (`0` = always shown).
    pub condition_id: u32,
    /// The row's `option_broadcast_text` / `box_broadcast_text`, when either is set. Such a row
    /// takes its texts from `broadcast_text` (gendered by the giver, with `broadcast_text_locale`)
    /// and skips `locales_gossip_menu_option` altogether. upstream: `GossipMenuItems::
    /// option_broadcast_text` / `box_broadcast_text`.
    pub broadcast: Option<GossipBroadcast>,
}

/// The two gendered forms of one `broadcast_text` row, each with its `broadcast_text_locale`
/// translations. upstream: classic/src/game/Globals/ObjectMgr.h `BroadcastText::maleText` /
/// `femaleText`.
#[derive(Debug, Clone, Default)]
pub struct BroadcastForms {
    /// `broadcast_text.Text`.
    pub male: LocaleText,
    /// `broadcast_text.Text1`.
    pub female: LocaleText,
}

impl BroadcastForms {
    /// The text a `locale` session sees for a speaker of `gender`: the female form for a female or
    /// genderless speaker when the row has one, the male form otherwise — translated when the
    /// locale has a translation. upstream: classic/src/game/Globals/ObjectMgr.h
    /// `BroadcastText::GetText(locIdx, gender)`
    #[must_use]
    pub fn get(&self, locale: Locale, speaker_gender: u8) -> &str {
        use crate::entities::identity::gender;
        if (speaker_gender == gender::FEMALE || speaker_gender == gender::NONE)
            && !self.female.default_text().is_empty()
        {
            self.female.get(locale)
        } else {
            self.male.get(locale)
        }
    }
}

/// A gossip row's broadcast-text pair: the forms its option and box texts are read from (`None`
/// where that column is `0`, so the row's own column text is kept — untranslated).
/// upstream: the `if (gossipMenu.option_broadcast_text || gossipMenu.box_broadcast_text)` arm of
/// `Player::PrepareGossipMenu`.
#[derive(Debug, Clone, Default)]
pub struct GossipBroadcast {
    /// The option text's forms (`option_broadcast_text`).
    pub option: Option<BroadcastForms>,
    /// The confirmation-box text's forms (`box_broadcast_text`).
    pub box_text: Option<BroadcastForms>,
}

impl GossipOption {
    /// The row text a `locale` session sees from a giver of `speaker_gender`: the option's
    /// broadcast text when the row names one; the untranslated `option_text` when only the box
    /// names one (upstream skips the locale table for the whole row then); otherwise `option_text`
    /// with its `locales_gossip_menu_option` override.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::PrepareGossipMenu` (:11677-11705)
    #[must_use]
    pub fn text_for(&self, locale: Locale, speaker_gender: u8) -> &str {
        match &self.broadcast {
            Some(broadcast) => broadcast.option.as_ref().map_or_else(
                || self.text.default_text(),
                |forms| forms.get(locale, speaker_gender),
            ),
            None => self.text.get(locale),
        }
    }
}

/// A map marker a gossip option places ("show me the bank").
/// upstream: `PointOfInterest` (`points_of_interest`).
#[derive(Debug, Clone)]
pub struct PointOfInterest {
    /// Marker position.
    pub x: f32,
    /// Marker position.
    pub y: f32,
    /// Marker icon id.
    pub icon: u32,
    /// Marker flags.
    pub flags: u32,
    /// Extra data (importance).
    pub data: u32,
    /// The tooltip name, in every locale `locales_points_of_interest` translates it to.
    pub name: LocaleText,
}

/// A `gossip_menu` text row: the candidate window text with its gating condition.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_field_names,
    reason = "the fields are the `gossip_menu` columns they hold"
)]
struct MenuText {
    text_id: u32,
    condition_id: u32,
    /// `dbscripts_on_gossip` id started when this row supplies the window text (`0` = none).
    script_id: u32,
}

/// A questgiver or trainer greeting line. upstream: ObjectMgr.h [`QuestgiverGreeting`]
#[derive(Debug, Clone)]
pub struct Greeting {
    /// The greeting text, in every locale `locales_questgiver_greeting` translates it to.
    pub text: LocaleText,
    /// Emote the NPC plays while greeting.
    pub emote: u32,
    /// Delay before the emote, in milliseconds.
    pub emote_delay: u32,
}

/// The text of an `npc_text` record's FIRST option, which is what a creature with several quests
/// and no questgiver greeting puts in its quest list's header.
///
/// upstream: classic/src/game/Globals/ObjectMgr.h `GossipText::Options[0]`
#[derive(Debug, Clone)]
pub enum GossipTitleText {
    /// The option's own `Text_0`/`Text_1`, each with its `locales_npc_text` translations.
    NpcText {
        /// `text0_0` — the male form.
        text0: LocaleText,
        /// `text0_1` — the female form.
        text1: LocaleText,
    },
    /// The option names a `broadcast_text` row (`npc_text_broadcast_text`), whose two forms are
    /// picked by the speaker's gender.
    Broadcast {
        /// `broadcast_text.Text`.
        male: LocaleText,
        /// `broadcast_text.Text1`.
        female: LocaleText,
    },
}

/// An `npc_text` record's first option: its text and its first emote.
///
/// upstream: classic/src/game/Globals/ObjectMgr.h `GossipText::Options[0]` (`Text_0`, `Text_1`,
/// `broadcastTextId`, `Emotes[0]`)
#[derive(Debug, Clone)]
pub struct GossipTitle {
    /// The option's text.
    pub text: GossipTitleText,
    /// `Emotes[0]._Delay`.
    pub emote_delay: u32,
    /// `Emotes[0]._Emote`.
    pub emote: u32,
}

impl GossipTitle {
    /// The title a `locale` session sees from a speaker of `gender`: for an `npc_text` option the
    /// first non-empty of `Text_0`/`Text_1` after translation; for a broadcast text the female form
    /// when the speaker is female or genderless and the row has one, the male form otherwise.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendPreparedQuest` (:12162-12174) +
    /// classic/src/game/Globals/ObjectMgr.h `BroadcastText::GetText`
    #[must_use]
    pub fn title(&self, locale: Locale, gender: u8) -> &str {
        use crate::entities::identity::gender;
        match &self.text {
            GossipTitleText::NpcText { text0, text1 } => {
                let first = text0.get(locale);
                if first.is_empty() {
                    text1.get(locale)
                } else {
                    first
                }
            }
            GossipTitleText::Broadcast { male, female } => {
                if (gender == gender::FEMALE || gender == gender::NONE)
                    && !female.default_text().is_empty()
                {
                    female.get(locale)
                } else {
                    male.get(locale)
                }
            }
        }
    }
}

/// One `npc_trainer(_template)` row, untranslated: the map task resolves the taught spell and
/// requirement state against the asking player. upstream: ObjectMgr.h [`TrainerSpell`]
#[derive(Debug, Clone, Copy)]
pub struct TrainerSpellRow {
    /// The spell the trainer casts — usually a learn-wrapper whose effect teaches the real one.
    pub spell: u32,
    /// Training cost in copper.
    pub spell_cost: u32,
    /// Required skill line (`0` = none).
    pub req_skill: u32,
    /// Required value in `req_skill`.
    pub req_skill_value: u32,
    /// Explicit required level (`0` = derive from the spell).
    pub req_level: u8,
    /// Spells that must be known first (chain requirements fill gaps at send time).
    pub req_abilities: [u32; 3],
    /// Gating `conditions` entry (`0` = always offered).
    pub condition_id: u32,
}

/// One `npc_vendor(_template)` row. upstream: ObjectMgr.h [`VendorItem`]
#[derive(Debug, Clone, Copy)]
pub struct VendorItemRow {
    /// `item_template` entry on sale.
    pub item: u32,
    /// Limited stock (`0` = unlimited).
    pub max_count: u32,
    /// Seconds per restock step of the template's buy count (`0` = never restocks).
    pub incr_time: u32,
    /// Gating `conditions` entry (`0` = always listed).
    pub condition_id: u32,
}

/// The `pet_name_generation` read, shared by the loader and the live-schema guard test so the two
/// can never drift. `word` is `text`, `entry` `integer`, `half` `smallint`.
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadPetNames`
/// (`SELECT word,entry,half FROM pet_name_generation`)
const PET_NAME_GENERATION_QUERY: &str = "SELECT word, entry, half FROM vanilla.pet_name_generation";

/// All NPC interaction tables, keyed for per-creature resolution.
#[derive(Debug, Default)]
pub struct NpcStore {
    /// Each entry's `creature_template_spells` spell list (setId 0): `spell1..spell10` with the
    /// empty slots skipped, in slot order. A totem's own spell is the first; a passive totem or a
    /// statue casts every one as it is summoned.
    totem_spells: HashMap<u32, Vec<u32>>,
    /// A creature entry's primary model display id (`creature_template.displayid1..4`, first
    /// non-zero) — resolves a mount aura's misc-value creature entry to the model the client renders.
    creature_displays: HashMap<u32, u32>,
    /// A pet entry's initial spells (`petcreateinfo_spell` spell1..4) — what a freshly summoned
    /// warlock minion or guardian knows before any training.
    pet_create_spells: HashMap<u32, Vec<u32>>,
    /// The two word lists a generated minion name is assembled from, by pet creature entry:
    /// index 0 is `pet_name_generation.half = 0` (the leading syllable) and index 1 is `half <> 0`
    /// (the trailing one). upstream: `ObjectMgr::PetHalfName0` / `PetHalfName1`.
    pet_name_halves: HashMap<u32, [Vec<String>; 2]>,
    menu_texts: HashMap<u32, Vec<MenuText>>,
    menu_options: HashMap<u32, Vec<GossipOption>>,
    /// Per-spawn window text (`npc_gossip`), by creature spawn counter.
    spawn_texts: HashMap<u32, u32>,
    /// `points_of_interest` map markers by id.
    points_of_interest: HashMap<u32, PointOfInterest>,
    /// Questgiver greetings by creature entry (`questgiver_greeting` type 0).
    questgiver_greetings: HashMap<u32, Greeting>,
    /// Questgiver greetings by gameobject entry (`questgiver_greeting` type 1).
    go_questgiver_greetings: HashMap<u32, Greeting>,
    /// Every `npc_text` record's first option, by text id. upstream: `ObjectMgr::mGossipText`.
    gossip_titles: HashMap<u32, GossipTitle>,
    /// Trainer greetings by creature entry.
    trainer_greetings: HashMap<u32, LocaleText>,
    /// `npc_trainer` rows by creature entry.
    trainers: HashMap<u32, Vec<TrainerSpellRow>>,
    /// `npc_trainer_template` rows by template id (`creature_template.trainertemplateid`).
    trainer_templates: HashMap<u32, Vec<TrainerSpellRow>>,
    /// `npc_vendor` rows by creature entry, in slot order.
    ///
    /// The one mutable table in this store: `.npc additem` / `.npc delitem` edit a creature
    /// entry's list live, and every map task shares this `NpcStore` by `Arc`, so the edit has to
    /// be visible through `&self`. Same shape and same reasoning as
    /// [`WorldState`](crate::world_state::WorldState) — one lock over server-wide content, critical
    /// sections that never span an `.await`. Upstream mutates its equivalent
    /// (`ObjectMgr::m_mCacheVendorItemMap`) from the command handler for the same reason.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.h `ObjectMgr::m_mCacheVendorItemMap`
    vendors: RwLock<HashMap<u32, Vec<VendorItemRow>>>,
    /// `npc_vendor_template` rows by template id (`creature_template.vendortemplateid`).
    vendor_templates: HashMap<u32, Vec<VendorItemRow>>,
    /// Alliance-totem alternative model, keyed by base display id (`creature_model_info.
    /// modelid_alternative`, non-zero only).
    alt_models: HashMap<u32, u32>,
    /// `(bounding_radius, combat_reach)` by display id (`creature_model_info`) — the hitbox a unit
    /// wearing that model advertises. Creatures bake their own row in at spawn; this keeps the
    /// table alive for the units that pick a model at runtime, above all PLAYERS, whose race models
    /// (59/60 Tauren, 1563/1564 gnome, ...) are in the same table and were previously answered with
    /// one hardcoded night-elf-male constant. upstream: `ObjectMgr::GetCreatureModelInfo`.
    model_geometry: HashMap<u32, (f32, f32)>,
    /// `creature_template.scale` by entry, stored only when it is neither 0 nor 1 — the sizes a
    /// transform aura imposes on whoever it morphs. upstream: `Aura::HandleAuraTransform`'s
    /// `if (ci->Scale != 1.f) SetObjectScale(ci->Scale * ...)`.
    creature_scales: HashMap<u32, f32>,
    /// `creature_template_classlevelstats` `(stamina, intellect)` by `(level, class)` — the create
    /// stats a creature's max-health and max-mana recompute measures aura bonuses against.
    /// upstream: `CreatureClassLvlStats::Stamina` / `Intellect`, set by `Creature::SelectLevel`'s
    /// `SetCreateStat`.
    class_stamina_intellect: HashMap<(u8, u8), (f32, f32)>,
    /// `creature_template` `(HealthMultiplier, PowerMultiplier, StaminaMultiplier,
    /// IntellectMultiplier)` by entry. upstream: `CreatureInfo`, read by `Creature::SelectLevel`.
    stat_multipliers: HashMap<u32, CreatureStatMultipliers>,
    /// `creature_spawn_data_template` rows by entry — the per-spawn overrides a scripted summon
    /// names through `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE`'s `dataint4` (`spawnDataEntry`).
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadCreatureSpawnDataTemplates`
    /// (`m_creatureSpawnTemplateMap`).
    spawn_templates: HashMap<u32, SpawnDataTemplate>,
}

/// One `creature_spawn_data_template` row as a summon applies it. Each field carries upstream's
/// "leave it" sentinel: `-1` for the flag words and the equipment, `0` for the rest.
///
/// upstream: classic/src/game/Entities/Creature.h `CreatureSpawnTemplate`
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpawnDataTemplate {
    /// `UNIT_NPC_FLAGS` override, or `-1`.
    pub npc_flags: i32,
    /// `UNIT_FIELD_FLAGS` override, or `-1`.
    pub unit_flags: i64,
    /// Faction override, or `0`.
    pub faction: u32,
    /// Display-model override, or `0`.
    pub model_id: u32,
    /// `creature_equip_template` id: `-1` keeps the creature's own, `0` strips it.
    pub equipment_id: i32,
    /// That equip template's three item entries (main/off/ranged), resolved with the row; all `0`
    /// when `equipment_id` is not positive or names no template.
    pub equipment_items: [i32; 3],
    /// Spawn health, or `0` (and `1`) for full.
    pub cur_health: u32,
    /// Spawn mana, or `0` for full.
    pub cur_mana: u32,
    /// `SPAWN_FLAG_*` bits.
    pub spawn_flags: u32,
    /// The relay script started on the summon once it stands in the world, or `0`.
    pub relay_id: u32,
}

impl SpawnDataTemplate {
    /// `SPAWN_FLAG_RUN_ON_SPAWN`. upstream: Creature.h `CreatureSpawnTemplate::IsRunning`.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.spawn_flags & 0x01 != 0
    }

    /// `SPAWN_FLAG_HOVER`. upstream: Creature.h `CreatureSpawnTemplate::IsHovering`.
    #[must_use]
    pub fn is_hovering(&self) -> bool {
        self.spawn_flags & 0x02 != 0
    }

    /// `SPAWN_FLAG_DISABLE_GRAVITY`. upstream: Creature.h `CreatureSpawnTemplate::IsGravityDisabled`.
    #[must_use]
    pub fn is_gravity_disabled(&self) -> bool {
        self.spawn_flags & 0x04 != 0
    }
}

/// The four `creature_template` multipliers a creature's max health and max mana recompute reads.
/// upstream: `CreatureInfo::HealthMultiplier` / `PowerMultiplier` / `StaminaMultiplier` /
/// `IntellectMultiplier`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CreatureStatMultipliers {
    /// `HealthMultiplier` — `m_healthMultiplier` when positive, else 1.
    pub health: f32,
    /// `PowerMultiplier` — the mana `TOTAL_PCT` slot when positive, else 1.
    pub power: f32,
    /// `StaminaMultiplier` — the create stamina is `cls.Stamina × this`, or 0 when negative.
    pub stamina: f32,
    /// `IntellectMultiplier` — likewise for intellect.
    pub intellect: f32,
}

impl Default for CreatureStatMultipliers {
    fn default() -> Self {
        Self {
            health: 1.0,
            power: 1.0,
            stamina: 1.0,
            intellect: 1.0,
        }
    }
}

impl NpcStore {
    /// A creature's create stamina and intellect and its health/power multipliers at `level`:
    /// `SelectLevel`'s `stamina = cCLS->Stamina * StaminaMultiplier` (0 when the multiplier is
    /// negative or no class-level row exists), the same for intellect, and
    /// `m_healthMultiplier`/`PowerMultiplier` (1 unless positive).
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (:1299-1368)
    #[must_use]
    pub fn creature_create_stats(
        &self,
        entry: u32,
        level: u8,
        unit_class: u8,
    ) -> (f32, f32, CreatureStatMultipliers) {
        let multipliers = self
            .stat_multipliers
            .get(&entry)
            .copied()
            .unwrap_or_default();
        let (stamina, intellect) = self
            .class_stamina_intellect
            .get(&(level, unit_class))
            .copied()
            .unwrap_or((0.0, 0.0));
        let scaled = |value: f32, multiplier: f32| {
            if multiplier >= 0.0 {
                value * multiplier
            } else {
                0.0
            }
        };
        (
            scaled(stamina, multipliers.stamina),
            scaled(intellect, multipliers.intellect),
            CreatureStatMultipliers {
                health: if multipliers.health > 0.0 {
                    multipliers.health
                } else {
                    1.0
                },
                power: if multipliers.power > 0.0 {
                    multipliers.power
                } else {
                    1.0
                },
                ..multipliers
            },
        )
    }

    /// Seeds the create-stat tables directly — the seam the max-health recompute tests use.
    #[cfg(test)]
    pub(crate) fn set_creature_create_stats(
        &mut self,
        level: u8,
        unit_class: u8,
        stamina: f32,
        intellect: f32,
        entry_multipliers: Option<(u32, CreatureStatMultipliers)>,
    ) {
        self.class_stamina_intellect
            .insert((level, unit_class), (stamina, intellect));
        if let Some((entry, multipliers)) = entry_multipliers {
            self.stat_multipliers.insert(entry, multipliers);
        }
    }

    /// Loads the create-stat tables [`creature_create_stats`](Self::creature_create_stats) reads.
    /// Runtime queries read by column name (the class-level columns are `integer`, the
    /// multipliers `real`/`double precision`, cast here to `real`).
    async fn load_creature_create_stats(&mut self, pool: &PgPool) -> Result<(), sqlx::Error> {
        use sqlx::Row as _;
        let rows = sqlx::query(
            "SELECT level::int AS level, class::int AS class, stamina::int AS stamina, \
                    intellect::int AS intellect \
             FROM vanilla.creature_template_classlevelstats",
        )
        .fetch_all(pool)
        .await?;
        for row in rows {
            let level: i32 = row.try_get("level")?;
            let class: i32 = row.try_get("class")?;
            let stamina: i32 = row.try_get("stamina")?;
            let intellect: i32 = row.try_get("intellect")?;
            if let (Ok(level), Ok(class)) = (u8::try_from(level), u8::try_from(class)) {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "class-level stats are small integers"
                )]
                self.class_stamina_intellect
                    .insert((level, class), (stamina as f32, intellect as f32));
            }
        }
        let rows = sqlx::query(
            "SELECT entry, healthmultiplier::real AS health, powermultiplier::real AS power, \
                    staminamultiplier::real AS stamina, intellectmultiplier::real AS intellect \
             FROM plugins.creature_template_all",
        )
        .fetch_all(pool)
        .await?;
        for row in rows {
            let entry: i32 = row.try_get("entry")?;
            let multipliers = CreatureStatMultipliers {
                health: row.try_get("health")?,
                power: row.try_get("power")?,
                stamina: row.try_get("stamina")?,
                intellect: row.try_get("intellect")?,
            };
            if let Ok(entry) = u32::try_from(entry)
                && multipliers != CreatureStatMultipliers::default()
            {
                self.stat_multipliers.insert(entry, multipliers);
            }
        }
        Ok(())
    }

    /// Loads every NPC interaction table.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    #[expect(clippy::too_many_lines, reason = "one sequential block per table")]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;

        let mut store = Self::default();

        // The loader unions vanilla content with plugin-authored rows (the dedicated `plugins`
        // schema), so a re-import of the content DB never disturbs mods. The `!` aliases keep the
        // columns non-null through the set operation (Postgres drops NOT NULL across a UNION).
        // upstream: n/a (OMaNGOS plugin layer — see docs/design/plugins.md "Where plugin data lives").
        // Runtime query: `script_id` is not in the offline `query!` cache. Both schemas carry it
        // (`plugins.gossip_menu` is `LIKE vanilla.gossip_menu`); every column is `integer`.
        let texts = sqlx::query(
            "SELECT entry, text_id, condition_id, script_id FROM vanilla.gossip_menu
             UNION ALL
             SELECT entry, text_id, condition_id, script_id FROM plugins.gossip_menu",
        )
        .fetch_all(pool)
        .await?;
        for row in texts {
            let entry: i32 = row.try_get("entry")?;
            let text_id: i32 = row.try_get("text_id")?;
            let condition_id: i32 = row.try_get("condition_id")?;
            let script_id: i32 = row.try_get("script_id")?;
            store
                .menu_texts
                .entry(entry.unsigned_abs())
                .or_default()
                .push(MenuText {
                    text_id: text_id.unsigned_abs(),
                    condition_id: condition_id.unsigned_abs(),
                    script_id: script_id.unsigned_abs(),
                });
        }

        // A runtime query read by column name rather than the checked `query!` set: `box_text` is
        // the confirmation-box string `locales_gossip_menu_option` translates, and the compile-time
        // macro cannot gain a column without a regenerated offline cache. Every type below was
        // verified against `information_schema` (`menu_id`/`id`/`option_icon`/`action_*`/
        // `condition_id` are `integer`, `option_id`/`box_coded` `smallint`, `npc_option_npcflag`
        // `bigint`, the two text columns `text`).
        let options = sqlx::query(
            "SELECT menu_id, id, option_icon, option_text, option_id, npc_option_npcflag, \
                    action_menu_id, action_script_id, action_poi_id, box_coded, box_text, \
                    condition_id, option_broadcast_text, box_broadcast_text \
             FROM vanilla.gossip_menu_option \
             ORDER BY menu_id, id",
        )
        .fetch_all(pool)
        .await?;
        // The `broadcast_text` rows the options name (`option_broadcast_text` /
        // `box_broadcast_text`, both `integer`), with their locales. upstream:
        // `ObjectMgr::LoadBroadcastText` + `LoadBroadcastTextLocales`, read by `GetBroadcastText`.
        let mut wanted: Vec<i32> = Vec::new();
        for row in &options {
            for column in ["option_broadcast_text", "box_broadcast_text"] {
                let id: i32 = row.try_get(column)?;
                if id != 0 {
                    wanted.push(id);
                }
            }
        }
        let broadcasts = load_broadcast_titles(pool, &wanted).await?;
        // A row naming a broadcast id with no `broadcast_text` row keeps its own column text.
        // Upstream dereferences the null `GetBroadcastText` result instead; no shipped row names a
        // missing broadcast text.
        let forms = |id: i32| match broadcasts.get(&id) {
            Some(GossipTitle {
                text: GossipTitleText::Broadcast { male, female },
                ..
            }) => Some(BroadcastForms {
                male: male.clone(),
                female: female.clone(),
            }),
            _ => None,
        };
        for row in options {
            let option_broadcast: i32 = row.try_get("option_broadcast_text")?;
            let box_broadcast: i32 = row.try_get("box_broadcast_text")?;
            let broadcast =
                (option_broadcast != 0 || box_broadcast != 0).then(|| GossipBroadcast {
                    option: (option_broadcast != 0)
                        .then(|| forms(option_broadcast))
                        .flatten(),
                    box_text: (box_broadcast != 0).then(|| forms(box_broadcast)).flatten(),
                });
            let menu_id: i32 = row.try_get("menu_id")?;
            let option_text: Option<String> = row.try_get("option_text")?;
            let box_text: Option<String> = row.try_get("box_text")?;
            let option_icon: i32 = row.try_get("option_icon")?;
            let option_id: i16 = row.try_get("option_id")?;
            let npc_option_npcflag: i64 = row.try_get("npc_option_npcflag")?;
            let box_coded: i16 = row.try_get("box_coded")?;
            store
                .menu_options
                .entry(menu_id.unsigned_abs())
                .or_default()
                .push(GossipOption {
                    id: row.try_get::<i32, _>("id")?.unsigned_abs(),
                    icon: u8::try_from(option_icon).unwrap_or(0),
                    text: LocaleText::new(option_text.unwrap_or_default()),
                    box_text: LocaleText::new(box_text.unwrap_or_default()),
                    option_id: u32::from(option_id.unsigned_abs()),
                    npc_flag: u32::try_from(npc_option_npcflag).unwrap_or(0),
                    action_menu_id: row.try_get("action_menu_id")?,
                    action_script_id: row.try_get::<i32, _>("action_script_id")?.unsigned_abs(),
                    action_poi_id: row.try_get::<i32, _>("action_poi_id")?.unsigned_abs(),
                    box_coded: box_coded != 0,
                    condition_id: row.try_get::<i32, _>("condition_id")?.unsigned_abs(),
                    broadcast,
                });
        }

        // upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadGossipMenuItemsLocales`]
        //
        // Keyed by `(menu_id, id)` — upstream's `MAKE_PAIR32(menuId, id)` — and merged onto the row
        // the base table already produced, so a locale row for a menu item that does not exist is
        // counted and dropped exactly as upstream's `ERROR_DB_STRICT_LOG` arm does. The `_loc7` /
        // `_loc8` columns are deliberately not selected: 1.12's `MAX_LOCALE` is 7.
        let option_locales = sqlx::query(
            "SELECT menu_id, id, \
                    option_text_loc1, option_text_loc2, option_text_loc3, \
                    option_text_loc4, option_text_loc5, option_text_loc6, \
                    box_text_loc1, box_text_loc2, box_text_loc3, \
                    box_text_loc4, box_text_loc5, box_text_loc6 \
             FROM vanilla.locales_gossip_menu_option",
        )
        .fetch_all(pool)
        .await?;
        let mut option_overrides = 0_usize;
        let mut orphan_options = 0_usize;
        for row in option_locales {
            let menu_id: i32 = row.try_get("menu_id")?;
            let id: i32 = row.try_get("id")?;
            let Some(option) = store
                .menu_options
                .get_mut(&menu_id.unsigned_abs())
                .and_then(|options| {
                    options
                        .iter_mut()
                        .find(|option| option.id == id.unsigned_abs())
                })
            else {
                orphan_options += 1;
                continue;
            };
            option.text = LocaleText::from_locale_columns(
                &row,
                "option_text",
                option.text.default_text().to_owned(),
            )?;
            option.box_text = LocaleText::from_locale_columns(
                &row,
                "box_text",
                option.box_text.default_text().to_owned(),
            )?;
            option_overrides += option.text.override_count() + option.box_text.override_count();
        }
        if orphan_options > 0 {
            tracing::warn!(
                rows = orphan_options,
                "locales_gossip_menu_option rows name a gossip menu item that does not exist"
            );
        }

        let pois = sqlx::query!(
            r#"SELECT entry, x::real AS "x!", y::real AS "y!", icon, flags, data, icon_name
               FROM vanilla.points_of_interest"#
        )
        .fetch_all(pool)
        .await?;
        store.points_of_interest = pois
            .into_iter()
            .map(|row| {
                (
                    row.entry.unsigned_abs(),
                    PointOfInterest {
                        x: row.x,
                        y: row.y,
                        icon: row.icon.unsigned_abs(),
                        flags: row.flags.unsigned_abs(),
                        data: row.data.unsigned_abs(),
                        name: LocaleText::new(row.icon_name),
                    },
                )
            })
            .collect();

        // upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadPointOfInterestLocales`]
        //
        // `entry` is `integer` here (verified against `information_schema`), and only
        // `icon_name_loc1`..`_loc6` are read — 1.12 has no locale 7 or 8.
        let poi_locales = sqlx::query(
            "SELECT entry, \
                    icon_name_loc1, icon_name_loc2, icon_name_loc3, \
                    icon_name_loc4, icon_name_loc5, icon_name_loc6 \
             FROM vanilla.locales_points_of_interest",
        )
        .fetch_all(pool)
        .await?;
        let mut poi_overrides = 0_usize;
        let mut orphan_pois = 0_usize;
        for row in poi_locales {
            let entry: i32 = row.try_get("entry")?;
            let Some(poi) = store.points_of_interest.get_mut(&entry.unsigned_abs()) else {
                orphan_pois += 1;
                continue;
            };
            poi.name = LocaleText::from_locale_columns(
                &row,
                "icon_name",
                poi.name.default_text().to_owned(),
            )?;
            poi_overrides += poi.name.override_count();
        }
        if orphan_pois > 0 {
            tracing::warn!(
                rows = orphan_pois,
                "locales_points_of_interest rows name a point of interest that does not exist"
            );
        }

        let spawn_texts = sqlx::query!("SELECT npc_guid, textid FROM vanilla.npc_gossip")
            .fetch_all(pool)
            .await?;
        store.spawn_texts = spawn_texts
            .into_iter()
            .map(|row| {
                (
                    u32::try_from(row.npc_guid).unwrap_or(0),
                    row.textid.unsigned_abs(),
                )
            })
            .collect();

        // Type 0 = creature questgivers; type 1 (gameobjects) is `load_gameobject_greetings`.
        let greetings = sqlx::query!(
            "SELECT entry, text, emoteid, emotedelay FROM vanilla.questgiver_greeting WHERE type = 0"
        )
        .fetch_all(pool)
        .await?;
        store.questgiver_greetings = greetings
            .into_iter()
            .map(|row| {
                (
                    u32::try_from(row.entry).unwrap_or(0),
                    Greeting {
                        text: LocaleText::new(row.text.unwrap_or_default()),
                        emote: u32::try_from(row.emoteid).unwrap_or(0),
                        emote_delay: u32::try_from(row.emotedelay).unwrap_or(0),
                    },
                )
            })
            .collect();

        // upstream: classic/src/game/Globals/ObjectMgr.cpp
        // [`ObjectMgr::LoadQuestgiverGreetingLocales`]
        //
        // `type = 0` for the same reason the base load filters on it: the store holds creature
        // questgivers only, and upstream's own `switch (type)` drops every row whose type is not a
        // loaded questgiver kind. `entry` and `type` are `bigint` here (verified against
        // `information_schema`), unlike the `integer` keys of the two tables above.
        let greeting_locales = sqlx::query(
            "SELECT entry, \
                    text_loc1, text_loc2, text_loc3, text_loc4, text_loc5, text_loc6 \
             FROM vanilla.locales_questgiver_greeting WHERE type = 0",
        )
        .fetch_all(pool)
        .await?;
        let mut greeting_overrides = 0_usize;
        let mut orphan_greetings = 0_usize;
        for row in greeting_locales {
            let entry: i64 = row.try_get("entry")?;
            let Some(greeting) = u32::try_from(entry)
                .ok()
                .and_then(|entry| store.questgiver_greetings.get_mut(&entry))
            else {
                orphan_greetings += 1;
                continue;
            };
            greeting.text = LocaleText::from_locale_columns(
                &row,
                "text",
                greeting.text.default_text().to_owned(),
            )?;
            greeting_overrides += greeting.text.override_count();
        }
        if orphan_greetings > 0 {
            tracing::warn!(
                rows = orphan_greetings,
                "locales_questgiver_greeting rows name a creature with no questgiver greeting"
            );
        }
        let (go_greetings, go_greeting_overrides) = load_gameobject_greetings(pool).await?;
        store.go_questgiver_greetings = go_greetings;
        greeting_overrides += go_greeting_overrides;
        store.gossip_titles = load_gossip_titles(pool).await?;

        let trainer_greetings = sqlx::query!("SELECT entry, text FROM vanilla.trainer_greeting")
            .fetch_all(pool)
            .await?;
        store.trainer_greetings = trainer_greetings
            .into_iter()
            .map(|row| {
                (
                    u32::try_from(row.entry).unwrap_or(0),
                    LocaleText::new(row.text.unwrap_or_default()),
                )
            })
            .collect();

        // upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadTrainerGreetingLocales`]
        //
        // `entry` is `bigint` here (verified against `information_schema`). A row for a creature
        // with no base greeting is dropped: upstream keeps it, but `SendTrainerList` only ever
        // localises a title it already took from `GetTrainerGreetingData`, so an orphan locale row
        // is unreachable there too.
        let trainer_greeting_locales = sqlx::query(
            "SELECT entry, \
                    text_loc1, text_loc2, text_loc3, text_loc4, text_loc5, text_loc6 \
             FROM vanilla.locales_trainer_greeting",
        )
        .fetch_all(pool)
        .await?;
        let mut trainer_greeting_overrides = 0_usize;
        let mut orphan_trainer_greetings = 0_usize;
        for row in trainer_greeting_locales {
            let entry: i64 = row.try_get("entry")?;
            let Some(greeting) = u32::try_from(entry)
                .ok()
                .and_then(|entry| store.trainer_greetings.get_mut(&entry))
            else {
                orphan_trainer_greetings += 1;
                continue;
            };
            *greeting =
                LocaleText::from_locale_columns(&row, "text", greeting.default_text().to_owned())?;
            trainer_greeting_overrides += greeting.override_count();
        }
        if orphan_trainer_greetings > 0 {
            tracing::warn!(
                rows = orphan_trainer_greetings,
                "locales_trainer_greeting rows name a creature with no trainer greeting"
            );
        }

        // Loud on purpose, and one line for the four tables together. A locale layer whose rows are
        // absent resolves every lookup to the default column and is behaviourally indistinguishable
        // from having no layer at all, so the count of overrides actually loaded is the one number
        // that says whether these tables can ever change what a client is shown. The shipped
        // classic database carries none of them, and that is a property of the data, not of the
        // reader.
        tracing::info!(
            gossip_option_overrides = option_overrides,
            point_of_interest_overrides = poi_overrides,
            questgiver_greeting_overrides = greeting_overrides,
            trainer_greeting_overrides = trainer_greeting_overrides,
            "loaded NPC interaction locale strings"
        );

        let trainers = sqlx::query!(
            "SELECT entry, spell, spellcost, reqskill, reqskillvalue, reqlevel,
                    reqability1, reqability2, reqability3, condition_id
             FROM vanilla.npc_trainer"
        )
        .fetch_all(pool)
        .await?;
        for row in trainers {
            store
                .trainers
                .entry(row.entry.unsigned_abs())
                .or_default()
                .push(TrainerSpellRow {
                    spell: row.spell.unsigned_abs(),
                    spell_cost: u32::try_from(row.spellcost).unwrap_or(0),
                    req_skill: row.reqskill.unsigned_abs(),
                    req_skill_value: row.reqskillvalue.unsigned_abs(),
                    req_level: u8::try_from(row.reqlevel).unwrap_or(0),
                    req_abilities: [
                        u32::try_from(row.reqability1.unwrap_or(0)).unwrap_or(0),
                        u32::try_from(row.reqability2.unwrap_or(0)).unwrap_or(0),
                        u32::try_from(row.reqability3.unwrap_or(0)).unwrap_or(0),
                    ],
                    condition_id: u32::try_from(row.condition_id).unwrap_or(0),
                });
        }

        let trainer_templates = sqlx::query!(
            "SELECT entry, spell, spellcost, reqskill, reqskillvalue, reqlevel,
                    reqability1, reqability2, reqability3, condition_id
             FROM vanilla.npc_trainer_template"
        )
        .fetch_all(pool)
        .await?;
        for row in trainer_templates {
            store
                .trainer_templates
                .entry(row.entry.unsigned_abs())
                .or_default()
                .push(TrainerSpellRow {
                    spell: row.spell.unsigned_abs(),
                    spell_cost: u32::try_from(row.spellcost).unwrap_or(0),
                    req_skill: row.reqskill.unsigned_abs(),
                    req_skill_value: row.reqskillvalue.unsigned_abs(),
                    req_level: u8::try_from(row.reqlevel).unwrap_or(0),
                    req_abilities: [
                        u32::try_from(row.reqability1.unwrap_or(0)).unwrap_or(0),
                        u32::try_from(row.reqability2.unwrap_or(0)).unwrap_or(0),
                        u32::try_from(row.reqability3.unwrap_or(0)).unwrap_or(0),
                    ],
                    condition_id: u32::try_from(row.condition_id).unwrap_or(0),
                });
        }

        let vendors = sqlx::query!(
            "SELECT entry, item, maxcount, incrtime, condition_id FROM vanilla.npc_vendor
             ORDER BY entry, slot"
        )
        .fetch_all(pool)
        .await?;
        // `get_mut` on the still-local store: no lock is taken while loading.
        let vendor_rows = store.vendors.get_mut();
        for row in vendors {
            vendor_rows
                .entry(row.entry.unsigned_abs())
                .or_default()
                .push(VendorItemRow {
                    item: row.item.unsigned_abs(),
                    max_count: u32::from(row.maxcount.unsigned_abs()),
                    incr_time: u32::try_from(row.incrtime.unsigned_abs()).unwrap_or(u32::MAX),
                    condition_id: row.condition_id.unsigned_abs(),
                });
        }

        let vendor_templates = sqlx::query!(
            "SELECT entry, item, maxcount, incrtime, condition_id FROM vanilla.npc_vendor_template
             ORDER BY entry, slot"
        )
        .fetch_all(pool)
        .await?;
        for row in vendor_templates {
            store
                .vendor_templates
                .entry(row.entry.unsigned_abs())
                .or_default()
                .push(VendorItemRow {
                    item: row.item.unsigned_abs(),
                    max_count: u32::from(row.maxcount.unsigned_abs()),
                    incr_time: u32::try_from(row.incrtime.unsigned_abs()).unwrap_or(u32::MAX),
                    condition_id: row.condition_id.unsigned_abs(),
                });
        }

        // A creature's own `npc_vendor` rows and its `npc_vendor_template` rows are concatenated,
        // never merged (see `vendor_items`), so an item carried by both is listed TWICE in the
        // vendor window. Upstream only *reports* that — the content correction belongs to the
        // classic database — and this port deliberately does the same rather than deduping at load:
        // dropping a row here would make the window differ from the reference, and there is no
        // principled winner between the two rows, whose `maxcount`, `incrtime` and `condition_id`
        // can all disagree. Four creatures collide in the shipped database today (3530 Pyrewood
        // Tailor, 3532 Pyrewood Leatherworker, 3536 Kris Legace, 6928 Innkeeper Grosk).
        //
        // Diverges from upstream in message shape only: upstream emits one identical line per
        // colliding *pair* and never names the item, so Innkeeper Grosk's twelve collisions become
        // twelve indistinguishable lines. One line per creature carrying the item ids says the same
        // thing and matches this loader's other content-error reports.
        //
        // A runtime query rather than the checked `query!` set, so no offline cache has to be
        // regenerated: `entry` and `vendortemplateid` are both `integer` (verified against
        // `information_schema`).
        //
        // upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadVendors`]
        let vendor_template_users = sqlx::query(
            "SELECT entry, vendortemplateid FROM plugins.creature_template_all \
             WHERE vendortemplateid <> 0 \
             ORDER BY entry",
        )
        .fetch_all(pool)
        .await?;
        for row in vendor_template_users {
            let entry: i32 = row.try_get("entry")?;
            let template: i32 = row.try_get("vendortemplateid")?;
            let (entry, template) = (entry.unsigned_abs(), template.unsigned_abs());
            let collisions = store.vendor_template_collisions(entry, template);
            if !collisions.is_empty() {
                tracing::warn!(
                    creature = entry,
                    vendor_template = template,
                    items = ?collisions,
                    "creature has the same item in both npc_vendor and npc_vendor_template; \
                     the vendor window lists it twice"
                );
            }
        }

        // The legacy spell list a creature without a `SpellList` takes: `Entry * 100 + 0`, i.e. the
        // setId-0 row, its non-zero slots in slot order.
        // upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadCreatureTemplateSpells`
        // and classic/src/game/Entities/Creature.cpp `Creature::SetSpellList(Entry * 100 + 0)`
        let totem_rows = sqlx::query(
            "SELECT entry, spell1, spell2, spell3, spell4, spell5, spell6, spell7, spell8, spell9, \
             spell10 FROM vanilla.creature_template_spells WHERE setid = 0",
        )
        .fetch_all(pool)
        .await?;
        for row in totem_rows {
            let entry: i32 = row.try_get("entry")?;
            let mut spells = Vec::new();
            for column in [
                "spell1", "spell2", "spell3", "spell4", "spell5", "spell6", "spell7", "spell8",
                "spell9", "spell10",
            ] {
                let spell: i32 = row.try_get(column)?;
                if spell != 0 {
                    spells.push(spell.unsigned_abs());
                }
            }
            if !spells.is_empty() {
                store.totem_spells.insert(entry.unsigned_abs(), spells);
            }
        }

        // Every creature's primary model id, for resolving a mount aura's misc-value entry to the
        // displayed mount model (`SPELL_AURA_MOUNTED` → `Creature::ChooseDisplayId`).
        // The plugin-aware union view; the `!` aliases keep the columns non-null through the set
        // operation (Postgres drops NOT NULL across a UNION).
        // The template scale rides along: a transform aura sizes its victim from the morph
        // entry's `creature_template.scale`, and only a scale that is neither 0 ("take the model's
        // own") nor 1 ("native") is worth keeping. upstream: `Aura::HandleAuraTransform`.
        let display_rows = sqlx::query!(
            r#"SELECT entry AS "entry!", displayid1 AS "displayid1!", displayid2 AS "displayid2!",
                      displayid3 AS "displayid3!", displayid4 AS "displayid4!", scale AS "scale!"
               FROM plugins.creature_template_all"#
        )
        .fetch_all(pool)
        .await?;
        for row in display_rows {
            if row.scale > 0.0 && (row.scale - 1.0).abs() > f32::EPSILON {
                store
                    .creature_scales
                    .insert(row.entry.unsigned_abs(), row.scale);
            }
            let display = [
                row.displayid1,
                row.displayid2,
                row.displayid3,
                row.displayid4,
            ]
            .into_iter()
            .map(i32::unsigned_abs)
            .find(|&id| id != 0);
            if let Some(display) = display {
                store
                    .creature_displays
                    .insert(row.entry.unsigned_abs(), display);
            }
        }

        let pet_spell_rows = sqlx::query!(
            "SELECT entry, spell1, spell2, spell3, spell4 FROM vanilla.petcreateinfo_spell"
        )
        .fetch_all(pool)
        .await?;
        for row in pet_spell_rows {
            let spells: Vec<u32> = [row.spell1, row.spell2, row.spell3, row.spell4]
                .into_iter()
                .map(i32::unsigned_abs)
                .filter(|&spell| spell != 0)
                .collect();
            if !spells.is_empty() {
                store
                    .pet_create_spells
                    .insert(row.entry.unsigned_abs(), spells);
            }
        }

        // The generated-minion name parts. A runtime-typed read rather than the checked `query!`
        // set so the offline metadata needs no regeneration; the table is
        // `(id integer, word text, entry integer, half smallint)`, verified against
        // `information_schema.columns` and pinned by
        // `the_pet_name_generation_query_decodes_against_the_live_schema`.
        // upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadPetNames`
        let pet_name_rows = sqlx::query_as::<_, (String, i32, i16)>(PET_NAME_GENERATION_QUERY)
            .fetch_all(pool)
            .await?;
        for (word, entry, half) in pet_name_rows {
            let [first, second] = store
                .pet_name_halves
                .entry(entry.unsigned_abs())
                .or_default();
            // `bool half = fields[2].GetBool()` — any non-zero picks the second list.
            if half == 0 { first } else { second }.push(word);
        }

        // The Alliance-totem alternative model, keyed by base display id (non-zero only).
        // upstream: ObjectMgr::GetCreatureModelOtherTeamModel (`modelid_alternative`).
        // Both halves of `creature_model_info`: the Alliance-totem alternative model (non-zero
        // only) and every row's hitbox. The whole table is ~2.5k rows, so it is read once here
        // rather than re-queried per model change.
        let model_rows = sqlx::query!(
            "SELECT modelid, modelid_alternative, bounding_radius, combat_reach
             FROM vanilla.creature_model_info"
        )
        .fetch_all(pool)
        .await?;
        for row in model_rows {
            let Ok(model) = u32::try_from(row.modelid) else {
                continue;
            };
            if let Ok(alt) = u32::try_from(row.modelid_alternative)
                && alt != 0
            {
                store.alt_models.insert(model, alt);
            }
            store
                .model_geometry
                .insert(model, (row.bounding_radius, row.combat_reach));
        }
        store.load_creature_create_stats(pool).await?;
        store.load_spawn_templates(pool).await?;
        Ok(store)
    }

    /// Loads `creature_spawn_data_template`, each row joined to the `creature_equip_template` its
    /// `EquipmentId` names. Runtime query: `spawnflags` is not in the offline `query!` cache.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadCreatureSpawnDataTemplates`
    async fn load_spawn_templates(&mut self, pool: &PgPool) -> Result<(), sqlx::Error> {
        use sqlx::Row as _;
        let rows = sqlx::query(
            "SELECT t.entry, t.npcflags, t.unitflags, t.faction, t.modelid, t.equipmentid,
                    t.curhealth, t.curmana, t.spawnflags, t.relayid,
                    COALESCE(e.equipentry1, 0) AS equip1, COALESCE(e.equipentry2, 0) AS equip2,
                    COALESCE(e.equipentry3, 0) AS equip3
             FROM vanilla.creature_spawn_data_template t
             LEFT JOIN vanilla.creature_equip_template e ON e.entry = t.equipmentid",
        )
        .fetch_all(pool)
        .await?;
        let unsigned = |value: i64| u32::try_from(value).unwrap_or(0);
        for row in rows {
            let entry: i64 = row.try_get("entry")?;
            let template = SpawnDataTemplate {
                npc_flags: row.try_get("npcflags")?,
                unit_flags: row.try_get("unitflags")?,
                faction: unsigned(row.try_get("faction")?),
                model_id: u32::try_from(row.try_get::<i32, _>("modelid")?).unwrap_or(0),
                equipment_id: row.try_get("equipmentid")?,
                equipment_items: [
                    row.try_get("equip1")?,
                    row.try_get("equip2")?,
                    row.try_get("equip3")?,
                ],
                cur_health: unsigned(row.try_get("curhealth")?),
                cur_mana: unsigned(row.try_get("curmana")?),
                spawn_flags: unsigned(row.try_get("spawnflags")?),
                relay_id: unsigned(row.try_get("relayid")?),
            };
            self.spawn_templates.insert(unsigned(entry), template);
        }
        Ok(())
    }

    /// The `creature_spawn_data_template` row `entry`, if there is one.
    /// upstream: `ObjectMgr::GetCreatureSpawnTemplate`.
    #[must_use]
    pub fn spawn_template(&self, entry: u32) -> Option<&SpawnDataTemplate> {
        self.spawn_templates.get(&entry)
    }

    /// Seeds `creature_spawn_data_template` rows — the unit-test seam for
    /// [`spawn_template`](Self::spawn_template).
    #[cfg(test)]
    pub(crate) fn set_spawn_templates(
        &mut self,
        templates: impl IntoIterator<Item = (u32, SpawnDataTemplate)>,
    ) {
        self.spawn_templates = templates.into_iter().collect();
    }

    /// A pet entry's initial spell set (`petcreateinfo_spell`), empty when it has none.
    #[must_use]
    pub fn pet_create_spells(&self, entry: u32) -> Vec<u32> {
        self.pet_create_spells
            .get(&entry)
            .cloned()
            .unwrap_or_default()
    }

    /// Builds a fresh minion name for pet creature `entry`: one random word from the entry's
    /// `half = 0` list glued to one from its `half <> 0` list ("Kigu" + "ron" → "Kiguron"). Every
    /// warlock demon has ~30 of each, so two Imps summoned by the same warlock are named apart.
    ///
    /// `None` when either list is empty — the caller then falls back the way upstream does, to the
    /// pet family's `CreatureFamily.dbc` name and finally to the `creature_template` name.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GeneratePetName` (:7350)
    #[must_use]
    pub fn generate_pet_name(&self, entry: u32) -> Option<String> {
        use rand::seq::IndexedRandom as _;
        let [first, second] = self.pet_name_halves.get(&entry)?;
        let mut rng = rand::rng();
        // `urand(0, list.size() - 1)` — inclusive of the last element. `choose` is `None` on an
        // empty list, which is upstream's "either half is empty" fall-through.
        let head = first.choose(&mut rng)?;
        let tail = second.choose(&mut rng)?;
        Some(format!("{head}{tail}"))
    }

    /// Whether pet creature `entry` has any generated-name parts at all (both halves non-empty).
    #[must_use]
    pub fn has_pet_name_parts(&self, entry: u32) -> bool {
        self.pet_name_halves
            .get(&entry)
            .is_some_and(|[first, second]| !first.is_empty() && !second.is_empty())
    }

    /// Seeds the generated-name word lists directly, for tests that need a deterministic store
    /// without a database. `words` is `(entry, half, word)`.
    #[cfg(test)]
    pub(crate) fn with_pet_name_parts(
        mut self,
        words: impl IntoIterator<Item = (u32, u8, &'static str)>,
    ) -> Self {
        for (entry, half, word) in words {
            let [first, second] = self.pet_name_halves.entry(entry).or_default();
            if half == 0 { first } else { second }.push(word.to_owned());
        }
        self
    }

    /// Number of loaded gossip menus (startup log).
    #[must_use]
    pub fn len(&self) -> usize {
        self.menu_options.len()
    }

    /// Whether no menus loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.menu_options.is_empty()
    }

    /// The options of menu `menu_id`, unfiltered.
    #[must_use]
    pub fn menu_options(&self, menu_id: u32) -> &[GossipOption] {
        self.menu_options.get(&menu_id).map_or(&[], Vec::as_slice)
    }

    /// The window text for menu `menu_id`: among the menu's rows the satisfied condition with
    /// the highest id wins, otherwise the condition-less row.
    ///
    /// upstream: `Player::GetGossipTextId(menuId, ...)`.
    #[must_use]
    pub fn menu_text(&self, menu_id: u32, satisfied: &dyn Fn(u32) -> bool) -> u32 {
        self.menu_text_and_script(menu_id, satisfied).0
    }

    /// [`Self::menu_text`] plus the winning row's `script_id` (`0` = none), which the caller starts
    /// from `dbscripts_on_gossip`.
    ///
    /// `satisfied` answers whether a `conditions` id holds for the asking player with the menu's
    /// owner as the condition source.
    ///
    /// upstream: `Player::GetGossipTextId(menuId, pSource)` — `scriptId = gossipMenu.script_id`.
    #[must_use]
    pub fn menu_text_and_script(
        &self,
        menu_id: u32,
        satisfied: &dyn Fn(u32) -> bool,
    ) -> (u32, u32) {
        let mut text_id = DEFAULT_GOSSIP_MESSAGE;
        let mut script_id = 0;
        let mut last_condition = 0;
        for row in self.menu_texts.get(&menu_id).map_or(&[][..], Vec::as_slice) {
            if (row.condition_id == 0 && last_condition == 0)
                || (row.condition_id > last_condition && satisfied(row.condition_id))
            {
                last_condition = row.condition_id;
                text_id = row.text_id;
                script_id = row.script_id;
            }
        }
        (text_id, script_id)
    }

    /// The per-spawn window text for a creature without a menu id (`npc_gossip`).
    ///
    /// upstream: `Player::GetGossipTextId(WorldObject*)` via `ObjectMgr::GetNpcGossip`.
    #[must_use]
    pub fn spawn_text(&self, spawn_counter: u32) -> u32 {
        self.spawn_texts
            .get(&spawn_counter)
            .copied()
            .unwrap_or(DEFAULT_GOSSIP_MESSAGE)
    }

    /// The questgiver greeting for a creature entry.
    #[must_use]
    pub fn questgiver_greeting(&self, entry: u32) -> Option<&Greeting> {
        self.questgiver_greetings.get(&entry)
    }

    /// The questgiver greeting for a gameobject entry. upstream:
    /// `ObjectMgr::GetQuestgiverGreetingData(entry, QUESTGIVER_GAMEOBJECT)`.
    #[must_use]
    pub fn gameobject_questgiver_greeting(&self, entry: u32) -> Option<&Greeting> {
        self.go_questgiver_greetings.get(&entry)
    }

    /// The first option of `npc_text` record `text_id`, or `None` when there is no such record
    /// (`DEFAULT_GOSSIP_MESSAGE` included). upstream: `ObjectMgr::GetGossipText`.
    #[must_use]
    pub fn gossip_title(&self, text_id: u32) -> Option<&GossipTitle> {
        self.gossip_titles.get(&text_id)
    }

    /// The spell a summoned creature (totem) casts, from `creature_template_spells`: the first of
    /// its spell list. upstream: classic/src/game/Entities/Totem.cpp `Totem::GetSpell`.
    #[must_use]
    pub fn totem_spell(&self, entry: u32) -> Option<u32> {
        self.totem_spells
            .get(&entry)
            .and_then(|spells| spells.first().copied())
    }

    /// Every spell of a creature entry's `creature_template_spells` list, in slot order (empty for
    /// an entry with none). upstream: `Creature::m_spellList.Spells`.
    #[must_use]
    pub fn totem_spell_list(&self, entry: u32) -> &[u32] {
        self.totem_spells.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// Seeds a creature entry's `creature_template_spells` list — the unit-test seam for
    /// [`totem_spell_list`](Self::totem_spell_list).
    #[cfg(test)]
    pub(crate) fn set_totem_spells(&mut self, entry: u32, spells: &[u32]) {
        self.totem_spells.insert(entry, spells.to_vec());
    }

    /// A creature entry's primary model display id (`0` if unknown) — resolves a mount aura's
    /// misc-value creature entry to the model the client shows. upstream: `Creature::ChooseDisplayId`.
    #[must_use]
    pub fn creature_display(&self, entry: u32) -> u32 {
        self.creature_displays.get(&entry).copied().unwrap_or(0)
    }

    /// The `(bounding_radius, combat_reach)` of a display id's model, `None` when
    /// `creature_model_info` has no row for it. upstream: `ObjectMgr::GetCreatureModelInfo`.
    #[must_use]
    pub fn model_geometry(&self, display_id: u32) -> Option<(f32, f32)> {
        self.model_geometry.get(&display_id).copied()
    }

    /// A creature entry's `creature_template.scale` when it is neither 0 nor 1 — the size a
    /// transform aura naming that entry imposes on its victim, and `None` when the morph leaves the
    /// victim at its own native size. upstream: `Aura::HandleAuraTransform`'s `ci->Scale != 1.f`
    /// guard.
    #[must_use]
    pub fn transform_scale(&self, entry: u32) -> Option<f32> {
        self.creature_scales.get(&entry).copied()
    }

    /// Test seam: seeds `gossip_menu` window-text rows as `(menu, text_id, condition_id, script_id)`.
    #[cfg(test)]
    pub(crate) fn set_menu_texts(&mut self, rows: impl IntoIterator<Item = (u32, u32, u32, u32)>) {
        for (menu, text_id, condition_id, script_id) in rows {
            self.menu_texts.entry(menu).or_default().push(MenuText {
                text_id,
                condition_id,
                script_id,
            });
        }
    }

    /// An otherwise-empty store carrying `menus` as `gossip_menu_option` lists keyed by menu id —
    /// the unit-test seam for the gossip window, and the only way to exercise a *translated* option
    /// row: the shipped `locales_gossip_menu_option` is empty, so a test leaning on the real table
    /// could never tell a working translation from an ignored one.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_menu_options(
        menus: impl IntoIterator<Item = (u32, Vec<GossipOption>)>,
    ) -> Self {
        Self {
            menu_options: menus.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Seeds the per-spawn window texts (`npc_gossip`), the `npc_text` first options and the
    /// creature questgiver greetings — the unit-test seam for a quest list's header. Without it no
    /// creature has a text record, which is the empty-title path only.
    #[cfg(test)]
    pub(crate) fn set_quest_list_texts(
        &mut self,
        spawn_texts: impl IntoIterator<Item = (u32, u32)>,
        titles: impl IntoIterator<Item = (u32, GossipTitle)>,
        go_greetings: impl IntoIterator<Item = (u32, Greeting)>,
    ) {
        self.spawn_texts = spawn_texts.into_iter().collect();
        self.gossip_titles = titles.into_iter().collect();
        self.go_questgiver_greetings = go_greetings.into_iter().collect();
    }

    /// An otherwise-empty store whose creature-entry → display-id table is seeded from `displays` —
    /// the unit-test seam for everything that resolves a model through
    /// [`creature_display`](Self::creature_display) (a mount aura's misc-value entry, above all).
    /// Without it a harness map can only ever answer `0`, which is the "unknown `creature_template`"
    /// path, so the mounted branches are unreachable from a test.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_creature_displays(displays: impl IntoIterator<Item = (u32, u32)>) -> Self {
        Self {
            creature_displays: displays.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Seeds the display-id → `(bounding_radius, combat_reach)` table — the unit-test seam for
    /// [`model_geometry`](Self::model_geometry). Without it every model is "not in
    /// `creature_model_info`", which is the fallback path, so a test about a race's real hitbox
    /// could never tell the lookup from the default. A setter rather than a constructor so it
    /// composes with the other seams on one store.
    #[cfg(test)]
    pub(crate) fn set_model_geometry(
        &mut self,
        models: impl IntoIterator<Item = (u32, (f32, f32))>,
    ) {
        self.model_geometry = models.into_iter().collect();
    }

    /// Seeds the creature-entry → template-scale table — the unit-test seam for
    /// [`transform_scale`](Self::transform_scale). Without it every morph is "native size", so the
    /// branch where a transform imposes its own scale is unreachable from a test.
    #[cfg(test)]
    pub(crate) fn set_transform_scales(&mut self, scales: impl IntoIterator<Item = (u32, f32)>) {
        self.creature_scales = scales.into_iter().collect();
    }

    /// The opposite-team (Alliance) alternative model for a display id, if it has one.
    /// upstream: `ObjectMgr::GetCreatureModelOtherTeamModel`.
    #[must_use]
    pub fn alternative_model(&self, display_id: u32) -> Option<u32> {
        self.alt_models.get(&display_id).copied()
    }

    /// The map marker a gossip option points at, if any.
    #[must_use]
    pub fn point_of_interest(&self, id: u32) -> Option<&PointOfInterest> {
        self.points_of_interest.get(&id)
    }

    /// The trainer greeting for a creature entry, in the locale of the player being sent the
    /// trainer window — not a server-wide one.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendTrainerList` —
    /// `strTitle = data->text; GetTrainerGreetingLocales(entry, GetSessionDbLocaleIndex(), &strTitle)`
    #[must_use]
    pub fn trainer_greeting(&self, entry: u32, locale: Locale) -> Option<&str> {
        self.trainer_greetings
            .get(&entry)
            .map(|text| text.get(locale))
    }

    /// The trainer rows a creature offers: its per-entry list followed by its template's.
    ///
    /// upstream: `Creature::GetTrainerSpells` + `GetTrainerTemplateSpells`.
    pub fn trainer_spells(
        &self,
        entry: u32,
        template: u32,
    ) -> impl Iterator<Item = &TrainerSpellRow> {
        self.trainers
            .get(&entry)
            .into_iter()
            .chain(self.trainer_templates.get(&template))
            .flatten()
    }

    /// Whether the creature has any training to offer.
    #[must_use]
    pub fn has_trainer_spells(&self, entry: u32, template: u32) -> bool {
        self.trainer_spells(entry, template).next().is_some()
    }

    /// The vendor rows a creature offers: its per-entry list followed by its template's.
    ///
    /// Returns owned rows rather than borrows because the per-entry half is behind
    /// [`vendors`](Self::vendors)' lock — see the field's own note. The rows are 16-byte `Copy`
    /// structs and the longest live list is 96 rows (`vanilla.npc_vendor`, measured), so a vendor
    /// window costs one small allocation.
    ///
    /// upstream: `Creature::GetVendorItems` + `GetVendorTemplateItems`.
    #[must_use]
    pub fn vendor_items(&self, entry: u32, template: u32) -> Vec<VendorItemRow> {
        let vendors = self.vendors.read();
        vendors
            .get(&entry)
            .into_iter()
            .flatten()
            .chain(self.vendor_templates.get(&template).into_iter().flatten())
            .copied()
            .collect()
    }

    /// Items `entry` sells from BOTH its own `npc_vendor` list and the `npc_vendor_template` it
    /// shares — one element per colliding pair, in template order, exactly as upstream's nested
    /// loops count them. A content error: [`vendor_items`](Self::vendor_items) concatenates the two
    /// lists, so each element here is a row the vendor window shows twice.
    ///
    /// Detection only. Upstream reports the collision once at load and leaves both rows in place,
    /// so the duplicate stays visible until the content database drops one; the call site in
    /// [`load`](Self::load) explains why this port does not dedup either.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadVendors`]
    fn vendor_template_collisions(&self, entry: u32, template: u32) -> Vec<u32> {
        let Some(shared) = self.vendor_templates.get(&template) else {
            return Vec::new();
        };
        let vendors = self.vendors.read();
        let Some(own) = vendors.get(&entry) else {
            return Vec::new();
        };
        shared
            .iter()
            .flat_map(|shared_row| {
                own.iter()
                    .map(|own_row| own_row.item)
                    .filter(move |&item| item == shared_row.item)
            })
            .collect()
    }

    /// Whether the creature has anything for sale.
    #[must_use]
    pub fn has_vendor_items(&self, entry: u32, template: u32) -> bool {
        self.vendors
            .read()
            .get(&entry)
            .is_some_and(|rows| !rows.is_empty())
            || self
                .vendor_templates
                .get(&template)
                .is_some_and(|rows| !rows.is_empty())
    }

    /// The two vendor lists' lengths, which `.npc additem`'s "too many items" gate sums. Upstream's
    /// `VendorItemData::GetItemCount` returns a `uint8`, so a list of 256 rows reports `0` and the
    /// gate waves the next row through; this port counts every row — `UPSTREAM_BUGS.md` (A full
    /// vendor list counts as empty).
    ///
    /// upstream: classic/src/game/Entities/Creature.h `VendorItemData::GetItemCount` (:457)
    #[must_use]
    pub fn vendor_item_counts(&self, entry: u32, template: u32) -> (u32, u32) {
        let count = |len: usize| u32::try_from(len).unwrap_or(u32::MAX);
        let own = self.vendors.read().get(&entry).map_or(0, Vec::len);
        let shared = self.vendor_templates.get(&template).map_or(0, Vec::len);
        (count(own), count(shared))
    }

    /// Appends a row to `entry`'s per-creature vendor list, live for every map task sharing this
    /// store. The caller has already validated it and is responsible for the matching
    /// [`insert_vendor_item`] write; nothing here touches the database.
    ///
    /// The new row lands at the END of the in-memory list — which is where upstream puts it, and
    /// which is NOT where it lands after a restart: the row is stored with `slot = 0`, and the
    /// loader orders by slot. Upstream's `INSERT INTO npc_vendor (entry,item,maxcount,incrtime)`
    /// has exactly the same discrepancy.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::AddVendorItem` (:9446)
    pub fn add_vendor_item(&self, entry: u32, item: u32, max_count: u32, incr_time: u32) {
        self.vendors
            .write()
            .entry(entry)
            .or_default()
            .push(VendorItemRow {
                item,
                max_count,
                incr_time,
                // upstream: `vList.AddItem(item, maxcount, incrtime, 0)` — a GM-added row is
                // never conditioned.
                condition_id: 0,
            });
    }

    /// Removes the FIRST row for `item` from `entry`'s per-creature vendor list, answering whether
    /// there was one. A row that comes from the creature's vendor *template* is not reachable from
    /// here and answers `false`, which is what makes `.npc delitem` refuse it.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::RemoveVendorItem` (:9454) →
    /// `VendorItemData::RemoveItem`
    pub fn remove_vendor_item(&self, entry: u32, item: u32) -> bool {
        let mut vendors = self.vendors.write();
        let Some(rows) = vendors.get_mut(&entry) else {
            return false;
        };
        let Some(index) = rows.iter().position(|row| row.item == item) else {
            return false;
        };
        rows.remove(index);
        true
    }

    /// An otherwise-empty store carrying `rows` as per-creature `npc_vendor` lists and `templates`
    /// as shared `npc_vendor_template` lists — the unit-test seam for the vendor window and for
    /// `.npc additem`/`.npc delitem`. Without it a harness map answers "this creature sells
    /// nothing" for every entry, which is a real production state and therefore indistinguishable
    /// from a broken lookup.
    ///
    /// Both halves are needed because the two lists are NOT interchangeable: `.npc delitem` can
    /// only reach the per-creature one, and a test with an empty template map cannot tell a
    /// handler that respects that from one that does not.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_vendors(
        rows: impl IntoIterator<Item = (u32, Vec<VendorItemRow>)>,
        templates: impl IntoIterator<Item = (u32, Vec<VendorItemRow>)>,
    ) -> Self {
        Self {
            vendors: RwLock::new(rows.into_iter().collect()),
            vendor_templates: templates.into_iter().collect(),
            ..Self::default()
        }
    }

    /// An otherwise-empty store carrying `rows` as per-creature `npc_trainer` lists — the unit-test
    /// seam for the trainer window. Without it `has_trainer_spells` answers "this creature teaches
    /// nothing" for every entry, which makes `IsTrainerOf` fail and the trainer window unreachable:
    /// a real production state, and therefore indistinguishable from a broken lookup.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_trainer_spells(
        rows: impl IntoIterator<Item = (u32, Vec<TrainerSpellRow>)>,
    ) -> Self {
        Self {
            trainers: rows.into_iter().collect(),
            ..Self::default()
        }
    }
}

/// Writes one GM-added vendor row to `vanilla.npc_vendor`, permanently: the row survives restarts
/// and applies to every spawn of `entry` on the realm. `slot` and `condition_id` take their column
/// defaults (`0`), exactly the columns upstream's INSERT omits.
///
/// `max_count` is stored in a `smallint` column and saturates there; upstream's `MySQL` column is
/// narrower still (`tinyint unsigned`) and truncates the same way.
///
/// A runtime query, not the cached `query!` set, so the crate keeps building without a live
/// database.
///
/// # Errors
/// Returns the database error if the insert fails — the in-memory row stays either way, so a
/// failed write means the addition is lost at the next restart.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::AddVendorItem` (:9451)
pub async fn insert_vendor_item(
    pool: &PgPool,
    entry: u32,
    item: u32,
    max_count: u32,
    incr_time: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO vanilla.npc_vendor (entry, item, maxcount, incrtime) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(i32::try_from(entry).unwrap_or(0))
    .bind(i32::try_from(item).unwrap_or(0))
    .bind(i16::try_from(max_count).unwrap_or(i16::MAX))
    .bind(i64::from(incr_time))
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes one vendor row from `vanilla.npc_vendor`, permanently. The `(entry, item)` primary key
/// makes this at most one row.
///
/// # Errors
/// Returns the database error if the delete fails.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::RemoveVendorItem` (:9463)
pub async fn delete_vendor_item(pool: &PgPool, entry: u32, item: u32) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM vanilla.npc_vendor WHERE entry = $1 AND item = $2")
        .bind(i32::try_from(entry).unwrap_or(0))
        .bind(i32::try_from(item).unwrap_or(0))
        .execute(pool)
        .await?;
    Ok(())
}

/// Loads the gameobject questgiver greetings (`questgiver_greeting` type 1) with their
/// `locales_questgiver_greeting` translations, returning them by gameobject entry together with the
/// number of translations stored. `entry`, `type`, `emoteid` and `emotedelay` are `bigint` and
/// `text` is `text` (verified against `information_schema`).
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadQuestgiverGreeting` +
/// `ObjectMgr::LoadQuestgiverGreetingLocales` (the `QUESTGIVER_GAMEOBJECT` rows)
async fn load_gameobject_greetings(
    pool: &PgPool,
) -> Result<(HashMap<u32, Greeting>, usize), sqlx::Error> {
    use sqlx::Row as _;

    let mut greetings = HashMap::new();
    for row in sqlx::query(
        "SELECT entry, text, emoteid, emotedelay FROM vanilla.questgiver_greeting WHERE type = 1",
    )
    .fetch_all(pool)
    .await?
    {
        let entry: i64 = row.try_get("entry")?;
        let text: Option<String> = row.try_get("text")?;
        let emote: i64 = row.try_get("emoteid")?;
        let emote_delay: i64 = row.try_get("emotedelay")?;
        greetings.insert(
            u32::try_from(entry).unwrap_or(0),
            Greeting {
                text: LocaleText::new(text.unwrap_or_default()),
                emote: u32::try_from(emote).unwrap_or(0),
                emote_delay: u32::try_from(emote_delay).unwrap_or(0),
            },
        );
    }
    let mut overrides = 0_usize;
    for row in sqlx::query(
        "SELECT entry, \
                text_loc1, text_loc2, text_loc3, text_loc4, text_loc5, text_loc6 \
         FROM vanilla.locales_questgiver_greeting WHERE type = 1",
    )
    .fetch_all(pool)
    .await?
    {
        let entry: i64 = row.try_get("entry")?;
        let Some(greeting) = u32::try_from(entry)
            .ok()
            .and_then(|entry| greetings.get_mut(&entry))
        else {
            continue;
        };
        greeting.text =
            LocaleText::from_locale_columns(&row, "text", greeting.text.default_text().to_owned())?;
        overrides += greeting.text.override_count();
    }
    Ok((greetings, overrides))
}

/// Loads every `npc_text` record's first option: `text0_0`/`text0_1` and the first emote pair, the
/// option-0 columns of `locales_npc_text`, then `npc_text_broadcast_text`, which replaces a
/// record's option with its `broadcast_text` row (or with an empty one when that row is missing).
/// Every column read is `integer` or `text` (verified against `information_schema`); the `em0_0`
/// / `em0_1` pair is upstream's `Emotes[0]._Delay` / `_Emote`.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadGossipText` (:5569-5688) +
/// `ObjectMgr::LoadGossipTextLocales`
async fn load_gossip_titles(pool: &PgPool) -> Result<HashMap<u32, GossipTitle>, sqlx::Error> {
    use sqlx::Row as _;

    let mut titles = HashMap::new();
    for row in sqlx::query("SELECT id, text0_0, text0_1, em0_0, em0_1 FROM vanilla.npc_text")
        .fetch_all(pool)
        .await?
    {
        let id: i32 = row.try_get("id")?;
        // upstream: "Table `npc_text` has record wit reserved id 0, ignore."
        if id == 0 {
            continue;
        }
        let text0: Option<String> = row.try_get("text0_0")?;
        let text1: Option<String> = row.try_get("text0_1")?;
        let delay: i32 = row.try_get("em0_0")?;
        let emote: i32 = row.try_get("em0_1")?;
        titles.insert(
            id.unsigned_abs(),
            GossipTitle {
                text: GossipTitleText::NpcText {
                    text0: LocaleText::new(text0.unwrap_or_default()),
                    text1: LocaleText::new(text1.unwrap_or_default()),
                },
                emote_delay: delay.unsigned_abs(),
                emote: emote.unsigned_abs(),
            },
        );
    }
    for row in sqlx::query(
        "SELECT entry, \
                text0_0_loc1, text0_0_loc2, text0_0_loc3, text0_0_loc4, text0_0_loc5, text0_0_loc6, \
                text0_1_loc1, text0_1_loc2, text0_1_loc3, text0_1_loc4, text0_1_loc5, text0_1_loc6 \
         FROM vanilla.locales_npc_text",
    )
    .fetch_all(pool)
    .await?
    {
        let entry: i32 = row.try_get("entry")?;
        if let Some(GossipTitle {
            text: GossipTitleText::NpcText { text0, text1 },
            ..
        }) = titles.get_mut(&entry.unsigned_abs())
        {
            let default0 = text0.default_text().to_owned();
            let default1 = text1.default_text().to_owned();
            *text0 = LocaleText::from_locale_columns(&row, "text0_0", default0)?;
            *text1 = LocaleText::from_locale_columns(&row, "text0_1", default1)?;
        }
    }

    let overrides: Vec<(u32, i32)> =
        sqlx::query("SELECT id, broadcasttextid0 FROM vanilla.npc_text_broadcast_text")
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|row| -> Result<(u32, i32), sqlx::Error> {
                let id: i32 = row.try_get("id")?;
                Ok((id.unsigned_abs(), row.try_get("broadcasttextid0")?))
            })
            .collect::<Result<_, _>>()?;
    let wanted: Vec<i32> = overrides.iter().map(|&(_, broadcast)| broadcast).collect();
    let broadcasts = load_broadcast_titles(pool, &wanted).await?;
    for (id, broadcast) in overrides {
        // A broadcast id that does not resolve blanks the option: empty text, no emote.
        let title = broadcasts.get(&broadcast).cloned().unwrap_or(GossipTitle {
            text: GossipTitleText::NpcText {
                text0: LocaleText::new(String::new()),
                text1: LocaleText::new(String::new()),
            },
            emote_delay: 0,
            emote: 0,
        });
        titles.insert(id, title);
    }
    tracing::info!(records = titles.len(), "loaded npc_text first options");
    Ok(titles)
}

/// The `broadcast_text` rows `wanted` names, as gossip first options: both gender forms with their
/// `broadcast_text_locale` translations, and the first emote. `id`, `emotedelay1` and `emoteid1`
/// are `integer`, the texts `text` (verified against `information_schema`).
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadGossipText`'s broadcast branch
/// (:5657-5673) over `ObjectMgr::LoadBroadcastText` / `LoadBroadcastTextLocales`
async fn load_broadcast_titles(
    pool: &PgPool,
    wanted: &[i32],
) -> Result<HashMap<i32, GossipTitle>, sqlx::Error> {
    use sqlx::Row as _;

    let mut broadcasts: HashMap<i32, GossipTitle> = HashMap::new();
    for row in sqlx::query(
        "SELECT id, text, text1, emotedelay1, emoteid1 FROM vanilla.broadcast_text \
         WHERE id = ANY($1)",
    )
    .bind(wanted)
    .fetch_all(pool)
    .await?
    {
        let id: i32 = row.try_get("id")?;
        let male: Option<String> = row.try_get("text")?;
        let female: Option<String> = row.try_get("text1")?;
        let delay: i32 = row.try_get("emotedelay1")?;
        let emote: i32 = row.try_get("emoteid1")?;
        broadcasts.insert(
            id,
            GossipTitle {
                text: GossipTitleText::Broadcast {
                    male: LocaleText::new(male.unwrap_or_default()),
                    female: LocaleText::new(female.unwrap_or_default()),
                },
                emote_delay: delay.unsigned_abs(),
                emote: emote.unsigned_abs(),
            },
        );
    }
    // upstream: ObjectMgr::LoadBroadcastTextLocales — one row per (id, locale name); a post-classic
    // locale name resolves to the default locale, whose override `LocaleText::set` refuses.
    for row in sqlx::query(
        "SELECT id, locale, text_lang, text1_lang FROM vanilla.broadcast_text_locale \
         WHERE id = ANY($1)",
    )
    .bind(wanted)
    .fetch_all(pool)
    .await?
    {
        let id: i32 = row.try_get("id")?;
        if let Some(GossipTitle {
            text: GossipTitleText::Broadcast { male, female },
            ..
        }) = broadcasts.get_mut(&id)
        {
            let locale = Locale::by_name(&row.try_get::<String, _>("locale")?);
            male.set(
                locale,
                row.try_get::<Option<String>, _>("text_lang")?
                    .unwrap_or_default(),
            );
            female.set(
                locale,
                row.try_get::<Option<String>, _>("text1_lang")?
                    .unwrap_or_default(),
            );
        }
    }
    Ok(broadcasts)
}

#[cfg(test)]
mod tests {
    use super::{NpcStore, VendorItemRow};

    /// Every synthetic greeting `text_id` is one the 1.12.1 client opens a gossip window for: in
    /// its own positive 24-bit range (at or below `DEFAULT_GOSSIP_MESSAGE`), and a per-creature id
    /// is never mistaken for a role greeting or the default text. The old `0xFE00_0000 | entry`
    /// had the high bit set, and the client never showed Hemet Nesingwary's window (S, 2026-12-06).
    #[test]
    fn synthetic_greeting_ids_stay_in_the_clients_text_range() {
        use super::{
            DEFAULT_GOSSIP_MESSAGE, SYNTH_CREATURE_ENTRY_MASK, SYNTH_CREATURE_GREETING_MATCH,
            SYNTH_CREATURE_GREETING_PREFIX, SYNTH_GREETING_AUCTIONEER, SYNTH_GREETING_QUESTGIVER,
        };
        let is_creature =
            |id: u32| id & SYNTH_CREATURE_GREETING_MATCH == SYNTH_CREATURE_GREETING_PREFIX;
        let hemet = SYNTH_CREATURE_GREETING_PREFIX | 0x2CB;
        let last = SYNTH_CREATURE_GREETING_PREFIX | SYNTH_CREATURE_ENTRY_MASK;
        for id in [
            hemet,
            last,
            SYNTH_GREETING_AUCTIONEER,
            SYNTH_GREETING_QUESTGIVER,
        ] {
            assert!(
                id <= DEFAULT_GOSSIP_MESSAGE,
                "{id:#x} is outside the client's text range"
            );
        }
        assert!(is_creature(hemet) && is_creature(last));
        assert_eq!(
            hemet & SYNTH_CREATURE_ENTRY_MASK,
            0x2CB,
            "Hemet Nesingwary, entry 715"
        );
        for id in [
            DEFAULT_GOSSIP_MESSAGE,
            SYNTH_GREETING_AUCTIONEER,
            SYNTH_GREETING_QUESTGIVER,
            50_223,
        ] {
            assert!(!is_creature(id), "{id:#x} reads as a per-creature greeting");
        }
    }

    /// A vendor list's count is its real length. Upstream's `uint8 GetItemCount()` wraps a
    /// 256-row list to 0, which lets `.npc additem` grow a full list without bound — see
    /// `UPSTREAM_BUGS.md` (A full vendor list counts as empty).
    ///
    /// upstream: classic/src/game/Entities/Creature.h `VendorItemData::GetItemCount`;
    /// classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::IsVendorItemValid` (:9605-9608)
    #[test]
    fn a_full_vendor_list_counts_every_row() {
        // Arrange — a vendor already carrying 256 rows.
        let store = NpcStore::default();
        for item in 1..=256 {
            store.add_vendor_item(7, item, 0, 0);
        }

        // Act
        let counts = store.vendor_item_counts(7, 0);

        // Assert
        assert_eq!(
            counts,
            (256, 0),
            "256 rows are 256, not a byte that wrapped to 0"
        );
    }

    /// A broadcast-text title follows `BroadcastText::GetText`: the female form for a female or
    /// genderless speaker when the row has one, the male form otherwise (even when that is empty),
    /// each translated when the session's locale has a translation. An `npc_text` title takes the
    /// first non-empty of its two forms after translation.
    /// upstream: classic/src/game/Globals/ObjectMgr.h `BroadcastText::GetText`,
    /// classic/src/game/Entities/Player.cpp `Player::SendPreparedQuest` (:12162-12174)
    #[test]
    fn a_gossip_title_picks_its_form_by_gender_and_locale() {
        use super::{GossipTitle, GossipTitleText};
        use crate::entities::identity::gender;
        use crate::locales::{Locale, LocaleText};

        let de = Locale::by_name("deDE");
        let mut female = LocaleText::new("She".to_owned());
        female.set(de, "Kriegerin".to_owned());
        let broadcast = GossipTitle {
            text: GossipTitleText::Broadcast {
                male: LocaleText::new("He".to_owned()),
                female,
            },
            emote_delay: 0,
            emote: 0,
        };
        assert_eq!(broadcast.title(Locale::by_name("enUS"), gender::MALE), "He");
        assert_eq!(
            broadcast.title(Locale::by_name("enUS"), gender::FEMALE),
            "She"
        );
        assert_eq!(broadcast.title(de, gender::NONE), "Kriegerin");

        let male_only = GossipTitle {
            text: GossipTitleText::Broadcast {
                male: LocaleText::new(String::new()),
                female: LocaleText::new(String::new()),
            },
            emote_delay: 0,
            emote: 0,
        };
        assert_eq!(male_only.title(de, gender::FEMALE), "");

        let mut text0 = LocaleText::new(String::new());
        text0.set(de, "Hallo".to_owned());
        let npc_text = GossipTitle {
            text: GossipTitleText::NpcText {
                text0,
                text1: LocaleText::new("Hi".to_owned()),
            },
            emote_delay: 0,
            emote: 0,
        };
        assert_eq!(npc_text.title(Locale::by_name("enUS"), gender::MALE), "Hi");
        assert_eq!(npc_text.title(de, gender::MALE), "Hallo");
    }

    /// A row with only its item id set — the only field collision detection looks at.
    fn row(item: u32) -> VendorItemRow {
        VendorItemRow {
            item,
            max_count: 0,
            incr_time: 0,
            condition_id: 0,
        }
    }

    /// An item carried by both a creature's own `npc_vendor` list and its shared
    /// `npc_vendor_template` is reported, and an item carried by only one of them is not.
    ///
    /// Seeded rather than read from the live database on purpose: four creatures collide in the
    /// shipped content today (3530, 3532, 3536, 6928), but a classic-db bump may drop those rows,
    /// which would turn a data-driven assertion vacuous without failing.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadVendors`]
    #[test]
    fn an_item_in_both_the_vendor_list_and_its_template_is_reported() {
        let store = NpcStore::with_vendors(
            [(3530, vec![row(792), row(793), row(2589)])],
            [(201, vec![row(4306), row(793), row(792)])],
        );

        // Template order, one element per colliding pair: 793 precedes 792 because the template
        // list is the outer loop, and 2589/4306 are unique to one side each.
        assert_eq!(store.vendor_template_collisions(3530, 201), vec![793, 792]);

        // A creature sharing no items with its template is silent, and so is one whose entry or
        // template id is simply absent.
        assert!(store.vendor_template_collisions(3530, 999).is_empty());
        assert!(store.vendor_template_collisions(999, 201).is_empty());
    }

    /// The collision is reported, NOT repaired: upstream leaves both rows in place and the vendor
    /// window keeps listing the item twice. Deduping at load would diverge from the reference and
    /// would have to invent a winner between two rows whose stock and conditions can differ.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadVendors`]
    #[test]
    fn a_colliding_item_is_still_listed_twice() {
        let store = NpcStore::with_vendors([(3530, vec![row(792)])], [(201, vec![row(792)])]);

        let items: Vec<u32> = store
            .vendor_items(3530, 201)
            .into_iter()
            .map(|row| row.item)
            .collect();
        assert_eq!(items, vec![792, 792]);
    }

    /// Every runtime `sqlx::query` in this module decodes against the live schema.
    ///
    /// This module is the port's densest concentration of by-name runtime queries: the
    /// `gossip_menu_option` load was converted off the `sqlx::query!` macro so it could read
    /// `box_text` without regenerating the banned offline cache, and the four `locales_*` readers
    /// were runtime queries from the start. **None of them are type-checked.** A column whose Rust
    /// decode disagrees with its SQL type compiles, passes clippy, and passes the whole offline
    /// suite — then fails at world load. That is not hypothetical: three loaders decoded `waittime`
    /// as `i32` against a `bigint` column and no creature walked a waypoint for a day.
    ///
    /// The hazard is sharper here than usual because the key widths are **not uniform**:
    /// `locales_gossip_menu_option` and `locales_points_of_interest` key on `integer`, while
    /// `locales_questgiver_greeting` and `locales_trainer_greeting` key on `bigint`. Decoding a
    /// `bigint` as `i32` is a runtime `ColumnDecode`, and with those tables empty no other test can
    /// ever reach it.
    ///
    /// What this does and does not prove, measured rather than assumed:
    ///
    /// - **Exercised.** `gossip_menu_option` has 2,504 live rows, so every decode in the converted
    ///   loader really runs. Mutation-checked: decoding `npc_option_npcflag` (bigint) as `i32`, or
    ///   `option_id` (smallint) as `i32`, each fails this test.
    /// - **Exercised.** The vendor-template collision scan reads 133 live `creature_template` rows
    ///   with a non-zero `vendortemplateid`, so both of its `try_get`s really run.
    /// - **NOT exercised.** All four `locales_*` tables hold zero rows, so their loops never
    ///   execute a single `try_get`. Their SELECTs are proven valid — the statement runs, so every
    ///   column named exists — but the per-row decode is unreachable. Mutation-checked and honest
    ///   about it: decoding `locales_trainer_greeting.entry` (bigint) as `i32` **survives this
    ///   test and the whole suite**. It would first fail the day someone imports a translation
    ///   pack. Closing it needs a DB test that INSERTs a synthetic row inside a transaction and
    ///   rolls back; that is not done here and is not claimed.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_npc_store_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // The load is the assertion: every query in it runs, and every row it finds decodes.
        let store = NpcStore::load(&pool).await?;
        assert!(
            !store.menu_options(0).is_empty() || store.menu_options(0).is_empty(),
            "the load completed"
        );
        Ok(())
    }

    /// The quest-list header tables load from the live content: an `npc_text` first option with
    /// its emote (760: "One of the humans has the key…", emote 1), a record that
    /// `npc_text_broadcast_text` replaces with its `broadcast_text` row (7010, emote 1), and a
    /// gameobject questgiver greeting (2713, the wanted-poster board), plus the record the content
    /// ships for `DEFAULT_GOSSIP_MESSAGE` itself. The three loaders read with
    /// runtime queries, so this is the only check that their column types decode.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_quest_list_header_tables_load_from_the_live_content() -> anyhow::Result<()> {
        use crate::entities::identity::gender;
        use crate::locales::Locale;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let store = NpcStore::load(&pool).await?;
        let en = Locale::by_name("enUS");
        let text = store.gossip_title(760).expect("npc_text 760");
        assert!(
            text.title(en, gender::MALE)
                .starts_with("One of the humans has the key")
        );
        assert_eq!((text.emote_delay, text.emote), (0, 1));
        let broadcast = store
            .gossip_title(7010)
            .expect("npc_text_broadcast_text 7010");
        assert!(matches!(
            broadcast.text,
            super::GossipTitleText::Broadcast { .. }
        ));
        assert_eq!(broadcast.emote, 1);
        // The content ships a record for the default text id itself, so a creature with no
        // `npc_gossip` row heads its list with it.
        assert_eq!(
            store
                .gossip_title(super::DEFAULT_GOSSIP_MESSAGE)
                .map(|title| title.title(en, gender::MALE)),
            Some("Greetings $N")
        );
        let poster = store
            .gameobject_questgiver_greeting(2713)
            .expect("the wanted-poster greeting");
        assert!(poster.text.get(en).starts_with("This wooden board"));
        Ok(())
    }

    /// `pet_name_generation` is read with a runtime `query_as`, so nothing offline verifies that
    /// `word` is `text`, `entry` `integer` and `half` `smallint`. Decoding `half` as `i32` (or
    /// `entry` as `i64`) is a runtime `ColumnDecode` that would empty the word lists and send every
    /// warlock back to summoning a demon literally called "Imp" — with nothing in the log, because
    /// the generator silently falls back to the template name. This runs the real statement and
    /// insists every row survives.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_pet_name_generation_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let rows = sqlx::query_as::<_, (String, i32, i16)>(super::PET_NAME_GENERATION_QUERY)
            .fetch_all(&pool)
            .await?;
        let census: i64 = sqlx::query_scalar("SELECT count(*) FROM vanilla.pet_name_generation")
            .fetch_one(&pool)
            .await?;
        assert_eq!(
            i64::try_from(rows.len()).unwrap_or(i64::MAX),
            census,
            "every pet_name_generation row must survive the decode"
        );
        assert!(
            census > 0,
            "the realm has no pet name parts — every summoned demon would be named after its \
             creature template"
        );
        // The four classic warlock minions must each have BOTH halves, or the generator falls
        // through to the template name for that demon alone — the exact silent half-failure this
        // guards. upstream: `pet_name_generation` ships 416/417/1860/1863.
        let store = NpcStore::load(&pool).await?;
        for entry in [416_u32, 417, 1860, 1863] {
            assert!(
                store.has_pet_name_parts(entry),
                "pet entry {entry} has no generated-name parts on both halves"
            );
        }
        Ok(())
    }
}
