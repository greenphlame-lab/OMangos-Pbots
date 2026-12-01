# `spell_scripts` triage — the 89 names the startup warning lists

**Read-only triage, no source changed by it.** Machine ledger:
[`SPELL_SCRIPTS_TRIAGE.tsv`](./SPELL_SCRIPTS_TRIAGE.tsv) (`name`, `rows`, `state`, `upstream`,
`evidence`).

The world server warns at startup that `spell_scripts` names 89 scripts across 222 rows that this
port does not implement. That count was inflated: the pairing test was "is this `ScriptName` in the
name registry?", but this port has a second route from a script to a spell that upstream does not —
`ScriptRegistry::bind_spell`/`bind_aura` attach a script to a spell **id** directly. Rows served
that way were reported as missing content while the behaviour ran.

That is fixed in `ScriptRegistry::pair_spell_script_names`, which now counts such a row under a new
`already_native` tally instead. What is left below is measured against the real registry.

## Where the 89 stand

| State | Names | Meaning |
|---|---|---|
| `ALREADY-NATIVE` | 12 | Every spell id the row-set names already resolves through `registry.spell_script`/`aura_script`. Measured, not judged. No longer counted as missing. |
| `CORE-IMPLEMENTED` | 5 | Behaviour is complete but lives in `world-core`'s effect dispatch rather than the script registry, so no registry entry exists to detect. Hand-verified against the upstream script this session; each carries its site in the ledger's `evidence` column. |
| `PORT` | 72 | No implementation found. Real work. |

`ALREADY-NATIVE`: `spell_banish_exile`, `spell_clear_web_wrap`,
`spell_cthun_digestive_acid_periodic`, `spell_devour_magic`, `spell_greater_invisibility_mob`,
`spell_plague_wave_controller`, `spell_seal_of_the_crusader`, `spell_summon_unrelenting`,
`spell_thaddius_charge_buff`, `spell_thaddius_charge_damage`, `spell_tribal_death`,
`spell_warrior_execute`.

`CORE-IMPLEMENTED`: `spell_arcane_concentration`, `spell_judgement`, `spell_life_tap`,
`spell_soul_link`, `spell_tame_beast_dummy`.

Between them those two states account for **every one of the seven class scripts** upstream keeps
in `Spells/Scripts/Scripting/ClassScripts/` — Execute, Seal of the Crusader, Devour Magic, Life
Tap, Judgement, Soul Link and Tame Beast. There is nothing to port in that group; it was
misreported.

### Three names no reference implements

`spell_arcane_concentration`, `spell_greater_invisibility_mob` and `spell_summon_unrelenting` have
no implementation in CMaNGOS classic **or** VMaNGOS — classic-db ships rows neither reference
honours. All three happen to be covered here anyway; nothing is owed upstream.

## The 72 to port, by upstream owner

Grouped by the file that implements them, which is also the unit of work: an encounter's spell
scripts are written with its boss, not one at a time. `rows` is how many `spell_scripts` rows the
group's names carry.

| Upstream file | Names | Rows | Scripts |
|---|---|---|---|
| `world/lunar_festival.cpp` | 12 | 93 | `spell_lunar_festival_cluster_big_d`, `spell_lunar_festival_cluster_big_n`, `spell_lunar_festival_cluster_big_se`, `spell_lunar_festival_cluster_big_sw`, `spell_lunar_festival_cluster_big_u`, `spell_lunar_festival_cluster_small_d`, `spell_lunar_festival_cluster_small_n`, `spell_lunar_festival_cluster_small_se`, `spell_lunar_festival_cluster_small_sw`, `spell_lunar_festival_cluster_small_u`, `spell_lunar_festival_firework`, `spell_lunar_festival_firework_single` |
| `kalimdor/temple_of_ahnqiraj/boss_cthun.cpp` | 8 | 13 | `spell_cthun_check_reset`, `spell_cthun_exit_stomach`, `spell_cthun_mouth_tentacle`, `spell_cthun_periodic_eye_trigger`, `spell_cthun_periodic_rotate`, `spell_cthun_rotate_trigger`, `spell_cthun_tentacles_summon`, `spell_hook_tentacle_trigger` |
| `kalimdor/temple_of_ahnqiraj/boss_viscidus.cpp` | 8 | 9 | `spell_rejoin_viscidus`, `spell_summon_toxic_slime`, `spell_viscidus_despawn_adds`, `spell_viscidus_explode`, `spell_viscidus_grows`, `spell_viscidus_shrinks`, `spell_viscidus_suicide`, `spell_viscidus_summon_globs` |
| `kalimdor/feralas.cpp` | 5 | 5 | `spell_capture_faerie_dragon`, `spell_capture_hippogryph`, `spell_capture_mountain_giant`, `spell_capture_treant`, `spell_capture_wildkin` |
| `battlegrounds/battlegrounds.cpp` | 4 | 12 | `spell_battleground_banner_trigger`, `spell_flag_aura_bg`, `spell_flag_click_bg`, `spell_opening_capping` |
| `eastern_kingdoms/naxxramas/boss_gluth.cpp` | 4 | 4 | `spell_gluth_call_all_zombies`, `spell_gluth_decimate`, `spell_gluth_zombie_search`, `spell_gluth_zombie_search_heal` |
| `eastern_kingdoms/naxxramas/boss_sapphiron.cpp` | 3 | 3 | `spell_sapphiron_blizzard`, `spell_sapphiron_despawn_buffet`, `spell_sapphiron_icebolt` |
| `kalimdor/temple_of_ahnqiraj/boss_skeram.cpp` | 3 | 3 | `spell_initialize_image`, `spell_initialize_images`, `spell_teleport_image` |
| `world/scourge_invasion.cpp` | 3 | 3 | `spell_communique_trigger`, `spell_despawner_self`, `spell_summon_boss` |
| `eastern_kingdoms/blackwing_lair/boss_razorgore.cpp` | 2 | 2 | `spell_calm_dragonkin`, `spell_possess_razorgore` |
| `eastern_kingdoms/naxxramas/boss_kelthuzad.cpp` | 2 | 5 | `spell_icecrown_guardian_periodic`, `spell_trigger_KT_add` |
| `eastern_kingdoms/zulgurub/boss_renataki.cpp` | 2 | 2 | `spell_renataki_vanish`, `spell_renataki_vanish_teleport` |
| `(no upstream implementation)` | 1 | 1 | `spell_web_wrap` |
| `eastern_kingdoms/naxxramas/boss_gothik.cpp` | 1 | 2 | `spell_check_gothik_side` |
| `eastern_kingdoms/scarlet_monastery/instance_scarlet_monastery.cpp` | 1 | 1 | `spell_ab_effect_000` |
| `eastern_kingdoms/shadowfang_keep/shadowfang_keep.cpp` | 1 | 1 | `spell_forsaken_skill` |
| `eastern_kingdoms/stratholme/boss_baroness_anastari.cpp` | 1 | 1 | `spell_anastari_possess` |
| `eastern_kingdoms/sunken_temple/sunken_templeScripts.cpp` | 1 | 1 | `spell_hakkar_summoned` |
| `eastern_kingdoms/western_plaguelands.cpp` | 1 | 1 | `spell_placing_beacon_torch` |
| `eastern_kingdoms/zulgurub/boss_arlokk.cpp` | 1 | 1 | `spell_arlokk_vanish` |
| `eastern_kingdoms/zulgurub/boss_mandokir.cpp` | 1 | 1 | `spell_despawn_chained_spirits` |
| `eastern_kingdoms/zulgurub/boss_thekal.cpp` | 1 | 1 | `spell_thekal_resurrect` |
| `eastern_kingdoms/zulgurub/zulgurubScripts.cpp` | 1 | 1 | `spell_summon_shade_of_jindo` |
| `kalimdor/dire_maul/dire_maul.cpp` | 1 | 1 | `spell_ritual_candle_aura` |
| `kalimdor/moonglade.cpp` | 1 | 1 | `spell_conjure_dream_rift` |
| `kalimdor/temple_of_ahnqiraj/boss_fankriss.cpp` | 1 | 3 | `spell_entangle_fankriss` |
| `kalimdor/temple_of_ahnqiraj/boss_ouro.cpp` | 1 | 1 | `spell_periodic_scarab_trigger` |
| `kalimdor/temple_of_ahnqiraj/mob_anubisath_sentinel.cpp` | 1 | 1 | `spell_anubisath_share_powers` |
## Notes for whoever picks these up

- The registry seam is `crates/content/src/spells/<class>.rs` for class scripts and the
  per-instance modules under `crates/content/src/{eastern_kingdoms,kalimdor}/` for encounters:
  `registry.bind_spell_name(…)` / `bind_aura_name(…)` mirror upstream's
  `RegisterSpellScript<T>("…")`, and `bind_spell(id, …)` / `bind_aura(id, …)` are the by-id route.
- Prefer the **name** binding where upstream uses one — it keeps the `spell_scripts` row doing its
  job and keeps the two servers diffable. Reach for the by-id route only where a name cannot serve,
  as `WarriorExecute` does (one instance per rank, each carrying its own rank id).
- Several of the encounters in the table are already ported — `crates/content/src/kalimdor/`
  `temple_of_ahnqiraj.rs` and `crates/content/src/eastern_kingdoms/naxxramas.rs` both reference
  spell ids from their `PORT` rows. Read the existing module before assuming a script is absent;
  the gap may be one hook on a boss that is otherwise complete.
- Green tests are not "done" for an encounter script — watch it in a live instance.
