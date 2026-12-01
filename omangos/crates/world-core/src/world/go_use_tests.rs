//! `GameObject::Use` for every route that reaches it: a player's click and a spell's `OPEN_LOCK`
//! ([`MapState::gameobject_use_unchecked`]), a GO-AI using its object on a unit
//! ([`MapState::gameobject_self_use`]), a trap's proximity scan, and a used object's linked trap.
//! Each route runs the same head — the template cooldown, the player-only `GOUse` script, the
//! `dbscripts_on_go_template_use` rows and the object's AI — before the per-type arm.
//!
//! upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1461-2017) and
//! `GameObject::TriggerLinkedGameObject` (:1273-1302)

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::harness::TestMap;
use crate::dbscripts;
use crate::entities::{self, Entity, OwnedItem};
use crate::scripts::{GoUseScript, ScriptRegistry};
use crate::spells::SpellTemplate;

/// `SPELL_EFFECT_APPLY_AURA`.
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_AURA_DUMMY` — an inert aura carrier.
const AURA_DUMMY: u32 = 4;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// A 3-second `SpellCastTimes.dbc` row.
const CAST_3S: u32 = 16;
/// A goober's `autoCloseTime` (`data3`) of three seconds — every classic gong's `196608`.
const AUTO_CLOSE_3S: u32 = 196_608;

/// A `GOUse` script that counts the uses it hears and answers `consumes`.
struct CountingUse {
    heard: Arc<AtomicU32>,
    consumes: bool,
}

impl GoUseScript for CountingUse {
    fn on_use(&self, _ctx: &mut super::EventCtx<'_>) -> bool {
        self.heard.fetch_add(1, Ordering::SeqCst);
        self.consumes
    }
}

/// Binds a counting `GOUse` script to `entry` (plus any proximity binding `rune` names) and
/// answers its counter.
fn bind_counting_use(
    fixture: &mut TestMap,
    entry: u32,
    consumes: bool,
    rune: Option<(u32, u32, f32)>,
) -> Arc<AtomicU32> {
    let heard = Arc::new(AtomicU32::new(0));
    let mut registry = ScriptRegistry::default();
    registry.bind_go_use(
        entry,
        Box::new(CountingUse {
            heard: Arc::clone(&heard),
            consumes,
        }),
    );
    if let Some((spell, item, radius)) = rune {
        registry.bind_proximity_trap(entry, spell, item, radius);
    }
    fixture.map().sim.script_services.registry = Arc::new(registry);
    heard
}

/// An inert self-applied aura, `casting_time_index` 0 (instant) unless the caller changes it.
fn self_aura(id: u32) -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [EFFECT_APPLY_AURA, 0, 0];
    spell.apply_aura = [AURA_DUMMY, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    spell
}

/// Whether `unit` holds an aura of `spell`.
fn has_aura(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> bool {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .any(|aura| aura.spell == spell)
}

/// A creature at `(x, 0, 0)`.
fn creature_at(fixture: &mut TestMap, x: f32) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.level = 50;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.combat_reach = 0.0;
        creature.position.x = x;
    })
}

/// A level-60 player at `(x, 0, 0)`.
fn player_at(fixture: &mut TestMap, x: f32) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = x;
    })
}

/// A creature that uses an object is no player: the object's `GOUse` script
/// (`sScriptDevAIMgr.OnGameObjectUse`) is asked only for a player user, so a script that would
/// take a player's use leaves a creature's alone — the trap springs.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1487 —
/// `bool scriptReturnValue = user->GetTypeId() == TYPEID_PLAYER && sScriptDevAIMgr.OnGameObjectUse(...)`)
#[tokio::test]
async fn a_creature_using_an_object_never_runs_its_player_use_script() {
    const ENTRY: u32 = 900_201;
    const TRAP_SPELL: u32 = 900_202;
    let mut fixture = TestMap::new().with_spells([self_aura(TRAP_SPELL)]);
    let heard = bind_counting_use(&mut fixture, ENTRY, true, None);
    let victim = creature_at(&mut fixture, 1.0);
    let trap = fixture.spawn_gameobject(|object| {
        object.entry = ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.data[3] = TRAP_SPELL;
    });

    fixture.map().gameobject_self_use(trap, victim);

    assert_eq!(
        heard.load(Ordering::SeqCst),
        0,
        "OnGameObjectUse is a player's hook"
    );
    assert!(
        has_aura(&mut fixture, victim, TRAP_SPELL),
        "no script took the creature's use, so the TRAP arm cast its spell"
    );
}

/// A GO-AI's use starts the object's `dbscripts_on_go_template_use` rows with the user as the
/// source, exactly as a player's click does.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1488-1489 —
/// `if (!scriptReturnValue) GetMap()->ScriptsStart(SCRIPT_TYPE_GAMEOBJECT_TEMPLATE, GetEntry(),
/// spellCaster, this)`)
#[tokio::test]
async fn a_creature_using_an_object_starts_its_template_use_dbscript() {
    const ENTRY: u32 = 900_211;
    let mut fixture = TestMap::new();
    fixture.map().sim.script_store = Arc::new(dbscripts::ScriptStore::from_steps(
        dbscripts::ScriptKind::GoTemplateUse,
        ENTRY,
        vec![dbscripts::Step {
            delay: 1_000,
            condition_id: 0,
            speed: 0.0,
            command: 0,
            datalong: [0; 3],
            buddy_entry: 0,
            search_radius: 0,
            data_flags: 0,
            dataint: [0; 4],
            x: 0.0,
            y: 0.0,
            z: 0.0,
            o: 0.0,
        }],
    ));
    let user = creature_at(&mut fixture, 1.0);
    let button = fixture.spawn_gameobject(|object| {
        object.entry = ENTRY;
        object.go_type = entities::go_type::BUTTON;
    });

    fixture.map().gameobject_self_use(button, user);

    assert!(
        fixture
            .map()
            .sim
            .pending_script_steps
            .iter()
            .any(|pending| {
                pending.script == Some((dbscripts::ScriptKind::GoTemplateUse, ENTRY))
                    && pending.source == user
                    && pending.target == button
            }),
        "the template-use script runs for the creature user"
    );
}

/// A GOOBER a creature uses goes through its GOOBER arm like any other use: it latches in use and
/// swings to its active pose for its auto-close window.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`GAMEOBJECT_TYPE_GOOBER`,
/// :1640-1714 — everything outside the `TYPEID_PLAYER` block is user-agnostic)
#[tokio::test]
async fn a_goober_a_creature_uses_activates() {
    let mut fixture = TestMap::new();
    let user = creature_at(&mut fixture, 1.0);
    let goober = fixture.spawn_gameobject(|object| {
        object.entry = 900_221;
        object.go_type = entities::go_type::GOOBER;
        object.data[3] = AUTO_CLOSE_3S;
    });

    fixture.map().gameobject_self_use(goober, user);

    assert!(
        fixture
            .map()
            .sim
            .goober_resets
            .iter()
            .any(|&(_, object)| object == goober),
        "the used goober waits out its auto-close"
    );
    assert!(matches!(
        fixture.map().sim.map.get(goober),
        Some(Entity::GameObject(go)) if go.state == entities::GO_STATE_ACTIVE
    ));
}

/// A GOOBER whose template carries a `cooldown` (`data6`) refuses a use while it is still
/// activated from the last one: `GameObject::Use` returns at its head before any script runs. The
/// goober's arm leaves `m_cooldownTime` at the auto-close moment, and `GameObject::Update` clears
/// it when the goober resets.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1477-1485, the
/// `GetCooldown()` head; `goober.cooldown` per `GameObjectInfo::GetCooldown`) + the GOOBER arm's
/// `m_cooldownTime = time(nullptr) + info->GetAutoCloseTime()` (:1641-1644) + `GameObject::Update`
/// (`GO_ACTIVATED` GOOBER, :550-556)
#[tokio::test]
async fn a_goober_inside_its_template_cooldown_refuses_the_next_use() {
    const ENTRY: u32 = 900_231;
    let mut fixture = TestMap::new();
    let heard = bind_counting_use(&mut fixture, ENTRY, false, None);
    let player = player_at(&mut fixture, 1.0);
    let goober = fixture.spawn_gameobject(|object| {
        object.entry = ENTRY;
        object.go_type = entities::go_type::GOOBER;
        object.data[3] = AUTO_CLOSE_3S;
        object.data[6] = 10;
    });

    fixture.map().gameobject_use_unchecked(player, goober);
    fixture.map().gameobject_use_unchecked(player, goober);

    assert_eq!(
        heard.load(Ordering::SeqCst),
        1,
        "the second use stops at the cooldown head, before OnGameObjectUse"
    );
}

/// A TRAP whose template carries a `cooldown` (`data5`) refuses a player's second use at the head
/// of `GameObject::Use` — before its `GOUse` script is asked, not after it.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1477-1489)
#[tokio::test]
async fn a_trap_inside_its_template_cooldown_runs_no_use_script() {
    const ENTRY: u32 = 900_241;
    let mut fixture = TestMap::new();
    let heard = bind_counting_use(&mut fixture, ENTRY, false, None);
    let player = player_at(&mut fixture, 1.0);
    let trap = fixture.spawn_gameobject(|object| {
        object.entry = ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.data[5] = 10;
    });

    fixture.map().gameobject_use_unchecked(player, trap);
    fixture.map().gameobject_use_unchecked(player, trap);

    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

/// A used object's linked trap is searched for within half a yard of the object: a spawn of the
/// trap's entry standing three yards off is not the linked trap and is never used.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::TriggerLinkedGameObject`
/// (:1287 — `float range = 0.5f;` over `NearestGameObjectEntryInObjectRangeCheck`)
#[tokio::test]
async fn a_linked_trap_is_found_only_within_half_a_yard() {
    const TRAP_ENTRY: u32 = 900_251;
    let mut fixture = TestMap::new();
    let heard = bind_counting_use(&mut fixture, TRAP_ENTRY, false, None);
    let player = player_at(&mut fixture, 1.0);
    let button = fixture.spawn_gameobject(|object| {
        object.entry = 900_252;
        object.go_type = entities::go_type::BUTTON;
        object.data[3] = TRAP_ENTRY;
    });
    let _far_trap = fixture.spawn_gameobject(|object| {
        object.entry = TRAP_ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.position.x = 3.0;
    });

    fixture.map().gameobject_use_unchecked(player, button);

    assert_eq!(
        heard.load(Ordering::SeqCst),
        0,
        "a trap three yards away is not the linked one"
    );
}

/// …while the one standing on the object is used by the object's user.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::TriggerLinkedGameObject`
/// (`trapGO->Use(target)`)
#[tokio::test]
async fn a_linked_trap_on_the_object_is_used_by_its_user() {
    const TRAP_ENTRY: u32 = 900_261;
    let mut fixture = TestMap::new();
    let heard = bind_counting_use(&mut fixture, TRAP_ENTRY, false, None);
    let player = player_at(&mut fixture, 1.0);
    let button = fixture.spawn_gameobject(|object| {
        object.entry = 900_262;
        object.go_type = entities::go_type::BUTTON;
        object.data[3] = TRAP_ENTRY;
    });
    let _trap = fixture.spawn_gameobject(|object| {
        object.entry = TRAP_ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.position.x = 0.2;
    });

    fixture.map().gameobject_use_unchecked(player, button);

    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

/// A TRAP with a `pTrapSearching` script (the Transpolyporter BB, 142172) springs through the
/// whole of `GameObject::Use`, like every other trap: its own template cooldown (`data5`) and its
/// use scripts. The proximity predicate only picks WHO uses it.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`GO_READY` trap arm,
/// :466-471 → `Use(target)`, :502) → `GameObject::Use` (:1477-1495, `TRAP` arm :1576-1614)
#[tokio::test]
async fn a_proximity_trap_springs_through_its_own_use() {
    const ENTRY: u32 = 900_271;
    const SPELL: u32 = 900_272;
    const ITEM: u32 = 900_273;
    let mut fixture = TestMap::new().with_spells([self_aura(SPELL)]);
    let heard = bind_counting_use(&mut fixture, ENTRY, false, Some((SPELL, ITEM, 1.0)));
    let player = fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = 0.5;
        player.items.push(OwnedItem::test_dummy(ITEM));
    });
    let trap = fixture.spawn_gameobject(|object| {
        object.entry = ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.data[2] = 2;
        object.data[3] = SPELL;
        object.data[5] = 30;
    });
    let now = Instant::now();

    fixture.map().process_traps(now);

    assert_eq!(
        heard.load(Ordering::SeqCst),
        1,
        "its use script heard the bearer"
    );
    assert!(
        has_aura(&mut fixture, player, SPELL),
        "the trap spell landed"
    );
    assert_eq!(
        fixture.map().sim.trap_ready.get(&trap).copied(),
        Some(now + Duration::from_secs(30)),
        "the trap's own thirty-second cooldown, not the four-second default"
    );
}

/// A SPELLCASTER object has its user cast the spell UNTRIGGERED (`triggeredFlags = 0`): a spell
/// with a cast time puts up its bar rather than landing at once.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use`
/// (`GAMEOBJECT_TYPE_SPELLCASTER`, :1895-1924 — `spellId = info->spellcaster.spellId`, the cast at
/// the tail with `triggeredFlags` still 0)
#[tokio::test]
async fn a_spellcaster_object_has_its_user_cast_untriggered() {
    const SPELL: u32 = 900_281;
    let mut timed = self_aura(SPELL);
    timed.casting_time_index = CAST_3S;
    let mut fixture = TestMap::new()
        .with_spells([timed])
        .with_dbc(|dbc| dbc.push_spell_cast_time(CAST_3S, 3_000));
    let player = player_at(&mut fixture, 1.0);
    let portal = fixture.spawn_gameobject(|object| {
        object.entry = 900_282;
        object.go_type = entities::go_type::SPELLCASTER;
        object.data[0] = SPELL;
    });

    fixture.map().use_spellcaster(player, portal);

    assert!(
        !has_aura(&mut fixture, player, SPELL),
        "an untriggered three-second cast has not landed yet"
    );
    assert!(
        fixture.map().sim.cast.pending.contains_key(&player),
        "the user is casting it"
    );
}

/// A script that summons an object from another OBJECT does not make the summoner its owner:
/// only a unit takes ownership of what it summons (`Unit::AddGameObject`).
///
/// upstream: vmangos-core/src/game/Objects/Object.cpp `WorldObject::SummonGameObject` (:2574-2577
/// — `if (attach && (GetTypeId() == TYPEID_PLAYER || GetTypeId() == TYPEID_UNIT))
/// ((Unit*)this)->AddGameObject(go); else go->SetSpawnedByDefault(false);`)
#[tokio::test]
async fn only_a_unit_owns_the_object_its_script_summons() {
    let mut fixture = TestMap::new();
    let plant = fixture.spawn_gameobject(|object| object.entry = 900_291);
    let creature = creature_at(&mut fixture, 1.0);

    assert_eq!(fixture.map().script_summoned_object_owner(plant), None);
    assert_eq!(
        fixture.map().script_summoned_object_owner(creature),
        Some(creature)
    );
}

/// A CHEST answers only a player: its arm returns for any other user before
/// `TriggerLinkedGameObject`, so a creature a GO-AI has use the chest never springs the chest's
/// guardian trap.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`GAMEOBJECT_TYPE_CHEST`,
/// :1548-1553 — `if (user->GetTypeId() != TYPEID_PLAYER) return; TriggerLinkedGameObject(user);`)
#[tokio::test]
async fn a_creature_using_a_chest_never_springs_its_linked_trap() {
    const TRAP_ENTRY: u32 = 900_301;
    const TRAP_SPELL: u32 = 900_303;
    let mut fixture = TestMap::new().with_spells([self_aura(TRAP_SPELL)]);
    let user = creature_at(&mut fixture, 1.0);
    let chest = fixture.spawn_gameobject(|object| {
        object.entry = 900_302;
        object.go_type = entities::go_type::CHEST;
        object.data[7] = TRAP_ENTRY;
    });
    let _trap = fixture.spawn_gameobject(|object| {
        object.entry = TRAP_ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.data[3] = TRAP_SPELL;
    });

    fixture.map().gameobject_self_use(chest, user);

    assert!(
        !has_aura(&mut fixture, user, TRAP_SPELL),
        "the chest's arm returns before its linked trap for a non-player"
    );
}

/// A player's use of a GENERIC object takes it out of the world (`GO_JUST_DEACTIVATED`) — unless
/// its `GOUse` script consumed the use, which leaves it standing. Both halves are pinned: an object
/// that never despawned, or one that despawned under a consuming script, fails here.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use`
/// (`GAMEOBJECT_TYPE_GENERIC`, :1567-1574 — `if (scriptReturnValue) return;
/// SetLootState(GO_JUST_DEACTIVATED);`)
#[tokio::test]
async fn a_used_generic_object_despawns_unless_its_script_consumed_the_use() {
    const ENTRY: u32 = 900_311;
    for consumes in [false, true] {
        let mut fixture = TestMap::new();
        let heard = bind_counting_use(&mut fixture, ENTRY, consumes, None);
        let player = player_at(&mut fixture, 1.0);
        let generic = fixture.spawn_gameobject(|object| {
            object.entry = ENTRY;
            object.go_type = entities::go_type::GENERIC;
        });

        fixture.map().gameobject_use_unchecked(player, generic);

        assert_eq!(heard.load(Ordering::SeqCst), 1, "the script heard the use");
        let standing = matches!(
            fixture.map().sim.map.get(generic),
            Some(Entity::GameObject(_))
        );
        assert_eq!(
            standing, consumes,
            "a consuming script keeps the object; without one the use despawns it (consumes = \
             {consumes})"
        );
    }
}
