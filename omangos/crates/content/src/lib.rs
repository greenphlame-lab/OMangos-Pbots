//! Native ports of the `ScriptDevAI` content scripts (the C++ `scripts/` tree), bound by
//! `creature_template.ScriptName` through [`world_core::scripts::ScriptRegistry`].
//!
//! upstream: classic/src/game/AI/ScriptDevAI/scripts (the `AddSC_*` registration calls).
//!
//! # Where do I look?
//!
//! A script is bound by data, not by code: `creature_template.ScriptName` in the world database
//! names a script, and that name is looked up in `world_core::scripts::ScriptRegistry`. So finding
//! the script behind a misbehaving NPC is two steps:
//!
//! ```text
//! 1. get the ScriptName          .lookup creature <name>  in-game, or query vanilla.creature_template
//! 2. find its registration       rg -n '"boss_onyxia"' crates/content/src
//! ```
//!
//! An empty `ScriptName` means the creature is driven by data instead — `EventAI` or `dbscripts`,
//! both in `world_core::ai`. That is the usual answer when a script "does not exist".
//!
//! Layout: `eastern_kingdoms/` and `kalimdor/` hold one file per instance (`molten_core.rs`,
//! `naxxramas.rs`, ...); `world_scripts.rs` holds the open-world scripts; `base.rs` and
//! `dialogue.rs` are the shared `ScriptedAI` scaffolding and escort/dialogue helpers; `spells.rs`
//! holds the script-driven spell overrides.
//!
//! Boss *state* (encounter phases, door and loot gating) lives in `world_core::encounters`, not
//! here — this crate decides what a creature does, the core remembers what the instance has done.

mod base;
mod dialogue;
mod eastern_kingdoms;
mod kalimdor;
mod spells;
mod world_scripts;

use world_core::scripts::ScriptRegistry;

/// Registers script constructors under their `ScriptName`s (and spell scripts under both their
/// `RegisterSpellScript` name and, where this DB generation has no `spell_scripts` row for that
/// name, their spell ids) — the Rust counterpart of the C++ `AddSC_*` tables plus the
/// `Load<Class>Scripts` / `RegisterSpellScript` calls, in one declarative site.
macro_rules! scripts {
    (
        creatures { $($($name:literal)|+ => $constructor:expr),+ $(,)? }
        creatures_by_entry { $($entry:literal => $entry_ctor:expr),* $(,)? }
        proximity_traps { $($trap_go:literal => ($trap_spell:literal, $trap_item:literal, $trap_radius:literal)),* $(,)? }
        spells { $($($spell:literal)|+ => $spell_script:expr),* $(,)? }
        spell_names { $($spell_name:literal => $named_spell_script:expr),* $(,)? }
        auras { $($aura:literal => $aura_script:expr),* $(,)? }
        aura_names { $($aura_name:literal => $named_aura_script:expr),* $(,)? }
        events { $($event:literal => $event_script:expr),* $(,)? }
        area_triggers { $($at:literal => $at_script:expr),* $(,)? }
        go_uses { $($($go:literal)|+ => $go_script:expr),* $(,)? }
        gameobjects { $($($go_ai:literal)|+ => $go_ai_script:expr),* $(,)? }
        item_uses { $($($item:literal)|+ => $item_script:expr),* $(,)? }
        maps { $($map:literal => $map_script:expr),* $(,)? }
    ) => {
        /// The full native script table the binary hands to the world at startup.
        #[must_use]
        pub fn registry() -> ScriptRegistry {
            let mut registry = ScriptRegistry::new();
            $($(registry.bind($name, || Box::new($constructor));)+)+
            $(registry.bind_entry($entry, || Box::new($entry_ctor));)*
            $(registry.bind_proximity_trap($trap_go, $trap_spell, $trap_item, $trap_radius);)*
            $($(registry.bind_spell($spell, Box::new($spell_script));)+)*
            $(registry.bind_spell_name($spell_name, Box::new($named_spell_script));)*
            $(registry.bind_aura($aura, Box::new($aura_script));)*
            $(registry.bind_aura_name($aura_name, Box::new($named_aura_script));)*
            $(registry.bind_event($event, Box::new($event_script));)*
            $(registry.bind_area_trigger($at, Box::new($at_script));)*
            $($(registry.bind_go_use($go, Box::new($go_script));)+)*
            $($(registry.bind_gameobject($go_ai, Box::new($go_ai_script));)+)*
            $($(registry.bind_item_use($item, Box::new($item_script));)+)*
            $(registry.bind_map($map, || Box::new($map_script));)*
            // Per-class SpellScript/AuraScript ports (ClassScripts/*), registered by spell id from
            // their own module rather than the declarative table above.
            crate::spells::register(&mut registry);
            registry
        }
    };
}

scripts! {
creatures {
    // upstream: scripts/world/guards.cpp `AddSC_guards`.
    "guard_bluffwatcher" | "guard_contested" | "guard_darnassus" | "guard_dunmorogh"
        | "guard_durotar" | "guard_elwynnforest" | "guard_ironforge" | "guard_mulgore"
        | "guard_teldrassil" | "guard_tirisfal" | "guard_undercity"
        => base::guard::GuardAi,
    "guard_orgrimmar" => base::guard::OrgrimmarGuardAi,
    "guard_stormwind" => base::guard::StormwindGuardAi::default(),
    // upstream: scripts/world/npcs_special.cpp `AddSC_npcs_special` (the chicken arm).
    "npc_chicken_cluck" => world_scripts::chicken::ChickenCluckAi::default(),
    // upstream: scripts/kalimdor/azshara.cpp `AddSC_azshara` (the spitelash arm).
    "mobs_spitelashes" => kalimdor::azshara::SpitelashAi::default(),
    // upstream: azshara.cpp `boss_maws` (the Arcanite-Buoy-summoned leviathan).
    "boss_maws" => kalimdor::azshara::MawsAi::default(),
    // upstream: azshara.cpp `npc_felhound_tracker` (the Azsharite crystal-finder pet).
    "npc_felhound_tracker" => kalimdor::azshara::FelhoundTrackerAi::default(),
    // upstream: scripts/kalimdor/darkshore.cpp `AddSC_darkshore` (the rabid bear arm).
    "npc_rabid_bear" => kalimdor::darkshore::RabidBearAi::default(),
    // upstream: darkshore.cpp `AddSC_darkshore` (the Blackwood furbolgs; warrior + totemic
    // share npc_corrupted_furbolgAI).
    "npc_blackwood_warrior" | "npc_blackwood_totemic"
        => kalimdor::darkshore::CorruptedFurbolgAi::default(),
    // upstream: darkshore.cpp `AddSC_darkshore` (npc_therylune — first escort_ai consumer).
    "npc_therylune" => kalimdor::darkshore::TheryluneAi,
    // upstream: scripts/kalimdor/ashenvale.cpp `AddSC_ashenvale` (the Vorsha brazier
    // event, the Thistlefur escape, Torek's Assault, the Auberdine supply run).
    "npc_muglash" => kalimdor::ashenvale::MuglashAi::default(),
    "npc_ruul_snowhoof" => kalimdor::ashenvale::RuulSnowhoofAi::default(),
    "npc_torek" => kalimdor::ashenvale::TorekAi::default(),
    "npc_feero_ironhand" => kalimdor::ashenvale::FeeroIronhandAi::default(),
    // upstream: darkshore.cpp `AddSC_darkshore` (the sleepy druid delivery).
    "npc_kerlonian" => kalimdor::darkshore::KerlonianAi::default(),
    // upstream: darkshore.cpp `AddSC_darkshore` (the dig-site escort).
    "npc_prospector_remtravel" => kalimdor::darkshore::ProspectorRemtravelAi,
    // upstream: darkshore.cpp `AddSC_darkshore` (Gyromast's Revenge machine).
    "npc_threshwackonator" => kalimdor::darkshore::ThreshwackonatorAi::default(),
    // upstream: darkshore.cpp `AddSC_darkshore` (the two Escape quests).
    "npc_volcor" => kalimdor::darkshore::VolcorAi::default(),
    // upstream: scripts/kalimdor/durotar.cpp `AddSC_durotar` (the lazy peon arm).
    "npc_lazy_peon" => kalimdor::durotar::LazyPeonAi::default(),
    // upstream: scripts/world/npcs_special.cpp `AddSC_npcs_special` (the garments arm:
    // the five "Garments of …" priest-quest patients share one AI).
    "npc_garments_of_quests" => world_scripts::garments::GarmentsOfQuestsAi::default(),
    // upstream: scripts/world/npc_professions.cpp `AddSC_npc_professions` (blacksmith + leather
    // specialization trainers).
    "npc_prof_blacksmith" => world_scripts::npc_professions::ProfBlacksmithAi::default(),
    "npc_prof_leather" => world_scripts::npc_professions::ProfLeatherAi::default(),
    // upstream: scripts/world/npcs_special.cpp `AddSC_npcs_special` (the triage arm).
    "npc_redemption_target" => world_scripts::npcs_special::RedemptionTargetAi::default(),
    "npc_the_cleaner" => world_scripts::npcs_special::TheCleanerAi::default(),
    // upstream: npcs_special.cpp `npc_aoe_damage_trigger` (the Void Zone ground hazard) and
    // `npc_advanced_target_dummy` (the Engineering practice dummy).
    "npc_aoe_damage_trigger" => world_scripts::npcs_special::AoeDamageTriggerAi::default(),
    "npc_advanced_target_dummy" => world_scripts::npcs_special::AdvancedTargetDummyAi::default(),
    // upstream: npcs_special.cpp `npc_guardian` (the off-limits-area enforcer casting Death Touch).
    "npc_guardian" => world_scripts::npcs_special::NpcGuardianAi,
    "npc_doctor" => world_scripts::triage::NpcDoctorAi::default(),
    "npc_injured_patient" => world_scripts::triage::NpcInjuredPatientAi::default(),
    // upstream: scripts/kalimdor/desolace.cpp `AddSC_desolace` (the kodo roundup arm,
    // the Thunder Axe captive, the caged goblin).
    "npc_aged_dying_ancient_kodo" => kalimdor::desolace::KodoAi::default(),
    "npc_dalinda_malem" => kalimdor::desolace::DalindaMalemAi,
    "npc_melizza_brimbuzzle" => kalimdor::desolace::MelizzaBrimbuzzleAi::default(),
    "npc_magrami_spectre" => kalimdor::desolace::MagramiSpectreAi::default(),
    // upstream: desolace.cpp `npc_cork_gizeltonAI` / `npc_rigger_gizeltonAI` (the Gizelton
    // Caravan escorts; Cork runs both, Rigger hands its quest-accept to Cork).
    "npc_cork_gizelton" => kalimdor::desolace::CorkGizeltonAi::default(),
    "npc_rigger_gizelton" => kalimdor::desolace::RiggerGizeltonAi,
    // upstream: scripts/kalimdor/the_barrens.cpp `AddSC_the_barrens` (the Theramore
    // captive, the runaway shredder).
    "npc_gilthares" => kalimdor::the_barrens::GiltharesAi,
    "npc_wizzlecranks_shredder" => kalimdor::the_barrens::WizzlecranksShredderAi::default(),
    "npc_taskmaster_fizzule" => kalimdor::the_barrens::TaskmasterFizzuleAi::default(),
    "npc_gallywix" => kalimdor::the_barrens::GallywixAi,
    "npc_venture_co_lookout" => kalimdor::the_barrens::VentureCoLookoutAi,
    "npc_foreman_silixiz" => kalimdor::the_barrens::ForemanSilixizAi,
    // upstream: the_barrens.cpp `AddSC_the_barrens` (Counterattack! — Regthar's wave event).
    "npc_regthar_deathgate" => kalimdor::the_barrens::RegtharDeathgateAi::default(),
    // upstream: the_barrens.cpp `AddSC_the_barrens` (the Affray — Twiggy Flathead's arena).
    "npc_twiggy_flathead" => kalimdor::the_barrens::TwiggyFlatheadAi::default(),
    // upstream: orgrimmar.cpp `AddSC_orgrimmar` (the dragonslayer-buff city captains).
    "npc_high_overlord_saurfang" => kalimdor::orgrimmar::HighOverlordSaurfangAi,
    "npc_overlord_runthalak" => kalimdor::orgrimmar::OverlordRunthalakAi,
    // upstream: scripts/kalimdor/feralas.cpp `AddSC_feralas` (quest 2969 Freedom for
    // All Creatures: the caged darters + the FollowerAI huntress).
    "npc_captured_sprite_darter" => kalimdor::feralas::CapturedSpriteDarterAi::default(),
    "npc_kindal_moonweaver" => kalimdor::feralas::KindalMoonweaverAi::default(),
    // upstream: feralas.cpp `AddSC_feralas` (the OOX rescue robot, the wandering Shay).
    "npc_oox22fe" => kalimdor::feralas::Oox22feAi,
    "npc_shay_leafrunner" => kalimdor::feralas::ShayLeafrunnerAi::default(),
    // upstream: vmangos feralas.cpp `AddSC_feralas` (the Screecher Spirit talk-credit gossip and
    // the three Ruins-of-Isildien mini-bosses with Griniblix's commentary; cmangos inert/missing).
    "npc_screecher_spirit" => kalimdor::feralas::ScreecherSpiritAi,
    "boss_mushgog" => kalimdor::feralas::MushgogAi::default(),
    "boss_therazza" => kalimdor::feralas::TheRazzaAi::default(),
    "boss_skarrtheunbreakable" => kalimdor::feralas::SkarrTheUnbreakableAi::default(),
    // upstream: thousand_needles.cpp `AddSC_thousand_needles` (three ambushed escorts).
    "npc_kanati" => kalimdor::thousand_needles::KanatiAi,
    "npc_lakota_windsong" => kalimdor::thousand_needles::LakotaWindsongAi,
    "npc_paoka_swiftmountain" => kalimdor::thousand_needles::PaokaSwiftmountainAi,
    "npc_plucky_johnson" => kalimdor::thousand_needles::PluckyJohnsonAi::default(),
    // upstream: vmangos thousand_needles.cpp `npc_grenka_bloodscreech` (the harpy-wave Test of
    // Endurance challenge boss; cmangos inert/missing).
    "npc_grenka_bloodscreech" => kalimdor::thousand_needles::GrenkaBloodscreechAi::default(),
    // upstream: dustwallow_marsh.cpp `AddSC_dustwallow_marsh` (Morokk's duel, Stinky's
    // escape, Ogron's Reethe interrogation).
    "npc_morokk" => kalimdor::dustwallow_marsh::MorokkAi::default(),
    "npc_stinky_ignatz" => kalimdor::dustwallow_marsh::StinkyIgnatzAi::default(),
    "npc_ogron" => kalimdor::dustwallow_marsh::OgronAi::default(),
    "npc_private_hendel" => kalimdor::dustwallow_marsh::PrivateHendelAi::default(),
    // upstream: dustwallow_marsh.cpp `AddSC_dustwallow_marsh` (Szigeti's sparring exhibition).
    "npc_theramore_spar_controller" => kalimdor::dustwallow_marsh::TheramoreSparAi::default(),
    // upstream: vmangos dustwallow_marsh.cpp `npc_lady_jaina_proudmoore` (her combat AI + the
    // "Jaina's Autograph" gossip for quest 558; cmangos inert/missing).
    "npc_lady_jaina_proudmoore" => kalimdor::dustwallow_marsh::LadyJainaProudmooreAi::default(),
    // upstream: stonetalon_mountains.cpp `AddSC_stonetalon_mountains` (Protect Kaya).
    "npc_kaya" => kalimdor::stonetalon_mountains::KayaAi,
    // upstream: tanaris.cpp `AddSC_tanaris` (Aquementas, the OOX-17 rescue robot, Tooga the tortoise).
    "mob_aquementas" => kalimdor::tanaris::AquementasAi::default(),
    "npc_oox17tn" => kalimdor::tanaris::Oox17tnAi,
    "npc_tooga" => kalimdor::tanaris::ToogaAi::default(),
    // upstream: felwood.cpp `AddSC_felwood` (Arei, the Ancient Spirit escort; the kitten).
    "npc_arei" => kalimdor::felwood::AreiAi::default(),
    "npc_kitten" => kalimdor::felwood::KittenAi::default(),
    // upstream: felwood.cpp `npc_captured_arkonarin` (the caged night elf walked out of Jaedenar
    // for "Rescue From Jaedenar" 5203).
    "npc_captured_arkonarin" => kalimdor::felwood::CapturedArkonarinAi::default(),
    // upstream: vmangos felwood.cpp `AddSC_felwood` (the two Cenarion-beacon ooze tappers,
    // despawned by their capture jars; cmangos inert/missing).
    "npc_cursed_ooze" => kalimdor::felwood::CursedOozeAi::cursed(),
    "npc_tainted_ooze" => kalimdor::felwood::CursedOozeAi::tainted(),
    // upstream: teldrassil.cpp `AddSC_teldrassil` (Mist, the tiger led home).
    "npc_mist" => kalimdor::teldrassil::MistAi::default(),
    // upstream: winterspring.cpp `AddSC_winterspring` (Ranshalla, the altar cinematic).
    "npc_ranshalla" => kalimdor::winterspring::RanshallaAi::default(),
    // upstream: vmangos winterspring.cpp `AddSC_winterspring` (Umi's Mechanical Yeti companion,
    // dismissed by Unsummon Yeti 17163; cmangos inert/missing).
    "npc_umi_yeti" => kalimdor::winterspring::UmiYetiAi,
    // upstream: winterspring.cpp `AddSC_winterspring` (Artorius — Stave of the Ancients demon).
    "npc_artorius" => kalimdor::winterspring::ArtoriusAi::default(),
    // upstream: silithus.cpp `AddSC_silithus` (Solenor/Nelson — Stave of the Ancients demon).
    "npc_solenor" => kalimdor::silithus::SolenorAi::default(),
    // upstream: silithus.cpp `npc_anachronos_the_ancient` (A Pawn on the Eternal Board cinematic).
    "npc_anachronos_the_ancient" => kalimdor::silithus::AnachronosTheAncientAi::default(),
    // upstream: moonglade.cpp `AddSC_moonglade` (The Nightmare Manifests — Remulos + Eranikus).
    "npc_keeper_remulos" => kalimdor::moonglade::RemulosAi::default(),
    "boss_eranikus" => kalimdor::moonglade::EranikusAi::default(),
    // upstream: ungoro_crater.cpp `AddSC_ungoro_crater` (A-Me 01 escort, Ringo follower).
    "npc_ame01" => kalimdor::ungoro_crater::Ame01Ai,
    "npc_ringo" => kalimdor::ungoro_crater::RingoAi::default(),
    // upstream: vmangos ungoro_crater.cpp `AddSC_ungoro_crater` (the captured felwood ooze that
    // hunts and merges into a Primal Ooze; cmangos inert/missing).
    "mob_captured_felwood_ooze" => kalimdor::ungoro_crater::CapturedFelwoodOozeAi::default(),
    // upstream: ungoro_crater.cpp `AddSC_ungoro_crater` (Simone — Stave of the Ancients demon).
    "npc_simone_the_inconspicuous" => kalimdor::ungoro_crater::SimoneAi::default(),
    // upstream: kalimdor/razorfen_downs/razorfen_downs.cpp (the Belnistrasz idol-room ritual escort).
    "npc_belnistrasz" => kalimdor::razorfen_downs::BelnistraszAi::default(),
    // upstream: kalimdor/razorfen_kraul/razorfen_kraul.cpp (the Willix the Importer escort, quest 1144).
    "npc_willix_the_importer" => kalimdor::razorfen_kraul::WillixAi,
    // upstream: kalimdor/razorfen_kraul/razorfen_kraul.cpp (the Snufflenose Gopher tuber-digging pet).
    "npc_snufflenose_gopher" => kalimdor::razorfen_kraul::SnufflenoseGopherAi::default(),
    // upstream: kalimdor/wailing_caverns/wailing_cavernsScripts.cpp (the Naralex awakening escort).
    "npc_disciple_of_naralex" => kalimdor::wailing_caverns::DiscipleOfNaralexAi::default(),
    // upstream: kalimdor/dire_maul/dire_maul.cpp `npc_warlock_mount_ritual` — the Dreadsteed
    // ritual mob, driving the demon-wave timeline.
    "npc_warlock_mount_ritual" => kalimdor::dire_maul::WarlockMountRitualAi::default(),
    // upstream: eastern_kingdoms/silverpine_forest.cpp (the Erland escort, the Faerleia ambush).
    "npc_deathstalker_erland" => eastern_kingdoms::silverpine_forest::DeathstalkerErlandAi,
    "npc_deathstalker_faerleia" => eastern_kingdoms::silverpine_forest::FaerleiaAi::default(),
    // upstream: eastern_kingdoms/hinterlands.cpp (OOX-09/HL robot, Rinji the troll).
    "npc_00x09hl" => eastern_kingdoms::hinterlands::Oox09hlAi::default(),
    "npc_rinji" => eastern_kingdoms::hinterlands::RinjiAi::default(),
    // upstream: eastern_kingdoms/swamp_of_sorrows.cpp (Galen's escape).
    "npc_galen_goodward" => eastern_kingdoms::swamp_of_sorrows::GalenGoodwardAi::default(),
    // upstream: eastern_kingdoms/arathi_highlands.cpp (Phizzlethorpe dig, Kinelory infiltration).
    "npc_professor_phizzlethorpe" => eastern_kingdoms::arathi_highlands::PhizzlethorpeAi,
    "npc_kinelory" => eastern_kingdoms::arathi_highlands::KineloryAi,
    // upstream: eastern_kingdoms/wetlands.cpp (Tapoke Slim Jahn, the Missing Diplomat chase;
    // Mikhail is the quest giver that starts Slim's escort).
    "npc_tapoke_slim_jahn" => eastern_kingdoms::wetlands::TapokeSlimJahnAi::default(),
    "npc_mikhail" => eastern_kingdoms::wetlands::MikhailAi,
    // upstream: eastern_kingdoms/redridge_mountains.cpp (Corporal Keeshan, Missing in Action).
    "npc_corporal_keeshan" => eastern_kingdoms::redridge_mountains::CorporalKeeshanAi,
    // upstream: loch_modan.cpp `AddSC_loch_modan` (Miran's Protecting the Shipment escort).
    "npc_miran" => eastern_kingdoms::loch_modan::MiranAi::default(),
    // upstream: burning_steppes.cpp `AddSC_burning_steppes` (Klinfran challenge, Grark's march).
    "npc_klinfran" => eastern_kingdoms::burning_steppes::KlinfranAi::default(),
    "npc_grark_lorkrub" => eastern_kingdoms::burning_steppes::GrarkLorkrubAi::default(),
    // upstream: stormwind_city.cpp `AddSC_stormwind_city` (the Bartleby / Dashel brawls and
    // the Great Masquerade: Squire Rowe's signal → Marshal Windsor's march on the Keep).
    "npc_bartleby" => eastern_kingdoms::stormwind_city::BartlebyAi,
    "npc_dashel_stonefist" => eastern_kingdoms::stormwind_city::DashelStonefistAi::default(),
    "npc_squire_rowe" => eastern_kingdoms::stormwind_city::SquireRoweAi::default(),
    "npc_reginald_windsor" => eastern_kingdoms::stormwind_city::ReginaldWindsorAi::default(),
    "npc_major_mattingly" => eastern_kingdoms::stormwind_city::MajorMattinglyAi,
    "npc_field_marshal_afrasiabi" => eastern_kingdoms::stormwind_city::FieldMarshalAfrasiabiAi,
    "npc_lady_katrana_prestor" => eastern_kingdoms::stormwind_city::LadyKatranaPrestorAi,
    // upstream: stranglethorn_vale.cpp `AddSC_stranglethorn_vale` (Yenniku — has a ScriptName).
    "mob_yenniku" => eastern_kingdoms::stranglethorn_vale::YennikuAi::default(),
    // upstream: tirisfal_glades.cpp `AddSC_tirisfal_glades` (Calvin Montague's brawl).
    "npc_calvin_montague" => eastern_kingdoms::tirisfal_glades::CalvinMontagueAi::default(),
    // upstream: westfall.cpp `AddSC_westfall` (Daphne Stilwell's wave-defense escort and the
    // Defias Traitor's escort to the Moonbrook hideout).
    "npc_daphne_stilwell" => eastern_kingdoms::westfall::DaphneStilwellAi::default(),
    "npc_defias_traitor" => eastern_kingdoms::westfall::DefiasTraitorAi,
    "npc_foreman_klaven_mortwake" => eastern_kingdoms::westfall::ForemanKlavenMortwakeAi,
    // upstream: vmangos arathi_highlands.cpp `npc_shakes_o_breen` (Death From Below — the paused
    // escort + three timed naga waves). cmangos inert/missing.
    "npc_shakes_o_breen" => eastern_kingdoms::arathi_highlands::ShakesOBreenAi::default(),
    // upstream: vmangos duskwood.cpp `commander_felstrom` (the low-health self-resurrect).
    // cmangos inert/missing.
    "commander_felstrom" => eastern_kingdoms::duskwood::CommanderFelstromAi::default(),
    // upstream: vmangos searing_gorge.cpp `npc_obsidion` / `npc_dying_archaeologist` (Rise,
    // Obsidion! — the staged graveside monologue into the Lathoric reveal). cmangos inert/missing.
    "npc_obsidion" => eastern_kingdoms::searing_gorge::ObsidionAi::default(),
    "npc_dying_archaeologist" => eastern_kingdoms::searing_gorge::DyingArchaeologistAi,
    // upstream: searing_gorge.cpp `npc_dorius_stonetender` (the Slag Pit prisoner escorted out for
    // "Suntara Stones" 3367, shot down by a Dark Iron Marksman at the end).
    "npc_dorius_stonetender" => eastern_kingdoms::searing_gorge::DoriusStonetenderAi,
    // upstream: vmangos stranglethorn_vale.cpp `npc_pats_hellfire_guy` (the cosmetic fel-flame
    // prop). cmangos inert/missing.
    "npc_pats_hellfire_guy" => eastern_kingdoms::stranglethorn_vale::PatsHellfireGuyAi::default(),
    // upstream: vmangos undercity.cpp `npc_lady_sylvanas_windrunner` (the Banshee Queen's ranged
    // rotation + Fade reposition). cmangos inert/missing.
    "npc_lady_sylvanas_windrunner"
        => eastern_kingdoms::undercity::LadySylvanasWindrunnerAi::default(),
    // upstream: vmangos western_plaguelands.cpp `npc_highprotectorlorik` (the Tarren Mill paladin
    // defender). cmangos inert/missing.
    "npc_highprotectorlorik"
        => eastern_kingdoms::western_plaguelands::HighProtectorLorikAi::default(),
    // upstream: western_plaguelands.cpp `AddSC_western_plaguelands` (the Scourge cauldrons and
    // the Taelan Fordring death event: Taelan + Isillien + Tirion).
    "npc_the_scourge_cauldron" => eastern_kingdoms::western_plaguelands::ScourgeCauldronAi,
    "npc_taelan_fordring" => eastern_kingdoms::western_plaguelands::TaelanFordringAi::default(),
    "npc_isillien" => eastern_kingdoms::western_plaguelands::IsillienAi::default(),
    "npc_tirion_fordring" => eastern_kingdoms::western_plaguelands::TirionFordringAi::default(),
    // upstream: eastern_plaguelands.cpp `AddSC_eastern_plaguelands` (Eris Havenfire's
    // "Balance of Light and Shadow" wave-defense).
    "npc_eris_havenfire" => eastern_kingdoms::eastern_plaguelands::ErisHavenfireAi::default(),
    // upstream: boss_kazzak.cpp `AddSC_boss_kazzakAI` (the Blasted Lands open-world demon).
    "boss_kazzak" => eastern_kingdoms::boss_kazzak::KazzakAi::default(),
    // upstream: boss_onyxia.cpp `AddSC_boss_onyxia` (the three-phase flight dragon of map 249).
    "boss_onyxia" => kalimdor::boss_onyxia::BossOnyxiaAi::default(),
    // upstream: boss_azuregos.cpp `AddSC_boss_azuregos` (the Azshara blue-dragon world boss).
    "boss_azuregos" => kalimdor::boss_azuregos::AzuregosAi::default(),
    // upstream: world/bosses_emerald_dragons.cpp `AddSC_bosses_emerald_dragons` (the green dragons).
    "boss_ysondre" => world_scripts::bosses_emerald_dragons::YsondreAi::default(),
    "boss_emeriss" => world_scripts::bosses_emerald_dragons::EmerissAi::default(),
    "boss_taerar" => world_scripts::bosses_emerald_dragons::TaerarAi::default(),
    "boss_lethon" => world_scripts::bosses_emerald_dragons::LethonAi::default(),
    // upstream: eastern_kingdoms/blackrock_spire/boss_overlord_wyrmthalak.cpp.
    "boss_overlord_wyrmthalak" => eastern_kingdoms::blackrock_spire::WyrmthalakAi::default(),
    // upstream: eastern_kingdoms/blackrock_spire/boss_gyth.cpp.
    "boss_gyth" => eastern_kingdoms::blackrock_spire::GythAi::default(),
    // upstream: eastern_kingdoms/blackrock_spire/boss_pyroguard_emberseer.cpp.
    "boss_pyroguard_emberseer" => eastern_kingdoms::blackrock_spire::EmberseerAi::default(),
    // upstream: eastern_kingdoms/blackrock_spire/instance_blackrock_spire.cpp npc_rookery_hatcher.
    "npc_rookery_hatcher" => eastern_kingdoms::blackrock_spire::RookeryHatcherAi::default(),
    // upstream: eastern_kingdoms/shadowfang_keep/shadowfang_keep.cpp (boss_arugal).
    "boss_arugal" => eastern_kingdoms::shadowfang_keep::ArugalAi::default(),
    // upstream: eastern_kingdoms/shadowfang_keep/shadowfang_keep.cpp mob_arugal_voidwalker.
    "mob_arugal_voidwalker" => eastern_kingdoms::shadowfang_keep::VoidwalkerAi::default(),
    // upstream: shadowfang_keep.cpp npc_shadowfang_prisoner (Sorcerer Ashcrombe + Deathstalker
    // Adamant — the courtyard-door escort).
    "npc_shadowfang_prisoner" => eastern_kingdoms::shadowfang_keep::SfkPrisonerAi::default(),
    // upstream: shadowfang_keep.cpp npc_deathstalker_vincent (the unkillable intro NPC).
    "npc_deathstalker_vincent" => eastern_kingdoms::shadowfang_keep::VincentAi::default(),
    // upstream: temple_of_ahnqiraj/mob_anubisath_sentinel.cpp npc_anubisath_defender (AQ40 trash).
    "mob_anubisath_defender" => kalimdor::temple_of_ahnqiraj::AnubisathDefenderAi::default(),
    // upstream: temple_of_ahnqiraj/mob_anubisath_sentinel.cpp npc_anubisath_sentinel (the
    // ability-sharing pack of five).
    "mob_anubisath_sentinel" => kalimdor::temple_of_ahnqiraj::AnubisathSentinelAi::default(),
    // upstream: eastern_kingdoms/blackrock_depths/ (the standalone BRD bosses).
    "boss_high_interrogator_gerstahn" => eastern_kingdoms::blackrock_depths::GerstahnAi::default(),
    "boss_general_angerforge" => eastern_kingdoms::blackrock_depths::AngerforgeAi::default(),
    "boss_ambassador_flamelash" => eastern_kingdoms::blackrock_depths::FlamelashAi::default(),
    "boss_emperor_dagran_thaurissan" => eastern_kingdoms::blackrock_depths::DagranAi::default(),
    "boss_moira_bronzebeard" => eastern_kingdoms::blackrock_depths::MoiraAi::default(),
    // upstream: blackrock_depths.cpp boss_doomrel (the Tomb of the Seven challenge gossip).
    "boss_doomrel" => eastern_kingdoms::blackrock_depths::DoomrelAi,
    // upstream: blackrock_depths.cpp boss_plugger_spazzring (the Grim Guzzler barkeep).
    "boss_plugger_spazzring" => eastern_kingdoms::blackrock_depths::PluggerAi::default(),
    // upstream: blackrock_depths.cpp npc_phalanx (the door guard, woken on Plugger's death).
    "npc_phalanx" => eastern_kingdoms::blackrock_depths::PhalanxAi::default(),
    // upstream: blackrock_depths.cpp npc_ironhand_guardian (the Iron Hall flamethrower statues).
    "npc_ironhand_guardian" => eastern_kingdoms::blackrock_depths::IronhandGuardianAi::default(),
    // upstream: blackrock_depths.cpp npc_grimstone (the Ring of Law arena master of ceremonies).
    "npc_grimstone" => eastern_kingdoms::blackrock_depths::GrimstoneAi::default(),
    // upstream: blackrock_depths.cpp npc_marshal_windsor (the Jail Break escort out of the cells).
    "npc_marshal_windsor" => eastern_kingdoms::blackrock_depths::WindsorAi::default(),
    // upstream: blackrock_depths.cpp npc_dughal_stormwing / npc_tobias_seecher (the freed prisoners).
    "npc_dughal_stormwing" => eastern_kingdoms::blackrock_depths::DughalAi,
    "npc_tobias_seecher" => eastern_kingdoms::blackrock_depths::TobiasAi,
    // upstream: blackrock_depths.cpp npc_rocknot (the Grim Guzzler ale-quest drunkard).
    "npc_rocknot" => eastern_kingdoms::blackrock_depths::RocknotAi::default(),
    // upstream: blackrock_depths.cpp npc_mistress_nagmara (the Potion of Love branch, quest 4201).
    "npc_mistress_nagmara" => eastern_kingdoms::blackrock_depths::NagmaraAi::default(),
    // upstream: blackrock_depths.cpp npc_hurley_blackbreath (the keg-smash brawl boss).
    "npc_hurley_blackbreath" => eastern_kingdoms::blackrock_depths::HurleyAi::default(),
    // upstream: eastern_kingdoms/molten_core/ (the standalone MC bosses).
    "boss_lucifron" => eastern_kingdoms::molten_core::LucifronAi::default(),
    "boss_gehennas" => eastern_kingdoms::molten_core::GehennasAi::default(),
    "boss_magmadar" => eastern_kingdoms::molten_core::MagmadarAi::default(),
    "boss_baron_geddon" => eastern_kingdoms::molten_core::GeddonAi::default(),
    "boss_sulfuron" => eastern_kingdoms::molten_core::SulfuronAi::default(),
    "mob_flamewaker_priest" => eastern_kingdoms::molten_core::FlamewakerPriestAi::default(),
    "boss_shazzrah" => eastern_kingdoms::molten_core::ShazzrahAi::default(),
    "boss_golemagg" => eastern_kingdoms::molten_core::GolemaggAi::default(),
    "mob_core_rager" => eastern_kingdoms::molten_core::CoreRagerAi::default(),
    "boss_garr" => eastern_kingdoms::molten_core::GarrAi::default(),
    "mob_firesworn" => eastern_kingdoms::molten_core::FireswornAi,
    // upstream: eastern_kingdoms/naxxramas/boss_patchwerk.cpp.
    "boss_patchwerk" => eastern_kingdoms::naxxramas::PatchwerkAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_faerlina.cpp.
    "boss_faerlina" => eastern_kingdoms::naxxramas::FaerlinaAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_anubrekhan.cpp.
    "boss_anubrekhan" => eastern_kingdoms::naxxramas::AnubrekhanAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_loatheb.cpp.
    "boss_loatheb" => eastern_kingdoms::naxxramas::LoathebAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_grobbulus.cpp.
    "boss_grobbulus" => eastern_kingdoms::naxxramas::GrobbulusAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_noth.cpp.
    "boss_noth" => eastern_kingdoms::naxxramas::NothAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_maexxna.cpp.
    "boss_maexxna" => eastern_kingdoms::naxxramas::MaexxnaAi,
    // upstream: eastern_kingdoms/naxxramas/boss_gluth.cpp.
    "boss_gluth" => eastern_kingdoms::naxxramas::GluthAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_razuvious.cpp.
    "boss_razuvious" => eastern_kingdoms::naxxramas::RazuviousAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_sapphiron.cpp.
    "boss_sapphiron" => eastern_kingdoms::naxxramas::SapphironAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_thaddius.cpp (Thaddius + his two tesla-coil adds).
    "boss_thaddius" => eastern_kingdoms::naxxramas::ThaddiusAi::default(),
    "boss_stalagg" => eastern_kingdoms::naxxramas::ThaddiusAddAi::stalagg(),
    "boss_feugen" => eastern_kingdoms::naxxramas::ThaddiusAddAi::feugen(),
    // upstream: eastern_kingdoms/naxxramas/boss_four_horsemen.cpp (the four share HorsemanAi).
    "boss_lady_blaumeux" => eastern_kingdoms::naxxramas::HorsemanAi::blaumeux(),
    "boss_alexandros_mograine" => eastern_kingdoms::naxxramas::HorsemanAi::mograine(),
    "boss_thane_korthazz" => eastern_kingdoms::naxxramas::HorsemanAi::korthazz(),
    "boss_sir_zeliek" => eastern_kingdoms::naxxramas::HorsemanAi::zeliek(),
    // upstream: eastern_kingdoms/naxxramas/boss_gothik.cpp (the AI phase spine).
    "boss_gothik" => eastern_kingdoms::naxxramas::GothikAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_kelthuzad.cpp.
    "boss_kelthuzad" => eastern_kingdoms::naxxramas::KelthuzadAi::default(),
    // upstream: eastern_kingdoms/naxxramas/boss_heigan.cpp (the AI dance spine).
    "boss_heigan" => eastern_kingdoms::naxxramas::HeiganAi::default(),
    // upstream: eastern_kingdoms/molten_core/boss_majordomo_executus.cpp.
    "boss_majordomo" => eastern_kingdoms::molten_core::MajordomoAi::default(),
    // upstream: eastern_kingdoms/molten_core/boss_ragnaros.cpp.
    "boss_ragnaros" => eastern_kingdoms::molten_core::RagnarosAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_venoxis.cpp.
    "boss_venoxis" => eastern_kingdoms::zulgurub::VenoxisAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_marli.cpp.
    "boss_marli" => eastern_kingdoms::zulgurub::MarliAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_renataki.cpp.
    "boss_renataki" => eastern_kingdoms::zulgurub::RenatakiAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_jeklik.cpp.
    "boss_jeklik" => eastern_kingdoms::zulgurub::JeklikAi::default(),
    // upstream: zulgurub/boss_jeklik.cpp npc_gurubashi_bat_rider (Jeklik's bat-rider adds).
    "npc_gurubashi_bat_rider" => eastern_kingdoms::zulgurub::BatRiderAi::default(),
    // upstream: zulgurub/zulgurubScripts.cpp npc_soulflayer (ZG trash, randomised loadout).
    "npc_soulflayer" => eastern_kingdoms::zulgurub::SoulflayerAi::default(),
    // upstream: ruins_of_ahnqiraj/boss_ayamiss.cpp npc_hive_zara_larva (Ayamiss's feeder larva).
    "npc_hive_zara_larva" => kalimdor::ruins_of_ahnqiraj::HiveZaraLarvaAi,
    // upstream: naxxramas/boss_kelthuzad.cpp npc_icecrown_guardian (Kel'Thuzad's phase-3 adds).
    "npc_icecrown_guardian" => eastern_kingdoms::naxxramas::IcecrownGuardianAi::default(),
    // upstream: naxxramas/boss_heigan.cpp npc_diseased_maggot (the Heigan-room maggots).
    "npc_diseased_maggot" => eastern_kingdoms::naxxramas::DiseasedMaggotAi::default(),
    // upstream: naxxramas/naxxramas.cpp npc_living_poison (Grobbulus's proximity-bomb blobs).
    "npc_living_poison" => eastern_kingdoms::naxxramas::LivingPoisonAi,
    // upstream: naxxramas/naxxramas.cpp npc_stoneskin_gargoyle (the stone-form hall statues).
    "npc_stoneskin_gargoyle" => eastern_kingdoms::naxxramas::StoneskinGargoyleAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_hakkar.cpp.
    "boss_hakkar" => eastern_kingdoms::zulgurub::HakkarAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_thekal.cpp (the feign-death/resurrect trio).
    "boss_thekal" => eastern_kingdoms::zulgurub::ThekalAi::default(),
    "mob_zealot_lorkhan" => eastern_kingdoms::zulgurub::ZealotAi::lorkhan(),
    "mob_zealot_zath" => eastern_kingdoms::zulgurub::ZealotAi::zath(),
    // upstream: eastern_kingdoms/zulgurub/boss_mandokir.cpp (Bloodlord Mandokir + his raptor Ohgan).
    "boss_mandokir" => eastern_kingdoms::zulgurub::MandokirAi::default(),
    "mob_ohgan" => eastern_kingdoms::zulgurub::OhganAi::default(),
    // upstream: eastern_kingdoms/zulgurub/boss_arlokk.cpp (gong-summoned; her panthers + vanish).
    "boss_arlokk" => eastern_kingdoms::zulgurub::ArlokkAi::default(),
    "npc_zulian_prowler" => eastern_kingdoms::zulgurub::ZulianProwlerAi::default(),
    // upstream: eastern_kingdoms/blackwing_lair/ (the chromatic drake trio).
    "boss_firemaw" => eastern_kingdoms::blackwing_lair::FiremawAi::default(),
    "boss_ebonroc" => eastern_kingdoms::blackwing_lair::EbonrocAi::default(),
    "boss_flamegor" => eastern_kingdoms::blackwing_lair::FlamegorAi::default(),
    "boss_broodlord" => eastern_kingdoms::blackwing_lair::BroodlordAi::default(),
    // upstream: eastern_kingdoms/blackwing_lair/boss_chromaggus.cpp.
    "boss_chromaggus" => eastern_kingdoms::blackwing_lair::ChromaggusAi::default(),
    // upstream: eastern_kingdoms/blackwing_lair/boss_vaelastrasz.cpp.
    "boss_vaelastrasz" => eastern_kingdoms::blackwing_lair::VaelastraszAi::default(),
    // upstream: eastern_kingdoms/blackwing_lair/boss_razorgore.cpp + boss_nefarian.cpp +
    // boss_victor_nefarius.cpp.
    "boss_razorgore" => eastern_kingdoms::blackwing_lair::RazorgoreAi::default(),
    "npc_blackwing_orb" => eastern_kingdoms::blackwing_lair::BlackwingOrbAi,
    "boss_nefarian" => eastern_kingdoms::blackwing_lair::NefarianAi::default(),
    "boss_victor_nefarius" => eastern_kingdoms::blackwing_lair::VictorNefariusAi::default(),
    // Grethok the Controller has no ScriptName upstream or in the DB: pulling him starts the
    // Razorgore egg event via `InstanceBlackwingLair::on_creature_enter_combat` instead.
    // upstream: kalimdor/ruins_of_ahnqiraj/boss_kurinnaxx.cpp.
    "boss_kurinnaxx" => kalimdor::ruins_of_ahnqiraj::KurinnaxxAi::default(),
    "boss_moam" => kalimdor::ruins_of_ahnqiraj::MoamAi::default(),
    // upstream: kalimdor/ruins_of_ahnqiraj/boss_buru.cpp (Buru + his eggs).
    "boss_buru" => kalimdor::ruins_of_ahnqiraj::BuruAi::default(),
    "npc_buru_egg" => kalimdor::ruins_of_ahnqiraj::BuruEggAi,
    // upstream: kalimdor/ruins_of_ahnqiraj/boss_ayamiss.cpp.
    "boss_ayamiss" => kalimdor::ruins_of_ahnqiraj::AyamissAi::default(),
    // upstream: kalimdor/ruins_of_ahnqiraj/boss_ossirian.cpp (Supreme + the crystal-weakness ring).
    "boss_ossirian" => kalimdor::ruins_of_ahnqiraj::OssirianAi::default(),
    // upstream: kalimdor/ruins_of_ahnqiraj/boss_rajaxx.cpp (General Andorov + his Kaldorei guard).
    "npc_general_andorov" => kalimdor::ruins_of_ahnqiraj::AndorovAi::default(),
    "npc_kaldorei_elite" => kalimdor::ruins_of_ahnqiraj::KaldoreiEliteAi::default(),
    // upstream: kalimdor/ruins_of_ahnqiraj/ruins_of_ahnqirajScripts.cpp mob_anubisath_guardian.
    "mob_anubisath_guardian" => kalimdor::ruins_of_ahnqiraj::AnubisathGuardianAi::default(),
    // upstream: eastern_kingdoms/scarlet_monastery/boss_arcanist_doan.cpp.
    "boss_arcanist_doan" => eastern_kingdoms::scarlet_monastery::ArcanistDoanAi::default(),
    "boss_herod" => eastern_kingdoms::scarlet_monastery::HerodAi::default(),
    // upstream: eastern_kingdoms/scarlet_monastery/boss_herod.cpp mob_scarlet_trainee — Herod's
    // death-wave trainees, each charging its script_waypoint corridor path after a short stagger.
    "mob_scarlet_trainee" => eastern_kingdoms::scarlet_monastery::ScarletTraineeAi::default(),
    // upstream: eastern_kingdoms/scarlet_monastery/boss_mograine_and_whitemane.cpp (Cathedral duo).
    "boss_scarlet_commander_mograine" => eastern_kingdoms::scarlet_monastery::MograineAi::default(),
    "boss_high_inquisitor_whitemane" => eastern_kingdoms::scarlet_monastery::WhitemaneAi::default(),
    // upstream: eastern_kingdoms/scholomance/boss_jandice_barov.cpp.
    "boss_jandice_barov" => eastern_kingdoms::scholomance::JandiceBarovAi::default(),
    // upstream: eastern_kingdoms/scholomance/boss_darkmaster_gandling.cpp.
    "boss_darkmaster_gandling" => eastern_kingdoms::scholomance::GandlingAi::default(),
    // upstream: eastern_kingdoms/scholomance/scholomance.cpp (the Spectral Tutor caster trash).
    "npc_spectral_tutor" => eastern_kingdoms::scholomance::SpectralTutorAi::default(),
    // upstream: eastern_kingdoms/stratholme/stratholmeScripts.cpp (the Aurius medallion turn-in).
    "npc_aurius" => eastern_kingdoms::stratholme::AuriusAi,
    // upstream: eastern_kingdoms/sunken_temple/sunken_templeScripts.cpp (Malfurion's temple speech).
    "npc_malfurion_stormrage" => eastern_kingdoms::sunken_temple::MalfurionStormrageAi::default(),
    // upstream: eastern_kingdoms/uldaman/boss_archaedas.cpp (frozen until the altar wakes him).
    "boss_archaedas" => eastern_kingdoms::uldaman::ArchaedasAi::default(),
    // upstream: kalimdor/maraudon/boss_noxxion.cpp.
    "boss_noxxion" => kalimdor::maraudon::NoxxionAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_skeram.cpp.
    "boss_skeram" => kalimdor::temple_of_ahnqiraj::SkeramAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_viscidus.cpp.
    "boss_viscidus" => kalimdor::temple_of_ahnqiraj::ViscidusAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_twinemperors.cpp (Vek'lor + Vek'nilash).
    "boss_veklor" => kalimdor::temple_of_ahnqiraj::VeklorAi::default(),
    "boss_veknilash" => kalimdor::temple_of_ahnqiraj::VeknilashAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_cthun.cpp (phase 1 — the Eye of C'Thun; phase 2 —
    // the C'Thun body + the giant claw tentacle).
    "boss_eye_of_cthun" => kalimdor::temple_of_ahnqiraj::EyeOfCthunAi::default(),
    "boss_cthun" => kalimdor::temple_of_ahnqiraj::CthunBodyAi::default(),
    "mob_giant_claw_tentacle" => kalimdor::temple_of_ahnqiraj::GiantClawTentacleAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_ouro.cpp (the worm, its spawner, the dirt mounds).
    "boss_ouro" => kalimdor::temple_of_ahnqiraj::OuroAi::default(),
    "npc_ouro_spawner" => kalimdor::temple_of_ahnqiraj::OuroSpawnerAi::default(),
    "npc_ouro_mound" => kalimdor::temple_of_ahnqiraj::DirtMoundAi::default(),
    "npc_ouro_scarab" => kalimdor::temple_of_ahnqiraj::OuroScarabAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_huhuran.cpp.
    "boss_huhuran" => kalimdor::temple_of_ahnqiraj::HuhuranAi::default(),
    "boss_sartura" => kalimdor::temple_of_ahnqiraj::SarturaAi::default(),
    // upstream: kalimdor/temple_of_ahnqiraj/boss_bug_trio.cpp (Lord Kri / Vem / Princess Yauj).
    "boss_kri" => kalimdor::temple_of_ahnqiraj::KriAi::default(),
    "boss_vem" => kalimdor::temple_of_ahnqiraj::VemAi::default(),
    "boss_yauj" => kalimdor::temple_of_ahnqiraj::YaujAi::default(),
    "boss_fankriss" => kalimdor::temple_of_ahnqiraj::FankrissAi::default(),
    // upstream: eastern_kingdoms/stratholme/ (standalone bosses).
    "boss_maleki_the_pallid" => eastern_kingdoms::stratholme::MalekiAi::default(),
    "boss_cannon_master_willey" => eastern_kingdoms::stratholme::WilleyAi::default(),
    // upstream: eastern_kingdoms/stratholme/boss_dathrohan_balnazzar.cpp (the dreadlord reveal).
    "boss_dathrohan_balnazzar" => eastern_kingdoms::stratholme::BalnazzarAi::default(),
    // upstream: eastern_kingdoms/stratholme/boss_baroness_anastari.cpp (the banshee's Possess).
    "boss_baroness_anastari" => eastern_kingdoms::stratholme::AnastariAi::default(),
    // upstream: eastern_kingdoms/stratholme/stratholmeScripts.cpp mobs_spectral_ghostly_citizen.
    "mobs_spectral_ghostly_citizen" => eastern_kingdoms::stratholme::GhostlyCitizenAi::default(),
    // upstream: eastern_kingdoms/stratholme/stratholmeScripts.cpp mob_restless_soul.
    "mob_restless_soul" => eastern_kingdoms::stratholme::RestlessSoulAi::default(),
    // upstream: eastern_kingdoms/deadmines/boss_mr_smite.cpp (the three-weapon-phase first mate).
    "boss_mr_smite" => eastern_kingdoms::deadmines::MrSmiteAi::default(),
    // upstream: kalimdor/zulfarrak/boss_zumrah.cpp (the neutral-until-near shadow priest).
    "boss_zumrah" => kalimdor::zulfarrak::ZumrahAi::default(),
    // upstream: eastern_kingdoms/gnomeregan/boss_thermaplugg.cpp (the gnome-face bomb event).
    "boss_thermaplugg" => eastern_kingdoms::gnomeregan::ThermapluggAi::default(),
    // upstream: eastern_kingdoms/gnomeregan/gnomeregan.cpp (the Kernobee escort, quest 2904).
    "npc_kernobee" => eastern_kingdoms::gnomeregan::KernobeeAi::default(),
    // upstream: gnomeregan/gnomeregan.cpp npc_blastmaster_emi_shortfuse (the cave-in event).
    "npc_blastmaster_emi_shortfuse" => eastern_kingdoms::gnomeregan::BlastmasterEmiAi::default(),
    "npc_spirit_shade" => world_scripts::bosses_emerald_dragons::SpiritShadeAi::default(),
    // upstream: world/war_effort.cpp `AddSC_war_effort` (the AQ resource collectors + colossi).
    "npc_war_effort" => world_scripts::war_effort::WarEffortAi,
    "npc_silithus_boss" => world_scripts::war_effort::SilithusBossAi,
    // upstream: world/scourge_invasion.cpp `AddSC_scourge_invasion` (the necropolis death-bolt
    // chain: a dying shard's communique relayed relay → proxy → health destroys the necropolis).
    "scourge_invasion_necropolis" => world_scripts::scourge_invasion::NecropolisAi,
    "scourge_invasion_mouth" => world_scripts::scourge_invasion::MouthAi::default(),
    "scourge_invasion_necropolis_relay" => world_scripts::scourge_invasion::NecropolisRelayAi,
    "scourge_invasion_necropolis_proxy" => world_scripts::scourge_invasion::NecropolisProxyAi,
    "scourge_invasion_necropolis_health" => world_scripts::scourge_invasion::NecropolisHealthAi::default(),
    "scourge_invasion_necrotic_shard" => world_scripts::scourge_invasion::NecroticShardAi::default(),
    "scourge_invasion_cultist_engineer" => world_scripts::scourge_invasion::CultistEngineerAi::default(),
    "scourge_invasion_minion" => world_scripts::scourge_invasion::ScourgeMinionAi::default(),
    "npc_pallid_horror" => world_scripts::scourge_invasion::PallidHorrorAi::default(),
    // upstream: scripts/battlegrounds/battlegrounds.cpp `npc_spirit_guide` — the Spirit Heal
    // channel visual; the battleground framework owns the mass-resurrection itself.
    "npc_spirit_guide" => world_scripts::battlegrounds::SpiritGuideAi,
}
creatures_by_entry {
    // upstream: eastern_kingdoms/blackrock_spire/instance_blackrock_spire.cpp
    // `AreaTrigger_at_blackrock_spire` (AREATRIGGER_BEAST_AGGRO) — The Beast (10430, no ScriptName,
    // combat kit stays EventAI) leaves his lair onto his creature_movement_template patrol on the
    // instance's cue.
    10_430 => eastern_kingdoms::blackrock_spire::TheBeastAi,
    // upstream (vmangos): mulgore.cpp `npc_plains_vision` — the Voice of the Wind guide spirit
    // (2983, no ScriptName) walking its creature_movement_template path. cmangos inert/missing.
    2_983 => kalimdor::mulgore::PlainsVisionAi::default(),
    // upstream (vmangos): darkshore.cpp `npc_terenthis` — dedup-guards the DB quest-end escort
    // spawns for his chain (3693, no ScriptName). cmangos inert/missing.
    3_693 => kalimdor::darkshore::TerenthisAi,
    // upstream (vmangos): eastern_plaguelands.cpp `npc_demetria` — the roaming Scarlet shadow
    // priest (12339, no ScriptName). cmangos inert/missing.
    12_339 => eastern_kingdoms::eastern_plaguelands::DemetriaAi::default(),
    // upstream (vmangos): duskwood.cpp `npc_sirra_vonindiAI` / `npc_stitchesAI` — the Stitches
    // march (quest 401 turn-in looses Stitches 412, who walks his DB path; the Town Crier 468
    // narrates). None carry a ScriptName in classic-db — bind by entry. cmangos inert/missing;
    // the event is blizzlike.
    268 => eastern_kingdoms::duskwood::SirraVonIndiAi::default(),
    412 => eastern_kingdoms::duskwood::StitchesAi::default(),
    468 => eastern_kingdoms::duskwood::DarkshireTownCrierAi,
    // upstream (vmangos): eastern_plaguelands.cpp — a Scarlet Trooper (12352) summoned into
    // Demetria's honour guard slots itself into her formation. cmangos inert/missing.
    12_352 => eastern_kingdoms::eastern_plaguelands::ScarletTrooperAi,
    // upstream (vmangos): eastern_plaguelands.cpp `go_darrowshire_trigger` — the Battle of
    // Darrowshire (quest 5721) wave orchestration, ported as a hidden controller creature (the
    // Betrayer 10947, unspawned in the DB) the trigger gameobject summons. cmangos inert/missing.
    10_947 => eastern_kingdoms::battle_of_darrowshire::DarrowshireControllerAi::default(),
    // upstream (vmangos): eastern_plaguelands.cpp `npc_joseph_redpath` — the victory NPC + Pamela
    // reunion (gossip 3861, kill credit on 10936). cmangos inert/missing.
    10_936 => eastern_kingdoms::battle_of_darrowshire::JosephRedpathAi::default(),
    // upstream (vmangos): silithus.cpp Silithus content with no ScriptName in classic-db — bind by
    // entry. (cmangos inert/missing.)
    15_183 => kalimdor::silithus::GeologistLarksbaneAi::default(), // npc_Geologist_Larksbane (The Calling)
    14_862 => kalimdor::silithus::EmissaryRomankhanAi::default(),  // npc_Emissary_Romankhan (rare)
    15_612 => kalimdor::silithus::KrugSkullsplitAi::default(),     // npc_Krug_SkullSplit (Field Duty host)
    15_613 => kalimdor::silithus::MerokAi::default(),              // npc_Merok (camp shaman healer)
    15_615 => kalimdor::silithus::ShaiAi::default(),               // npc_Shai (camp priestess healer)
    15_620 => kalimdor::silithus::HiveRegalHunterKillerAi::default(), // mob_HiveRegal_HunterKiller
    // upstream (vmangos): the Thunderfury finale — Prince Thunderaan's passive reveal + the
    // Tendrils-of-Air threat wipe. The summon (quest 7786 turn-in) and combat casts are already
    // data-driven; this native script (entry 14435, no ScriptName) adds only what CMaNGOS omits.
    14_435 => kalimdor::silithus::PrinceThunderaanAi::default(), // npc Prince Thunderaan (reveal + aggro roulette)
    // upstream: stranglethorn_vale.cpp `mob_colonel_kurzen` — classic-db ships entry 813 with
    // no ScriptName, so bind by entry.
    813 => eastern_kingdoms::stranglethorn_vale::ColonelKurzenAi::default(),
    // upstream (vmangos): stranglethorn_vale.cpp `npc_witch_doctor_unbagwa` — the Stranglethorn
    // Fever (quest 349) gorilla-wave defence. Entry 1449 ships with no ScriptName, so bind by entry.
    // Ported from vmangos because CMaNGOS has no script for this vanilla event.
    1_449 => eastern_kingdoms::stranglethorn_vale::WitchDoctorUnbagwaAi::default(),
    // Custom feature (no upstream): Molthor (14875, no ScriptName) grants the Spirit of Zandalar
    // world buff zone-wide on the Heart of Hakkar turn-in.
    14_875 => eastern_kingdoms::stranglethorn_vale::MolthorAi,
    // upstream: blackrock_depths/boss_ambassador_flamelash.cpp NPC_BURNING_SPIRIT — entry 9178
    // ships with no ScriptName (the boss drives it in C++), so bind the spirit AI by entry.
    9_178 => eastern_kingdoms::blackrock_depths::BurningSpiritAi::default(),
    // upstream: eastern_kingdoms/stratholme/stratholme.cpp `instance_stratholme::Update` — the
    // gauntlet gate-trap player/pet proximity scan, carried by the invisible Stratholme Trigger
    // (14646, no ScriptName) the instance parks on each trap square.
    14_646 => eastern_kingdoms::stratholme::GateTrapWatcher::default(),
    // upstream: blackrock_depths.cpp the Blackbreath Cronies that storm in with Hurley (no scriptname
    // — they are summoned + DB-linked, so bind by entry).
    9_541 => eastern_kingdoms::blackrock_depths::BlackbreathCronyAi::default(),
    // upstream: temple_of_ahnqiraj/boss_viscidus.cpp NPC_GLOB_OF_VISCIDUS — entry 15667 has no
    // ScriptName (the boss drives it in C++); bind the glob's crawl-home AI by entry.
    15_667 => kalimdor::temple_of_ahnqiraj::GlobOfViscidusAi,
    // upstream: naxxramas/boss_gluth.cpp NPC_ZOMBIE_CHOW — entry 16360 has no ScriptName (the trigger
    // spells drive it in C++); bind the chow's shamble-to-Gluth AI by entry.
    16_360 => eastern_kingdoms::naxxramas::ZombieChowAi,
    // upstream: naxxramas/boss_maexxna.cpp npc_web_wrap (16486 — the freeable Web Wrap NPC).
    16_486 => eastern_kingdoms::naxxramas::WebWrapAi::default(),
    // upstream (vmangos): npcs_special.cpp npc_sickly_critter — the Un'Goro "Curing the Sick"
    // critters (12298 Sickly Deer / 12296 Sickly Gazelle, no ScriptName). cmangos inert/missing.
    12_298 => world_scripts::npcs_special_vmangos::SicklyCritterAi::default(),
    12_296 => world_scripts::npcs_special_vmangos::SicklyCritterAi::default(),
    // upstream (vmangos): npcs_special.cpp npc_kwee_peddlefeet — the Love-is-in-the-Air gift goblin
    // (16075). /kiss → Smitten. cmangos inert/missing.
    16_075 => world_scripts::npcs_special_vmangos::KweePeddlefeetAi,
    // upstream (vmangos): npcs_special.cpp npc_oozeling_jubjub — the Dark Iron Ale pet (8257 Oozeling
    // / 15429 Disgusting Oozeling). cmangos inert/missing.
    8_257 => world_scripts::npcs_special_vmangos::OozelingJubjubAi::default(),
    15_429 => world_scripts::npcs_special_vmangos::OozelingJubjubAi::default(),
    // upstream (vmangos): npcs_special.cpp npc_riggle_bassbait — the Stranglethorn Fishing
    // Extravaganza host (15077): event-gated questgiver + zone yells + Master Angler (8193) winner.
    // cmangos inert/missing.
    15_077 => world_scripts::npcs_special_vmangos::RiggleBassbaitAi::default(),
    // upstream (vmangos): npcs_special.cpp npc_shahram — the Talisman of Binding Shard guardian
    // (10718) casting one random debuff + buff then despawning. cmangos inert/missing.
    10_718 => world_scripts::npcs_special_vmangos::ShahramAi::default(),
    // upstream (vmangos): npcs_special.cpp npc_target_dummy — the basic (2673) and Masterwork (12426)
    // Engineering dummies (Advanced 2674 is npcs_special::AdvancedTargetDummyAi). cmangos inert/missing.
    2_673 => world_scripts::npcs_special_vmangos::TargetDummyAi::basic(),
    12_426 => world_scripts::npcs_special_vmangos::TargetDummyAi::master(),
    // upstream (vmangos): spells/spell_item.cpp `ReleaseUmisYetiScript::OnSummon` — Umi's Mechanical
    // Yeti (10980), summoned by spell 17166, roars and follows the area's quest NPC. Bound as the
    // summon's own AI. cmangos inert/missing.
    10_980 => world_scripts::spell_item_vmangos::UmisYeti,
    // upstream (vmangos): the_barrens.cpp `npc_pollyAI` — Polly (7167) ships with no ScriptName, so
    // bind her one-shot squawk by entry.
    7_167 => kalimdor::the_barrens::PollyAi::default(),
    // upstream: uldaman/instance_uldaman.cpp — the Stone Keepers (4857, no ScriptName; EventAI
    // keeps their Trample/Self Destruct) carry the awaken half of the instance's `Update` here,
    // notified by the map's 5 s pulse.
    4_857 => eastern_kingdoms::uldaman::StoneKeeperAi::default(),
    // upstream (vmangos): the_barrens.cpp `npc_mission_possible_but_not_probableAI` — the Mutated
    // Venture Co. Drone (7310, Garrote/Ambush → Juggler Vein Rupture) and the Venture Co. Patroller
    // (7308, Rupture → Lung Puncture). Both ship with no ScriptName, so bind the counters by entry.
    7_310 => kalimdor::the_barrens::MutatedVentureCoDroneAi,
    7_308 => kalimdor::the_barrens::VentureCoPatrollerAi,
    // upstream (vmangos): the_barrens.cpp `npc_sarilus_foulborneAI` — Sarilus (3986, no ScriptName)
    // summons his elementals and frostbolts; bind by entry.
    3_986 => kalimdor::the_barrens::SarilusFoulborneAi::default(),
    // upstream (vmangos): stonetalon_mountains.cpp `npc_piznikAI` — Piznik (4276, no ScriptName)
    // runs Gerenzo's Orders' three-wave defence; bind by entry.
    4_276 => kalimdor::stonetalon_mountains::PiznikAi::default(),
    // upstream (vmangos): teldrassil.cpp `QuestComplete_npc_treshala_fallowbrook` — Treshala (4521,
    // no ScriptName) cries on the Mortality Wanes turn-in; bind by entry.
    4_521 => kalimdor::teldrassil::TreshalaFallowbrookAi,
    // upstream: zulgurub/zulgurubScripts.cpp `SummonShadeOfJindo` (`OnSummon` on 24308) — the Shade
    // of Jin'do's opener casts, ported as the summon's own AI (14986 has no ScriptName; its 24307
    // passive + Shadow Shock stay with EventAI rows 1498601/1498602).
    14_986 => eastern_kingdoms::zulgurub::ShadeOfJindoAi,
}
// Deliberately NOT bound (the bind audit will warn on these `creature_template.scriptname`s; that
// is expected). Binding any of them would either duplicate behaviour the parent encounter already
// drives, or be a placeholder for a script that does not exist upstream — both forbidden. Verified
// 2026-06-24 against CMaNGOS `ScriptDevAI` (and vmangos):
//   - `npc_invible_man` (boss_maexxna.cpp): the Web Wrap victim→summon sync. Collapsed into the
//     six Web Wrap message spells (see naxxramas.rs); a separate AI would double the summon.
//   - `mob_archaeras_add` / `npc_theldren_trigger`: no upstream scriptname exists (0 files in
//     CMaNGOS/vmangos). The Uldaman adds are woken by the ported Archaedas (uldaman.rs) and the BRD
//     arena is driven by the ported Grimstone event (blackrock_depths.rs).
//   - `spell_anchor`: no upstream script (a DB marker, like the other dummy-spell-effect lines).
// The same holds for two `scripted_event_id` rows, re-verified 2026-08-06:
//   - `event_naxxramas` 10536 / 10537 (the `SEND_EVENT` effects of 29898 Guardian of Icecrown and
//     29899, which upstream uses to arm and increment a shackled-Guardian counter on the instance).
//     Kel'Thuzad's shackle break is ported on the BOSS side instead — `KelthuzadAi::shackle_watchdog`
//     runs the same 2 s census against the same `MAX_SHACKLES` = 3 threshold by reading each
//     Guardian's stun aura directly, so the counter the two events feed has no consumer. Binding them
//     would double-count.
proximity_traps {
    // upstream: blasted_lands.cpp `go_rune_of_the_defiler` — the `pTrapSearching` predicate ("does
    // this unit carry the Ward of the Defiler, 10757?") is registered on the TRAP 153204, not on the
    // spell-focus 153203 that the world actually spawns. 153204 has no spawn row at all: upstream
    // conjures it in `GameObject::AddToWorld` → `SummonLinkedTrapIfAny`, at the focus's own
    // position/orientation, because 153203 (`GAMEOBJECT_TYPE_SPELL_FOCUS`, focusId 0) exists purely to
    // carry `spellFocus.linkedTrapId = 153204`. The trap then casts its own `trap.spellId`
    // (`data3` = 12885 "Teleport to Razelikh") within `trap.diameter / 2` = 1 yard — the final step of
    // quest 3628 "You Are Rakh'likh, Demon", which drops the player at Razelikh's altar.
    // Deliberate substitution: we key the binding on the SPAWNED focus rather than porting a generic
    // linked-trap summon (which would conjure ~2 900 extra trap objects across the world for every
    // chest/button/campfire carrying a `linkedTrapId`). The summoned trap is co-located with its
    // focus, so scan origin, item gate, spell and radius are all identical — only the intermediate
    // proxy object is elided. (Fel Curse 12938 is a *different* script in the same file — a spell
    // script on the curse itself, bound under `spells` below; it was never the rune's spell.)
    153_203 => (12_885, 10_757, 1.0),
    // upstream: world/go_scripts.cpp `go_transpolyporter_bb` — the Transpolyporter BB trap (142172,
    // GO_TYPE_TRAP, spell 11362 "Teleport to Gnomeregan", data2 diameter 2 → radius 1) fires only
    // for a player carrying the Goblin Transponder (9173). The `pTrapSearching` predicate is the
    // item gate; the trap's spell + radius are the GO template's own (the generic trap handler casts
    // them), so the item-gated proximity-trap binding reproduces it exactly.
    142_172 => (11_362, 9_173, 1.0),
}
spells {
    // upstream (vmangos): silithus.cpp `go_wind_stoneAI::OnActivateBySpell` — each Twilight summon
    // spell, cast on a wind stone, conjures the matching elemental lord. One binding per spell id
    // (the script-effect dispatch carries the gameobject + caster but not the spell id). (cmangos
    // inert/missing.)
    24_734 => kalimdor::silithus::WindStoneSummon { spell_id: 24_734 },
    24_763 => kalimdor::silithus::WindStoneSummon { spell_id: 24_763 },
    24_784 => kalimdor::silithus::WindStoneSummon { spell_id: 24_784 },
    24_744 => kalimdor::silithus::WindStoneSummon { spell_id: 24_744 },
    24_756 => kalimdor::silithus::WindStoneSummon { spell_id: 24_756 },
    24_758 => kalimdor::silithus::WindStoneSummon { spell_id: 24_758 },
    24_760 => kalimdor::silithus::WindStoneSummon { spell_id: 24_760 },
    24_765 => kalimdor::silithus::WindStoneSummon { spell_id: 24_765 },
    24_768 => kalimdor::silithus::WindStoneSummon { spell_id: 24_768 },
    24_770 => kalimdor::silithus::WindStoneSummon { spell_id: 24_770 },
    24_772 => kalimdor::silithus::WindStoneSummon { spell_id: 24_772 },
    24_786 => kalimdor::silithus::WindStoneSummon { spell_id: 24_786 },
    24_788 => kalimdor::silithus::WindStoneSummon { spell_id: 24_788 },
    24_789 => kalimdor::silithus::WindStoneSummon { spell_id: 24_789 },
    24_790 => kalimdor::silithus::WindStoneSummon { spell_id: 24_790 },
    // upstream: classic/src/.../kalimdor/ashenvale.cpp `DestroyKarangsBanner` — when an Enraged
    // Foulweald (12921) finishes the self-cast 20786 (King of the Foulweald, quest 6621), every
    // Karang's Banner (GO 178205) around it is force-despawned so the banners stop drawing the pack.
    20_786 => kalimdor::ashenvale::DestroyKarangsBanner,
    // upstream: sunken_temple/sunken_templeScripts.cpp `spell_summon_hakkar` (12639 — the Shade of
    // Hakkar transforms into the Avatar of Hakkar on the fourth doused flame).
    12_639 => eastern_kingdoms::sunken_temple::SummonHakkar,
    // upstream: sunken_temple/sunken_templeScripts.cpp `spell_hakkar_summoned` (12948 — sweeps the
    // evil summoning circles round the Avatar; no 1.12 data row casts it).
    12_948 => eastern_kingdoms::sunken_temple::HakkarSummoned,
    // upstream: scholomance/boss_darkmaster_gandling.cpp Shadow Portal (17950 — flings a raider into
    // a random boss room via one of six room-teleport spells). upstream: SpellEffects.cpp case 17950.
    17_950 => eastern_kingdoms::scholomance::ShadowPortal,
    // upstream: uldaman/boss_archaedas.cpp AwakenVaultWarder (10258 — rouses each Vault Warder).
    10_258 => eastern_kingdoms::uldaman::AwakenVaultWarder,
    // upstream: blasted_lands.cpp FelCurse (12938 → 12941).
    12_938 => eastern_kingdoms::blasted_lands::FelCurse,
    // upstream: vmangos arathi_highlands.cpp `spell_death_from_below_cannon_fire` (4170 — the
    // Death From Below cannon AoE; OnCheckTarget excludes players and their pets/charms). cmangos
    // inert/missing.
    4_170 => eastern_kingdoms::arathi_highlands::DeathFromBelowCannonFire,
    // upstream: burning_steppes.cpp CaptureGrark (14250 — shackles Grark).
    14_250 => eastern_kingdoms::burning_steppes::CaptureGrark,
    // upstream: RegisterSpellScript<KodoKombobulator>("spell_kodo_kombobulator").
    18153 => kalimdor::desolace::KodoKombobulator,
    // upstream: darkshore.cpp AwakenKerlonian (17536, the Blessed Vial).
    17536 => kalimdor::darkshore::AwakenKerlonian,
    // upstream: feralas.cpp ShaysBell (11402, the recall bell).
    11402 => kalimdor::feralas::ShaysBell,
    // upstream: felwood.cpp CorruptedSaberVisual (16510, the kitten's reveal morph).
    16510 => kalimdor::felwood::CorruptedSaberVisual,
    // upstream: razorfen_kraul.cpp SnufflenoseCommand (8283 — directs the gopher to a buried tuber).
    8283 => kalimdor::razorfen_kraul::SnufflenoseCommand,
    // upstream: zulfarrak.cpp `ProcessEventId_event_spell_unlocking` — spell 10738 "Unlocking"
    // (the Executioner's Key): the SEND_EVENT effect is vetoed unless the pyramid event slot is
    // untouched, so a second key cannot replay the 109-row chain.
    10_738 => kalimdor::zulfarrak::UnlockingSpell,
    // upstream: razorfen_kraul.cpp LeftForDead (8555 — Agathelos's strike drops each victim
    // pacified + feigning death via the triggered 8359).
    8555 => kalimdor::razorfen_kraul::LeftForDead,
    // upstream: western_plaguelands.cpp TaelanDeath (18969 — Isillien's execution of Taelan).
    18969 => eastern_kingdoms::western_plaguelands::TaelanDeath,
    // upstream: RegisterSpellScript<HatefulStrikePrimer>("spell_patchwerk_hatefulstrike") (28307).
    28307 => eastern_kingdoms::naxxramas::HatefulStrikePrimer,
    // upstream: RegisterSpellScript<ThousandBladesRenataki>("spell_thousand_blades_renataki") (24649).
    24649 => eastern_kingdoms::zulgurub::ThousandBladesRenataki,
    // upstream: zulgurubScripts.cpp SummonNightmareIllusion
    // ("spell_summon_nightmare_illusion_hazzarah", 24728 — fans out the other two illusion summons).
    24_728 => eastern_kingdoms::zulgurub::SummonNightmareIllusion,
    // upstream: zulgurubScripts.cpp DelusionsOfJindo ("spell_delusions_of_jindo", 24306 — each
    // Delusions cast summons a Shade of Jin'do via 24308).
    24_306 => eastern_kingdoms::zulgurub::DelusionsOfJindo,
    // upstream: RegisterSpellScript<CorruptedMind>("spell_loatheb_corrupted_mind") (29201).
    29201 => eastern_kingdoms::naxxramas::CorruptedMind,
    // upstream: RegisterSpellScript<HakkarPowerDown>("spell_hakkar_power_down") (24693).
    24693 => eastern_kingdoms::zulgurub::HakkarPowerDown,
    // upstream: blackrock_depths.cpp SummonThelrinDnd (27517 — the Banner of Provocation arms the
    // Ring of Law's gladiator variant).
    27_517 => eastern_kingdoms::blackrock_depths::SummonThelrinDnd,
    // upstream: RegisterSpellScript<BloodSiphon>("spell_hakkar_blood_siphon") (24324).
    24324 => eastern_kingdoms::zulgurub::BloodSiphon,
    // upstream: blackwing_lair/boss_razorgore.cpp DestroyEgg (19873 — the possessed Razorgore
    // shatters a dragon egg; the instance counts toward freeing him).
    19_873 => eastern_kingdoms::blackwing_lair::DestroyEgg,
    // upstream: classic/src/game/Spells/Spell.cpp [Spell::OnCheckTarget] — nine Nefarian filters.
    23_397 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(1),
    23_418 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(2),
    23_436 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(3),
    23_414 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(4),
    23_401 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(5),
    23_425 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(7),
    23_410 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(8),
    23_427 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(9),
    23_398 => eastern_kingdoms::blackwing_lair::NefarianClassCall::new(11),
    // upstream: classic/src/game/Spells/SpellEffects.cpp [Spell::EffectDummy] — Nefarian/Razorgore.
    23_424 => eastern_kingdoms::blackwing_lair::CorruptedTotems,
    20_037 => eastern_kingdoms::blackwing_lair::ExplodeOrb,
    20_038 => eastern_kingdoms::blackwing_lair::ExplosionRazorgore,
    // upstream: SpellEffects.cpp's dummy arms for 23195 "Dragondog Breath Selection" and 23343
    // "Nefarian Tunnel Selection" — each rolls two DIFFERENT choices and reports them to the BWL
    // instance through its own `SEND_EVENT` sub-spell (events 8446-8455 / 8520-8529).
    23_195 => eastern_kingdoms::blackwing_lair::DragondogBreathSelection,
    23_343 => eastern_kingdoms::blackwing_lair::NefarianTunnelSelection,
    // upstream: naxxramas/boss_gothik.cpp ResetGothikEvent (28035 — clears the summon periodics).
    28_035 => eastern_kingdoms::naxxramas::ResetGothikEvent,
    // upstream: naxxramas/boss_gothik.cpp ShadowboltGothik (29317 — half the time a second bolt at
    // a random raider).
    29_317 => eastern_kingdoms::naxxramas::ShadowboltGothik,
    // upstream: naxxramas/boss_gothik.cpp the spectral-transfer anchor relay — ToAnchorOne →
    // ToAnchorTwo → ChooseRandomSkullPile → AnchorToSkull → spectral summon, per add type (A/B/C).
    27_892 => eastern_kingdoms::naxxramas::GothikRelay::step(27_893),
    27_928 => eastern_kingdoms::naxxramas::GothikRelay::step(27_929),
    27_935 => eastern_kingdoms::naxxramas::GothikRelay::step(27_936),
    27_893 => eastern_kingdoms::naxxramas::GothikRelay::step(27_896),
    27_929 => eastern_kingdoms::naxxramas::GothikRelay::step(27_930),
    27_936 => eastern_kingdoms::naxxramas::GothikRelay::step(27_938),
    27_896 => eastern_kingdoms::naxxramas::GothikRelay::caster_step(27_915),
    27_930 => eastern_kingdoms::naxxramas::GothikRelay::caster_step(27_931),
    27_938 => eastern_kingdoms::naxxramas::GothikRelay::caster_step(27_937),
    27_915 => eastern_kingdoms::naxxramas::GothikRelay::step(27_921),
    27_931 => eastern_kingdoms::naxxramas::GothikRelay::step(27_932),
    27_937 => eastern_kingdoms::naxxramas::GothikRelay::step(27_939),
    // upstream: naxxramas/boss_maexxna.cpp Web Wrap — Maexxna seeds 3 raiders (28673), each message
    // spell (29280-29287) target-38-resolves to a wall anchor that reels them in (WebWrapMessage).
    28_673 => eastern_kingdoms::naxxramas::WebWrapMaexxna,
    29_280 => eastern_kingdoms::naxxramas::WebWrapMessage,
    29_281 => eastern_kingdoms::naxxramas::WebWrapMessage,
    29_282 => eastern_kingdoms::naxxramas::WebWrapMessage,
    29_283 => eastern_kingdoms::naxxramas::WebWrapMessage,
    29_285 => eastern_kingdoms::naxxramas::WebWrapMessage,
    29_287 => eastern_kingdoms::naxxramas::WebWrapMessage,
    // upstream: naxxramas/boss_maexxna.cpp ClearWebWrap (28628 frees the player / 28629 self-clears).
    28_628 => eastern_kingdoms::naxxramas::ClearWebWrap::target(),
    28_629 => eastern_kingdoms::naxxramas::ClearWebWrap::web_npc(),
    // upstream: naxxramas/boss_sapphiron.cpp DespawnIceBlock ("spell_sapphiron_iceblock", bound to
    // 30132 — Frost Breath's third effect triggers it, and each raider it reaches sheds the Icebolt
    // pair and casts 28523 to tear his own Ice Block down).
    30_132 => eastern_kingdoms::naxxramas::DespawnIceBlock,
    // upstream: naxxramas/boss_kelthuzad.cpp ChainsKelThuzad (28408 — mind-controls four raiders).
    28_408 => eastern_kingdoms::naxxramas::ChainsKelThuzad,
    // upstream: naxxramas/boss_faerlina.cpp WidowEmbrace (28732 — the mind-controlled worshipper's
    // sacrifice; the effect half suicides the caster).
    28_732 => eastern_kingdoms::naxxramas::WidowEmbrace,
    // upstream: naxxramas/boss_gothik.cpp GothikSideAssault (28781 spectral / 29874 unrelenting —
    // an add not yet fighting when the central gate opens charges the closest enemy).
    28_781 => eastern_kingdoms::naxxramas::GothikSideAssault,
    29_874 => eastern_kingdoms::naxxramas::GothikSideAssault,
    // upstream: naxxramas/boss_thaddius.cpp PolarityShift (28089 — recharges each struck raider)
    // and ThaddiusChargeDamage (28062/28085 — the charge pulse spares same-charge raiders).
    28_089 => eastern_kingdoms::naxxramas::PolarityShift,
    28_062 => eastern_kingdoms::naxxramas::ThaddiusChargeDamage::positive(),
    28_085 => eastern_kingdoms::naxxramas::ThaddiusChargeDamage::negative(),
    // upstream: naxxramas/boss_thaddius.cpp MagneticPullThaddius (28338 Stalagg → Feugen / 28339
    // Feugen → Stalagg — the struck add pulls the caster's tank across).
    28_338 | 28_339 => eastern_kingdoms::naxxramas::MagneticPullThaddius,
    // upstream: naxxramas/boss_thaddius.cpp FeugenStalaggTeslaEffect (28098 / 28110 — the coil
    // chains its add in range, Shocks the raid once it is dragged away).
    28_098 => eastern_kingdoms::naxxramas::FeugenStalaggTeslaEffect::stalagg(),
    28_110 => eastern_kingdoms::naxxramas::FeugenStalaggTeslaEffect::feugen(),
    // upstream: naxxramas/boss_gluth.cpp Decimate (28374 — each struck raider and chow to 5%).
    28_374 => eastern_kingdoms::naxxramas::Decimate,
    // upstream: naxxramas/boss_heigan.cpp TeleportTrigger (29499 — ports three raiders).
    29_499 => eastern_kingdoms::naxxramas::TeleportTrigger,
    // upstream: naxxramas/boss_sapphiron.cpp IceBolt (28526 — the air phase's driver),
    // SummonBlizzard (28560) and DespawnBuffet (29336).
    28_526 => eastern_kingdoms::naxxramas::IceBolt,
    28_560 => eastern_kingdoms::naxxramas::SummonBlizzard,
    29_336 => eastern_kingdoms::naxxramas::DespawnBuffet,
    // upstream: naxxramas/boss_kelthuzad.cpp TriggerKTAdd (28415-28417 / 28455 — the alcove trigger
    // or window raises its add on Kel'Thuzad's behalf).
    28_415 => eastern_kingdoms::naxxramas::TriggerKtAdd::soldier(),
    28_416 => eastern_kingdoms::naxxramas::TriggerKtAdd::abomination(),
    28_417 => eastern_kingdoms::naxxramas::TriggerKtAdd::soul_weaver(),
    28_455 => eastern_kingdoms::naxxramas::TriggerKtAdd::guardian(),
    // upstream: naxxramas/boss_anubrekhan.cpp SummonCorpseScarabs (28961 — a dead Crypt Guard raises
    // ten Corpse Scarabs for Anub'Rekhan).
    28_961 => eastern_kingdoms::naxxramas::SummonCorpseScarabs,
    // upstream: naxxramas/boss_gothik.cpp CheckGothikSide (28749 spectral / 29875 unrelenting — a
    // fresh wave add engages the raiders on its side, or the zone once the gate is open).
    28_749 => eastern_kingdoms::naxxramas::CheckGothikSide::spectral(),
    29_875 => eastern_kingdoms::naxxramas::CheckGothikSide::unrelenting(),
    // upstream: world/npcs_special.cpp HarvestSilithidEgg (5166 — 75 %/1 % effect chances).
    5_166 => world_scripts::npcs_special::HarvestSilithidEgg,
    // upstream: kalimdor/dire_maul/instance_dire_maul.cpp `GuardSlipkikTrigger` — King of the
    // Gordok (22799) triggers 31770 on a coronation, thawing a trap-frozen Guard Slip'kik back to
    // the ogre faction.
    31_770 => kalimdor::dire_maul::GuardSlipkikTrigger,
    // upstream: world/spell_scripts.cpp MelodiousRapture (21050 — quest 6661, the Deeprun rats).
    21_050 => world_scripts::spell_scripts::MelodiousRapture,
    // upstream: world/spell_scripts.cpp ArcaneCloaking (28006 → 29296, the Naxxramas entry flag).
    28_006 => world_scripts::spell_scripts::ArcaneCloaking,
    // upstream: world/item_scripts.cpp BanishExile (4130/4131/4132 — the elemental totem runes).
    4130 => world_scripts::item_scripts::BanishExile::burning(),
    4131 => world_scripts::item_scripts::BanishExile::cresting(),
    4132 => world_scripts::item_scripts::BanishExile::thundering(),
    // upstream: world/item_scripts.cpp GoblinBomb (23134 — the Goblin Bomb Dispenser).
    23_134 => world_scripts::item_scripts::GoblinBomb,
    // upstream: world/item_scripts.cpp SummonBlackQirajiBattleTank (26656).
    26_656 => world_scripts::item_scripts::SummonBlackQirajiBattleTank,
    // upstream: world/item_scripts.cpp GadgetzanTransporter (23441) + EverlookTransporter (23442).
    23_441 => world_scripts::item_scripts::GadgetzanTransporter,
    23_442 => world_scripts::item_scripts::EverlookTransporter,
    // upstream: world/spell_scripts.cpp WondervoltTrap (26275 — the PX-238 trap's transform effect).
    26_275 => world_scripts::spell_scripts::WondervoltTrap,
    // upstream: world/spell_scripts.cpp NetGuard (11920) + HateToHalf (19707) — caster threat −50%.
    11_920 => world_scripts::spell_scripts::HalveCasterThreat,
    19_707 => world_scripts::spell_scripts::HalveCasterThreat,
    // upstream: world/spell_scripts.cpp HateToZero (9204/20538/26569/26637 — caster threat −100%).
    9_204 => world_scripts::spell_scripts::ZeroCasterThreat,
    20_538 => world_scripts::spell_scripts::ZeroCasterThreat,
    26_569 => world_scripts::spell_scripts::ZeroCasterThreat,
    26_637 => world_scripts::spell_scripts::ZeroCasterThreat,
    // upstream: world/spell_scripts.cpp RandomAggro (25680/27628 — seat the caster on the target's
    // threat); spell.sql binds `spell_random_aggro` to these two, not 23878.
    25_680 => world_scripts::spell_scripts::RandomAggro,
    27_628 => world_scripts::spell_scripts::RandomAggro,
    // upstream: world/spell_scripts.cpp RandomAggro1000000 (22913/23878 — pick one resolved target and
    // dump a million threat on it, plus seat each struck target). spell.sql binds both ids here.
    22_913 => world_scripts::spell_scripts::RandomAggro1000000,
    23_878 => world_scripts::spell_scripts::RandomAggro1000000,
    // upstream: world/spell_scripts.cpp ScourgeStrike (28265 — drops player-controlled victims).
    28_265 => world_scripts::spell_scripts::ScourgeStrike,
    // upstream: world/spell_scripts.cpp TribalDeath (8603/8655/8894/9144 — the four faction on-death
    // rage spells; each keys its own creature entry + rage spell).
    8_603 => world_scripts::spell_scripts::TribalDeath::thistlefur(),
    8_655 => world_scripts::spell_scripts::TribalDeath::riverpaw(),
    8_894 => world_scripts::spell_scripts::TribalDeath::stromgarde(),
    9_144 => world_scripts::spell_scripts::TribalDeath::crushridge(),
    // upstream: world/spell_scripts.cpp RetaliationCreature (22858 — parry counter, frontal-arc only).
    22_858 => world_scripts::spell_scripts::RetaliationCreature,
    // upstream: world/spell_scripts.cpp GameobjectCallForHelpOnUsage — gathering/lockpicking/mining
    // casts wake nearby enemies onto the gatherer. spell.sql binds this name to every gather spell.
    491 | 857 | 1_804 | 2_366 | 2_368 | 2_369 | 2_371 | 2_575 | 2_576 | 3_365 | 3_564 | 3_570
        | 4_056 | 4_075 | 6_247 | 6_477 | 6_478 | 8_917 | 10_165 | 10_166 | 10_248 | 11_993
        | 19_646 | 19_649 | 19_651 | 19_657 | 20_709 | 22_810 | 23_008 | 26_868
        => world_scripts::spell_scripts::GameobjectCallForHelpOnUsage,
    // upstream: world/spell_scripts.cpp spell_effect_summon_no_follow_movement — the summon holds its
    // ground. spell.sql binds this name to these summon spells.
    4_072 | 4_100 | 10_837 | 11_802 | 15_125 | 21_688 | 22_372
        => world_scripts::spell_scripts::SummonNoFollowMovement,
    // upstream: world/spell_scripts.cpp InstillLordValthalaksSpirit (27360 — track the summoned spirit).
    27_360 => world_scripts::spell_scripts::InstillLordValthalaksSpirit,
    // upstream: world/spell_scripts.cpp SummonWaterElemental (17162 — the elemental takes its
    // summoner's level). spell.sql `(17162,'spell_summon_water_elemental')`.
    17_162 => world_scripts::spell_scripts::SummonWaterElemental,
    // upstream: world/item_scripts.cpp SummonGoblinBomb (13258 — level-scales + arms the bomb).
    13_258 => world_scripts::item_scripts::SummonGoblinBomb,
    // upstream: world/item_scripts.cpp DreamVision (11403 — the farsight wisp's free-roam flags +
    // effect-0 radius pinned to 2 yd).
    11_403 => world_scripts::item_scripts::DreamVision,
    // upstream: world/item_scripts.cpp GoblinJumperCables (8342 Defibrillate / 22999 Major Jumper
    // Cables XL — resurrect with a fizzle chance casting the matching Defibrillated! malfunction).
    8_342 => world_scripts::item_scripts::GoblinJumperCables::standard(),
    22_999 => world_scripts::item_scripts::GoblinJumperCables::major(),
    // upstream: world/item_scripts.cpp GDRChannel (13278 — Gnomish Death Ray self-casts the periodic).
    13_278 => world_scripts::item_scripts::GdrChannel,
    // upstream (vmangos): spells/spell_item.cpp DeviateFish (8063 — six random eat outcomes).
    8_063 => world_scripts::spell_item_vmangos::DeviateFish,
    // upstream (vmangos): spells/spell_item.cpp CookedDeviateFish (8213 — gender-matched Flip Out /
    // Yaaarrrr transform on 1.12).
    8_213 => world_scripts::spell_item_vmangos::CookedDeviateFish,
    // upstream (vmangos): spells/spell_item.cpp NoggenfoggerElixir (16589 — skeleton/mini/slowfall).
    16_589 => world_scripts::spell_item_vmangos::NoggenfoggerElixir,
    // upstream (vmangos): spells/spell_item.cpp LinkensBoomerang (15712 — stun/disarm proc chances).
    15_712 => world_scripts::spell_item_vmangos::LinkensBoomerang,
    // upstream (vmangos): spells/spell_item.cpp ScorpidSurprise (6410 — effect-1 heal proc chance).
    6_410 => world_scripts::spell_item_vmangos::ScorpidSurprise,
    // upstream (vmangos): spells/spell_item.cpp ElunesCandle (26374 — Omen-targeted random effect).
    26_374 => world_scripts::spell_item_vmangos::ElunesCandle,
    // upstream (vmangos): spells/spell_special.cpp Cannibalize (20577 → 20578 channel aura).
    20_577 => world_scripts::spell_special_vmangos::Cannibalize,
    // upstream: hinterlands.cpp `spell_gammerita_turtle_camera` (11610 — the turtle camera may only
    // be aimed at Gammerita 7977; any other/no target fails with SPELL_FAILED_BAD_TARGETS).
    11_610 => eastern_kingdoms::hinterlands::GammeritaTurtleCamera,
    // upstream: SpellEffects.cpp case 23138 (Gate of Shazzrah — a random struck player casts the
    // 23139 teleport at Shazzrah, then his AI wipes threat and casts Arcane Explosion).
    23_138 => eastern_kingdoms::molten_core::GateOfShazzrah,
    // upstream: boss_fankriss.cpp EntangleFankriss ("spell_entangle_fankriss", 720/731/1121 — each
    // Entangle also spawns Vekniss Hatchlings in its alcove: 26630/26631/26632).
    720 => kalimdor::temple_of_ahnqiraj::EntangleFankriss::for_entangle(720),
    731 => kalimdor::temple_of_ahnqiraj::EntangleFankriss::for_entangle(731),
    1_121 => kalimdor::temple_of_ahnqiraj::EntangleFankriss::for_entangle(1_121),
    // C'Thun's stomach teleport (26220) triggers this script effect on the raider it landed: the
    // Digestive Acid starts. Upstream has no handler — see UPSTREAM_BUGS.md (A swallowed raider
    // never gets Digestive Acid).
    26_479 => kalimdor::temple_of_ahnqiraj::DigestiveAcidEnter,
    // upstream: boss_cthun.cpp DespawnTentacles ("spell_despawn_tentacles", 26399 — the Eye's
    // evade and the body's death clear every tentacle and portal in the chamber) and DespawnTentPort
    // ("spell_despawn_tent_port", 26404 — a dead Giant Claw Tentacle closes its portal). Bound by id
    // too: this DB generation carries no `spell_scripts` row for either.
    26_399 => kalimdor::temple_of_ahnqiraj::DespawnTentacles,
    26_404 => kalimdor::temple_of_ahnqiraj::DespawnTentPort,
    // upstream: boss_cthun.cpp BirthTentacles ("spell_birth_tentacles", 26586 — a fresh tentacle
    // opens its portal, a small one also ruptures the ground) and the four OnSummon hooks that make
    // each tentacle cast it as it lands (26140 Claw, 26216 Giant Claw, 26768 Giant Eye, and the
    // eight-spell Eye Tentacle ring 26144-26151, of which upstream names 26150). Bound by id: no
    // `spell_scripts` row names any of them, upstream's included. See UPSTREAM_BUGS.md (A wild
    // summon never runs its spell's `OnSummon`).
    26_586 => kalimdor::temple_of_ahnqiraj::BirthTentacles,
    26_140 | 26_144 | 26_145 | 26_146 | 26_147 | 26_148 | 26_149 | 26_150 | 26_151 | 26_216
        | 26_768 => kalimdor::temple_of_ahnqiraj::SummonTentacle,
    // upstream: SpellEffects.cpp case 26524 (Kurinnaxx's Sand Trap — the struck raider casts 25648
    // on themselves, dropping the trap GO 180647 at their feet).
    26_524 => kalimdor::ruins_of_ahnqiraj::SandTrap,
    // upstream: mob_anubisath_sentinel.cpp SharePowers ("spell_anubisath_share_powers", 2400
    // Transfer Power — the dying sentinel casts its ability and Heal Brethren at a packmate).
    2_400 => kalimdor::temple_of_ahnqiraj::SharePowers,
    // upstream: boss_moam.cpp SummonManaFiendsMoam ("spell_summon_mana_fiends_moam", 25684 — fans
    // out the three Mana Fiend guardian summons 25681/25682/25683).
    25_684 => kalimdor::ruins_of_ahnqiraj::SummonManaFiendsMoam,
    // upstream: SpellEffects.cpp Spell::EffectDummy case 10254 "Stone Dwarf Awaken Visual" — the
    // Stoned (10255) removal recast; its dummy clears the statue's immunity flags + root.
    10_254 => world_scripts::spell_scripts::StoneDwarfAwakenVisual,
}
spell_names {
    // Every script above whose upstream `RegisterSpellScript<T>("…")` name a `spell_scripts` row can
    // name. Registering here is what makes a row on a live server bind — the id arms above stay,
    // because this DB generation predates a large part of upstream's `sql/scriptdev2/spell.sql`
    // (87 of its names have no row here) and binding by name alone would unbind live content.
    //
    // Scripts the port parameterises per spell id (`TribalDeath::thistlefur()`,
    // `BanishExile::burning()`, `ClearWebWrap::target()`, `ThaddiusChargeDamage::positive()`,
    // `GoblinJumperCables::standard()`, `GothikRelay::step()`, `WindStoneSummon { spell_id }`,
    // `TriggerKtAdd::soldier()`, `CheckGothikSide::spectral()`, `FeugenStalaggTeslaEffect::stalagg()`,
    // `EntangleFankriss::for_entangle()`) cannot be registered under one shared name — upstream reads
    // `spell->m_spellInfo->Id` from a single instance where the port bakes the id in — so those stay
    // id-bound only.
    // Scripts with no upstream `ScriptName` at all (the vmangos ports, and the `SpellEffects.cpp`
    // dummy arms: `ShadowPortal`, `SandTrap`, `UnlockingSpell`, `DragondogBreathSelection`,
    // `NefarianTunnelSelection`, `StoneDwarfAwakenVisual`, `DeathFromBelowCannonFire`) likewise.
    //
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    // upstream: temple_of_ahnqiraj/boss_sartura.cpp AQWhirlwind (26084, 26686).
    "spell_aq_whirlwind" => kalimdor::temple_of_ahnqiraj::AqWhirlwind,
    // upstream: boss_cthun.cpp SummonCThunTentacles (26217 Giant Claw, 26237 Mouth, 26398 Claw,
    // 26767 Giant Eye: the struck raider casts the summon).
    "spell_cthun_tentacles_summon" => kalimdor::temple_of_ahnqiraj::SummonCThunTentacles,
    // upstream: boss_cthun.cpp DespawnTentacles (26399) and DespawnTentPort (26404).
    "spell_despawn_tentacles" => kalimdor::temple_of_ahnqiraj::DespawnTentacles,
    "spell_despawn_tent_port" => kalimdor::temple_of_ahnqiraj::DespawnTentPort,
    // upstream: boss_cthun.cpp BirthTentacles (26586) and the four tentacle OnSummon hooks.
    "spell_birth_tentacles" => kalimdor::temple_of_ahnqiraj::BirthTentacles,
    // upstream: mob_anubisath_sentinel.cpp SharePowers (2400 Transfer Power).
    "spell_anubisath_share_powers" => kalimdor::temple_of_ahnqiraj::SharePowers,
    "spell_summon_hook_tentacle" => kalimdor::temple_of_ahnqiraj::SummonTentacle,
    "spell_summon_giant_hook_tentacles" => kalimdor::temple_of_ahnqiraj::SummonTentacle,
    "spell_summon_eye_tentacle" => kalimdor::temple_of_ahnqiraj::SummonTentacle,
    "spell_summon_giant_eye_tentacles" => kalimdor::temple_of_ahnqiraj::SummonTentacle,
    "spell_summon_thelrin_dnd" => eastern_kingdoms::blackrock_depths::SummonThelrinDnd,
    "spell_destroy_egg" => eastern_kingdoms::blackwing_lair::DestroyEgg,
    "spell_explosion_razorgore" => eastern_kingdoms::blackwing_lair::ExplosionRazorgore,
    "spell_fel_curse" => eastern_kingdoms::blasted_lands::FelCurse,
    "spell_capture_grark" => eastern_kingdoms::burning_steppes::CaptureGrark,
    "spell_gammerita_turtle_camera" => eastern_kingdoms::hinterlands::GammeritaTurtleCamera,
    "spell_chains_kel_thuzad" => eastern_kingdoms::naxxramas::ChainsKelThuzad,
    "spell_loatheb_corrupted_mind" => eastern_kingdoms::naxxramas::CorruptedMind,
    "spell_sapphiron_iceblock" => eastern_kingdoms::naxxramas::DespawnIceBlock,
    "spell_gothik_side_assault" => eastern_kingdoms::naxxramas::GothikSideAssault,
    "spell_patchwerk_hatefulstrike" => eastern_kingdoms::naxxramas::HatefulStrikePrimer,
    "spell_thaddius_polarity_shift" => eastern_kingdoms::naxxramas::PolarityShift,
    "spell_magnetic_pull_thaddius" => eastern_kingdoms::naxxramas::MagneticPullThaddius,
    "spell_gluth_decimate" => eastern_kingdoms::naxxramas::Decimate,
    "spell_teleport_trigger" => eastern_kingdoms::naxxramas::TeleportTrigger,
    "spell_sapphiron_icebolt" => eastern_kingdoms::naxxramas::IceBolt,
    "spell_sapphiron_blizzard" => eastern_kingdoms::naxxramas::SummonBlizzard,
    "spell_despawn_buffet" => eastern_kingdoms::naxxramas::DespawnBuffet,
    "spell_summon_corpse_scarabs" => eastern_kingdoms::naxxramas::SummonCorpseScarabs,
    "spell_reset_gothik_event" => eastern_kingdoms::naxxramas::ResetGothikEvent,
    "spell_shadowbolt_gothik" => eastern_kingdoms::naxxramas::ShadowboltGothik,
    "spell_web_wrap_maexxna" => eastern_kingdoms::naxxramas::WebWrapMaexxna,
    "spell_web_wrap_message" => eastern_kingdoms::naxxramas::WebWrapMessage,
    "spell_faerlina_widow_embrace" => eastern_kingdoms::naxxramas::WidowEmbrace,
    "spell_summon_hakkar" => eastern_kingdoms::sunken_temple::SummonHakkar,
    "spell_hakkar_summoned" => eastern_kingdoms::sunken_temple::HakkarSummoned,
    "spell_awaken_vault_warder" => eastern_kingdoms::uldaman::AwakenVaultWarder,
    "spell_taelan_death" => eastern_kingdoms::western_plaguelands::TaelanDeath,
    "spell_hakkar_blood_siphon" => eastern_kingdoms::zulgurub::BloodSiphon,
    "spell_delusions_of_jindo" => eastern_kingdoms::zulgurub::DelusionsOfJindo,
    "spell_hakkar_power_down" => eastern_kingdoms::zulgurub::HakkarPowerDown,
    "spell_summon_nightmare_illusion_hazzarah" => eastern_kingdoms::zulgurub::SummonNightmareIllusion,
    "spell_thousand_blades_renataki" => eastern_kingdoms::zulgurub::ThousandBladesRenataki,
    "spell_destroy_karangs_banner" => kalimdor::ashenvale::DestroyKarangsBanner,
    "spell_awaken_kerlonian" => kalimdor::darkshore::AwakenKerlonian,
    "spell_kodo_kombobulator" => kalimdor::desolace::KodoKombobulator,
    "spell_guard_slipkik_trigger" => kalimdor::dire_maul::GuardSlipkikTrigger,
    "spell_corrupted_saber_visual" => kalimdor::felwood::CorruptedSaberVisual,
    "spell_shays_bell" => kalimdor::feralas::ShaysBell,
    "spell_left_for_dead" => kalimdor::razorfen_kraul::LeftForDead,
    "spell_snufflenose_command" => kalimdor::razorfen_kraul::SnufflenoseCommand,
    "spell_summon_mana_fiends_moam" => kalimdor::ruins_of_ahnqiraj::SummonManaFiendsMoam,
    // upstream: world/scourge_invasion.cpp `DespawnerSelf` — an idle minion fades out.
    "spell_despawner_self" => world_scripts::scourge_invasion::DespawnerSelf,
    // upstream: world/scourge_invasion.cpp `CommuniqueTrigger` — a shard camp bolts its relay.
    "spell_communique_trigger" => world_scripts::scourge_invasion::CommuniqueTrigger,
    "spell_dream_vision" => world_scripts::item_scripts::DreamVision,
    "spell_everlook_transporter" => world_scripts::item_scripts::EverlookTransporter,
    "spell_gadgetzan_transporter" => world_scripts::item_scripts::GadgetzanTransporter,
    "spell_gdr_channel" => world_scripts::item_scripts::GdrChannel,
    "spell_goblin_bomb" => world_scripts::item_scripts::GoblinBomb,
    "spell_summon_black_qiraji_battle_tank" => world_scripts::item_scripts::SummonBlackQirajiBattleTank,
    "spell_summon_goblin_bomb" => world_scripts::item_scripts::SummonGoblinBomb,
    "spell_harvest_silithid_egg" => world_scripts::npcs_special::HarvestSilithidEgg,
    "spell_linkens_boomerang" => world_scripts::spell_item_vmangos::LinkensBoomerang,
    "spell_arcane_cloaking" => world_scripts::spell_scripts::ArcaneCloaking,
    "spell_gameobject_call_for_help_on_usage" => world_scripts::spell_scripts::GameobjectCallForHelpOnUsage,
    // One Rust script covers both of upstream's caster-threat-halving names.
    "spell_net_guard" => world_scripts::spell_scripts::HalveCasterThreat,
    "spell_hate_to_half" => world_scripts::spell_scripts::HalveCasterThreat,
    "spell_instill_lord_valthalaks_spirit" => world_scripts::spell_scripts::InstillLordValthalaksSpirit,
    "spell_melodious_rapture" => world_scripts::spell_scripts::MelodiousRapture,
    "spell_random_aggro" => world_scripts::spell_scripts::RandomAggro,
    "spell_random_aggro_1000000" => world_scripts::spell_scripts::RandomAggro1000000,
    "spell_retaliation_creature" => world_scripts::spell_scripts::RetaliationCreature,
    "spell_scourge_strike" => world_scripts::spell_scripts::ScourgeStrike,
    "spell_effect_summon_no_follow_movement" => world_scripts::spell_scripts::SummonNoFollowMovement,
    "spell_summon_water_elemental" => world_scripts::spell_scripts::SummonWaterElemental,
    "spell_wondervolt_trap" => world_scripts::spell_scripts::WondervoltTrap,
    "spell_hate_to_zero" => world_scripts::spell_scripts::ZeroCasterThreat,
}
auras {
    // upstream: classic/src/game/Spells/SpellAuras.cpp [Aura::TriggerSpell] case 23427.
    23_427 => eastern_kingdoms::blackwing_lair::SummonInfernals,
    // upstream: deadmines/deadmines.cpp UnarmedWoodcutter ("spell_unarmed_woodcutter", 6467 — a
    // Goblin Woodcarver's Axe Toss leaves him bare-handed until the Unarmed aura expires).
    6_467 => eastern_kingdoms::deadmines::UnarmedWoodcutter,
    // upstream: uldaman/boss_archaedas.cpp AwakenEarthenArchaedas (10252 Earthen Guardians + 10259
    // Earthen Dwarf — each roused statue sheds Stoned and joins Archaedas's fight).
    10_252 => eastern_kingdoms::uldaman::AwakenEarthenArchaedas,
    10_259 => eastern_kingdoms::uldaman::AwakenEarthenArchaedas,
    // upstream: boss_kazzak.cpp MarkOfLordKazzak (21056 — the mana burn detonates at empty mana)
    // and TwistedReflection (21063 — the marked target's damage reflects as a heal).
    21056 => eastern_kingdoms::boss_kazzak::MarkOfLordKazzak,
    21063 => eastern_kingdoms::boss_kazzak::TwistedReflection,
    // upstream: maraudon/boss_noxxion.cpp SummonNoxxionsSpawns (21708 — summons the spawnlings
    // and turns Noxxion unselectable while the dummy aura holds).
    21_708 => kalimdor::maraudon::NoxxionSpawnsAura,
    // upstream: temple_of_ahnqiraj/boss_skeram.cpp TrueFulfillment (785 — the mind control layers
    // a secondary buff on the charmed player as it lands).
    785 => kalimdor::temple_of_ahnqiraj::TrueFulfillment,
    // upstream: temple_of_ahnqiraj/boss_viscidus.cpp — Frost Weakness (25926) counts frost hits and
    // Freeze (25937) counts melee hits while frozen / resets when it thaws.
    25_926 => kalimdor::temple_of_ahnqiraj::ViscidusFrostWeakness,
    25_937 => kalimdor::temple_of_ahnqiraj::ViscidusFreeze,
    // upstream: temple_of_ahnqiraj/boss_twinemperors.cpp MutateBug (802 — Vek'nilash mutates a
    // qiraji bug: it turns hostile, gains Virulent Poison, and joins the fight).
    802 => kalimdor::temple_of_ahnqiraj::MutateBug,
    // upstream: temple_of_ahnqiraj/boss_huhuran.cpp HuhuranWyvernSting (26180 — nature damage when
    // the Wyvern Sting sleep ends).
    26_180 => kalimdor::temple_of_ahnqiraj::WyvernSting,
    // upstream: temple_of_ahnqiraj/boss_cthun.cpp DigestiveAcidPeriodic (26476 — every tick of the
    // stomach DoT lays down another stack, so the stomach is a clock).
    26_476 => kalimdor::temple_of_ahnqiraj::DigestiveAcidPeriodic,
    // upstream: zulgurubScripts.cpp WyvernStingAura ("spell_wyvern_sting_aura", 24335 — the ZG
    // trash twin: the expiring sleep hands over the 24336 damage DoT).
    24_335 => eastern_kingdoms::zulgurub::WyvernSting,
    // upstream: sunken_temple/sunken_templeScripts.cpp HexOfJammalanAura ("spell_hex_of_jammalan",
    // 12479 — on natural expiry Jammal'an transforms (12480) and charms (12483) the hexed target).
    12_479 => eastern_kingdoms::sunken_temple::HexOfJammalanAura,
    // upstream: naxxramas/boss_grobbulus.cpp MutatingInjection (28169 — bursts into clouds when it
    // leaves the player).
    28_169 => eastern_kingdoms::naxxramas::MutatingInjection,
    // upstream: naxxramas/boss_noth.cpp SummonSkeletonsNoth (29252 — the periodic trigger summons
    // three Plagued Warriors).
    29_252 => eastern_kingdoms::naxxramas::SummonSkeletonsNoth,
    // upstream: naxxramas/boss_sapphiron.cpp PeriodicIceBolt ("spell_sapphiron_icebolt_aura",
    // bound to 28522 — each tick grants the encased raider frost immunity 31800 and raises the
    // physical Ice Block 28535, whose model is what shelters the rest of the raid from Frost Breath).
    28_522 => eastern_kingdoms::naxxramas::PeriodicIceBolt,
    // upstream: naxxramas/boss_gothik.cpp SPELL_SUMMON_*_PERIODIC (28007/28009/28011 — each periodic
    // tick summons one living-side wave add at a random Sub-Boss Trigger; without these the balcony
    // phase spawns nothing and the spectral relay never fires).
    28_007 => eastern_kingdoms::naxxramas::SummonUnrelenting::trainee(),
    28_009 => eastern_kingdoms::naxxramas::SummonUnrelenting::knight(),
    28_011 => eastern_kingdoms::naxxramas::SummonUnrelenting::rider(),
    // upstream: RegisterSpellScript<ThreateningGaze>("spell_threatening_gaze") (24314 — Mandokir).
    24_314 => eastern_kingdoms::zulgurub::ThreateningGaze,
    // upstream: naxxramas/boss_thaddius.cpp ThaddiusCharge (28059/28084 — the periodic charge aura
    // re-stacks its damage buff to the same-charge crowd and pulses the charge damage).
    28_059 => eastern_kingdoms::naxxramas::ThaddiusCharge::positive(),
    28_084 => eastern_kingdoms::naxxramas::ThaddiusCharge::negative(),
    // upstream: naxxramas/boss_four_horsemen.cpp HorsemenMark (28832/28833/28834/28835 — each Mark
    // escalates its damage by the holder's stack).
    28_832 => eastern_kingdoms::naxxramas::HorsemenMark::for_spell(28_832),
    28_833 => eastern_kingdoms::naxxramas::HorsemenMark::for_spell(28_833),
    28_834 => eastern_kingdoms::naxxramas::HorsemenMark::for_spell(28_834),
    28_835 => eastern_kingdoms::naxxramas::HorsemenMark::for_spell(28_835),
    // upstream: naxxramas/boss_kelthuzad.cpp FrostBlast (27808 — each tick deals 26% of max health).
    27_808 => eastern_kingdoms::naxxramas::FrostBlast,
    // upstream: naxxramas/boss_sapphiron.cpp SapphironsWingBuffetDespawn (29330 — its tick despawns
    // the take-off Wing Buffet through 29336).
    29_330 => eastern_kingdoms::naxxramas::SapphironsWingBuffetDespawn,
    // upstream: SpellAuras.cpp `Aura::HandleAuraDummy` case 29104 (Anub'Rekhan's Aura — a raider
    // dying under it raises five Corpse Scarabs).
    29_104 => eastern_kingdoms::naxxramas::AnubRekhanAura,
    // upstream: blackrock_depths/blackrock_depths.cpp FiveFatFingerExplodingHeartTechnique (27673 —
    // Lefty's five-stack watch bursts into Exploding Heart once the victim steps off its mark).
    27_673 => eastern_kingdoms::blackrock_depths::FiveFatFingerExplodingHeartTechnique,
    // upstream: naxxramas/boss_faerlina.cpp WidowEmbrace (28732 — the aura half: on apply Faerlina
    // sheds her Enrage and answers with the 28797 cooldown handler).
    28_732 => eastern_kingdoms::naxxramas::WidowEmbrace,
    // upstream: temple_of_ahnqiraj/boss_ouro.cpp JustSummoned(NPC_DIRT_MOUND) (26642 on the
    // burrow's first mound — its tick raises the burrowed Ouro there and spends the mound).
    26_642 => kalimdor::temple_of_ahnqiraj::SummonOuroAtMound,
    // upstream: naxxramas/boss_heigan.cpp PlagueWaveController (29351 slow / 30114 fast — each tick
    // erupts the next floor quadrant in the sweep).
    29_351 => eastern_kingdoms::naxxramas::PlagueWaveController::slow(),
    30_114 => eastern_kingdoms::naxxramas::PlagueWaveController::fast(),
    // upstream: world/spell_scripts.cpp Stoned (10255 — petrify: flags+root on apply, recast 10254
    // on remove).
    10_255 => world_scripts::spell_scripts::Stoned,
    // upstream: world/spell_scripts.cpp IncreasedHealingDoneDummy (27855/28851/28853/28856 — flat
    // +healing-done at the healing-done bonus step).
    27_855 => world_scripts::spell_scripts::IncreasedHealingDoneDummy,
    28_851 => world_scripts::spell_scripts::IncreasedHealingDoneDummy,
    28_853 => world_scripts::spell_scripts::IncreasedHealingDoneDummy,
    28_856 => world_scripts::spell_scripts::IncreasedHealingDoneDummy,
    // upstream: world/spell_scripts.cpp IncreasedSpellDamageDoneDummy (27859/28857 — flat +spell-
    // damage-done; the affect-mask gate matches the C++ isAffectedOnSpell consult).
    27_859 => world_scripts::spell_scripts::IncreasedSpellDamageDoneDummy,
    28_857 => world_scripts::spell_scripts::IncreasedSpellDamageDoneDummy,
    // upstream: world/spell_scripts.cpp IllusionPassive (7131 — the illusion despawns 1s after it procs).
    7_131 => world_scripts::spell_scripts::IllusionPassive,
    // upstream: world/item_scripts.cpp AshbringerItemAura (28282 — casts/removes the 28442 reaction).
    28_282 => world_scripts::item_scripts::AshbringerItemAura,
    // upstream: world/item_scripts.cpp GDRPeriodicDamage (13493 — rolls its tick, bursts 13279 on expiry).
    13_493 => world_scripts::item_scripts::GdrPeriodicDamage,
    // upstream: world/item_scripts.cpp OrbOfDeception (16739 — morphs the holder to the opposite-faction
    // race/gender lookalike via the model-customization aura hook).
    16_739 => world_scripts::item_scripts::OrbOfDeception,
    // upstream: world/spell_scripts.cpp GreaterInvisibilityMob (16380 — forces a 1s detect pulse and
    // pounces on the first attackable enemy in detection range each tick).
    16_380 => world_scripts::spell_scripts::GreaterInvisibilityMob,
    // upstream: world/spell_scripts.cpp FoodAnimation (the eat auras — play the food munch visual kit
    // 406 each heartbeat). spell_scripts.sql binds `spell_food_animation` to these ids.
    433 => world_scripts::spell_scripts::FoodAnimation,
    434 => world_scripts::spell_scripts::FoodAnimation,
    435 => world_scripts::spell_scripts::FoodAnimation,
    1_127 => world_scripts::spell_scripts::FoodAnimation,
    1_129 => world_scripts::spell_scripts::FoodAnimation,
    1_131 => world_scripts::spell_scripts::FoodAnimation,
    2_639 => world_scripts::spell_scripts::FoodAnimation,
    5_004 => world_scripts::spell_scripts::FoodAnimation,
    5_005 => world_scripts::spell_scripts::FoodAnimation,
    5_006 => world_scripts::spell_scripts::FoodAnimation,
    5_007 => world_scripts::spell_scripts::FoodAnimation,
    6_410 => world_scripts::spell_scripts::FoodAnimation,
    7_737 => world_scripts::spell_scripts::FoodAnimation,
    9_177 => world_scripts::spell_scripts::FoodAnimation,
    10_256 => world_scripts::spell_scripts::FoodAnimation,
    10_257 => world_scripts::spell_scripts::FoodAnimation,
    18_124 => world_scripts::spell_scripts::FoodAnimation,
    18_229 => world_scripts::spell_scripts::FoodAnimation,
    18_230 => world_scripts::spell_scripts::FoodAnimation,
    18_231 => world_scripts::spell_scripts::FoodAnimation,
    18_232 => world_scripts::spell_scripts::FoodAnimation,
    18_233 => world_scripts::spell_scripts::FoodAnimation,
    18_234 => world_scripts::spell_scripts::FoodAnimation,
    21_149 => world_scripts::spell_scripts::FoodAnimation,
    22_731 => world_scripts::spell_scripts::FoodAnimation,
    24_005 => world_scripts::spell_scripts::FoodAnimation,
    24_707 => world_scripts::spell_scripts::FoodAnimation,
    24_800 => world_scripts::spell_scripts::FoodAnimation,
    24_869 => world_scripts::spell_scripts::FoodAnimation,
    25_660 => world_scripts::spell_scripts::FoodAnimation,
    25_695 => world_scripts::spell_scripts::FoodAnimation,
    25_697 => world_scripts::spell_scripts::FoodAnimation,
    25_700 => world_scripts::spell_scripts::FoodAnimation,
    25_702 => world_scripts::spell_scripts::FoodAnimation,
    25_886 => world_scripts::spell_scripts::FoodAnimation,
    25_888 => world_scripts::spell_scripts::FoodAnimation,
    25_990 => world_scripts::spell_scripts::FoodAnimation,
    26_030 => world_scripts::spell_scripts::FoodAnimation,
    26_260 => world_scripts::spell_scripts::FoodAnimation,
    26_263 => world_scripts::spell_scripts::FoodAnimation,
    26_401 => world_scripts::spell_scripts::FoodAnimation,
    26_472 => world_scripts::spell_scripts::FoodAnimation,
    26_474 => world_scripts::spell_scripts::FoodAnimation,
    28_616 => world_scripts::spell_scripts::FoodAnimation,
    29_008 => world_scripts::spell_scripts::FoodAnimation,
    29_038 => world_scripts::spell_scripts::FoodAnimation,
    29_055 => world_scripts::spell_scripts::FoodAnimation,
    29_073 => world_scripts::spell_scripts::FoodAnimation,
    // upstream: world/spell_scripts.cpp DrinkAnimation (the drink auras — play the drink sip visual
    // kit 438 each heartbeat). spell_scripts.sql binds `spell_drink_animation` to these ids.
    833 => world_scripts::spell_scripts::DrinkAnimation,
    18_140 => world_scripts::spell_scripts::DrinkAnimation,
    23_698 => world_scripts::spell_scripts::DrinkAnimation,
    24_355 => world_scripts::spell_scripts::DrinkAnimation,
    25_696 => world_scripts::spell_scripts::DrinkAnimation,
    25_701 => world_scripts::spell_scripts::DrinkAnimation,
    25_703 => world_scripts::spell_scripts::DrinkAnimation,
    25_887 => world_scripts::spell_scripts::DrinkAnimation,
    25_889 => world_scripts::spell_scripts::DrinkAnimation,
    26_261 => world_scripts::spell_scripts::DrinkAnimation,
    26_402 => world_scripts::spell_scripts::DrinkAnimation,
    26_473 => world_scripts::spell_scripts::DrinkAnimation,
    26_475 => world_scripts::spell_scripts::DrinkAnimation,
    29_007 => world_scripts::spell_scripts::DrinkAnimation,
    29_039 => world_scripts::spell_scripts::DrinkAnimation,
    // upstream (vmangos): spells/spell_special.cpp CannibalizeAura (20578 — the eating animation
    // channel: loops the cannibalize emote each tick, clears it on removal). cmangos inert/missing.
    20_578 => world_scripts::spell_special_vmangos::CannibalizeAura,
    // upstream: SpellAuras.cpp Aura::HandleAuraDummy's AT-REMOVE `IsQuestTameSpell` arm — the
    // twelve *Taming the Beast* rod channels, each handing over to its paired quest-tame spell as
    // the 20 s channel's dummy aura leaves the beast.
    19_548 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_548),
    19_674 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_674),
    19_687 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_687),
    19_688 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_688),
    19_689 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_689),
    19_692 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_692),
    19_693 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_693),
    19_694 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_694),
    19_696 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_696),
    19_697 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_697),
    19_699 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_699),
    19_700 => world_scripts::taming_the_beast::QuestTameRodChannel::for_rod(19_700),
    // upstream: ClassScripts/Hunter.cpp TamingPetRodAura ("spell_taming_pet_rod", bound by
    // sql/scriptdev2/spell.sql to exactly these twelve quest-tame spells — the charmed beast heels
    // at the hunter, and an expired charm force-despawns it).
    19_597 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_676 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_677 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_678 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_679 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_680 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_681 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_682 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_683 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_684 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_685 => world_scripts::taming_the_beast::TamingPetRodAura,
    19_686 => world_scripts::taming_the_beast::TamingPetRodAura,
}
aura_names {
    // The aura-side half of `spell_names` (upstream's `m_auraScriptStringMap`); the same
    // parameterised-script exclusions apply — `HorsemenMark::for_spell`,
    // `PlagueWaveController::slow`, `ThaddiusCharge::positive`, `SummonUnrelenting::trainee` and
    // `QuestTameRodChannel::for_rod` stay id-bound only.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    // upstream: temple_of_ahnqiraj/boss_cthun.cpp CThunMouthTentacle (26332 — the ride's effect-0
    // aura ending ports its rider into the stomach through 26220).
    "spell_cthun_mouth_tentacle" => kalimdor::temple_of_ahnqiraj::CThunMouthTentacle,
    // upstream: temple_of_ahnqiraj/boss_cthun.cpp PeriodicSummonEyeTrigger (26152 on the Eye,
    // 26769 on the body — each tick casts the eight compass-bearing Eye Tentacle summons).
    "spell_cthun_periodic_eye_trigger" => kalimdor::temple_of_ahnqiraj::PeriodicSummonEyeTrigger,
    // upstream: temple_of_ahnqiraj/boss_ouro.cpp PeriodicScarabTrigger (26619 — a Dirt Mound's
    // tick casts the scarab summon 26060 itself).
    "spell_periodic_scarab_trigger" => kalimdor::temple_of_ahnqiraj::PeriodicScarabTrigger,
    // upstream: molten_core/molten_coreScripts.cpp FireBlossom (19636).
    "spell_fire_blossom" => eastern_kingdoms::molten_core::FireBlossom,
    // upstream: blackwing_lair/boss_razorgore.cpp PossessRazorgore (19832 — Mind Exhaustion on the
    // possessor and Dragon Orb on Razorgore as it lands; the visual and the shrink go as it ends).
    "spell_possess_razorgore" => eastern_kingdoms::blackwing_lair::PossessRazorgore,
    "spell_five_fat_finger_exploding_heart_technique"
        => eastern_kingdoms::blackrock_depths::FiveFatFingerExplodingHeartTechnique,
    "spell_mark_of_lord_kazzak" => eastern_kingdoms::boss_kazzak::MarkOfLordKazzak,
    "spell_twisted_reflection" => eastern_kingdoms::boss_kazzak::TwistedReflection,
    "spell_unarmed_woodcutter" => eastern_kingdoms::deadmines::UnarmedWoodcutter,
    "spell_kel_thuzad_frost_blast" => eastern_kingdoms::naxxramas::FrostBlast,
    "spell_grobbulus_mutating_injection" => eastern_kingdoms::naxxramas::MutatingInjection,
    "spell_sapphiron_icebolt_aura" => eastern_kingdoms::naxxramas::PeriodicIceBolt,
    "spell_sapphiron_despawn_buffet" => eastern_kingdoms::naxxramas::SapphironsWingBuffetDespawn,
    "spell_summon_skeletons_noth" => eastern_kingdoms::naxxramas::SummonSkeletonsNoth,
    "spell_faerlina_widow_embrace" => eastern_kingdoms::naxxramas::WidowEmbrace,
    "spell_hex_of_jammalan" => eastern_kingdoms::sunken_temple::HexOfJammalanAura,
    "spell_awaken_earthen_archaedas" => eastern_kingdoms::uldaman::AwakenEarthenArchaedas,
    "spell_threatening_gaze" => eastern_kingdoms::zulgurub::ThreateningGaze,
    "spell_wyvern_sting_aura" => eastern_kingdoms::zulgurub::WyvernSting,
    "spell_summon_noxxions_spawns" => kalimdor::maraudon::NoxxionSpawnsAura,
    "spell_mutate_bug" => kalimdor::temple_of_ahnqiraj::MutateBug,
    "spell_true_fulfillment" => kalimdor::temple_of_ahnqiraj::TrueFulfillment,
    "spell_viscidus_freeze" => kalimdor::temple_of_ahnqiraj::ViscidusFreeze,
    "spell_viscidus_frost_weakness" => kalimdor::temple_of_ahnqiraj::ViscidusFrostWeakness,
    // Upstream spells this one `spell_huhuran_wyvern_string` — the typo is in the C++
    // `RegisterSpellScript` call, so it is the name a `spell_scripts` row has to use.
    "spell_huhuran_wyvern_string" => kalimdor::temple_of_ahnqiraj::WyvernSting,
    "spell_ashbringer_item" => world_scripts::item_scripts::AshbringerItemAura,
    "spell_gdr_periodic" => world_scripts::item_scripts::GdrPeriodicDamage,
    "spell_orb_of_deception" => world_scripts::item_scripts::OrbOfDeception,
    "spell_drink_animation" => world_scripts::spell_scripts::DrinkAnimation,
    "spell_food_animation" => world_scripts::spell_scripts::FoodAnimation,
    // Upstream renamed `GreaterInvisibilityMob` to `DetectThroughInvisibilityMob`; this DB
    // generation still carries the old `spell_greater_invisibility_mob` rows, which is why 16380
    // stays id-bound as well.
    "spell_detect_through_invisibility_mob" => world_scripts::spell_scripts::GreaterInvisibilityMob,
    "spell_illusion_passive" => world_scripts::spell_scripts::IllusionPassive,
    "spell_increased_healing_done_dummy" => world_scripts::spell_scripts::IncreasedHealingDoneDummy,
    "spell_increased_spell_damage_done_dummy"
        => world_scripts::spell_scripts::IncreasedSpellDamageDoneDummy,
    "spell_shroud_of_death" => world_scripts::spell_scripts::ShroudOfDeath,
    "spell_stoned" => world_scripts::spell_scripts::Stoned,
    "spell_taming_pet_rod" => world_scripts::taming_the_beast::TamingPetRodAura,
}
events {
    // upstream: naxxramas/naxxramas.cpp `event_naxxramas` 10495 (`EVENT_ID_DECIMATE` — Decimate's
    // SEND_EVENT marches the Zombie Chow onto Gluth; the DB event script still runs after it).
    10_495 => eastern_kingdoms::naxxramas::DecimateEvent,
    // upstream: vmangos thousand_needles.cpp `event_test_of_endurance` — event 747 (the Harpy
    // Foodstuffs GOOBER 20447, data2=747, quest 1150) summons Grenka's harpy-wave challenge.
    // cmangos inert/missing. NOTE: `use_goober` currently fires only the DB event-script path
    // (`start_dbscript`), not `dispatch_event_script`, so this native handler stays dormant until
    // the goober-use path also dispatches native events.
    747 => kalimdor::thousand_needles::TestOfEnduranceEvent,
    // upstream: darkshore.cpp `scripted_event_id` 3938 → event_purify_food.
    3938 => kalimdor::darkshore::EventPurifyFood,
    // upstream: azshara.cpp `event_arcanite_buoy` (9542 — using the buoy summons Maws).
    9542 => kalimdor::azshara::ArcaniteBuoy,
    // upstream: uldaman/instance_uldaman.cpp `event_spell_altar_boss_aggro` — the Altar of The
    // Keepers (SEND_EVENT 2228, ritual spell 11568) starts the Stone Keeper awaken event, and the
    // Altar of Archaedas (SEND_EVENT 2268, spell 10340) wakes Archaedas.
    2228 => eastern_kingdoms::uldaman::EventAltarKeeper,
    2268 => eastern_kingdoms::uldaman::EventAltarArchaedas,
    // upstream: zulfarrak.cpp `ProcessEventId_event_go_zulfarrak_gong` (2488 — the Gong of
    // Zul'Farrak, gated on the Gahz'rilla slot; the handler consumes the event and the instance
    // runs the summon row natively).
    2488 => kalimdor::zulfarrak::GongOfZulfarrak,
    // upstream: zulfarrak.cpp `ProcessEventId_event_spell_unlocking` (2609 — the Executioner's
    // Key starting the pyramid event; the paired spell veto keeps it one-shot).
    2609 => kalimdor::zulfarrak::UnlockingEvent,
    // upstream: blackrock_spire.cpp `event_spell_altar_emberseer` (SEND_EVENT 4884 — the altar frees
    // the Incarcerators and starts Pyroguard Emberseer growing).
    4884 => eastern_kingdoms::blackrock_spire::AltarOfEmberseer,
    // upstream: scholomance/instance_scholomance.cpp `event_spell_gandling_shadow_portal` — each of
    // the six room events seals that boss-room gate behind a Shadow-Portal'd player (the event's
    // dbscript summons the Risen Guardians the instance then traps in).
    5618 => eastern_kingdoms::scholomance::GandlingPortal { event_id: 5618 },
    5619 => eastern_kingdoms::scholomance::GandlingPortal { event_id: 5619 },
    5620 => eastern_kingdoms::scholomance::GandlingPortal { event_id: 5620 },
    5621 => eastern_kingdoms::scholomance::GandlingPortal { event_id: 5621 },
    5622 => eastern_kingdoms::scholomance::GandlingPortal { event_id: 5622 },
    5623 => eastern_kingdoms::scholomance::GandlingPortal { event_id: 5623 },
    // The Dawn's Gambit flask waking the Viewing Room (students + Marduk + Vectus turn Scourge).
    5140 => eastern_kingdoms::scholomance::DawnGambit,
    // upstream: sunken_temple/sunken_templeScripts.cpp `event_antalarion_statue_activation` — the six
    // Atal'ai statues, activated in order (S, N, SW, SE, NW, NE) to summon Atal'alarion.
    3094 => eastern_kingdoms::sunken_temple::AntalarionStatue { event_id: 3094 },
    3095 => eastern_kingdoms::sunken_temple::AntalarionStatue { event_id: 3095 },
    3097 => eastern_kingdoms::sunken_temple::AntalarionStatue { event_id: 3097 },
    3098 => eastern_kingdoms::sunken_temple::AntalarionStatue { event_id: 3098 },
    3099 => eastern_kingdoms::sunken_temple::AntalarionStatue { event_id: 3099 },
    3100 => eastern_kingdoms::sunken_temple::AntalarionStatue { event_id: 3100 },
    // upstream: sunken_temple/sunken_templeScripts.cpp `event_avatar_of_hakkar` — spell 12346
    // "Awaken the Soulflayer" (the Egg of Hakkar at the altar) sends event 8502, which starts the
    // Avatar summoning ritual (`scripted_event_id` 8502).
    8502 => eastern_kingdoms::sunken_temple::AvatarOfHakkarEvent,
    // upstream: dire_maul/dire_maul.cpp `event_spells_warlock_dreadsteed` — the Dreadsteed quest's
    // two SEND_EVENTs: 8420 opens the ritual (summon the wave mob + J'eevee, IN_PROGRESS), 8428
    // closes it (SPECIAL → DONE).
    8420 => kalimdor::dire_maul::DreadsteedRitualEvent { event_id: 8420 },
    8428 => kalimdor::dire_maul::DreadsteedRitualEvent { event_id: 8428 },
    // upstream: the_barrens.cpp `event_the_principle_source` (5246 — the player's "Draw Water
    // Sample" spell 19565 summons three Burning Blade Toxicologists that turn on them).
    5246 => kalimdor::the_barrens::EventThePrincipleSource,
    // upstream: hinterlands.cpp `event_wildhammer_message` (8608 — reading the Wildhammer message
    // flags the reader for PvP, strips PvP-cancel buffs, and sets Falstad yelling about invaders).
    8608 => eastern_kingdoms::hinterlands::EventWildhammerMessage,
    // upstream: temple_of_ahnqiraj.cpp `event_cthun_reset` (9738 — the `SEND_EVENT` effect of spell
    // 26257 "Check Reset"; the chamber trigger's reset probe fails C'Thun's encounter).
    9738 => kalimdor::temple_of_ahnqiraj::EventCthunReset,
    // upstream: blackwing_lair.cpp `event_weekly_chromatic_selection` — the twenty `SEND_EVENT`
    // sub-spells of Dragondog Breath Selection (23195) and Nefarian Tunnel Selection (23343) each
    // pin one half of the lockout's fixed choice onto the instance. Chromaggus's two breaths
    // (8446-8450 left, 8451-8455 right) and Nefarian's two drakonid tunnels (8520-8524 left,
    // 8525-8529 right) are rolled ONCE and reused for the instance's lifetime.
    // upstream: boss_razorgore.cpp `event_razorgore_possess` (8302 — Possess's SEND_EVENT: the orb
    // trigger casts the possess visual; consumes the event).
    8302 => eastern_kingdoms::blackwing_lair::RazorgorePossessEvent,
    8446 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8446 },
    8447 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8447 },
    8448 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8448 },
    8449 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8449 },
    8450 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8450 },
    8451 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8451 },
    8452 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8452 },
    8453 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8453 },
    8454 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8454 },
    8455 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8455 },
    8520 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8520 },
    8521 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8521 },
    8522 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8522 },
    8523 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8523 },
    8524 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8524 },
    8525 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8525 },
    8526 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8526 },
    8527 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8527 },
    8528 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8528 },
    8529 => eastern_kingdoms::blackwing_lair::WeeklyChromaticSelection { event_id: 8529 },
}
area_triggers {
    // upstream: sunken_temple/sunken_templeScripts.cpp `at_shade_of_eranikus` (areatrigger 4016) —
    // summons Malfurion for a player on the Eranikus quest chain.
    4016 => eastern_kingdoms::sunken_temple::ShadeOfEranikus,
    // upstream: the_barrens.cpp `AreaTrigger_at_twiggy_flathead` (areatrigger 522) — starts the Affray.
    522 => kalimdor::the_barrens::AtTwiggyFlathead,
    // upstream: dustwallow_marsh.cpp `at_sentry_point` (areatrigger 302) — teleports Archmage Tervosh
    // into Sentry Point for a player on The Missing Diplomat (part 14).
    302 => kalimdor::dustwallow_marsh::SentryPoint,
    // upstream: blackrock_spire `AreaTrigger_at_blackrock_spire` (areatrigger 2046) — a player carrying
    // the Seal of Ascension opens the door to the upper spire. Fires alongside the instance's
    // room-event sort on the same trigger (the map-script hook keys separately).
    2046 => eastern_kingdoms::blackrock_spire::UbrsSealDoor,
    // upstream: scarlet_monastery/instance_scarlet_monastery.cpp `AreaTrigger_at_cathedral_entrance`
    // (areatrigger 4089) — a Corrupted Ashbringer wielder crossing the Cathedral entrance starts
    // the Ashbringer event (friendly cathedral + Mograine's confession chain).
    4089 => eastern_kingdoms::scarlet_monastery::CathedralEntrance,
    // upstream: world/areatrigger_scripts.cpp `at_scent_larkorwi` (1726–1740 — quest 4291; each scent
    // trigger summons a Larkorwi Mate). One binding per trigger id (the registry keys by id).
    // upstream: zulfarrak.cpp `AreaTrigger_at_zulfarrak` (1447 — approaching Antu'sul's chamber
    // sends him at the crossing player while his slot is untouched or wiped).
    1447 => kalimdor::zulfarrak::AntusulChamberTrigger,
    // upstream: blackrock_depths.cpp `AreaTrigger_at_shadowforge_bridge` (1786 — the first living
    // non-GM player on the Shadowforge bridge springs the two-Guardman ambush, once per instance).
    1786 => eastern_kingdoms::blackrock_depths::ShadowforgeBridge,
    1726 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1727 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1728 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1729 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1730 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1731 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1732 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1733 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1734 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1735 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1736 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1737 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1738 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1739 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    1740 => world_scripts::areatrigger_scripts::ScentOfLarkorwi,
    // upstream: world/areatrigger_scripts.cpp `at_ancient_leaf` (3587 — quest 7632, the Call Ancients).
    3587 => world_scripts::areatrigger_scripts::AncientLeaf,
    // upstream: world/areatrigger_scripts.cpp `at_childrens_week_spot` (3546–3552 — each orphan-visit
    // quest; one binding per spot carrying its orphan pet + quest row, `TriggerOrphanSpell[i]`).
    3546 => world_scripts::areatrigger_scripts::ChildrensWeekSpot { mini_pet: 14_305, quest: 1479 },
    3547 => world_scripts::areatrigger_scripts::ChildrensWeekSpot { mini_pet: 14_444, quest: 1800 },
    3548 => world_scripts::areatrigger_scripts::ChildrensWeekSpot { mini_pet: 14_305, quest: 1558 },
    3549 => world_scripts::areatrigger_scripts::ChildrensWeekSpot { mini_pet: 14_444, quest: 911 },
    3550 => world_scripts::areatrigger_scripts::ChildrensWeekSpot { mini_pet: 14_444, quest: 910 },
    3552 => world_scripts::areatrigger_scripts::ChildrensWeekSpot { mini_pet: 14_305, quest: 1687 },
    // upstream: world/areatrigger_scripts.cpp `at_ravenholdt` (3066 — quest 6681, Lord Ravenholdt).
    3066 => world_scripts::areatrigger_scripts::Ravenholdt,
    // upstream: world/areatrigger_scripts.cpp `at_huldar_miran` (171 — quest 273, the Dark Iron ambush).
    171 => world_scripts::areatrigger_scripts::HuldarMiran,
    // upstream: world/areatrigger_scripts.cpp `at_twilight_grove` (4017 — quest 8735, Twilight Corrupter).
    4017 => world_scripts::areatrigger_scripts::TwilightGrove,
    // upstream: world/areatrigger_scripts.cpp `at_wondervolt` (4026–4032 — the Winter Veil zap pads
    // springing the PX-238 Wondervolt trap, skipping an already-costumed player).
    4026 => world_scripts::areatrigger_scripts::Wondervolt,
    4027 => world_scripts::areatrigger_scripts::Wondervolt,
    4028 => world_scripts::areatrigger_scripts::Wondervolt,
    4029 => world_scripts::areatrigger_scripts::Wondervolt,
    4030 => world_scripts::areatrigger_scripts::Wondervolt,
    4031 => world_scripts::areatrigger_scripts::Wondervolt,
    4032 => world_scripts::areatrigger_scripts::Wondervolt,
    // upstream: world/areatrigger_scripts.cpp `at_stormwind_recruiter` (2746 — pokes Justine
    // Demalier's EventAI received-event so she greets an eligible Alliance recruit).
    2746 => world_scripts::areatrigger_scripts::StormwindRecruiter,
    // upstream: world/areatrigger_scripts.cpp `at_hive_tower` (3146 — summons three Hive'Ashi Drones
    // and arms the Kalimdor map's 5-minute TYPE_HIVE reset timer).
    3146 => world_scripts::areatrigger_scripts::HiveTower,
    // upstream: world/areatrigger_scripts.cpp `at_murkdeep` (1966 — starts the Darkshore Murkdeep
    // escalation by raising the Kalimdor map's TYPE_MURKDEEP slot, which scatters three coastrunners).
    1966 => world_scripts::areatrigger_scripts::Murkdeep,
    // upstream: temple_of_ahnqiraj/boss_cthun.cpp `AreaTrigger_at_stomach_cthun` (4033/4034/4036 —
    // the only way out of C'Thun's stomach: the platform flings you up, the ceiling drops you at
    // his foot, his foot knocks you clear and ends the Digestive Acid). One C++ handler switching
    // on the trigger id; the registry keys by id, so it is three types.
    4033 => kalimdor::temple_of_ahnqiraj::AtStomachPlatform,
    4034 => kalimdor::temple_of_ahnqiraj::AtStomachCeiling,
    4036 => kalimdor::temple_of_ahnqiraj::AtStomachFoot,
}
go_uses {
    // upstream: vmangos silithus.cpp `go_crystalline_tear` (`QuestAcceptGO_crystalline_tear`) —
    // accepting "A Pawn on the Eternal Board" (8519) at 180633 summons Anachronos for the cinematic
    // via the `on_quest_accept` hook (cmangos inert/missing).
    180_633 => kalimdor::silithus::CrystallineTear,
    // upstream: vmangos thousand_needles.cpp `go_panther_cage` (176195 — frees the Enraged
    // Panther onto the player for "Hypercapacitor Gizmo"; cmangos inert/missing).
    176_195 => kalimdor::thousand_needles::GoPantherCage,
    // upstream: vmangos tanaris.cpp `go_inconspicuous_landmark` (142194 — springs the Cuergo's
    // Gold pirate ambush; cmangos inert/missing).
    142_194 => kalimdor::tanaris::GoInconspicuousLandmark,
    // upstream: sunken_temple/sunken_templeScripts.cpp `go_eternal_flame` — dousing an Eternal Flame
    // counts toward the Avatar of Hakkar while the ritual is in progress.
    148_418 | 148_419 | 148_420 | 148_421 => eastern_kingdoms::sunken_temple::EternalFlame,
    // upstream: stratholme/stratholmeScripts.cpp `go_service_gate` — its use sends Barthilas fleeing.
    175_368 => eastern_kingdoms::stratholme::ServiceGate,
    // upstream: stratholme/stratholmeScripts.cpp `go_gauntlet_gate` — its first use starts the
    // Baron's 45-minute run.
    175_357 => eastern_kingdoms::stratholme::GauntletGate,
    // upstream: stratholme/stratholmeScripts.cpp `go_stratholme_postbox` — opening a postbox spawns
    // Undead Postmen; the third (after two ready the event) summons Postmaster Malown.
    176_346 | 176_349 | 176_350 | 176_351 | 176_352 | 176_353
        => eastern_kingdoms::stratholme::StratholmePostbox,
    // upstream: blackwing_lair/boss_razorgore.cpp — the Orb of Domination (possess Razorgore).
    177_808 => eastern_kingdoms::blackwing_lair::OrbOfDomination,
    // upstream: the `Orb of Command` questgiver GO (179879) — a completed-attunement click casts the
    // BWL entrance teleport (23460). cmangos/vmangos gossip_menu 6001 + gossip-script cast; the port
    // has no GO-gossip pipeline, so the teleport is bound natively here.
    179_879 => eastern_kingdoms::blackwing_lair::OrbOfCommand,
    // upstream: moonglade.cpp `GOUse_go_omen_cluster` — a festival Cluster Launcher's use tallies a
    // rocket toward summoning the Lunar Festival boss Omen (drives `TYPE_OMEN` on the Kalimdor map).
    180_859 => kalimdor::moonglade::GoOmenCluster,
    // upstream: darkshore.cpp `GOUse_go_furbolg_food` on the Blackwood food stores.
    175_329 | 175_330 | 175_331 => kalimdor::darkshore::GoFurbolgFood,
    // upstream: vmangos darkshore.cpp `go_beached_quest` (`QuestAcceptGO_beached_sea`) — accepting a
    // coastal-salvage quest at a beached carcass hands over the matching salvage item. Bound to every
    // carcass GO that starts one of quests 4722/4723/4725/4727/4728/4730/4731/4732/4733 (cmangos
    // inert/missing).
    175_226 | 175_227 | 175_230 | 175_233 | 176_190 | 176_191 | 176_196 | 176_197 | 176_198
        => kalimdor::darkshore::GoBeachedQuest,
    // upstream: feralas.cpp `GOUse_go_cage_door` on the Grim Totem cage doors.
    143_979 => kalimdor::feralas::GoCageDoor,
    // upstream: ashenvale.cpp `GOUse_go_naga_brazier`.
    178_247 => kalimdor::ashenvale::GoNagaBrazier,
    // upstream: winterspring.cpp `GOUse_go_elune_fire` (the torches + the altar).
    177_417 | 177_404 => kalimdor::winterspring::GoEluneFire,
    // upstream: tirisfal_glades.cpp `go_mausoleum_door` / `go_mausoleum_trigger` (rouse Ulag).
    176_594 => eastern_kingdoms::tirisfal_glades::GoMausoleumDoor,
    104_593 => eastern_kingdoms::tirisfal_glades::GoMausoleumTrigger,
    // upstream: world/war_effort.cpp `go_scarab_gong` (the gather→war transition at the Gates).
    180_717 => world_scripts::war_effort::ScarabGong,
    // upstream: blackfathom_deeps/instance_blackfathom_deeps.cpp `go_fire_of_akumai` (the 4 shrine
    // fires that drive the wave event) + `go_fathom_stone` (summons Baron Aquanis).
    21_118 | 21_119 | 21_120 | 21_121 => kalimdor::blackfathom_deeps::GoFireOfAkumai,
    177_964 => kalimdor::blackfathom_deeps::GoFathomStone,
    // upstream: razorfen_downs/instance_razorfen_downs.cpp `event_go_tutenkash_gong` (the Gong).
    148_917 => kalimdor::razorfen_downs::GongOfTutenkash,
    // upstream: ruins_of_ahnqiraj/boss_ossirian.cpp `go_ossirian_crystal` (weakens Ossirian).
    180_619 => kalimdor::ruins_of_ahnqiraj::OssirianCrystalGoUse,
    // upstream: gnomeregan/boss_thermaplugg.cpp `go_gnomeface_button` (quiets the matching face).
    142_214 => eastern_kingdoms::gnomeregan::GnomeFaceButton(0),
    142_215 => eastern_kingdoms::gnomeregan::GnomeFaceButton(1),
    142_216 => eastern_kingdoms::gnomeregan::GnomeFaceButton(2),
    142_217 => eastern_kingdoms::gnomeregan::GnomeFaceButton(3),
    142_218 => eastern_kingdoms::gnomeregan::GnomeFaceButton(4),
    142_219 => eastern_kingdoms::gnomeregan::GnomeFaceButton(5),
    // upstream: deadmines/deadmines.cpp `go_defias_cannon` (fires the Iron Clad Door event).
    16_398 => eastern_kingdoms::deadmines::GoDefiasCannon,
    // upstream: naxxramas/boss_anubrekhan.cpp `go_anub_door` (opening it greets Anub'Rekhan in).
    181_126 => eastern_kingdoms::naxxramas::AnubDoor,
    // upstream: naxxramas/boss_sapphiron.cpp `go_sapphiron_birth` (lighting the blood summons Sapphiron).
    181_356 => eastern_kingdoms::naxxramas::SapphironBirth,
    // upstream: blackrock_depths.cpp `go_bar_ale_mug` (stealing a Grim Guzzler mug/boar rouses Plugger).
    165_738 | 165_739 => eastern_kingdoms::blackrock_depths::BarAleMug,
    // upstream: blackrock_depths.cpp `go_relic_coffer_door` (the 12 Relic Vault coffers → Doomgrip).
    174_554 | 174_555 | 174_556 | 174_557 | 174_558 | 174_559 | 174_560 | 174_561 | 174_562
        | 174_563 | 174_564 | 174_566 => eastern_kingdoms::blackrock_depths::RelicCofferDoor,
    // upstream: blackrock_depths.cpp `go_shadowforge_brazier` (the 2 Lyceum braziers → Iron Hall).
    174_744 | 174_745 => eastern_kingdoms::blackrock_depths::ShadowforgeBrazier,
    // upstream: blackrock_depths.cpp `go_bar_beer_keg` (smashing the 3 kegs storms Hurley's gang in).
    164_911 => eastern_kingdoms::blackrock_depths::BarBeerKeg,
    // upstream: blackrock_spire.cpp `go_father_flame` (the Rookery brazier arms the Flamewreath waves).
    175_245 => eastern_kingdoms::blackrock_spire::FatherFlameBrazier,
    // upstream: zulgurub/boss_arlokk.cpp `go_gong_of_bethekk` (rings to start Arlokk's encounter).
    180_526 => eastern_kingdoms::zulgurub::GongOfBethekk,
    // upstream: molten_core/molten_coreScripts.cpp `go_molten_core_rune` (each rune douses a boss
    // slot to SPECIAL; all seven summon Majordomo). Bound per rune entry with the slot it douses.
    176_956 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 1 }, // Kress → Magmadar
    176_957 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 2 }, // Mohn → Gehennas
    176_955 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 3 }, // Blaz → Garr
    176_953 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 4 }, // Mazj → Shazzrah
    176_952 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 5 }, // Zeth → Geddon
    176_954 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 6 }, // Theri → Golemagg
    176_951 => eastern_kingdoms::molten_core::GoMoltenCoreRune { boss_type: 7 }, // Koro → Sulfuron
    // upstream: world/go_scripts.cpp `go_unadorned_spike` — mounting Rend Blackhand's head has
    // Thrall bless the Horde city-wide with Warchief's Blessing.
    175_787 => world_scripts::go_scripts::GoUnadornedSpike,
    // upstream: world/go_scripts.cpp `go_andorhal_tower` — lighting a Western Plaguelands watchtower
    // torch credits its hidden objective creature, gated on the "All Along the Watchtowers" quests.
    176_094 => world_scripts::go_scripts::GoAndorhalTower { kill_credit: 10_902 },
    176_095 => world_scripts::go_scripts::GoAndorhalTower { kill_credit: 10_903 },
    176_096 => world_scripts::go_scripts::GoAndorhalTower { kill_credit: 10_904 },
    176_097 => world_scripts::go_scripts::GoAndorhalTower { kill_credit: 10_905 },
    // upstream: vmangos arathi_highlands.cpp `go_arathi_cannon_fire` (113529 — the Death From Below
    // cannon trap; its only job is to consume the use so the generic trap is inert). cmangos
    // inert/missing.
    113_529 => eastern_kingdoms::arathi_highlands::GoArathiCannonFire,
    // upstream: vmangos hinterlands.cpp `go_lards_picnic_basket` (179910 — a goober that springs
    // three Vilebranch Kidnappers onto the looter). cmangos inert/missing.
    179_910 => eastern_kingdoms::hinterlands::LardsPicnicBasket,
    // upstream: vmangos hillsbrad_foothills.cpp `go_helcular_s_grave` (1767 — the quest turn-in
    // raises Helcular's Remains). cmangos inert/missing.
    1_767 => eastern_kingdoms::hillsbrad_foothills::HelcularsGrave,
    // upstream: desolace.cpp `go_hand_of_iruxos_crystal` (176581 — using the crystal for quest 5381
    // conjures a hostile Demon Spirit alongside the goober quest-credit).
    176_581 => kalimdor::desolace::GoHandOfIruxosCrystal,
}
gameobjects {
    // upstream (vmangos): silithus.cpp `npc_Geologist_LarksbaneAI` case 2 — the Glyphed Crystal
    // Prism (180514) pulses its glyph animation when "used" during the ritual. cmangos inert/missing.
    180_514 => kalimdor::silithus::GoGlyphedCrystalPrism,
    // upstream (vmangos): eastern_plaguelands.cpp `go_darrowshire_trigger` (177526) — the Relic
    // Bundle's trigger; on spawn it summons the Darrowshire battle controller. cmangos inert/missing.
    // NOTE: the wild-summoned GO this binds to does not yet receive `on_spawn` (see the module doc),
    // so the event is bound but dormant until that engine hook is wired.
    177_526 => eastern_kingdoms::battle_of_darrowshire::GoDarrowshireTrigger,
    // upstream: world/scourge_invasion.cpp — the summon-circle conjures a Necrotic Shard.
    181_136 => world_scripts::scourge_invasion::GoSummonCircle,
    // upstream: world/scourge_invasion.cpp `GoNecropolis` (`scourge_invasion_go_necropolis`) — every
    // necropolis gameobject (tiny / small / medium / big / huge) is an active object.
    181_154 => world_scripts::scourge_invasion::GoNecropolis,
    181_373 => world_scripts::scourge_invasion::GoNecropolis,
    181_374 => world_scripts::scourge_invasion::GoNecropolis,
    181_215 => world_scripts::scourge_invasion::GoNecropolis,
    181_223 => world_scripts::scourge_invasion::GoNecropolis,
    // upstream: kalimdor/azshara.cpp `go_ai_lightning` (183356) — the Theatric Lightning flashes a
    // custom animation on a random 2–5 s loop while spawned (summoned with Maws, cleared on death).
    183_356 => kalimdor::azshara::GoLightning,
    // upstream: stonetalon_mountains.cpp `go_covertopsAI` — the Venture Co. Wagon Trap (19590), when
    // sprung, calls every nearby Venture Co. NPC over to inspect it, then sends them home 45 s later.
    19_590 => kalimdor::stonetalon_mountains::CovertOpsTrap,
    // upstream: elwynn_forest.cpp `go_marshal_haggards_chestAI` — the chest emptied
    // (GO_JUST_DEACTIVATED) rouses the Forlorn Spirit at the looter.
    1562 => eastern_kingdoms::elwynn_forest::MarshalHaggardsChest,
    // upstream: world/go_scripts.cpp `go_dragon_head` — a mounted dragon head, on spawn, has its
    // capital's captain bellow Rallying Cry of the Dragonslayer city-wide. One captain per trophy:
    // Onyxia (Horde/Alliance) then Nefarian (Horde/Alliance).
    179_556 => world_scripts::go_scripts::GoDragonHead {
        captain: world_scripts::go_scripts::NPC_OVERLORD_RUNTHAK,
    },
    179_558 => world_scripts::go_scripts::GoDragonHead {
        captain: world_scripts::go_scripts::NPC_MAJOR_MATTINGLY,
    },
    179_881 => world_scripts::go_scripts::GoDragonHead {
        captain: world_scripts::go_scripts::NPC_HIGH_OVERLORD_SAURFANG,
    },
    179_882 => world_scripts::go_scripts::GoDragonHead {
        captain: world_scripts::go_scripts::NPC_FIELD_MARSHAL_AFRASIABI,
    },
    // upstream: world/go_scripts.cpp `go_containment` — the Tirisfal coffer (a few seconds after
    // spawn) makes a nearby Rift Spawn use it, springing its linked trap.
    122_088 => world_scripts::go_scripts::GoContainmentCoffer,
    // upstream: kalimdor/dire_maul/instance_dire_maul.cpp `go_ai_fixed_trap` — the repaired Fixed
    // Trap (179512, raised by quest 1193) freezes Guard Slip'kik when he steps on it, preserving a
    // Gordok Tribute tier.
    179_512 => kalimdor::dire_maul::GoFixedTrap,
    // upstream: world/go_scripts.cpp `go_ai_dmf_music` — the Darkmoon Faire doodad loops its track.
    180_335 => world_scripts::go_scripts::GoDarkmoonFaireMusic,
    // upstream: world/go_scripts.cpp `go_ai_bell` — capital/town clock-tower bells chime the hour on
    // the `EVENT_ID_BELLS` (1024) game event, by faction + terrain area.
    175_885 | 176_573 => world_scripts::go_scripts::GoBell,
    // upstream: world/go_scripts.cpp `go_elemental_rift` — the four Elemental Invasion rifts each keep
    // three of their element's invaders alive within 35 yd.
    179_664 | 179_665 | 179_666 | 179_667 => world_scripts::go_scripts::GoElementalRift,
    // upstream: vmangos felwood.cpp `go_corrupted_plant` (cmangos inert/missing) — each corrupted
    // Felwood plant raises its cleansed twin (the `aPlantSpawns` second column) on quest-reward and
    // despawns itself. One binding per corrupted entry, each carrying its cleansed pair.
    164_885 => kalimdor::felwood::GoCorruptedPlant { cleansed: 164_881 }, // Corrupted Night Dragon
    173_324 => kalimdor::felwood::GoCorruptedPlant { cleansed: 173_325 }, // Corrupted Night Dragon
    174_608 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_609 }, // Corrupted Night Dragon
    174_684 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_685 }, // Corrupted Night Dragon
    164_886 => kalimdor::felwood::GoCorruptedPlant { cleansed: 164_882 }, // Corrupted Songflower
    171_939 => kalimdor::felwood::GoCorruptedPlant { cleansed: 171_940 }, // Corrupted Songflower
    171_942 => kalimdor::felwood::GoCorruptedPlant { cleansed: 171_943 }, // Corrupted Songflower
    174_594 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_612 }, // Corrupted Songflower
    174_595 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_613 }, // Corrupted Songflower
    174_596 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_614 }, // Corrupted Songflower
    174_598 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_615 }, // Corrupted Songflower
    174_712 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_714 }, // Corrupted Songflower
    174_713 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_715 }, // Corrupted Songflower
    164_888 => kalimdor::felwood::GoCorruptedPlant { cleansed: 164_883 }, // Corrupted Whipper Root
    173_284 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_622 }, // Corrupted Whipper Root
    174_605 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_623 }, // Corrupted Whipper Root
    174_606 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_624 }, // Corrupted Whipper Root
    174_607 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_625 }, // Corrupted Whipper Root
    174_686 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_687 }, // Corrupted Whipper Root
    164_887 => kalimdor::felwood::GoCorruptedPlant { cleansed: 164_884 }, // Corrupted Windblossom
    173_327 => kalimdor::felwood::GoCorruptedPlant { cleansed: 173_326 }, // Corrupted Windblossom
    174_599 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_616 }, // Corrupted Windblossom
    174_600 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_617 }, // Corrupted Windblossom
    174_601 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_618 }, // Corrupted Windblossom
    174_602 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_619 }, // Corrupted Windblossom
    174_603 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_620 }, // Corrupted Windblossom
    174_604 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_621 }, // Corrupted Windblossom
    174_708 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_710 }, // Corrupted Windblossom
    174_709 => kalimdor::felwood::GoCorruptedPlant { cleansed: 174_711 }, // Corrupted Windblossom
}
item_uses {
    // upstream: world/item_scripts.cpp `item_orb_of_draconic_energy` — enslaves Emberstrife once he is
    // at or below 10% health and not already mind-controlled, else fails the cast.
    12_300 => world_scripts::item_scripts::OrbOfDraconicEnergy,
}
maps {
    // upstream: scripts/eastern_kingdoms/world_eastern_kingdoms.cpp
    // `AddSC_world_eastern_kingdoms` ("world_map_eastern_kingdoms" — the map-0 ScriptedMap;
    // Short John Mithril's Gurubashi Arena stroll on game event 16).
    0 => eastern_kingdoms::world_eastern_kingdoms::WorldMapEasternKingdoms::default(),
    // upstream: scripts/kalimdor/world_kalimdor.cpp `AddSC_world_kalimdor`
    // ("world_map_kalimdor" — the map-1 ScriptedMap).
    1 => kalimdor::world_kalimdor::WorldMapKalimdor::default(),
    // upstream: scripts/kalimdor/razorfen_kraul/instance_razorfen_kraul.cpp
    // `AddSC_instance_razorfen_kraul` (the map-47 ScriptedInstance — Agathelos ward).
    47 => kalimdor::razorfen_kraul::InstanceRazorfenKraul::default(),
    // upstream: scripts/kalimdor/wailing_caverns/wailing_caverns.cpp
    // `AddSC_instance_wailing_caverns` (the map-43 ScriptedInstance — four-lords→Naralex-escort gate).
    43 => kalimdor::wailing_caverns::InstanceWailingCaverns::default(),
    // upstream: scripts/eastern_kingdoms/scarlet_monastery/instance_scarlet_monastery.cpp
    // `AddSC_instance_scarlet_monastery` (map-189 ScriptedInstance — Whitemane/Chapel doors, Vorrel).
    189 => eastern_kingdoms::scarlet_monastery::InstanceScarletMonastery::default(),
    // upstream: scripts/kalimdor/onyxias_lair/instance_onyxias_lair.cpp
    // `AddSC_instance_onyxias_lair` (map-249 ScriptedInstance — warder respawn, whelp spawner).
    249 => kalimdor::onyxias_lair::InstanceOnyxiasLair::default(),
    // upstream: scripts/kalimdor/maraudon/instance_maraudon.cpp `AddSC_instance_maraudon`
    // (map-349 ScriptedInstance — the Larva Spewer drip near Noxxion).
    349 => kalimdor::maraudon::InstanceMaraudon::default(),
    // upstream: scripts/kalimdor/blackfathom_deeps/instance_blackfathom_deeps.cpp
    // `AddSC_instance_blackfathom_deeps` (map-48 ScriptedInstance — the Shrine of Gelihast event).
    48 => kalimdor::blackfathom_deeps::InstanceBlackfathomDeeps::default(),
    // upstream: scripts/kalimdor/razorfen_downs/instance_razorfen_downs.cpp
    // `AddSC_instance_razorfen_downs` (map-129 ScriptedInstance — the Tuten'kash gong waves).
    129 => kalimdor::razorfen_downs::InstanceRazorfenDowns::default(),
    // upstream: scripts/kalimdor/ruins_of_ahnqiraj/ruins_of_ahnqiraj.cpp `instance_ruins_of_ahnqiraj` (AQ20).
    509 => kalimdor::ruins_of_ahnqiraj::InstanceRuinsOfAhnqiraj::default(),
    // upstream: scripts/eastern_kingdoms/scholomance/instance_scholomance.cpp
    // `AddSC_instance_scholomance` (map-289 ScriptedInstance — gates open on boss death + Gandling).
    289 => eastern_kingdoms::scholomance::InstanceScholomance::default(),
    // upstream: scripts/eastern_kingdoms/uldaman/instance_uldaman.cpp `AddSC_instance_uldaman`
    // (map-70 ScriptedInstance — temple doors on the Stone Keepers, vault on Archaedas).
    70 => eastern_kingdoms::uldaman::InstanceUldaman::default(),
    // upstream: scripts/eastern_kingdoms/sunken_temple/sunken_temple.cpp
    // `AddSC_instance_sunken_temple` (map-109 ScriptedInstance — statue puzzle + Jammal'an gate).
    109 => eastern_kingdoms::sunken_temple::InstanceSunkenTemple::default(),
    // upstream: scripts/eastern_kingdoms/stratholme/stratholme.cpp `AddSC_instance_stratholme`
    // (map-329 ScriptedInstance — the encounter-slot + door/gate backbone).
    329 => eastern_kingdoms::stratholme::InstanceStratholme::default(),
    // upstream: scripts/eastern_kingdoms/deadmines/instance_deadmines.cpp `AddSC_instance_deadmines`
    // (map-36 ScriptedInstance — wing doors on boss death + the cannon iron-door event).
    36 => eastern_kingdoms::deadmines::InstanceDeadmines::default(),
    // upstream: scripts/eastern_kingdoms/blackrock_depths/instance_blackrock_depths.cpp
    // `AddSC_instance_blackrock_depths` (map-230 — backbone: encounter slots + door-on-completion +
    // the Flamelash dwarf-rune toggle; the arena/bar/tomb-gauntlet/vault sub-events are follow-ups).
    230 => eastern_kingdoms::blackrock_depths::InstanceBlackrockDepths::default(),
    // upstream: scripts/eastern_kingdoms/blackrock_spire/instance_blackrock_spire.cpp
    // `AddSC_instance_blackrock_spire` (map-229 — backbone: encounter slots + the Emberseer/Stadium
    // combat doors + Drakkisath's exit; the Emberseer-free/Flamewreath/Stadium events are follow-ups).
    229 => eastern_kingdoms::blackrock_spire::InstanceBlackrockSpire::default(),
    // upstream: scripts/eastern_kingdoms/shadowfang_keep/instance_shadowfang_keep.cpp
    // `AddSC_instance_shadowfang_keep` (map-33 — backbone: the courtyard / Arugal / Sorcerer doors;
    // the Rethilgore speech, Fenrus Arugal-summon, and intro cinematic events are follow-ups).
    33 => eastern_kingdoms::shadowfang_keep::InstanceShadowfangKeep::default(),
    // upstream: scripts/kalimdor/dire_maul/instance_dire_maul.cpp `AddSC_instance_dire_maul`
    // (map-429 — backbone: Warpwood/Alzzin doors + the East pylon → Immol'thar force-field; the
    // pylon-guard grouping, Ironbark/Prince/Gordok-tribute/Dreadsteed events are follow-ups).
    429 => kalimdor::dire_maul::InstanceDireMaul::default(),
    // upstream: scripts/eastern_kingdoms/gnomeregan/instance_gnomeregan.cpp `AddSC_instance_gnomeregan`
    // (map-90 ScriptedInstance — Thermaplugg's chamber-door lock + the gnome-face bomb panels).
    90 => eastern_kingdoms::gnomeregan::InstanceGnomeregan::default(),
    // upstream: scripts/kalimdor/zulfarrak/instance_zulfarrak.cpp `AddSC_instance_zulfarrak`
    // (map-209 ScriptedInstance — the End Door opens when both pyramid bosses die).
    209 => kalimdor::zulfarrak::InstanceZulfarrak::default(),
    // upstream: scripts/eastern_kingdoms/zulgurub/zulgurub.cpp `AddSC_instance_zulgurub`
    // (map-309 ScriptedInstance — each High Priest's death sheds one of Hakkar's Power stacks).
    309 => eastern_kingdoms::zulgurub::InstanceZulgurub::default(),
    // upstream: scripts/eastern_kingdoms/molten_core/molten_core.cpp `AddSC_instance_molten_core`
    // (map-409 ScriptedInstance — rune dousing gates Majordomo's summon).
    409 => eastern_kingdoms::molten_core::InstanceMoltenCore::default(),
    // upstream: scripts/kalimdor/temple_of_ahnqiraj/temple_of_ahnqiraj.cpp
    // `AddSC_instance_temple_of_ahnqiraj` (map-531 ScriptedInstance — the Bug Trio consume).
    531 => kalimdor::temple_of_ahnqiraj::InstanceTempleOfAhnqiraj::default(),
    // upstream: scripts/eastern_kingdoms/blackwing_lair/blackwing_lair.cpp `AddSC_instance_blackwing_lair`
    // (map-469 ScriptedInstance — door/encounter backbone + the Nefarian descent).
    469 => eastern_kingdoms::blackwing_lair::InstanceBlackwingLair::default(),
    // upstream: scripts/eastern_kingdoms/naxxramas/naxxramas.cpp `AddSC_instance_naxxramas`
    // (map-533 ScriptedInstance — the 16-slot wing/encounter + door + boss-guid backbone).
    533 => eastern_kingdoms::naxxramas::InstanceNaxxramas::default(),
}
}

#[cfg(test)]
mod tests {
    //! Registration guards for the 2026-06-26 granular re-coverage pass. These bindings compile
    //! whether or not they are present, so the bug that motivated the pass — `npc_mikhail`
    //! unregistered, leaving the whole Tapoke "Slim" Jahn escort as dead code — would not be caught
    //! by `cargo check`. Assert the bindings resolve.

    #[test]
    fn mikhail_is_registered_so_the_missing_diplomat_escort_can_fire() {
        // Arrange
        let registry = super::registry();

        // Act / Assert: quest 1249's giver (creature 4963, ScriptName `npc_mikhail`) must have a
        // bound script — without it the giver-dispatch never reaches it and Slim never escorts.
        assert!(
            registry.knows("npc_mikhail"),
            "npc_mikhail must be bound or the Missing Diplomat escort is dead code",
        );
        assert!(registry.create("npc_mikhail").is_some());
    }

    #[test]
    fn recoverage_content_scripts_are_all_bound() {
        // Arrange
        let registry = super::registry();

        // Act / Assert: every script ported in the re-coverage pass resolves by its DB binding key.
        assert!(registry.knows("npc_felhound_tracker"), "felhound tracker");
        assert!(registry.go_use_script(180_859).is_some(), "go_omen_cluster");
        assert!(registry.has_gameobject_script(19_590), "go_covert_ops");
        assert!(registry.has_gameobject_script(183_356), "go_lightning");
        assert!(
            registry.area_trigger_script(302).is_some(),
            "at_sentry_point",
        );
    }

    #[test]
    fn stratholme_gate_trap_watcher_is_bound_by_entry() {
        // Arrange
        let registry = super::registry();

        // Act / Assert: the Stratholme Trigger (14646, no ScriptName) must resolve by entry —
        // without it the parked watchers never sense anyone and both gauntlet gate traps are
        // dead code.
        assert!(
            registry.create_for_entry(14_646).is_some(),
            "the gate-trap watcher must be bound or the rat traps never spring",
        );
    }

    /// The Avatar of Hakkar ritual starts from scripted event 8502, the `SEND_EVENT` of spell 12346
    /// "Awaken the Soulflayer" (the Egg of Hakkar / Yeh'kinya's Scroll at the altar). Event 3130 is
    /// the Razorfen Downs Tuten'kash gong, which no Sunken Temple object fires.
    /// upstream: `scripted_event_id` 8502 → `event_avatar_of_hakkar`, 3130 → `event_go_tutenkash_gong`.
    #[test]
    fn the_avatar_ritual_is_bound_to_the_soulflayer_event_not_the_rfd_gong() {
        // Arrange
        let registry = super::registry();

        // Act / Assert
        assert!(
            registry.event_script(8_502).is_some(),
            "event 8502 must start the Avatar ritual or the Egg of Hakkar does nothing",
        );
        assert!(
            registry.event_script(3_130).is_none(),
            "event 3130 is the Razorfen Downs gong, not a Sunken Temple event",
        );
    }

    #[test]
    fn orb_of_command_is_bound_so_players_can_enter_blackwing_lair() {
        // The Orb of Command (GO 179879) is a questgiver GO with no DB gossip pipeline in the port;
        // without a native go-use binding, clicking it does nothing and Blackwing Lair is unreachable.
        let registry = super::registry();
        assert!(
            registry.go_use_script(179_879).is_some(),
            "the Orb of Command must be bound or Blackwing Lair is unreachable",
        );
    }

    /// The Rune of the Defiler must fire its LINKED TRAP's spell, not the unrelated Fel Curse: the
    /// spawned object is the spell-focus 153203, whose `linkedTrapId` 153204 carries
    /// `trap.spellId` = 12885 "Teleport to Razelikh" at `trap.diameter / 2` = 1 yard. Getting this
    /// wrong makes the last step of quest 3628 "You Are Rakh'likh, Demon" do nothing.
    /// upstream: `blasted_lands.cpp` `go_rune_of_the_defiler` (`pTrapSearching` on 153204).
    #[test]
    fn the_rune_of_the_defiler_teleports_the_ward_bearer_to_razelikh() {
        // Arrange
        let registry = super::registry();

        // Act
        let bound = registry.proximity_trap(153_203);

        // Assert — the trap's own spell, the Ward of the Defiler gate, and the trap's radius.
        assert_eq!(
            bound,
            Some((12_885, 10_757, 1.0)),
            "the rune must cast Teleport to Razelikh on a Ward of the Defiler bearer",
        );
    }
}

#[cfg(test)]
mod spell_script_bindings {
    /// Every spell id the port binds a [`world_core::scripts::SpellScript`] to **in code** — the
    /// arms of the `spells { … }` table above plus `crate::spells::<class>::register`. Captured
    /// from `registry()` before the `spell_scripts` name-binding landed, so it is the exact set the
    /// port resolved then.
    ///
    /// Its job is to make un-binding content loud. Moving a script from an id arm to a
    /// `spell_names` arm is only safe when this DB generation actually has `spell_scripts` rows for
    /// that name — 87 of upstream's names have none — and dropping the id arm without them would
    /// silently take the script off the spell. Growing this list is fine; shrinking it is a
    /// content regression.
    ///
    /// ONE id has been removed deliberately since capture, and it is recorded here rather than
    /// quietly dropped: **14076 (Improved Sap)**. Upstream binds `spell_improved_sap` by name and
    /// its shipped `sql/scriptdev2/spell.sql` puts the row on **14093** ("Vanished", the sanctuary
    /// effect the talent triggers), which this DB generation carries. 14076 is the passive talent
    /// aura itself — never cast, so its `OnSuccessfulFinish` could never run — and no upstream
    /// source binds it. See `crate::spells::rogue::register`.
    const CODE_BOUND_SPELL_SCRIPT_IDS: &[u32] = &[
        17, 491, 498, 592, 600, 603, 642, 720, 731, 857, 1_020, 1_022, 1_121, 1_122, 1_495, 1_515,
        1_804, 1_826, 1_856, 2_366, 2_368, 2_369, 2_371, 2_400, 2_575, 2_576, 2_947, 3_365, 3_564,
        3_570, 3_747, 4_056, 4_072, 4_075, 4_100, 4_130, 4_131, 4_132, 4_170, 5_166, 5_246, 5_308,
        5_373, 5_573, 5_599, 5_699, 6_065, 6_066, 6_201, 6_202, 6_247, 6_410, 6_477, 6_478, 6_495,
        6_770, 8_017, 8_018, 8_019, 8_063, 8_213, 8_283, 8_316, 8_317, 8_342, 8_555, 8_603, 8_655,
        8_894, 8_917, 9_144, 9_204, 10_060, 10_165, 10_166, 10_248, 10_254, 10_258, 10_278, 10_399,
        10_738, 10_837, 10_898, 10_899, 10_900, 10_901, 11_402, 11_403, 11_610, 11_729, 11_730,
        11_770, 11_771, 11_802, 11_920, 11_993, 12_472, 12_639, 12_938, 12_948, 13_258, 13_278,
        14_185, 14_250, 14_269, 14_270, 14_271, 15_125, 15_237, 15_430, 15_431, 15_712, 16_314,
        16_315, 16_316, 16_510, 16_589, 17_162, 17_536, 17_950, 17_962, 18_153, 18_562, 18_662,
        18_788, 18_930, 18_931, 18_932, 18_969, 19_134, 19_306, 19_505, 19_646, 19_649, 19_651,
        19_657, 19_707, 19_731, 19_734, 19_736, 19_752, 19_873, 20_037, 20_038, 20_467, 20_473,
        20_538, 20_577, 20_647, 20_658, 20_660, 20_661, 20_662, 20_709, 20_786, 20_909, 20_910,
        20_929, 20_930, 20_963, 20_964, 20_965, 20_966, 21_050, 21_688, 21_977, 22_372, 22_810,
        22_858, 22_913, 22_999, 23_008, 23_134, 23_138, 23_195, 23_343, 23_397, 23_398, 23_401,
        23_410, 23_414, 23_418, 23_424, 23_425, 23_427, 23_436, 23_441, 23_442, 23_878, 23_881,
        23_892, 23_893, 23_894, 23_989, 24_306, 24_324, 24_531, 24_649, 24_693, 24_728, 24_734,
        24_744, 24_756, 24_758, 24_760, 24_763, 24_765, 24_768, 24_770, 24_772, 24_784, 24_786,
        24_788, 24_789, 24_790, 25_331, 25_479, 25_485, 25_680, 25_684, 26_140, 26_144, 26_145,
        26_146, 26_147, 26_148, 26_149, 26_150, 26_151, 26_216, 26_275, 26_374, 26_399, 26_404,
        26_479, 26_524, 26_569, 26_586, 26_637, 26_656, 26_768, 26_868, 27_360, 27_517, 27_607,
        27_628, 27_779, 27_799, 27_800, 27_801, 27_827, 27_892, 27_893, 27_896, 27_915, 27_928,
        27_929, 27_930, 27_931, 27_935, 27_936, 27_937, 27_938, 28_006, 28_035, 28_062, 28_085,
        28_089, 28_098, 28_110, 28_265, 28_307, 28_338, 28_339, 28_374, 28_376, 28_408, 28_415,
        28_416, 28_417, 28_455, 28_526, 28_560, 28_628, 28_629, 28_673, 28_732, 28_749, 28_781,
        28_961, 29_201, 29_280, 29_281, 29_282, 29_283, 29_285, 29_287, 29_317, 29_336, 29_499,
        29_874, 29_875, 30_132, 31_770,
    ];

    /// The [`world_core::scripts::AuraScript`] half of [`CODE_BOUND_SPELL_SCRIPT_IDS`].
    const CODE_BOUND_AURA_SCRIPT_IDS: &[u32] = &[
        10, 433, 434, 435, 543, 603, 785, 802, 833, 980, 1_014, 1_127, 1_129, 1_131, 1_178, 1_515,
        1_784, 2_639, 3_025, 5_004, 5_005, 5_006, 5_007, 6_141, 6_143, 6_217, 6_410, 6_467, 6_495,
        7_131, 7_737, 8_427, 8_457, 8_458, 8_461, 8_462, 8_516, 8_936, 8_938, 8_939, 8_940, 8_941,
        9_177, 9_635, 9_750, 9_856, 9_857, 9_858, 10_177, 10_185, 10_186, 10_187, 10_223, 10_225,
        10_252, 10_255, 10_256, 10_257, 10_259, 10_608, 10_610, 11_170, 11_711, 11_712, 11_713,
        12_479, 12_982, 12_983, 12_984, 12_985, 13_493, 13_983, 15_326, 16_380, 16_739, 18_073,
        18_094, 18_095, 18_096, 18_124, 18_140, 18_229, 18_230, 18_231, 18_232, 18_233, 18_234,
        19_548, 19_572, 19_573, 19_597, 19_674, 19_676, 19_677, 19_678, 19_679, 19_680, 19_681,
        19_682, 19_683, 19_684, 19_685, 19_686, 19_687, 19_688, 19_689, 19_692, 19_693, 19_694,
        19_696, 19_697, 19_699, 19_700, 19_977, 19_978, 19_979, 20_162, 20_230, 20_305, 20_306,
        20_307, 20_308, 20_578, 21_056, 21_063, 21_082, 21_149, 21_708, 22_731, 23_427, 23_698,
        24_005, 24_314, 24_335, 24_355, 24_707, 24_800, 24_869, 24_905, 25_660, 25_695, 25_696,
        25_697, 25_700, 25_701, 25_702, 25_703, 25_886, 25_887, 25_888, 25_889, 25_890, 25_926,
        25_937, 25_990, 26_030, 26_180, 26_260, 26_261, 26_263, 26_401, 26_402, 26_472, 26_473,
        26_474, 26_475, 26_476, 26_642, 27_673, 27_808, 27_855, 27_859, 28_007, 28_009, 28_011,
        28_059, 28_084, 28_169, 28_282, 28_522, 28_616, 28_732, 28_832, 28_833, 28_834, 28_835,
        28_851, 28_853, 28_856, 28_857, 29_007, 29_008, 29_038, 29_039, 29_055, 29_073, 29_104,
        29_131, 29_203, 29_252, 29_330, 29_351, 30_114,
    ];

    /// Upstream cf284a158 unbinds 27978 from `spell_shroud_of_death`: the Dungeon Set 2 ghost NPCs
    /// (addon auras `27614 27978`) are hidden by 27614's type-5 invisibility, which the Ghost
    /// Revealer detects, not by the alive-invisible flag. The script stays registered by name.
    #[test]
    fn shroud_of_death_27978_carries_no_alive_invisible_script() {
        let registry = crate::registry();
        assert!(
            registry
                .aura_script_by_name("spell_shroud_of_death")
                .is_some(),
            "the InvisibleForAlive script itself stays registered by name"
        );
        assert!(
            registry.aura_script(27_978).is_none(),
            "27978 must not bind InvisibleForAlive: upstream relies on 27614's invisibility instead"
        );
    }

    /// The code-bound spell-script ids are all still bound after the move to name registration.
    #[test]
    fn every_spell_script_bound_by_id_keeps_its_spell() {
        // Arrange / Act
        let registry = crate::registry();
        let mut bound: Vec<u32> = registry.bound_spell_ids().collect();
        bound.sort_unstable();

        // Assert — set equality, so both a lost binding and an unreviewed new one show up.
        assert_eq!(
            bound, CODE_BOUND_SPELL_SCRIPT_IDS,
            "a spell script changed which spell ids it is bound to in code",
        );
    }

    /// The aura-script half of [`every_spell_script_bound_by_id_keeps_its_spell`].
    #[test]
    fn every_aura_script_bound_by_id_keeps_its_spell() {
        // Arrange / Act
        let registry = crate::registry();
        let mut bound: Vec<u32> = registry.bound_aura_ids().collect();
        bound.sort_unstable();

        // Assert
        assert_eq!(
            bound, CODE_BOUND_AURA_SCRIPT_IDS,
            "an aura script changed which spell ids it is bound to in code",
        );
    }

    /// A `spell_scripts` row is what makes a `ScriptName` reach a spell id, so every name the
    /// content table registers has to resolve — a typo would otherwise sit there silently while
    /// the row it was meant to serve logs `script does not exist`.
    #[test]
    fn the_registered_script_names_resolve_to_a_script() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — one representative name per registration site (macro table + each class
        // module), on both the spell and the aura side.
        for name in [
            "spell_fel_curse",
            "spell_aq_whirlwind",
            "spell_hate_to_zero",
            "spell_effect_summon_no_follow_movement",
            "spell_swiftmend",
            "spell_judgement_of_light_intermediate",
            "spell_power_infusion",
            "spell_preparation",
            "spell_sentry_totem",
            "spell_curse_of_doom",
            "spell_warrior_execute_damage",
        ] {
            assert!(
                registry.spell_script_by_name(name).is_some(),
                "no spell script registered under {name}",
            );
        }
        for name in [
            "spell_food_animation",
            "spell_fire_blossom",
            "spell_stoned",
            "spell_regrowth",
            "spell_blizzard",
            "spell_blessing_of_light",
            "spell_blackout",
            "spell_stealth",
            "spell_healing_way",
            "spell_curse_of_agony",
            "spell_bloodrage",
        ] {
            assert!(
                registry.aura_script_by_name(name).is_some(),
                "no aura script registered under {name}",
            );
        }
    }

    /// The whole point of reading `vanilla.spell_scripts`: a row naming a registered script binds
    /// a spell id the port never bound in code. Rank 1 of Stealth (1784) is bound in code; ranks
    /// 2-7 reach the same script only through the table.
    #[test]
    fn a_spell_scripts_row_binds_a_spell_the_port_never_bound_in_code() {
        // Arrange — the live rows for `spell_stealth` (verified against `vanilla.spell_scripts`
        // and upstream `sql/scriptdev2/spell.sql`).
        let mut registry = crate::registry();
        assert!(
            registry.aura_script(9913).is_none(),
            "Stealth rank 7 must not be bound before the table is read",
        );
        let rows = [
            (1784, "spell_stealth"),
            (1785, "spell_stealth"),
            (1786, "spell_stealth"),
            (1787, "spell_stealth"),
            (5215, "spell_stealth"),
            (6783, "spell_stealth"),
            (9913, "spell_stealth"),
        ];

        // Act
        let pairing = registry.pair_spell_script_names(rows, &|_| true);

        // Assert
        assert_eq!(pairing.bound, 7);
        assert_eq!(pairing.missing_spell, 0);
        assert_eq!(pairing.missing_script, 0);
        for (id, _) in rows {
            assert!(
                registry.aura_script(id).is_some(),
                "Stealth rank {id} must be bound once the table is read",
            );
        }
    }

    #[test]
    fn fire_blossom_spell_scripts_row_binds_the_native_aura_script() {
        // Arrange — migration 0011 mirrors the current upstream spell.sql row.
        let mut registry = crate::registry();
        assert!(registry.aura_script(19_636).is_none());

        // Act
        let pairing =
            registry.pair_spell_script_names([(19_636, "spell_fire_blossom")], &|id| id == 19_636);

        // Assert
        assert_eq!(pairing.bound, 1);
        assert!(registry.aura_script(19_636).is_some());
    }

    /// A `spell_scripts` row whose `ScriptName` this port never registered, for a spell it
    /// nonetheless scripts natively, is not a content gap.
    ///
    /// Execute is the case that proves it: upstream registers ONE `spell_warrior_execute` script
    /// and lets the five `spell_scripts` rows pair it to the five ranks, while here each rank
    /// needs an instance carrying its own rank id — so `warrior::register` binds all five with
    /// `bind_spell` and deliberately registers no such name. Counting those rows as
    /// "no script this port implements yet" reported working behaviour as unported.
    ///
    /// Asserted against a counter-example in the same call so the arm cannot be satisfied by
    /// accepting everything: a name nobody registered, for a spell nobody scripts, still counts
    /// as missing.
    #[test]
    fn a_natively_bound_spell_is_not_reported_as_missing_content() {
        /// Execute rank 1 — bound in code by `warrior::register`, per rank.
        const EXECUTE_RANK_1: u32 = 5308;
        /// A spell id nothing scripts, standing in for genuinely absent content.
        const UNSCRIPTED: u32 = 20_647_000;

        // Arrange
        let mut registry = crate::registry();
        assert!(
            registry.spell_script(EXECUTE_RANK_1).is_some(),
            "Execute rank 1 is bound in code, by id"
        );
        assert!(registry.spell_script(UNSCRIPTED).is_none());

        // Act — the shipped row for Execute rank 1, and a row for genuinely absent content.
        let pairing = registry.pair_spell_script_names(
            [
                (EXECUTE_RANK_1, "spell_warrior_execute"),
                (UNSCRIPTED, "spell_warrior_execute"),
            ],
            &|_| true,
        );

        // Assert
        assert_eq!(
            (
                pairing.bound,
                pairing.already_native,
                pairing.missing_script
            ),
            (0, 1, 1),
            "the natively scripted spell is accounted for, the unscripted one is still a gap"
        );
        assert!(
            registry.spell_script(EXECUTE_RANK_1).is_some(),
            "and the native binding is left alone"
        );
    }

    #[test]
    fn aq_whirlwind_rows_bind_both_trigger_spells_to_the_native_script() {
        // Arrange — both rows are shipped by classic-db and current upstream spell.sql.
        let mut registry = crate::registry();
        let rows = [
            (26_084, "spell_aq_whirlwind"),
            (26_686, "spell_aq_whirlwind"),
        ];

        // Act
        let pairing = registry.pair_spell_script_names(rows, &|id| matches!(id, 26_084 | 26_686));

        // Assert
        assert_eq!(pairing.bound, 2);
        for (id, _) in rows {
            assert!(
                registry.spell_script(id).is_some(),
                "AQ Whirlwind {id} must bind"
            );
        }
    }
}
