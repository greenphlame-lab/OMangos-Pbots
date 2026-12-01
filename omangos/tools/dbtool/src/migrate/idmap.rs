//! Old-to-new identifier mapping, and the allocators that mint the new ones.
//!
//! Nothing keeps its source identifier. `vanilla.character.guid` is `GENERATED ALWAYS AS IDENTITY`,
//! so the database assigns it and the map records what came back; every other identifier (item,
//! mail, guild, pet, auction) is a plain integer the server allocates from an in-process counter
//! seeded from `MAX(...)` at boot, so the migration mints them above the current high-water mark and
//! the server's next boot picks up seamlessly from there.

use std::collections::HashMap;

use anyhow::{Result, bail};

/// A monotonic identifier allocator seeded above the target's current maximum.
pub struct Allocator {
    next: i64,
    label: &'static str,
}

impl Allocator {
    /// Starts allocation one past `current_max`.
    pub fn starting_after(current_max: i64, label: &'static str) -> Self {
        Self {
            next: current_max + 1,
            label,
        }
    }

    /// Mints the next identifier.
    ///
    /// # Errors
    /// Returns an error if the counter would leave the 32-bit range the columns hold — every
    /// identifier here is an `integer` column and a silent wrap would collide with live rows.
    pub fn next(&mut self) -> Result<i32> {
        let Ok(id) = i32::try_from(self.next) else {
            bail!(
                "{} identifiers exhausted the 32-bit range at {}",
                self.label,
                self.next
            );
        };
        self.next += 1;
        Ok(id)
    }
}

/// Every old-to-new identifier translation the migration performs.
///
/// Lookups are fallible on purpose. A guid that is missing means the referenced row was filtered
/// out (a bot, a dropped auction), and each caller decides what that means for its own row — mail
/// stubs the sender, items zero the creator, guilds promote a new leader. A silent `unwrap_or(0)`
/// buried in the mapping layer would make all three decisions invisibly and identically.
#[derive(Default)]
pub struct IdMap {
    accounts: HashMap<i64, i32>,
    characters: HashMap<i64, i32>,
    items: HashMap<i64, i32>,
    guilds: HashMap<i64, i32>,
    mails: HashMap<i64, i32>,
    pets: HashMap<i64, i32>,
}

/// Every kind, in the order the report and the TSV export list them.
pub const ALL_KINDS: [Kind; 6] = [
    Kind::Account,
    Kind::Character,
    Kind::Guild,
    Kind::Item,
    Kind::Mail,
    Kind::Pet,
];

/// One kind of identifier the map translates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `realmd.account.id` -> `realm.account.id`.
    Account,
    /// `characters.guid` -> `vanilla.character.guid`.
    Character,
    /// `item_instance.guid` -> `vanilla.item_instance.item_guid`.
    Item,
    /// `guild.guildid` -> `vanilla.guild.id`.
    Guild,
    /// `mail.id` -> `vanilla.mail.id`.
    Mail,
    /// `character_pet.id` -> `vanilla.character_pet.pet_number`.
    Pet,
}

impl Kind {
    /// The label used in the run report's mapping tables.
    pub fn label(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Character => "character",
            Self::Item => "item",
            Self::Guild => "guild",
            Self::Mail => "mail",
            Self::Pet => "pet",
        }
    }
}

impl IdMap {
    fn table(&self, kind: Kind) -> &HashMap<i64, i32> {
        match kind {
            Kind::Account => &self.accounts,
            Kind::Character => &self.characters,
            Kind::Item => &self.items,
            Kind::Guild => &self.guilds,
            Kind::Mail => &self.mails,
            Kind::Pet => &self.pets,
        }
    }

    fn table_mut(&mut self, kind: Kind) -> &mut HashMap<i64, i32> {
        match kind {
            Kind::Account => &mut self.accounts,
            Kind::Character => &mut self.characters,
            Kind::Item => &mut self.items,
            Kind::Guild => &mut self.guilds,
            Kind::Mail => &mut self.mails,
            Kind::Pet => &mut self.pets,
        }
    }

    /// Renders the whole map as tab-separated `kind`, `old`, `new` lines under a header.
    ///
    /// Silvermoon (our fork): the realm's own `silvermoon_*` tables key by character guid and item
    /// id, and every id is renumbered here, so the follow-on `silvermoon-migrate` step needs this
    /// map in a form a program can read. The report's markdown tables are for people.
    pub fn to_tsv(&self) -> String {
        let mut out = String::from("kind\told\tnew\n");
        for kind in ALL_KINDS {
            for (old, new) in self.entries(kind) {
                out.push_str(kind.label());
                out.push('\t');
                out.push_str(&old.to_string());
                out.push('\t');
                out.push_str(&new.to_string());
                out.push('\n');
            }
        }
        out
    }

    /// Records a translation.
    ///
    /// # Errors
    /// Returns an error if `old` was already mapped. Mapping one source row onto two target rows
    /// means a stage ran twice, and the second write would silently orphan the first's children.
    pub fn insert(&mut self, kind: Kind, old: i64, new: i32) -> Result<()> {
        if let Some(existing) = self.table_mut(kind).insert(old, new) {
            bail!(
                "{} {old} was mapped twice ({existing} then {new}) — a stage ran more than once",
                kind.label()
            );
        }
        Ok(())
    }

    /// The new identifier for `old`, or `None` if it was not migrated.
    pub fn get(&self, kind: Kind, old: i64) -> Option<i32> {
        self.table(kind).get(&old).copied()
    }

    /// The new identifier for `old`, erroring when the referenced row should have been migrated.
    ///
    /// # Errors
    /// Returns an error if `old` has no mapping.
    pub fn require(&self, kind: Kind, old: i64) -> Result<i32> {
        self.get(kind, old).map_or_else(
            || {
                bail!(
                    "{} {old} has no migrated counterpart, but a row references it",
                    kind.label()
                )
            },
            Ok,
        )
    }

    /// Whether `old` was migrated.
    pub fn contains(&self, kind: Kind, old: i64) -> bool {
        self.table(kind).contains_key(&old)
    }

    /// How many translations of `kind` were recorded.
    pub fn len(&self, kind: Kind) -> usize {
        self.table(kind).len()
    }

    /// Every translation of `kind`, ordered by source identifier, for the run report.
    pub fn entries(&self, kind: Kind) -> Vec<(i64, i32)> {
        let mut entries: Vec<(i64, i32)> = self
            .table(kind)
            .iter()
            .map(|(old, new)| (*old, *new))
            .collect();
        entries.sort_unstable();
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The TSV is what the Silvermoon-table step reads, so its shape is a contract: a header, then
    /// one `kind<TAB>old<TAB>new` line per entry, kinds in `ALL_KINDS` order, sorted by old id.
    #[test]
    fn the_tsv_export_lists_every_entry_under_a_header() {
        let mut map = IdMap::default();
        map.insert(Kind::Item, 900, 12).expect("item");
        map.insert(Kind::Character, 1803, 5)
            .expect("second character");
        map.insert(Kind::Character, 1, 4).expect("first character");

        assert_eq!(
            map.to_tsv(),
            "kind\told\tnew\ncharacter\t1\t4\ncharacter\t1803\t5\nitem\t900\t12\n"
        );
    }

    #[test]
    fn allocation_starts_one_past_the_targets_high_water_mark() {
        let mut alloc = Allocator::starting_after(1_500, "item");

        assert_eq!(alloc.next().expect("first id"), 1_501);
        assert_eq!(alloc.next().expect("second id"), 1_502);
        assert_eq!(alloc.next().expect("third id"), 1_503);
    }

    /// The columns are 32-bit. Wrapping past `i32::MAX` would hand out identifiers that collide
    /// with live rows, so it has to fail loudly rather than roll over.
    #[test]
    fn allocation_refuses_to_leave_the_32_bit_range() {
        let mut alloc = Allocator::starting_after(i64::from(i32::MAX) - 1, "item");

        assert_eq!(alloc.next().expect("last valid id"), i32::MAX);
        let err = alloc.next().expect_err("past i32::MAX must fail");
        assert!(err.to_string().contains("exhausted the 32-bit range"));
    }

    /// The kinds must not share one namespace: character 5 and item 5 are unrelated, and collapsing
    /// them would reattach a player's items to a stranger.
    #[test]
    fn each_kind_keeps_its_own_namespace() {
        let mut map = IdMap::default();
        map.insert(Kind::Character, 5, 100).expect("character 5");
        map.insert(Kind::Item, 5, 900).expect("item 5");

        assert_eq!(map.get(Kind::Character, 5), Some(100));
        assert_eq!(map.get(Kind::Item, 5), Some(900));
        assert_eq!(map.get(Kind::Guild, 5), None);
    }

    /// Re-running a stage inside one transaction would remap a source row onto a second target row
    /// and orphan the first one's children. Catch it at the map rather than in the data.
    #[test]
    fn mapping_the_same_source_id_twice_is_an_error() {
        let mut map = IdMap::default();
        map.insert(Kind::Character, 5, 100).expect("first mapping");

        let err = map
            .insert(Kind::Character, 5, 101)
            .expect_err("the second mapping must be rejected");

        assert!(err.to_string().contains("was mapped twice"));
    }

    /// A filtered-out row (a bot) has no mapping, and callers must be able to see that and choose —
    /// stub the sender, zero the creator, promote a leader — rather than get a silent zero.
    #[test]
    fn a_missing_mapping_is_visible_to_the_caller() {
        let map = IdMap::default();

        assert_eq!(map.get(Kind::Character, 42), None);
        assert!(!map.contains(Kind::Character, 42));
        let err = map
            .require(Kind::Character, 42)
            .expect_err("require must fail on an unmapped id");
        assert!(err.to_string().contains("no migrated counterpart"));
    }
}
