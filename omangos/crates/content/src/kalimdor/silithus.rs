//! Silithus scripted content.
//!
//! * **Solenor the Slayer** — the Stave of the Ancients demon disguised as Nelson the Nice.
//!   Taunting Nelson via gossip (or attacking him) reveals Solenor, who — like his Winterspring
//!   sibling Artorius — will only duel the lone questing hunter; anyone else, or a second
//!   attacker, summons the Cleaner. Solenor wreathes himself in Soul Flame, conjures Creeping
//!   Doom, frightens a distant target, and ripostes Wing Clip with a Crippling Clip.
//! * **`go_wind_stone`** — the Twilight's Hammer elemental-summoning altars: a Twilight summon
//!   spell conjures the matching Templar / Duke / Royal lord, which faces the caster, yells a
//!   random line, and aggroes after 8 s.
//! * **Anachronos the Ancient + the Crystalline Tear** — "A Pawn on the Eternal Board" (quest
//!   8519): the staged Gates of Ahn'Qiraj cinematic — four dragons, Fandral, the Kaldorei vs.
//!   Qiraji battle, the gate-sealing, and the scepter shatter.
//! * **Geologist Larksbane + the Glyphed Crystal Prism** — "The Calling" (quest 8315): the
//!   ~28-step crystal-prism ritual with Baristolth of the Shifting Sands.
//! * **Emissary Roman'khan** — the Twilight emissary rare: Wilt / Suffering of Sanity / System
//!   Shock, gaining mana when a marked target dies.
//! * **Krug Skullsplit / Merok / Shai + the Hive'Regal Hunter-Killer** — "Field Duty" (quest
//!   8731): the gossip-started camp-defence event and the anti-hunter Hunter-Killer mob.
//! * **Prince Thunderaan** — the Thunderfury finale: the vmangos-faithful passive *reveal* before
//!   he turns on the raid, and the threat wipe each time Tendrils of Air lands. The summon (quest
//!   7786 turn-in) and combat casts are data-driven; this adds only the two beats CMaNGOS omits.
//!
//! The colossi (`SilithusBossAI`) and the Scarab Gong (`go_scarab_gong`, "Bang a Gong!") are
//! ported in [`crate::world_scripts::war_effort`] (world-state driven) and are not duplicated
//! here.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/silithus.cpp` [`npc_solenorAI`];
//! upstream: `vmangos-core/src/scripts/kalimdor/silithus/silithus.cpp` [`go_wind_stoneAI`,
//! `npc_anachronos_the_ancientAI`, `QuestAcceptGO_crystalline_tear`,
//! `npc_Geologist_LarksbaneAI`, `npc_Emissary_RomankhanAI`, `npc_Krug_SkullSplitAI`,
//! `mob_HiveRegal_HunterKillerAI`, `npc_MerokAI`, `npc_ShaiAI`] (cmangos inert/missing).

use rand::Rng;
use rand::seq::IndexedRandom;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, GameObjectScript, GoUseScript, GossipRow, gossip_action, gossip_icon,
    gossip_sender,
};
use world_core::world::{EventCtx, GoSpawnCtx, POWER_MANA, ScriptCtx, TempSpawn};

/// Solenor the Slayer — the demon revealed by the taunt; the disguise is Nelson the Nice
/// (entry 14536, the default `reset` branch). upstream: `NPC_SOLENOR_THE_SLAYER`.
const NPC_SOLENOR_THE_SLAYER: u32 = 14_530;
/// The enforcer summoned against anyone but the lone questing hunter. upstream: `NPC_THE_CLEANER`.
const NPC_THE_CLEANER: u32 = 14_503;

/// Stave of the Ancients. upstream: `QUEST_STAVE_OF_THE_ANCIENTS`.
const QUEST_STAVE_OF_THE_ANCIENTS: u32 = 7636;

/// Demon spells. upstream: `SPELL_SOUL_FLAME` / `_DREADFUL_FRIGHT` / `_CREEPING_DOOM` /
/// `_CRIPPLING_CLIP`.
const SPELL_SOUL_FLAME: u32 = 23_272;
const SPELL_DREADFUL_FRIGHT: u32 = 23_275;
const SPELL_CREEPING_DOOM: u32 = 23_589;
const SPELL_CRIPPLING_CLIP: u32 = 23_279;
/// The hunter's Frost Trap snare aura — its presence cancels Soul Flame. upstream: `SPELL_FROST_TRAP`.
const SPELL_FROST_TRAP: u32 = 13_810;
/// Wing Clip (rank 3) — the only thing that earns the Crippling Clip riposte. upstream: the
/// `SpellHit` id check.
const SPELL_WING_CLIP_R3: u32 = 14_268;

/// "%s is immobilized." upstream: `EMOTE_IMMOBILIZED`.
const EMOTE_IMMOBILIZED: i32 = -1_001_252;
/// upstream: `EMOTE_ONESHOT_LAUGH`.
const EMOTE_ONESHOT_LAUGH: u32 = 11;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: Unit.h.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `CLASS_HUNTER`. upstream: SharedDefines.h.
const CLASS_HUNTER: u8 = 3;

/// Nelson's default gossip text — its `npc_gossip` override (spawn guid 43224). upstream:
/// `Player::GetGossipTextId(pCreature)`.
const GOSSIP_TEXT_NELSON: u32 = 7044;
/// "Show me your real face, demon." upstream: `GOSSIP_ITEM`.
const GOSSIP_ITEM_REVEAL: &str = "Show me your real face, demon.";

/// upstream: `Reset()` snaps Nelson back to his patrol start.
const NELSON_HOME: (f32, f32, f32, f32) = (-7724.21, 1676.43, 7.0571, 4.800_44);

/// Which side of the disguise Solenor is currently in. upstream: the `GetEntry()` switch in
/// `Reset` plus the `m_bTransform` flag.
#[derive(Default, PartialEq, Eq)]
enum SolenorPhase {
    /// The friendly disguise: patrols, offers the taunt, does nothing in combat.
    #[default]
    Nelson,
    /// The taunt has been spoken; counting down the laugh + transform.
    Transforming,
    /// The revealed demon: hunter-gated fight with Soul Flame / Creeping Doom / Dreadful Fright.
    Slayer,
}

/// upstream: `npc_solenorAI` — the Stave of the Ancients demon disguised as Nelson the Nice.
#[derive(Default)]
pub struct SolenorAi {
    phase: SolenorPhase,
    /// Laugh emote / transform countdowns. upstream: `m_uiTransformEmote_Timer` / `m_uiTransform_Timer`.
    transform_emote_ms: u32,
    transform_ms: u32,
    /// The hunter permitted to fight the demon. upstream: `m_hunterGuid`.
    hunter: Option<ObjectGuid>,
    /// Combat clocks. upstream: `m_uiDreadfulFright_Timer` / `m_uiCreepingDoom_Timer` /
    /// `m_uiCastSoulFlame_Timer`.
    dreadful_fright_ms: u32,
    creeping_doom_ms: u32,
    /// Delayed re-cast of Soul Flame so the animation is visible (0 = idle). upstream:
    /// `m_uiCastSoulFlame_Timer`.
    soul_flame_ms: u32,
    /// Un-engaged idle despawn. upstream: `m_uiDespawn_Timer` (20 min).
    despawn_ms: u32,
}

impl SolenorAi {
    /// upstream: the `NPC_NELSON_THE_NICE` branch of `Reset` — snap home, re-enable the gossip
    /// taunt, arm the transform clocks. (DB waypoints already drive the patrol; only the
    /// snap-home is replicated.)
    fn enter_nelson(&mut self, ctx: &mut ScriptCtx<'_>) {
        let (x, y, z, o) = NELSON_HOME;
        ctx.near_teleport(x, y, z, o);
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
        self.phase = SolenorPhase::Nelson;
        self.transform_emote_ms = 5_000;
        self.transform_ms = 10_000;
        self.soul_flame_ms = 0;
    }

    /// upstream: the `NPC_SOLENOR_THE_SLAYER` branch of `Reset` — clear the hunter, arm the
    /// combat clocks, and (once) start the idle despawn + cast Soul Flame.
    fn enter_slayer(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.phase = SolenorPhase::Slayer;
        if self.despawn_ms == 0 {
            self.despawn_ms = 20 * 60 * 1000;
            self.soul_flame_ms = 150;
            let me = ctx.me();
            ctx.cast(me, SPELL_SOUL_FLAME);
        }
        self.hunter = None;
        self.dreadful_fright_ms = rand::rng().random_range(10_000..=15_000);
        self.creeping_doom_ms = rand::rng().random_range(3_000..=6_000);
    }

    /// upstream: `BeginEvent` — stop wandering, drop the gossip flag, start the transform clock.
    fn begin_event(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) {
        self.hunter = Some(player);
        ctx.move_idle();
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
        self.phase = SolenorPhase::Transforming;
    }

    /// upstream: `DemonDespawn` — drop the guardians, schedule the 15-minute respawn, optionally
    /// hand the threat list to a freshly summoned Cleaner, then force-despawn.
    fn demon_despawn(ctx: &mut ScriptCtx<'_>, summon_cleaner: bool) {
        ctx.despawn_summons();
        ctx.set_respawn_delay(15 * 60);
        if summon_cleaner {
            let pos = ctx.position();
            let cleaner = ctx.summon_at(
                NPC_THE_CLEANER,
                pos,
                TempSpawn::timed_ooc_or_dead(20 * 60 * 1000),
                None,
                None,
            );
            for target in ctx.threat_list_ordered() {
                if ctx.unit_health(target) > 0 {
                    ctx.start_attack(cleaner, target);
                }
            }
        }
        ctx.despawn();
    }
}

impl CreatureScript for SolenorAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Key off the live entry: a respawn reverts the morph to Nelson, an evade of the
        // revealed demon keeps the Slayer. upstream: the `switch (GetEntry())` in `Reset`.
        if ctx.entry() == NPC_SOLENOR_THE_SLAYER {
            self.enter_slayer(ctx);
        } else {
            self.enter_nelson(ctx);
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: the taunt option shows only while the quest is incomplete.
        let items: &[GossipRow<'_>] = if ctx.quest_status(player, QUEST_STAVE_OF_THE_ANCIENTS)
            == world_core::quests::status::INCOMPLETE
        {
            &[GossipRow::new(
                gossip_icon::CHAT,
                GOSSIP_ITEM_REVEAL,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu(player, GOSSIP_TEXT_NELSON, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        _action: u32,
    ) {
        // upstream: `GossipSelect_npc_solenor` closes and reveals on ANY row (it ignores `uiAction`).
        ctx.close_gossip(player);
        self.begin_event(ctx, player);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: only a hunter (and, once claimed, only that hunter) may fight the demon;
        // anyone else summons the Cleaner.
        if ctx.unit_class(who) == CLASS_HUNTER && self.hunter.is_none_or(|h| h == who) {
            self.hunter = Some(who);
        } else {
            Self::demon_despawn(ctx, true);
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `EnterEvadeMode` drops the Creeping Doom guardians before the base evade.
        ctx.despawn_summons();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // upstream: `JustSummoned` — a conjured Creeping Doom joins the current victim.
        if let Some(victim) = ctx.victim() {
            ctx.start_attack(summon, victim);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: a clean kill earns a 2-hour respawn.
        ctx.set_respawn_delay(2 * 60 * 60);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: Wing Clip (rank 3) provokes Crippling Clip + the immobilized emote.
        if spell == SPELL_WING_CLIP_R3 {
            ctx.cast_triggered_at_self(SPELL_CRIPPLING_CLIP);
            ctx.script_text(EMOTE_IMMOBILIZED, None);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Nelson → Slayer choreography: laugh at 5 s, transform at 10 s.
        if self.phase == SolenorPhase::Transforming {
            if self.transform_emote_ms != 0 {
                if self.transform_emote_ms <= diff {
                    ctx.emote(EMOTE_ONESHOT_LAUGH);
                    self.transform_emote_ms = 0;
                } else {
                    self.transform_emote_ms -= diff;
                }
            }
            if self.transform_ms < diff {
                ctx.morph(NPC_SOLENOR_THE_SLAYER);
                self.enter_slayer(ctx);
            } else {
                self.transform_ms -= diff;
            }
            return;
        }

        // The Nelson disguise does nothing else in its update.
        if self.phase != SolenorPhase::Slayer {
            return;
        }

        // upstream: once the 20-minute idle elapses, despawn (no Cleaner) the moment the demon is
        // out of combat. The timer stays pinned while engaged so it retries each tick. An empty
        // threat list is, for AI purposes, out of combat (`!IsInCombat`).
        if self.despawn_ms != 0 {
            if self.despawn_ms <= diff {
                if ctx.health() > 0 && ctx.threat_list_size() == 0 {
                    Self::demon_despawn(ctx, false);
                    return;
                }
            } else {
                self.despawn_ms -= diff;
            }
        }

        // upstream: a delayed Soul Flame re-cast so the animation is visible to the player.
        if self.soul_flame_ms != 0 {
            if self.soul_flame_ms <= diff {
                let me = ctx.me();
                ctx.cast(me, SPELL_SOUL_FLAME);
                self.soul_flame_ms = 0;
            } else {
                self.soul_flame_ms -= diff;
            }
        }

        let Some(victim) = ctx.victim() else {
            return;
        };

        // upstream: a Frost Trap snare suppresses Soul Flame.
        if ctx.has_aura(SPELL_SOUL_FLAME) && ctx.has_aura(SPELL_FROST_TRAP) {
            ctx.remove_aura(SPELL_SOUL_FLAME);
        }

        // More than the lone hunter on the threat list → interference → summon the Cleaner.
        if ctx.threat_list_size() > 1 {
            Self::demon_despawn(ctx, true);
            return;
        }

        if self.creeping_doom_ms < diff {
            let me = ctx.me();
            ctx.cast(me, SPELL_CREEPING_DOOM);
            self.creeping_doom_ms = 15_000;
        } else {
            self.creeping_doom_ms -= diff;
        }

        if self.dreadful_fright_ms < diff {
            // upstream: only frighten a target that has opened more than 5 yards of distance.
            if !ctx.within_dist(victim, 5.0) && ctx.cast(victim, SPELL_DREADFUL_FRIGHT) {
                self.dreadful_fright_ms = rand::rng().random_range(15_000..=20_000);
            }
        } else {
            self.dreadful_fright_ms -= diff;
        }
    }
}

// ───────────────────────────── shared chat / unit constants ─────────────────────────────

/// upstream: SharedDefines.h `Emote`.
const EMOTE_ONESHOT_TALK: u32 = 1;
const EMOTE_ONESHOT_EXCLAMATION: u32 = 5;
/// By number from `SharedDefines.h:816`. `21` is `EMOTE_ONESHOT_APPLAUD`, which is what this
/// carried — the port's own `dbscripts_on_relay` rows name 21 `Emote OneShotApplaud`.
const EMOTE_ONESHOT_YES: u32 = 273;
const EMOTE_ONESHOT_SHOUT: u32 = 22;
const EMOTE_ONESHOT_BEG: u32 = 20;
const EMOTE_ONESHOT_LIFTOFF: u32 = 254;
/// upstream: Unit.h `UnitStandStateType`.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_KNEEL: u8 = 8;
/// upstream: Unit.h `UNIT_NPC_FLAG_*`.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;

// ───────────────────────────── go_wind_stone ─────────────────────────────
//
// The Twilight's Hammer wind stones. A Twilight summon spell cast on the wind stone conjures the
// matching elemental lord. The spell carries a `SPELL_EFFECT_SCRIPT_EFFECT`/`DUMMY` effect aimed at
// the gameobject, so the engine routes it to a [`SpellScript`] whose `me` is the wind stone and
// whose `caster` is the summoner — the faithful counterpart of `go_wind_stoneAI::OnActivateBySpell`.

/// The wind stones. upstream: `GO_WIND_STONE` (180461 / 180534 / 180554).
const GO_WIND_STONE_1: u32 = 180_461;
const GO_WIND_STONE_2: u32 = 180_534;
const GO_WIND_STONE_3: u32 = 180_554;

/// The grace window an elemental lord stands inert (`UNIT_FLAG_IMMUNE_TO_PLAYER`) before it charges
/// its summoner. upstream: the 8 s `AddLambdaEventAtOffset` that clears the flag and `AttackStart`s.
const WIND_STONE_LORD_GRACE_MS: u32 = 8_000;

/// The three Twilight Templars by element (fire/water/air/earth). upstream: `templars[]`.
const TEMPLARS: [u32; 4] = [15_209, 15_211, 15_212, 15_307];
/// The four Twilight Dukes. upstream: `dukes[]`.
const DUKES: [u32; 4] = [15_206, 15_207, 15_208, 15_220];
/// The four Twilight Royals (Princes/Barons/Lords). upstream: `royals[]`.
const ROYALS: [u32; 4] = [15_203, 15_204, 15_205, 15_305];

/// How long a summoned lord lingers if the player never engages. upstream: `MINUTE * IN_MILLISECONDS`.
const WIND_STONE_LORD_DESPAWN_MS: u32 = 60 * 1000;

/// The fixed activation positions for the three known wind stones. The lord is summoned here (not at
/// the gameobject's own position) — upstream's `OnActivateBySpell` overrides the spawn point per
/// stone, falling back to the stone's position for any other. upstream: the `switch (GetEntry())`.
fn wind_stone_summon_point(go_entry: u32, fallback: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    match go_entry {
        GO_WIND_STONE_1 => (-7927.48, 1935.30, 5.61, 4.764_75),
        GO_WIND_STONE_2 => (-6998.52, 1223.02, 9.16, 4.764_75),
        GO_WIND_STONE_3 => (-6716.82, 1674.36, 8.51, 4.764_75),
        _ => fallback,
    }
}

/// The random spawn-yell broadcast text for a freshly summoned lord, keyed by tier. upstream:
/// `go_wind_stoneAI::GetSpawnText`.
fn wind_stone_spawn_text(npc_entry: u32) -> u32 {
    if TEMPLARS.contains(&npc_entry) {
        // upstream: `PickRandomValue(10686, 10694, 10695, 10696)`.
        *[10_686, 10_694, 10_695, 10_696]
            .choose(&mut rand::rng())
            .unwrap_or(&0)
    } else if DUKES.contains(&npc_entry) {
        *[10_801, 10_802, 10_803, 10_804]
            .choose(&mut rand::rng())
            .unwrap_or(&0)
    } else if ROYALS.contains(&npc_entry) {
        *[10_805, 10_806, 10_807, 10_810]
            .choose(&mut rand::rng())
            .unwrap_or(&0)
    } else {
        0
    }
}

/// Maps a Twilight summon spell id to the lord it conjures. The three `_RANDOM` spells pick a
/// random element; the twelve specific spells name one. upstream: the `switch (spellId)`.
fn wind_stone_lord_for_spell(spell_id: u32) -> Option<u32> {
    let pick = |table: &[u32; 4]| table.choose(&mut rand::rng()).copied();
    match spell_id {
        24_734 => pick(&TEMPLARS), // Summon Templar Random
        24_763 => pick(&DUKES),    // Summon Duke Random
        24_784 => pick(&ROYALS),   // Summon Royal Random
        24_744 => Some(15_209),    // Summon Templar (fire)
        24_756 => Some(15_212),    // Summon Templar (air)
        24_758 => Some(15_307),    // Summon Templar (earth)
        24_760 => Some(15_211),    // Summon Templar (water)
        24_765 => Some(15_206),    // Summon Duke (fire)
        24_768 => Some(15_220),    // Summon Duke (air)
        24_770 => Some(15_208),    // Summon Duke (earth)
        24_772 => Some(15_207),    // Summon Duke (water)
        24_786 => Some(15_203),    // Summon Royal (fire)
        24_788 => Some(15_204),    // Summon Royal (air)
        24_789 => Some(15_205),    // Summon Royal (earth)
        24_790 => Some(15_305),    // Summon Royal (water)
        _ => None,
    }
}

/// The full set of wind-stone summon spells, each registered (in `lib.rs`) with its own
/// [`WindStoneSummon`]. upstream: the `switch` cases in `OnActivateBySpell`.
#[cfg(test)]
const WIND_STONE_SUMMON_SPELLS: [u32; 15] = [
    24_734, 24_763, 24_784, 24_744, 24_756, 24_758, 24_760, 24_765, 24_768, 24_770, 24_772, 24_786,
    24_788, 24_789, 24_790,
];

/// upstream: `go_wind_stoneAI::OnActivateBySpell` — the wind stone conjures the elemental lord the
/// cast names, faces the summoner, yells, and turns hostile after 8 s. One instance is bound per
/// summon spell id (the spell-effect dispatch carries the caster and the gameobject target but not
/// the spell id, so each binding holds its own).
pub struct WindStoneSummon {
    /// The Twilight summon spell this binding handles. upstream: the `spellId` switch case.
    pub spell_id: u32,
}

impl world_core::scripts::SpellScript for WindStoneSummon {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `me` is the wind stone the cast targeted. upstream: `me` in `OnActivateBySpell`.
        let Some(npc_entry) = wind_stone_lord_for_spell(self.spell_id) else {
            return;
        };
        let go_entry = ctx.entry();
        let point = wind_stone_summon_point(go_entry, ctx.position());

        // Summon the lord and hold it immune to players for the 8 s grace window before it charges
        // the summoner — the lord's template carries `UNIT_FLAG_IMMUNE_TO_PLAYER`, which the delayed
        // driver clears as it engages. It despawns when killed or after a minute idle. upstream: the
        // three `AddLambdaEventAtOffset` callbacks (face at 1.5 s, yell at 1.6 s, clear-immune +
        // AttackStart at 8 s). The facing + spawn yell still play up front; the grace replaces the
        // former immediate aggro.
        let lord = ctx.summon_delayed_attacker_at(
            npc_entry,
            point,
            TempSpawn::timed_or_dead(WIND_STONE_LORD_DESPAWN_MS),
            caster,
            WIND_STONE_LORD_GRACE_MS,
        );
        ctx.set_creature_facing_to(lord, caster);
        let text = wind_stone_spawn_text(npc_entry);
        if text != 0 {
            ctx.broadcast_text_by(lord, text, Some(caster));
        }
    }
}

// ───────────────────────────── npc_Geologist_Larksbane ─────────────────────────────
//
// "The Calling" (quest 8315). Turning the quest in to Larksbane starts a ~28-step crystal-prism
// ritual: she summons three Glyphed Crystal Prisms, speaks a long incantation (with two lines from
// Baristolth of the Shifting Sands), uses and then deletes the prisms, and re-enables her
// questgiver/gossip flags at the end.

/// The Calling. upstream: the `8315` check in `QuestComplete_npc_Geologist_Larksbane`.
const QUEST_THE_CALLING: u32 = 8315;
/// Baristolth of the Shifting Sands — speaks two ritual lines. upstream: `15180`.
const NPC_BARISTOLTH: u32 = 15_180;
/// How far Larksbane searches for Baristolth. upstream: the `50.0f`.
const BARISTOLTH_REACH: f32 = 50.0;

/// One ritual beat: an emote (0 = none), a `broadcast_text` line said by the actor, whether
/// Baristolth speaks it instead of Larksbane, and the delay before the next beat. (Say vs.
/// text-emote is carried by the broadcast-text row's own chat type, so it needs no flag here.)
struct RitualStep {
    emote: u32,
    text: u32,
    /// `true` → Baristolth says the line; `false` → Larksbane.
    by_baristolth: bool,
    delay_ms: u32,
}

const fn say(emote: u32, text: u32, delay_ms: u32) -> RitualStep {
    RitualStep {
        emote,
        text,
        by_baristolth: false,
        delay_ms,
    }
}

/// The spoken ritual, in order. The three crystal-prism summon / use / delete beats from the C++
/// (cases 0, 2, 27) are cosmetic gameobject choreography and are handled separately around this
/// table; this is the dialogue spine. upstream: `Larksbane_DoAction` cases 1–28.
const RITUAL: &[RitualStep] = &[
    say(EMOTE_ONESHOT_TALK, 10_762, 4000), // case 1 (case 2 = use prisms, handled by delay)
    say(EMOTE_ONESHOT_TALK, 10_829, 7000), // case 3
    say(EMOTE_ONESHOT_TALK, 10_830, 11_000),
    say(EMOTE_ONESHOT_TALK, 10_831, 9000),
    say(EMOTE_ONESHOT_TALK, 10_832, 11_000),
    say(EMOTE_ONESHOT_TALK, 10_833, 11_000),
    say(EMOTE_ONESHOT_EXCLAMATION, 10_836, 9000),
    RitualStep {
        emote: 0,
        text: 10_837,
        by_baristolth: false,
        delay_ms: 3000,
    }, // case 9 — text-emote
    say(EMOTE_ONESHOT_TALK, 10_838, 4000),
    say(EMOTE_ONESHOT_TALK, 10_839, 12_000),
    say(EMOTE_ONESHOT_EXCLAMATION, 10_840, 9000),
    say(EMOTE_ONESHOT_TALK, 10_841, 9000),
    say(EMOTE_ONESHOT_TALK, 10_842, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_843, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_844, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_845, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_846, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_847, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_848, 9000),
    say(EMOTE_ONESHOT_TALK, 10_849, 3000),
    say(EMOTE_ONESHOT_TALK, 10_850, 12_000),
    say(EMOTE_ONESHOT_TALK, 10_851, 9000),
    say(EMOTE_ONESHOT_TALK, 10_852, 3000),
    RitualStep {
        emote: 0,
        text: 10_853,
        by_baristolth: true,
        delay_ms: 4000,
    }, // case 25 — Baristolth text-emote
    RitualStep {
        emote: 0,
        text: 10_854,
        by_baristolth: true,
        delay_ms: 5000,
    }, // case 26 — Baristolth say
       // case 27 = delete prisms (cosmetic, handled by delay), case 28 = re-enable flags (handled on end).
];

/// The Glyphed Crystal Prism summoned during the ritual. upstream: `GO_GLYPHED_CRYSTAL` (180514).
const GO_GLYPHED_CRYSTAL: u32 = 180_514;
/// The three prism placements around Larksbane. upstream: the three `SummonGameObject` calls in
/// `QuestCompleted` (the `(x, y, z, o)` of each; the quaternion args are visual rotation only).
const PRISM_POINTS: [(f32, f32, f32, f32); 3] = [
    (-6825.29, 809.125, 51.8699, 0.349_065),
    (-6822.21, 808.584, 51.5885, 2.775_07),
    (-6823.57, 811.977, 51.4426, 4.415_68),
];
/// How long the prisms linger before despawning — long enough to outlast the ~220 s spoken ritual,
/// standing in for the explicit case-27 delete (the engine has no verb to despawn a summoned GO by
/// guid mid-ritual). upstream: the prisms removed at case 27, near the ritual's end.
const PRISM_LINGER_SECS: u32 = 225;
/// The delay from a prism's spawn to its glyph pulse, matching the ritual's case-1 → case-2 gap
/// (Larksbane summons the prisms at case 0, speaks at case 1 after 4 s, then "uses" them at case 2).
/// upstream: `uiNextActionTimer = 4000` between the summon and the case-2 `pCrystal->Use(...)`.
const PRISM_PULSE_DELAY_MS: u32 = 4000;
/// The custom animation a prism plays when "used" — the default one-shot glyph pulse
/// (`SMSG_GAMEOBJECT_CUSTOM_ANIM` with anim 0). upstream: `pCrystal->Use(m_creature)` triggering the
/// Glyphed Crystal Prism's button animation (its `data2` custom-anim field).
const PRISM_PULSE_ANIM: u32 = 0;

/// `GameObjectScript` for the Glyphed Crystal Prism (180514): once spawned during Larksbane's ritual
/// it pulses its glyph animation after the case-1 → case-2 delay — the cosmetic "use" the ritual's
/// case 2 plays on all three prisms at once. Each prism is its own summoned object, so it pulses
/// itself rather than Larksbane reaching across to drive it. upstream:
/// `vmangos-core/src/scripts/kalimdor/silithus/silithus.cpp` [`npc_Geologist_LarksbaneAI`] case 2
/// (`pCrystal->Use(m_creature)`) (cmangos inert/missing).
pub struct GoGlyphedCrystalPrism;

impl GameObjectScript for GoGlyphedCrystalPrism {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // Arm the one-shot pulse for the case-2 "use" beat. upstream: the 4 s case-1 → case-2 gap.
        ctx.set_timer(0, PRISM_PULSE_DELAY_MS);
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        let timer = ctx.timer(0);
        if timer == 0 {
            // Already pulsed; nothing further to do (the prism just lingers until it despawns).
            return;
        }
        if timer <= diff {
            // upstream: case 2 — `pCrystal->Use(m_creature)` plays the glyph animation once.
            ctx.send_custom_anim(PRISM_PULSE_ANIM);
            ctx.set_timer(0, 0);
        } else {
            ctx.set_timer(0, timer - diff);
        }
    }
}

/// upstream: `npc_Geologist_LarksbaneAI` — "The Calling" crystal-prism ritual.
#[derive(Default)]
pub struct GeologistLarksbaneAi {
    /// The current ritual position (0 = idle, else index+1 into [`RITUAL`]). upstream: `uiCurrAction`.
    step: usize,
    /// Counts down to the next beat. upstream: `uiNextActionTimer`.
    step_ms: u32,
}

impl CreatureScript for GeologistLarksbaneAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `Reset` — questgiver + gossip available when idle.
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER | NPC_FLAG_GOSSIP, true);
        self.step = 0;
        self.step_ms = 0;
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // upstream: `QuestComplete_npc_Geologist_Larksbane` → `QuestCompleted`.
        if quest != QUEST_THE_CALLING {
            return;
        }
        // Drop the questgiver/gossip flags for the duration of the ritual. upstream: the
        // `RemoveFlag(UNIT_NPC_FLAG_QUESTGIVER|GOSSIP)`.
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER | NPC_FLAG_GOSSIP, false);
        // Summon the three Glyphed Crystal Prisms around her, each lingering past the ritual's end
        // (standing in for the case-27 delete). upstream: the three SummonGameObject(GO_GLYPHED_CRYSTAL,
        // …) calls. Each prism runs its own `GoGlyphedCrystalPrism` AI, which plays the case-2 "use"
        // glyph pulse on its own timer.
        for &(x, y, z, o) in &PRISM_POINTS {
            ctx.summon_gameobject(GO_GLYPHED_CRYSTAL, x, y, z, o, PRISM_LINGER_SECS);
        }
        self.step = 1;
        self.step_ms = 4000; // upstream: the case-0 → case-1 4 s gap.
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.step == 0 {
            return;
        }
        if self.step_ms > diff {
            self.step_ms -= diff;
            return;
        }
        if let Some(beat) = RITUAL.get(self.step - 1) {
            let speaker = if beat.by_baristolth {
                ctx.nearest_creature(NPC_BARISTOLTH, BARISTOLTH_REACH)
            } else {
                Some(ctx.me())
            };
            if let Some(speaker) = speaker {
                if beat.emote != 0 {
                    ctx.creature_emote(speaker, beat.emote);
                }
                // Both says and text-emotes resolve a broadcast_text line; the chat channel is
                // carried by the broadcast text row itself. upstream: `MonsterSay` /
                // `MonsterTextEmote`.
                ctx.broadcast_text_by(speaker, beat.text, None);
            }
            self.step_ms = beat.delay_ms;
            self.step += 1;
        } else {
            // Ritual complete: re-enable questgiver + gossip. upstream: case 28.
            ctx.set_npc_flag(NPC_FLAG_QUESTGIVER | NPC_FLAG_GOSSIP, true);
            self.step = 0;
            self.step_ms = 0;
        }
    }
}

// ───────────────────────────── npc_Emissary_Romankhan ─────────────────────────────
//
// The Twilight emissary rare. It opens at 0 mana, blasts a random player with System Shock, and —
// at full mana — unleashes Suffering of Sanity. Every player struck by one of its three signature
// spells (Wilt / System Shock / Suffering of Sanity) is "marked", and each marked target that dies
// feeds Romankhan +2 % of his maximum mana.

/// upstream: `SPELL_WILT` / `_SUFFERING_OF_SANITY` / `_SYSTEM_SHOCK`.
const SPELL_WILT: u32 = 23_772;
const SPELL_SUFFERING_OF_SANITY: u32 = 23_773;
const SPELL_SYSTEM_SHOCK: u32 = 23_774;

/// How many distinct marked players Romankhan tracks. upstream: `uint64 PlayerGuids[60]`.
const MARK_CAPACITY: usize = 60;
/// The mana granted per marked-target death, as a percent of maximum mana. upstream: the
/// `MaxMana * 0.02f` in `UpdateAI`.
const MANA_PER_DEATH_PCT: u32 = 2;
/// How often the death poll runs once a mark is pending. upstream: `m_uiCheckPlayerTimer = 1000`.
const CHECK_MARKS_MS: u32 = 1000;

/// Whether `spell` is one of Romankhan's three signature spells (only those mark a player for the
/// death bonus). upstream: the `Wilt || Suffering || SystemShock` test in `SpellHitTarget`.
const fn is_romankhan_signature_spell(spell: u32) -> bool {
    matches!(
        spell,
        SPELL_WILT | SPELL_SUFFERING_OF_SANITY | SPELL_SYSTEM_SHOCK
    )
}

/// upstream: `npc_Emissary_RomankhanAI` — the Twilight emissary rare.
///
/// The full mana economy is now driven in-script: Romankhan opens at 0 mana, gates Suffering of
/// Sanity on *full* mana (current == max), and gains +2 % of his maximum mana for each marked
/// target that dies. The one upstream source the engine cannot reproduce is natural creature mana
/// regeneration (`regenerate_power` runs only for players), so absent the death bonus his pool does
/// not refill on its own — see the report.
#[derive(Default)]
pub struct EmissaryRomankhanAi {
    /// upstream: `m_uiWiltTimer` / `m_uiSchockTimer` / `m_uiSanityTimer`.
    wilt_ms: u32,
    shock_ms: u32,
    sanity_ms: u32,
    /// Players struck by a signature spell, awaiting their death for the mana bonus (deduplicated,
    /// capped at [`MARK_CAPACITY`]). upstream: `PlayerGuids[60]`.
    marked: Vec<ObjectGuid>,
    /// Countdown to the next death poll while [`need_check`](Self::need_check) is set. upstream:
    /// `m_uiCheckPlayerTimer`.
    check_ms: u32,
    /// A fresh mark landed, so the death poll has work to do. upstream: `m_bNeedCheck`.
    need_check: bool,
}

impl CreatureScript for EmissaryRomankhanAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `Reset` — randomised opening clocks, mana drained to 0, marks cleared.
        self.wilt_ms = rand::rng().random_range(3000..=5000);
        self.shock_ms = rand::rng().random_range(8000..=12_000);
        self.sanity_ms = 1;
        self.check_ms = CHECK_MARKS_MS;
        self.need_check = false;
        self.marked.clear();
        let me = ctx.me();
        ctx.set_unit_power(me, POWER_MANA, 0);
    }

    fn spell_hit_target(&mut self, _ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // upstream: `SpellHitTarget` — a signature spell landing on a player marks it for the
        // death bonus (deduplicated, capped at the 60-slot table).
        if !target.is_player() {
            return;
        }
        if !is_romankhan_signature_spell(spell) {
            return;
        }
        if self.marked.contains(&target) || self.marked.len() >= MARK_CAPACITY {
            return;
        }
        self.marked.push(target);
        self.need_check = true;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }

        // System Shock on a random player attacker. upstream: the `ATTACKING_TARGET_RANDOM` cast.
        if self.shock_ms <= diff {
            if let Some(target) = ctx.random_player_attacker() {
                if ctx.cast(target, SPELL_SYSTEM_SHOCK) {
                    self.shock_ms = rand::rng().random_range(6000..=10_000);
                }
            } else {
                self.shock_ms = 1000;
            }
        } else {
            self.shock_ms -= diff;
        }

        // Wilt — a self-cast (its area effect wilts everyone near); clears the mark table on cast.
        // upstream: the `DoCastSpellIfCan` preceded by the `PlayerGuids` reset.
        if self.wilt_ms <= diff {
            let me = ctx.me();
            self.marked.clear();
            if ctx.cast(me, SPELL_WILT) {
                self.wilt_ms = rand::rng().random_range(3000..=5000);
            }
        } else {
            self.wilt_ms -= diff;
        }

        // Suffering of Sanity — the full-mana finisher; likewise clears the marks on cast. upstream:
        // the `GetManaPercent() == 100.0f` gate around the `SPELL_SUFFERING_OF_SANITY` cast.
        let me = ctx.me();
        if ctx.unit_power(me, POWER_MANA) >= ctx.unit_max_power(me, POWER_MANA)
            && ctx.unit_max_power(me, POWER_MANA) > 0
        {
            if self.sanity_ms <= diff {
                self.marked.clear();
                if ctx.cast(me, SPELL_SUFFERING_OF_SANITY) {
                    self.sanity_ms = 1000;
                }
            } else {
                self.sanity_ms -= diff;
            }
        } else if self.sanity_ms != 1 {
            // Below full mana, the finisher re-arms to its 1 ms opener. upstream: the `else if
            // (m_uiSanityTimer != 1)` reset.
            self.sanity_ms = 1;
        }

        // Poll the marked players: each that has died grants +2 % of maximum mana, then drops off
        // the table. upstream: the `m_bNeedCheck` / `m_uiCheckPlayerTimer` death scan.
        if !self.need_check {
            return;
        }
        if self.check_ms <= diff {
            // 2 % of maximum mana per dead marked player, in integer math (the float `* 0.02f`
            // upstream truncates to the same value). upstream: `MaxMana * 0.02f`.
            let bonus = ctx.unit_max_power(me, POWER_MANA) * MANA_PER_DEATH_PCT / 100;
            self.marked.retain(|&player| {
                if ctx.unit_alive(player) {
                    return true;
                }
                ctx.add_unit_power(me, POWER_MANA, bonus);
                false
            });
            self.need_check = false;
            self.check_ms = CHECK_MARKS_MS;
        } else {
            self.check_ms -= diff;
        }
    }
}

// ───────────────────── Field Duty: Krug Skullsplit / Merok / Shai / Hunter-Killer ─────────────────────
//
// "Field Duty" (quest 8731). Talking through Krug's gossip starts the camp-defence event: a
// Hive'Regal Hunter-Killer marches in along a 16-point path, turns on the camp, and the Orgrimmar
// defenders (Krug, the shaman Merok, the priestess Shai) fight it off while Krug narrates. Killing
// the Hunter-Killer completes the event and re-opens Krug as the "Field Duty Papers" questgiver.

/// Field Duty. upstream: `QUEST_FIELD_DUTY`.
const QUEST_FIELD_DUTY: u32 = 8731;
/// The camp NPCs. upstream: `NPC_HUNTERKILLER` / `NPC_KRUG_SKULLSPLIT` / `NPC_ORGRIMMAR_LEGION_GRUNT`.
const NPC_HUNTERKILLER: u32 = 15_620;
const NPC_KRUG_SKULLSPLIT: u32 = 15_612;
const NPC_ORGRIMMAR_LEGION_GRUNT: u32 = 15_616;
/// How far Krug searches for his grunts to deliver the victory line. upstream: the `100.0f`.
const GRUNT_REACH: f32 = 100.0;

/// Krug's gossip lines. upstream: `GOSSIP_ITEM_KRUG_SKULLSPLIT_1/2`.
const GOSSIP_KRUG_CONTINUE: &str = "Continue.";
const GOSSIP_KRUG_GO: &str = "Very well, let's go!";

/// The Hunter-Killer's spawn point and 16-step approach path. upstream: `HUNTERKILLER_SPAWN_POS_*`
/// + `HunterKillerWaypoint[]`.
const HUNTERKILLER_SPAWN: (f32, f32, f32, f32) = (-7765.0, 536.0, -43.0, 0.8);
const HUNTERKILLER_PATH: [(f32, f32, f32); 16] = [
    (-7769.14, 549.365, -44.1111),
    (-7762.88, 564.709, -45.9125),
    (-7749.28, 589.14, -47.1617),
    (-7748.5, 622.853, -45.2946),
    (-7730.37, 643.343, -46.7866),
    (-7694.24, 660.321, -51.0377),
    (-7674.25, 671.264, -50.4592),
    (-7655.01, 671.601, -47.9161),
    (-7634.07, 672.497, -47.8617),
    (-7603.06, 667.321, -48.6429),
    (-7571.59, 665.263, -48.3899),
    (-7562.58, 687.328, -49.9864),
    (-7559.18, 689.958, -40.8654),
    (-7555.3, 692.953, -30.7562),
    (-7548.27, 697.037, -25.6632),
    (-7547.07, 706.949, -17.7001),
];

/// The Hunter-Killer's combat spells. upstream: `SPELL_THUNDERCLAP` / `_CHARGE` / `_CLEAVE` / `_FEAR`.
const SPELL_THUNDERCLAP: u32 = 15_588;
const SPELL_CHARGE: u32 = 25_821;
const SPELL_CLEAVE: u32 = 11_427;
const SPELL_FEAR: u32 = 25_815;

/// The defenders' faction templates. upstream: the `SetFactionTemplateId(35/14)` toggles — 35 is
/// the friendly/neutral march faction, 14 the hostile combat faction it flips to at the camp.
const FACTION_HUNTERKILLER_MARCH: u32 = 35;
const FACTION_HUNTERKILLER_HOSTILE: u32 = 14;

/// upstream: `mob_HiveRegal_HunterKillerAI` — marches the 16-point path, flips hostile at the camp,
/// then runs the Thunderclap / Charge / Cleave / Fear rotation.
#[derive(Default)]
pub struct HiveRegalHunterKillerAi {
    /// Whether the camp has been reached (combat phase). upstream: `m_bReachedCamp`.
    reached_camp: bool,
    /// The next path index to walk to (== path length → arrive). upstream: `m_uiWaypoint`.
    waypoint: usize,
    /// Combat clocks. upstream: `m_uiThunderClapTimer` etc.
    thunderclap_ms: u32,
    charge_ms: u32,
    cleave_ms: u32,
    fear_ms: u32,
}

impl CreatureScript for HiveRegalHunterKillerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor sets the march faction and starts the walk; `Reset` arms the
        // combat clocks.
        if !self.reached_camp {
            ctx.set_faction(FACTION_HUNTERKILLER_MARCH);
            // Kick off the first leg of the approach. upstream: the first `MovePoint`.
            self.waypoint = 0;
            self.walk_next(ctx);
        }
        self.thunderclap_ms = 17_000;
        self.charge_ms = rand::rng().random_range(15_000..=20_000);
        self.cleave_ms = rand::rng().random_range(4000..=8000);
        self.fear_ms = rand::rng().random_range(5000..=10_000);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, _move_type: u32, _point_id: u32) {
        // Arrived at the current leg — advance to the next, or commence the assault. upstream: the
        // `m_uiWaypoint == HUNTERKILLER_WAYPOINTS_NUMBER` branch.
        if self.reached_camp {
            return;
        }
        self.walk_next(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.reached_camp {
            return; // still marching; movement is driven by on_movement_inform.
        }
        if ctx.victim().is_none() {
            return;
        }
        // upstream: bail while a non-melee spell is in flight.
        if ctx.is_channeling() {
            return;
        }

        if self.thunderclap_ms <= diff {
            if let Some(victim) = ctx.victim() {
                ctx.cast(victim, SPELL_THUNDERCLAP);
            }
            self.thunderclap_ms = 20_000;
        } else {
            self.thunderclap_ms -= diff;
        }

        // Charge a player at range. upstream: `GetVictimInRangePlayerOnly(5, 30)`.
        if self.charge_ms <= diff {
            if let Some(target) = ctx
                .player_attackers_of(ctx.me())
                .into_iter()
                .find(|&p| !ctx.within_dist(p, 5.0) && ctx.within_dist(p, 30.0))
            {
                ctx.cast(target, SPELL_CHARGE);
                self.charge_ms = rand::rng().random_range(30_000..=35_000);
            }
        } else {
            self.charge_ms -= diff;
        }

        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim() {
                ctx.cast(victim, SPELL_CLEAVE);
            }
            self.cleave_ms = rand::rng().random_range(5000..=12_000);
        } else {
            self.cleave_ms -= diff;
        }

        if self.fear_ms <= diff {
            if let Some(victim) = ctx.victim() {
                ctx.cast(victim, SPELL_FEAR);
            }
            self.fear_ms = rand::rng().random_range(58_000..=63_000);
        } else {
            self.fear_ms -= diff;
        }
    }
}

impl HiveRegalHunterKillerAi {
    /// Walk to the next path point, or — at the end — flip hostile and charge Krug. upstream: the
    /// `UpdateAI` march block.
    fn walk_next(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(&(x, y, z)) = HUNTERKILLER_PATH.get(self.waypoint) {
            let point_id = u32::try_from(self.waypoint).unwrap_or(u32::MAX);
            ctx.move_to_point(x, y, z, point_id);
            self.waypoint += 1;
        } else {
            // Reached the camp: become hostile and assault Krug. upstream: the
            // `SetFactionTemplateId(14)` + `AttackStart(krug)`.
            ctx.set_faction(FACTION_HUNTERKILLER_HOSTILE);
            if let Some(krug) = ctx.nearest_creature(NPC_KRUG_SKULLSPLIT, 50.0) {
                ctx.attack(krug);
            }
            self.reached_camp = true;
        }
    }
}

/// Krug's two gossip rows, both on `gossip_sender::MAIN`. The second page is reached by the action
/// the clicked row carried, never by its slot — the first row is conditional, so its slot is not
/// its identity. upstream: `GossipSelect_npc_Krug_SkullSplit`'s `GOSSIP_ACTION_INFO_DEF + 1` / `+ 2`.
const KRUG_ACTION_CONTINUE: u32 = gossip_action::INFO_DEF + 1;
const KRUG_ACTION_GO: u32 = gossip_action::INFO_DEF + 2;

/// Krug's narration lines, said `SAY_LINE_2..8` on a rolling clock once the event starts. upstream:
/// the `SAY_LINE_*` `script_texts` (-1780131..-1780139).
const KRUG_SPEECH: [(i32, u32); 7] = [
    (-1_780_132, 10_000),
    (-1_780_133, 10_000),
    (-1_780_134, 10_000),
    (-1_780_135, 6500),
    (-1_780_136, 1000),
    (-1_780_137, 6000),
    (-1_780_138, 0),
];
/// Krug's opening line and the grunts' victory shout. upstream: `SAY_LINE_1` / `SAY_LINE_9`.
const KRUG_SAY_START: i32 = -1_780_131;
const KRUG_GRUNT_VICTORY: i32 = -1_780_139;

/// The Field Duty event phase. upstream: `FieldDutyPaperEventStatus`.
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum FieldDutyStatus {
    #[default]
    NotStarted,
    Started,
    Complete,
}

/// upstream: `npc_Krug_SkullSplitAI` — the Field Duty camp-defence event host.
#[derive(Default)]
pub struct KrugSkullsplitAi {
    status: FieldDutyStatus,
    /// The marching Hunter-Killer. upstream: `m_uiHunterKillerGUID`.
    hunter_killer: Option<ObjectGuid>,
    /// The narration position (0 = idle, else index+1 into [`KRUG_SPEECH`]). upstream: `m_uiSpeechNum`.
    speech: usize,
    /// Counts down to the next narration line. upstream: `m_uiSpeechTimer`.
    speech_ms: u32,
    /// How long the completed state lingers before reset. upstream: `m_uiEventResetTimer`.
    reset_ms: u32,
}

impl CreatureScript for KrugSkullsplitAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `ResetEvent`.
        self.status = FieldDutyStatus::NotStarted;
        self.hunter_killer = None;
        self.speech = 0;
        self.speech_ms = 0;
        self.reset_ms = 0;
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // The "Continue." option shows only while Field Duty is incomplete and the event is idle.
        // upstream: `GossipHello_npc_Krug_SkullSplit`.
        let items: &[GossipRow<'_>] = if ctx.quest_status(player, QUEST_FIELD_DUTY)
            == world_core::quests::status::INCOMPLETE
            && self.status == FieldDutyStatus::NotStarted
        {
            &[GossipRow::new(
                gossip_icon::CHAT,
                GOSSIP_KRUG_CONTINUE,
                gossip_sender::MAIN,
                KRUG_ACTION_CONTINUE,
            )]
        } else {
            &[]
        };
        // Use the creature's default gossip page. upstream: `GetGossipTextId(pCreature)` — the engine
        // resolves the DB-configured page when the menu is sent with text 0.
        ctx.send_gossip_menu(player, 0, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: `GossipSelect_npc_Krug_SkullSplit`.
        match action {
            KRUG_ACTION_CONTINUE => {
                ctx.send_gossip_menu(
                    player,
                    0,
                    &[GossipRow::new(
                        gossip_icon::CHAT,
                        GOSSIP_KRUG_GO,
                        gossip_sender::MAIN,
                        KRUG_ACTION_GO,
                    )],
                );
            }
            KRUG_ACTION_GO => {
                ctx.close_gossip(player);
                self.start_event(ctx);
            }
            _ => {}
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // The Hunter-Killer fell: the camp held. upstream: `SummonedCreatureJustDied` → `CompleteEvent`.
        if self.hunter_killer == Some(summon) {
            self.complete_event(ctx);
        }
    }

    fn on_summon_despawn(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // The Hunter-Killer left without dying (timed out): reset the event. upstream:
        // `SummonedCreatureDespawn`.
        if self.hunter_killer == Some(summon) && self.status != FieldDutyStatus::Complete {
            self.reset(ctx);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: `JustDied` → `ResetEvent`.
        self.reset(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Linger in the completed state, then reset. upstream: the `EVENT_COMPLETE` reset timer.
        if self.status == FieldDutyStatus::Complete {
            if self.reset_ms <= diff {
                self.reset(ctx);
                return;
            }
            self.reset_ms -= diff;
        }

        // Krug's rolling narration. upstream: the `m_bIsDoingSpeach` block.
        if self.speech != 0 {
            if self.speech_ms <= diff {
                match KRUG_SPEECH.get(self.speech - 1) {
                    Some(&(text, delay)) => {
                        ctx.script_text(text, None);
                        self.speech_ms = delay;
                        self.speech += 1;
                    }
                    None => self.speech = 0,
                }
            } else {
                self.speech_ms -= diff;
            }
        }
    }
}

impl KrugSkullsplitAi {
    /// Start the camp-defence event: open with `SAY_LINE_1`, summon the Hunter-Killer, drop the
    /// questgiver flag, and begin the narration. upstream: `StartEvent`.
    fn start_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.status != FieldDutyStatus::NotStarted {
            return;
        }
        ctx.script_text(KRUG_SAY_START, None);
        // The Hunter-Killer is summoned at its march start and despawns out of combat after 7.5 min.
        // upstream: `SummonCreature(TEMPSUMMON_TIMED_DESPAWN_OUT_OF_COMBAT, 450000)`.
        let hk = ctx.summon_at(
            NPC_HUNTERKILLER,
            HUNTERKILLER_SPAWN,
            TempSpawn::timed_ooc_or_dead(450_000),
            None,
            None,
        );
        ctx.set_creature_faction(hk, FACTION_HUNTERKILLER_MARCH);
        self.hunter_killer = Some(hk);
        self.status = FieldDutyStatus::Started;
        self.speech = 1;
        self.speech_ms = 10_000;
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
    }

    /// The Hunter-Killer is dead: re-open Krug as questgiver and have his grunts cheer. upstream:
    /// `CompleteEvent` + the `m_bGruntSpeech` block.
    fn complete_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.status = FieldDutyStatus::Complete;
        self.reset_ms = 1_800_000; // upstream: 30-minute lingering complete state.
        self.speech = 0;
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
        // The grunts shout the victory line. upstream: `DoScriptText(SAY_LINE_9, grunt)`.
        for grunt in ctx.creatures_near(NPC_ORGRIMMAR_LEGION_GRUNT, GRUNT_REACH) {
            if ctx.unit_alive(grunt) {
                ctx.creature_text(grunt, KRUG_GRUNT_VICTORY, None);
            }
        }
    }
}

/// upstream: `npc_MerokAI` — the camp's shaman healer (Healing Wave on the lowest-hp ally).
#[derive(Default)]
pub struct MerokAi {
    heal_ms: u32,
}

/// Merok's Healing Wave. upstream: `SPELL_HEALING_WAVE`.
const SPELL_HEALING_WAVE: u32 = 15_982;
/// Shai's Flash Heal. upstream: `SPELL_FLASH_HEAL`.
const SPELL_FLASH_HEAL: u32 = 17_138;
/// How far the camp healers look for a wounded ally. upstream: the `60.0f`.
const HEAL_REACH: f32 = 60.0;

impl CreatureScript for MerokAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.heal_ms = 12_000;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        camp_healer_update(ctx, &mut self.heal_ms, diff, SPELL_HEALING_WAVE);
    }
}

/// upstream: `npc_ShaiAI` — the camp's priestess healer (Flash Heal on the lowest-hp ally).
#[derive(Default)]
pub struct ShaiAi {
    heal_ms: u32,
}

impl CreatureScript for ShaiAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.heal_ms = 12_000;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        camp_healer_update(ctx, &mut self.heal_ms, diff, SPELL_FLASH_HEAL);
    }
}

/// Shared healer tick for Merok and Shai: while in combat and not mid-cast, heal the lowest-hp
/// friendly unit in range every 12 s. upstream: the identical `npc_MerokAI` / `npc_ShaiAI` `UpdateAI`.
fn camp_healer_update(ctx: &mut ScriptCtx<'_>, heal_ms: &mut u32, diff: u32, heal_spell: u32) {
    if ctx.victim().is_none() {
        return;
    }
    if ctx.is_channeling() {
        return;
    }
    if *heal_ms <= diff {
        if let Some(ally) = ctx.lowest_hp_friendly(HEAL_REACH)
            && ctx.cast(ally, heal_spell)
        {
            *heal_ms = 12_000;
        }
    } else {
        *heal_ms -= diff;
    }
}

// ───────────────────── Anachronos the Ancient + the Crystalline Tear ─────────────────────
//
// "A Pawn on the Eternal Board" (quest 8519): the Gates of Ahn'Qiraj scripted cinematic. Accepting
// the quest at the Crystalline Tear summons Anachronos, who replays the historic battle — the four
// dragons and Fandral against the Kaldorei vs. Qiraji host, the dragons' attacks, the sealing of
// the gate, and the shattering of the Scepter of the Shifting Sands.
//
// The whole 55-stage choreography lives in [`AnachronosTheAncientAi`], bound by entry so it runs
// whenever Anachronos (15381) is spawned. The trigger — summoning Anachronos when the player
// accepts 8519 *at the Crystalline Tear gameobject* — is the [`CrystallineTear`]
// `GoUseScript::on_quest_accept` hook (the `pGOQuestAccept` callback).

/// A Pawn on the Eternal Board. upstream: `QUEST_A_PAWN_ON_THE_ETERNAL_BOARD`.
const QUEST_A_PAWN_ON_THE_ETERNAL_BOARD: u32 = 8519;
/// The Crystalline Tear — the gameobject that starts the scene (registered in `lib.rs` by this
/// entry). upstream: `go_crystalline_tear`.
#[cfg(test)]
const GO_CRYSTALLINE_TEAR: u32 = 180_633;
/// Anachronos the Ancient — summoned at the tear to play the scene. upstream:
/// `NPC_ANACHRONOS_THE_ANCIENT`. (Carries the `npc_anachronos_the_ancient` scriptname, so the summon
/// runs [`AnachronosTheAncientAi`], whose `reset` begins the scene.)
const NPC_ANACHRONOS_THE_ANCIENT: u32 = 15_381;
/// The Crystalline Tear's fixed spawn point, where Anachronos is conjured (orientation 3.75 per the
/// upstream summon). The scene then runs on absolute coordinates near the gate. upstream:
/// `pGo->GetPosition()` (the `gameobject` row for 180633) + the hardcoded `3.75f`.
const TEAR_SUMMON_POINT: (f32, f32, f32, f32) = (-8028.91, 1538.62, 2.6094, 3.75);
/// How far an existing Anachronos blocks a fresh trigger. upstream: the `180.0f` in
/// `GetClosestCreatureWithEntry`.
const ANACHRONOS_TRIGGER_REACH: f32 = 180.0;

/// The dragons + Fandral. upstream: `NPC_*`.
const NPC_MERITHRA: u32 = 15_378;
const NPC_CAELESTRASZ: u32 = 15_379;
const NPC_ARYGOS: u32 = 15_380;
const NPC_FANDRAL_STAGHELM: u32 = 15_382;
const NPC_ANACHRONOS_QUEST_TRIGGER: u32 = 15_454;
/// The battling host. upstream: `NPC_KALDOREI_INFANTRY` / `NPC_QIRAJI_*` / `NPC_ANUBISATH_CONQUEROR`.
const NPC_KALDOREI_INFANTRY: u32 = 15_423;
const NPC_QIRAJI_WASP: u32 = 15_414;
const NPC_QIRAJI_DRONE: u32 = 15_421;
const NPC_QIRAJI_TANK: u32 = 15_422;
const NPC_ANUBISATH_CONQUEROR: u32 = 15_424;

/// The AQ gate gameobjects sealed at the climax. upstream: `GO_AQ_BARRIER` / `_GATE_ROOTS` / `_GATE_RUNES`.
const GO_AQ_BARRIER: u32 = 176_146;
const GO_AQ_GATE_ROOTS: u32 = 176_147;
const GO_AQ_GATE_RUNES: u32 = 176_148;
/// How far Anachronos searches for the gate gameobjects + the battle trigger. upstream: `200`/`60`.
const GATE_REACH: f32 = 200.0;
const TRIGGER_REACH: f32 = 60.0;

/// The dragon-transform display spells + the dragons' battle spells. upstream: `SPELL_*_TRANSFORM`,
/// `SPELL_MERITHRA_WAKE`, `SPELL_ARYGOS_VENGEANCE`, `SPELL_CAELESTRASZ_MOLTEN_RAIN`, etc.
const SPELL_GREEN_DRAGON_TRANSFORM: u32 = 25_105;
const SPELL_RED_DRAGON_TRANSFORM: u32 = 25_106;
const SPELL_BLUE_DRAGON_TRANSFORM: u32 = 25_107;
const SPELL_BRONZE_DRAGON_TRANSFORM: u32 = 25_108;
const SPELL_MERITHRA_WAKE: u32 = 25_145;
const SPELL_ARYGOS_VENGEANCE: u32 = 25_149;
const SPELL_CAELESTRASZ_MOLTEN_RAIN: u32 = 25_150;
const SPELL_TIME_STOP: u32 = 25_158;
const SPELL_PRISMATIC_BARRIER: u32 = 25_159;
const SPELL_GLYPH_OF_WARDING: u32 = 25_166;
const SPELL_CALL_ANCIENTS: u32 = 25_167;
const SPELL_SHATTER_HAMMER: u32 = 25_182;
const SPELL_HOVER: u32 = 17_131;

/// The Scepter of the Shifting Sands prop (item 20738): display + virtual-item info. upstream:
/// `SetVirtualItem(BASE_ATTACK, ITEM_SCEPTER_OF_THE_SHIFTING_SANDS)`.
const SCEPTER_DISPLAY: u32 = 33_181;
const SCEPTER_INFO: [u8; 4] = [2, 4, 1, 13];
const BASE_ATTACK_SLOT: u8 = 0;

/// The dragons' cinematic yells/emotes (broadcast text). upstream: the `SAY_*` / `EMOTE_*` ids.
const SAY_ANACHRONOS_INTRO_1: u32 = 10_909;
const SAY_FANDRAL_INTRO_2: u32 = 10_910;
const EMOTE_MERITHRA_GLANCE: u32 = 10_912;
const SAY_MERITHRA_INTRO_3: u32 = 10_911;
const EMOTE_ARYGOS_NOD: u32 = 10_913;
const SAY_CAELESTRASZ_INTRO_4: u32 = 10_914;
const SAY_MERITHRA_INTRO_5: u32 = 10_908;
const SAY_MERITHRA_ATTACK_1: u32 = 10_903;
const SAY_ARYGOS_ATTACK_2: u32 = 10_904;
const SAY_ARYGOS_ATTACK_3: u32 = 10_901;
const SAY_CAELESTRASZ_ATTACK_4: u32 = 10_907;
const SAY_CAELESTRASZ_ATTACK_5: u32 = 10_902;
const SAY_ANACHRONOS_SEAL_1: u32 = 10_915;
const SAY_FANDRAL_SEAL_2: u32 = 10_916;
const SAY_ANACHRONOS_SEAL_3: u32 = 10_917;
const SAY_ANACHRONOS_SEAL_4: u32 = 10_930;
const SAY_ANACHRONOS_SEAL_5: u32 = 10_920;
const SAY_FANDRAL_SEAL_6: u32 = 10_921;
const EMOTE_FANDRAL_EXHAUSTED: u32 = 10_922;
const SAY_ANACHRONOS_EPILOGUE_1: u32 = 10_923;
const SAY_ANACHRONOS_EPILOGUE_2: u32 = 10_924;
const SAY_ANACHRONOS_EPILOGUE_3: u32 = 10_925;
const EMOTE_ANACHRONOS_SCEPTER: u32 = 10_926;
const SAY_FANDRAL_EPILOGUE_4: u32 = 10_927;
const SAY_FANDRAL_EPILOGUE_5: u32 = 10_928;
const EMOTE_FANDRAL_SHATTER: u32 = 10_929;
const SAY_ANACHRONOS_EPILOGUE_6: u32 = 10_931;
const SAY_FANDRAL_EPILOGUE_7: u32 = 10_932;
const EMOTE_ANACHRONOS_DISAPPOINTED: u32 = 10_933;
const EMOTE_ANACHRONOS_PICKUP: u32 = 10_934;
const SAY_ANACHRONOS_EPILOGUE_8: u32 = 10_935;

/// Movement point ids. upstream: `POINT_ID_*`.
const POINT_ID_DRAGON_ATTACK: u32 = 0;
const POINT_ID_EXIT: u32 = 1;
const POINT_ID_GATE: u32 = 2;
const POINT_ID_SCEPTER: u32 = 3;
const POINT_ID_SCEPTER_1: u32 = 4;
const POINT_ID_SCEPTER_2: u32 = 5;
const POINT_ID_EPILOGUE: u32 = 6;

/// Counts of the host. upstream: `MAX_KALDOREI` / `MAX_QIRAJI` / `MAX_CONQUERORS`.
const MAX_KALDOREI: usize = 20;
const MAX_QIRAJI: usize = 6;

/// Spawn positions for the four scripted dragons (Fandral, Arygos, Caelestrasz, Merithra).
/// upstream: `aEternalBoardNPCs[]`.
const DRAGON_SPAWNS: [(u32, (f32, f32, f32, f32)); 4] = [
    (NPC_FANDRAL_STAGHELM, (-8029.301, 1534.612, 2.609, 3.121)),
    (NPC_ARYGOS, (-8034.227, 1536.58, 2.609, 6.161)),
    (NPC_CAELESTRASZ, (-8031.935, 1532.658, 2.609, 1.012)),
    (NPC_MERITHRA, (-8034.106, 1534.224, 2.609, 0.290)),
];
/// The Anubisath Conqueror anchor points; the second doubles as the warrior-spawn centre.
/// upstream: `aQirajiWarriors[]`.
const CONQUEROR_SPAWNS: [(f32, f32, f32); 3] = [
    (-8092.12, 1508.32, 2.94),
    (-8096.54, 1525.84, 2.83),
    (-8097.81, 1541.74, 2.88),
];
/// Scripted move targets. upstream: `aEternalBoardMovement[]`.
const MOVE_DRAGON_FLIGHT: (f32, f32, f32) = (-8250.951, 1500.241, 110.0);
const MOVE_ANACHRONOS_GATE: (f32, f32, f32) = (-8107.867, 1526.102, 2.645);
const MOVE_FANDRAL_GATE: (f32, f32, f32) = (-8103.861, 1525.923, 2.677);
const MOVE_SHATTERED_SCEPTER: (f32, f32, f32) = (-8110.313, 1522.049, 2.618);
const MOVE_FANDRAL_EPILOGUE: (f32, f32, f32) = (-8100.921, 1527.74, 2.871);
const MOVE_SCEPTER_GATHER_1: (f32, f32, f32) = (-8115.27, 1515.926, 3.305);
const MOVE_SCEPTER_GATHER_2: (f32, f32, f32) = (-8116.879, 1530.615, 3.762);
const MOVE_FANDRAL_EXIT: (f32, f32, f32) = (-7997.79, 1548.664, 3.738);
const MOVE_ANACHRONOS_LAUNCH: (f32, f32, f32) = (-8061.933, 1496.196, 2.556);
const MOVE_ANACHRONOS_FLIGHT: (f32, f32, f32) = (-8008.705, 1446.063, 44.104);

/// upstream: `npc_anachronos_the_ancientAI` — the full "A Pawn on the Eternal Board" cinematic.
#[derive(Default)]
pub struct AnachronosTheAncientAi {
    /// The current scene stage. upstream: `m_uiEventStage`.
    stage: u8,
    /// Counts down to the next stage (0 = paused, advanced by a movement-inform instead).
    /// upstream: `m_uiEventTimer`.
    timer_ms: u32,
    /// The scripted dragons + battle trigger. upstream: the `m_ui*GUID`.
    fandral: Option<ObjectGuid>,
    merithra: Option<ObjectGuid>,
    caelestrasz: Option<ObjectGuid>,
    arygos: Option<ObjectGuid>,
    trigger: Option<ObjectGuid>,
    /// The player who started the scene, for quest completion. upstream: `m_uiPlayerGUID`.
    player: Option<ObjectGuid>,
}

impl AnachronosTheAncientAi {
    /// Summon the four scripted dragons at their start marks. upstream: `DoSummonDragons`.
    fn summon_dragons(ctx: &mut ScriptCtx<'_>) {
        for &(entry, pos) in &DRAGON_SPAWNS {
            ctx.summon_at(entry, pos, TempSpawn::dead(), None, None);
        }
    }

    /// Summon the Kaldorei + Qiraji host around the centre anchor and set them at each other.
    /// upstream: `DoSummonWarriors`.
    fn summon_warriors(ctx: &mut ScriptCtx<'_>) {
        let centre = CONQUEROR_SPAWNS[1];
        let summon_at_random = |ctx: &mut ScriptCtx<'_>, entry: u32, faction: u32| {
            let (x, y, z) = ctx.get_random_point(centre.0, centre.1, centre.2, 20.0);
            let guid = ctx.summon_at(entry, (x, y, z, 0.0), TempSpawn::dead(), None, None);
            ctx.set_creature_faction(guid, faction);
            guid
        };
        // The Kaldorei (faction 1608) and the Qiraji host (faction 14) — they aggro across the gap
        // by faction. upstream: the `SetFactionTemplateId` + `AttackStart` cross-pairing.
        for _ in 0..MAX_KALDOREI {
            summon_at_random(ctx, NPC_KALDOREI_INFANTRY, 1608);
        }
        for _ in 0..MAX_QIRAJI {
            summon_at_random(ctx, NPC_QIRAJI_WASP, 14);
            summon_at_random(ctx, NPC_QIRAJI_DRONE, 14);
            summon_at_random(ctx, NPC_QIRAJI_TANK, 14);
        }
        for &(x, y, z) in &CONQUEROR_SPAWNS {
            let guid = ctx.summon_at(
                NPC_ANUBISATH_CONQUEROR,
                (x, y, z, 0.0),
                TempSpawn::dead(),
                None,
                None,
            );
            ctx.set_creature_faction(guid, 14);
        }
    }

    /// Animate a gate gameobject near Anachronos. The vmangos gate-state machine (open-if-closed /
    /// prepare-close / close / reset) is reduced to playing the door animation — `use_door` swings
    /// the gate and auto-resets. The persistent AQ gate state is owned by the war-effort world-state
    /// system (the Scarab Gong); this scene's gate movement is a cosmetic replay. upstream:
    /// `AnimateAQGate` (cosmetic gate choreography).
    fn animate_gate(ctx: &mut ScriptCtx<'_>, go_entry: u32) {
        if let Some(go) = ctx.nearest_gameobject_guid(go_entry, GATE_REACH) {
            ctx.use_door(go);
        }
    }

    fn open_gates(ctx: &mut ScriptCtx<'_>) {
        Self::animate_gate(ctx, GO_AQ_BARRIER);
        Self::animate_gate(ctx, GO_AQ_GATE_ROOTS);
        Self::animate_gate(ctx, GO_AQ_GATE_RUNES);
    }

    /// A dragon casts its self-transform + hover, then its battle spell. upstream: the per-dragon
    /// transform/attack stages.
    fn dragon_cast(ctx: &mut ScriptCtx<'_>, dragon: ObjectGuid, spell: u32) {
        // upstream (vmangos): `pDragon->CastSpell(pDragon, spell, false)` — untriggered.
        ctx.creature_cast_at_self(dragon, spell);
    }

    /// Send a tracked dragon walking onto the battle trigger; it announces its attack on arrival
    /// (via [`summoned_movement_inform`]). upstream: the per-dragon `MovePoint(POINT_ID_DRAGON_ATTACK)`.
    fn send_dragon_to_trigger(&self, ctx: &mut ScriptCtx<'_>, dragon: Option<ObjectGuid>) {
        if let (Some(dragon), Some(trigger)) = (dragon, self.trigger)
            && let Some((x, y, z, _)) = ctx.unit_position(trigger)
        {
            ctx.move_summon_to(dragon, x, y, z, POINT_ID_DRAGON_ATTACK);
        }
    }

    /// Send a dragon flying off to the despawn point. upstream: the `SetFly` + `MovePoint(EXIT)` +
    /// `ForcedDespawn(20000)` per dragon.
    fn dragon_depart(ctx: &mut ScriptCtx<'_>, dragon: ObjectGuid) {
        let (x, y, z) = MOVE_DRAGON_FLIGHT;
        ctx.move_summon_to(dragon, x, y, z, POINT_ID_EXIT);
        ctx.despawn_creature_after(dragon, 20_000);
    }
}

impl CreatureScript for AnachronosTheAncientAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: `Reset` — the scene begins immediately once Anachronos stands (he is summoned
        // only to play it). `BeginScene` arms the first tick.
        self.stage = 0;
        self.timer_ms = 100;
        self.fandral = None;
        self.merithra = None;
        self.caelestrasz = None;
        self.arygos = None;
        self.trigger = None;
        self.player = None;
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Track the scripted dragons; the host is hostile by faction and needs no tracking here.
        // upstream: `JustSummoned`.
        match entry {
            NPC_FANDRAL_STAGHELM => self.fandral = Some(summon),
            NPC_MERITHRA => {
                self.merithra = Some(summon);
                ctx.set_creature_npc_flag(summon, NPC_FLAG_GOSSIP | NPC_FLAG_QUESTGIVER, false);
            }
            NPC_CAELESTRASZ => {
                self.caelestrasz = Some(summon);
                ctx.set_creature_npc_flag(summon, NPC_FLAG_GOSSIP | NPC_FLAG_QUESTGIVER, false);
            }
            NPC_ARYGOS => {
                self.arygos = Some(summon);
                ctx.set_creature_npc_flag(summon, NPC_FLAG_GOSSIP | NPC_FLAG_QUESTGIVER, false);
            }
            _ => {}
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, _move_type: u32, point_id: u32) {
        // Anachronos' own scripted moves resume the scene clock. upstream: `MovementInform`.
        match point_id {
            POINT_ID_GATE => {
                ctx.broadcast_text(SAY_ANACHRONOS_SEAL_4, None);
                // upstream (vmangos): `DoCastSpellIfCan(m_creature, SPELL_TIME_STOP)` — untriggered.
                let me = ctx.me();
                ctx.cast_with_flags(Some(me), SPELL_TIME_STOP, 0);
                self.timer_ms = 7000;
            }
            POINT_ID_SCEPTER_1 => {
                ctx.broadcast_text(EMOTE_ANACHRONOS_PICKUP, None);
                ctx.set_stand_state(STAND_STATE_KNEEL);
                self.timer_ms = 2000;
            }
            POINT_ID_SCEPTER_2 => {
                ctx.broadcast_text(SAY_ANACHRONOS_EPILOGUE_8, None);
                ctx.set_stand_state(STAND_STATE_KNEEL);
                self.timer_ms = 4000;
            }
            POINT_ID_EXIT => self.timer_ms = 1000,
            _ => {}
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point_id: u32,
    ) {
        // Fandral's scripted walk + the dragons' attack-run arrivals. upstream:
        // `SummonedMovementInform`.
        if self.fandral == Some(summon) {
            match point_id {
                POINT_ID_EPILOGUE => {
                    ctx.broadcast_text_by(summon, SAY_FANDRAL_EPILOGUE_7, None);
                    let me = ctx.me();
                    ctx.set_creature_facing_to(summon, me);
                    self.timer_ms = 8000;
                }
                POINT_ID_SCEPTER => {
                    let (x, y, z) = MOVE_FANDRAL_EPILOGUE;
                    ctx.move_summon_to(summon, x, y, z, POINT_ID_EPILOGUE);
                }
                POINT_ID_EXIT => ctx.despawn_creature_after(summon, 0),
                _ => {}
            }
        } else if point_id == POINT_ID_DRAGON_ATTACK {
            if self.merithra == Some(summon) {
                ctx.broadcast_text_by(summon, SAY_MERITHRA_ATTACK_1, None);
                self.timer_ms = 5000;
            } else if self.caelestrasz == Some(summon) {
                ctx.broadcast_text_by(summon, SAY_CAELESTRASZ_ATTACK_5, None);
                self.timer_ms = 3000;
            } else if self.arygos == Some(summon) {
                ctx.broadcast_text_by(summon, SAY_ARYGOS_ATTACK_3, None);
                self.timer_ms = 4000;
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one faithful 55-stage cinematic switch; the length is the stage count, not nesting"
    )]
    #[expect(
        clippy::match_same_arms,
        reason = "sequential cinematic stages are distinct beats even where two share a wait duration; \
                  merging their patterns would break the linear stage progression"
    )]
    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.timer_ms == 0 {
            return; // paused, waiting on a movement-inform to resume.
        }
        if self.timer_ms > diff {
            self.timer_ms -= diff;
            return;
        }
        let me = ctx.me();
        match self.stage {
            0 => {
                Self::summon_dragons(ctx);
                self.timer_ms = 2000;
            }
            1 => {
                ctx.broadcast_text(SAY_ANACHRONOS_INTRO_1, None);
                self.timer_ms = 3000;
            }
            2 => {
                Self::summon_warriors(ctx);
                Self::open_gates(ctx);
                ctx.emote(EMOTE_ONESHOT_SHOUT);
                self.timer_ms = 3000;
            }
            3 => {
                if let Some(fandral) = self.fandral {
                    ctx.set_creature_facing_to(fandral, me);
                    ctx.broadcast_text_by(fandral, SAY_FANDRAL_INTRO_2, None);
                }
                self.timer_ms = 6000;
            }
            4 => {
                if let (Some(merithra), Some(fandral)) = (self.merithra, self.fandral) {
                    ctx.set_creature_facing_to(fandral, merithra);
                    ctx.broadcast_text_by(merithra, EMOTE_MERITHRA_GLANCE, None);
                }
                self.timer_ms = 2000;
            }
            5 => {
                if let Some(merithra) = self.merithra {
                    ctx.broadcast_text_by(merithra, SAY_MERITHRA_INTRO_3, None);
                }
                self.timer_ms = 3000;
            }
            6 => {
                if let Some(arygos) = self.arygos {
                    ctx.broadcast_text_by(arygos, EMOTE_ARYGOS_NOD, None);
                    ctx.creature_emote(arygos, EMOTE_ONESHOT_YES);
                }
                self.timer_ms = 4000;
            }
            7 => {
                if let Some(caelestrasz) = self.caelestrasz {
                    ctx.broadcast_text_by(caelestrasz, SAY_CAELESTRASZ_INTRO_4, None);
                }
                self.timer_ms = 9000;
            }
            8 => {
                if let Some(merithra) = self.merithra {
                    ctx.broadcast_text_by(merithra, SAY_MERITHRA_INTRO_5, None);
                }
                self.timer_ms = 5000;
            }
            9 => {
                // Send Merithra to her attack mark; resume on the arrival inform.
                self.trigger = ctx.nearest_creature(NPC_ANACHRONOS_QUEST_TRIGGER, TRIGGER_REACH);
                self.send_dragon_to_trigger(ctx, self.merithra);
                self.timer_ms = 0;
            }
            10 => {
                if let Some(merithra) = self.merithra {
                    Self::dragon_cast(ctx, merithra, SPELL_GREEN_DRAGON_TRANSFORM);
                }
                self.timer_ms = 2000;
            }
            11 => {
                if let Some(merithra) = self.merithra {
                    ctx.creature_emote(merithra, EMOTE_ONESHOT_LIFTOFF);
                }
                self.timer_ms = 1000;
            }
            12 => {
                if let Some(arygos) = self.arygos {
                    ctx.broadcast_text_by(arygos, SAY_ARYGOS_ATTACK_2, None);
                }
                if let Some(merithra) = self.merithra {
                    // Hover is added, not cast: no cast visual. upstream (vmangos):
                    // `AddAura(17131)`.
                    ctx.add_unit_aura(merithra, SPELL_HOVER);
                    ctx.creature_cast_at_self(merithra, SPELL_MERITHRA_WAKE);
                }
                self.timer_ms = 3000;
            }
            13 => self.timer_ms = 5000, // Merithra's Wake visual lands on the host (cosmetic).
            14 => {
                if let Some(merithra) = self.merithra {
                    Self::dragon_depart(ctx, merithra);
                }
                self.timer_ms = 1000;
            }
            15 => {
                self.send_dragon_to_trigger(ctx, self.arygos);
                self.timer_ms = 0;
            }
            16 => {
                if let Some(arygos) = self.arygos {
                    Self::dragon_cast(ctx, arygos, SPELL_BLUE_DRAGON_TRANSFORM);
                }
                self.timer_ms = 2000;
            }
            17 => {
                if let Some(arygos) = self.arygos {
                    ctx.creature_emote(arygos, EMOTE_ONESHOT_LIFTOFF);
                }
                self.timer_ms = 1000;
            }
            18 => {
                if let Some(arygos) = self.arygos {
                    // Hover is added, not cast: no cast visual. upstream (vmangos):
                    // `AddAura(17131)`.
                    ctx.add_unit_aura(arygos, SPELL_HOVER);
                    ctx.creature_cast_at_self(arygos, SPELL_ARYGOS_VENGEANCE);
                }
                self.timer_ms = 3000;
            }
            19 => self.timer_ms = 3000, // Arygos' Vengeance visual (cosmetic).
            20 => {
                if let Some(arygos) = self.arygos {
                    Self::dragon_depart(ctx, arygos);
                }
                self.timer_ms = 1000;
            }
            21 => {
                if let Some(caelestrasz) = self.caelestrasz {
                    ctx.broadcast_text_by(caelestrasz, SAY_CAELESTRASZ_ATTACK_4, None);
                }
                self.timer_ms = 1000;
            }
            22 => {
                self.send_dragon_to_trigger(ctx, self.caelestrasz);
                self.timer_ms = 0;
            }
            23 => {
                if let Some(caelestrasz) = self.caelestrasz {
                    Self::dragon_cast(ctx, caelestrasz, SPELL_RED_DRAGON_TRANSFORM);
                }
                self.timer_ms = 2000;
            }
            24 => {
                if let Some(caelestrasz) = self.caelestrasz {
                    ctx.creature_emote(caelestrasz, EMOTE_ONESHOT_LIFTOFF);
                }
                self.timer_ms = 1000;
            }
            25 => {
                if let Some(caelestrasz) = self.caelestrasz {
                    // Hover is added, not cast: no cast visual. upstream (vmangos):
                    // `AddAura(17131)`.
                    ctx.add_unit_aura(caelestrasz, SPELL_HOVER);
                    ctx.creature_cast_at_self(caelestrasz, SPELL_CAELESTRASZ_MOLTEN_RAIN);
                }
                self.timer_ms = 3000;
            }
            26 => self.timer_ms = 5000, // Molten Rain visual + damage on the host (cosmetic).
            27 => {
                if let Some(caelestrasz) = self.caelestrasz {
                    Self::dragon_depart(ctx, caelestrasz);
                }
                if let Some(fandral) = self.fandral {
                    ctx.set_creature_facing_to(me, fandral);
                }
                ctx.broadcast_text(SAY_ANACHRONOS_SEAL_1, None);
                self.timer_ms = 5000;
            }
            28 => {
                if let Some(fandral) = self.fandral {
                    ctx.set_creature_facing_to(fandral, me);
                    ctx.broadcast_text_by(fandral, SAY_FANDRAL_SEAL_2, None);
                }
                self.timer_ms = 3000;
            }
            29 => {
                ctx.broadcast_text(SAY_ANACHRONOS_SEAL_3, None);
                self.timer_ms = 1000;
            }
            30 => {
                // Anachronos walks to the gate; resume on the gate arrival inform.
                let (x, y, z) = MOVE_ANACHRONOS_GATE;
                ctx.move_to_point(x, y, z, POINT_ID_GATE);
                self.timer_ms = 1000;
            }
            31 => {
                if let Some(fandral) = self.fandral {
                    let (x, y, z) = MOVE_FANDRAL_GATE;
                    ctx.move_summon_to(fandral, x, y, z, POINT_ID_GATE);
                }
                self.timer_ms = 0;
            }
            32 => {
                // upstream (vmangos): `DoCastSpellIfCan(m_creature, SPELL_PRISMATIC_BARRIER)`.
                let me = ctx.me();
                ctx.cast_with_flags(Some(me), SPELL_PRISMATIC_BARRIER, 0);
                Self::animate_gate(ctx, GO_AQ_BARRIER);
                self.timer_ms = 5000;
            }
            33 => {
                // upstream (vmangos): `DoCastSpellIfCan(m_creature, SPELL_GLYPH_OF_WARDING)`.
                let me = ctx.me();
                ctx.cast_with_flags(Some(me), SPELL_GLYPH_OF_WARDING, 0);
                Self::animate_gate(ctx, GO_AQ_GATE_RUNES);
                self.timer_ms = 4000;
            }
            34 => {
                ctx.broadcast_text(SAY_ANACHRONOS_SEAL_5, None);
                self.timer_ms = 3000;
            }
            35 => {
                if let Some(fandral) = self.fandral {
                    ctx.creature_cast_at_self(fandral, SPELL_CALL_ANCIENTS);
                    Self::animate_gate(ctx, GO_AQ_GATE_ROOTS);
                    ctx.broadcast_text_by(fandral, SAY_FANDRAL_SEAL_6, None);
                }
                self.timer_ms = 9000;
            }
            36 => {
                if let Some(fandral) = self.fandral {
                    ctx.broadcast_text_by(fandral, EMOTE_FANDRAL_EXHAUSTED, None);
                    ctx.set_creature_stand_state(fandral, STAND_STATE_KNEEL);
                    ctx.set_creature_facing_to(me, fandral);
                }
                self.timer_ms = 1000;
            }
            37 => {
                ctx.broadcast_text(SAY_ANACHRONOS_EPILOGUE_1, None);
                self.timer_ms = 6000;
            }
            38 => {
                ctx.broadcast_text(SAY_ANACHRONOS_EPILOGUE_2, None);
                self.timer_ms = 5000;
            }
            39 => {
                ctx.broadcast_text(SAY_ANACHRONOS_EPILOGUE_3, None);
                self.timer_ms = 15_000;
            }
            40 => {
                ctx.set_virtual_item(BASE_ATTACK_SLOT, SCEPTER_DISPLAY, SCEPTER_INFO);
                if let Some(fandral) = self.fandral {
                    ctx.broadcast_text(EMOTE_ANACHRONOS_SCEPTER, Some(fandral));
                }
                self.timer_ms = 1500;
            }
            41 => {
                ctx.clear_virtual_item(BASE_ATTACK_SLOT);
                ctx.emote(EMOTE_ONESHOT_BEG);
                self.timer_ms = 1500;
            }
            42 => {
                if let Some(fandral) = self.fandral {
                    // Fandral takes the scepter to shatter it. The scepter weapon prop on the
                    // *summoned* Fandral is omitted — there is no verb to set a virtual item on
                    // another creature (only on `me`); see the report. His stand + line are faithful.
                    ctx.set_creature_stand_state(fandral, STAND_STATE_STAND);
                    ctx.broadcast_text_by(fandral, SAY_FANDRAL_EPILOGUE_4, None);
                }
                self.timer_ms = 3000;
            }
            43 => {
                if let Some(fandral) = self.fandral {
                    ctx.broadcast_text_by(fandral, SAY_FANDRAL_EPILOGUE_5, None);
                }
                self.timer_ms = 9000;
            }
            44 => {
                if let Some(fandral) = self.fandral {
                    ctx.creature_cast_at_self(fandral, SPELL_SHATTER_HAMMER);
                    ctx.broadcast_text_by(fandral, EMOTE_FANDRAL_SHATTER, None);
                }
                self.timer_ms = 3000;
            }
            45 => {
                if let Some(fandral) = self.fandral {
                    let (x, y, z) = MOVE_SHATTERED_SCEPTER;
                    ctx.move_summon_to(fandral, x, y, z, POINT_ID_SCEPTER);
                }
                ctx.broadcast_text(SAY_ANACHRONOS_EPILOGUE_6, None);
                self.timer_ms = 0;
            }
            46 => {
                if let Some(fandral) = self.fandral {
                    let (x, y, z) = MOVE_FANDRAL_EXIT;
                    ctx.move_summon_to(fandral, x, y, z, POINT_ID_EXIT);
                    ctx.despawn_creature_after(fandral, 15_000);
                }
                self.timer_ms = 4000;
            }
            47 => {
                ctx.broadcast_text(EMOTE_ANACHRONOS_DISAPPOINTED, None);
                self.timer_ms = 1000;
            }
            48 => {
                let (x, y, z) = MOVE_SCEPTER_GATHER_1;
                ctx.move_to_point(x, y, z, POINT_ID_SCEPTER_1);
                self.timer_ms = 0;
            }
            49 => {
                let (x, y, z) = MOVE_SCEPTER_GATHER_2;
                ctx.move_to_point(x, y, z, POINT_ID_SCEPTER_2);
                ctx.set_stand_state(STAND_STATE_STAND);
                self.timer_ms = 0;
            }
            50 => {
                // Complete the quest for the player who started the scene. The Crystalline Tear
                // summons Anachronos as the accepting player's summon, so the summoner *is* that
                // player (filled once the summon finished loading, long before this late stage).
                // upstream: m_uiPlayerGUID, set in QuestAcceptGO_crystalline_tear.
                if let Some(player) = self.player.or_else(|| ctx.summoner()) {
                    self.player = Some(player);
                    ctx.complete_quest_event(player, QUEST_A_PAWN_ON_THE_ETERNAL_BOARD);
                }
                ctx.set_stand_state(STAND_STATE_STAND);
                self.timer_ms = 4000;
            }
            51 => {
                let (x, y, z) = MOVE_ANACHRONOS_LAUNCH;
                ctx.move_to_point(x, y, z, POINT_ID_EXIT);
                self.timer_ms = 0;
            }
            52 => {
                // upstream (vmangos): `m_creature->CastSpell(m_creature, SPELL_BRONZE_DRAGON_TRANSFORM,
                // false)` — untriggered.
                let me = ctx.me();
                ctx.creature_cast_at_self(me, SPELL_BRONZE_DRAGON_TRANSFORM);
                self.timer_ms = 1000;
            }
            53 => {
                ctx.emote(EMOTE_ONESHOT_LIFTOFF);
                self.timer_ms = 1000;
            }
            54 => {
                let (x, y, z) = MOVE_ANACHRONOS_FLIGHT;
                ctx.fly_to_point(x, y, z, POINT_ID_EXIT);
                ctx.despawn_after(5000);
                self.timer_ms = 0;
            }
            _ => self.timer_ms = 0,
        }
        self.stage = self.stage.saturating_add(1);
    }
}

/// upstream: `go_crystalline_tear` (`QuestAcceptGO_crystalline_tear`) — accepting "A Pawn on the
/// Eternal Board" at the Crystalline Tear summons Anachronos to play the scene.
///
/// `on_use` is a no-op (the tear is a quest-starter, used through the quest menu, not a clickable);
/// the scene fires from `on_quest_accept`.
pub struct CrystallineTear;

impl GoUseScript for CrystallineTear {
    fn on_use(&self, _ctx: &mut EventCtx<'_>) -> bool {
        false
    }

    fn on_quest_accept(&self, ctx: &mut EventCtx<'_>, quest: u32) {
        // upstream: QuestAcceptGO_crystalline_tear.
        if quest != QUEST_A_PAWN_ON_THE_ETERNAL_BOARD {
            return;
        }
        // Don't restart a scene already in progress. upstream: the GetClosestCreatureWithEntry guard
        // (searched from the GO; the accepting player stands at the tear, so a source-anchored scan
        // is equivalent).
        if ctx
            .nearest_creature(NPC_ANACHRONOS_THE_ANCIENT, ANACHRONOS_TRIGGER_REACH)
            .is_some()
        {
            return;
        }
        // Summon Anachronos at the tear; entry 15381 carries the scriptname, so his AI's `reset`
        // begins the cinematic, and `EventCtx::summon_at` records the accepting player as his
        // summoner (read back at the scene's quest-completion stage). He despawns himself at the end,
        // so no timed despawn is set. upstream: pPlayer->SummonCreature(..., TEMPSUMMON_CORPSE_DESPAWN)
        // + BeginScene.
        ctx.summon_at(
            NPC_ANACHRONOS_THE_ANCIENT,
            TEAR_SUMMON_POINT,
            TempSpawn::dead(),
            None,
            None,
        );
    }
}

// ───────────────────────────── Prince Thunderaan ─────────────────────────────
//
// The Thunderfury, Blessed Blade of the Windseeker finale. CMaNGOS ships the whole encounter as
// data: turning in quest 7786 ("Thunderaan the Windseeker") to Highlord Demitrian runs the
// `dbscripts_on_quest_end` 7786 summon (command 10) that conjures Prince Thunderaan, who then
// fights via EventAI (`creature_ai_scripts` casting Tendrils of Air + Tears of the Wind Seeker,
// and yelling 9572 on aggro). All of that already works.
//
// vmangos — the more faithful vanilla reproduction — adds two beats CMaNGOS lacks, and this native
// script supplies just those: the slow passive *reveal* before he turns on the raid, and the
// threat wipe each time Tendrils of Air lands (the "aggro roulette"). The two combat casts and the
// aggro yell stay EventAI-driven — a native CreatureScript and EventAI rows coexist, so the script
// must not re-implement them. Bound by entry (14435) in `lib.rs` because classic-db sets no
// ScriptName. This is a deliberate vmangos-over-CMaNGOS deviation; do not "parity-correct" it back.
//
// upstream: vmangos `generic_scripts` id 14435 (the reveal sequence) + `creature_ai_events`
// event_type 36 on Tendrils of Air (the threat reset). CMaNGOS has neither.

/// Tendrils of Air — its landing wipes his threat. upstream: the vmangos event_type-36 spell match.
const SPELL_TENDRILS_OF_AIR: u32 = 23_009;
/// Tears of the Wind Seeker — his other timed cast, driven by `EventAI` (named only for the test that
/// asserts it does *not* trigger the threat wipe). upstream: `creature_ai_scripts` 1443504.
#[cfg(test)]
const SPELL_TEARS_OF_THE_WIND_SEEKER: u32 = 23_011;

/// The friendly faction he wears during the reveal, so he holds fire until it ends. upstream: the
/// vmangos summon spawns him passive before the reveal flips him hostile.
const FACTION_THUNDERAAN_PASSIVE: u32 = 35;
/// His native (`creature_template`) hostile faction, restored at the end of the reveal. vmangos
/// flips to 834 (Elemental); restoring the imported template's own 91 reproduces that creature's
/// hostility without second-guessing the `FactionTemplate` DBC.
const FACTION_THUNDERAAN_HOSTILE: u32 = 91;

/// The reveal beats, by elapsed offset from spawn. upstream: vmangos `generic_scripts` 14435 delays
/// 3 s / 9 s / 12 s.
const REVEAL_SAY_1_MS: u32 = 3_000;
const REVEAL_SAY_2_MS: u32 = 9_000;
const REVEAL_ENGAGE_MS: u32 = 12_000;
/// The two reveal lines. The third line (9572) is said by the existing `EventAI` aggro row when he
/// engages, so it is not duplicated here. upstream: `broadcast_text` 9570 / 9571.
const TEXT_THUNDERAAN_REVEAL_1: u32 = 9570;
const TEXT_THUNDERAAN_REVEAL_2: u32 = 9571;

/// Whether a landing spell triggers the threat wipe — only Tendrils of Air does. upstream: the
/// vmangos event_type-36 spell-id match.
fn resets_threat_on_hit(spell: u32) -> bool {
    spell == SPELL_TENDRILS_OF_AIR
}

/// The reveal phase: passive until he turns on the raid, after which `EventAI` owns the fight.
#[derive(Default, PartialEq, Eq)]
enum ThunderaanPhase {
    /// Summoned, passive, playing the reveal lines.
    #[default]
    Reveal,
    /// Hostile: the `EventAI` cast rotation drives combat; the native script only wipes threat.
    Combat,
}

/// upstream: the vmangos Prince Thunderaan reveal + Tendrils-of-Air threat wipe (CMaNGOS inert).
#[derive(Default)]
pub struct PrinceThunderaanAi {
    phase: ThunderaanPhase,
    /// Elapsed time in the reveal. upstream: the `generic_scripts` delay clock.
    reveal_ms: u32,
    /// How many reveal beats have fired (0..=3).
    beat: u8,
}

impl CreatureScript for PrinceThunderaanAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // `reset` fires on both the initial spawn and on evade. Once the reveal has handed off to
        // combat, an evade (e.g. a raid wipe) must leave him hostile and must not replay the
        // reveal — so only arm it on a fresh spawn.
        if self.phase == ThunderaanPhase::Combat {
            return;
        }
        // The quest-7786 dbscript summons him at his hostile template faction; hold him passive so
        // the reveal can play before he engages. upstream: the vmangos passive spawn.
        ctx.set_faction(FACTION_THUNDERAAN_PASSIVE);
        self.reveal_ms = 0;
        self.beat = 0;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // EventAI owns combat (the two timed casts + the aggro yell); the native script only
        // choreographs the pre-combat reveal.
        if self.phase != ThunderaanPhase::Reveal {
            return;
        }
        self.reveal_ms = self.reveal_ms.saturating_add(diff);

        if self.beat < 1 && self.reveal_ms >= REVEAL_SAY_1_MS {
            ctx.broadcast_text(TEXT_THUNDERAAN_REVEAL_1, None);
            self.beat = 1;
        }
        if self.beat < 2 && self.reveal_ms >= REVEAL_SAY_2_MS {
            ctx.broadcast_text(TEXT_THUNDERAAN_REVEAL_2, None);
            self.beat = 2;
        }
        if self.beat < 3 && self.reveal_ms >= REVEAL_ENGAGE_MS {
            // Restore his hostile faction; the aggro scan engages the raid standing on him and the
            // EventAI aggro row yells 9572. We rely on natural aggro rather than targeting the
            // dbscript summoner — that is the questgiver (Demitrian), not a player.
            ctx.set_faction(FACTION_THUNDERAAN_HOSTILE);
            self.phase = ThunderaanPhase::Combat;
            self.beat = 3;
        }
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, _target: ObjectGuid, spell: u32) {
        // "Aggro roulette": each Tendrils of Air landing wipes his threat. upstream: vmangos
        // `creature_ai_events` event_type 36 on this spell (CMaNGOS has no such row).
        if resets_threat_on_hit(spell) {
            ctx.reset_threat();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_wind_stone_summon_spell_resolves_to_a_lord() {
        // Act + Assert
        for spell in WIND_STONE_SUMMON_SPELLS {
            assert!(
                wind_stone_lord_for_spell(spell).is_some(),
                "summon spell {spell} should name a lord"
            );
        }
    }

    #[test]
    fn specific_wind_stone_spells_map_to_their_named_lord() {
        // The four element-specific Templar casts. upstream: the `switch (spellId)`.
        assert_eq!(wind_stone_lord_for_spell(24_744), Some(15_209)); // fire
        assert_eq!(wind_stone_lord_for_spell(24_760), Some(15_211)); // water
        assert_eq!(wind_stone_lord_for_spell(24_786), Some(15_203)); // royal fire
        assert_eq!(wind_stone_lord_for_spell(24_790), Some(15_305)); // royal water
    }

    #[test]
    fn random_wind_stone_spells_pick_within_their_tier() {
        // Arrange
        let templar = wind_stone_lord_for_spell(24_734).expect("templar random resolves");
        let duke = wind_stone_lord_for_spell(24_763).expect("duke random resolves");
        let royal = wind_stone_lord_for_spell(24_784).expect("royal random resolves");
        // Assert
        assert!(TEMPLARS.contains(&templar));
        assert!(DUKES.contains(&duke));
        assert!(ROYALS.contains(&royal));
    }

    #[test]
    fn unknown_spell_summons_no_lord() {
        assert_eq!(wind_stone_lord_for_spell(12_345), None);
    }

    #[test]
    fn wind_stone_lord_grace_window_matches_the_reference() {
        // upstream: the 8 s AddLambdaEventAtOffset that clears UNIT_FLAG_IMMUNE_TO_PLAYER + AttackStart.
        assert_eq!(WIND_STONE_LORD_GRACE_MS, 8_000);
    }

    #[test]
    fn spawn_text_is_keyed_by_lord_tier() {
        // A Templar yells from the templar set, a Duke from the duke set, etc.
        assert!([10_686, 10_694, 10_695, 10_696].contains(&wind_stone_spawn_text(15_209)));
        assert!([10_801, 10_802, 10_803, 10_804].contains(&wind_stone_spawn_text(15_206)));
        assert!([10_805, 10_806, 10_807, 10_810].contains(&wind_stone_spawn_text(15_203)));
        assert_eq!(wind_stone_spawn_text(99_999), 0);
    }

    #[test]
    fn wind_stone_summon_point_overrides_known_stones_else_falls_back() {
        // Arrange
        let fallback = (1.0, 2.0, 3.0, 4.0);
        // Act + Assert
        assert_eq!(
            wind_stone_summon_point(GO_WIND_STONE_1, fallback),
            (-7927.48, 1935.30, 5.61, 4.764_75)
        );
        assert_eq!(wind_stone_summon_point(999_999, fallback), fallback);
    }

    #[test]
    fn the_calling_ritual_runs_the_full_spoken_sequence() {
        // The C++ has cases 1–28; cases 0/2/27/28 are GO + flag bookkeeping, leaving the spoken
        // spine. The first beat speaks 10762 and the last is Baristolth's 10854.
        assert_eq!(RITUAL.first().map(|s| s.text), Some(10_762));
        assert_eq!(RITUAL.last().map(|s| s.text), Some(10_854));
        assert!(RITUAL.last().is_some_and(|s| s.by_baristolth));
    }

    #[test]
    fn the_calling_summons_three_prisms_that_outlast_the_ritual() {
        // upstream: three SummonGameObject(GO_GLYPHED_CRYSTAL) calls; the prisms must linger past the
        // spoken ritual (the case-27 delete) — sum of the beat delays plus the opening 4 s gap.
        assert_eq!(GO_GLYPHED_CRYSTAL, 180_514);
        assert_eq!(PRISM_POINTS.len(), 3);
        let ritual_ms: u32 = 4_000 + RITUAL.iter().map(|s| s.delay_ms).sum::<u32>();
        assert!(PRISM_LINGER_SECS * 1_000 >= ritual_ms);
    }

    #[test]
    fn krug_narration_runs_seven_lines_to_completion() {
        // upstream: SAY_LINE_2..8 on the rolling speech clock.
        assert_eq!(KRUG_SPEECH.len(), 7);
        assert_eq!(KRUG_SPEECH.first().map(|&(text, _)| text), Some(-1_780_132));
        assert_eq!(KRUG_SPEECH.last().map(|&(text, _)| text), Some(-1_780_138));
    }

    #[test]
    fn hunter_killer_walks_sixteen_waypoints() {
        // upstream: HUNTERKILLER_WAYPOINTS_NUMBER == 16.
        assert_eq!(HUNTERKILLER_PATH.len(), 16);
    }

    #[test]
    fn crystalline_tear_entry_is_the_quest_starter() {
        assert_eq!(GO_CRYSTALLINE_TEAR, 180_633);
    }

    #[test]
    fn thunderaan_reveal_beats_are_ordered_and_named() {
        // The reveal speaks 9570 then 9571 before engaging, on the vmangos 3 s / 9 s / 12 s clock.
        assert_eq!(
            (REVEAL_SAY_1_MS, REVEAL_SAY_2_MS, REVEAL_ENGAGE_MS),
            (3_000, 9_000, 12_000)
        );
        assert_eq!(TEXT_THUNDERAAN_REVEAL_1, 9570);
        assert_eq!(TEXT_THUNDERAAN_REVEAL_2, 9571);
    }

    #[test]
    fn thunderaan_reveal_ends_by_turning_hostile() {
        // He holds a friendly faction through the reveal, then flips to his hostile template faction.
        assert_ne!(FACTION_THUNDERAAN_PASSIVE, FACTION_THUNDERAAN_HOSTILE);
    }

    #[test]
    fn only_tendrils_of_air_wipes_thunderaans_threat() {
        // upstream: the vmangos event_type-36 row keys on Tendrils of Air alone.
        assert!(resets_threat_on_hit(SPELL_TENDRILS_OF_AIR));
        assert!(!resets_threat_on_hit(SPELL_TEARS_OF_THE_WIND_SEEKER));
    }

    #[test]
    fn romankhan_marks_only_his_three_signature_spells() {
        // upstream: SpellHitTarget keys on Wilt / Suffering of Sanity / System Shock.
        assert!(is_romankhan_signature_spell(SPELL_WILT));
        assert!(is_romankhan_signature_spell(SPELL_SUFFERING_OF_SANITY));
        assert!(is_romankhan_signature_spell(SPELL_SYSTEM_SHOCK));
        assert!(!is_romankhan_signature_spell(0));
        assert!(!is_romankhan_signature_spell(SPELL_WILT - 1));
    }

    #[test]
    fn romankhan_death_bonus_is_two_percent_of_max_mana() {
        // upstream: MaxMana * 0.02f. Integer math over a round pool gives the exact 2 %.
        let max_mana = 5_000_u32;
        let bonus = max_mana * MANA_PER_DEATH_PCT / 100;
        assert_eq!(bonus, 100);
    }
}

#[cfg(test)]
mod cast_target_tests {
    use world_core::scripts::CreatureScript;
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate};
    use world_core::world::testkit::ScriptHarness;

    use super::{
        AnachronosTheAncientAi, NPC_SOLENOR_THE_SLAYER, SPELL_CRIPPLING_CLIP, SPELL_HOVER,
        SPELL_WING_CLIP_R3, SolenorAi,
    };

    /// Merithra takes her Hover as an added aura, not a cast: it lands on her with no
    /// `SMSG_SPELL_GO` for the clients to play.
    /// upstream: vmangos `silithus.cpp` (:1703, `pMerithra->AddAura(17131)`; :1754 Arygos and
    /// :1809 Caelestrasz likewise)
    #[tokio::test]
    async fn merithra_hovers_by_an_added_aura() {
        let mut hover = SpellTemplate::test_zeroed();
        hover.id = SPELL_HOVER;
        // `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_CASTER` / `SPELL_AURA_DUMMY`, with a visual so a
        // cast would be sent.
        hover.effect = [6, 0, 0];
        hover.implicit_target_a = [1, 0, 0];
        hover.apply_aura = [4, 0, 0];
        hover.spell_visual = 1;
        let mut map = ScriptHarness::new().with_map_id(1, 0).with_spells([hover]);
        let observer = map.spawn_player();
        // Anachronos (15381) and Merithra of the Dream (15378).
        let anachronos = map.spawn_creature(15_381, |_| {});
        let merithra = map.spawn_creature(15_378, |_| {});
        let mut ai = AnachronosTheAncientAi {
            stage: 12,
            timer_ms: 1,
            merithra: Some(merithra),
            ..AnachronosTheAncientAi::default()
        };

        ai.update(&mut map.ctx(anachronos), 1);

        assert_eq!(map.aura_casters(merithra, SPELL_HOVER), vec![merithra]);
        assert!(
            map.spell_go_targets(observer, SPELL_HOVER).is_empty(),
            "no cast is sent"
        );
    }

    /// Wing Clip (rank 3) makes Solenor cast Crippling Clip NAMING himself: an exclude-caster
    /// stand-in aimed at its caster that way is refused. upstream: `silithus.cpp`
    /// `npc_solenorAI::SpellHit` — `DoCastSpellIfCan(m_creature, SPELL_CRIPPLING_CLIP,
    /// CAST_TRIGGERED)` → classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4902-4908).
    #[tokio::test]
    async fn solenors_crippling_clip_names_himself() {
        let mut clip = SpellTemplate::test_zeroed();
        clip.id = SPELL_CRIPPLING_CLIP;
        // `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_CASTER` / `SPELL_AURA_MOD_RESISTANCE`.
        clip.effect = [6, 0, 0];
        clip.implicit_target_a = [1, 0, 0];
        clip.apply_aura = [22, 0, 0];
        clip.misc_value = [1, 0, 0];
        clip.base_dice = [1, 0, 0];
        clip.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new().with_map_id(1, 0).with_spells([clip]);
        let solenor = map.spawn_creature(NPC_SOLENOR_THE_SLAYER, |_| {});
        let hunter = map.spawn_player();

        SolenorAi::default().spell_hit(&mut map.ctx(solenor), hunter, SPELL_WING_CLIP_R3);

        assert!(
            map.aura_casters(solenor, SPELL_CRIPPLING_CLIP).is_empty(),
            "CastSpell(m_creature) of an exclude-caster spell is refused"
        );
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it that goes off shows on its caster.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// The Anachronos cinematic's spells are untriggered casts, each announced with
    /// `SMSG_SPELL_START`: a dragon's transform and battle spell, Anachronos's Time Stop, Prismatic
    /// Barrier and Glyph of Warding.
    /// upstream (vmangos): `silithus.cpp` `npc_anachronos_the_ancientAI` (`pMerithra->CastSpell(
    /// pMerithra, SPELL_GREEN_DRAGON_TRANSFORM, false)`, `(pMerithra, SPELL_MERITHRA_WAKE, false)`,
    /// `DoCastSpellIfCan(m_creature, SPELL_TIME_STOP)`, `(m_creature, SPELL_PRISMATIC_BARRIER)`,
    /// `(m_creature, SPELL_GLYPH_OF_WARDING)`)
    #[tokio::test]
    async fn the_anachronos_cinematic_casts_are_untriggered() {
        let spells = [
            SPELL_GREEN_DRAGON_TRANSFORM,
            SPELL_MERITHRA_WAKE,
            SPELL_TIME_STOP,
            SPELL_PRISMATIC_BARRIER,
            SPELL_GLYPH_OF_WARDING,
            SPELL_HOVER,
        ];
        let fresh = || {
            let mut map = ScriptHarness::new()
                .with_map_id(1, 0)
                .with_spells(spells.map(self_aura));
            let player = map.spawn_player();
            let anachronos = map.spawn_creature(NPC_ANACHRONOS_THE_ANCIENT, |_| {});
            let merithra = map.spawn_creature(NPC_MERITHRA, |_| {});
            let _ = map.sent_opcodes(player);
            (map, player, anachronos, merithra)
        };

        // A dragon's transform.
        let (mut map, player, anachronos, merithra) = fresh();
        AnachronosTheAncientAi::dragon_cast(
            &mut map.ctx(anachronos),
            merithra,
            SPELL_GREEN_DRAGON_TRANSFORM,
        );
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "transform"
        );

        // Merithra's Wake (stage 12).
        let (mut map, player, anachronos, merithra) = fresh();
        let mut ai = AnachronosTheAncientAi {
            stage: 12,
            timer_ms: 1,
            merithra: Some(merithra),
            ..AnachronosTheAncientAi::default()
        };
        ai.update(&mut map.ctx(anachronos), 1);
        assert!(map.sent_opcodes(player).contains(&SMSG_SPELL_START), "Wake");

        // Time Stop as he reaches the gate.
        let (mut map, player, anachronos, _merithra) = fresh();
        AnachronosTheAncientAi::default().on_movement_inform(
            &mut map.ctx(anachronos),
            0,
            POINT_ID_GATE,
        );
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "Time Stop"
        );

        // Prismatic Barrier (stage 32) and Glyph of Warding (stage 33).
        for stage in [32, 33] {
            let (mut map, player, anachronos, _merithra) = fresh();
            let mut ai = AnachronosTheAncientAi {
                stage,
                timer_ms: 1,
                ..AnachronosTheAncientAi::default()
            };
            ai.update(&mut map.ctx(anachronos), 1);
            assert!(
                map.sent_opcodes(player).contains(&SMSG_SPELL_START),
                "stage {stage}"
            );
        }
    }
}
