# Needs Human / Group Testing

Everything that is **gate-clean (compiles, idiomatic, faithful to the C++) but cannot be
verified by the automated test suite or the headless client harness** — it needs a real
play-session (often a group, or a specific class/level/items). Tick the box when a thing
works end-to-end. **Part 1** is the scripted quests (the bulk); **Part 2** is the non-quest
scripted mechanics (the engine fixes).

The harness can log a character in and walk it, but it cannot reliably drive multi-step
quest dialogs, escort/timed events, group play, or class-specific spell rotations. Gate
tests check what the server *writes*, not whether the quest *plays* — hence this list.

The server reads `creature_template.scriptname`; all of these bind at map load. If something
"does nothing", first confirm the server is on a build that includes the script (rebuild +
restart) and that you **fully exited and relaunched the client** (a relog does not clear the
client's per-process name/query cache — stale entries wedge unit names at `"..."` and make
friendly NPCs read as invalid spell targets).

---

# Part 1 — Scripted quests

## Test-session prep

- **GM account** (`security_level >= 1`): `.gm on` / `.gm off` toggles invulnerability +
  aggro immunity (you can still `.die` a mob in GM mode to clear a camp).
- **Level / class / race gates** below are real — a quest won't offer if you don't meet
  them. Most are map 1 (Kalimdor); a few garments/triage variants are map 0 (Eastern
  Kingdoms). Cross-map `.tele` is still blocked, so make a character that *starts* on the
  right continent and `.go xyz <x> <y> <z>` to the giver.
- Handy GM commands: `.levelup <n>`, `.learn <spell>`, `.additem <id> [n]`, `.go xyz`,
  `.die` (selection), `.revive`, `.cast <spell>` (lands a spell on your selection — useful
  for the spell-triggered scripts).
- Race masks below: **A** = Alliance-only, **H** = Horde-only, **Any** = both.

---

## Darkshore (`darkshore.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Plagued Lands** (2118) | A · 10 | Tharnariun Treetender (6437, 397) |
| [ ] | **Therylune's Escape** (945) | A · 10 | Therylune (4520, 410) |
| [ ] | **The Sleeper Has Awakened** (5321) | A · 17 | Kerlonian Evershade (4996, 34) |
| [ ] | **The Absent Minded Prospector** (731) | A · 15 | Prospector Remtravel (4679, 602) |
| [ ] | **Gyromast's Revenge** (2078) | A · 14 | Gelkak Gyromast (7745, -769) |
| [ ] | **Escape Through Stealth** (995) | A · 10 | Volcor (4608, -6) |
| [ ] | **Escape Through Force** (994) | A · 10 | Volcor (4608, -6) |

- **Plagued Lands** (`npc_rabid_bear`): in the field, cast **Bear Capture** (`.cast 9439`
  on a wild Rabid Thistle Bear) — it morphs to a calmed bear, gives 1/1 credit, and trails
  you. *(Field-verified earlier.)*
- **Therylune's Escape** (`npc_therylune`): accept from Therylune; she walks you to the
  Cliffspring River camp and bids farewell.
- **The Sleeper Has Awakened** (`npc_kerlonian`): accept; Kerlonian follows but **dozes off**
  periodically (sleep animation, stops). Use the **Sleeper's Blessed Vial** (`.cast 17536`
  on him) to wake him. Deliver him to Liladris near Auberdine.
- **The Absent Minded Prospector** (`npc_prospector_remtravel`): accept; he escorts to the
  Ameth'Aran ruins, speaks at waypoints, and ends at the dig site. *(Note: the upstream
  ambush-NPC ordering is inert here — ambushers aggro by proximity instead.)*
- **Gyromast's Revenge** (`npc_threshwackonator`): the Threshwackonator escort robot — open
  its gossip and pick **"Turn the key to start the machine."** It follows you; near Gelkak
  Gyromast it **turns hostile and attacks you** (intended — kill it to finish).
- **Escape Through Stealth / Force** (`npc_volcor`): two separate quests, same NPC. Stealth
  ends at the cave mouth (he vanishes); Force fights to the road (he stays). Confirm each
  exit point rewards correctly.

---

## Ashenvale (`ashenvale.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Vorsha the Lasher** (6641) | H · 20 | Muglash (3342, 1004) |
| [ ] | **Freedom to Ruul** (6482) | H · 19 | Ruul Snowhoof (3347, -695) |
| [ ] | **Torek's Assault** (6544) | H · 20 | Torek (1779, -2241) |
| [ ] | **Supplies to Auberdine** (976) | A · 19 | Feero Ironhand (3179, 189) |

- **Vorsha the Lasher** (`npc_muglash` + `go_naga_brazier`): the big one. Escort Muglash to
  the Zoram Strand naga island; at the island he asks you to **light the Naga Brazier**
  (a GO). Lighting it triggers **two naga waves then Vorsha**; killing each advances an
  event ladder (sit/point/cheer emotes + lines) ending in the reward. If you *don't* light
  the brazier within 5 minutes the escort fails.
- **Freedom to Ruul** (`npc_ruul_snowhoof`): escort the shapechanged tauren out of
  Thistlefur Hold through **two ambushes** (waypoints 14 & 31); he sheds the bear form and
  rewards at the end.
- **Torek's Assault** (`npc_torek`): a **fighting escort** — Torek casts Rend/Thunderclap;
  at the Silverwing Outpost (waypoint 20) three defenders engage. Reward at 21.
- **Supplies to Auberdine** (`npc_feero_ironhand`): escort with **three scripted ambushes**
  (assassins → scouts → the three named elites). The summoned mobs yell their lines. Reward
  at the end.

---

## Desolace (`desolace.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Kodo Roundup** (5561) | Any · 30 | Smeed Scrabblescrew (-1402, 1497) |
| [ ] | **Return to Vahlarriel** (1440) | A · 30 | Dalinda Malem (-331, 1767) |
| [ ] | **Get Me Out of Here!** (6132) | Any · 34 | Melizza Brimbuzzle (-1152, 2707) |

- **Kodo Roundup** (`npc_aged_dying_ancient_kodo`): use the **Kodo Roundup** rod (`.cast
  18153`) on a wild dying kodo — it's tamed, morphs, and follows. Lead it back to Smeed for
  the gossip credit.
- **Return to Vahlarriel** (`npc_dalinda_malem`): she kneels in a Thunder Axe Fortress cage;
  accept and she stands, escorts out, rewards near the gate (waypoint 18).
- **Get Me Out of Here!** (`npc_melizza_brimbuzzle`): accept; her **cage door swings open**,
  she escorts through **two Maraudine ambushes**, the reward fires mid-path, and she chats
  with **Hornizz** at the road before leaving. *(Dialogue is a scripted ladder — watch the
  back-and-forth lines complete.)*

---

## The Barrens (`the_barrens.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Free From the Hold** (898) | H · 13 | Gilthares Firebough (-2101, -3656) |
| [ ] | **The Escape** (863) | H · 13 | Wizzlecrank's Shredder (1109, -3104) |

- **Free From the Hold** (`npc_gilthares`): escort the captive up the Merchant Coast; he
  speaks at several waypoints and occasionally taunts attackers. Reward at the end.
- **The Escape** (`npc_wizzlecranks_shredder`): escort the runaway shredder; **mercenaries
  ambush** it mid-route (one yells), then an **end monologue** plays and the pilot's ghost
  appears as the machine "plays dead". Reward fires during the monologue.

---

## Feralas (`feralas.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Freedom for All Creatures** (2969) | A · 38 | Kindal Moonweaver (-4482, 859) |
| [ ] | **Rescue OOX-22/FE!** (2767) | Any · 40 | Homing Robot OOX-22/FE (-4947, 1734) |
| [ ] | **The Wandering Shay** (2845) | A · 44 | Shay Leafrunner (-2844, 2785) |

- **Freedom for All Creatures** (`npc_kindal_moonweaver` + `npc_captured_sprite_darter` +
  `go_cage_door`): accept from Kindal (she follows you); open the **Grim Totem cage doors**
  (need the **Bamboo Cage Key**) to free **6 sprite darters** — each flees a random path. A
  Grimtotem Raider storms in; Kindal calls it out. The 6th freed darter completes it.
  *(Field-verified.)*
- **Rescue OOX-22/FE!** (`npc_oox22fe`): the robot **plays dead** until you accept; escort
  it through **three fixed ambushes** (yetis → gorillas → gnolls). If the robot dies its
  summoned attackers despawn with it. Reward at the end.
- **The Wandering Shay** (`npc_shay_leafrunner`): accept; Shay follows but **keeps wandering
  off** on a timer (she narrates). Ring **Shay's Bell** (`.cast 11402` on her) to call her
  back. Reaching **Rockbiter** (7765) ends the reunion. *(FollowerAI — test the wander +
  bell-recall loop.)*

---

## Thousand Needles (`thousand_needles.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Free at Last** (4904) | H · 25 | Lakota Windsong (-4743, -2103) |
| [ ] | **Homeward Bound** (4770) | H · 25 | Pao'ka Swiftmountain (-5157, -1220) |
| [ ] | ⚠ **Protect Kanati Greycloud** (4966) | H · 23 | Kanati Greycloud (-4907, -1368) |

- **Free at Last** (`npc_lakota_windsong`): escort hit by **three Grim Bandit pairs**
  (waypoints 9/15/22). Reward at 46.
- **Homeward Bound** (`npc_paoka_swiftmountain`): escort home; **wyverns swoop** at waypoint
  16. Reward at 28.
- ⚠ **Protect Kanati Greycloud** (`npc_kanati`) — **NOT YET WORKING.** The script is written
  but **deferred**: classic-db has **no `script_waypoint` path for entry 10638**, so the
  escort has nowhere to walk. **Action item:** check whether other cores (cmangos-classic
  upstream DB, or a community DB) ship `script_waypoint` rows for path id **10638** — if so,
  we import them and Kanati works immediately. The C++ summons 3 Galak Wranglers (10720) at
  waypoint 1 and rewards at waypoint 2.

---

## Dustwallow Marsh (`dustwallow_marsh.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Challenge Overlord Mok'Morokk** (1173) | H · 38 | Overlord Mok'Morokk (-3133, -2880) |
| [ ] | **Stinky's Escape** (1222 A / 1270 H) | A/H · 30 | "Stinky" Ignatz (-2646, -3436) |
| [ ] | **Questioning Reethe** (1273) | A+H · 30 | Ogron (Theramore, summoned escort) |

- **Challenge … Mok'Morokk** (`npc_morokk`): accept; Morokk escorts a short way, then
  **turns and duels you** (becomes hostile). Fight him down to **30% health** — he yields,
  the quest completes, and he flees passive. *(If you run away and he leashes home the
  escort fails via the player-range check.)*
- **Stinky's Escape** (`npc_stinky_ignatz`): escort the alchemist through the marsh to a
  **bogbean plant**; he narrates at stops, gathers the plant near the end (gather pose +
  line), and finishes. The Alliance and Horde quest ids share one path.
- **Questioning Reethe** (`npc_ogron`): accept; the ogre **Ogron escorts** you to the
  captured **Lieutenant Paval Reethe**, then **pauses for a staged interrogation** — a
  ~15-beat timed dialogue between Ogron, Reethe, and a **summoned Theramore party**
  (Lieutenant Caldwell + Private Hallan + two Skirmishers, who arrive friendly). Hallan
  **fake-shoots Reethe** (spell 7105, no damage), then the party **turns hostile and attacks
  Ogron** — help him kill all four. Surviving completes the quest; Ogron thanks you and walks
  off. *(Watch: the interrogation beats in order, the guests appearing, the turn-hostile
  ambush, and the reward + resume. Cosmetic skip: the guests are summoned at the interrogation
  stand rather than walked in from off-screen.)*

## Stonetalon Mountains (`stonetalon_mountains.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Protect Kaya** (6523) | H · 12 | Kaya Flathoof (130, -343) |

- **Protect Kaya** (`npc_kaya`): escort Kaya clear of the Grimtotem; **one ambush trio**
  (ruffian/brute/sorcerer) hits at waypoint 17, reward at 19.

## Tanaris (`tanaris.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Rescue OOX-17/TN!** (648) | Any · 43 | Homing Robot OOX-17/TN (-8852, -4375) |
| [ ] | **Tooga's Quest** (1560) | Any · 40 | Tooga (-9286, -2413) |

- **Rescue OOX-17/TN!** (`npc_oox17tn`): same as OOX-22/FE — plays dead until accepted,
  **two ambushes** (scorpions at wp23, then rogues + a shadow mage at wp29, one rogue
  replies). Reward at the end; summons despawn if the robot dies.
- **Tooga's Quest** (`npc_tooga`): a **FollowerAI tortoise** — accept and lead him across
  Tanaris to **Torta** (6015). Reaching her rewards the quest and plays a **six-line
  reunion**; Tooga then waddles into the water and despawns. *(He occasionally mutters
  about thirst while following.)*

## Un'Goro Crater (`ungoro_crater.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Chasing A-Me 01** (4245) | Any · 48 | A-Me 01 (-6380, -1970) |
| [ ] | **A Little Help From My Friends** (4491) | Any · 50 | Ringo (-7196, -1387) |

- **Chasing A-Me 01** (`npc_ame01`): the gorilla plays dead until accepted; escort her to
  Marshal's Refuge, narrating at waypoints.
- **A Little Help From My Friends** (`npc_ringo`): a **FollowerAI** explorer who **faints
  from heatstroke** on a timer (sleep + paused). Use the revive item (`.cast 15591` on him)
  to wake him. Lead him to **Spraggle Frock** (9997) for an 8-line reunion (includes a
  scripted faint), then he despawns. *(Test the faint/revive loop + the reunion.)*

## Teldrassil (`teldrassil.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Mist** (938) | A · 7 | Mist (10758, 2209) |

- **Mist** (`npc_mist`): a FollowerAI white tiger — accept and lead her to **Arynia
  Cloudsbreak** (3519); the reunion rewards the quest.

## Winterspring (`winterspring.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Guardians of the Altar** (4901) | A · 52 | Ranshalla (5718, -4795) |

- **Guardians of the Altar** (`npc_ranshalla` + `go_elune_fire`): the big one. Escort
  Ranshalla through the **Owl Thicket**; at each of **5 torch caverns** she channels and you
  **use the lit torch** (the fire GO) to continue. At the **Altar of Elune** she channels;
  **use the altar** to trigger the **revelation cinematic** — two priestess shades, the Voice
  and Guardian of Elune trade ~21 lines, then Ranshalla kneels and the quest completes.
  *(Watch the torch-continue loop and the full cinematic. Cosmetic skips: no shade
  walk-in, no gem/light visual effects.)*

## Moonglade (`moonglade.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **The Nightmare Manifests** (8736) | A+H · 60 | Keeper Remulos (Nighthaven) |

- **The Nightmare Manifests** (`npc_keeper_remulos` + `boss_eranikus`): the raid event, built on
  the new **creature flight subsystem**. Accept the quest from Remulos; he **escorts** to the
  ritual ground, then plays the **summoning intro** (Remulos + Eranikus trade taunts) and
  **conjures Eranikus the Tyrant**, who **flies up to hover** over Nighthaven. Remulos turns
  Cenarion (faction 996) and **summons phantasm waves** (with Nighthaven Defenders) for
  **10 turns** while healing/starfiring; on the last wave **Eranikus lands** and becomes
  attackable. Fight him: he uses **acid/noxious breath + shadowbolt volley**, and at health
  thresholds (85/75/50/35/25%) escalates — **Tyrande Whisperwind** and the **Priestesses of
  Elune** arrive. At **20%** he yields: **stops combat, morphs to redeemed**, the **redemption
  cinematic** plays (Tyrande kneels, Eranikus walks to her, ~4 redeemed lines), then **Remulos
  gives the outro** and the quest completes. *(Watch: the flight up/land, the wave cadence, the
  health-gated Tyrande summons, the redemption walk + outro. Faithful skips: Eranikus's intro
  lines are spoken by Remulos via the engine; priestess healing relies on their templates.)*

## Felwood (`felwood.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC |
|---|---|---|---|
| [ ] | **The Ancient Spirit** (4261) | A · 49 | Arei (summoned in Felwood, not a fixed spawn) |
| [ ] | **Corrupted Sabertooth** (4506) | A+H · ~48 | Winna Hazzard (Bloodvenom Post) |

- **The Ancient Spirit** (`npc_arei`): a **fighting escort** — Arei casts Wither Strike; at
  the Ashenvale border (wp37) an **Irontree ambush** (a Stomper + two Wanderers) attacks.
  Clearing them plays the **purification epilogue** (Arei transforms via spell 14888, lifts
  its curse, rewards, despawns). *(Test the ambush-then-epilogue sequence completes.)*
- **Corrupted Sabertooth** (`npc_kitten` + spell 16510): exercises the new **guardian-summon
  subsystem**. **Use "Winna's Kitten Carrier"** (item 12565, spell 15647) — it summons the
  **Common Kitten** as your guardian (owned, your faction, despawns if you die/log out). It
  **jumps and pauses ~7.5 s**, then **reveals its corrupted form** (morphs to the Corrupted
  Saber while keeping its follow AI) and **trails you**. Lead it to **Winna Hazzard**; standing
  next to her, **right-click the saber** → the **"release"** gossip → the quest completes and
  the saber despawns. *(Watch: the guardian summon + ownership, the 7.5 s reveal/morph, the
  follow, and the release gossip only appearing next to Winna. Also worth a check: dying or
  logging out mid-escort should unsummon it.)*

## Durotar (`durotar.cpp`) — map 1

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Lazy Peons** (5441) | H · 3 | Foreman Thazz'ril (-612, -4322) |

- **Lazy Peons** (`npc_lazy_peon`): use **Foreman's Blackjack** (`.cast 19938`) on a
  sleeping Valley of Trials peon — he wakes, walks to a tree, and chops.

---

## Eastern Kingdoms (`eastern_kingdoms/*.cpp`) — map 0

| ✓ | Quest (id) | Race/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Escorting Erland** (435) | H · 10 | Deathstalker Erland (Silverpine 1410, 1090) |
| [ ] | **Hints of a New Plague?** (660) | A · 30 | Kinelory (Arathi -1427, -3035) |
| [ ] | **Sunken Treasure** (665) | Any · 35 | Professor Phizzlethorpe (Arathi -2066, -2086) |
| [ ] | **Rescue OOX-09/HL!** (836) | Any · 43 | Homing Robot OOX-09/HL (Hinterlands 500, -3475) |
| [ ] | **Galen's Escape** (1393) | Any · 30 | Galen Goodward (Swamp of Sorrows -9899, -3725) |
| [ ] | **Rin'ji is Trapped!** (2742) | H · 42 | Rin'ji (Hinterlands 263, -2758) |
| [ ] | **Protecting the Shipment** (309) | Any · 14 | Miran (Loch Modan, the courier) |

- **Escorting Erland** (`npc_deathstalker_erland`): escort to the Sepulcher; Rane & Quinn
  trade lines at the gate.
- **Hints of a New Plague?** (`npc_kinelory`): escort the gnome out of the Witherbark warren
  (Apothecary Jorell hunts her); she hands her pack to Quae at the end.
- **Sunken Treasure** (`npc_professor_phizzlethorpe`): escort to the dig; two Vengeful Surge
  naga attack mid-event.
- **Rescue OOX-09/HL!** (`npc_00x09hl`): the third Homing Robot — plays dead, owlbeast +
  Vilebranch ambushes, reward at the end.
- **Galen's Escape** (`npc_galen_goodward`): his cage opens; escort him out and he vanishes
  after the reward.
- **Rin'ji is Trapped!** (`npc_rinji`): free him from the cage, escort out through two
  Vilebranch ambushes; a two-line send-off after the reward.
- **The Missing Diplomat (pt 11)** (1249, Wetlands `npc_tapoke_slim_jahn`): the quest chain
  starts at Mikhail (Stormwind -3823, -828); the scripted leg is Slim leading you out, then
  **turning hostile** at the ambush (he calls a thug). Beat him to **~20% health** — he
  surrenders, confesses (dialogue), and you get credit. If he reaches his escape point first
  the quest fails.
- **Protecting the Shipment** (309, Loch Modan `npc_miran`): escort the dwarf courier through
  the pass; he narrates, then **two Dark Iron Raiders ambush him** (they attack Miran and
  taunt). Kill both — Miran thanks you and the walk resumes; at the end he hands off the
  shipment (reward) and heads off. *(Watch the ambush-then-resume and the reward.)*
- **Marshal Haggard's Chest** (Elwynn Forest, GO 1562 `go_marshal_haggards_chest`): **loot the
  chest** — a **Forlorn Spirit** (2044) rises and attacks you (unless one is already up). Not a
  quest, just an ambush chest. *(Adaptation: the spirit appears when the chest is opened rather
  than when looting finishes.)*
- **Runes of the Defiler** (Blasted Lands, GO 153203 in the Tainted Scar): carry the **Ward of
  the Defiler** (item 10757) and **walk near a rune** — it lashes you with **Fel Curse** (12938
  → 12941). Re-fires every ~5 s while you stand in it. *(Proximity rune bound by GO entry + item.)*
- **The Haunted Mills** (590, Tirisfal `npc_calvin_montague`, Brill): accept — Calvin becomes
  attackable and fights. Beat him to **15%** — he concedes, says his line, **drinks himself
  stupid**, and the quest completes (he can't be killed).
- **Ulag the Cleaver** (1819, Tirisfal mausoleum GOs 104593/176594): with the quest underway,
  **use the mausoleum door/trigger** in Agamand Mills — the door **summons Ulag** (6390) and the
  trigger **opens the way**. *(GO scripts bound by entry.)*
- **The Tome of Valor** (1651, Westfall `npc_daphne_stilwell`): escort Daphne home; at her
  farm she **shoulders a rifle** and, standing her ground, **guns down three waves** of Defias
  Raiders (3, then 4, then 5). Help her survive all three — she cheers, stows the gun, and leads
  on to finish the quest. *(Watch: the rifle equip, the escalating waves, and the resume.)*
- **A Precarious Predicament** (4121, Burning Steppes `npc_grark_lorkrub`): fight Grark, **cast
  Capture Grark** (14250) to shackle him (he can't be killed after), beat him to **25%** — he
  submits and becomes a questgiver. Accept and **escort** him to Flame Crest through **three
  ambushes** (Blackrock + Flamescale + Searscale drakes); at the end the Blackrock executioners
  (Nuzark + Lexlort) **put him to death** in a dialogue cinematic, completing the quest as the
  axe falls. *(Watch: the capture/submit, the three ambushes, and the execution finale.)*
- **Saving Yenniku** (592, Stranglethorn `mob_yenniku`, Horde): in the Bloodscalp camp, **cast
  Yenniku's Release** (3607) on the controlled troll — he stops fighting, turns passive-horde,
  and stands stunned ~60 s before the control resumes. *(Watch the freed window + revert.)*
- **Colonel Kurzen** (Stranglethorn `mob_colonel_kurzen`, entry 813, no quest): a jungle
  commander who **vanishes into a smoke bomb** every 6–12 s and **garrottes from stealth**.
  Kill him for the Kurzen chain. *(Bound by entry — classic-db has no ScriptName on 813.)*
- **Beat Bartleby** (1640, Stormwind `npc_bartleby`, in the Pig & Whistle): accept the quest —
  Bartleby throws hands. Beat him to **15%** and he yields with quest credit (he can't be
  killed). *(SI:7 / Missing Diplomat chain flavour.)*
- **Stave of the Ancients** (7636, Burning Steppes `npc_klinfran`, **hunter only**): find
  **Franklin the Friendly** (14529) and gossip "Show me your real face, demon." — he points,
  transforms into **Klinfran the Crazed** (14534), and you must **solo him as a hunter**. He
  casts **Demonic Frenzy**; **Scorpid Sting (rank 4)** strips it (and stings him back). If a
  **non-hunter** pulls him or **more than one** attacker joins, **The Cleaner** (14503) spawns
  and Klinfran vanishes (15-min respawn; 2 h after a real kill). *(Watch: the transform, the
  frenzy/scorpid interplay, and the solo/hunter enforcement.)*
- **The Missing Diplomat pt 8** (1447, Stormwind `npc_dashel_stonefist`, Old Town): accept —
  Dashel turns neutral and **two Old Town Thugs run in** and attack you alongside him. Beat
  **Dashel to 20%** — he yields, the surviving thugs trade a line and **withdraw**, and the quest
  completes. *(Watch the thugs run in to attack, the yield, and the thug send-off.)*
- **Stormwind Rendezvous → The Great Masquerade** (6402 → 6403, Stormwind `npc_squire_rowe`
  + `npc_reginald_windsor`): the single largest scripted event in classic — **needs a level-60
  group**. Gossip **Squire Rowe** ("Let Marshal Windsor know that I am ready.") — Rowe marches
  to the gates, kneels, fires a **blue firework**, and summons **Marshal Windsor**, who rides
  in, dismounts, and greets you; turn in 6402 and **accept 6403 from Windsor**. Windsor then
  plays the gates choreography (summons **6 Royal Guards**, General Jonathan salutes and the
  guards kneel), marches across the city, and at the throne offers a gossip
  ("…end this masquerade!"). Pick it: he reads the writ, **Lady Prestor transforms into
  Onyxia**, turns the Keep's Royal Guards into her **Elite Guards** (which **Bolvar** must cut
  down), kills Windsor in a scripted **fake death**, and lifts off; Bolvar kneels, Windsor's
  last words play, and the quest rewards. *(Watch: Rowe's signal + Windsor's ride-in; the guard
  salute/kneel choreography; the throne gossip; the Onyxia reveal + guard transform; that Bolvar
  actually kills the Elite Guards so the finale resumes; the fake death + reward. Cosmetic gaps:
  mounts/dismount-horse and the inspiration-aura guard chatter are not modelled, and the Keep
  actors are not walked to their exact home points on reset.)*
- **Scarlet Subterfuge → In Dreams** (5862 → 5944, Western Plaguelands `npc_taelan_fordring` at
  Mardenholde Keep, Hearthglen): the great Taelan death event. **Turn in Scarlet Subterfuge** —
  Taelan kneels, the duped **Scarlet Cavaliers** round on him and yell, he stands, knocks them
  down, cuts them down, then offers **In Dreams**. Accept it and **escort** him out of the keep
  (he speaks the mount line); at the watchtower **Grand Inquisitor Isillien** ambushes with
  Crimson Elites, taunts, and **executes Taelan** (a scripted fake death) before turning on the
  party. After ~2 min (or once Isillien is beaten low) **Tirion Fordring** rides in, kneels by
  his son, then **slays Isillien** and mourns — completing the quest. *(Watch: the cavalier
  reveal/fight; the escort + Isillien ambush; the 50%-health execution; Tirion's arrival, the
  Isillien duel, and the epilogue + reward. Cosmetic gaps: the mount, and actors posed in place
  rather than walked to exact home points. Timing-sensitive: Tirion's arrival vs the dialogue
  pacing — the arrival re-syncs the ladder.)*
- **The Cauldrons** (5216/5219/5222/5225 + 5229/5231/5233/5235, Western Plaguelands
  `npc_the_scourge_cauldron`): approach a blighted-farm cauldron while carrying that farm's
  cauldron quest — it **boils over a Cauldron Lord** (Bilemaw/Malvinious/Soulwrath/Razarch by
  farm) and burns out (10-min respawn). *(Watch: the right lord per farm; one summon per
  approach.)*
- **Balance of Light and Shadow** (7622, Eastern Plaguelands `npc_eris_havenfire` at Terrordale,
  **priest only**): a timed wave-defense. Accept the quest — Eris perches **8 Scourge Archers**,
  then sends waves of **fleeing peasants** (injured/plagued) who run from the spawn toward the
  light while archers shoot them and **footsoldiers** harry you. **Heal the peasants** so they
  reach the light: **save 50** to win (Eris blesses you each wave); let **15 die** and it fails.
  *(Watch: the archer perches + the peasant runs; that archers actually pick off peasants in
  range so deaths accrue; the per-wave heal + chained waves; the win/fail thresholds. Deviations:
  abandoned summons get a 10-min despawn cap (upstream despawns on death); the saved peasants are
  left to finish ascending on a win.)*
- **Lord Kazzak** (Blasted Lands `boss_kazzak`, entry 12397, **40-man open-world raid boss**): the
  Tainted Scar demon. Intro on spawn; on pull he casts Capture Soul and yells; rotates **Shadow
  Volley / Cleave / Thunder Clap / Void Bolt / Mark of Kazzak / Twisted Reflection**, and at **3
  minutes** enters **Supreme Mode** (Berserk — Shadow Volley spams). Random taunts on kills, a
  death cry. **Mark of Kazzak** drains a target's mana and **detonates** (21058) when it hits zero;
  **Twisted Reflection** reflects the struck target's incoming damage as a heal (21064). *(Needs a
  raid to test — the aura sub-mechanics were ported literally from the C++ and are solo-unverifiable.
  The intro may repeat if he ever evades.)*

---

## World scripts (`world/npcs_special.cpp`) — both continents

| ✓ | Quest (id) | Race/Class/Lvl | NPC (giver location) |
|---|---|---|---|
| [ ] | **Garments of the Moon** (5621) | Night Elf · Priest · 5 | Laurna Morninglight (map1 9905, 985) |
| [ ] | **Garments of the Light** (5624) | Human · Priest · 5 | Priestess Josetta (map0 -9461, 33) |
| [ ] | **Garments of the Light** (5625) | Dwarf · Priest · 5 | Maxan Anvol (map0 -5591, -530) |
| [ ] | **Garments of Spirituality** (5648) | Troll · Priest · 5 | Tai'jin (map1 295, -4831) |
| [ ] | **Garments of Darkness** (5650) | Undead · Priest · 5 | Dark Cleric Beryl (map0 2265, 251) |
| [ ] | **Triage** (6622) | H · 35 | Doctor Gregory Victor (map0 -1019, -3509) |
| [ ] | **Triage** (6624) | A · 35 | Doctor Gustaf VanHowzen (map1 -3747, -4532) |

- **Garments of …** (`npc_garments_of_quests`): priest-only. The wounded NPC kneels at 70%
  health; cast **Lesser Heal (Rank 2)** then **Power Word: Fortitude (Rank 1)** on them — they
  thank you, credit the quest, and run off. *(Quest 5648 field-verified; note PW:Fortitude R1
  is trainer-bought, not a starting spell — `.learn 1243`. Each garments quest has a
  prerequisite "In Favor of …" turn-in first.)*
- **Triage** (`npc_doctor` + `npc_injured_patient`): accept from the doctor; bandage the
  injured soldiers/patients (they bleed out) — **15 saved** completes, **6 dead** fails.
  *(Field-verified.)*

---

# Part 2 — Non-quest scripted mechanics

Engine behaviours and flavour scripts that aren't tied to a single quest. Many are
exercised incidentally while doing the Part 1 quests, but verify them deliberately.

## Groups / parties (phase-2 subsystem)

Needs **two clients** — the installs `~/Games/Karatefylla-Vanilla` (account **admin**) and
`-Vanilla2` (account **admin2**), both password **admin123**, on the same realm.

- [x] **Form a party** — log both characters in (same faction). On one, `/invite <other>` (or
  right-click portrait → Invite). The other gets the invite popup → **Accept**. Both party frames
  populate (`SMSG_GROUP_LIST`): names, the leader crown, online dots. *(Two-client harness-verified
  2026-06-18: Dian `InviteByName` → Vanguin `PARTY_INVITE` popup → `AcceptGroup` → both show each
  other.)*
- [x] **Decline** — invite, then **Decline** on the target: the inviter sees "X declines your
  group invitation."
- [x] **Leave / disband** — `/leave` (or right-click your own portrait → Leave Party). In a
  two-player party this dissolves it (`SMSG_GROUP_DESTROYED`); both frames clear. *(Two-client
  harness-verified 2026-06-18. Party leave already worked; **raid** leave left both clients' raid
  rosters stuck — fixed in `OMaNGOS@3b492ed` by sending a cleared `SMSG_GROUP_LIST` on disband, as
  the raid frame needs more than `SMSG_GROUP_DESTROYED`. Both now clear to `UnitInRaid=nil`.)*
- [ ] **Cross-map** — invite while the two characters are on different continents (the registry is
  world-scoped, so it should still reach them).
- [x] **Promote to leader** — right-click a member → Promote (leader only): the crown moves, both
  frames update (`SMSG_GROUP_SET_LEADER` + fresh roster).
- [x] **Kick** — right-click a member → Remove (leader only): the kicked player's frame clears, the
  rest update (or disband when it drops to one).
- [ ] **Party / raid chat** — `/p hello` (and `/raid` in a raid): the line reaches every member.
- [x] **Out-of-range party frame** — walk a groupmate out of sight / to another zone: their health
  bar and level still show and refresh in your party frame (`SMSG_PARTY_MEMBER_STATS`, on the regen
  cadence). *(Slice 1 — invite/accept/decline/leave — is **field-verified**.)* *(Harness-verified
  2026-06-18: Zuliz (Orgrimmar) + Camp (Thunder Bluff), `UnitIsVisible("party1")`=nil; damaging the
  out-of-range Camp to 157 HP updated Zuliz's party frame to 157 — only possible via
  `SMSG_PARTY_MEMBER_STATS`. The earlier "unhandled `CMSG_REQUEST_PARTY_MEMBER_STATS`" was a stale
  old-server-build artifact; the committed handler works.)*
- [x] **Shared XP** — group up and kill mobs near each other: XP splits across the party (more
  members → a bit more total, level-weighted). Solo kills are unchanged. *(Harness-verified
  2026-06-18: two grouped mages (Zuliz L11, Camp L12) co-located in the Barrens; one Greater
  Plainstrider kill credited both — Zuliz 245→345 (+100), Camp 445→555 (+110, level-weighted).)*
- [x] **Shared quest credit** — a party member's kill credits a shared kill-objective for everyone
  near the corpse who has the quest (within ~74y, not a released ghost). *(Harness-verified
  2026-06-18: both mages on quest 257 "A Hunter's Boast"; Zuliz's single Mountain Buzzard kill moved
  **both** logs 0/6 → 1/6.)*
- [x] **Convert to raid** — leader → right-click own portrait → Convert to Raid: the frame becomes
  a raid frame (`SMSG_GROUP_LIST` group type 1).
- [x] **Loot method** — leader → set Group Loot / Master Looter / threshold from the party UI: the
  setting sticks (`SMSG_GROUP_LIST` loot block).
- [ ] **Persistence** — form a party, restart the server, log both back in: the party is intact
  (the frame repopulates, both show online).
- [x] **Raid** — convert to raid, then drag a member between subgroups (change-subgroup), set a
  **raid target marker** (skull/cross) on a mob, run a **ready check** — all reach the group.
  *(Harness-verified 2026-06-18: leader `ConvertToRaid` → both `UnitInRaid`=1, num=2;
  `SetRaidSubgroup` moved Zuliz to sg2 and both rosters agreed; `SetRaidTarget(skull)` on Zuliz read
  back 8 on **both** clients; `DoReadyCheck` fired clean. Ready-check receipt popup isn't
  harness-observable.)*
- [x] **/who** — `/who` (optionally with a name/level filter) lists same-faction online players.
- [ ] **Loot roll** — in a party set to **Group** or **Need Before Greed** loot, kill a mob that
  drops an uncommon+ (threshold) item and open the corpse: every nearby member gets the Need/Greed/
  Pass roll window (`SMSG_LOOT_START_ROLL`). Each choice shows on everyone's screen (`SMSG_LOOT_ROLL`);
  once all have chosen (or the 60s timer lapses), the winner is announced (`SMSG_LOOT_ROLL_WON`,
  need beats greed, highest roll wins) and receives the item. If everyone passes
  (`SMSG_LOOT_ALL_PASSED`) the item stays free-for-all. Below-threshold items skip the roll.
- [ ] **Round-robin loot** — set the party to **Round Robin**, kill several mobs: each corpse's
  items are takeable by only one member at a time (the turn rotates per corpse); other members open
  the corpse and see no items until the current looter releases it, after which anyone may grab the
  leftovers. Below-threshold items behave this way under Group/NBG too.
- [ ] **Master loot** — set the party to **Master Looter** and pick a master. Kill a mob dropping an
  uncommon+ item: only the master sees it as assignable (`SMSG_LOOT_MASTER_LIST` candidate list);
  the master assigns it to a member (`CMSG_LOOT_MASTER_GIVE`) and it lands in their bags. Below-
  threshold items still go round-robin. (A master not near the corpse downgrades that kill to Group.)
- [ ] **Free-for-all loot** — set the party to **Free For All**: every member can loot every item of
  every corpse independently.
- [ ] **Gold is split** — under any group loot method, loot a corpse with coin: the gold divides
  evenly among the nearby party members (each sees their share, `SMSG_LOOT_MONEY_NOTIFY`), not all to
  the looter.
- [ ] **Party-wide spells reach the party and nobody else** (2026-08-06 —
  `world/party_area_targets.rs`, `TARGET_ENUM_UNITS_PARTY_*`). With a third character standing
  right beside you but NOT in the party, cast **Prayer of Healing** (30 yd) or **Battle Shout**
  (20 yd): every party member in range gains it, the caster gains it, and the outsider does not.
  Walk one member past the radius and recast — they drop out. Solo (no party) the spell should
  land on you alone. **Totem half**: drop a **Windfury** or **Flametongue Totem** (20 yd) and walk
  the party around it — the aura follows the TOTEM's position, not the shaman's, so a shaman who
  runs off keeps buffing the group standing by the totem and loses the buff himself. **Raid half**:
  convert to a raid, put a member in another subgroup — Prayer of Healing must skip them.

## Mail (phase-2 subsystem)

Use a **mailbox** (any inn/city). Best with **two clients** (`admin` / `admin2`), but one account's
own characters work too. **Note:** mail is delayed a faithful **1 hour** before delivery
(`mail::DELIVERY_DELAY_SECS`) — to see a mail arrive immediately during testing, temporarily set that
const to `0` and rebuild.

- [x] **Send a letter** — open a mailbox → Send Mail, address a real character, subject + body, send.
  Costs 30c. A bad name is refused (`MAIL_ERR_RECIPIENT_NOT_FOUND`); self-addressing, the opposite
  faction, and too little money are refused too.
- [ ] **Receive** — the recipient (if online) sees the mail icon light up (`SMSG_RECEIVED_MAIL`) after
  the delivery delay; opening a mailbox shows the letter (`SMSG_MAIL_LIST_RESULT`). Reading it shows
  the body (`CMSG_ITEM_TEXT_QUERY`).
- [ ] **Attach money** — send with copper attached; the recipient takes it (`Take Money`) and their
  purse grows.
- [x] **Attach an item** — send a (non-soulbound, non-quest) item; the recipient takes it (`Take
  Item`) into their bags. A full bag is refused. The item keeps its enchant/random-property/durability.
- [ ] **Cash on delivery (COD)** — send an item with a COD amount; taking the item charges the
  recipient that amount and mails it back to the sender as a money letter. Too little money is refused.
- [ ] **Return to sender** — a delivered mail with attachments can be returned; it leaves your box and
  the sender receives it back (item + money), marked returned.
- [ ] **Delete** — an ordinary read mail can be deleted; a COD mail cannot (must be returned).
- [ ] **Login mail check** — `MSG_QUERY_NEXT_MAIL_TIME` reports whether unread delivered mail waits.

## Guild charters / petitions (phase-2 subsystem)

The retail guild-creation flow. Needs a **petitioner** NPC (a Guild Master in a city) and, to fully
test, several **same-faction** characters to sign (9 signatures to found a guild). Best with two
accounts (`admin` / `admin2`); the signature account-uniqueness rule means one account can only
contribute one signature.

- [ ] **Buy a charter** — talk to a Guild Master → "Purchase Guild Charter", enter a name, buy. Costs
  10 silver; a Guild Charter item appears in your bags. (Refused if you're already in a guild.)
- [ ] **Get it signed** — right-click the charter → present it to another player (or target + the
  petition UI). They see the signature window and can sign; the owner sees the updated signature count.
- [ ] **Duplicate-sign guard** — a second character on an account that already signed is refused
  ("already signed"); signing your own charter or while already in a guild is refused.
- [ ] **Decline** — a player can decline; the owner is notified.
- [ ] **Rename** — rename the charter before turning it in (the new name shows on the charter).
- [ ] **Turn in** — with 9 signatures, return the charter to a Guild Master → the guild is founded,
  you become guild master, the signers join, and the charter is consumed. Fewer than 9 signatures is
  refused ("needs more signatures"); a name already taken is refused.

## Auction house (phase-2 subsystem)

Use an **auctioneer** NPC (any faction city AH). Best with **two clients** (`admin` / `admin2`) of the
**same faction** (the pool is per-faction; the neutral goblin house is not wired yet). Note: auctions
resolve on a **60 s** sweep, and the shortest duration is **2 hours** — to test expiry/sale payouts
quickly, list a short auction and wait, or buy it out.

- [ ] **Open the window** — talk to an auctioneer → the auction UI opens (`MSG_AUCTION_HELLO`).
- [ ] **List an item** — drag a (non-soulbound, non-quest) item to the Create Auction tab, set a
  starting bid / buyout / duration, Create. A deposit is charged (15% of sell price × duration); too
  little money is refused. The item leaves your bags.
- [ ] **Browse / search** — the Browse tab lists auctions; search by name and level range filters them.
- [ ] **Your auctions** — the Auctions tab shows your own listings (`SMSG_AUCTION_OWNER_LIST_RESULT`).
- [ ] **Bid** — on another character, bid on an auction; the bid must beat the current bid by ≥5%.
  Your money is taken; if someone outbids you, you get it back by mail.
- [ ] **Buyout** — buy out an auction: you get the item by mail, the seller gets the proceeds (bid +
  deposit − 5% cut) by mail, and the listing disappears.
- [ ] **Cancel** — cancel your own auction: the item is mailed back. If it had a bid, you pay the cut
  and the bidder is refunded by mail.
- [ ] **Expiry** — let an auction expire: unsold → the item is mailed back to you; sold (had a bid) →
  resolves like a buyout (winner gets the item, you get the proceeds).
- [ ] **Bidder tab** — the Bids tab shows auctions you've bid on (`SMSG_AUCTION_BIDDER_LIST_RESULT`).

## Trade (phase-2 social subsystem)

Needs **two clients** (the `admin` / `admin2` installs above), both characters standing within
~11 yds on the same map.

- [x] **Open a trade** — right-click the other player → Trade (or target + `/trade`). Both trade
  windows open (`SMSG_TRADE_STATUS` BeginTrade → the target's prompt → BeginTrade → both
  OpenWindow once accepted).
- [x] **Place items** — drag a bag item into a trade slot: it appears in the **other** player's
  trade window with the right icon and stack count (`SMSG_TRADE_STATUS_EXTENDED`). Clearing a slot
  removes it on their side.
- [x] **Place gold** — set a gold amount: it shows in the partner's window. Setting more gold than
  you carry is rejected (the window stays, no change). *(Harness-verified 2026-06-18: Dian
  `SetTradeMoney(5000)` → Vanguin `GetTargetTradeMoney`=5000.)*
- [x] **Accept handshake** — when one side clicks Accept, the other sees the highlight; changing any
  item/gold after that drops both checkmarks (BackToTrade). *(Harness-verified 2026-06-18: both
  `AcceptTrade` completed the 50s transfer — Dian 5002408→4997408, Vanguin 6000124→6005124, windows
  closed.)*
- [x] **Complete** — both Accept: the items and gold change hands atomically (each side's bags and
  coin update), both windows close (TradeComplete). Re-log both to confirm the items/gold persisted
  to the new owners.
- [x] **Cancel** — close the window (or walk out of range / log out mid-trade): both windows close
  with "Trade cancelled" and nothing changes hands. *(Harness-verified 2026-06-18: Dian `CloseTrade`
  with 30s staged → Vanguin's window closed, both balances unchanged.)*
- [x] **Stack merge** — trade a stackable (e.g. 5 Linen Cloth) to someone who already holds a partial
  stack: it merges onto the existing stack (overflow lands in a free slot).
- [ ] **Full bags** — fill the recipient's backpack *and* equipped bags, then try to complete: the
  trade is refused with the inventory-full close (no items lost).
- [ ] **Enchant through trade** — an enchanter trades a target who puts an item in the **non-traded**
  (right) slot; the enchanter casts a permanent weapon/armor enchant on it. The enchant shows pending
  in the window and is applied to the item when the trade completes (the item stays with its owner).
  Changing that slot cancels the pending enchant.

## Equipped bags (engine)

- [x] **Bag contents show** — log in with items inside equipped bags: the bag slots are populated
  (not empty) in the bag UI. *(Harness-verified 2026-06-18: fixed two server bugs first —
  `OMaNGOS@a0ad351` the bag's `OBJECT_FIELD_TYPE` lost its CONTAINER bit on a slot-fields re-send
  so the client read 0 slots; `OMaNGOS@69f2f74` right-click-equip of a bag was unhandled. With
  those, `GetContainerNumSlots`=18, an item moved into the bag shows there, and it persists inside the
  bag in `character_inventory` (`bag=19`) across logout.)*
- [x] **Move into/out of/within a bag** — drag an item from the backpack into an equipped bag, back
  out, and between two bags: it lands where dropped, swaps with an occupant, and survives a relog.
  *(Harness-verified 2026-06-18: linen moved backpack→bag, within the bag (slot1→slot5), bag→backpack;
  persisted inside the bag in `character_inventory` across logout.)*
- [x] **Stacking into a bag** — drag a partial stack onto a matching stack inside a bag: they merge.
  *(Harness-verified 2026-06-18: 5 + 3 linen merged to a stack of 8 in the bag.)*
- [x] **Loot overflow to bags** — fill the backpack, then loot/buy an item: it lands in a free bag
  slot instead of failing. *(Bags can't be nested in bags.)* *(Harness-verified 2026-06-18: with the
  backpack at 0 free slots, `.additem` of a new item auto-allocated into the equipped bag.)*
- [ ] **Right-click into a bag** — right-click "open bag → store" (or shift-click) an item into a
  specific equipped bag: it lands in that bag's first free slot.
- [ ] **Bank withdraw with full backpack** — with the backpack full but an equipped bag with room,
  withdraw an item from the bank: it lands in the bag (and same-entry stacks merge anywhere).
- [ ] **Bank bags** — buy a bank bag slot, place a bag in it: its contents show. Right-click-deposit
  with the core bank full lands items in the bank bag; drag items into/out of a bank bag works
  (persists across relog).

## Item random properties (engine)

- [ ] **"of the …" drops** — loot/buy a world-drop green with a random property (e.g. an "of the
  Bear" item): it shows the suffix and its bonus stats, and those stats fold into your sheet while
  it's worn. The rolled property is fixed once and survives a relog (and a trade to another player).

## Gear stats & enchants (engine)

- [x] **Gear gives stats** — equip an item with `+Agility`/`+Stamina`/etc. or resistances: the
  character sheet's primary stats, armor, attack power, and resistances change accordingly, and
  revert on unequip. (Persists across relog.) *(Harness-verified 2026-06-18: BiS-gearing Vanguin
  (Bonescythe/AQ rogue set) raised `UnitStat` agility 128→370 across relog; the gear was applied
  via an offline DB copy of Dian's equipped item_instances + a server restart.)*
- [ ] **Stamina/intellect move the bars** — equip `+Stamina` gear (or a `+Stamina` enchant): the
  **max health** bar grows (first 20 stamina 1:1, then ×10); `+Intellect` grows **max mana** (×15)
  for mana classes. Removing the gear shrinks them back.
- [ ] **Agility moves crit & dodge** — equip `+Agility` gear: your melee crit chance and dodge
  chance rise per the per-class level-interpolated curve (e.g. a level-60 warrior crits +1% per
  20 agility, a rogue per 29; dodge uses the dodge coefficients plus the static class base). Both
  revert on unequip. Behaviourally observable as more crits landed / more attacks dodged.
- [ ] **Permanent enchant** — apply an enchant (e.g. via an enchanting recipe targeting your own
  item, or received through trade): the item tooltip shows the enchant and its stat/damage/
  resistance bonuses fold into your sheet while it's worn; they survive a relog.

## Duels (phase-2 social subsystem)

Needs **two clients** (the `admin` / `admin2` installs), standing near each other in a duel-allowed
area (open world, e.g. Elwynn/Durotar).

> **Harness note (2026-06-18):** the client's own `StartDuel`/`CastSpellByName` glue does NOT drive
> a cast from the off-thread injection (the cast pipeline needs a hardware-event context the
> PeekMessage detour doesn't supply). But the duel subsystem is fully drivable another way —
> `.cast 7266` (the GM server-side cast of the Duel spell, exactly what `StartDuel` would trigger),
> plus `AcceptDuel`/`CancelDuel` (plain packets that DO work) and `.damage` to fight. Verified live
> against `probe dump` of `PLAYER_DUEL_ARBITER` (slot 188) and `PLAYER_DUEL_TEAM` (slot 196).

- [x] **Challenge** — target the other player, right-click your portrait → Duel (or the Challenge a
  Duel ability). A duel flag plants between you and the other player gets the accept prompt
  (`SMSG_DUEL_REQUESTED`). *(Harness-verified: Dian `.cast 7266` on Vanguin → both clients' arbiter
  (slot 188) = the duel-flag GO guid 0xF0000020.)*
- [x] **Countdown** — the challenged player accepts: both see the 3-2-1 countdown
  (`SMSG_DUEL_COUNTDOWN`), then the duel is live (the duel-team colouring shows). *(Harness-verified:
  Vanguin `AcceptDuel` → after the 3s countdown, `PLAYER_DUEL_TEAM` = 1 on Dian, 2 on Vanguin.)*
- [x] **Decline** — accept prompt → decline (Esc): the duel ends with no winner (the flag vanishes).
  *(Harness-verified: re-request, Vanguin `CancelDuel` → arbiter back to 0 on both, no team set.)*
- [x] **Fight to the finish** — fight: the loser drops to ~1 HP (not death) and the duel ends with
  the winner announced to everyone nearby (`SMSG_DUEL_COMPLETE` + `SMSG_DUEL_WINNER`). Neither dies;
  both keep their post-duel health and regen back up. *(Harness-verified: Dian `.damage` brought
  Vanguin 4333→1 HP; at 1 HP the duel ended (team cleared), Vanguin stayed alive (not ghost) and
  regenerated to 633.)*
- [ ] **Forfeit** — `/forfeit` mid-duel: you lose, opponent wins.
- [ ] **Out of bounds** — run >50 yds from the flag during the duel: "duel out of bounds" warning;
  return within 40 yds to clear it; stay out 10 s and you forfeit (flee).
- [ ] **Interrupt** — log out (or get killed by a creature) mid-duel: the duel ends cleanly for the
  other player.
- [ ] **No dueling in cities** — try to duel inside a capital city / no-duel area: nothing happens
  (the `AREA_FLAG_DUEL` gate). Challenging someone who has you on ignore also silently does nothing.

## Guilds (phase-2 social subsystem)

Needs **two clients** (the `admin` / `admin2` installs), same faction.

- [x] **Create** — `/gcreate <name>` (or via a guild master NPC): you become guild master; the
  guild tab opens (`PLAYER_GUILDID` set, `SMSG_GUILD_QUERY_RESPONSE` + roster).
- [x] **Invite / accept** — `/ginvite <other>`: the other gets the popup → Accept; both rosters
  show two members (`SMSG_GUILD_EVENT` Joined, `SMSG_GUILD_ROSTER`). Decline closes it.
- [x] **Roster / info** — open the guild tab: names, ranks, online dots, zones, public notes; the
  Guild Information panel shows the founding date and member count.
- [ ] **Guild chat** — `/g hello`: reaches every online member. `/o hello` (officer chat) reaches
  only officer-rank+ members. *(Server `fan_guild_chat` verified by inspection: speak/listen-right
  gates + ignore-list + `SMSG_MESSAGECHAT` Guild/Officer over the field-tested chat path; the
  client chat scrollback is Lua-side and not readable from the injected harness, so no live tick.)*
- [ ] **Promote / demote** — right-click a member → Promote/Demote (needs the right + a lower rank):
  the rank changes for everyone (`SMSG_GUILD_EVENT` Promotion/Demotion). *(Server path proven live
  via `.guild rank Vanguin <n>` → DB rank changed + roster rebroadcast; `GuildPromote`/`GuildDemote`
  are secure-UI globals not exposed to injected Lua, so the button itself wasn't driven.)*
- [ ] **Notes** — set a member's public note (and officer note if you have the right): the roster
  updates. *(`CMSG_GUILD_SET_PUBLIC_NOTE`/`_OFFICER_NOTE` handlers present; the
  `GuildSetPublicNote`/`GuildSetOfficerNote` globals aren't exposed to injected Lua.)*
- [x] **MOTD** — set the message of the day: it shows on every member's login/guild tab. *(Verified
  live: Dian `GuildSetMOTD` → Vanguin `GetGuildRosterMOTD` reads it back.)*
- [ ] **Tabard / emblem** — leader visits a tabard designer (`MSG_SAVE_GUILD_EMBLEM`): picking a
  design charges 10g and saves the emblem (the query response reflects it). Non-leaders and the
  too-poor are refused; a non-tabard-vendor target errors.
- [ ] **Ranks** — leader: add a rank, rename it / change its rights, delete the lowest rank
  (bounded to 5–10 ranks).
- [ ] **Leader handoff** — leader → Guild Master → transfer: the crown moves; the old leader becomes
  an officer.
- [x] **Remove / leave / disband** — kick a member; `/gquit` to leave (leader can't leave a
  populated guild — must disband); the leader's `/gdisband` clears everyone's guild. *(Verified
  live: Vanguin `GuildLeave` → roster 2→1 (DB + Dian `GetNumGuildMembers`), Dian `GuildDisband` →
  both `IsInGuild`=nil and the guild + member rows are gone from the DB.)*
- [ ] **Persistence** — create a guild, restart the server, log back in: the guild, roster, ranks,
  MOTD, and emblem survive. *(Notes: officer-note visibility is gated by the view-officer-note
  right; the Guild Info account count is distinct accounts; invites only reach **online**
  characters, matching upstream's `FindPlayerByName`.)*

## Engine fixes (combat / death / resurrection)

- [ ] **Spirit-healer resurrect via gossip** — die, click a graveyard spirit healer, pick
  "Return me to life" (50% health, 25% durability loss).
- [x] **Resurrection sickness** shows its real duration (10 min at 60; scales 1 min/level
  from 11–19) — it used to vanish instantly. *(Harness-verified 2026-06-18: after `.cast 15007` the
  debuff counts down from ~600s and expires (was already correct — `spell_duration_ms` abs's the
  −600000 base). Also fixed its −76% stat penalty, which was silently dropped: `OMaNGOS@8766c04` —
  negative aura values were floored to 0 and the BASE_PCT stat stage was missing. STR 223 → 163 under
  sickness now.)*
- [x] **Dead mobs stop moving** — `.die` a patrolling/wandering mob: the corpse halts in
  place (no gliding) and never re-enters combat or swings. *(Confirmed working — 2026-06-18.)*
- [ ] **Timed-quest countdown clears** on completion (e.g. quest 2969's 6-minute timer).
- [ ] **Key on a locked door/object** — using a key item opens the GO (the Feralas cage
  doors via the Bamboo Cage Key).
- [ ] **`.gm on` / `.gm off`** — GM mode: invulnerable, ignored by aggro, can't enter
  combat; `.die` still works to clear a camp.
- [ ] **`.die` / `.revive`** — `.die` kills the selection (refuses with no selection);
  `.revive` brings you back at 50% from anywhere.

## Flavour / world scripts (no quest, or ambient)

- [ ] **City guards** (`guard_*`) — `/wave`, `/salute`, `/rude` etc. at a capital-city
  guard; faction-gated emote replies. Stormwind: Marshal Windsor's patrol salute.
- [ ] **Chicken** (`npc_chicken_cluck`) — `/chicken` at a Westfall chicken (1-in-50 it
  befriends + offers quest 3861; `/cheer` with the quest complete reopens it).
- [ ] **Innkeeper hearth, banker, flight master, vendor/repair, trainer** — basic NPC
  service gossip (these have harness coverage but are worth a spot-check).

## Combat AI mobs (kill them, watch the abilities)

- [ ] **Spitelash naga** (`mobs_spitelashes`, Azshara) — their ability rotation; Fragmented
  Magic polymorph backfire when a quest player polymorphs them.
- [ ] **Blackwood furbolgs** (`npc_blackwood_warrior/totemic`, Darkshore) — Thunder Clap /
  Healing Ward / flee-at-15%; "Purify and Place Food" pacifies them (quest 996/997 chain).
- [ ] **Lord Kazzak** (`boss_kazzak`, Blasted Lands, NPC 12397) — the open-world demon.
  Pull him: Shadow Bolt Volley / Cleave / Thunderclap / Void Bolt on their timers; **Mark of
  Kazzak** (21056) lands a mana-burn that **detonates** (21058) when the victim's mana hits 0;
  **Twisted Reflection** (21063) heals him for the damage he deals. Enrages near death.

## World events — WorldState (`world/war_effort.cpp`, `world/scourge_invasion.cpp`)

These are server-wide event-state machines (the `vanilla.world_event_state` table). The AQ side
persists; the Scourge Invasion side is driver-complete but its visible content (necropolises,
shards) awaits the content-AI slices — see the build backlog.

- [ ] **AQ War Effort turn-ins** — hand a war-effort resource to a collector; the server-wide
  tally advances and, when the last resource completes, the gathering phase rolls into the
  transport countdown (the phase game events swap the zone's DB spawns). Persists across restart.
- [ ] **Scarab Gong** (`go_ringing_scarab_gong`, GO 180717, quest 8743) — ringing the gong during
  the GongTime phase transitions the War Effort to the ten-hour war.
- [ ] **Scourge Invasion** (`.scourge on` / `.scourge off`, GAMEMASTER) — `.scourge on` arms the
  six zone timers (staggered 5 min apart); when a zone's timer fires on a loaded continent the
  zone game event activates and the Mouth of Kel'Thuzad is summoned at the gate. Each necropolis
  then spawns three summon-circles → three Necrotic Shards. Killing a shard cracks it into a
  Damaged Necrotic Shard; killing *that* sends the death-bolt that (after three per necropolis)
  destroys the necropolis — clear all of a zone's necropolises to repel the invasion (the
  defended-tier milestone events fire at 50/100/150 server-wide victories). `.scourge off` stops
  every zone event. While a shard stands its camp throws Scourge minions (which drop Necrotic
  Runes); eight runes used on the **Cultist Engineer** beside a damaged shard summon a **Shadow of
  Doom** whose death also collapses the crystal. The two **city timers** raid Stormwind/Undercity
  with a **Pallid Horror** + Flameshocker escort that leaves a necrotic crystal on death. Progress
  (defended-zone tally → milestone tiers) **persists across restart**. *(Note: the shard is also
  directly killable — the faithful `DamageTaken` gate is omitted because it deadlocks the clear in
  this CMaNGOS version, see source. Zone/city timers are staggered minutes apart, so expect a wait
  before the first attack — or watch the log for "Scourge Invasion launched in a zone" / "raids a
  capital city".)*

---

## Known-blocked (need data)

- ⚠ **Protect Kanati Greycloud** (4966) — script written, but classic-db has no
  `script_waypoint` for path id **10638**. **Action: check other cores' DB for that path.**
- ⚠ **Suntara Stones** (3367, Searing Gorge `npc_dorius_stonetender`, path 8284) — the escort
  path is **truncated at point 34**, but the SD2 ambush/RP sequence (the Dark Iron Steelshifters
  shooting Dorius with Marksman Hit → reward + the death relay) lives at waypoints **37/53**,
  which are **absent** from classic-db. Same gap as Defias (467)/arkonarin. The relay dbscript
  (8284, present) and the Steelshifter coords are known; only the path tail is missing.
  **Action: import the full path 8284 (≥53 points) from another core.**

## Build backlog (full ports — NOT deferrals)

**These are still to be ported, not skipped.** Each needs an engine capability we will
**build** (this is a full port — deferring for plumbing is forbidden; only genuine
data-blocks, in the section above, may wait). Listed with the infra each one needs:

- ✅ **Scourge Invasion content cascade** (`world/scourge_invasion.cpp`) — **all four content
  slices shipped** on top of the WorldState/engine side (the SI driver, dynamic game-event
  spawn/despawn, the per-zone Mouth-of-Kel'Thuzad orchestration, the zone-clear path
  `ScriptCtx::si_necropolis_destroyed` + defended-tier milestone events 96–99, the
  `.scourge on/off` command, and restart persistence). **The event runs end to end in-world,
  durable across restart.** Only per-AI cosmetics each slice lists remain (storm weather, etc.).
  Slice status:
  1. ✅ *(shipped, slice 1)* The necropolis death-bolt chain — `NecropolisRelayAi` /
     `NecropolisProxyAi` / `NecropolisHealthAi` (communique-arrival count → `si_necropolis_destroyed`
     + necropolis-model teardown). Added `ScriptCtx::despawn_nearest_gameobject`. **Still in this
     layer:** `NecropolisAI` (the outbound communique hub + fall-through teleport), `GoNecropolis`
     storm weather (needs a *weather* subsystem — the GO-AI on-spawn hook now exists, but
     `Map::SetWeather` does not), and `NecropolisHealthAI`'s 5 s sustain loop (respawn the
     summon-circles + necropolis GOs — needs continent GO storage).
  2. ✅ *(shipped, slices 2a/2b)* The shard layer core — `GoSummonCircle` (GO 181136 `on_spawn`
     summons a Necrotic Shard, via the new **GameObject-AI on-spawn hook** —
     `GameObjectScript`/`GoSpawnCtx`) + `NecroticShardAi` (Necrotic → Damaged on death → the
     damaged shard's death buffs players and fires the death-bolt at the relay). **The full loop
     now runs end to end** (circle → shard → kill → damaged → kill → death-bolt → necropolis → zone
     repelled) — but via a *simplified* damage path: the `DamageTaken` faction-gate (shard immune
     to direct player damage) is **not yet ported**, so the shard is killable directly rather than
     via the ritual.
  3. ✅ *(shipped, slice 3)* The Cultist Engineer / Shadow of Doom ritual — a cracked Necrotic
     Shard summons a Cultist Engineer; its gossip ("Use 8 necrotic runes…") consumes 8 Necrotic
     Runes → conjures a Shadow of Doom (Mind Flay / Fear) that turns on the summoner; its death
     collapses the nearest crystal by ¼ (four Shadows → the death-bolt). New `ScriptCtx` verbs:
     `item_count` / `take_item` / `creature_max_health` / `deal_damage`. **Deliberately omitted
     (documented):** the `DamageTaken` faction-gate (it deadlocks the clear in this `CMaNGOS`
     version — see source), so the shard stays directly killable and the ritual is a faithful
     *alternative*. ✅ *(also shipped)* the shard camp now spawns trash minions (Ghoul Berserker /
     Spectral Soldier / Skeletal Shocktrooper, capped) — they carry their own `creature_ai_scripts`
     abilities and drop Necrotic Runes, closing the rune economy (minions → runes → ritual)
     organically; the invisible finder/spawner/camp-type chain is simplified to a direct top-up.
  4. ✅ *(shipped, slice 4)* The city-attack layer — the two city timers (Stormwind 1519 /
     Undercity 1497) now summon a Pallid Horror / Patchwerk Terror that raids the capital leading
     seven Flameshockers, radiates Aura of Fear, Scourge-Strikes the guards, and on death leaves
     the city's necrotic crystal (Faint / Cracked) for the daily quest. Faithful-core; cosmetics
     omitted (documented in source): the storm weather (no weather subsystem), the Flameshocker
     formation-follow, the guard auto-aggro, the Bolvar/Sylvanas victory yells, the citizen yells.
- ✅ **boss_kazzak** (Blasted Lands) — Lord Kazzak, shipped (timer rotation + Mark of Kazzak /
  Twisted Reflection AuraScripts). See Part 2 below for the field-test recipe.
**Status: the cleanly-portable open-world escort/follower tier is now COMPLETE.** Every
remaining open-world script above needs one of: (a) a data import (Kanati/Defias/Keeshan
waypoint paths from another core), (b) new engine plumbing (death-prevention-on-damage,
capture spells, owner-summon companions, equipment swaps, relay scripts), or (c) a large
careful multi-NPC dialogue-event port (Ranshalla, Ogron). The
instance-bound escorts (BRD, Gnomeregan, Razorfen, SFK, Wailing Caverns) belong to the
**batch-4 instance milestone** with their dungeons.

## Data-blocked (need path import)

- ⚠ **The Defias Brotherhood** (155, Westfall `npc_defias_traitor`, path 467 — no wp 65/94)
  and **Missing in Action** (219, Redridge `npc_corporal_keeshan`, path 349 — no wp 69):
  scripts written but classic-db's `script_waypoint` lacks the reward indices. Same data gap
  as Kanati. **Action: check other cores' DB for those paths.**
- ⚠ **Rescue from Jaedenar** (5203, Felwood `npc_captured_arkonarin`, path 11016 = the
  creature entry — **entirely absent** from `script_waypoint`; classic-db ships only 58 sniffed
  paths). Without it the creature would only kneel and never escort. Note: the Spirit-Trey
  pause IS data-present — `dbscripts_on_creature_movement` id `1101607` summons Trey (11141,
  60 s) at `4822.42 / -410.27 / 350.02`, bound to a waypoint of the missing path. So once
  path 11016 is imported the whole event (escort → WP37 can-attack → WP83 pause-for-Trey →
  WP85 reward) is portable as-is. **Action: import path 11016 from another core.**
- **Gizelton Caravan** (Desolace, `npc_cork_gizelton` 11625 + `npc_rigger_gizelton` 11626,
  quests 5821 "Bodyguard for Hire" / 5943 "Gizelton Caravan"): now the cmangos
  `npc_cork_gizeltonAI` over the DB data (escort `waypoint_path` 11625/11626, circuit 19019, node
  scripts 1162501-1162604, `spawn_group` 19019). Drive both escorts to their end node and check
  the credit, the run back onto the circuit (node 33 / 100), and that a slain kodo fails the run
  and despawns the caravan. `spawn_group_formation` 19019 is absent from this DB, so the kodos and
  Rigger do not follow Cork's circuit by themselves.

## Status legend

- Items marked *field-verified* completed end-to-end against the live client in earlier
  sessions. **Everything else is gate-clean (compiles, idiomatic, faithful) but has NOT
  been driven through the client yet** — that is the purpose of this checklist.
- ⚠ = data-blocked · ⏸ = deferred (not yet ported).
