//! The character data model and its `vanilla.character` persistence.
//!
//! upstream: classic/src/game/Entities/Player.cpp (`BuildEnumData`, `Create`),
//! classic/src/game/Entities/CharacterHandler.cpp
//!
//! Holds what character enumerate / create / delete need: the fields `Player::BuildEnumData` reads,
//! plus create/delete access. Creation also applies the race/class starting outfit from
//! `vanilla.playercreateinfo_*` (spells, action bar, skills, and items placed into equipment/bag/backpack
//! slots). The enum also carries the character's guild id (from `vanilla.guild_member`) and, for a
//! non-ghost Hunter/Warlock, its active pet's model/level/family (from `vanilla.character_pet` joined
//! to `vanilla.creature_template`), matching `BuildEnumData`.
//!
//! Model fields use the wire-facing widths (`u8` for race/appearance, `u32` for ids/flags); the
//! `vanilla.character` columns are `smallint`/`integer`, so the conversions happen here at the sqlx
//! boundary, keeping the packet codec that consumes the model clean.

use anyhow::{Context, Result};
use dbc::Dbc;
use shared::{HighGuid, ObjectGuid};
use sqlx::PgPool;
/// One equipment slot as the character list renders it: the model to draw, and which slot it
/// belongs in. upstream: `Player::BuildEnumData`'s per-slot `displayInfoID` + `InventoryType`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CharacterGear {
    /// `ItemDisplayInfo` id, `0` for an empty slot.
    pub equipment_display_id: u32,
    /// The `InventoryType` byte off `item_template`. Written raw: it is a template column, and a
    /// value the 1.12 table does not name is content's business, not the codec's.
    pub inventory_type: u8,
}

/// The `CHARACTER_FLAG_*` bits `SMSG_CHAR_ENUM`'s flags word carries.
///
/// upstream: classic/src/game/Entities/Player.cpp (:105-125)
mod character_flag {
    /// `CHARACTER_FLAG_HIDE_HELM`.
    pub const HIDE_HELM: u32 = 0x0000_0400;
    /// `CHARACTER_FLAG_HIDE_CLOAK`.
    pub const HIDE_CLOAK: u32 = 0x0000_0800;
    /// `CHARACTER_FLAG_GHOST`.
    pub const GHOST: u32 = 0x0000_2000;
    /// `CHARACTER_FLAG_RENAME`.
    pub const RENAME: u32 = 0x0000_4000;
}

/// `CLASS_HUNTER` / `CLASS_WARLOCK` — the two classes whose pet the character list renders.
/// upstream: classic/src/game/Globals/SharedDefines.h `Classes`.
const CLASS_HUNTER: u8 = 3;
const CLASS_WARLOCK: u8 = 9;

/// `AT_LOGIN_FIRST` — set on a freshly created character so the client plays the intro sequence.
///
/// Deliberately duplicated: `world_core::entities` carries the same constant (alongside the four
/// other `AtLoginFlags` bits the in-world login block pays off), and `world-core` has no dependency
/// on this crate. Folding the two together would mean either a new crate edge for one integer or a
/// home in `shared`; neither is worth it while the value is pinned by number on both sides
/// (`the_first_login_bit_matches_the_upstream_enum` here,
/// `a_login_pays_off_every_at_login_request_except_the_pending_rename` there).
///
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_FIRST` (0x20)
pub const AT_LOGIN_FIRST: u32 = 0x20;

/// A character's customizable appearance, decomposed from cmangos's packed `playerBytes`/`playerBytes2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    /// Skin colour.
    pub skin: u8,
    /// Face.
    pub face: u8,
    /// Hair style.
    pub hair_style: u8,
    /// Hair colour.
    pub hair_color: u8,
    /// Facial hair (beard/markings).
    pub facial_hair: u8,
}

/// A world position with facing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Map id.
    pub map: u32,
    /// Zone id.
    pub zone: u32,
    /// X coordinate.
    pub x: f32,
    /// Y coordinate.
    pub y: f32,
    /// Z coordinate.
    pub z: f32,
    /// Facing, in radians.
    pub orientation: f32,
}

/// A character's active pet, as the character-selection screen renders it next to the model.
///
/// upstream: `Player::BuildEnumData` — the pet block (model id, level, `CreatureFamily`) emitted for a
/// non-ghost Hunter/Warlock's current pet (`PET_SAVE_AS_CURRENT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetDisplay {
    /// Pet model (display) id, as saved on the pet.
    pub display_id: u32,
    /// Pet level.
    pub level: u32,
    /// Creature family, from the pet's creature template.
    /// The `CreatureFamily.dbc` id, written raw — it is a DBC key, and the table is what decides
    /// whether a value is real.
    pub family: u8,
}

/// A character as needed to enumerate it in the selection screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Character {
    /// Low part of the player `ObjectGuid`.
    pub guid: u32,
    /// Character name.
    pub name: String,
    /// Race id.
    pub race: u8,
    /// Class id.
    pub class: u8,
    /// Gender (0 male, 1 female).
    pub gender: u8,
    /// Customizable appearance.
    pub appearance: Appearance,
    /// Level.
    pub level: u8,
    /// Current position.
    pub position: Position,
    /// Player flags (ghost, hidden helm/cloak, …).
    pub player_flags: u32,
    /// `at_login` action bitmask (first login, pending rename, …).
    pub at_login_flags: u32,
    /// Guild id, or 0 when the character is not in a guild.
    pub guild_id: u32,
    /// The character's active pet, if it has a saved current pet (only meaningful for Hunter/Warlock).
    pub pet: Option<PetDisplay>,
}

/// The fields a `CMSG_CHAR_CREATE` provides; the rest of the row is derived at creation.
#[derive(Debug, Clone)]
pub struct NewCharacter<'name> {
    /// Owning account (`realm.account(id)`).
    pub account_id: u32,
    /// Requested name.
    pub name: &'name str,
    /// Race id.
    pub race: u8,
    /// Class id.
    pub class: u8,
    /// Gender.
    pub gender: u8,
    /// Chosen appearance.
    pub appearance: Appearance,
    /// Starting position, resolved from `vanilla.playercreateinfo`.
    pub start: Position,
}

/// The raw `vanilla.character` row, in its column types, mapped into [`Character`] via [`TryFrom`].
#[derive(sqlx::FromRow)]
struct CharacterRow {
    guid: i32,
    name: String,
    race: i16,
    class: i16,
    gender: i16,
    skin: i16,
    face: i16,
    hair_style: i16,
    hair_color: i16,
    facial_hair: i16,
    level: i16,
    map: i32,
    zone: i32,
    position_x: f32,
    position_y: f32,
    position_z: f32,
    orientation: f32,
    player_flags: i32,
    at_login_flags: i32,
    // Joined from `vanilla.guild_member` / `vanilla.character_pet` + `vanilla.creature_template`;
    // NULL (None) when the character has no guild / no saved current pet.
    guild_id: Option<i32>,
    pet_model_id: Option<i32>,
    pet_level: Option<i32>,
    pet_family: Option<i16>,
}

impl TryFrom<CharacterRow> for Character {
    type Error = anyhow::Error;

    fn try_from(row: CharacterRow) -> Result<Self> {
        Ok(Self {
            guid: u32::try_from(row.guid).context("character guid out of range")?,
            name: row.name,
            race: byte(row.race, "race")?,
            class: byte(row.class, "class")?,
            gender: byte(row.gender, "gender")?,
            appearance: Appearance {
                skin: byte(row.skin, "skin")?,
                face: byte(row.face, "face")?,
                hair_style: byte(row.hair_style, "hair_style")?,
                hair_color: byte(row.hair_color, "hair_color")?,
                facial_hair: byte(row.facial_hair, "facial_hair")?,
            },
            level: byte(row.level, "level")?,
            position: Position {
                map: u32::try_from(row.map).context("character map out of range")?,
                zone: u32::try_from(row.zone).context("character zone out of range")?,
                x: row.position_x,
                y: row.position_y,
                z: row.position_z,
                orientation: row.orientation,
            },
            // Flags are bitmasks: reinterpret the stored i32 bits as u32 (a high bit is not negative).
            player_flags: u32::from_ne_bytes(row.player_flags.to_ne_bytes()),
            at_login_flags: u32::from_ne_bytes(row.at_login_flags.to_ne_bytes()),
            guild_id: row.guild_id.map_or(0, |id| u32::try_from(id).unwrap_or(0)),
            // A saved current pet contributes all three fields together (the join only matches when a
            // slot-0 pet row and its creature template both exist); the Hunter/Warlock + non-ghost
            // gating is applied at wire time in `enum_entry_bytes`, matching `BuildEnumData`.
            pet: match (row.pet_model_id, row.pet_level, row.pet_family) {
                (Some(model_id), Some(level), Some(family)) => Some(PetDisplay {
                    display_id: u32::try_from(model_id).unwrap_or(0),
                    level: u32::try_from(level).unwrap_or(0),
                    family: u8::try_from(family).unwrap_or(0),
                }),
                _ => None,
            },
        })
    }
}

/// Narrows a `smallint` column into the `u8` the wire uses, erroring if it does not fit.
fn byte(value: i16, field: &str) -> Result<u8> {
    u8::try_from(value)
        .with_context(|| format!("character {field} ({value}) does not fit in a byte"))
}

/// Lists an account's characters, ordered by creation, for the character-enumeration packet.
///
/// # Errors
/// Returns an error if the query fails or a row holds a value outside its wire range.
pub async fn list_for_account(pool: &PgPool, account_id: u32) -> Result<Vec<Character>> {
    // The pet join picks the saved current pet (`slot = 0`, `PET_SAVE_AS_CURRENT`) and resolves its
    // creature family from the template; guild id comes from `guild_member`. Both are LEFT JOINs, so a
    // guildless / petless character yields NULLs that map to "no guild" / "no pet".
    // upstream: `Player::BuildEnumData` (`character_pet WHERE owner = ... AND slot = PET_SAVE_AS_CURRENT`).
    let rows = sqlx::query_as!(
        CharacterRow,
        r#"SELECT c.guid, c.name, c.race, c.class, c.gender, c.skin, c.face, c.hair_style,
                  c.hair_color, c.facial_hair, c.level, c.map, c.zone, c.position_x, c.position_y,
                  c.position_z, c.orientation, c.player_flags, c.at_login_flags,
                  gm.guild_id AS "guild_id?",
                  cp.model_id AS "pet_model_id?",
                  cp.level AS "pet_level?",
                  ct.family AS "pet_family?"
           FROM vanilla.character c
           LEFT JOIN vanilla.guild_member gm ON gm.player_guid = c.guid
           LEFT JOIN vanilla.character_pet cp ON cp.owner_guid = c.guid AND cp.slot = 0
           LEFT JOIN vanilla.creature_template ct ON ct.entry = cp.entry
           WHERE c.account_id = $1 ORDER BY c.guid"#,
        i32::try_from(account_id).context("account id out of range")?
    )
    .fetch_all(pool)
    .await
    .context("listing characters")?;
    rows.into_iter().map(Character::try_from).collect()
}

/// Counts how many characters an account has (for the per-account character limit).
///
/// # Errors
/// Returns an error if the query fails.
pub async fn count_for_account(pool: &PgPool, account_id: u32) -> Result<i64> {
    // `count(*)` is never NULL, but Postgres reports it as nullable; `as "count!"` overrides that.
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM vanilla.character WHERE account_id = $1"#,
        i32::try_from(account_id).context("account id out of range")?
    )
    .fetch_one(pool)
    .await
    .context("counting characters")?;
    Ok(count)
}

/// Whether a character already carries `name`, compared case-insensitively the way the unique name
/// index is. A runtime query (not a checked macro), so `just check-db` covers it.
///
/// upstream: `ObjectMgr::GetPlayerGuidByName`, as `HandleCharCreateOpcode` asks it before the
/// account limits (CharacterHandler.cpp:416-421)
///
/// # Errors
/// Returns an error if the query fails.
pub async fn name_in_use(pool: &PgPool, name: &str) -> Result<bool> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM vanilla.character WHERE lower(name) = lower($1))",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .context("looking up a character name")
}

/// Whether the account already has at least one character of `race` (for the `SkipCinematics`
/// same-race mode). upstream: the `SELECT race FROM characters WHERE account = ...` same-race scan.
///
/// Deliberately not a 1:1 port: the reference's scan reads row 0 before the loop and then
/// overwrites it with `NextRow()`, so the account's *first* character never counts as a same-race
/// match and the intro replays for the very case the option exists to suppress. This counts every
/// character. See `docs/porting/UPSTREAM_BUGS.md` U41.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn account_has_race(pool: &PgPool, account_id: u32, race: u8) -> Result<bool> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS(
               SELECT 1 FROM vanilla.character WHERE account_id = $1 AND race = $2
           ) AS "exists!""#,
        i32::try_from(account_id).context("account id out of range")?,
        i16::from(race),
    )
    .fetch_one(pool)
    .await
    .context("checking for a same-race character")?;
    Ok(exists)
}

/// Whether `race` is an Alliance race (Human 1, Dwarf 3, Night Elf 4, Gnome 7); the rest are Horde.
/// upstream: `Player::TeamForRace`.
#[must_use]
pub fn is_alliance_race(race: u8) -> bool {
    matches!(race, 1 | 3 | 4 | 7)
}

/// The faction (`true` = Alliance) of the account's existing characters, or `None` if it has none —
/// for the PvP-realm `AllowTwoSide.Accounts` one-faction-per-account check. upstream: the
/// `SELECT race FROM characters WHERE account = ... LIMIT 1` team probe in `HandleCharCreateOpcode`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn account_team(pool: &PgPool, account_id: u32) -> Result<Option<bool>> {
    let race = sqlx::query_scalar!(
        "SELECT race FROM vanilla.character WHERE account_id = $1 LIMIT 1",
        i32::try_from(account_id).context("account id out of range")?,
    )
    .fetch_optional(pool)
    .await
    .context("probing the account's faction")?;
    Ok(race.map(|r| is_alliance_race(u8::try_from(r).unwrap_or(0))))
}

/// Resolves the starting position for a race/class from `vanilla.playercreateinfo`.
///
/// Returns `None` when the race/class pair has no create info (an invalid combination).
///
/// # Errors
/// Returns an error if the query fails or a coordinate is out of range.
pub async fn starting_position(pool: &PgPool, race: u8, class: u8) -> Result<Option<Position>> {
    let row = sqlx::query!(
        "SELECT map, zone, position_x, position_y, position_z, orientation \
         FROM vanilla.playercreateinfo WHERE race = $1 AND class = $2",
        i16::from(race),
        i16::from(class)
    )
    .fetch_optional(pool)
    .await
    .context("querying starting position")?;

    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(Position {
        map: u32::try_from(row.map).context("start map out of range")?,
        zone: u32::try_from(row.zone).context("start zone out of range")?,
        x: row.position_x,
        y: row.position_y,
        z: row.position_z,
        orientation: row.orientation,
    }))
}

/// The outcome of a [`create`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateOutcome {
    /// The character was inserted; carries its assigned guid.
    Created(u32),
    /// The name was already taken (the unique index rejected the insert).
    NameTaken,
}

/// Inserts a new character (level 1, first-login flagged).
///
/// Name uniqueness is enforced atomically by the case-insensitive unique index, so a concurrent
/// insert of the same name yields [`CreateOutcome::NameTaken`] rather than an error — no check-then-act
/// race.
///
/// # Errors
/// Returns an error if the insert fails for any reason other than the name being taken.
pub async fn create(
    pool: &PgPool,
    new: &NewCharacter<'_>,
    outfit: &[u32],
    dbc: &Dbc,
    start_level: u8,
    start_money: u32,
    skip_cinematic: bool,
) -> Result<CreateOutcome> {
    let mut tx = pool.begin().await.context("starting create transaction")?;

    // upstream: `StartPlayerLevel` / `StartPlayerMoney`; `cinematic = 1` pre-marks the intro as
    // already shown when `SkipCinematics` elected to skip it.
    let result = sqlx::query_scalar!(
        r#"INSERT INTO vanilla.character
               (account_id, name, race, class, gender, skin, face, hair_style, hair_color,
                facial_hair, level, map, zone, position_x, position_y, position_z, orientation,
                at_login_flags, money, cinematic)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $18, $11, $12, $13, $14, $15, $16, $17, $19, $20)
           RETURNING guid AS "guid!""#,
        i32::try_from(new.account_id).context("account id out of range")?,
        new.name,
        i16::from(new.race),
        i16::from(new.class),
        i16::from(new.gender),
        i16::from(new.appearance.skin),
        i16::from(new.appearance.face),
        i16::from(new.appearance.hair_style),
        i16::from(new.appearance.hair_color),
        i16::from(new.appearance.facial_hair),
        i32::try_from(new.start.map).context("start map out of range")?,
        i32::try_from(new.start.zone).context("start zone out of range")?,
        new.start.x,
        new.start.y,
        new.start.z,
        new.start.orientation,
        i32::from_ne_bytes(AT_LOGIN_FIRST.to_ne_bytes()),
        i16::from(start_level.max(1)),
        i64::from(start_money),
        i16::from(skip_cinematic),
    )
    .fetch_one(&mut *tx)
    .await;

    let guid = match result {
        Ok(guid) => guid,
        Err(err) if is_unique_violation(&err) => return Ok(CreateOutcome::NameTaken),
        Err(err) => return Err(err).context("creating character"),
    };

    let (race, class) = (i16::from(new.race), i16::from(new.class));
    grant_starting_spells(&mut tx, guid, race, class).await?;
    grant_starting_actions(&mut tx, guid, race, class).await?;
    grant_starting_skills(&mut tx, guid, new.race, new.class, dbc).await?;
    // The reference loads the new character's ammo before the create returns, so a fresh hunter logs
    // in with arrows already in the paperdoll ammo slot rather than an empty one.
    // upstream: `Player::Create`'s trailing `CanUseAmmo` / `SetAmmo` pass.
    if let Some(ammo) = grant_starting_items(&mut tx, guid, outfit, race, class).await? {
        sqlx::query!(
            "UPDATE vanilla.character SET ammo_id = $2 WHERE guid = $1",
            guid,
            ammo,
        )
        .execute(&mut *tx)
        .await
        .context("loading starting ammo")?;
    }

    tx.commit().await.context("committing new character")?;
    Ok(CreateOutcome::Created(
        u32::try_from(guid).context("assigned guid out of range")?,
    ))
}

/// Copies the race/class starting spells from `playercreateinfo_spell` into the new character.
async fn grant_starting_spells(
    tx: &mut sqlx::PgConnection,
    guid: i32,
    race: i16,
    class: i16,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO vanilla.character_spell (character_guid, spell) \
         SELECT $1, spell FROM vanilla.playercreateinfo_spell WHERE race = $2 AND class = $3",
        guid,
        race,
        class,
    )
    .execute(&mut *tx)
    .await
    .context("granting starting spells")?;
    Ok(())
}

/// Copies the race/class starting action-bar buttons from `playercreateinfo_action`.
async fn grant_starting_actions(
    tx: &mut sqlx::PgConnection,
    guid: i32,
    race: i16,
    class: i16,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO vanilla.character_action (character_guid, button, action, type) \
         SELECT $1, button, action, type FROM vanilla.playercreateinfo_action \
         WHERE race = $2 AND class = $3",
        guid,
        race,
        class,
    )
    .execute(&mut *tx)
    .await
    .context("granting starting action buttons")?;
    Ok(())
}

/// Grants the starting skills from `playercreateinfo_skills` (matched by race/class bitmask), with
/// each skill's value/max derived from its `SkillLine` range: languages 300/300, weapon lines
/// 1/(level × 5), monolithic lines 1/1 (or maxed when flagged), and untracked ranges skipped.
///
/// upstream: classic/src/game/Entities/Player.cpp (the `GetSkillRangeType` switch when learning
/// default skills — only Language/Level/Mono ranges are stored).
async fn grant_starting_skills(
    tx: &mut sqlx::PgConnection,
    guid: i32,
    race: u8,
    class: u8,
    dbc: &Dbc,
) -> Result<()> {
    /// `GetSkillMaxForLevel` at level 1 (level × 5).
    const LEVEL_1_MAX: i16 = 5;

    let race_mask = 1i64 << (i64::from(race) - 1);
    let class_mask = 1i64 << (i64::from(class) - 1);
    let rows = sqlx::query!(
        "SELECT skill, racemask FROM vanilla.playercreateinfo_skills \
         WHERE (racemask = 0 OR racemask & $1 <> 0) AND (classmask = 0 OR classmask & $2 <> 0)",
        race_mask,
        class_mask,
    )
    .fetch_all(&mut *tx)
    .await
    .context("reading starting skills")?;

    for row in rows {
        let skill = u16::try_from(row.skill).context("starting skill id out of range")?;
        let skill_column = i16::try_from(row.skill).context("starting skill id out of range")?;
        let (value, max): (i16, i16) = match dbc.skill_range(skill, row.racemask != 0) {
            dbc::SkillRange::Language => (300, 300),
            dbc::SkillRange::Level => (1, LEVEL_1_MAX),
            dbc::SkillRange::Mono => {
                if dbc.skill_is_maximized(skill, race, class) {
                    (LEVEL_1_MAX, LEVEL_1_MAX)
                } else {
                    (1, 1)
                }
            }
            // Rank (professions) and untracked ranges are not stored, as on the reference.
            dbc::SkillRange::Rank | dbc::SkillRange::None => continue,
        };
        sqlx::query!(
            "INSERT INTO vanilla.character_skill (character_guid, skill, value, max) \
             VALUES ($1, $2, $3, $4)",
            guid,
            skill_column,
            value,
            max,
        )
        .execute(&mut *tx)
        .await
        .context("granting starting skill")?;
    }
    Ok(())
}

/// `item_template.inventorytype` for ammunition (`INVTYPE_AMMO`) — an arrow or bullet stack, the
/// only thing the ammo paperdoll slot accepts.
///
/// upstream: classic/src/game/Entities/Item.h `INVTYPE_AMMO`
const INVTYPE_AMMO: i16 = 24;

/// `item_template.class` for a consumable (`ITEM_CLASS_CONSUMABLE`) and the `subclass` of a food
/// item within it (`ITEM_SUBCLASS_FOOD`), which together select upstream's food/drink stack cap.
///
/// upstream: classic/src/game/Entities/ItemPrototype.h `ITEM_CLASS_CONSUMABLE` /
/// `ITEM_SUBCLASS_FOOD`
const ITEM_CLASS_CONSUMABLE: i16 = 0;
/// See [`ITEM_CLASS_CONSUMABLE`].
const ITEM_SUBCLASS_FOOD: i16 = 5;

/// `spellcategory` of an eat (`SPELL_CATEGORY_FOOD`) and a drink (`SPELL_CATEGORY_DRINK`) spell,
/// which cap a starting food/drink stack at 4 and 2 respectively.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Create` (the `case 11:` / `case 59:`
/// arms of the starting-outfit loop)
const SPELL_CATEGORY_FOOD: i32 = 11;
/// See [`SPELL_CATEGORY_FOOD`].
const SPELL_CATEGORY_DRINK: i32 = 59;

/// One starting item to mint: its `item_template` entry and how many of it the character gets.
struct StartingItem {
    /// The `item_template.entry`.
    entry: i32,
    /// How many, before it is split into `stackable`-sized stacks.
    amount: i32,
    /// `item_template.inventorytype`, which decides where the stack is placed.
    inventory_type: i16,
    /// `item_template.stackable` — the largest stack the client will hold in one slot.
    stackable: i32,
}

/// What a new character of `race`/`class` starts with, from upstream's two sources: the
/// `CharStartOutfit` DBC `outfit` entries — each granted in its template's `buycount`, capped for
/// food (4) and drink (2) — and the `playercreateinfo_item` rows, each granted in its own `amount`.
/// Entries with no `item_template` row are skipped.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Create` (the `oEntry->ItemId` loop's
/// `int32 count = iProto->BuyCount` + food/drink switch, then the `info->item` loop)
async fn starting_items(
    tx: &mut sqlx::PgConnection,
    outfit: &[u32],
    race: i16,
    class: i16,
) -> Result<Vec<StartingItem>> {
    let outfit_entries: Vec<i32> = outfit
        .iter()
        .filter_map(|&id| i32::try_from(id).ok())
        .collect();
    // upstream: the `for (auto item_id_itr : info->item)` pass — the DB-driven extras, granted in the
    // amount the row names rather than the template's `buycount`.
    let extras = sqlx::query!(
        "SELECT itemid, amount FROM vanilla.playercreateinfo_item WHERE race = $1 AND class = $2",
        race,
        class,
    )
    .fetch_all(&mut *tx)
    .await
    .context("reading starting item rows")?;

    let mut entries = outfit_entries.clone();
    entries.extend(extras.iter().map(|row| row.itemid));
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let templates = sqlx::query!(
        "SELECT entry, inventorytype, class, subclass, buycount, stackable, spellcategory_1 \
         FROM vanilla.item_template WHERE entry = ANY($1)",
        &entries,
    )
    .fetch_all(&mut *tx)
    .await
    .context("reading starting item templates")?;
    let templates: std::collections::HashMap<i32, _> =
        templates.into_iter().map(|row| (row.entry, row)).collect();

    let mut granted: Vec<StartingItem> = Vec::with_capacity(entries.len());
    for entry in outfit_entries {
        let Some(row) = templates.get(&entry) else {
            continue; // unknown item entry — skip
        };
        // upstream: "BuyCount by default", then the food/drink special case. A `buycount` of 0 would
        // mint nothing, so it reads as one — the reference's item loader forces the same floor.
        let mut amount = i32::from(row.buycount).max(1);
        if row.class == ITEM_CLASS_CONSUMABLE && row.subclass == ITEM_SUBCLASS_FOOD {
            match row.spellcategory_1 {
                SPELL_CATEGORY_FOOD if row.stackable > 4 => amount = 4,
                SPELL_CATEGORY_DRINK if row.stackable > 2 => amount = 2,
                _ => {}
            }
        }
        granted.push(StartingItem {
            entry,
            amount,
            inventory_type: row.inventorytype,
            stackable: row.stackable.max(1),
        });
    }
    for extra in extras {
        let Some(row) = templates.get(&extra.itemid) else {
            continue; // unknown item entry — skip
        };
        granted.push(StartingItem {
            entry: extra.itemid,
            amount: i32::from(extra.amount).max(1),
            inventory_type: row.inventorytype,
            stackable: row.stackable.max(1),
        });
    }
    Ok(granted)
}

/// Creates the starting items and places each in its slot: equippable items into their equipment
/// slot (when free), the rest into the backpack. A stack larger than the item's `stackable` is
/// split across slots, as the reference's `CanStoreNewItem` does.
///
/// Returns the entry of the ammunition the character should have loaded, if any: the reference runs a
/// second pass over the new backpack and `SetAmmo`s the first stack that fits the ammo slot, which is
/// what puts a fresh hunter's arrows in the paperdoll instead of leaving the slot empty.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::Create` (the starting-outfit loop,
/// `StoreNewItemInBestSlots`, and the trailing `CanUseAmmo`/`SetAmmo` pass)
async fn grant_starting_items(
    tx: &mut sqlx::PgConnection,
    guid: i32,
    outfit: &[u32],
    race: i16,
    class: i16,
) -> Result<Option<i32>> {
    let granted = starting_items(tx, outfit, race, class).await?;
    let mut placement = Placement::new();
    let mut loaded_ammo = None;
    for item in granted {
        let mut left = item.amount;
        while left > 0 {
            let stack = left.min(item.stackable);
            let Some((bag, slot)) = placement.assign(item.inventory_type) else {
                break; // out of room (cannot happen for vanilla starting sets)
            };
            // Server-minted item GUID (CMaNGOS `m_hiItemGuid`), written explicitly — the column is no
            // longer a DB identity. The allocator is seeded from the DB max at world startup.
            let new_guid = db::item_ids::allocate();
            let item_guid =
                i32::try_from(new_guid).context("starting item GUID exceeds i32 range")?;
            sqlx::query!(
                "INSERT INTO vanilla.item_instance (item_guid, owner_guid, entry, stack_count) \
                 VALUES ($1, $2, $3, $4)",
                item_guid,
                guid,
                item.entry,
                stack,
            )
            .execute(&mut *tx)
            .await
            .context("creating starting item")?;
            sqlx::query!(
                "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
                 VALUES ($1, $2, $3, $4)",
                guid,
                i16::from(bag),
                i16::from(slot),
                item_guid,
            )
            .execute(&mut *tx)
            .await
            .context("placing starting item")?;
            left -= stack;
        }
        // upstream's second pass: "if this is ammo then use it". `CanUseAmmo`'s only prototype gate is
        // `INVTYPE_AMMO` — the rest of it re-checks class/race/level/skill, which a starting outfit
        // satisfies by construction (it is the outfit the class was given).
        if item.inventory_type == INVTYPE_AMMO {
            loaded_ammo.get_or_insert(item.entry);
        }
    }
    Ok(loaded_ammo)
}

/// Where an item type can go: a list of candidate equipment slots, a bag/quiver slot, or the backpack.
enum SlotKind {
    /// Equipment slots to try in order (e.g. `[10, 11]` for the two ring slots).
    Equip(&'static [u8]),
    /// An equipped-container slot (bags, quivers): slots 19–22.
    BagSlot,
    /// A general backpack slot: 23–38.
    Backpack,
}

/// Maps an `item_template.inventorytype` (cmangos `INVTYPE_*`) to where the item is worn/carried.
fn slot_kind(inventory_type: i16) -> SlotKind {
    match inventory_type {
        1 => SlotKind::Equip(&[0]),                  // head
        2 => SlotKind::Equip(&[1]),                  // neck
        3 => SlotKind::Equip(&[2]),                  // shoulders
        4 => SlotKind::Equip(&[3]),                  // shirt
        5 | 20 => SlotKind::Equip(&[4]),             // chest / robe
        6 => SlotKind::Equip(&[5]),                  // waist
        7 => SlotKind::Equip(&[6]),                  // legs
        8 => SlotKind::Equip(&[7]),                  // feet
        9 => SlotKind::Equip(&[8]),                  // wrists
        10 => SlotKind::Equip(&[9]),                 // hands
        11 => SlotKind::Equip(&[10, 11]),            // finger
        12 => SlotKind::Equip(&[12, 13]),            // trinket
        16 => SlotKind::Equip(&[14]),                // cloak (back)
        13 | 21 => SlotKind::Equip(&[15, 16]),       // one-hand / main-hand weapon
        14 | 22 | 23 => SlotKind::Equip(&[16]),      // shield / off-hand / held-in-off-hand
        17 => SlotKind::Equip(&[15]),                // two-hand weapon
        15 | 25 | 26 | 28 => SlotKind::Equip(&[17]), // ranged / thrown / relic
        19 => SlotKind::Equip(&[18]),                // tabard
        18 | 27 => SlotKind::BagSlot,                // bag / quiver
        _ => SlotKind::Backpack,
    }
}

/// Assigns built-in inventory slots (bag 255) to starting items as they are created, mirroring how the
/// client lays out a new character: equipment in its slots, bags/quivers in the bag slots, everything
/// else in the backpack.
struct Placement {
    used_equipment: [bool; 19],
    next_bag_slot: u8,
    next_backpack: u8,
}

impl Placement {
    fn new() -> Self {
        Self {
            used_equipment: [false; 19],
            next_bag_slot: 19,
            next_backpack: 23,
        }
    }

    /// The `(bag, slot)` for an item of `inventory_type`, or `None` if there is no room.
    fn assign(&mut self, inventory_type: i16) -> Option<(u8, u8)> {
        match slot_kind(inventory_type) {
            SlotKind::Equip(candidates) => {
                for &slot in candidates {
                    if let Some(flag) = self.used_equipment.get_mut(usize::from(slot))
                        && !*flag
                    {
                        *flag = true;
                        return Some((255, slot));
                    }
                }
                self.backpack()
            }
            SlotKind::BagSlot if self.next_bag_slot <= 22 => {
                let slot = self.next_bag_slot;
                self.next_bag_slot += 1;
                Some((255, slot))
            }
            SlotKind::BagSlot | SlotKind::Backpack => self.backpack(),
        }
    }

    /// The next free backpack slot (23–38), or `None` if the backpack is full.
    fn backpack(&mut self) -> Option<(u8, u8)> {
        (self.next_backpack <= 38).then(|| {
            let slot = self.next_backpack;
            self.next_backpack += 1;
            (255, slot)
        })
    }
}

/// Whether a `sqlx` error is a Postgres unique-constraint violation (the character-name index).
fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
}

/// Whether the character is the leader of a persisted guild.
///
/// `Player::DeleteFromDB` is refused for guild leaders (`CHAR_DELETE_FAILED_GUILD_LEADER`); the
/// persisted `vanilla.guild.leader_guid` stores the raw player `ObjectGuid` (its counter under the
/// player high-guid), so the guard matches the leader by that raw value.
///
/// upstream: `WorldSession::HandleCharDeleteOpcode` (`sGuildMgr.GetGuildByLeader`).
///
/// # Errors
/// Returns an error if the query fails.
pub async fn is_guild_leader(pool: &PgPool, guid: u32) -> Result<bool> {
    let leader_guid = ObjectGuid::from_high_counter(HighGuid::Player, guid).raw();
    // The column is `bigint`; store/compare the raw u64 bit pattern as i64 (a high bit is not negative).
    let leader_guid = i64::from_ne_bytes(leader_guid.to_ne_bytes());
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM vanilla.guild WHERE leader_guid = $1) AS "exists!""#,
        leader_guid,
    )
    .fetch_one(pool)
    .await
    .context("checking guild leadership")?;
    Ok(found)
}

// There is deliberately no `delete` here. A `DELETE FROM vanilla.character` unwinds only the ten
// tables that cascade from that row; the character stays in its guild, in its party, on every
// friends list, and keeps its charters, its pets, its mailbox and its corpse. The whole of
// `Player::DeleteFromDB` needs the world registry, so it lives behind
// `world_core::world::WorldHandle::delete_character` and every deletion path goes through it.

/// The outcome of a [`rename`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameOutcome {
    /// The character was renamed.
    Renamed,
    /// No eligible character matched: not this account's, the `AT_LOGIN_RENAME` flag was unset, or
    /// the new name is already taken. cmangos folds all three into one "no row" failure.
    NotEligible,
    /// The name's case-insensitive uniqueness index rejected the update (a race with another insert).
    NameTaken,
}

/// Renames one of the account's characters, but only if it is flagged `AT_LOGIN_RENAME` and the new
/// name is free; on success the flag is cleared. The guard, free-name check, and flag-clear happen in
/// one statement so concurrent renames cannot race.
///
/// upstream: `WorldSession::HandleCharRenameOpcode` / `HandleChangePlayerNameOpcodeCallBack` — the
/// `WHERE guid = ? AND account = ? AND (at_login & RENAME) = RENAME AND NOT EXISTS (name = ?)` guard,
/// then `UPDATE name = ?, at_login = at_login & ~RENAME`.
///
/// # Errors
/// Returns an error if the update fails for any reason other than the unique-name violation.
pub async fn rename(
    pool: &PgPool,
    account_id: u32,
    guid: u32,
    new_name: &str,
) -> Result<RenameOutcome> {
    let rename_flag = i32::from_ne_bytes(AT_LOGIN_RENAME.to_ne_bytes());
    let result = sqlx::query!(
        "UPDATE vanilla.character \
         SET name = $1, at_login_flags = at_login_flags & ~$2 \
         WHERE guid = $3 AND account_id = $4 AND (at_login_flags & $2) = $2 \
           AND NOT EXISTS (SELECT 1 FROM vanilla.character WHERE lower(name) = lower($1))",
        new_name,
        rename_flag,
        i32::try_from(guid).context("guid out of range")?,
        i32::try_from(account_id).context("account id out of range")?,
    )
    .execute(pool)
    .await;

    match result {
        Ok(done) if done.rows_affected() > 0 => Ok(RenameOutcome::Renamed),
        Ok(_) => Ok(RenameOutcome::NotEligible),
        Err(err) if is_unique_violation(&err) => Ok(RenameOutcome::NameTaken),
        Err(err) => Err(err).context("renaming character"),
    }
}

// -- wire mapping ---------------------------------------------------------------------------------
//
// upstream: classic/src/game/Entities/Player.cpp `Player::BuildEnumData`
//
// The character-selection screen shows each character via `SMSG_CHAR_ENUM`. The stored model carries
// the wire-facing values; this maps them into the typed `wow_world_messages` `Character` entry.

// In-world player flags (`PLAYER_FLAGS_*`) and the `AT_LOGIN_RENAME` action bit, mapped to the
// `CharacterFlags` the character list shows. upstream: Player.h / Player.cpp.
const PLAYER_FLAGS_GHOST: u32 = 0x0000_0010;
const PLAYER_FLAGS_HIDE_HELM: u32 = 0x0000_0400;
const PLAYER_FLAGS_HIDE_CLOAK: u32 = 0x0000_0800;
/// The one `AtLoginFlags` bit this crate owns end to end: the character screen sets it, [`rename`]
/// consumes it, and the in-world login block never touches it (upstream's
/// `HandlePlayerLogin`'s "Apply `at_login` requests" block pays every other bit but not this one).
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_RENAME` (0x01)
const AT_LOGIN_RENAME: u32 = 0x01;

/// The number of gear blocks `Player::BuildEnumData` emits per character: `slot <
/// INVENTORY_SLOT_BAG_START + 1`, i.e. the 19 equipment slots (`0..=18`) plus slot 19, the first
/// equipped-bag slot. upstream: `Player::BuildEnumData` (`Player.cpp`), `INVENTORY_SLOT_BAG_START = 19`.
pub const ENUM_GEAR_SLOTS: usize = 20;

/// Loads the worn equipment for every character on an account, as the `[CharacterGear; 20]` the
/// character list renders the model from (display id + inventory type per slot). The 20 slots are the
/// 19 equipment slots plus the first equipped-bag slot, matching `BuildEnumData`.
///
/// upstream: `Player::BuildEnumData` — reads the equipped entries and emits each slot's
/// `DisplayInfoID` + `InventoryType` from the item template.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn equipment_for_account(
    pool: &PgPool,
    account_id: u32,
) -> Result<std::collections::HashMap<u32, [CharacterGear; ENUM_GEAR_SLOTS]>> {
    let rows = sqlx::query!(
        r#"SELECT ci.owner_guid, ci.slot, it.displayid, it.inventorytype
           FROM vanilla.character_inventory ci
           JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid
           JOIN vanilla.item_template it ON it.entry = ii.entry
           JOIN vanilla.character c ON c.guid = ci.owner_guid
           WHERE c.account_id = $1 AND ci.bag = 255 AND ci.slot < 20"#,
        i32::try_from(account_id).context("account id out of range")?,
    )
    .fetch_all(pool)
    .await
    .context("listing character equipment")?;

    let mut gear: std::collections::HashMap<u32, [CharacterGear; ENUM_GEAR_SLOTS]> =
        std::collections::HashMap::new();
    for row in rows {
        let owner = u32::try_from(row.owner_guid).context("owner guid out of range")?;
        let slot = usize::try_from(row.slot).context("equipment slot out of range")?;
        let display_id = u32::try_from(row.displayid).unwrap_or(0);
        let inventory_type = u8::try_from(row.inventorytype).unwrap_or(0);
        if let Some(entry) = gear
            .entry(owner)
            .or_insert([CharacterGear::default(); ENUM_GEAR_SLOTS])
            .get_mut(slot)
        {
            *entry = CharacterGear {
                equipment_display_id: display_id,
                inventory_type,
            };
        }
    }
    Ok(gear)
}

/// Hand-serializes one `SMSG_CHAR_ENUM` character block, rendered with its worn `equipment`.
///
/// The block is hand-serialized rather than built through the `wow_world_messages` `Character`
/// model because that model fixes the equipment array at 19 slots and hard-codes the 20th (first-bag)
/// block to zero, whereas `Player::BuildEnumData` emits 20 real blocks (`slot < BAG_START + 1`) — the
/// 20th carrying the first equipped-bag slot's display id and inventory type. Every other field keeps
/// the byte order the typed model produced. The guild id and (for a non-ghost Hunter/Warlock) the
/// active pet's model/level/family are carried on the [`Character`], filled by [`list_for_account`].
///
/// upstream: `Player::BuildEnumData` (`Player.cpp`).
///
/// The stored race, class, gender, area and map are written as the numbers the row holds. They
/// used to be validated against closed `Race`/`Class`/`Gender`/`Area`/`Map` enums first, which meant
/// a character standing in an area or on a map the enum did not name could not be listed AT ALL —
/// the whole character list failed. `Area` in particular is an `AreaTable.dbc` key with hundreds of
/// rows, and the client reads the field as a plain `u32`.
#[must_use]
pub fn enum_entry_bytes(
    character: &Character,
    equipment: [CharacterGear; ENUM_GEAR_SLOTS],
) -> Vec<u8> {
    let raw_guid = ObjectGuid::from_high_counter(HighGuid::Player, character.guid).raw();

    // upstream: `BuildEnumData` only renders the pet for a non-ghost Hunter/Warlock; otherwise the pet
    // block is zeroed even if a saved pet exists.
    let shows_pet = character.player_flags & PLAYER_FLAGS_GHOST == 0
        && matches!(character.class, CLASS_HUNTER | CLASS_WARLOCK);
    let (pet_display_id, pet_level, pet_family) = match character.pet.filter(|_| shows_pet) {
        Some(pet) => (pet.display_id, pet.level, pet.family),
        None => (0, 0, 0),
    };

    let mut body = Vec::with_capacity(8 + character.name.len() + 1 + 54 + ENUM_GEAR_SLOTS * 5);
    body.extend_from_slice(&raw_guid.to_le_bytes()); // guid: Guid (u64)
    body.extend_from_slice(character.name.as_bytes()); // name: CString
    body.push(0);
    body.push(character.race);
    body.push(character.class);
    body.push(character.gender);
    body.push(character.appearance.skin);
    body.push(character.appearance.face);
    body.push(character.appearance.hair_style);
    body.push(character.appearance.hair_color);
    body.push(character.appearance.facial_hair);
    body.push(character.level); // level: Level (u8)
    body.extend_from_slice(&character.position.zone.to_le_bytes()); // area: u32
    body.extend_from_slice(&character.position.map.to_le_bytes()); // map: u32
    body.extend_from_slice(&character.position.x.to_le_bytes());
    body.extend_from_slice(&character.position.y.to_le_bytes());
    body.extend_from_slice(&character.position.z.to_le_bytes());
    body.extend_from_slice(&character.guild_id.to_le_bytes()); // guild id: u32
    body.extend_from_slice(&character_flags(character).to_le_bytes()); // flags: u32
    body.push(u8::from(character.at_login_flags & AT_LOGIN_FIRST != 0)); // first_login: Bool
    body.extend_from_slice(&pet_display_id.to_le_bytes()); // pet display id
    body.extend_from_slice(&pet_level.to_le_bytes()); // pet level (Level32)
    body.extend_from_slice(&u32::from(pet_family).to_le_bytes()); // pet family (u32)

    // equipment: 20 blocks of (u32 display id, u8 inventory type) — 19 equipment slots + first bag.
    for gear in &equipment {
        body.extend_from_slice(&gear.equipment_display_id.to_le_bytes());
        body.push(gear.inventory_type);
    }
    body
}

/// Maps a character's stored flags to the `CHARACTER_FLAG_*` word the character list shows.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::BuildEnumData` (:1750-1760)
fn character_flags(character: &Character) -> u32 {
    let mut flags = 0;
    if character.player_flags & PLAYER_FLAGS_HIDE_HELM != 0 {
        flags |= character_flag::HIDE_HELM;
    }
    if character.player_flags & PLAYER_FLAGS_HIDE_CLOAK != 0 {
        flags |= character_flag::HIDE_CLOAK;
    }
    if character.player_flags & PLAYER_FLAGS_GHOST != 0 {
        flags |= character_flag::GHOST;
    }
    if character.at_login_flags & AT_LOGIN_RENAME != 0 {
        flags |= character_flag::RENAME;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row() -> CharacterRow {
        CharacterRow {
            guid: 7,
            name: "Thrall".to_owned(),
            race: 2,
            class: 7,
            gender: 0,
            skin: 5,
            face: 3,
            hair_style: 1,
            hair_color: 2,
            facial_hair: 4,
            level: 60,
            map: 1,
            zone: 14,
            position_x: -618.5,
            position_y: -4251.6,
            position_z: 38.7,
            orientation: 1.5,
            player_flags: 0,
            at_login_flags: 0x20,
            guild_id: None,
            pet_model_id: None,
            pet_level: None,
            pet_family: None,
        }
    }

    /// Both `AtLoginFlags` bits this crate spells are read by NUMBER off a stored column, and the
    /// `AT_LOGIN_FIRST` half is duplicated in `world_core::entities` (no crate edge joins them).
    /// Pin both values so a drift on either side is a failing test rather than a character that
    /// silently re-plays its intro cinematic or loses a pending rename.
    ///
    /// upstream: classic/src/game/Entities/Player.h `AtLoginFlags` (:498-508)
    #[test]
    fn the_first_login_bit_matches_the_upstream_enum() {
        // Arrange / Act / Assert
        assert_eq!(AT_LOGIN_FIRST, 0x20, "AT_LOGIN_FIRST");
        assert_eq!(AT_LOGIN_RENAME, 0x01, "AT_LOGIN_RENAME");
    }

    #[test]
    fn row_maps_into_the_wire_facing_model() {
        // Act
        let character = Character::try_from(sample_row()).expect("valid row");

        // Assert
        assert_eq!(character.guid, 7);
        assert_eq!(character.race, 2);
        assert_eq!(character.appearance.facial_hair, 4);
        assert_eq!(character.level, 60);
        assert_eq!(character.position.zone, 14);
        assert_eq!(character.at_login_flags, AT_LOGIN_FIRST);
    }

    #[test]
    fn enum_entry_emits_twenty_gear_blocks() {
        /// `INVTYPE_HEAD` / `INVTYPE_BAG`. upstream: `Entities/ItemPrototype.h` (:110, :127).
        const INVTYPE_HEAD: u8 = 1;
        const INVTYPE_BAG: u8 = 18;
        // Arrange: an orc shaman with a worn helm (slot 0) and a bag in the first bag slot (19).
        let character = Character::try_from(sample_row()).expect("valid row");
        let mut equipment = [CharacterGear::default(); ENUM_GEAR_SLOTS];
        let head = CharacterGear {
            equipment_display_id: 1234,
            inventory_type: INVTYPE_HEAD,
        };
        let bag = CharacterGear {
            equipment_display_id: 5678,
            inventory_type: INVTYPE_BAG,
        };
        if let Some(slot) = equipment.first_mut() {
            *slot = head;
        }
        if let Some(slot) = equipment.get_mut(19) {
            *slot = bag;
        }

        // Act
        let body = enum_entry_bytes(&character, equipment);

        // Assert: the block ends with 20 gear records (u32 + u8 = 5 bytes each), and the 20th carries
        // the first-bag slot — the divergence `BuildEnumData` fixes (cmangos emits 20, gtker zeroed it).
        let gear = body
            .get(body.len() - ENUM_GEAR_SLOTS * 5..)
            .expect("body holds the gear tail");
        assert_eq!(gear.len(), 100, "20 gear blocks of 5 bytes");
        // Build the expected gear tail and compare it as one slice (slot 0 = head, slot 19 = bag).
        let mut expected_gear: Vec<u8> = Vec::with_capacity(ENUM_GEAR_SLOTS * 5);
        for record in &equipment {
            expected_gear.extend_from_slice(&record.equipment_display_id.to_le_bytes());
            expected_gear.push(record.inventory_type);
        }
        assert_eq!(gear, expected_gear.as_slice());
    }

    /// Golden byte test pinning the full `SMSG_CHAR_ENUM` character-block layout (header order through
    /// the 20-block equipment tail) against `Player::BuildEnumData`.
    #[test]
    fn enum_entry_byte_layout_is_pinned() {
        // Arrange: a deterministic row with simple positions so the float bytes are exact.
        let row = CharacterRow {
            guid: 7,
            name: "Thrall".to_owned(),
            race: 2,  // Orc
            class: 7, // Shaman
            gender: 0,
            skin: 5,
            face: 3,
            hair_style: 1,
            hair_color: 2,
            facial_hair: 4,
            level: 60,
            map: 1,
            zone: 14,
            position_x: 1.0,
            position_y: 2.0,
            position_z: 3.0,
            orientation: 0.0,
            player_flags: 0,
            at_login_flags: 0x20,
            guild_id: None,
            pet_model_id: None,
            pet_level: None,
            pet_family: None,
        };
        let character = Character::try_from(row).expect("valid row");

        // Act
        let body = enum_entry_bytes(&character, [CharacterGear::default(); ENUM_GEAR_SLOTS]);

        // Assert: header fields, then 20 zeroed gear blocks (5 bytes each = 100 bytes).
        let mut expected: Vec<u8> = Vec::new();
        let raw_guid = ObjectGuid::from_high_counter(HighGuid::Player, 7).raw();
        expected.extend_from_slice(&raw_guid.to_le_bytes());
        expected.extend_from_slice(b"Thrall\0");
        expected.extend_from_slice(&[2, 7, 0, 5, 3, 1, 2, 4]); // race,class,gender,skin,face,hair,color,facial
        expected.push(60); // level
        expected.extend_from_slice(&14u32.to_le_bytes()); // area
        expected.extend_from_slice(&1u32.to_le_bytes()); // map
        expected.extend_from_slice(&1.0f32.to_le_bytes());
        expected.extend_from_slice(&2.0f32.to_le_bytes());
        expected.extend_from_slice(&3.0f32.to_le_bytes());
        expected.extend_from_slice(&0u32.to_le_bytes()); // guild id
        expected.extend_from_slice(&0u32.to_le_bytes()); // flags
        expected.push(1); // first login (AT_LOGIN_FIRST set)
        expected.extend_from_slice(&0u32.to_le_bytes()); // pet display id
        expected.extend_from_slice(&0u32.to_le_bytes()); // pet level
        expected.extend_from_slice(&0u32.to_le_bytes()); // pet family
        expected.extend_from_slice(&[0u8; ENUM_GEAR_SLOTS * 5]); // 20 empty gear blocks

        assert_eq!(body, expected);
    }

    #[test]
    fn out_of_range_byte_column_is_rejected_not_truncated() {
        // Arrange: a race value that cannot fit in the wire's u8.
        let row = CharacterRow {
            race: 300,
            ..sample_row()
        };

        // Act
        let result = Character::try_from(row);

        // Assert
        assert!(
            result.is_err(),
            "should error rather than silently truncate"
        );
    }

    /// A synthetic account id (valid `i32`) the live test owns, to avoid colliding with real data.
    const TEST_ACCOUNT_ID: u32 = 2_000_000_000;

    /// [`super::name_in_use`] runs against the live schema: no character is named with a digit
    /// (character names are letters only), so a digit name is never in use.
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn the_name_in_use_query_decodes_against_the_live_schema() -> Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        assert!(!super::name_in_use(&pool, "Nobody4242").await?);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose) + MANGOS_DATA_DIR"]
    async fn create_list_delete_roundtrip() -> Result<()> {
        // Arrange: connect in the `vanilla` schema and ensure the character tables exist.
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
            .execute(&pool)
            .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;

        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            % 100_000;
        let name = format!("Itest{suffix}");
        let start = starting_position(&pool, 1, 1)
            .await?
            .context("human warrior should have a starting position")?;

        let new = NewCharacter {
            account_id: TEST_ACCOUNT_ID,
            name: &name,
            race: 1,
            class: 1,
            gender: 0,
            appearance: Appearance {
                skin: 1,
                face: 2,
                hair_style: 3,
                hair_color: 4,
                facial_hair: 5,
            },
            start,
        };

        let dbc_dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dbc_dir).join("dbc")).expect("DBCs load");

        // Act: create, read it back, then prove the name is uniquely held (case-insensitively).
        let CreateOutcome::Created(guid) = create(&pool, &new, &[], &dbc, 1, 0, false).await?
        else {
            panic!("first create should succeed");
        };
        let listed = list_for_account(&pool, TEST_ACCOUNT_ID).await?;
        let duplicate = create(
            &pool,
            &NewCharacter {
                name: &name.to_uppercase(),
                ..new
            },
            &[],
            &dbc,
            1,
            0,
            false,
        )
        .await?;
        // Teardown, not a behaviour under test: a raw scoped delete of the row this test made.
        // Removing a character for real is `WorldHandle::delete_character`, which needs the world
        // registry and so cannot run from this crate's test.
        let deleted =
            sqlx::query("DELETE FROM vanilla.character WHERE guid = $1 AND account_id = $2")
                .bind(i32::try_from(guid).context("guid out of range")?)
                .bind(i32::try_from(TEST_ACCOUNT_ID).context("account id out of range")?)
                .execute(&pool)
                .await?
                .rows_affected()
                > 0;

        // Assert
        assert!(
            listed.iter().any(|c| c.guid == guid),
            "created character should be listed"
        );
        assert_eq!(
            duplicate,
            CreateOutcome::NameTaken,
            "the name should be uniquely held, case-insensitively"
        );
        assert!(deleted, "the account's own character should delete");
        assert!(
            list_for_account(&pool, TEST_ACCOUNT_ID).await?.is_empty(),
            "no characters should remain after delete"
        );
        Ok(())
    }

    /// A fresh hunter must start with a full quiver, loaded. The starting outfit names the item but
    /// not how many of it: the count is the template's `buycount` (200 for Rough Arrow), and the
    /// reference then runs a second pass that `SetAmmo`s the stack so the paperdoll ammo slot is
    /// filled before the character ever logs in. Granting one arrow with nothing loaded is what a
    /// level-1 hunter reported as being unable to fire their bow at all.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::Create` (`int32 count =
    /// iProto->BuyCount`, then the trailing `CanUseAmmo` / `SetAmmo` pass)
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose) + MANGOS_DATA_DIR"]
    async fn a_new_hunter_starts_with_a_full_quiver_loaded() -> Result<()> {
        // Arrange: a troll hunter, whose `CharStartOutfit` row carries a Worn Shortbow and a stack
        // of Rough Arrow (2512 — `buycount` 200, `stackable` 200, `inventorytype` 24 INVTYPE_AMMO).
        const ROUGH_ARROW: i32 = 2512;
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let dbc_dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dbc_dir).join("dbc")).expect("DBCs load");
        let (race, class, gender) = (8, 3, 0);
        let outfit = dbc.starting_outfit(race, class, gender);
        assert!(
            outfit.contains(&u32::try_from(ROUGH_ARROW).expect("a positive entry")),
            "the troll hunter outfit must name Rough Arrow, or this test proves nothing"
        );
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            % 100_000;
        let name = format!("Quiver{suffix}");
        let start = starting_position(&pool, race, class)
            .await?
            .context("troll hunter should have a starting position")?;

        // Act
        let CreateOutcome::Created(guid) = create(
            &pool,
            &NewCharacter {
                account_id: TEST_ACCOUNT_ID,
                name: &name,
                race,
                class,
                gender,
                appearance: Appearance {
                    skin: 0,
                    face: 0,
                    hair_style: 0,
                    hair_color: 0,
                    facial_hair: 0,
                },
                start,
            },
            &outfit,
            &dbc,
            1,
            0,
            false,
        )
        .await?
        else {
            panic!("the hunter should be created");
        };
        let guid = i32::try_from(guid).context("guid out of range")?;
        let arrows = sqlx::query_scalar::<_, i32>(
            "SELECT stack_count FROM vanilla.item_instance WHERE owner_guid = $1 AND entry = $2",
        )
        .bind(guid)
        .bind(ROUGH_ARROW)
        .fetch_all(&pool)
        .await?;
        let loaded =
            sqlx::query_scalar::<_, i32>("SELECT ammo_id FROM vanilla.character WHERE guid = $1")
                .bind(guid)
                .fetch_one(&pool)
                .await?;
        // Teardown: the item rows cascade off the character row.
        sqlx::query("DELETE FROM vanilla.character WHERE guid = $1")
            .bind(guid)
            .execute(&pool)
            .await?;

        // Assert
        assert_eq!(
            arrows.iter().sum::<i32>(),
            200,
            "a starting quiver is the template's buycount (200), not one arrow"
        );
        assert_eq!(
            loaded, ROUGH_ARROW,
            "the arrows must be loaded into the ammo slot at creation"
        );
        Ok(())
    }
}
