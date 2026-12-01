//! Tree-equivalence goldens for every bot's four behaviour trees (design D31,
//! `docs/design/bot-behaviour-modules.md` §6).
//!
//! Each class/spec's `BotTrees` (combat, world, dead, maintenance — exactly what
//! [`build_bot_trees`] hands a bot) is rendered to a canonical text: one node per line, indented by
//! depth, every leaf with its parameters. Two things are normalised so that moving code between
//! files does not change the text while changing the tree does:
//!
//! - **Throttle keys** are `(file, line)` of the construction site. They render as `T0, T1, …` in
//!   order of first appearance across the bot's four trees — so two throttles that shared state
//!   still share a name, and two that were independent still differ.
//! - **`Named` behaviour wrappers** (the decision-trace labels) are transparent and elided.
//!
//! The goldens under `tests/golden/bot_trees/` were written from the hand-built trees before the
//! registry migration and are not re-blessed by it: full renders for a tank, a healer and a melee
//! DPS, and an FNV-1a digest of the full render for all 30 class/spec pairs.
//!
//! To (re)write the goldens deliberately — after an intended tree change, never to make a refactor
//! pass — run with `PLAYERBOT_BLESS_TREES=1`.

use std::collections::HashMap;
use std::fmt::Write as _;

use playerbot_world::MockWorld;

use crate::bot::init::build_bot_trees;
use crate::bot::state::{BotTrees, PlayerClass, PlayerSpec};
use crate::engine::bt::Bt;
use crate::engine::throttles::ThrottleKey;

/// Every class/spec pair a bot can be built with.
const SPECS: &[(PlayerClass, PlayerSpec)] = &[
    (PlayerClass::Warrior, PlayerSpec::WarriorArms),
    (PlayerClass::Warrior, PlayerSpec::WarriorFury),
    (PlayerClass::Warrior, PlayerSpec::WarriorProtection),
    (PlayerClass::Paladin, PlayerSpec::PaladinHoly),
    (PlayerClass::Paladin, PlayerSpec::PaladinProtection),
    (PlayerClass::Paladin, PlayerSpec::PaladinRetribution),
    (PlayerClass::Priest, PlayerSpec::PriestDiscipline),
    (PlayerClass::Priest, PlayerSpec::PriestHoly),
    (PlayerClass::Priest, PlayerSpec::PriestShadow),
    (PlayerClass::Druid, PlayerSpec::DruidBalance),
    (PlayerClass::Druid, PlayerSpec::DruidFeral),
    (PlayerClass::Druid, PlayerSpec::DruidRestoration),
    (PlayerClass::Hunter, PlayerSpec::HunterBeastMastery),
    (PlayerClass::Hunter, PlayerSpec::HunterMarksmanship),
    (PlayerClass::Hunter, PlayerSpec::HunterSurvival),
    (PlayerClass::Mage, PlayerSpec::MageArcane),
    (PlayerClass::Mage, PlayerSpec::MageFire),
    (PlayerClass::Mage, PlayerSpec::MageFrost),
    (PlayerClass::Rogue, PlayerSpec::RogueAssassination),
    (PlayerClass::Rogue, PlayerSpec::RogueCombat),
    (PlayerClass::Rogue, PlayerSpec::RogueSubtlety),
    (PlayerClass::Shaman, PlayerSpec::ShamanElemental),
    (PlayerClass::Shaman, PlayerSpec::ShamanEnhancement),
    (PlayerClass::Shaman, PlayerSpec::ShamanRestoration),
    (PlayerClass::Warlock, PlayerSpec::WarlockAffliction),
    (PlayerClass::Warlock, PlayerSpec::WarlockDemonology),
    (PlayerClass::Warlock, PlayerSpec::WarlockDestruction),
    (PlayerClass::DeathKnight, PlayerSpec::DeathKnightBlood),
    (PlayerClass::DeathKnight, PlayerSpec::DeathKnightFrost),
    (PlayerClass::DeathKnight, PlayerSpec::DeathKnightUnholy),
];

/// The pairs whose full render is checked in: a tank, a healer, a melee DPS.
const FULL_RENDERS: &[(PlayerSpec, &str)] = &[
    (PlayerSpec::WarriorProtection, "warrior_protection.txt"),
    (PlayerSpec::PriestHoly, "priest_holy.txt"),
    (PlayerSpec::RogueCombat, "rogue_combat.txt"),
];

const DIGESTS: &str = "digests.txt";

fn golden_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/bot_trees")
}

fn blessing() -> bool {
    std::env::var("PLAYERBOT_BLESS_TREES").is_ok()
}

/// Render one node and its subtree at `depth`.
fn render_node(
    bt: &Bt<MockWorld>,
    depth: usize,
    keys: &mut HashMap<ThrottleKey, usize>,
    out: &mut String,
) {
    let pad = "  ".repeat(depth);
    match bt {
        Bt::Seq(children) | Bt::Sel(children) => {
            let name = if matches!(bt, Bt::Seq(_)) {
                "Seq"
            } else {
                "Sel"
            };
            let _ = writeln!(out, "{pad}{name}");
            for child in children {
                render_node(child, depth + 1, keys, out);
            }
        }
        Bt::Not(child) => {
            let _ = writeln!(out, "{pad}Not");
            render_node(child, depth + 1, keys, out);
        }
        Bt::Optional(child) => {
            let _ = writeln!(out, "{pad}Optional");
            render_node(child, depth + 1, keys, out);
        }
        Bt::Throttle {
            key,
            interval_ms,
            child,
        } => {
            let next = keys.len();
            let id = *keys.entry(*key).or_insert(next);
            let _ = writeln!(out, "{pad}Throttle({interval_ms}ms) T{id}");
            render_node(child, depth + 1, keys, out);
        }
        // The decision-trace label of a registered behaviour: transparent, elided (see module docs).
        Bt::Named(_, child) => render_node(child, depth, keys, out),
        Bt::MoveClass(class, child) => {
            let _ = writeln!(out, "{pad}MoveClass({class:?})");
            render_node(child, depth + 1, keys, out);
        }
        leaf => {
            let _ = writeln!(out, "{pad}{leaf:?}");
        }
    }
}

/// The canonical render of a bot's four trees (throttle names shared across them).
fn render_trees(trees: &BotTrees<MockWorld>) -> String {
    let mut keys = HashMap::new();
    let mut out = String::new();
    for (name, tree) in [
        ("combat", &trees.combat),
        ("world", &trees.world),
        ("dead", &trees.dead),
        ("maintenance", &trees.maintenance),
    ] {
        let _ = writeln!(out, "== {name} ==");
        render_node(tree, 0, &mut keys, &mut out);
    }
    out
}

/// 64-bit FNV-1a — stable across builds and platforms, unlike `std`'s hasher.
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn render_for(class: PlayerClass, spec: PlayerSpec) -> String {
    render_trees(&build_bot_trees::<MockWorld>(class, spec))
}

fn digest_table() -> String {
    let mut table = String::new();
    for &(class, spec) in SPECS {
        let _ = writeln!(
            table,
            "{class:?} {spec:?} {:016x}",
            fnv1a(&render_for(class, spec))
        );
    }
    table
}

fn check(file: &str, actual: &str) {
    let path = golden_dir().join(file);
    if blessing() {
        std::fs::create_dir_all(golden_dir()).expect("create golden dir");
        std::fs::write(&path, actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("missing golden {}: {e}", path.display()));
    if expected != actual {
        let line = expected
            .lines()
            .zip(actual.lines())
            .position(|(e, a)| e != a)
            .unwrap_or_else(|| expected.lines().count().min(actual.lines().count()));
        panic!(
            "{file}: the assembled trees differ from the golden at line {}\n  golden: {:?}\n  actual: {:?}",
            line + 1,
            expected.lines().nth(line),
            actual.lines().nth(line),
        );
    }
}

/// The full renders of the representative tank / healer / melee DPS are unchanged.
#[test]
fn representative_trees_match_their_full_golden_renders() {
    for &(spec, file) in FULL_RENDERS {
        let (class, _) = SPECS
            .iter()
            .find(|(_, s)| *s == spec)
            .copied()
            .expect("representative spec is in SPECS");
        check(file, &render_for(class, spec));
    }
}

/// Every class/spec's four trees render to the digest recorded before the registry migration.
#[test]
fn every_class_spec_tree_matches_its_golden_digest() {
    check(DIGESTS, &digest_table());
}

/// The renderer is deterministic and sees throttle sharing: building twice renders the same text.
#[test]
fn rendering_is_deterministic() {
    let a = render_for(PlayerClass::Mage, PlayerSpec::MageFrost);
    let b = render_for(PlayerClass::Mage, PlayerSpec::MageFrost);
    assert_eq!(a, b);
    assert!(a.contains("Throttle("), "the trees carry throttles");
}
