//! Every 1.12.1 opcode number the server writes by hand, in one table.
//!
//! A number is a pure `u16`, so it belongs below the game layer: `wire` sits under `world-core`
//! in the dependency graph, and a fact that lives in exactly one place cannot disagree with
//! itself. Before this module the same opcode was re-declared function-locally all over
//! `world-core` — `SMSG_DURABILITY_DAMAGE_DEATH` four times, `SMSG_CLEAR_COOLDOWN` three — which
//! is how a same-name/different-value pair (`CMSG_GROUP_UNINVITE` is `0x075`, its SMSG twin
//! `0x077`) turns into a silently wrong packet instead of a compile error.
//!
//! Every constant here was read BY NUMBER from `classic/src/game/Server/Opcodes.h` (the line is
//! cited per constant) and cross-witnessed against the `/*0xNNN*/` ordinal column of
//! `Opcodes.cpp`'s `opcodeTable`, which lists all 824 entries in numeric order. The two agree on
//! every symbol in this file.
//!
//! The table is kept in ascending numeric order — the order `Opcodes.h` declares them in — so a
//! new constant lands next to its neighbours and a misfiled number is visible on sight. The tests
//! at the bottom hold that order and the uniqueness of every number.
//!
//! Only numbers live here. A body builder belongs in `wire` too **if** it takes scalars and
//! `ObjectGuid`s; one that needs a `Player`, `Creature` or `PartyStats` stays in `world-core`,
//! because moving it would invert the dependency.
//!
//! upstream: classic/src/game/Server/Opcodes.h `Opcodes`, classic/src/game/Server/Opcodes.cpp
//! `opcodeTable`.

/// An opcode the **server** may write: every `SMSG_*` in this table, plus the `MSG_*` opcodes
/// (which travel both ways, so the server writes them too). `CMSG_*` deliberately is **not** one —
/// it stays a bare `u16`, so it cannot be handed to a send.
///
/// This exists to make the table's own warning enforceable. From the module doc: a same-name /
/// different-value pair "turns into a silently wrong packet instead of a compile error"
/// (`CMSG_GROUP_UNINVITE` is `0x075`, its `SMSG_` twin `0x077`). A send taking a bare `u16` accepts
/// either one, and accepts any other `u16` in scope — including a different argument transposed
/// into the opcode slot. Taking a `ServerOpcode` makes all of that a compile error while leaving
/// call sites reading exactly as the C++ does (`wire::SMSG_MONSTER_MOVE`), because the constants
/// themselves carry the type.
///
/// `PartialEq<u16>` is implemented so the oracle assertions below still read
/// `assert_eq!(SMSG_X, 0x00A9)`. Comparing is safe; it is *constructing* one that is restricted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServerOpcode(u16);

impl ServerOpcode {
    /// Names an opcode number as server-writable. `const` so the table below stays a table.
    #[must_use]
    pub const fn new(opcode: u16) -> Self {
        Self(opcode)
    }

    /// The number, for the wire header.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl From<ServerOpcode> for u16 {
    fn from(opcode: ServerOpcode) -> Self {
        opcode.0
    }
}

impl From<ServerOpcode> for u32 {
    fn from(opcode: ServerOpcode) -> Self {
        Self::from(opcode.0)
    }
}

impl PartialEq<u16> for ServerOpcode {
    fn eq(&self, other: &u16) -> bool {
        self.0 == *other
    }
}

impl PartialEq<ServerOpcode> for u16 {
    fn eq(&self, other: &ServerOpcode) -> bool {
        *self == other.0
    }
}

impl std::fmt::Display for ServerOpcode {
    /// `0x00DD` — the form the opcode tables and the C++ headers print.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#06X}", self.0)
    }
}

/// An opcode the **client** writes. The counterpart of [`ServerOpcode`], and deliberately a
/// separate type: the two spaces overlap numerically but never semantically, and mixing them is
/// the exact defect the module doc warns about (`CMSG_GROUP_UNINVITE` `0x075` vs its `SMSG_` twin
/// `0x077`). A `ClientOpcode` cannot be handed to a send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientOpcode(u16);

impl ClientOpcode {
    /// Names an opcode number as client-written. `const` so the table stays a table.
    #[must_use]
    pub const fn new(opcode: u16) -> Self {
        Self(opcode)
    }

    /// The number, as it arrives in the frame header.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl From<ClientOpcode> for u16 {
    fn from(opcode: ClientOpcode) -> Self {
        opcode.0
    }
}

impl From<ClientOpcode> for u32 {
    fn from(opcode: ClientOpcode) -> Self {
        Self::from(opcode.0)
    }
}

impl PartialEq<u16> for ClientOpcode {
    fn eq(&self, other: &u16) -> bool {
        self.0 == *other
    }
}

impl PartialEq<ClientOpcode> for u16 {
    fn eq(&self, other: &ClientOpcode) -> bool {
        *self == other.0
    }
}

impl std::fmt::Display for ClientOpcode {
    /// `0x0274` — the form the opcode tables and the C++ headers print.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#06X}", self.0)
    }
}

/// `SMSG_CHAR_CREATE` opcode (a single result byte). Hand-serialized so the `CHAR_NAME_*` error
/// path can carry its exact 1.12 byte (the typed `WorldResult` shifts those, see [`NameError`]).
/// upstream: classic/src/game/Server/Opcodes.h:96 (`0x3A`).
/// `CMSG_WORLD_TELEPORT` — the client console's `worldport` command. `u32` time + `u32` map + four `f32`s.
/// upstream: classic/src/game/Server/Opcodes.h:46 (`0x008`).
pub const CMSG_WORLD_TELEPORT: ClientOpcode = ClientOpcode::new(0x0008);

/// `CMSG_CHAR_CREATE` — C-string name + nine bytes: race, class, gender, skin, face, hair style, hair colour, facial hair, outfit id.
/// upstream: classic/src/game/Server/Opcodes.h:92 (`0x036`).
pub const CMSG_CHAR_CREATE: ClientOpcode = ClientOpcode::new(0x0036);

pub const SMSG_CHAR_CREATE: ServerOpcode = ServerOpcode::new(0x003A);

/// `SMSG_CHAR_ENUM` opcode. The packet is hand-serialized: `Player::BuildEnumData` emits 20 gear
/// blocks per character (19 equipment slots + the first equipped-bag slot), but the typed crate's
/// `Character` model fixes the equipment array at 19 and hard-codes the 20th block to zero.
/// upstream: classic/src/game/Server/Opcodes.h:97 (`0x3B`).
/// `CMSG_CHAR_ENUM` — the character list request. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:93 (`0x037`).
pub const CMSG_CHAR_ENUM: ClientOpcode = ClientOpcode::new(0x0037);

pub const SMSG_CHAR_ENUM: ServerOpcode = ServerOpcode::new(0x003B);

/// `SMSG_CHAR_DELETE` opcode (a single result byte).
/// upstream: classic/src/game/Server/Opcodes.h:98 (`0x3C`).
/// `CMSG_CHAR_DELETE` — `u64` FULL guid of the character to delete.
/// upstream: classic/src/game/Server/Opcodes.h:94 (`0x038`).
pub const CMSG_CHAR_DELETE: ClientOpcode = ClientOpcode::new(0x0038);

pub const SMSG_CHAR_DELETE: ServerOpcode = ServerOpcode::new(0x003C);

/// `SMSG_NEW_WORLD` — the far teleport completed; the client starts loading the destination map.
/// upstream: classic/src/game/Server/Opcodes.h:100 (`0x03E`).
/// `CMSG_PLAYER_LOGIN` — `u64` FULL guid of the character entering the world.
/// upstream: classic/src/game/Server/Opcodes.h:99 (`0x03D`).
pub const CMSG_PLAYER_LOGIN: ClientOpcode = ClientOpcode::new(0x003D);

pub const SMSG_NEW_WORLD: ServerOpcode = ServerOpcode::new(0x003E);

/// `SMSG_TRANSFER_PENDING` — put the loading screen up; a far teleport is starting.
/// upstream: classic/src/game/Server/Opcodes.h:101 (`0x03F`).
pub const SMSG_TRANSFER_PENDING: ServerOpcode = ServerOpcode::new(0x003F);

/// `SMSG_TRANSFER_ABORTED`.
/// upstream: classic/src/game/Server/Opcodes.h:102 (`0x040`).
pub const SMSG_TRANSFER_ABORTED: ServerOpcode = ServerOpcode::new(0x0040);

/// `SMSG_CHARACTER_LOGIN_FAILED` (body: `u8` `CharLoginFailReasons`): the character select's
/// refusal of a `CMSG_PLAYER_LOGIN` — a second login on a session already in the world, or a
/// character the account cannot load.
/// upstream: classic/src/game/Server/Opcodes.h:103 (`0x041`) — `WorldSession::HandlePlayerLoginOpcode`
/// / `WorldSession::HandlePlayerLogin`.
pub const SMSG_CHARACTER_LOGIN_FAILED: ServerOpcode = ServerOpcode::new(0x0041);

/// `SMSG_LOGIN_SETTIMESPEED`.
/// upstream: classic/src/game/Server/Opcodes.h:104 (`0x042`).
pub const SMSG_LOGIN_SETTIMESPEED: ServerOpcode = ServerOpcode::new(0x0042);

/// `CMSG_LOGOUT_REQUEST` (empty body) — `/camp` or the character-select logout button.
/// upstream: classic/src/game/Server/Opcodes.h:113 (`0x4B`).
/// `CMSG_PLAYER_LOGOUT` — "I am leaving". EMPTY body, and the reference's whole handler is a `DEBUG_LOG` — the logout itself is driven by [`CMSG_LOGOUT_REQUEST`].
/// upstream: classic/src/game/Server/Opcodes.h:112 (`0x04A`).
pub const CMSG_PLAYER_LOGOUT: ClientOpcode = ClientOpcode::new(0x004A);

pub const CMSG_LOGOUT_REQUEST: ClientOpcode = ClientOpcode::new(0x004B);

/// `SMSG_LOGOUT_RESPONSE` — `uint32 result, uint8 speed`. See [`crate::server::session`].
/// upstream: classic/src/game/Server/Opcodes.h:114 (`0x4C`).
pub const SMSG_LOGOUT_RESPONSE: ServerOpcode = ServerOpcode::new(0x004C);

/// `SMSG_LOGOUT_COMPLETE` (empty body). See [`crate::server::session`].
/// upstream: classic/src/game/Server/Opcodes.h:115 (`0x4D`).
pub const SMSG_LOGOUT_COMPLETE: ServerOpcode = ServerOpcode::new(0x004D);

/// `CMSG_LOGOUT_CANCEL` (empty body) — cancels a pending 20 s logout countdown.
/// upstream: classic/src/game/Server/Opcodes.h:116 (`0x4E`).
pub const CMSG_LOGOUT_CANCEL: ClientOpcode = ClientOpcode::new(0x004E);

/// `SMSG_LOGOUT_CANCEL_ACK` (empty body). Hand-sent — the typed crate obfuscates its name.
/// upstream: classic/src/game/Server/Opcodes.h:117 (`0x4F`).
pub const SMSG_LOGOUT_CANCEL_ACK: ServerOpcode = ServerOpcode::new(0x004F);

/// `CMSG_NAME_QUERY` — asks for a character's name, race/gender/class. See [`SMSG_NAME_QUERY_RESPONSE`].
/// upstream: classic/src/game/Server/Opcodes.h:118 (`0x50`).
pub const CMSG_NAME_QUERY: ClientOpcode = ClientOpcode::new(0x0050);

/// The `SMSG_NAME_QUERY_RESPONSE` opcode. The packet is hand-serialized: the 1.12 wire carries
/// race/gender/class as plain `uint32`s that upstream leaves at `0` for a blank-name row, and the
/// typed crate models them as `Race`/`Gender`/`Class` enums, none of which has a `0` discriminant.
///
/// upstream: classic/src/game/Server/Opcodes.h:119 (`0x51`).
pub const SMSG_NAME_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x0051);

/// `CMSG_PET_NAME_QUERY` — `u32 pet_number` + `u64 pet guid`. See [`crate::server::pet`].
/// upstream: classic/src/game/Server/Opcodes.h:120 (`0x52`).
pub const CMSG_PET_NAME_QUERY: ClientOpcode = ClientOpcode::new(0x0052);

/// `SMSG_PET_NAME_QUERY_RESPONSE` — `u32 pet_number`, cstring name, `u32` name timestamp. See
/// [`crate::server::pet`].
/// upstream: classic/src/game/Server/Opcodes.h:121 (`0x53`).
pub const SMSG_PET_NAME_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x0053);

/// `CMSG_GUILD_QUERY` — `u32 guild_id`. See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:122 (`0x54`).
pub const CMSG_GUILD_QUERY: ClientOpcode = ClientOpcode::new(0x0054);

/// `SMSG_GUILD_QUERY_RESPONSE` — a guild's name, its ten rank names, and its emblem. See
/// [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:123 (`0x55`).
pub const SMSG_GUILD_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x0055);

/// `SMSG_ITEM_QUERY_SINGLE_RESPONSE` opcode. Hand-serialized so the class/subclass field can use
/// our complete [`wire::item_class::ItemClassAndSubClass`] instead of the dependency's partial enum.
/// upstream: classic/src/game/Server/Opcodes.h:126 (`0x58`).
/// `CMSG_ITEM_QUERY_SINGLE` — `u32` item entry + a `u64` guid the reference `read_skip`s.
/// upstream: classic/src/game/Server/Opcodes.h:124 (`0x056`).
pub const CMSG_ITEM_QUERY_SINGLE: ClientOpcode = ClientOpcode::new(0x0056);

pub const SMSG_ITEM_QUERY_SINGLE_RESPONSE: ServerOpcode = ServerOpcode::new(0x0058);

/// The `SMSG_PAGE_TEXT_QUERY_RESPONSE` opcode.
/// upstream: classic/src/game/Server/Opcodes.h:129 (`0x5B`).
pub const SMSG_PAGE_TEXT_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x005B);

/// `CMSG_QUEST_QUERY` — the client wants a quest template it has not cached.
/// upstream: classic/src/game/Server/Opcodes.h:130 (`0x05C`).
pub const CMSG_QUEST_QUERY: ClientOpcode = ClientOpcode::new(0x005C);

/// `SMSG_QUEST_QUERY_RESPONSE`.
/// upstream: classic/src/game/Server/Opcodes.h:131 (`0x5D`).
pub const SMSG_QUEST_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x005D);

/// `CMSG_GAMEOBJECT_QUERY` — the client wants a gameobject template it has not cached.
/// upstream: classic/src/game/Server/Opcodes.h:132 (`0x05E`).
pub const CMSG_GAMEOBJECT_QUERY: ClientOpcode = ClientOpcode::new(0x005E);

/// The `SMSG_GAMEOBJECT_QUERY_RESPONSE` opcode. The packet is hand-serialized: the typed crate's
/// vanilla struct carries 6 raw data words where the 1.12 wire has 24 (plus the icon-name string).
/// upstream: classic/src/game/Server/Opcodes.h:133 (`0x5F`).
pub const SMSG_GAMEOBJECT_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x005F);

/// `CMSG_CREATURE_QUERY` — `u32 entry` + `u64` asking guid (read but never checked — the reference
/// answers by entry alone). See [`crate::server::creature_query`].
/// upstream: classic/src/game/Server/Opcodes.h:134 (`0x60`).
pub const CMSG_CREATURE_QUERY: ClientOpcode = ClientOpcode::new(0x0060);

/// `SMSG_CREATURE_QUERY_RESPONSE`. Hand-serialized: the reference writes `creature_family` and
/// `creature_type` as plain `uint32`s with no validation, and the typed crate's `CreatureFamily`
/// silently clamps any id it does not recognize to `None` (`0`). See
/// [`crate::server::creature_query`].
/// upstream: classic/src/game/Server/Opcodes.h:135 (`0x61`).
pub const SMSG_CREATURE_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x0061);

/// `CMSG_WHO` — a `/who` query. See [`crate::server::social`].
/// upstream: classic/src/game/Server/Opcodes.h:136 (`0x062`).
pub const CMSG_WHO: ClientOpcode = ClientOpcode::new(0x0062);

/// `SMSG_WHO`.
/// upstream: classic/src/game/Server/Opcodes.h:137 (`0x063`).
pub const SMSG_WHO: ServerOpcode = ServerOpcode::new(0x0063);

/// `CMSG_FRIEND_LIST` — asks for the caller's own friend list. Empty body.
/// upstream: classic/src/game/Server/Opcodes.h:140 (`0x066`).
/// `CMSG_WHOIS` — `/whois`, admin only. One C-string: the character name.
/// upstream: classic/src/game/Server/Opcodes.h:138 (`0x064`).
pub const CMSG_WHOIS: ClientOpcode = ClientOpcode::new(0x0064);

/// `SMSG_WHOIS` — the admin account lookup. One C-string.
/// upstream: classic/src/game/Server/Opcodes.h:139 (`0x065`).
pub const SMSG_WHOIS: ServerOpcode = ServerOpcode::new(0x0065);

pub const CMSG_FRIEND_LIST: ClientOpcode = ClientOpcode::new(0x0066);

/// `SMSG_FRIEND_LIST` — see [`crate::server::social`].
/// upstream: classic/src/game/Server/Opcodes.h:141 (`0x067`).
pub const SMSG_FRIEND_LIST: ServerOpcode = ServerOpcode::new(0x0067);

/// `SMSG_FRIEND_STATUS`.
/// upstream: classic/src/game/Server/Opcodes.h:142 (`0x068`).
pub const SMSG_FRIEND_STATUS: ServerOpcode = ServerOpcode::new(0x0068);

/// `CMSG_ADD_FRIEND` — befriends the named character.
/// upstream: classic/src/game/Server/Opcodes.h:143 (`0x069`).
pub const CMSG_ADD_FRIEND: ClientOpcode = ClientOpcode::new(0x0069);

/// `CMSG_DEL_FRIEND` — removes the friend with this guid.
/// upstream: classic/src/game/Server/Opcodes.h:144 (`0x06A`).
pub const CMSG_DEL_FRIEND: ClientOpcode = ClientOpcode::new(0x006A);

/// `SMSG_IGNORE_LIST` — see [`crate::server::social`].
/// upstream: classic/src/game/Server/Opcodes.h:145 (`0x06B`).
pub const SMSG_IGNORE_LIST: ServerOpcode = ServerOpcode::new(0x006B);

/// `CMSG_ADD_IGNORE` — ignores the named character.
/// upstream: classic/src/game/Server/Opcodes.h:146 (`0x06C`).
pub const CMSG_ADD_IGNORE: ClientOpcode = ClientOpcode::new(0x006C);

/// `CMSG_DEL_IGNORE` — stops ignoring the contact with this guid.
/// upstream: classic/src/game/Server/Opcodes.h:147 (`0x06D`).
pub const CMSG_DEL_IGNORE: ClientOpcode = ClientOpcode::new(0x006D);

/// `CMSG_GROUP_INVITE` — cstring target name. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:148 (`0x06E`).
pub const CMSG_GROUP_INVITE: ClientOpcode = ClientOpcode::new(0x006E);

/// `SMSG_GROUP_INVITE` — cstring INVITER name (the popup on the invitee's screen). See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:149 (`0x06F`).
pub const SMSG_GROUP_INVITE: ServerOpcode = ServerOpcode::new(0x006F);

/// `CMSG_GROUP_ACCEPT` — empty body; joins the offered group. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:152 (`0x072`).
pub const CMSG_GROUP_ACCEPT: ClientOpcode = ClientOpcode::new(0x0072);

/// `CMSG_GROUP_DECLINE` — empty body; refuses the offer. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:153 (`0x073`).
pub const CMSG_GROUP_DECLINE: ClientOpcode = ClientOpcode::new(0x0073);

/// `SMSG_GROUP_DECLINE` — cstring decliner name, sent to the leader alone. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:154 (`0x074`).
pub const SMSG_GROUP_DECLINE: ServerOpcode = ServerOpcode::new(0x0074);

/// `CMSG_GROUP_UNINVITE` — cstring member name. **Not** its `SMSG_` twin (`0x077`, empty body). See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:155 (`0x075`).
pub const CMSG_GROUP_UNINVITE: ClientOpcode = ClientOpcode::new(0x0075);

/// `CMSG_GROUP_UNINVITE_GUID` — `u64` member guid (the raid-frame right-click kick). See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:156 (`0x076`).
pub const CMSG_GROUP_UNINVITE_GUID: ClientOpcode = ClientOpcode::new(0x0076);

/// `SMSG_GROUP_UNINVITE` (empty body): "you have been removed from the group" — what a KICKED
/// member is told, as distinct from `SMSG_GROUP_DESTROYED` (`0x07C`), which says the group itself
/// is gone.
///
/// **The same-name/different-value trap this module exists for**: the inbound `CMSG_GROUP_UNINVITE`
/// is `0x075` (Opcodes.h:155), two below its SMSG twin.
/// upstream: classic/src/game/Server/Opcodes.h:157 (`0x077`) — `Group::RemoveMember` (`GROUP_KICK`).
pub const SMSG_GROUP_UNINVITE: ServerOpcode = ServerOpcode::new(0x0077);

/// `CMSG_GROUP_SET_LEADER` — `u64` new leader guid. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:158 (`0x078`).
pub const CMSG_GROUP_SET_LEADER: ClientOpcode = ClientOpcode::new(0x0078);

/// `SMSG_GROUP_SET_LEADER` — cstring new leader NAME (never a guid). See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:159 (`0x079`).
pub const SMSG_GROUP_SET_LEADER: ServerOpcode = ServerOpcode::new(0x0079);

/// `CMSG_LOOT_METHOD` — `u32` method + `u64` master + `u32` threshold, all raw. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:160 (`0x07A`).
pub const CMSG_LOOT_METHOD: ClientOpcode = ClientOpcode::new(0x007A);

/// `CMSG_GROUP_DISBAND` — empty body; leaves the group (dissolving it if too few remain). See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:161 (`0x07B`).
pub const CMSG_GROUP_DISBAND: ClientOpcode = ClientOpcode::new(0x007B);

/// `SMSG_GROUP_LIST` — the roster packet is hand-serialized (the typed crate has no vanilla
/// variant), so the world registry needs its number for the raw send lane.
/// upstream: classic/src/game/Server/Opcodes.h:163 (`0x07D`).
pub const SMSG_GROUP_LIST: ServerOpcode = ServerOpcode::new(0x007D);

/// `SMSG_PARTY_MEMBER_STATS` — the out-of-range party-frame stats packet (also hand-serialized).
/// upstream: classic/src/game/Server/Opcodes.h:164 (`0x07E`).
pub const SMSG_PARTY_MEMBER_STATS: ServerOpcode = ServerOpcode::new(0x007E);

/// `SMSG_PARTY_COMMAND_RESULT` — `u32` operation + cstring member + `u32` result. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:165 (`0x07F`).
pub const SMSG_PARTY_COMMAND_RESULT: ServerOpcode = ServerOpcode::new(0x007F);

/// `CMSG_GUILD_CREATE` — cstring guild name. See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:167 (`0x081`).
pub const CMSG_GUILD_CREATE: ClientOpcode = ClientOpcode::new(0x0081);

/// `CMSG_GUILD_INVITE` — cstring target character name. See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:168 (`0x082`).
pub const CMSG_GUILD_INVITE: ClientOpcode = ClientOpcode::new(0x0082);

/// `SMSG_GUILD_INVITE` — cstring inviter name + cstring guild name. See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:169 (`0x083`).
pub const SMSG_GUILD_INVITE: ServerOpcode = ServerOpcode::new(0x0083);

/// `CMSG_GUILD_ACCEPT` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:170 (`0x084`).
pub const CMSG_GUILD_ACCEPT: ClientOpcode = ClientOpcode::new(0x0084);

/// `CMSG_GUILD_DECLINE` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:171 (`0x085`).
pub const CMSG_GUILD_DECLINE: ClientOpcode = ClientOpcode::new(0x0085);

/// `SMSG_GUILD_DECLINE` — vanilla has no typed variant (only TBC+), so the decline notice is
/// hand-serialized through the raw send lane.
/// upstream: classic/src/game/Server/Opcodes.h:172 (`0x086`).
pub const SMSG_GUILD_DECLINE: ServerOpcode = ServerOpcode::new(0x0086);

/// `CMSG_GUILD_INFO` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:173 (`0x087`).
pub const CMSG_GUILD_INFO: ClientOpcode = ClientOpcode::new(0x0087);

/// `SMSG_GUILD_INFO` — cstring name + 5 `u32` (created day/month/year, member count, account
/// count). See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:174 (`0x088`).
pub const SMSG_GUILD_INFO: ServerOpcode = ServerOpcode::new(0x0088);

/// `CMSG_GUILD_ROSTER` — empty body; asks for the full member list. See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:175 (`0x089`).
pub const CMSG_GUILD_ROSTER: ClientOpcode = ClientOpcode::new(0x0089);

/// `SMSG_GUILD_ROSTER` — the full member roster. See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:176 (`0x08A`).
pub const SMSG_GUILD_ROSTER: ServerOpcode = ServerOpcode::new(0x008A);

/// `CMSG_GUILD_PROMOTE` — cstring target character name.
/// upstream: classic/src/game/Server/Opcodes.h:177 (`0x08B`).
pub const CMSG_GUILD_PROMOTE: ClientOpcode = ClientOpcode::new(0x008B);

/// `CMSG_GUILD_DEMOTE` — cstring target character name.
/// upstream: classic/src/game/Server/Opcodes.h:178 (`0x08C`).
pub const CMSG_GUILD_DEMOTE: ClientOpcode = ClientOpcode::new(0x008C);

/// `CMSG_GUILD_LEAVE` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:179 (`0x08D`).
pub const CMSG_GUILD_LEAVE: ClientOpcode = ClientOpcode::new(0x008D);

/// `CMSG_GUILD_REMOVE` — cstring target character name.
/// upstream: classic/src/game/Server/Opcodes.h:180 (`0x08E`).
pub const CMSG_GUILD_REMOVE: ClientOpcode = ClientOpcode::new(0x008E);

/// `CMSG_GUILD_DISBAND` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:181 (`0x08F`).
pub const CMSG_GUILD_DISBAND: ClientOpcode = ClientOpcode::new(0x008F);

/// `CMSG_GUILD_LEADER` — cstring new leader name.
/// upstream: classic/src/game/Server/Opcodes.h:182 (`0x090`).
pub const CMSG_GUILD_LEADER: ClientOpcode = ClientOpcode::new(0x0090);

/// `CMSG_GUILD_MOTD` — cstring MOTD, **but the reference also accepts a fully empty body** (to
/// clear the MOTD) where the typed crate's model requires at least the null terminator
/// (`!(1..=256).contains(&body_size)`). See [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:183 (`0x091`) —
/// `WorldSession::HandleGuildMOTDOpcode`: `if (!recvPacket.empty()) recvPacket >> MOTD; else
/// MOTD.clear();`
pub const CMSG_GUILD_MOTD: ClientOpcode = ClientOpcode::new(0x0091);

/// `SMSG_GUILD_EVENT`. Vanilla appends the acting player's guid for the join / leave / sign-on /
/// sign-off events, which the typed crate's model omits, so the event is hand-serialized on the
/// raw send lane.
/// upstream: classic/src/game/Server/Opcodes.h:184 (`0x092`).
pub const SMSG_GUILD_EVENT: ServerOpcode = ServerOpcode::new(0x0092);

/// `SMSG_GUILD_COMMAND_RESULT` — `u32` command + cstring + `u32` result. See
/// [`crate::server::guild`].
/// upstream: classic/src/game/Server/Opcodes.h:185 (`0x093`).
pub const SMSG_GUILD_COMMAND_RESULT: ServerOpcode = ServerOpcode::new(0x0093);

/// `CMSG_JOIN_CHANNEL` — cstring channel name + cstring password. See [`crate::server::channel`].
/// upstream: classic/src/game/Server/Opcodes.h:189 (`0x097`).
/// `CMSG_MESSAGECHAT` — `u32` type + `u32` language + a tail chosen by the type.
/// upstream: classic/src/game/Server/Opcodes.h:187 (`0x095`).
pub const CMSG_MESSAGECHAT: ClientOpcode = ClientOpcode::new(0x0095);

/// `SMSG_MESSAGECHAT` — `u8` type + `u32` language + a middle chosen by the type + the counted
/// message + `u8` tag. See [`crate::server::chat`] for the five middles.
/// upstream: classic/src/game/Server/Opcodes.h:188 (`0x096`).
pub const SMSG_MESSAGECHAT: ServerOpcode = ServerOpcode::new(0x0096);

pub const CMSG_JOIN_CHANNEL: ClientOpcode = ClientOpcode::new(0x0097);

/// `CMSG_LEAVE_CHANNEL` — cstring channel name.
/// upstream: classic/src/game/Server/Opcodes.h:190 (`0x098`).
pub const CMSG_LEAVE_CHANNEL: ClientOpcode = ClientOpcode::new(0x0098);

/// `SMSG_CHANNEL_NOTIFY`.
/// upstream: classic/src/game/Server/Opcodes.h:191 (`0x099`).
pub const SMSG_CHANNEL_NOTIFY: ServerOpcode = ServerOpcode::new(0x0099);

/// `CMSG_CHANNEL_LIST` — cstring channel name.
/// upstream: classic/src/game/Server/Opcodes.h:192 (`0x09A`).
pub const CMSG_CHANNEL_LIST: ClientOpcode = ClientOpcode::new(0x009A);

/// `CMSG_CHANNEL_PASSWORD` — cstring channel name + cstring new password.
/// upstream: classic/src/game/Server/Opcodes.h:194 (`0x09C`).
/// `SMSG_CHANNEL_LIST` — C-string name + `u8` channel flags + `u32` count + count x (`u64` guid + `u8` member flags).
/// upstream: classic/src/game/Server/Opcodes.h:193 (`0x09B`).
pub const SMSG_CHANNEL_LIST: ServerOpcode = ServerOpcode::new(0x009B);

pub const CMSG_CHANNEL_PASSWORD: ClientOpcode = ClientOpcode::new(0x009C);

/// `CMSG_CHANNEL_SET_OWNER` — cstring channel name + cstring new owner.
/// upstream: classic/src/game/Server/Opcodes.h:195 (`0x09D`).
pub const CMSG_CHANNEL_SET_OWNER: ClientOpcode = ClientOpcode::new(0x009D);

/// `CMSG_CHANNEL_OWNER` — cstring channel name.
/// upstream: classic/src/game/Server/Opcodes.h:196 (`0x09E`).
pub const CMSG_CHANNEL_OWNER: ClientOpcode = ClientOpcode::new(0x009E);

/// `CMSG_CHANNEL_MODERATOR` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:197 (`0x09F`).
pub const CMSG_CHANNEL_MODERATOR: ClientOpcode = ClientOpcode::new(0x009F);

/// `CMSG_CHANNEL_UNMODERATOR` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:198 (`0x0A0`).
pub const CMSG_CHANNEL_UNMODERATOR: ClientOpcode = ClientOpcode::new(0x00A0);

/// `CMSG_CHANNEL_MUTE` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:199 (`0x0A1`).
pub const CMSG_CHANNEL_MUTE: ClientOpcode = ClientOpcode::new(0x00A1);

/// `CMSG_CHANNEL_UNMUTE` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:200 (`0x0A2`).
pub const CMSG_CHANNEL_UNMUTE: ClientOpcode = ClientOpcode::new(0x00A2);

/// `CMSG_CHANNEL_INVITE` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:201 (`0x0A3`).
pub const CMSG_CHANNEL_INVITE: ClientOpcode = ClientOpcode::new(0x00A3);

/// `CMSG_CHANNEL_KICK` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:202 (`0x0A4`).
pub const CMSG_CHANNEL_KICK: ClientOpcode = ClientOpcode::new(0x00A4);

/// `CMSG_CHANNEL_BAN` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:203 (`0x0A5`).
pub const CMSG_CHANNEL_BAN: ClientOpcode = ClientOpcode::new(0x00A5);

/// `CMSG_CHANNEL_UNBAN` — cstring channel name + cstring target name.
/// upstream: classic/src/game/Server/Opcodes.h:204 (`0x0A6`).
pub const CMSG_CHANNEL_UNBAN: ClientOpcode = ClientOpcode::new(0x00A6);

/// `CMSG_CHANNEL_ANNOUNCEMENTS` — cstring channel name.
/// upstream: classic/src/game/Server/Opcodes.h:205 (`0x0A7`).
pub const CMSG_CHANNEL_ANNOUNCEMENTS: ClientOpcode = ClientOpcode::new(0x00A7);

/// `CMSG_CHANNEL_MODERATE` — cstring channel name.
/// upstream: classic/src/game/Server/Opcodes.h:206 (`0x0A8`).
pub const CMSG_CHANNEL_MODERATE: ClientOpcode = ClientOpcode::new(0x00A8);

/// `SMSG_UPDATE_OBJECT`.
/// upstream: classic/src/game/Server/Opcodes.h:207 (`0x0A9`).
pub const SMSG_UPDATE_OBJECT: ServerOpcode = ServerOpcode::new(0x00A9);

/// `CMSG_USE_ITEM` — `u8` bag + `u8` slot + `u8` spell index + a `SpellCastTargets` block. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:209 (`0x0AB`).
/// `SMSG_DESTROY_OBJECT` — one object left this observer's view. `u64` FULL guid.
/// upstream: classic/src/game/Server/Opcodes.h:208 (`0x0AA`).
pub const SMSG_DESTROY_OBJECT: ServerOpcode = ServerOpcode::new(0x00AA);

pub const CMSG_USE_ITEM: ClientOpcode = ClientOpcode::new(0x00AB);

/// `CMSG_OPEN_ITEM` — `u8` bag + `u8` slot. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:210 (`0x0AC`).
pub const CMSG_OPEN_ITEM: ClientOpcode = ClientOpcode::new(0x00AC);

/// `SMSG_READ_ITEM_OK`.
/// upstream: classic/src/game/Server/Opcodes.h:212 (`0x0AE`).
/// `CMSG_READ_ITEM` — `u8` bag + `u8` slot.
/// upstream: classic/src/game/Server/Opcodes.h:211 (`0x0AD`).
pub const CMSG_READ_ITEM: ClientOpcode = ClientOpcode::new(0x00AD);

pub const SMSG_READ_ITEM_OK: ServerOpcode = ServerOpcode::new(0x00AE);

/// `SMSG_READ_ITEM_FAILED`.
/// upstream: classic/src/game/Server/Opcodes.h:213 (`0x0AF`).
pub const SMSG_READ_ITEM_FAILED: ServerOpcode = ServerOpcode::new(0x00AF);

/// `SMSG_ITEM_COOLDOWN` (`u64` item guid + `u32` spell): the fixed 30 s equip cooldown on one
/// on-use spell of a just-equipped item.
/// upstream: classic/src/game/Server/Opcodes.h:214 (`0x0B0`) — `Player::ApplyEquipCooldown`.
pub const SMSG_ITEM_COOLDOWN: ServerOpcode = ServerOpcode::new(0x00B0);

/// `CMSG_GAMEOBJ_USE` — right-clicked a gameobject (a door, a chest, a fishing bobber).
/// upstream: classic/src/game/Server/Opcodes.h:215 (`0x0B1`).
pub const CMSG_GAMEOBJ_USE: ClientOpcode = ClientOpcode::new(0x00B1);

/// `SMSG_GAMEOBJECT_CUSTOM_ANIM` — plays one of a gameobject's animations for everyone nearby.
/// upstream: classic/src/game/Server/Opcodes.h:217 (`0x0B3`).
pub const SMSG_GAMEOBJECT_CUSTOM_ANIM: ServerOpcode = ServerOpcode::new(0x00B3);

/// `MSG_MOVE_START_FORWARD` — the first of the movement relay block. Declared here so the
/// movement tests name the table's number instead of re-declaring their own.
/// upstream: classic/src/game/Server/Opcodes.h:219 (`0x0B5`).
/// `CMSG_AREATRIGGER` — the player walked into an area trigger. `u32` trigger id.
/// upstream: classic/src/game/Server/Opcodes.h:218 (`0x0B4`).
pub const CMSG_AREATRIGGER: ClientOpcode = ClientOpcode::new(0x00B4);

pub const MSG_MOVE_START_FORWARD: ServerOpcode = ServerOpcode::new(0x00B5);

/// `MSG_MOVE_JUMP`.
/// upstream: classic/src/game/Server/Opcodes.h:225 (`0x0BB`).
pub const MSG_MOVE_JUMP: ServerOpcode = ServerOpcode::new(0x00BB);

/// `MSG_MOVE_TELEPORT` — the observers' view of a near teleport: packed mover guid + the mover's
/// relocated `MovementInfo`.
/// upstream: classic/src/game/Server/Opcodes.h:235 (`0x0C5`).
pub const MSG_MOVE_TELEPORT: ServerOpcode = ServerOpcode::new(0x00C5);

/// `MSG_MOVE_TELEPORT_ACK`.
/// upstream: classic/src/game/Server/Opcodes.h:237 (`0x0C7`).
pub const MSG_MOVE_TELEPORT_ACK: ServerOpcode = ServerOpcode::new(0x00C7);

/// `MSG_MOVE_FALL_LAND`.
/// upstream: classic/src/game/Server/Opcodes.h:239 (`0x0C9`).
pub const MSG_MOVE_FALL_LAND: ServerOpcode = ServerOpcode::new(0x00C9);

/// `SMSG_MONSTER_MOVE`.
/// upstream: classic/src/game/Server/Opcodes.h:259 (`0x0DD`).
/// `MSG_MOVE_WORLDPORT_ACK` — the client finished a far teleport's loading screen. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:258 (`0x0DC`).
pub const MSG_MOVE_WORLDPORT_ACK: ClientOpcode = ClientOpcode::new(0x00DC);

pub const SMSG_MONSTER_MOVE: ServerOpcode = ServerOpcode::new(0x00DD);

/// `SMSG_MOVE_WATER_WALK`.
/// upstream: classic/src/game/Server/Opcodes.h:260 (`0x0DE`).
pub const SMSG_MOVE_WATER_WALK: ServerOpcode = ServerOpcode::new(0x00DE);

/// `SMSG_MOVE_LAND_WALK`.
/// upstream: classic/src/game/Server/Opcodes.h:261 (`0x0DF`).
pub const SMSG_MOVE_LAND_WALK: ServerOpcode = ServerOpcode::new(0x00DF);

/// `SMSG_FORCE_RUN_SPEED_CHANGE` — the `SetSpeed2Opc_table[MOVE_RUN]` forced half, sent to the
/// controlling client only. Body: packed guid + the move counter + the new yd/s. See
/// [`crate::server::movement_force`].
/// upstream: classic/src/game/Server/Opcodes.h:264 (`0x0E2`).
pub const SMSG_FORCE_RUN_SPEED_CHANGE: ServerOpcode = ServerOpcode::new(0x00E2);

/// `SMSG_FORCE_RUN_BACK_SPEED_CHANGE` — the `SetSpeed2Opc_table[MOVE_RUN_BACK]` forced half, sent
/// to the controlling client only. Body: packed guid + the move counter + the new yd/s.
/// Hand-assembled: `wow_world_messages` models the run/swim forced changes for vanilla but has no
/// `SMSG_FORCE_RUN_BACK_SPEED_CHANGE` message, only an `opcode_to_name` row.
/// upstream: classic/src/game/Server/Opcodes.h:266 (`0x0E4`).
pub const SMSG_FORCE_RUN_BACK_SPEED_CHANGE: ServerOpcode = ServerOpcode::new(0x00E4);

/// `SMSG_FORCE_SWIM_SPEED_CHANGE`.
/// upstream: classic/src/game/Server/Opcodes.h:268 (`0x0E6`).
pub const SMSG_FORCE_SWIM_SPEED_CHANGE: ServerOpcode = ServerOpcode::new(0x00E6);

/// `SMSG_FORCE_MOVE_ROOT` — the client-controlled half of `Unit::SendMoveRoot`. Body: **packed**
/// guid + the move counter — `wow_world_messages` models a fixed 8-byte `Guid` here (its own
/// `smsg_force_move_root.wowm` reads `Guid guid;`, not `PackedGuid guid;`), where the reference
/// writes `const PackedGuid& guid = GetPackGUID(); data << guid;` (`Unit.cpp:760,772`) — a variable
/// length, typically much shorter than 8 bytes for a live guid. See
/// [`crate::server::movement_force`].
/// upstream: classic/src/game/Server/Opcodes.h:270 (`0x0E8`).
pub const SMSG_FORCE_MOVE_ROOT: ServerOpcode = ServerOpcode::new(0x00E8);

/// `SMSG_FORCE_MOVE_UNROOT` — the release half of the same pair as [`SMSG_FORCE_MOVE_ROOT`], same
/// packed-guid divergence.
/// upstream: classic/src/game/Server/Opcodes.h:272 (`0x0EA`).
pub const SMSG_FORCE_MOVE_UNROOT: ServerOpcode = ServerOpcode::new(0x00EA);

/// `MSG_MOVE_HEARTBEAT` — the periodic position update a moving client sends, and the
/// opcode the server relays a speed change under when the typed vocabulary has no
/// `MSG_MOVE_SET_*_SPEED` of its own.
/// upstream: classic/src/game/Server/Opcodes.h:276 (`0xEE`).
pub const MSG_MOVE_HEARTBEAT: ServerOpcode = ServerOpcode::new(0x00EE);

/// `SMSG_MOVE_KNOCK_BACK` — the server-driven knock-back (Blast Wave, Thunderclap, a
/// falling-damage bounce). Declared here so the movement tests name the table's number.
/// upstream: classic/src/game/Server/Opcodes.h:277 (`0xEF`).
pub const SMSG_MOVE_KNOCK_BACK: ServerOpcode = ServerOpcode::new(0x00EF);

/// `SMSG_MOVE_FEATHER_FALL`.
/// upstream: classic/src/game/Server/Opcodes.h:280 (`0x0F2`).
pub const SMSG_MOVE_FEATHER_FALL: ServerOpcode = ServerOpcode::new(0x00F2);

/// `SMSG_MOVE_NORMAL_FALL`.
/// upstream: classic/src/game/Server/Opcodes.h:281 (`0x0F3`).
pub const SMSG_MOVE_NORMAL_FALL: ServerOpcode = ServerOpcode::new(0x00F3);

/// `SMSG_MOVE_SET_HOVER`.
/// upstream: classic/src/game/Server/Opcodes.h:282 (`0x0F4`).
pub const SMSG_MOVE_SET_HOVER: ServerOpcode = ServerOpcode::new(0x00F4);

/// `SMSG_MOVE_UNSET_HOVER`.
/// upstream: classic/src/game/Server/Opcodes.h:283 (`0x0F5`).
pub const SMSG_MOVE_UNSET_HOVER: ServerOpcode = ServerOpcode::new(0x00F5);

/// `SMSG_TRIGGER_CINEMATIC` (body: a single u32 cinematic-sequence id). Hand-sent because the
/// typed crate models the id as a closed `CinematicSequenceId` enum that cannot carry an arbitrary
/// `gameobject_template` data value.
/// upstream: classic/src/game/Server/Opcodes.h:288 (`0x0FA`).
pub const SMSG_TRIGGER_CINEMATIC: ServerOpcode = ServerOpcode::new(0x00FA);

/// `SMSG_TUTORIAL_FLAGS`.
/// upstream: classic/src/game/Server/Opcodes.h:291 (`0x0FD`).
/// `CMSG_NEXT_CINEMATIC_CAMERA` — the cinematic actually began. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:289 (`0x0FB`).
pub const CMSG_NEXT_CINEMATIC_CAMERA: ClientOpcode = ClientOpcode::new(0x00FB);

/// `CMSG_COMPLETE_CINEMATIC` — the cinematic ended or was skipped. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:290 (`0x0FC`).
pub const CMSG_COMPLETE_CINEMATIC: ClientOpcode = ClientOpcode::new(0x00FC);

pub const SMSG_TUTORIAL_FLAGS: ServerOpcode = ServerOpcode::new(0x00FD);

/// `CMSG_TEXT_EMOTE` — a `/`-emote the player typed. The valid set is `EmotesText.dbc`, not a fixed enum.
/// upstream: classic/src/game/Server/Opcodes.h:298 (`0x104`).
/// `CMSG_TUTORIAL_CLEAR` — dismiss every tutorial. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:293 (`0x0FF`).
/// `CMSG_TUTORIAL_FLAG` — dismiss one tutorial. `u32` BIT INDEX, not a mask: the reference splits it into `iFlag / 32` and `iFlag % 32` and drops anything whose word reaches 8.
/// upstream: classic/src/game/Server/Opcodes.h:292 (`0x0FE`).
pub const CMSG_TUTORIAL_FLAG: ClientOpcode = ClientOpcode::new(0x00FE);

pub const CMSG_TUTORIAL_CLEAR: ClientOpcode = ClientOpcode::new(0x00FF);

/// `CMSG_TUTORIAL_RESET` — show every tutorial again. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:294 (`0x100`).
pub const CMSG_TUTORIAL_RESET: ClientOpcode = ClientOpcode::new(0x0100);

/// `CMSG_STANDSTATECHANGE` — sit/stand/sleep/kneel. `u32` `UNIT_STAND_STATE_*`.
/// upstream: classic/src/game/Server/Opcodes.h:295 (`0x101`).
pub const CMSG_STANDSTATECHANGE: ClientOpcode = ClientOpcode::new(0x0101);

/// `CMSG_EMOTE` — the client's hardcoded wave/none animation. `u32` emote. A DIFFERENT opcode from [`CMSG_TEXT_EMOTE`] two numbers away.
/// upstream: classic/src/game/Server/Opcodes.h:296 (`0x102`).
pub const CMSG_EMOTE: ClientOpcode = ClientOpcode::new(0x0102);

/// `SMSG_EMOTE` — a unit played a one-shot animation. `u32` emote FIRST, then the `u64` guid — the reverse of [`SMSG_TEXT_EMOTE`]'s order two opcodes away.
/// upstream: classic/src/game/Server/Opcodes.h:297 (`0x103`).
pub const SMSG_EMOTE: ServerOpcode = ServerOpcode::new(0x0103);

pub const CMSG_TEXT_EMOTE: ClientOpcode = ClientOpcode::new(0x0104);

/// `SMSG_TEXT_EMOTE` — the emote broadcast to everyone in hearing range.
/// upstream: classic/src/game/Server/Opcodes.h:299 (`0x105`).
pub const SMSG_TEXT_EMOTE: ServerOpcode = ServerOpcode::new(0x0105);

/// `CMSG_AUTOSTORE_LOOT_ITEM` — `u8` loot slot. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:302 (`0x108`).
pub const CMSG_AUTOSTORE_LOOT_ITEM: ClientOpcode = ClientOpcode::new(0x0108);

/// `CMSG_AUTOEQUIP_ITEM` — `u8` source bag + `u8` source slot. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:304 (`0x10A`).
pub const CMSG_AUTOEQUIP_ITEM: ClientOpcode = ClientOpcode::new(0x010A);

/// `CMSG_AUTOSTORE_BAG_ITEM` — `u8` source bag + `u8` source slot + `u8` destination bag. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:305 (`0x10B`).
pub const CMSG_AUTOSTORE_BAG_ITEM: ClientOpcode = ClientOpcode::new(0x010B);

/// `CMSG_SWAP_ITEM` — DESTINATION bag/slot FIRST, then the source. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:306 (`0x10C`).
pub const CMSG_SWAP_ITEM: ClientOpcode = ClientOpcode::new(0x010C);

/// `CMSG_SWAP_INV_ITEM` — `u8` source slot + `u8` destination slot (player array, no bags). See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:307 (`0x10D`).
pub const CMSG_SWAP_INV_ITEM: ClientOpcode = ClientOpcode::new(0x010D);

/// `CMSG_SPLIT_ITEM` — source bag/slot, destination bag/slot, `u8` count. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:308 (`0x10E`).
pub const CMSG_SPLIT_ITEM: ClientOpcode = ClientOpcode::new(0x010E);

/// `CMSG_DESTROYITEM` — bag, slot, count, and THREE further bytes the reference reads and ignores. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:311 (`0x111`).
/// `CMSG_AUTOEQUIP_ITEM_SLOT` — `u64` item guid + `u8` destination slot.
/// upstream: classic/src/game/Server/Opcodes.h:309 (`0x10F`).
pub const CMSG_AUTOEQUIP_ITEM_SLOT: ClientOpcode = ClientOpcode::new(0x010F);

pub const CMSG_DESTROYITEM: ClientOpcode = ClientOpcode::new(0x0111);

/// `SMSG_INVENTORY_CHANGE_FAILURE` (hand-serialized; no typed vanilla variant exists).
/// upstream: classic/src/game/Server/Opcodes.h:312 (`0x112`).
pub const SMSG_INVENTORY_CHANGE_FAILURE: ServerOpcode = ServerOpcode::new(0x0112);

/// `SMSG_OPEN_CONTAINER` (body: `u64 item`): pops the bag window for a container the player just
/// auto-equipped. The bag equips without it; what is missing is the window opening by itself.
/// upstream: classic/src/game/Server/Opcodes.h:313 (`0x113`) — `Player::SendOpenContainer`.
pub const SMSG_OPEN_CONTAINER: ServerOpcode = ServerOpcode::new(0x0113);

/// Proposed a trade to another player.
/// upstream: classic/src/game/Server/Opcodes.h:316 (`0x116`).
/// `CMSG_INSPECT` — inspect another player's gear. `u64` FULL guid.
/// upstream: classic/src/game/Server/Opcodes.h:314 (`0x114`).
pub const CMSG_INSPECT: ClientOpcode = ClientOpcode::new(0x0114);

/// `SMSG_INSPECT` — `u64` FULL guid of the player being inspected.
/// upstream: classic/src/game/Server/Opcodes.h:315 (`0x115`).
pub const SMSG_INSPECT: ServerOpcode = ServerOpcode::new(0x0115);

pub const CMSG_INITIATE_TRADE: ClientOpcode = ClientOpcode::new(0x0116);

/// The trade window opened on both sides.
/// upstream: classic/src/game/Server/Opcodes.h:317 (`0x117`).
pub const CMSG_BEGIN_TRADE: ClientOpcode = ClientOpcode::new(0x0117);

/// Declined a trade: busy.
/// upstream: classic/src/game/Server/Opcodes.h:318 (`0x118`).
pub const CMSG_BUSY_TRADE: ClientOpcode = ClientOpcode::new(0x0118);

/// Declined a trade: ignoring.
/// upstream: classic/src/game/Server/Opcodes.h:319 (`0x119`).
pub const CMSG_IGNORE_TRADE: ClientOpcode = ClientOpcode::new(0x0119);

/// Accepted the trade.
/// upstream: classic/src/game/Server/Opcodes.h:320 (`0x11A`).
pub const CMSG_ACCEPT_TRADE: ClientOpcode = ClientOpcode::new(0x011A);

/// Retracted trade acceptance.
/// upstream: classic/src/game/Server/Opcodes.h:321 (`0x11B`).
pub const CMSG_UNACCEPT_TRADE: ClientOpcode = ClientOpcode::new(0x011B);

/// Cancelled the trade.
/// upstream: classic/src/game/Server/Opcodes.h:322 (`0x11C`).
pub const CMSG_CANCEL_TRADE: ClientOpcode = ClientOpcode::new(0x011C);

/// Placed an item into a trade slot.
/// upstream: classic/src/game/Server/Opcodes.h:323 (`0x11D`).
pub const CMSG_SET_TRADE_ITEM: ClientOpcode = ClientOpcode::new(0x011D);

/// Cleared a trade slot.
/// upstream: classic/src/game/Server/Opcodes.h:324 (`0x11E`).
pub const CMSG_CLEAR_TRADE_ITEM: ClientOpcode = ClientOpcode::new(0x011E);

/// Set the gold offered in a trade.
/// upstream: classic/src/game/Server/Opcodes.h:325 (`0x11F`).
pub const CMSG_SET_TRADE_GOLD: ClientOpcode = ClientOpcode::new(0x011F);

/// The short trade status/reason packet: one status word, plus a tail on three of the twenty-three
/// statuses. See [`crate::server::trade`].
/// upstream: classic/src/game/Server/Opcodes.h:326 (`0x120`).
pub const SMSG_TRADE_STATUS: ServerOpcode = ServerOpcode::new(0x0120);

/// The full trade window state: gold, spell and all seven item slots.
/// upstream: classic/src/game/Server/Opcodes.h:327 (`0x121`).
pub const SMSG_TRADE_STATUS_EXTENDED: ServerOpcode = ServerOpcode::new(0x0121);

/// `SMSG_INITIALIZE_FACTIONS`.
/// upstream: classic/src/game/Server/Opcodes.h:328 (`0x122`).
pub const SMSG_INITIALIZE_FACTIONS: ServerOpcode = ServerOpcode::new(0x0122);

/// `SMSG_SET_FACTION_VISIBLE` — body is the faction's reputation list index.
/// upstream: classic/src/game/Server/Opcodes.h:329 (`0x123`).
pub const SMSG_SET_FACTION_VISIBLE: ServerOpcode = ServerOpcode::new(0x0123);

/// `SMSG_SET_FACTION_STANDING` — hand-built: the typed crate writes faction dbc ids where the wire
/// carries reputation list indices.
/// upstream: classic/src/game/Server/Opcodes.h:330 (`0x124`).
pub const SMSG_SET_FACTION_STANDING: ServerOpcode = ServerOpcode::new(0x0124);

/// `SMSG_SET_PROFICIENCY`.
/// upstream: classic/src/game/Server/Opcodes.h:333 (`0x127`).
pub const SMSG_SET_PROFICIENCY: ServerOpcode = ServerOpcode::new(0x0127);

/// `SMSG_ACTION_BUTTONS`.
/// upstream: classic/src/game/Server/Opcodes.h:335 (`0x129`).
/// `CMSG_SET_ACTION_BUTTON` — `u8` button + ONE packed `u32`: action in the low 24 bits, type in the high 8.
/// upstream: classic/src/game/Server/Opcodes.h:334 (`0x128`).
pub const CMSG_SET_ACTION_BUTTON: ClientOpcode = ClientOpcode::new(0x0128);

pub const SMSG_ACTION_BUTTONS: ServerOpcode = ServerOpcode::new(0x0129);

/// `SMSG_INITIAL_SPELLS`.
/// upstream: classic/src/game/Server/Opcodes.h:336 (`0x12A`).
pub const SMSG_INITIAL_SPELLS: ServerOpcode = ServerOpcode::new(0x012A);

/// `SMSG_LEARNED_SPELL`.
/// upstream: classic/src/game/Server/Opcodes.h:337 (`0x12B`).
pub const SMSG_LEARNED_SPELL: ServerOpcode = ServerOpcode::new(0x012B);

/// `SMSG_SUPERCEDED_SPELL`.
/// upstream: classic/src/game/Server/Opcodes.h:338 (`0x12C`).
pub const SMSG_SUPERCEDED_SPELL: ServerOpcode = ServerOpcode::new(0x012C);

/// `CMSG_CAST_SPELL` — `u32` spell id + a `SpellCastTargets` block. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:340 (`0x12E`).
pub const CMSG_CAST_SPELL: ClientOpcode = ClientOpcode::new(0x012E);

/// `SMSG_CAST_RESULT`.
/// upstream: classic/src/game/Server/Opcodes.h:342 (`0x130`).
/// `CMSG_CANCEL_CAST` — stop the named cast. `u32` spell id, and the interrupt is SCOPED to it.
/// upstream: classic/src/game/Server/Opcodes.h:341 (`0x12F`).
pub const CMSG_CANCEL_CAST: ClientOpcode = ClientOpcode::new(0x012F);

pub const SMSG_CAST_RESULT: ServerOpcode = ServerOpcode::new(0x0130);

/// `SMSG_SPELL_START` — a cast bar opening.
/// upstream: classic/src/game/Server/Opcodes.h:343 (`0x131`).
pub const SMSG_SPELL_START: ServerOpcode = ServerOpcode::new(0x0131);

/// `SMSG_SPELL_GO` — a cast landing.
/// upstream: classic/src/game/Server/Opcodes.h:344 (`0x132`).
pub const SMSG_SPELL_GO: ServerOpcode = ServerOpcode::new(0x0132);

/// `SMSG_SPELL_FAILURE`.
/// upstream: classic/src/game/Server/Opcodes.h:345 (`0x133`).
pub const SMSG_SPELL_FAILURE: ServerOpcode = ServerOpcode::new(0x0133);

/// `SMSG_SPELL_COOLDOWN`: `{ u64 unit, (u32 spell, u32 duration_ms)* }` — a run of cooldowns the
/// client must start displaying that it could not derive from `Spell.dbc` on its own.
///
/// The port sends this for **one** of upstream's several senders: the school lockout an interrupt
/// imposes (`Player::LockOutSpells`). The other two player-side senders are deliberately not
/// mirrored — `Player::AddCooldown` on a fresh cast is redundant (the client starts the cooldown
/// itself off `SMSG_SPELL_GO`, verified live 2026-06-21 in `apply_spell_cooldown`), and
/// `Player::AddGCD`'s copy carries a zero duration the client already knows.
/// upstream: classic/src/game/Server/Opcodes.h:346 (`0x134`).
pub const SMSG_SPELL_COOLDOWN: ServerOpcode = ServerOpcode::new(0x0134);

/// `SMSG_COOLDOWN_EVENT` — start one spell's cooldown sweep on the client.
/// upstream: classic/src/game/Server/Opcodes.h:347 (`0x135`).
pub const SMSG_COOLDOWN_EVENT: ServerOpcode = ServerOpcode::new(0x0135);

/// Cancelled a buff/debuff on the player.
/// upstream: classic/src/game/Server/Opcodes.h:348 (`0x136`).
pub const CMSG_CANCEL_AURA: ClientOpcode = ClientOpcode::new(0x0136);

/// `SMSG_UPDATE_AURA_DURATION` — one aura slot's remaining time.
/// upstream: classic/src/game/Server/Opcodes.h:349 (`0x137`).
pub const SMSG_UPDATE_AURA_DURATION: ServerOpcode = ServerOpcode::new(0x0137);

/// `SMSG_PET_CAST_FAILED` — a controlled pet's cast was refused: `u32` spell, `u8` status, `u8`
/// reason.
/// upstream: classic/src/game/Server/Opcodes.h:350 (`0x138`).
pub const SMSG_PET_CAST_FAILED: ServerOpcode = ServerOpcode::new(0x0138);

/// `MSG_CHANNEL_START` — a channel began: spell + duration.
/// upstream: classic/src/game/Server/Opcodes.h:351 (`0x139`).
pub const MSG_CHANNEL_START: ServerOpcode = ServerOpcode::new(0x0139);

/// `MSG_CHANNEL_UPDATE` — the running channel's remaining time, alone.
/// upstream: classic/src/game/Server/Opcodes.h:352 (`0x13A`).
pub const MSG_CHANNEL_UPDATE: ServerOpcode = ServerOpcode::new(0x013A);

/// `CMSG_CANCEL_CHANNELLING` — a `u32` spell id the reference reads and DISCARDS
/// ("spellid, not used"), then interrupts `CURRENT_CHANNELED_SPELL`.
/// upstream: classic/src/game/Server/Opcodes.h:353 (`0x13B`).
pub const CMSG_CANCEL_CHANNELLING: ClientOpcode = ClientOpcode::new(0x013B);

/// `CMSG_SET_TARGET_OBSOLETE` — a full `u64` guid. Despite the name the 1.12 client still sends
/// it, and the reference sets the TARGET field, never the selection.
/// upstream: classic/src/game/Server/Opcodes.h:356 (`0x13E`).
/// `CMSG_SET_SELECTION` — the player clicked a unit. `u64` FULL guid; `0` clears the selection.
/// upstream: classic/src/game/Server/Opcodes.h:355 (`0x13D`).
pub const CMSG_SET_SELECTION: ClientOpcode = ClientOpcode::new(0x013D);

pub const CMSG_SET_TARGET_OBSOLETE: ClientOpcode = ClientOpcode::new(0x013E);

/// `SMSG_SPELLHEALLOG` — packed victim + packed caster + `u32` spell + `u32` amount + `u8` crit.
/// See [`crate::server::combat_log`].
/// upstream: classic/src/game/Server/Opcodes.h:374 (`0x150`).
pub const SMSG_SPELLHEALLOG: ServerOpcode = ServerOpcode::new(0x0150);

/// `SMSG_SPELLENERGIZELOG` — packed victim + packed caster + `u32` spell + `u32` POWER +
/// `u32` amount, in that order. See [`crate::server::combat_log`].
/// upstream: classic/src/game/Server/Opcodes.h:375 (`0x151`).
pub const SMSG_SPELLENERGIZELOG: ServerOpcode = ServerOpcode::new(0x0151);

/// `SMSG_AI_REACTION` — a FULL `u64` guid + `u32` reaction code.
/// See [`crate::server::attack`].
/// upstream: classic/src/game/Server/Opcodes.h:354 (`0x13C`).
pub const SMSG_AI_REACTION: ServerOpcode = ServerOpcode::new(0x013C);

/// `CMSG_ATTACKSWING` — a FULL `u64` victim guid. See [`crate::server::attack`].
/// upstream: classic/src/game/Server/Opcodes.h:359 (`0x141`).
pub const CMSG_ATTACKSWING: ClientOpcode = ClientOpcode::new(0x0141);

/// `CMSG_ATTACKSTOP` — an EMPTY body; the reference's handler takes
/// `WorldPacket& /*recv_data*/`. See [`crate::server::attack`].
/// upstream: classic/src/game/Server/Opcodes.h:360 (`0x142`).
pub const CMSG_ATTACKSTOP: ClientOpcode = ClientOpcode::new(0x0142);

/// `SMSG_ATTACKSTART` — two FULL guids. Its neighbour `SMSG_ATTACKSTOP` packs the same pair.
/// See [`crate::server::attack`].
/// upstream: classic/src/game/Server/Opcodes.h:361 (`0x143`).
pub const SMSG_ATTACKSTART: ServerOpcode = ServerOpcode::new(0x0143);

/// `SMSG_ATTACKSTOP` — two PACKED guids + `u32` attacker-dead flag, unlike `SMSG_ATTACKSTART`
/// directly above it. See [`crate::server::attack`].
/// upstream: classic/src/game/Server/Opcodes.h:362 (`0x144`).
pub const SMSG_ATTACKSTOP: ServerOpcode = ServerOpcode::new(0x0144);

/// `SMSG_ATTACKSWING_NOTINRANGE`.
/// upstream: classic/src/game/Server/Opcodes.h:363 (`0x145`).
pub const SMSG_ATTACKSWING_NOTINRANGE: ServerOpcode = ServerOpcode::new(0x0145);

/// `SMSG_ATTACKSWING_BADFACING`.
/// upstream: classic/src/game/Server/Opcodes.h:364 (`0x146`).
pub const SMSG_ATTACKSWING_BADFACING: ServerOpcode = ServerOpcode::new(0x0146);

/// `SMSG_ATTACKSWING_DEADTARGET` (empty body): the swing was refused because the victim is dead.
///
/// Its neighbour `SMSG_ATTACKSWING_NOTSTANDING` (`0x147`, Opcodes.h:365) is deliberately absent:
/// `Player::SendAttackSwingNotStanding` has **zero callers** upstream and `enum SwingErrors`
/// (Unit.cpp:642) has no such member, so nothing can reach it.
/// upstream: classic/src/game/Server/Opcodes.h:366 (`0x148`) — `Player::SendAttackSwingDeadTarget`.
pub const SMSG_ATTACKSWING_DEADTARGET: ServerOpcode = ServerOpcode::new(0x0148);

/// `SMSG_ATTACKSWING_CANT_ATTACK` (empty body): the swing was refused because the target is not
/// one this attacker may attack — it turned friendly, gained an immunity, or the at-war standing
/// that permitted the fight lapsed.
/// upstream: classic/src/game/Server/Opcodes.h:367 (`0x149`) — `Player::SendAttackSwingCantAttack`.
pub const SMSG_ATTACKSWING_CANT_ATTACK: ServerOpcode = ServerOpcode::new(0x0149);

/// `SMSG_ATTACKERSTATEUPDATE`.
/// upstream: classic/src/game/Server/Opcodes.h:368 (`0x14A`).
pub const SMSG_ATTACKERSTATEUPDATE: ServerOpcode = ServerOpcode::new(0x014A);

/// `SMSG_CANCEL_COMBAT`.
/// upstream: classic/src/game/Server/Opcodes.h:372 (`0x14E`).
pub const SMSG_CANCEL_COMBAT: ServerOpcode = ServerOpcode::new(0x014E);

/// `SMSG_BINDPOINTUPDATE`.
/// upstream: classic/src/game/Server/Opcodes.h:379 (`0x155`).
pub const SMSG_BINDPOINTUPDATE: ServerOpcode = ServerOpcode::new(0x0155);

/// `SMSG_PLAYERBOUND`.
/// upstream: classic/src/game/Server/Opcodes.h:382 (`0x158`).
pub const SMSG_PLAYERBOUND: ServerOpcode = ServerOpcode::new(0x0158);

/// `SMSG_CLIENT_CONTROL_UPDATE`.
/// upstream: classic/src/game/Server/Opcodes.h:383 (`0x159`).
pub const SMSG_CLIENT_CONTROL_UPDATE: ServerOpcode = ServerOpcode::new(0x0159);

/// `SMSG_RESURRECT_REQUEST`.
/// upstream: classic/src/game/Server/Opcodes.h:385 (`0x15B`).
/// `CMSG_REPOP_REQUEST` — release the corpse. EMPTY body as far as the reference is concerned — its `read_skip<uint8>()` is commented out with the note `client crash`.
/// upstream: classic/src/game/Server/Opcodes.h:384 (`0x15A`).
pub const CMSG_REPOP_REQUEST: ClientOpcode = ClientOpcode::new(0x015A);

pub const SMSG_RESURRECT_REQUEST: ServerOpcode = ServerOpcode::new(0x015B);

/// `CMSG_RESURRECT_RESPONSE` — a dead player accepts or declines a resurrect offer.
/// upstream: classic/src/game/Server/Opcodes.h:386 (`0x15C`).
pub const CMSG_RESURRECT_RESPONSE: ClientOpcode = ClientOpcode::new(0x015C);

/// `CMSG_LOOT` — right-clicking a corpse or chest to open its loot window. `u64` FULL guid of the
/// thing being looted (`recv_data >> lguid`, not a packed read).
/// upstream: classic/src/game/Server/Opcodes.h:387 (`0x15D`);
/// classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode`.
pub const CMSG_LOOT: ClientOpcode = ClientOpcode::new(0x015D);

/// `CMSG_LOOT_MONEY` — empty body; take the coin off the open loot. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:388 (`0x15E`).
pub const CMSG_LOOT_MONEY: ClientOpcode = ClientOpcode::new(0x015E);

/// `CMSG_LOOT_RELEASE` — `u64` loot-owner guid. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:389 (`0x15F`).
pub const CMSG_LOOT_RELEASE: ClientOpcode = ClientOpcode::new(0x015F);

/// `SMSG_LOOT_RESPONSE`.
/// upstream: classic/src/game/Server/Opcodes.h:390 (`0x160`).
pub const SMSG_LOOT_RESPONSE: ServerOpcode = ServerOpcode::new(0x0160);

/// `SMSG_LOOT_RELEASE_RESPONSE` — `u64` guid + a constant `1`. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:391 (`0x161`).
pub const SMSG_LOOT_RELEASE_RESPONSE: ServerOpcode = ServerOpcode::new(0x0161);

/// `SMSG_LOOT_REMOVED` — one `u8` slot. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:392 (`0x162`).
pub const SMSG_LOOT_REMOVED: ServerOpcode = ServerOpcode::new(0x0162);

/// `SMSG_LOOT_MONEY_NOTIFY` — one `u32` copper amount. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:393 (`0x163`).
pub const SMSG_LOOT_MONEY_NOTIFY: ServerOpcode = ServerOpcode::new(0x0163);

/// `SMSG_LOOT_CLEAR_MONEY` — empty body. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:395 (`0x165`).
pub const SMSG_LOOT_CLEAR_MONEY: ServerOpcode = ServerOpcode::new(0x0165);

/// `SMSG_ITEM_PUSH_RESULT` — the "you receive" toast and its bag animation. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:396 (`0x166`).
pub const SMSG_ITEM_PUSH_RESULT: ServerOpcode = ServerOpcode::new(0x0166);

/// The other player was challenged to a duel.
/// upstream: classic/src/game/Server/Opcodes.h:397 (`0x167`).
pub const SMSG_DUEL_REQUESTED: ServerOpcode = ServerOpcode::new(0x0167);

/// Left the duel-flag bubble; 10 s to return.
/// upstream: classic/src/game/Server/Opcodes.h:398 (`0x168`).
pub const SMSG_DUEL_OUTOFBOUNDS: ServerOpcode = ServerOpcode::new(0x0168);

/// Returned inside the duel-flag bubble.
/// upstream: classic/src/game/Server/Opcodes.h:399 (`0x169`).
pub const SMSG_DUEL_INBOUNDS: ServerOpcode = ServerOpcode::new(0x0169);

/// The duel is over (started vs. never began).
/// upstream: classic/src/game/Server/Opcodes.h:400 (`0x16A`).
pub const SMSG_DUEL_COMPLETE: ServerOpcode = ServerOpcode::new(0x016A);

/// The duel's outcome line, broadcast to bystanders.
/// upstream: classic/src/game/Server/Opcodes.h:401 (`0x16B`).
pub const SMSG_DUEL_WINNER: ServerOpcode = ServerOpcode::new(0x016B);

/// The challenged player accepted the duel.
/// upstream: classic/src/game/Server/Opcodes.h:402 (`0x16C`).
pub const CMSG_DUEL_ACCEPTED: ClientOpcode = ClientOpcode::new(0x016C);

/// Declined the duel, or /forfeit mid-fight.
/// upstream: classic/src/game/Server/Opcodes.h:403 (`0x16D`).
pub const CMSG_DUEL_CANCELLED: ClientOpcode = ClientOpcode::new(0x016D);

/// `SMSG_PET_TAME_FAILURE`: a one-byte [`PetTameFailureReason`](crate::pet_tame). Sent INSTEAD of a
/// cast-failure result — every tame refusal upstream answers `SPELL_FAILED_DONT_REPORT`, so this
/// packet is the only thing the client hears.
/// upstream: classic/src/game/Server/Opcodes.h:409 (`0x173`) — `Player::SendPetTameFailure`.
/// `CMSG_MOUNTSPECIAL_ANIM` — the mount's special animation key. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:407 (`0x171`).
pub const CMSG_MOUNTSPECIAL_ANIM: ClientOpcode = ClientOpcode::new(0x0171);

/// `SMSG_MOUNTSPECIAL_ANIM` — the mount's special animation. `u64` FULL guid.
/// upstream: classic/src/game/Server/Opcodes.h:408 (`0x172`).
pub const SMSG_MOUNTSPECIAL_ANIM: ServerOpcode = ServerOpcode::new(0x0172);

pub const SMSG_PET_TAME_FAILURE: ServerOpcode = ServerOpcode::new(0x0173);

/// Set or swapped a pet action-bar slot.
/// upstream: classic/src/game/Server/Opcodes.h:410 (`0x174`).
pub const CMSG_PET_SET_ACTION: ClientOpcode = ClientOpcode::new(0x0174);

/// Ordered the pet: command, spell, or attack.
/// upstream: classic/src/game/Server/Opcodes.h:411 (`0x175`).
pub const CMSG_PET_ACTION: ClientOpcode = ClientOpcode::new(0x0175);

/// Abandoned or dismissed the pet.
/// upstream: classic/src/game/Server/Opcodes.h:412 (`0x176`).
pub const CMSG_PET_ABANDON: ClientOpcode = ClientOpcode::new(0x0176);

/// Renamed the pet.
/// upstream: classic/src/game/Server/Opcodes.h:413 (`0x177`).
pub const CMSG_PET_RENAME: ClientOpcode = ClientOpcode::new(0x0177);

/// `SMSG_PET_NAME_INVALID` (empty body): a hunter's pet-rename request named something the server
/// refuses. Upstream sends nothing else on that path, so this packet is the only feedback the
/// client gets.
/// upstream: classic/src/game/Server/Opcodes.h:414 (`0x178`) — `WorldSession::SendPetNameInvalid`.
pub const SMSG_PET_NAME_INVALID: ServerOpcode = ServerOpcode::new(0x0178);

/// `SMSG_PET_SPELLS` — the pet's action bar and spellbook.
/// upstream: classic/src/game/Server/Opcodes.h:415 (`0x179`).
pub const SMSG_PET_SPELLS: ServerOpcode = ServerOpcode::new(0x0179);

/// `SMSG_PET_MODE`: the pet's guid (`u64`) then its `PetModeFlags` word (`u32`) — 12 bytes. Tells
/// the client what stance the pet bar shows and, with `PET_MODE_DISABLE_ACTIONS`, greys the whole
/// bar out (the owner is mounted and the pet is along for the ride).
/// upstream: classic/src/game/Server/Opcodes.h (`0x17A`) — `Pet::SetModeFlags`
/// (classic/src/game/Entities/Pet.cpp:2220).
pub const SMSG_PET_MODE: ServerOpcode = ServerOpcode::new(0x017A);

/// Right-clicked an NPC to open its gossip menu.
/// upstream: classic/src/game/Server/Opcodes.h:417 (`0x17B`).
pub const CMSG_GOSSIP_HELLO: ClientOpcode = ClientOpcode::new(0x017B);

/// Clicked a gossip menu option.
/// upstream: classic/src/game/Server/Opcodes.h:418 (`0x17C`).
pub const CMSG_GOSSIP_SELECT_OPTION: ClientOpcode = ClientOpcode::new(0x017C);

/// The gossip menu's option and quest lists.
/// upstream: classic/src/game/Server/Opcodes.h:419 (`0x17D`).
pub const SMSG_GOSSIP_MESSAGE: ServerOpcode = ServerOpcode::new(0x017D);

/// `SMSG_GOSSIP_COMPLETE` (empty body): closes the client's gossip / quest-giver window.
/// upstream: classic/src/game/Server/Opcodes.h:420 (`0x17E`) — `PlayerMenu::CloseGossip`.
pub const SMSG_GOSSIP_COMPLETE: ServerOpcode = ServerOpcode::new(0x017E);

/// Asked for an NPC's gossip greeting text.
/// upstream: classic/src/game/Server/Opcodes.h:421 (`0x17F`).
pub const CMSG_NPC_TEXT_QUERY: ClientOpcode = ClientOpcode::new(0x017F);

/// The eight gossip-text option slots for one text id.
/// upstream: classic/src/game/Server/Opcodes.h:422 (`0x180`).
pub const SMSG_NPC_TEXT_UPDATE: ServerOpcode = ServerOpcode::new(0x0180);

/// `CMSG_QUESTGIVER_STATUS_QUERY` — `u64` questgiver guid. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:424 (`0x182`).
pub const CMSG_QUESTGIVER_STATUS_QUERY: ClientOpcode = ClientOpcode::new(0x0182);

/// `SMSG_QUESTGIVER_STATUS` — `u64` guid + `u32` dialog status. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:425 (`0x183`).
pub const SMSG_QUESTGIVER_STATUS: ServerOpcode = ServerOpcode::new(0x0183);

/// `CMSG_QUESTGIVER_HELLO` — `u64` questgiver guid. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:426 (`0x184`).
pub const CMSG_QUESTGIVER_HELLO: ClientOpcode = ClientOpcode::new(0x0184);

/// `SMSG_QUESTGIVER_QUEST_LIST` — the greeting frame and its quest menu. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:427 (`0x185`).
pub const SMSG_QUESTGIVER_QUEST_LIST: ServerOpcode = ServerOpcode::new(0x0185);

/// `CMSG_QUESTGIVER_QUERY_QUEST` — `u64` guid + `u32` quest id. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:428 (`0x186`).
pub const CMSG_QUESTGIVER_QUERY_QUEST: ClientOpcode = ClientOpcode::new(0x0186);

/// `CMSG_QUESTGIVER_QUEST_AUTOLAUNCH` — empty body; the reference handler is a lone `DEBUG_LOG`.
/// upstream: classic/src/game/Server/Opcodes.h:429 (`0x187`).
pub const CMSG_QUESTGIVER_QUEST_AUTOLAUNCH: ClientOpcode = ClientOpcode::new(0x0187);

/// `SMSG_QUESTGIVER_QUEST_DETAILS`. The packet is hand-serialized: the typed crate writes quest
/// rewards as `(id, count)` pairs where the 1.12 wire carries `(id, count, display_id)` triplets —
/// every field after the first reward shifts.
/// upstream: classic/src/game/Server/Opcodes.h:430 (`0x188`).
pub const SMSG_QUESTGIVER_QUEST_DETAILS: ServerOpcode = ServerOpcode::new(0x0188);

/// `CMSG_QUESTGIVER_ACCEPT_QUEST` — `u64` guid + `u32` quest id. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:431 (`0x189`).
pub const CMSG_QUESTGIVER_ACCEPT_QUEST: ClientOpcode = ClientOpcode::new(0x0189);

/// `CMSG_QUESTGIVER_COMPLETE_QUEST` — `u64` guid + `u32` quest id. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:432 (`0x18A`).
pub const CMSG_QUESTGIVER_COMPLETE_QUEST: ClientOpcode = ClientOpcode::new(0x018A);

/// `SMSG_QUESTGIVER_REQUEST_ITEMS` — the hand-in collection panel. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:433 (`0x18B`).
pub const SMSG_QUESTGIVER_REQUEST_ITEMS: ServerOpcode = ServerOpcode::new(0x018B);

/// `CMSG_QUESTGIVER_REQUEST_REWARD` — `u64` guid + `u32` quest id. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:434 (`0x18C`).
pub const CMSG_QUESTGIVER_REQUEST_REWARD: ClientOpcode = ClientOpcode::new(0x018C);

/// `SMSG_QUESTGIVER_OFFER_REWARD`.
/// upstream: classic/src/game/Server/Opcodes.h:435 (`0x18D`).
pub const SMSG_QUESTGIVER_OFFER_REWARD: ServerOpcode = ServerOpcode::new(0x018D);

/// `CMSG_QUESTGIVER_CHOOSE_REWARD` — `u64` guid + `u32` quest id + `u32` reward choice. See [`crate::server::quest_giver`].
/// upstream: classic/src/game/Server/Opcodes.h:436 (`0x18E`).
pub const CMSG_QUESTGIVER_CHOOSE_REWARD: ClientOpcode = ClientOpcode::new(0x018E);

/// `CMSG_QUESTGIVER_CANCEL` — escaped out of a quest dialog. Empty body.
/// upstream: classic/src/game/Server/Opcodes.h:438 (`0x190`).
pub const CMSG_QUESTGIVER_CANCEL: ClientOpcode = ClientOpcode::new(0x0190);

/// `SMSG_QUESTGIVER_QUEST_COMPLETE`.
/// upstream: classic/src/game/Server/Opcodes.h:439 (`0x191`).
pub const SMSG_QUESTGIVER_QUEST_COMPLETE: ServerOpcode = ServerOpcode::new(0x0191);

/// `SMSG_QUESTGIVER_QUEST_INVALID` (body: `u32 reason`): the quest cannot be taken, and why. The
/// reason is a `InvalidReason` / `QuestFailedReason` value, not a quest id.
/// upstream: classic/src/game/Server/Opcodes.h:437 (`0x18F`) — `Player::SendCanTakeQuestResponse`.
pub const SMSG_QUESTGIVER_QUEST_INVALID: ServerOpcode = ServerOpcode::new(0x018F);

/// `SMSG_QUESTGIVER_QUEST_FAILED`.
/// upstream: classic/src/game/Server/Opcodes.h:440 (`0x192`).
pub const SMSG_QUESTGIVER_QUEST_FAILED: ServerOpcode = ServerOpcode::new(0x0192);

/// `CMSG_QUESTLOG_SWAP_QUEST` — dragged one quest-log entry onto another.
/// upstream: classic/src/game/Server/Opcodes.h:441 (`0x193`).
pub const CMSG_QUESTLOG_SWAP_QUEST: ClientOpcode = ClientOpcode::new(0x0193);

/// `CMSG_QUESTLOG_REMOVE_QUEST` — abandoned a quest from the log.
/// upstream: classic/src/game/Server/Opcodes.h:442 (`0x194`).
pub const CMSG_QUESTLOG_REMOVE_QUEST: ClientOpcode = ClientOpcode::new(0x0194);

/// `SMSG_QUESTLOG_FULL` (empty body): the quest log has no free slot. Upstream checks this as a
/// gate of its own, AFTER every other take-quest predicate has passed, so it is the one refusal
/// that does not come back as a [`SMSG_QUESTGIVER_QUEST_INVALID`] reason.
/// upstream: classic/src/game/Server/Opcodes.h:443 (`0x195`) — `Player::SatisfyQuestLog`.
pub const SMSG_QUESTLOG_FULL: ServerOpcode = ServerOpcode::new(0x0195);

/// `SMSG_QUESTUPDATE_FAILEDTIMER`.
/// upstream: classic/src/game/Server/Opcodes.h:445 (`0x197`).
pub const SMSG_QUESTUPDATE_FAILEDTIMER: ServerOpcode = ServerOpcode::new(0x0197);

/// `SMSG_QUESTUPDATE_COMPLETE` — every objective of a quest is now satisfied.
/// upstream: classic/src/game/Server/Opcodes.h:446 (`0x198`).
pub const SMSG_QUESTUPDATE_COMPLETE: ServerOpcode = ServerOpcode::new(0x0198);

/// `SMSG_QUESTUPDATE_ADD_KILL` — a creature or gameobject objective advanced.
/// upstream: classic/src/game/Server/Opcodes.h:447 (`0x199`).
pub const SMSG_QUESTUPDATE_ADD_KILL: ServerOpcode = ServerOpcode::new(0x0199);

/// `SMSG_QUESTUPDATE_ADD_ITEM` — a quest item was picked up.
/// upstream: classic/src/game/Server/Opcodes.h:448 (`0x19A`).
pub const SMSG_QUESTUPDATE_ADD_ITEM: ServerOpcode = ServerOpcode::new(0x019A);

/// `CMSG_QUEST_CONFIRM_ACCEPT` — accepted a groupmate shared quest from the confirmation box.
/// upstream: classic/src/game/Server/Opcodes.h:449 (`0x19B`).
pub const CMSG_QUEST_CONFIRM_ACCEPT: ClientOpcode = ClientOpcode::new(0x019B);

/// `SMSG_QUEST_CONFIRM_ACCEPT` — raises that confirmation box on every eligible groupmate.
/// upstream: classic/src/game/Server/Opcodes.h:450 (`0x19C`).
pub const SMSG_QUEST_CONFIRM_ACCEPT: ServerOpcode = ServerOpcode::new(0x019C);

/// `CMSG_PUSHQUESTTOPARTY` — shared a quest with the party.
/// upstream: classic/src/game/Server/Opcodes.h:451 (`0x19D`).
pub const CMSG_PUSHQUESTTOPARTY: ClientOpcode = ClientOpcode::new(0x019D);

/// Right-clicked a vendor to open its stock list.
/// upstream: classic/src/game/Server/Opcodes.h:452 (`0x19E`).
pub const CMSG_LIST_INVENTORY: ClientOpcode = ClientOpcode::new(0x019E);

/// `SMSG_LIST_INVENTORY`, for the hand-built "no inventory" variant.
/// upstream: classic/src/game/Server/Opcodes.h:453 (`0x19F`).
pub const SMSG_LIST_INVENTORY: ServerOpcode = ServerOpcode::new(0x019F);

/// `CMSG_SELL_ITEM` — sells a stack (or part of one) to a vendor.
/// upstream: classic/src/game/Server/Opcodes.h:454 (`0x1A0`).
pub const CMSG_SELL_ITEM: ClientOpcode = ClientOpcode::new(0x01A0);

/// `SMSG_SELL_ITEM` — the sell-side error reply. A success is silent.
/// upstream: classic/src/game/Server/Opcodes.h:455 (`0x1A1`).
pub const SMSG_SELL_ITEM: ServerOpcode = ServerOpcode::new(0x01A1);

/// `CMSG_BUY_ITEM` — buys from a vendor's stock list, no drag destination.
/// upstream: classic/src/game/Server/Opcodes.h:456 (`0x1A2`).
pub const CMSG_BUY_ITEM: ClientOpcode = ClientOpcode::new(0x01A2);

/// `CMSG_BUY_ITEM_IN_SLOT` — buys from a vendor, dragged to a specific bag/slot.
/// upstream: classic/src/game/Server/Opcodes.h:457 (`0x1A3`).
pub const CMSG_BUY_ITEM_IN_SLOT: ClientOpcode = ClientOpcode::new(0x01A3);

/// `SMSG_BUY_ITEM` — the buy-side success confirmation.
/// upstream: classic/src/game/Server/Opcodes.h:458 (`0x1A4`).
pub const SMSG_BUY_ITEM: ServerOpcode = ServerOpcode::new(0x01A4);

/// `SMSG_BUY_FAILED` — the buy-side error reply.
/// upstream: classic/src/game/Server/Opcodes.h:459 (`0x1A5`).
pub const SMSG_BUY_FAILED: ServerOpcode = ServerOpcode::new(0x01A5);

/// `SMSG_SHOWTAXINODES`.
/// upstream: classic/src/game/Server/Opcodes.h:463 (`0x1A9`).
pub const SMSG_SHOWTAXINODES: ServerOpcode = ServerOpcode::new(0x01A9);

/// `CMSG_TAXINODE_STATUS_QUERY` — asks whether the player knows the node this flight master
/// serves.
/// upstream: classic/src/game/Server/Opcodes.h:464 (`0x1AA`).
pub const CMSG_TAXINODE_STATUS_QUERY: ClientOpcode = ClientOpcode::new(0x01AA);

/// `SMSG_TAXINODE_STATUS`.
/// upstream: classic/src/game/Server/Opcodes.h:465 (`0x1AB`).
pub const SMSG_TAXINODE_STATUS: ServerOpcode = ServerOpcode::new(0x01AB);

/// `CMSG_TAXIQUERYAVAILABLENODES` — first contact with a flight master: learn the node, or open
/// its map.
/// upstream: classic/src/game/Server/Opcodes.h:466 (`0x1AC`).
pub const CMSG_TAXIQUERYAVAILABLENODES: ClientOpcode = ClientOpcode::new(0x01AC);

/// `CMSG_ACTIVATETAXI` — flies a two-node hop (source, destination).
/// upstream: classic/src/game/Server/Opcodes.h:467 (`0x1AD`).
pub const CMSG_ACTIVATETAXI: ClientOpcode = ClientOpcode::new(0x01AD);

/// `SMSG_ACTIVATETAXIREPLY`.
/// upstream: classic/src/game/Server/Opcodes.h:468 (`0x1AE`).
pub const SMSG_ACTIVATETAXIREPLY: ServerOpcode = ServerOpcode::new(0x01AE);

/// `SMSG_NEW_TAXI_PATH` (its body is empty).
/// upstream: classic/src/game/Server/Opcodes.h:469 (`0x1AF`).
pub const SMSG_NEW_TAXI_PATH: ServerOpcode = ServerOpcode::new(0x01AF);

/// `CMSG_TRAINER_LIST` — right-clicked a trainer to open its offered-spell list.
/// upstream: classic/src/game/Server/Opcodes.h:470 (`0x1B0`).
pub const CMSG_TRAINER_LIST: ClientOpcode = ClientOpcode::new(0x01B0);

/// `SMSG_TRAINER_LIST` — see [`crate::server::trainer`].
/// upstream: classic/src/game/Server/Opcodes.h:471 (`0x1B1`).
pub const SMSG_TRAINER_LIST: ServerOpcode = ServerOpcode::new(0x01B1);

/// `CMSG_TRAINER_BUY_SPELL` — pays for and learns a trainer-offered spell.
/// upstream: classic/src/game/Server/Opcodes.h:472 (`0x1B2`).
pub const CMSG_TRAINER_BUY_SPELL: ClientOpcode = ClientOpcode::new(0x01B2);

/// `SMSG_TRAINER_BUY_SUCCEEDED` — confirms a trainer purchase.
/// upstream: classic/src/game/Server/Opcodes.h:473 (`0x1B3`).
pub const SMSG_TRAINER_BUY_SUCCEEDED: ServerOpcode = ServerOpcode::new(0x01B3);

/// `CMSG_BINDER_ACTIVATE` — the client's answer to [`SMSG_BINDER_CONFIRM`], carrying the innkeeper guid it was asked about.
/// upstream: classic/src/game/Server/Opcodes.h:475 (`0x1B5`).
pub const CMSG_BINDER_ACTIVATE: ClientOpcode = ClientOpcode::new(0x01B5);

/// Right-clicked a banker to open the bank window.
/// upstream: classic/src/game/Server/Opcodes.h:477 (`0x1B7`).
pub const CMSG_BANKER_ACTIVATE: ClientOpcode = ClientOpcode::new(0x01B7);

/// Opens the bank window.
/// upstream: classic/src/game/Server/Opcodes.h:478 (`0x1B8`).
pub const SMSG_SHOW_BANK: ServerOpcode = ServerOpcode::new(0x01B8);

/// Bought the next bank bag slot.
/// upstream: classic/src/game/Server/Opcodes.h:479 (`0x1B9`).
pub const CMSG_BUY_BANK_SLOT: ClientOpcode = ClientOpcode::new(0x01B9);

/// A bank-slot purchase was refused.
/// upstream: classic/src/game/Server/Opcodes.h:480 (`0x1BA`).
pub const SMSG_BUY_BANK_SLOT_RESULT: ServerOpcode = ServerOpcode::new(0x01BA);

/// `CMSG_PETITION_SHOWLIST` — right-clicked a petitioner NPC to see the charter for sale.
/// upstream: classic/src/game/Server/Opcodes.h:481 (`0x1BB`).
pub const CMSG_PETITION_SHOWLIST: ClientOpcode = ClientOpcode::new(0x01BB);

/// `SMSG_PETITION_SHOWLIST`.
/// upstream: classic/src/game/Server/Opcodes.h:482 (`0x1BC`).
pub const SMSG_PETITION_SHOWLIST: ServerOpcode = ServerOpcode::new(0x01BC);

/// `CMSG_PETITION_BUY` — buys a guild charter from a petitioner NPC. See
/// [`crate::server::petition`].
/// upstream: classic/src/game/Server/Opcodes.h:483 (`0x1BD`).
pub const CMSG_PETITION_BUY: ClientOpcode = ClientOpcode::new(0x01BD);

/// `CMSG_PETITION_SHOW_SIGNATURES` — asks for a charter's current signers.
/// upstream: classic/src/game/Server/Opcodes.h:484 (`0x1BE`).
pub const CMSG_PETITION_SHOW_SIGNATURES: ClientOpcode = ClientOpcode::new(0x01BE);

/// `SMSG_PETITION_SHOW_SIGNATURES` — a charter's current signers. See
/// [`crate::server::petition`].
/// upstream: classic/src/game/Server/Opcodes.h:485 (`0x1BF`).
pub const SMSG_PETITION_SHOW_SIGNATURES: ServerOpcode = ServerOpcode::new(0x01BF);

/// `CMSG_PETITION_SIGN` — signs a charter.
/// upstream: classic/src/game/Server/Opcodes.h:486 (`0x1C0`).
pub const CMSG_PETITION_SIGN: ClientOpcode = ClientOpcode::new(0x01C0);

/// `SMSG_PETITION_SIGN_RESULTS`.
/// upstream: classic/src/game/Server/Opcodes.h:487 (`0x1C1`).
pub const SMSG_PETITION_SIGN_RESULTS: ServerOpcode = ServerOpcode::new(0x01C1);

/// `MSG_PETITION_DECLINE` — bidirectional, but not an echo: in, the petition guid being
/// declined; out, the decliner's own guid, sent to the charter's owner. See
/// [`crate::server::petition`].
/// upstream: classic/src/game/Server/Opcodes.h:488 (`0x1C2`).
pub const MSG_PETITION_DECLINE: ServerOpcode = ServerOpcode::new(0x01C2);

/// `CMSG_OFFER_PETITION` — presents a charter to another player to sign.
/// upstream: classic/src/game/Server/Opcodes.h:489 (`0x1C3`).
pub const CMSG_OFFER_PETITION: ClientOpcode = ClientOpcode::new(0x01C3);

/// `CMSG_TURN_IN_PETITION` — founds the guild from a fully-signed charter.
/// upstream: classic/src/game/Server/Opcodes.h:490 (`0x1C4`).
pub const CMSG_TURN_IN_PETITION: ClientOpcode = ClientOpcode::new(0x01C4);

/// `SMSG_TURN_IN_PETITION_RESULTS`.
/// upstream: classic/src/game/Server/Opcodes.h:491 (`0x1C5`).
pub const SMSG_TURN_IN_PETITION_RESULTS: ServerOpcode = ServerOpcode::new(0x01C5);

/// `CMSG_PETITION_QUERY` — asks for a charter's details.
/// upstream: classic/src/game/Server/Opcodes.h:492 (`0x1C6`).
pub const CMSG_PETITION_QUERY: ClientOpcode = ClientOpcode::new(0x01C6);

/// `SMSG_PETITION_QUERY_RESPONSE` — a charter's details. See [`crate::server::petition`].
/// upstream: classic/src/game/Server/Opcodes.h:493 (`0x1C7`).
pub const SMSG_PETITION_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x01C7);

/// `SMSG_FISH_NOT_HOOKED` — cast a bobber, clicked it with nothing on the line.
/// upstream: classic/src/game/Server/Opcodes.h:494 (`0x1C8`).
pub const SMSG_FISH_NOT_HOOKED: ServerOpcode = ServerOpcode::new(0x01C8);

/// `SMSG_FISH_ESCAPED` — the catch got away (the fishing skill check failed).
/// upstream: classic/src/game/Server/Opcodes.h:495 (`0x1C9`).
pub const SMSG_FISH_ESCAPED: ServerOpcode = ServerOpcode::new(0x01C9);

/// `SMSG_NOTIFICATION`: a red center-screen notice.
/// upstream: classic/src/game/Server/Opcodes.h:497 (`0x1CB`).
/// `CMSG_BUG` — the in-client bug/suggestion form. `u32` suggestion flag, then TWO length-prefixed C-strings — content first, type second.
/// upstream: classic/src/game/Server/Opcodes.h:496 (`0x1CA`).
pub const CMSG_BUG: ClientOpcode = ClientOpcode::new(0x01CA);

pub const SMSG_NOTIFICATION: ServerOpcode = ServerOpcode::new(0x01CB);

/// `CMSG_QUERY_TIME` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:500 (`0x1CE`).
/// `CMSG_PLAYED_TIME` — the `/played` command. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:498 (`0x1CC`).
pub const CMSG_PLAYED_TIME: ClientOpcode = ClientOpcode::new(0x01CC);

/// `SMSG_PLAYED_TIME` — `u32` total seconds + `u32` seconds at this level.
/// upstream: classic/src/game/Server/Opcodes.h:499 (`0x1CD`).
pub const SMSG_PLAYED_TIME: ServerOpcode = ServerOpcode::new(0x01CD);

pub const CMSG_QUERY_TIME: ClientOpcode = ClientOpcode::new(0x01CE);

/// `SMSG_QUERY_TIME_RESPONSE` — a bare `u32` unix timestamp.
/// upstream: classic/src/game/Server/Opcodes.h:501 (`0x1CF`).
pub const SMSG_QUERY_TIME_RESPONSE: ServerOpcode = ServerOpcode::new(0x01CF);

/// `SMSG_LOG_XPGAIN`. Hand-rolled (see `log_xpgain_body`).
/// upstream: classic/src/game/Server/Opcodes.h:502 (`0x1D0`).
pub const SMSG_LOG_XPGAIN: ServerOpcode = ServerOpcode::new(0x01D0);

/// `CMSG_RECLAIM_CORPSE` — a ghost reclaims their corpse. The guid it carries is read and never
/// used by the reference — `GetPlayer()->GetCorpse()` resolves the corpse independently.
/// upstream: classic/src/game/Server/Opcodes.h:504 (`0x1D2`).
pub const CMSG_RECLAIM_CORPSE: ClientOpcode = ClientOpcode::new(0x01D2);

/// `MSG_MINIMAP_PING` — in `f32 x, f32 y`; out `u64` pinger + the same two floats. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:507 (`0x1D5`).
/// `SMSG_LEVELUP_INFO` — `u32` new level + `u32` health gained + five power words + five stat words.
/// upstream: classic/src/game/Server/Opcodes.h:506 (`0x1D4`).
/// `CMSG_WRAP_ITEM` — four bytes: gift bag, gift slot, item bag, item slot.
/// upstream: classic/src/game/Server/Opcodes.h:505 (`0x1D3`).
pub const CMSG_WRAP_ITEM: ClientOpcode = ClientOpcode::new(0x01D3);

pub const SMSG_LEVELUP_INFO: ServerOpcode = ServerOpcode::new(0x01D4);

pub const MSG_MINIMAP_PING: ServerOpcode = ServerOpcode::new(0x01D5);

/// `SMSG_ENCHANTMENTLOG`: the combat-log line an item enchant writes — `{ u64 owner, u64 caster,
/// u32 item_entry, u32 enchant_id, u8 show_affiliation }`. Sent twice off ONE buffer upstream: to
/// the owner with the trailing byte `false`, then patched to `true` and broadcast to onlookers.
/// upstream: classic/src/game/Server/Opcodes.h:509 (`0x1D7`) — `Unit::SendEnchantmentLog`.
pub const SMSG_ENCHANTMENTLOG: ServerOpcode = ServerOpcode::new(0x01D7);

/// `SMSG_START_MIRROR_TIMER` — begins (or fully refreshes) a client breath/fatigue bar.
/// upstream: classic/src/game/Server/Opcodes.h:511 (`0x1D9`).
pub const SMSG_START_MIRROR_TIMER: ServerOpcode = ServerOpcode::new(0x01D9);

/// `SMSG_PAUSE_MIRROR_TIMER` — freezes a bar (unused: the client handler is bugged, so a full
/// `START` resend is sent instead, matching cmangos).
/// upstream: classic/src/game/Server/Opcodes.h:512 (`0x1DA`).
pub const SMSG_PAUSE_MIRROR_TIMER: ServerOpcode = ServerOpcode::new(0x01DA);

/// `SMSG_STOP_MIRROR_TIMER` — removes a client bar.
/// upstream: classic/src/game/Server/Opcodes.h:513 (`0x1DB`).
pub const SMSG_STOP_MIRROR_TIMER: ServerOpcode = ServerOpcode::new(0x01DB);

/// `SMSG_PONG`, for the wire-level read the test harness' `sent_opcodes` performs.
/// upstream: classic/src/game/Server/Opcodes.h:515 (`0x1DD`).
/// `CMSG_PING` — the keep-alive: `u32` sequence id + `u32` client latency estimate.
///
/// Read by `WorldSocket` itself rather than by a session handler, so it is served in BOTH the
/// character-select and in-world loops.
/// upstream: classic/src/game/Server/Opcodes.h:514 (`0x1DC`).
pub const CMSG_PING: ClientOpcode = ClientOpcode::new(0x01DC);
/// `CMSG_AUTH_SESSION` — the client's first world packet, sent in PLAINTEXT before the header
/// cipher is keyed: build, server id, account name, client seed, a 20-byte proof, then the
/// deflated addon list. Read by [`crate::auth_session::read_auth_session`], not by
/// `read_client_message` — the cipher does not exist yet when it arrives.
/// upstream: classic/src/game/Server/Opcodes.h:531 (`0x1ED`).
pub const CMSG_AUTH_SESSION: ClientOpcode = ClientOpcode::new(0x01ED);

pub const SMSG_PONG: ServerOpcode = ServerOpcode::new(0x01DD);

/// `SMSG_CLEAR_COOLDOWN` (u32 spell + u64 unit) — absent from the typed crate.
/// upstream: classic/src/game/Server/Opcodes.h:516 (`0x1DE`).
pub const SMSG_CLEAR_COOLDOWN: ServerOpcode = ServerOpcode::new(0x01DE);

/// `SMSG_GAMEOBJECT_PAGETEXT` — a goober object carries page text; the client then asks for the page.
/// upstream: classic/src/game/Server/Opcodes.h:517 (`0x1DF`).
pub const SMSG_GAMEOBJECT_PAGETEXT: ServerOpcode = ServerOpcode::new(0x01DF);

/// `SMSG_SPELL_DELAYED` (u64 caster + u32 delay ms) — absent from the typed crate.
/// upstream: classic/src/game/Server/Opcodes.h:520 (`0x1E2`).
/// `CMSG_SETSHEATHED` — weapon drawn or put away. `u32` `SheathState`.
/// upstream: classic/src/game/Server/Opcodes.h:518 (`0x1E0`).
pub const CMSG_SETSHEATHED: ClientOpcode = ClientOpcode::new(0x01E0);

pub const SMSG_SPELL_DELAYED: ServerOpcode = ServerOpcode::new(0x01E2);

/// `SMSG_ITEM_TIME_UPDATE` (body: `u64` item guid + `u32` remaining duration in seconds): the
/// client draws a time-limited item's countdown from this, not from `ITEM_FIELD_DURATION`.
/// upstream: classic/src/game/Server/Opcodes.h:528 (`0x1EA`) — `Item::SendTimeUpdate`.
pub const SMSG_ITEM_TIME_UPDATE: ServerOpcode = ServerOpcode::new(0x01EA);

/// `SMSG_ITEM_ENCHANT_TIME_UPDATE`.
/// upstream: classic/src/game/Server/Opcodes.h:529 (`0x1EB`).
pub const SMSG_ITEM_ENCHANT_TIME_UPDATE: ServerOpcode = ServerOpcode::new(0x01EB);

/// `SMSG_AUTH_RESPONSE`. Only the two **login-queue** shapes are hand-serialized (the ordinary
/// `AUTH_OK` and every error still go out through the typed message): the 1.12 wire's queued
/// response is a shape the typed crate does not model — see
/// [`auth_queued_body`](crate::auth_queued_body) and [`auth_ok_short_body`](crate::auth_ok_short_body).
/// upstream: classic/src/game/Server/Opcodes.h:532 (`0x1EE`).
/// `SMSG_AUTH_CHALLENGE` — `u32` server seed, sent UNENCRYPTED.
/// upstream: classic/src/game/Server/Opcodes.h:530 (`0x1EC`).
pub const SMSG_AUTH_CHALLENGE: ServerOpcode = ServerOpcode::new(0x01EC);

pub const SMSG_AUTH_RESPONSE: ServerOpcode = ServerOpcode::new(0x01EE);

/// Saves a guild's tabard emblem, or reports why not.
/// upstream: classic/src/game/Server/Opcodes.h:535 (`0x1F1`).
/// `CMSG_PET_CAST_SPELL` — `u64` pet guid + `u32` spell + a `SpellCastTargets` block.
/// upstream: classic/src/game/Server/Opcodes.h:534 (`0x1F0`).
pub const CMSG_PET_CAST_SPELL: ClientOpcode = ClientOpcode::new(0x01F0);

pub const MSG_SAVE_GUILD_EMBLEM: ServerOpcode = ServerOpcode::new(0x01F1);

/// Opens the tabard designer window.
/// upstream: classic/src/game/Server/Opcodes.h:536 (`0x1F2`).
pub const MSG_TABARDVENDOR_ACTIVATE: ServerOpcode = ServerOpcode::new(0x01F2);

/// `SMSG_PARTYKILLLOG` (`{ u64 killer, u64 victim }`): the killing blow, which the client turns
/// into the `PARTY_KILL` combat-log event and the "you have slain X" credit line.
/// upstream: classic/src/game/Server/Opcodes.h:539 (`0x1F5`) — `Unit::Kill`.
/// `CMSG_ZONEUPDATE` — the client believes it entered a new zone. `u32` zone id.
/// upstream: classic/src/game/Server/Opcodes.h:538 (`0x1F4`).
/// `SMSG_PLAY_SPELL_VISUAL` — `u64` FULL guid + `u32` `SpellVisualKit.dbc` index.
/// upstream: classic/src/game/Server/Opcodes.h:537 (`0x1F3`).
pub const SMSG_PLAY_SPELL_VISUAL: ServerOpcode = ServerOpcode::new(0x01F3);

pub const CMSG_ZONEUPDATE: ClientOpcode = ClientOpcode::new(0x01F4);

pub const SMSG_PARTYKILLLOG: ServerOpcode = ServerOpcode::new(0x01F5);

/// `SMSG_COMPRESSED_UPDATE_OBJECT`.
/// upstream: classic/src/game/Server/Opcodes.h:540 (`0x1F6`).
pub const SMSG_COMPRESSED_UPDATE_OBJECT: ServerOpcode = ServerOpcode::new(0x01F6);

/// `MSG_RANDOM_ROLL` — in `u32 min, u32 max`; out those two plus `u32 roll` and the roller's `u64` guid LAST. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:545 (`0x1FB`).
/// `SMSG_PLAY_SPELL_IMPACT` — `u64` FULL guid + `u32` `SpellVisualKit.dbc` index.
/// upstream: classic/src/game/Server/Opcodes.h:541 (`0x1F7`).
pub const SMSG_PLAY_SPELL_IMPACT: ServerOpcode = ServerOpcode::new(0x01F7);

/// `SMSG_EXPLORATION_EXPERIENCE` — `u32` area id + `u32` experience.
/// upstream: classic/src/game/Server/Opcodes.h:542 (`0x1F8`).
pub const SMSG_EXPLORATION_EXPERIENCE: ServerOpcode = ServerOpcode::new(0x01F8);

pub const MSG_RANDOM_ROLL: ServerOpcode = ServerOpcode::new(0x01FB);

/// `SMSG_ENVIRONMENTALDAMAGELOG` — the combat-log line for environmental damage.
/// upstream: classic/src/game/Server/Opcodes.h:546 (`0x1FC`).
pub const SMSG_ENVIRONMENTALDAMAGELOG: ServerOpcode = ServerOpcode::new(0x01FC);

/// `SMSG_REMOVED_SPELL` (u16 spell) — absent from the typed crate.
/// upstream: classic/src/game/Server/Opcodes.h:553 (`0x203`).
/// `CMSG_UNLEARN_SKILL` — abandon a profession. `u32` skill id.
/// upstream: classic/src/game/Server/Opcodes.h:552 (`0x202`).
pub const CMSG_UNLEARN_SKILL: ClientOpcode = ClientOpcode::new(0x0202);

pub const SMSG_REMOVED_SPELL: ServerOpcode = ServerOpcode::new(0x0203);

/// `CMSG_GMTICKET_CREATE` — filed a GM help ticket.
/// upstream: classic/src/game/Server/Opcodes.h:555 (`0x205`).
pub const CMSG_GMTICKET_CREATE: ClientOpcode = ClientOpcode::new(0x0205);

/// `SMSG_GMTICKET_CREATE` opcode.
/// upstream: classic/src/game/Server/Opcodes.h:556 (`0x206`).
pub const SMSG_GMTICKET_CREATE: ServerOpcode = ServerOpcode::new(0x0206);

/// `CMSG_GMTICKET_UPDATETEXT` — edited the text of the open ticket.
/// upstream: classic/src/game/Server/Opcodes.h:557 (`0x207`).
pub const CMSG_GMTICKET_UPDATETEXT: ClientOpcode = ClientOpcode::new(0x0207);

/// `SMSG_GMTICKET_UPDATETEXT` opcode.
/// upstream: classic/src/game/Server/Opcodes.h:558 (`0x208`).
pub const SMSG_GMTICKET_UPDATETEXT: ServerOpcode = ServerOpcode::new(0x0208);

/// `SMSG_ACCOUNT_DATA_TIMES`.
/// upstream: classic/src/game/Server/Opcodes.h:559 (`0x209`).
pub const SMSG_ACCOUNT_DATA_TIMES: ServerOpcode = ServerOpcode::new(0x0209);

/// `SMSG_UPDATE_ACCOUNT_DATA` (the request reply). No vanilla typed model exists in the message crate,
/// upstream: classic/src/game/Server/Opcodes.h:562 (`0x20C`).
/// `CMSG_REQUEST_ACCOUNT_DATA` — send one stored account blob back. `u32` data type.
/// upstream: classic/src/game/Server/Opcodes.h:560 (`0x20A`).
pub const CMSG_REQUEST_ACCOUNT_DATA: ClientOpcode = ClientOpcode::new(0x020A);

pub const SMSG_UPDATE_ACCOUNT_DATA: ServerOpcode = ServerOpcode::new(0x020C);

/// `CMSG_GMTICKET_GETTICKET` — an empty-bodied request for the open ticket, if any.
/// upstream: classic/src/game/Server/Opcodes.h:567 (`0x211`).
pub const CMSG_GMTICKET_GETTICKET: ClientOpcode = ClientOpcode::new(0x0211);

/// `SMSG_GMTICKET_GETTICKET` opcode.
/// upstream: classic/src/game/Server/Opcodes.h:568 (`0x212`).
pub const SMSG_GMTICKET_GETTICKET: ServerOpcode = ServerOpcode::new(0x0212);

/// `SMSG_GAMEOBJECT_SPAWN_ANIM` — plays a freshly summoned gameobject's spawn animation (a
/// hunter's trap or a Battle Standard rising out of the ground). Classic names it
/// `SMSG_GAMEOBJECT_SPAWN_ANIM_OBSOLETE` but still sends it from `Spell::EffectSummonObject` and
/// `Totem::Summon`.
/// upstream: classic/src/game/Server/Opcodes.h:570 (`0x214`).
pub const SMSG_GAMEOBJECT_SPAWN_ANIM: ServerOpcode = ServerOpcode::new(0x0214);

/// `SMSG_GAMEOBJECT_DESPAWN_ANIM` — plays a gameobject's despawn animation (a chest
/// closing, a door shutting) rather than snapping it out of the world.
/// upstream: classic/src/game/Server/Opcodes.h:571 (`0x215`).
pub const SMSG_GAMEOBJECT_DESPAWN_ANIM: ServerOpcode = ServerOpcode::new(0x0215);

/// `MSG_CORPSE_QUERY` — bidirectional: an empty request, answered with the corpse's location
/// (or a bare "not found" byte). See [`crate::server::death`].
/// upstream: classic/src/game/Server/Opcodes.h:572 (`0x216`).
pub const MSG_CORPSE_QUERY: ServerOpcode = ServerOpcode::new(0x0216);

/// `CMSG_GMTICKET_DELETETICKET` — abandoned the open ticket. Empty body.
/// upstream: classic/src/game/Server/Opcodes.h:573 (`0x217`).
pub const CMSG_GMTICKET_DELETETICKET: ClientOpcode = ClientOpcode::new(0x0217);

/// `SMSG_GMTICKET_DELETETICKET` opcode.
/// upstream: classic/src/game/Server/Opcodes.h:574 (`0x218`).
pub const SMSG_GMTICKET_DELETETICKET: ServerOpcode = ServerOpcode::new(0x0218);

/// `SMSG_CHAT_WRONG_FACTION`: whisper across factions (empty body).
/// upstream: classic/src/game/Server/Opcodes.h:575 (`0x219`).
pub const SMSG_CHAT_WRONG_FACTION: ServerOpcode = ServerOpcode::new(0x0219);

/// `CMSG_GMTICKET_SYSTEMSTATUS` — an empty-bodied poll for whether the ticket queue is open.
/// upstream: classic/src/game/Server/Opcodes.h:576 (`0x21A`).
pub const CMSG_GMTICKET_SYSTEMSTATUS: ClientOpcode = ClientOpcode::new(0x021A);

/// `SMSG_GMTICKET_SYSTEMSTATUS`.
/// upstream: classic/src/game/Server/Opcodes.h:577 (`0x21B`).
pub const SMSG_GMTICKET_SYSTEMSTATUS: ServerOpcode = ServerOpcode::new(0x021B);

/// `CMSG_SPIRIT_HEALER_ACTIVATE` — a ghost asks a spirit healer for resurrection.
/// upstream: classic/src/game/Server/Opcodes.h:578 (`0x21C`).
pub const CMSG_SPIRIT_HEALER_ACTIVATE: ClientOpcode = ClientOpcode::new(0x021C);

/// `SMSG_SET_REST_START`.
/// upstream: classic/src/game/Server/Opcodes.h:580 (`0x21E`).
pub const SMSG_SET_REST_START: ServerOpcode = ServerOpcode::new(0x021E);

/// `SMSG_SPIRIT_HEALER_CONFIRM` (body: `u64` spirit healer guid): pops the ghost's "return to
/// life here, with resurrection sickness?" box; accepting it sends `CMSG_SPIRIT_HEALER_ACTIVATE`.
/// upstream: classic/src/game/Server/Opcodes.h:584 (`0x222`) — `Spell::EffectDummy` (`case 17251`).
pub const SMSG_SPIRIT_HEALER_CONFIRM: ServerOpcode = ServerOpcode::new(0x0222);

/// A point-of-interest marker for the minimap.
/// upstream: classic/src/game/Server/Opcodes.h:586 (`0x224`).
pub const SMSG_GOSSIP_POI: ServerOpcode = ServerOpcode::new(0x0224);

/// `CMSG_GUILD_RANK` — `u32 rank_id` + `u32 rights` + cstring rank name.
/// upstream: classic/src/game/Server/Opcodes.h:599 (`0x231`).
/// `CMSG_CHAT_IGNORED` — a whisper was refused. `u64` FULL guid of the WHISPERER, not of the ignorer.
/// upstream: classic/src/game/Server/Opcodes.h:587 (`0x225`).
pub const CMSG_CHAT_IGNORED: ClientOpcode = ClientOpcode::new(0x0225);

pub const CMSG_GUILD_RANK: ClientOpcode = ClientOpcode::new(0x0231);

/// `CMSG_GUILD_ADD_RANK` — cstring rank name.
/// upstream: classic/src/game/Server/Opcodes.h:600 (`0x232`).
pub const CMSG_GUILD_ADD_RANK: ClientOpcode = ClientOpcode::new(0x0232);

/// `CMSG_GUILD_DEL_RANK` — empty body.
/// upstream: classic/src/game/Server/Opcodes.h:601 (`0x233`).
pub const CMSG_GUILD_DEL_RANK: ClientOpcode = ClientOpcode::new(0x0233);

/// `CMSG_GUILD_SET_PUBLIC_NOTE` — cstring target name + cstring note.
/// upstream: classic/src/game/Server/Opcodes.h:602 (`0x234`).
pub const CMSG_GUILD_SET_PUBLIC_NOTE: ClientOpcode = ClientOpcode::new(0x0234);

/// `CMSG_GUILD_SET_OFFICER_NOTE` — cstring target name + cstring note.
/// upstream: classic/src/game/Server/Opcodes.h:603 (`0x235`).
pub const CMSG_GUILD_SET_OFFICER_NOTE: ClientOpcode = ClientOpcode::new(0x0235);

/// `SMSG_LOGIN_VERIFY_WORLD`.
/// upstream: classic/src/game/Server/Opcodes.h:604 (`0x236`).
pub const SMSG_LOGIN_VERIFY_WORLD: ServerOpcode = ServerOpcode::new(0x0236);

/// `CMSG_SEND_MAIL` — compose a new mail from a mailbox.
/// upstream: classic/src/game/Server/Opcodes.h:606 (`0x238`).
pub const CMSG_SEND_MAIL: ClientOpcode = ClientOpcode::new(0x0238);

/// `SMSG_SEND_MAIL_RESULT` — the answer to any mailbox action, with a tail chosen by the action/error pair.
/// upstream: classic/src/game/Server/Opcodes.h:607 (`0x239`).
pub const SMSG_SEND_MAIL_RESULT: ServerOpcode = ServerOpcode::new(0x0239);

/// `CMSG_GET_MAIL_LIST` — asks a mailbox for its contents.
/// upstream: classic/src/game/Server/Opcodes.h:608 (`0x23A`).
pub const CMSG_GET_MAIL_LIST: ClientOpcode = ClientOpcode::new(0x023A);

/// `SMSG_MAIL_LIST_RESULT` — the mailbox contents; the sender field is a discriminated union on the message type.
/// upstream: classic/src/game/Server/Opcodes.h:609 (`0x23B`).
pub const SMSG_MAIL_LIST_RESULT: ServerOpcode = ServerOpcode::new(0x023B);

/// `CMSG_BATTLEFIELD_LIST` — the PvP frame asking which instances of one battleground are joinable.
/// upstream: classic/src/game/Server/Opcodes.h:610 (`0x23C`).
pub const CMSG_BATTLEFIELD_LIST: ClientOpcode = ClientOpcode::new(0x023C);

/// `SMSG_BATTLEFIELD_LIST`.
/// upstream: classic/src/game/Server/Opcodes.h:611 (`0x23D`).
pub const SMSG_BATTLEFIELD_LIST: ServerOpcode = ServerOpcode::new(0x023D);

/// `CMSG_ITEM_TEXT_QUERY` — asks for a mail's body text.
/// upstream: classic/src/game/Server/Opcodes.h:617 (`0x243`).
pub const CMSG_ITEM_TEXT_QUERY: ClientOpcode = ClientOpcode::new(0x0243);

/// `SMSG_ITEM_TEXT_QUERY_RESPONSE` — a mail body text, fetched separately from the list.
/// upstream: classic/src/game/Server/Opcodes.h:618 (`0x244`).
pub const SMSG_ITEM_TEXT_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x0244);

/// `CMSG_MAIL_TAKE_MONEY` — takes the attached money off a mail.
/// upstream: classic/src/game/Server/Opcodes.h:619 (`0x245`).
pub const CMSG_MAIL_TAKE_MONEY: ClientOpcode = ClientOpcode::new(0x0245);

/// `CMSG_MAIL_TAKE_ITEM` — takes the attached item off a mail.
/// upstream: classic/src/game/Server/Opcodes.h:620 (`0x246`).
pub const CMSG_MAIL_TAKE_ITEM: ClientOpcode = ClientOpcode::new(0x0246);

/// `CMSG_MAIL_MARK_AS_READ` — flips a mail's READ `checked` bit.
/// upstream: classic/src/game/Server/Opcodes.h:621 (`0x247`).
pub const CMSG_MAIL_MARK_AS_READ: ClientOpcode = ClientOpcode::new(0x0247);

/// `CMSG_MAIL_RETURN_TO_SENDER` — sends a mail back where it came from.
/// upstream: classic/src/game/Server/Opcodes.h:622 (`0x248`).
pub const CMSG_MAIL_RETURN_TO_SENDER: ClientOpcode = ClientOpcode::new(0x0248);

/// `CMSG_MAIL_DELETE` — deletes a mail outright.
/// upstream: classic/src/game/Server/Opcodes.h:623 (`0x249`).
pub const CMSG_MAIL_DELETE: ClientOpcode = ClientOpcode::new(0x0249);

/// `CMSG_MAIL_CREATE_TEXT_ITEM` — turns a mail's body into a permanent readable item.
/// upstream: classic/src/game/Server/Opcodes.h:624 (`0x24A`).
pub const CMSG_MAIL_CREATE_TEXT_ITEM: ClientOpcode = ClientOpcode::new(0x024A);

/// `SMSG_SPELLLOGMISS`.
/// upstream: classic/src/game/Server/Opcodes.h:625 (`0x24B`).
pub const SMSG_SPELLLOGMISS: ServerOpcode = ServerOpcode::new(0x024B);

/// `SMSG_SPELLLOGEXECUTE`. Hand-serialized (see [`crate::spell_log`]): the typed crate's model
/// hard-codes every effect's target count to `1` and writes the `SPELL_EFFECT_SUMMON` target as a
/// full guid where upstream writes a packed one.
/// upstream: classic/src/game/Server/Opcodes.h:626 (`0x24C`).
pub const SMSG_SPELLLOGEXECUTE: ServerOpcode = ServerOpcode::new(0x024C);

/// `SMSG_PERIODICAURALOG` — one periodic tick, with a tail chosen by the aura type.
/// See [`crate::server::combat_log`].
/// upstream: classic/src/game/Server/Opcodes.h:628 (`0x24E`).
pub const SMSG_PERIODICAURALOG: ServerOpcode = ServerOpcode::new(0x024E);

/// `SMSG_SPELLDAMAGESHIELD`.
/// upstream: classic/src/game/Server/Opcodes.h:629 (`0x24F`).
pub const SMSG_SPELLDAMAGESHIELD: ServerOpcode = ServerOpcode::new(0x024F);

/// `SMSG_SPELLNONMELEEDAMAGELOG` — the combat-log line for spell damage.
/// See [`crate::server::combat_log`].
/// upstream: classic/src/game/Server/Opcodes.h:630 (`0x250`).
pub const SMSG_SPELLNONMELEEDAMAGELOG: ServerOpcode = ServerOpcode::new(0x0250);

/// `SMSG_ZONE_UNDER_ATTACK`.
/// upstream: classic/src/game/Server/Opcodes.h:634 (`0x254`).
/// `CMSG_LEARN_TALENT` — `u32` talent id + `u32` requested rank.
/// upstream: classic/src/game/Server/Opcodes.h:631 (`0x251`).
pub const CMSG_LEARN_TALENT: ClientOpcode = ClientOpcode::new(0x0251);

pub const SMSG_ZONE_UNDER_ATTACK: ServerOpcode = ServerOpcode::new(0x0254);

/// `MSG_AUCTION_HELLO` — in `u64` auctioneer guid; out that guid + `u32` house id. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:635 (`0x255`).
pub const MSG_AUCTION_HELLO: ServerOpcode = ServerOpcode::new(0x0255);

/// `CMSG_AUCTION_SELL_ITEM` — `u64` auctioneer + `u64` item + `u32` bid + `u32` buyout + `u32` duration. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:636 (`0x256`).
pub const CMSG_AUCTION_SELL_ITEM: ClientOpcode = ClientOpcode::new(0x0256);

/// `CMSG_AUCTION_REMOVE_ITEM` — `u64` auctioneer + `u32` auction id. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:637 (`0x257`).
pub const CMSG_AUCTION_REMOVE_ITEM: ClientOpcode = ClientOpcode::new(0x0257);

/// `CMSG_AUCTION_LIST_OWNER_ITEMS` — `u64` auctioneer + `u32` page offset. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:639 (`0x259`).
pub const CMSG_AUCTION_LIST_OWNER_ITEMS: ClientOpcode = ClientOpcode::new(0x0259);

/// `CMSG_AUCTION_PLACE_BID` — `u64` auctioneer + `u32` auction id + `u32` price. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:640 (`0x25A`).
pub const CMSG_AUCTION_PLACE_BID: ClientOpcode = ClientOpcode::new(0x025A);

/// `SMSG_AUCTION_COMMAND_RESULT` — id, action, error, and a tail chosen by the ERROR. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:641 (`0x25B`).
pub const SMSG_AUCTION_COMMAND_RESULT: ServerOpcode = ServerOpcode::new(0x025B);

/// `SMSG_AUCTION_LIST_RESULT` — the search page. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:642 (`0x25C`).
pub const SMSG_AUCTION_LIST_RESULT: ServerOpcode = ServerOpcode::new(0x025C);

/// `SMSG_AUCTION_OWNER_LIST_RESULT` — the caller's own listings. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:643 (`0x25D`).
pub const SMSG_AUCTION_OWNER_LIST_RESULT: ServerOpcode = ServerOpcode::new(0x025D);

/// `SMSG_AUCTION_BIDDER_NOTIFICATION` — "you won" / "you were outbid". See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:644 (`0x25E`).
pub const SMSG_AUCTION_BIDDER_NOTIFICATION: ServerOpcode = ServerOpcode::new(0x025E);

/// `SMSG_AUCTION_OWNER_NOTIFICATION` — "your auction sold" / "your auction expired". See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:645 (`0x25F`).
pub const SMSG_AUCTION_OWNER_NOTIFICATION: ServerOpcode = ServerOpcode::new(0x025F);

/// `SMSG_PROCRESIST`.
/// upstream: classic/src/game/Server/Opcodes.h:646 (`0x260`).
pub const SMSG_PROCRESIST: ServerOpcode = ServerOpcode::new(0x0260);

/// `SMSG_DISPEL_FAILED` — full caster guid + full victim guid + one `u32` per aura the dispel
/// failed to strip. See [`crate::server::misc_notices`].
/// upstream: classic/src/game/Server/Opcodes.h:648 (`0x262`).
pub const SMSG_DISPEL_FAILED: ServerOpcode = ServerOpcode::new(0x0262);

/// `SMSG_SPELLORDAMAGE_IMMUNE`: a spell or damage effect did nothing because the target was
/// immune. Body is caster guid, target guid, spell id, and a log-format byte.
/// upstream: classic/src/game/Server/Opcodes.h:649 (`0x263`) — `Unit::SendSpellOrDamageImmune`.
pub const SMSG_SPELLORDAMAGE_IMMUNE: ServerOpcode = ServerOpcode::new(0x0263);

/// `CMSG_AUCTION_LIST_BIDDER_ITEMS` — `u64` auctioneer + `u32` page + a counted list of outbid auction ids. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:650 (`0x264`).
pub const CMSG_AUCTION_LIST_BIDDER_ITEMS: ClientOpcode = ClientOpcode::new(0x0264);

/// `SMSG_AUCTION_BIDDER_LIST_RESULT` — the auctions the caller is bidding on. See [`crate::server::auction`].
/// upstream: classic/src/game/Server/Opcodes.h:651 (`0x265`).
pub const SMSG_AUCTION_BIDDER_LIST_RESULT: ServerOpcode = ServerOpcode::new(0x0265);

/// `SMSG_SET_FLAT_SPELL_MODIFIER` — `u8` effect + `u8` op + `i32` value.
/// See [`crate::server::spell_mods`].
/// upstream: classic/src/game/Server/Opcodes.h:652 (`0x266`).
pub const SMSG_SET_FLAT_SPELL_MODIFIER: ServerOpcode = ServerOpcode::new(0x0266);

/// `SMSG_SET_PCT_SPELL_MODIFIER` — the same body as its flat sibling, under its own opcode.
/// See [`crate::server::spell_mods`].
/// upstream: classic/src/game/Server/Opcodes.h:653 (`0x267`).
pub const SMSG_SET_PCT_SPELL_MODIFIER: ServerOpcode = ServerOpcode::new(0x0267);

/// `CMSG_SET_AMMO` — `u32` ammo item entry. See [`crate::server::items`].
/// upstream: classic/src/game/Server/Opcodes.h:654 (`0x268`).
pub const CMSG_SET_AMMO: ClientOpcode = ClientOpcode::new(0x0268);

/// `SMSG_CORPSE_RECLAIM_DELAY` (body: `u32 delay_ms`): how long the client's resurrect button
/// stays greyed after releasing. The field is MILLISECONDS — the typed crate models it as
/// `Seconds` and would free the button ~1000x early, so this is hand-sent.
/// upstream: classic/src/game/Server/Opcodes.h:655 (`0x269`) — `Player::SendCorpseReclaimDelay`.
pub const SMSG_CORPSE_RECLAIM_DELAY: ServerOpcode = ServerOpcode::new(0x0269);

/// Cancelled a buff/debuff on the pet.
/// upstream: classic/src/game/Server/Opcodes.h:657 (`0x26B`).
/// `CMSG_SET_ACTIVE_MOVER` — `u64` FULL guid of the unit the client is driving.
/// upstream: classic/src/game/Server/Opcodes.h:656 (`0x26A`).
pub const CMSG_SET_ACTIVE_MOVER: ClientOpcode = ClientOpcode::new(0x026A);

pub const CMSG_PET_CANCEL_AURA: ClientOpcode = ClientOpcode::new(0x026B);

/// Lists the pets in a stable master's stalls.
/// upstream: classic/src/game/Server/Opcodes.h:661 (`0x26F`).
/// `CMSG_CANCEL_AUTO_REPEAT_SPELL` — stop the auto-repeat (wand/shoot) slot. EMPTY body.
///
/// The reference deliberately answers NOTHING: `SMSG_CANCEL_AUTO_REPEAT` back to the same client
/// makes it send this opcode again, forever.
/// upstream: classic/src/game/Server/Opcodes.h:659 (`0x26D`).
pub const CMSG_CANCEL_AUTO_REPEAT_SPELL: ClientOpcode = ClientOpcode::new(0x026D);

pub const MSG_LIST_STABLED_PETS: ServerOpcode = ServerOpcode::new(0x026F);

/// Stables the active pet.
/// upstream: classic/src/game/Server/Opcodes.h:662 (`0x270`).
pub const CMSG_STABLE_PET: ClientOpcode = ClientOpcode::new(0x0270);

/// Withdraws a stabled pet.
/// upstream: classic/src/game/Server/Opcodes.h:663 (`0x271`).
pub const CMSG_UNSTABLE_PET: ClientOpcode = ClientOpcode::new(0x0271);

/// Buys the next stable slot.
/// upstream: classic/src/game/Server/Opcodes.h:664 (`0x272`).
pub const CMSG_BUY_STABLE_SLOT: ClientOpcode = ClientOpcode::new(0x0272);

/// The outcome of a stable/unstable/buy-slot request.
/// upstream: classic/src/game/Server/Opcodes.h:665 (`0x273`).
pub const SMSG_STABLE_RESULT: ServerOpcode = ServerOpcode::new(0x0273);

/// `CMSG_STABLE_REVIVE_PET` — the stable UI's "revive" button. Inbound only, and the reference's
/// handler is a stub: `HandleStableRevivePet` reads nothing off the packet, changes no state and
/// sends no reply, so consuming the frame *is* the reference behaviour. It is declared here because
/// the dependency's vanilla `ClientOpcodeMessage` has no `0x0274` arm — without a number to match
/// on, the frame reaches the typed parser, fails to decode, and is logged as an unparsable packet
/// on every click.
///
/// upstream: classic/src/game/Server/Opcodes.h:666 (`0x274`);
/// classic/src/game/Entities/NPCHandler.cpp:872 `WorldSession::HandleStableRevivePet`
pub const CMSG_STABLE_REVIVE_PET: ClientOpcode = ClientOpcode::new(0x0274);

/// `MSG_QUEST_PUSH_RESULT`, used in both directions with the same body.
/// upstream: classic/src/game/Server/Opcodes.h:668 (`0x276`).
/// `CMSG_STABLE_SWAP_PET` — `u64` stable-master guid + `u32` pet number.
/// upstream: classic/src/game/Server/Opcodes.h:667 (`0x275`).
pub const CMSG_STABLE_SWAP_PET: ClientOpcode = ClientOpcode::new(0x0275);

pub const MSG_QUEST_PUSH_RESULT: ServerOpcode = ServerOpcode::new(0x0276);

/// `SMSG_PLAY_MUSIC` — `u32` sound id. See [`crate::server::sound`].
/// upstream: classic/src/game/Server/Opcodes.h:669 (`0x277`).
pub const SMSG_PLAY_MUSIC: ServerOpcode = ServerOpcode::new(0x0277);

/// `SMSG_PLAY_OBJECT_SOUND` — `u32` sound id + `u64` guid, in that order.
/// See [`crate::server::sound`].
/// upstream: classic/src/game/Server/Opcodes.h:670 (`0x278`).
pub const SMSG_PLAY_OBJECT_SOUND: ServerOpcode = ServerOpcode::new(0x0278);

/// `SMSG_SPELLDISPELLOG` — packed victim + packed caster + `u32` count + one `u32` per
/// dispelled spell. See [`crate::server::misc_notices`].
/// upstream: classic/src/game/Server/Opcodes.h:673 (`0x27B`).
/// `CMSG_REQUEST_PET_INFO` — re-send the pet or charm action bar. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:671 (`0x279`).
pub const CMSG_REQUEST_PET_INFO: ClientOpcode = ClientOpcode::new(0x0279);

/// `CMSG_FAR_SIGHT` — bind or release the far-sight camera. `u8` operation.
/// upstream: classic/src/game/Server/Opcodes.h:672 (`0x27A`).
pub const CMSG_FAR_SIGHT: ClientOpcode = ClientOpcode::new(0x027A);

pub const SMSG_SPELLDISPELLOG: ServerOpcode = ServerOpcode::new(0x027B);

/// `CMSG_GROUP_CHANGE_SUB_GROUP` — cstring member name + `u8` subgroup. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:676 (`0x27E`).
pub const CMSG_GROUP_CHANGE_SUB_GROUP: ClientOpcode = ClientOpcode::new(0x027E);

/// `CMSG_REQUEST_PARTY_MEMBER_STATS` — `u64` member guid; answered with `SMSG_PARTY_MEMBER_STATS_FULL`. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:677 (`0x27F`).
pub const CMSG_REQUEST_PARTY_MEMBER_STATS: ClientOpcode = ClientOpcode::new(0x027F);

/// `CMSG_GROUP_SWAP_SUB_GROUP` — two cstring member names. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:678 (`0x280`).
pub const CMSG_GROUP_SWAP_SUB_GROUP: ClientOpcode = ClientOpcode::new(0x0280);

/// Right-click move between bank and bags.
/// upstream: classic/src/game/Server/Opcodes.h:680 (`0x282`).
pub const CMSG_AUTOSTORE_BANK_ITEM: ClientOpcode = ClientOpcode::new(0x0282);

/// Right-click deposit into the bank.
/// upstream: classic/src/game/Server/Opcodes.h:681 (`0x283`).
pub const CMSG_AUTOBANK_ITEM: ClientOpcode = ClientOpcode::new(0x0283);

/// `MSG_QUERY_NEXT_MAIL_TIME` — bidirectional: an empty request, answered with one `f32`.
/// upstream: classic/src/game/Server/Opcodes.h:682 (`0x284`).
pub const MSG_QUERY_NEXT_MAIL_TIME: ServerOpcode = ServerOpcode::new(0x0284);

/// `SMSG_RECEIVED_MAIL` — new mail arrived; the body is a `uint32` upstream always writes as zero.
/// upstream: classic/src/game/Server/Opcodes.h:683 (`0x285`).
pub const SMSG_RECEIVED_MAIL: ServerOpcode = ServerOpcode::new(0x0285);

/// `SMSG_RAID_GROUP_ONLY`: `{ u32 homebindTimerMs, u32 error }`.
///
/// The name is a trap. Nothing in 1.12 uses this to say "raid group required" — the *only*
/// construction site in the reference is `Player::UpdateHomebindTime`, where it drives the client's
/// **eviction countdown** for a player standing in an instance they are no longer eligible for. The
/// first field is milliseconds until the player is thrown to their home bind (`0` retracts the
/// warning), and the second is an `ERR_RAID_GROUP_*` code that the reference comments as "error used
/// only when timer = 0" — it passes `ERR_RAID_GROUP_NONE` (`0`) on **both** the arm and the retract.
///
/// upstream: classic/src/game/Server/Opcodes.h:684 (`0x286`);
/// classic/src/game/Entities/Player.cpp:17694 `Player::UpdateHomebindTime`
pub const SMSG_RAID_GROUP_ONLY: ServerOpcode = ServerOpcode::new(0x0286);

/// `SMSG_PVP_CREDIT`.
/// upstream: classic/src/game/Server/Opcodes.h:690 (`0x28C`).
pub const SMSG_PVP_CREDIT: ServerOpcode = ServerOpcode::new(0x028C);

/// `SMSG_AUCTION_REMOVED_NOTIFICATION` (body: `u32` auction id + `u32` item entry + `u32` random
/// property id): the high bidder's "auction for X has been removed" line when the seller cancels.
/// upstream: classic/src/game/Server/Opcodes.h:691 (`0x28D`) —
/// `WorldSession::SendAuctionRemovedNotification`.
pub const SMSG_AUCTION_REMOVED_NOTIFICATION: ServerOpcode = ServerOpcode::new(0x028D);

/// `CMSG_GROUP_RAID_CONVERT` — empty body; turns the party into a raid. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:692 (`0x28E`).
pub const CMSG_GROUP_RAID_CONVERT: ClientOpcode = ClientOpcode::new(0x028E);

/// `CMSG_GROUP_ASSISTANT_LEADER` — `u64` member guid + `u8` flag, applied as `flag != 0`. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:693 (`0x28F`).
pub const CMSG_GROUP_ASSISTANT_LEADER: ClientOpcode = ClientOpcode::new(0x028F);

/// `CMSG_BUYBACK_ITEM` — buys a sold item back from the buyback ring.
/// upstream: classic/src/game/Server/Opcodes.h:694 (`0x290`).
pub const CMSG_BUYBACK_ITEM: ClientOpcode = ClientOpcode::new(0x0290);

/// `SMSG_MEETINGSTONE_SETQUEUE`: `{ u32 areaId, u8 status }`.
/// upstream: classic/src/game/Server/Opcodes.h:699 (`0x295`).
/// `CMSG_MEETINGSTONE_JOIN` — queue at a meeting stone. `u64` FULL guid of the stone.
/// upstream: classic/src/game/Server/Opcodes.h:696 (`0x292`).
/// `SMSG_SERVER_MESSAGE` — `u32` type + C-string.
/// upstream: classic/src/game/Server/Opcodes.h:695 (`0x291`).
pub const SMSG_SERVER_MESSAGE: ServerOpcode = ServerOpcode::new(0x0291);

pub const CMSG_MEETINGSTONE_JOIN: ClientOpcode = ClientOpcode::new(0x0292);

/// `CMSG_MEETINGSTONE_LEAVE` — leave the meeting-stone queue. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:697 (`0x293`).
pub const CMSG_MEETINGSTONE_LEAVE: ClientOpcode = ClientOpcode::new(0x0293);

pub const SMSG_MEETINGSTONE_SETQUEUE: ServerOpcode = ServerOpcode::new(0x0295);

/// `SMSG_MEETINGSTONE_COMPLETE`: empty body.
/// upstream: classic/src/game/Server/Opcodes.h:701 (`0x297`).
/// `CMSG_MEETINGSTONE_INFO` — re-send the meeting-stone queue status. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:700 (`0x296`).
pub const CMSG_MEETINGSTONE_INFO: ClientOpcode = ClientOpcode::new(0x0296);

pub const SMSG_MEETINGSTONE_COMPLETE: ServerOpcode = ServerOpcode::new(0x0297);

/// `SMSG_MEETINGSTONE_IN_PROGRESS`: empty body.
/// upstream: classic/src/game/Server/Opcodes.h:702 (`0x298`).
pub const SMSG_MEETINGSTONE_IN_PROGRESS: ServerOpcode = ServerOpcode::new(0x0298);

/// `SMSG_MEETINGSTONE_MEMBER_ADDED`: `{ u64 guid }`.
/// upstream: classic/src/game/Server/Opcodes.h:703 (`0x299`).
pub const SMSG_MEETINGSTONE_MEMBER_ADDED: ServerOpcode = ServerOpcode::new(0x0299);

/// `SMSG_CANCEL_AUTO_REPEAT` (empty body) — tells the client its own auto-repeat (Shoot/Auto Shot)
/// stopped. See [`crate::server::session`].
/// upstream: classic/src/game/Server/Opcodes.h:706 (`0x29C`).
/// `CMSG_CANCEL_GROWTH_AURA` — right-clicked off a growth aura. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:705 (`0x29B`).
pub const CMSG_CANCEL_GROWTH_AURA: ClientOpcode = ClientOpcode::new(0x029B);

pub const SMSG_CANCEL_AUTO_REPEAT: ServerOpcode = ServerOpcode::new(0x029C);

/// `SMSG_STANDSTATE_UPDATE` — `{ u8 state }`. See [`crate::server::session`].
/// upstream: classic/src/game/Server/Opcodes.h:707 (`0x29D`).
pub const SMSG_STANDSTATE_UPDATE: ServerOpcode = ServerOpcode::new(0x029D);

/// `SMSG_LOOT_ALL_PASSED` — nobody wanted the rolled item; the roll closes and it returns to the corpse.
/// upstream: classic/src/game/Server/Opcodes.h:708 (`0x29E`).
pub const SMSG_LOOT_ALL_PASSED: ServerOpcode = ServerOpcode::new(0x029E);

/// `SMSG_LOOT_ROLL_WON` — the roll resolved; names the winner and the winning roll.
/// upstream: classic/src/game/Server/Opcodes.h:709 (`0x29F`).
pub const SMSG_LOOT_ROLL_WON: ServerOpcode = ServerOpcode::new(0x029F);

/// `CMSG_LOOT_ROLL` — the player pressed Need / Greed / Pass on a group-loot roll.
/// upstream: classic/src/game/Server/Opcodes.h:710 (`0x2A0`).
pub const CMSG_LOOT_ROLL: ClientOpcode = ClientOpcode::new(0x02A0);

/// `SMSG_LOOT_START_ROLL`. Hand-serialized because the 1.12 body carries a trailing per-player
/// vote-mask byte the typed crate's model omits.
/// upstream: classic/src/game/Server/Opcodes.h:711 (`0x2A1`).
pub const SMSG_LOOT_START_ROLL: ServerOpcode = ServerOpcode::new(0x02A1);

/// `SMSG_LOOT_ROLL` — one roller's line in the roll window, echoed to every eligible roller.
/// upstream: classic/src/game/Server/Opcodes.h:712 (`0x2A2`).
pub const SMSG_LOOT_ROLL: ServerOpcode = ServerOpcode::new(0x02A2);

/// `CMSG_LOOT_MASTER_GIVE` — `u64` loot guid + `u8` slot + `u64` receiver guid. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:713 (`0x2A3`).
pub const CMSG_LOOT_MASTER_GIVE: ClientOpcode = ClientOpcode::new(0x02A3);

/// `SMSG_LOOT_MASTER_LIST` — `u8` count + that many `u64` guids. See [`crate::server::loot`].
/// upstream: classic/src/game/Server/Opcodes.h:714 (`0x2A4`).
pub const SMSG_LOOT_MASTER_LIST: ServerOpcode = ServerOpcode::new(0x02A4);

/// `SMSG_SET_FORCED_REACTIONS` — count then `(faction_id, rank)` u32 pairs.
/// upstream: classic/src/game/Server/Opcodes.h:715 (`0x2A5`).
pub const SMSG_SET_FORCED_REACTIONS: ServerOpcode = ServerOpcode::new(0x02A5);

/// `SMSG_SPELL_FAILED_OTHER`.
/// upstream: classic/src/game/Server/Opcodes.h:716 (`0x2A6`).
pub const SMSG_SPELL_FAILED_OTHER: ServerOpcode = ServerOpcode::new(0x02A6);

/// `CMSG_REPAIR_ITEM` — pays an NPC to repair one item, or everything (empty item guid).
/// upstream: classic/src/game/Server/Opcodes.h:718 (`0x2A8`).
pub const CMSG_REPAIR_ITEM: ClientOpcode = ClientOpcode::new(0x02A8);

/// `SMSG_CHAT_PLAYER_NOT_FOUND`: "No player named X is currently playing."
/// upstream: classic/src/game/Server/Opcodes.h:719 (`0x2A9`).
pub const SMSG_CHAT_PLAYER_NOT_FOUND: ServerOpcode = ServerOpcode::new(0x02A9);

/// Confirms a talent reset at a trainer.
/// upstream: classic/src/game/Server/Opcodes.h:720 (`0x2AA`).
pub const MSG_TALENT_WIPE_CONFIRM: ServerOpcode = ServerOpcode::new(0x02AA);

/// `SMSG_SUMMON_REQUEST`.
/// upstream: classic/src/game/Server/Opcodes.h:721 (`0x2AB`).
pub const SMSG_SUMMON_REQUEST: ServerOpcode = ServerOpcode::new(0x02AB);

/// `SMSG_PET_BROKEN` (empty body): a rebellious hunter pet has abandoned its owner outright. One
/// of the three `urand(0, 2)` outcomes when loyalty goes negative at the lowest rank; the other
/// two turn the pet aggressive or passive instead and send nothing.
/// upstream: classic/src/game/Server/Opcodes.h:725 (`0x2AF`) — `Pet::ModifyLoyalty`.
/// `CMSG_SUMMON_RESPONSE` — accepted a summon. `u64` FULL guid of the summoner.
/// upstream: classic/src/game/Server/Opcodes.h:722 (`0x2AC`).
pub const CMSG_SUMMON_RESPONSE: ClientOpcode = ClientOpcode::new(0x02AC);

/// `SMSG_MONSTER_MOVE_TRANSPORT` — a monster move whose mover stands on a transport: the mover's
/// packed guid, the transport's packed guid, then the `SMSG_MONSTER_MOVE` body in transport-local
/// coordinates.
/// upstream: classic/src/game/Server/Opcodes.h:724 (`0x2AE`) — `MoveSplineInit::Launch` / `Stop`.
pub const SMSG_MONSTER_MOVE_TRANSPORT: ServerOpcode = ServerOpcode::new(0x02AE);

pub const SMSG_PET_BROKEN: ServerOpcode = ServerOpcode::new(0x02AF);

/// `SMSG_FEIGN_DEATH_RESISTED` — an empty body.
/// upstream: classic/src/game/Server/Opcodes.h:730 (`0x2B4`).
/// `CMSG_SELF_RES` — Accept on the Soulstone / Reincarnation release popup. EMPTY body; the
/// spell to cast is the `PLAYER_SELF_RES_SPELL` the server armed at death.
/// upstream: classic/src/game/Server/Opcodes.h:729 (`0x2B3`).
pub const CMSG_SELF_RES: ClientOpcode = ClientOpcode::new(0x02B3);

pub const SMSG_FEIGN_DEATH_RESISTED: ServerOpcode = ServerOpcode::new(0x02B4);

/// The duel's pre-start countdown, in milliseconds.
/// upstream: classic/src/game/Server/Opcodes.h:733 (`0x2B7`).
pub const SMSG_DUEL_COUNTDOWN: ServerOpcode = ServerOpcode::new(0x02B7);

/// `SMSG_MEETINGSTONE_JOINFAILED`: `{ u8 status }`.
/// upstream: classic/src/game/Server/Opcodes.h:737 (`0x2BB`).
/// `CMSG_TOGGLE_HELM` — show/hide the helm. EMPTY body: the handler TOGGLES the flag rather
/// than being told a new value, so a lost frame flips the display the wrong way for good.
/// upstream: classic/src/game/Server/Opcodes.h:735 (`0x2B9`).
/// `SMSG_AREA_TRIGGER_MESSAGE` — `u32` length INCLUDING the terminator + C-string.
/// upstream: classic/src/game/Server/Opcodes.h:734 (`0x2B8`).
pub const SMSG_AREA_TRIGGER_MESSAGE: ServerOpcode = ServerOpcode::new(0x02B8);

pub const CMSG_TOGGLE_HELM: ClientOpcode = ClientOpcode::new(0x02B9);

/// `CMSG_TOGGLE_CLOAK` — show/hide the cloak. EMPTY body, and a toggle; see [`CMSG_TOGGLE_HELM`].
/// upstream: classic/src/game/Server/Opcodes.h:736 (`0x2BA`).
pub const CMSG_TOGGLE_CLOAK: ClientOpcode = ClientOpcode::new(0x02BA);

pub const SMSG_MEETINGSTONE_JOINFAILED: ServerOpcode = ServerOpcode::new(0x02BB);

/// `SMSG_PLAYER_SKINNED` — `{ u8 spirit_released }`, despite the C++'s `WorldPacket data(...,
/// 0)` reserve-capacity hint. See [`crate::server::session`].
/// upstream: classic/src/game/Server/Opcodes.h:738 (`0x2BC`).
pub const SMSG_PLAYER_SKINNED: ServerOpcode = ServerOpcode::new(0x02BC);

/// `SMSG_DURABILITY_DAMAGE_DEATH` — the empty packet popping the client's "your items lost
/// durability" warning.
/// upstream: classic/src/game/Server/Opcodes.h:739 (`0x2BD`).
pub const SMSG_DURABILITY_DAMAGE_DEATH: ServerOpcode = ServerOpcode::new(0x02BD);

/// `MSG_PETITION_RENAME` — bidirectional and, unlike `MSG_PETITION_DECLINE`, an echo: the
/// server writes back the same petition guid and new name it was sent. See
/// [`crate::server::petition`].
/// upstream: classic/src/game/Server/Opcodes.h:743 (`0x2C1`).
/// `CMSG_SET_ACTIONBAR_TOGGLES` — which extra action bars are shown. `u8` mask.
/// upstream: classic/src/game/Server/Opcodes.h:741 (`0x2BF`).
pub const CMSG_SET_ACTIONBAR_TOGGLES: ClientOpcode = ClientOpcode::new(0x02BF);

pub const MSG_PETITION_RENAME: ServerOpcode = ServerOpcode::new(0x02C1);

/// `SMSG_INIT_WORLD_STATES`.
/// upstream: classic/src/game/Server/Opcodes.h:744 (`0x2C2`).
pub const SMSG_INIT_WORLD_STATES: ServerOpcode = ServerOpcode::new(0x02C2);

/// `SMSG_UPDATE_WORLD_STATE`.
/// upstream: classic/src/game/Server/Opcodes.h:745 (`0x2C3`).
pub const SMSG_UPDATE_WORLD_STATE: ServerOpcode = ServerOpcode::new(0x02C3);

/// The `SMSG_ITEM_NAME_QUERY_RESPONSE` opcode. Hand-serialized: the typed crate's response omits the
/// 1.12 trailing `InventoryType` word.
/// upstream: classic/src/game/Server/Opcodes.h:747 (`0x2C5`).
/// `CMSG_ITEM_NAME_QUERY` — `u32` item entry + a `u64` guid the reference `read_skip`s.
/// upstream: classic/src/game/Server/Opcodes.h:746 (`0x2C4`).
pub const CMSG_ITEM_NAME_QUERY: ClientOpcode = ClientOpcode::new(0x02C4);

pub const SMSG_ITEM_NAME_QUERY_RESPONSE: ServerOpcode = ServerOpcode::new(0x02C5);

/// Why a pet command/spell could not be carried out.
/// upstream: classic/src/game/Server/Opcodes.h:748 (`0x2C6`).
pub const SMSG_PET_ACTION_FEEDBACK: ServerOpcode = ServerOpcode::new(0x02C6);

/// `SMSG_CHAR_RENAME` opcode. Hand-serialized so the failure path can carry the exact `CHAR_NAME_*`
/// byte (the typed `WorldResult` shifts those, see [`NameError`]); the success body is
/// `result(0x00) + guid(u64) + new_name(CString)`.
/// upstream: classic/src/game/Server/Opcodes.h:750 (`0x2C8`).
/// `CMSG_CHAR_RENAME` — `u64` FULL guid + C-string new name.
/// upstream: classic/src/game/Server/Opcodes.h:749 (`0x2C7`).
pub const CMSG_CHAR_RENAME: ClientOpcode = ClientOpcode::new(0x02C7);

pub const SMSG_CHAR_RENAME: ServerOpcode = ServerOpcode::new(0x02C8);

/// `CMSG_MOVE_SPLINE_DONE` — the client's end-of-spline ack. The reference reads it and does
/// nothing (landing is server-clocked), so this port never needs its fields.
/// upstream: classic/src/game/Server/Opcodes.h:751 (`0x2C9`) —
/// classic/src/game/Maps/TaxiHandler.cpp `WorldSession::HandleMoveSplineDoneOpcode`.
pub const CMSG_MOVE_SPLINE_DONE: ClientOpcode = ClientOpcode::new(0x02C9);

/// `SMSG_PLAY_SOUND` — `u32` sound id. Note the number: `0x2D2`, far from its
/// `SMSG_PLAY_MUSIC`/`SMSG_PLAY_OBJECT_SOUND` siblings at `0x277`/`0x278`.
/// See [`crate::server::sound`].
/// upstream: classic/src/game/Server/Opcodes.h:760 (`0x2D2`).
/// `CMSG_REQUEST_RAID_INFO` — the character screen's saved-instance list. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:755 (`0x2CD`).
pub const CMSG_REQUEST_RAID_INFO: ClientOpcode = ClientOpcode::new(0x02CD);

/// `CMSG_MOVE_TIME_SKIPPED` — `u64` FULL guid + `u32` milliseconds skipped.
/// upstream: classic/src/game/Server/Opcodes.h:756 (`0x2CE`).
pub const CMSG_MOVE_TIME_SKIPPED: ClientOpcode = ClientOpcode::new(0x02CE);

pub const SMSG_PLAY_SOUND: ServerOpcode = ServerOpcode::new(0x02D2);

/// `SMSG_RAID_INSTANCE_INFO` — `u32` count then map/seconds-left/instance per permanent save.
/// See [`crate::server::misc_notices`].
/// upstream: classic/src/game/Server/Opcodes.h:754 (`0x2CC`).
/// `SMSG_INSTANCE_SAVE_CREATED` — `u32`, always zero.
/// upstream: classic/src/game/Server/Opcodes.h:753 (`0x2CB`).
pub const SMSG_INSTANCE_SAVE_CREATED: ServerOpcode = ServerOpcode::new(0x02CB);

pub const SMSG_RAID_INSTANCE_INFO: ServerOpcode = ServerOpcode::new(0x02CC);

/// `CMSG_BATTLEFIELD_STATUS` — an empty-bodied poll for the state of every queue slot the player holds.
/// upstream: classic/src/game/Server/Opcodes.h:761 (`0x2D3`).
pub const CMSG_BATTLEFIELD_STATUS: ClientOpcode = ClientOpcode::new(0x02D3);

/// `SMSG_BATTLEFIELD_STATUS`.
/// upstream: classic/src/game/Server/Opcodes.h:762 (`0x2D4`).
pub const SMSG_BATTLEFIELD_STATUS: ServerOpcode = ServerOpcode::new(0x02D4);

/// `CMSG_BATTLEFIELD_PORT` — the answer to the "Enter Battle" prompt: enter, or drop the invitation.
/// upstream: classic/src/game/Server/Opcodes.h:763 (`0x2D5`).
pub const CMSG_BATTLEFIELD_PORT: ClientOpcode = ClientOpcode::new(0x02D5);

/// `MSG_INSPECT_HONOR_STATS` (the honor-sheet reply). Hand-sent because the typed crate re-encodes
/// the rank fields through its `PvpRank` enum (slot space 0..19), whereas the classic reply sends
/// the *visual* rank as a raw `int8` and puts the rank-progress bar byte first — a different byte
/// layout.
/// upstream: classic/src/game/Server/Opcodes.h:764 (`0x2D6`).
pub const MSG_INSPECT_HONOR_STATS: ServerOpcode = ServerOpcode::new(0x02D6);

/// `CMSG_BATTLEMASTER_HELLO` — talked to a battlemaster, which opens the battleground list.
/// upstream: classic/src/game/Server/Opcodes.h:765 (`0x2D7`).
pub const CMSG_BATTLEMASTER_HELLO: ClientOpcode = ClientOpcode::new(0x02D7);

/// `SMSG_FORCE_WALK_SPEED_CHANGE` — the `SetSpeed2Opc_table[MOVE_WALK]` forced half, sent to the
/// controlling client: packed guid + move counter + speed.
/// upstream: classic/src/game/Server/Opcodes.h:768 (`0x2DA`) — `Unit::SetSpeedRate`.
pub const SMSG_FORCE_WALK_SPEED_CHANGE: ServerOpcode = ServerOpcode::new(0x02DA);

/// `MSG_PVP_LOG_DATA` — the battleground scoreboard, both the client request and the server reply.
/// upstream: classic/src/game/Server/Opcodes.h:774 (`0x2E0`).
pub const MSG_PVP_LOG_DATA: ServerOpcode = ServerOpcode::new(0x02E0);

/// `CMSG_LEAVE_BATTLEFIELD` — left the match from inside it.
/// upstream: classic/src/game/Server/Opcodes.h:775 (`0x2E1`).
pub const CMSG_LEAVE_BATTLEFIELD: ClientOpcode = ClientOpcode::new(0x02E1);

/// `CMSG_AREA_SPIRIT_HEALER_QUERY` — asks a battleground spirit healer when the next mass resurrection lands.
/// upstream: classic/src/game/Server/Opcodes.h:776 (`0x2E2`).
pub const CMSG_AREA_SPIRIT_HEALER_QUERY: ClientOpcode = ClientOpcode::new(0x02E2);

/// `CMSG_AREA_SPIRIT_HEALER_QUEUE` — joins that healer's resurrection queue.
/// upstream: classic/src/game/Server/Opcodes.h:777 (`0x2E3`).
pub const CMSG_AREA_SPIRIT_HEALER_QUEUE: ClientOpcode = ClientOpcode::new(0x02E3);

/// `SMSG_AREA_SPIRIT_HEALER_TIME` — the time until the next spirit-healer resurrection.
/// upstream: classic/src/game/Server/Opcodes.h:778 (`0x2E4`).
pub const SMSG_AREA_SPIRIT_HEALER_TIME: ServerOpcode = ServerOpcode::new(0x02E4);

/// `SMSG_GROUP_JOINED_BATTLEGROUND`.
/// upstream: classic/src/game/Server/Opcodes.h:782 (`0x2E8`).
/// `CMSG_WARDEN_DATA` — the client's reply to a Warden challenge. An OPAQUE body: the stock build hands it to `NullSessionAnticheat::WardenPacket`, whose body is `{}`.
/// upstream: classic/src/game/Server/Opcodes.h:781 (`0x2E7`).
pub const CMSG_WARDEN_DATA: ClientOpcode = ClientOpcode::new(0x02E7);

pub const SMSG_GROUP_JOINED_BATTLEGROUND: ServerOpcode = ServerOpcode::new(0x02E8);

/// `MSG_BATTLEGROUND_PLAYER_POSITIONS` — the flag-carrier / teammate minimap positions.
/// upstream: classic/src/game/Server/Opcodes.h:783 (`0x2E9`).
pub const MSG_BATTLEGROUND_PLAYER_POSITIONS: ServerOpcode = ServerOpcode::new(0x02E9);

/// Ordered the pet to stop attacking.
/// upstream: classic/src/game/Server/Opcodes.h:784 (`0x2EA`).
pub const CMSG_PET_STOP_ATTACK: ClientOpcode = ClientOpcode::new(0x02EA);

/// `SMSG_BINDER_CONFIRM` — the innkeeper's "make this your home?" question. Selecting the gossip line only sends THIS; the bind happens on the client's `CMSG_BINDER_ACTIVATE` answer.
/// upstream: classic/src/game/Server/Opcodes.h:785 (`0x2EB`).
pub const SMSG_BINDER_CONFIRM: ServerOpcode = ServerOpcode::new(0x02EB);

/// `SMSG_BATTLEGROUND_PLAYER_JOINED` — the live "someone joined your side" notice, broadcast to the
/// joiner's team as they arrive on the battleground map. Body: the plain (unpacked) `u64` guid.
/// upstream: classic/src/game/Server/Opcodes.h:786 (`0x2EC`).
pub const SMSG_BATTLEGROUND_PLAYER_JOINED: ServerOpcode = ServerOpcode::new(0x02EC);

/// `SMSG_BATTLEGROUND_PLAYER_LEFT` — the live "someone left your side" notice, broadcast to the
/// leaver's team as they are removed from the match. Body: the plain (unpacked) `u64` guid.
/// upstream: classic/src/game/Server/Opcodes.h:787 (`0x2ED`).
pub const SMSG_BATTLEGROUND_PLAYER_LEFT: ServerOpcode = ServerOpcode::new(0x02ED);

/// `CMSG_BATTLEMASTER_JOIN` — queued for a battleground, alone or as a party.
/// upstream: classic/src/game/Server/Opcodes.h:788 (`0x2EE`).
pub const CMSG_BATTLEMASTER_JOIN: ClientOpcode = ClientOpcode::new(0x02EE);

/// `SMSG_PARTY_MEMBER_STATS_FULL` — the full party-frame snapshot answering
/// `SMSG_ADDON_INFO`.
/// upstream: classic/src/game/Server/Opcodes.h:789 (`0x2EF`).
pub const SMSG_ADDON_INFO: ServerOpcode = ServerOpcode::new(0x02EF);

/// Reset the pet's learned spells for a fee.
/// upstream: classic/src/game/Server/Opcodes.h:790 (`0x2F0`).
pub const CMSG_PET_UNLEARN: ClientOpcode = ClientOpcode::new(0x02F0);

/// `CMSG_REQUEST_PARTY_MEMBER_STATS` (`0x27F`). **Distinct from `SMSG_PARTY_MEMBER_STATS`
/// (`0x07E`)**, which is the incremental changed-fields packet.
/// upstream: classic/src/game/Server/Opcodes.h:792 (`0x2F2`).
pub const SMSG_PARTY_MEMBER_STATS_FULL: ServerOpcode = ServerOpcode::new(0x02F2);

/// `SMSG_WEATHER`. Hand-serialized because the typed crate's model omits the 1.12 sound word.
/// upstream: classic/src/game/Server/Opcodes.h:794 (`0x2F4`).
pub const SMSG_WEATHER: ServerOpcode = ServerOpcode::new(0x02F4);

/// `SMSG_RAID_INSTANCE_MESSAGE` (body: `u32 type`, `u32 map`, `u32 seconds_left`) — the raid
/// global-reset notice. See [`crate::raid_reset`] for the type ladder.
/// upstream: classic/src/game/Server/Opcodes.h:800 (`0x2FA`) — `Player::SendInstanceResetWarning`.
pub const SMSG_RAID_INSTANCE_MESSAGE: ServerOpcode = ServerOpcode::new(0x02FA);

/// `CMSG_GUILD_INFO_TEXT` — cstring guild info text.
/// upstream: classic/src/game/Server/Opcodes.h:802 (`0x2FC`).
pub const CMSG_GUILD_INFO_TEXT: ClientOpcode = ClientOpcode::new(0x02FC);

/// `SMSG_SPLINE_SET_RUN_SPEED` — the `SetSpeed2Opc_table[MOVE_RUN]` broadcast half, sent to
/// everyone who sees a client-controlled unit's un-forced speed change. Body: packed guid + the
/// new yd/s. See [`crate::server::movement_force`].
/// upstream: classic/src/game/Server/Opcodes.h:804 (`0x2FE`).
pub const SMSG_SPLINE_SET_RUN_SPEED: ServerOpcode = ServerOpcode::new(0x02FE);

/// `SMSG_SPLINE_SET_RUN_BACK_SPEED` — the `SetSpeed2Opc_table[MOVE_RUN_BACK]` broadcast half, sent
/// to everyone who sees a server-driven unit. Body: packed guid + the new yd/s.
/// Hand-assembled: the typed crate has no vanilla `SMSG_SPLINE_SET_RUN_BACK_SPEED` message.
/// upstream: classic/src/game/Server/Opcodes.h:805 (`0x2FF`).
pub const SMSG_SPLINE_SET_RUN_BACK_SPEED: ServerOpcode = ServerOpcode::new(0x02FF);

/// `SMSG_SPLINE_SET_SWIM_SPEED` — the `SetSpeed2Opc_table[MOVE_SWIM]` broadcast half, same shape
/// as [`SMSG_SPLINE_SET_RUN_SPEED`].
/// upstream: classic/src/game/Server/Opcodes.h:806 (`0x300`).
pub const SMSG_SPLINE_SET_SWIM_SPEED: ServerOpcode = ServerOpcode::new(0x0300);

/// `SMSG_SPLINE_SET_WALK_SPEED` — the `SetSpeed2Opc_table[MOVE_WALK]` broadcast half: packed guid +
/// speed. upstream: classic/src/game/Server/Opcodes.h:807 (`0x301`) — `Unit::SetSpeedRate`.
pub const SMSG_SPLINE_SET_WALK_SPEED: ServerOpcode = ServerOpcode::new(0x0301);

/// `SMSG_SPLINE_MOVE_UNROOT` — the un-root a non-client-controlled unit broadcasts. Body: the
/// packed guid, nothing else. **Its `ROOT` twin is `0x31A`, not the adjacent `0x303`** (which is
/// `SMSG_SPLINE_SET_TURN_RATE`) — which is exactly why both numbers live here and nowhere else.
/// upstream: classic/src/game/Server/Opcodes.h:810 (`0x304`).
pub const SMSG_SPLINE_MOVE_UNROOT: ServerOpcode = ServerOpcode::new(0x0304);

/// `SMSG_SPLINE_MOVE_FEATHER_FALL`.
/// upstream: classic/src/game/Server/Opcodes.h:811 (`0x305`).
pub const SMSG_SPLINE_MOVE_FEATHER_FALL: ServerOpcode = ServerOpcode::new(0x0305);

/// `SMSG_SPLINE_MOVE_NORMAL_FALL`.
/// upstream: classic/src/game/Server/Opcodes.h:812 (`0x306`).
pub const SMSG_SPLINE_MOVE_NORMAL_FALL: ServerOpcode = ServerOpcode::new(0x0306);

/// `SMSG_SPLINE_MOVE_SET_HOVER`.
/// upstream: classic/src/game/Server/Opcodes.h:813 (`0x307`).
pub const SMSG_SPLINE_MOVE_SET_HOVER: ServerOpcode = ServerOpcode::new(0x0307);

/// `SMSG_SPLINE_MOVE_UNSET_HOVER`.
/// upstream: classic/src/game/Server/Opcodes.h:814 (`0x308`).
pub const SMSG_SPLINE_MOVE_UNSET_HOVER: ServerOpcode = ServerOpcode::new(0x0308);

/// `SMSG_SPLINE_MOVE_WATER_WALK`.
/// upstream: classic/src/game/Server/Opcodes.h:815 (`0x309`).
pub const SMSG_SPLINE_MOVE_WATER_WALK: ServerOpcode = ServerOpcode::new(0x0309);

/// `SMSG_SPLINE_MOVE_LAND_WALK`.
/// upstream: classic/src/game/Server/Opcodes.h:816 (`0x30A`).
pub const SMSG_SPLINE_MOVE_LAND_WALK: ServerOpcode = ServerOpcode::new(0x030A);

/// `SMSG_SPLINE_MOVE_SET_RUN_MODE` (body: packed guid): a server-driven unit's walk flag cleared.
/// upstream: classic/src/game/Server/Opcodes.h:819 (`0x30D`) — `Creature::SetWalk`.
pub const SMSG_SPLINE_MOVE_SET_RUN_MODE: ServerOpcode = ServerOpcode::new(0x030D);

/// `SMSG_SPLINE_MOVE_SET_WALK_MODE` (body: packed guid): a server-driven unit's walk flag set.
/// upstream: classic/src/game/Server/Opcodes.h:820 (`0x30E`) — `Creature::SetWalk`.
pub const SMSG_SPLINE_MOVE_SET_WALK_MODE: ServerOpcode = ServerOpcode::new(0x030E);

/// `CMSG_ACTIVATETAXIEXPRESS` — flies a multi-node chain: a guid, a total cost, then that many
/// node ids.
/// upstream: classic/src/game/Server/Opcodes.h:824 (`0x312`).
pub const CMSG_ACTIVATETAXIEXPRESS: ClientOpcode = ClientOpcode::new(0x0312);

/// `MSG_MOVE_TIME_SKIPPED` — the *outbound* relay of a client clock jump. The inbound
/// `CMSG_MOVE_TIME_SKIPPED` the client sends is a different opcode (`0x2CE`).
/// upstream: classic/src/game/Server/Opcodes.h:831 (`0x319`).
pub const MSG_MOVE_TIME_SKIPPED: ServerOpcode = ServerOpcode::new(0x0319);

/// `SMSG_SPLINE_MOVE_ROOT` — the root a non-client-controlled unit broadcasts. Body: the packed
/// guid, nothing else. See [`SMSG_SPLINE_MOVE_UNROOT`] (`0x304`) for why the pair is split.
/// upstream: classic/src/game/Server/Opcodes.h:832 (`0x31A`).
pub const SMSG_SPLINE_MOVE_ROOT: ServerOpcode = ServerOpcode::new(0x031A);

/// `SMSG_INVALIDATE_PLAYER` (body: the 8-byte guid). Tells a client to drop that player from its
/// local name cache, so a rename is picked up rather than served stale from the client's own
/// `CMSG_NAME_QUERY` cache.
/// upstream: classic/src/game/Server/Opcodes.h:834 (`0x31C`) — `World::InvalidatePlayerDataToAllClient`.
pub const SMSG_INVALIDATE_PLAYER: ServerOpcode = ServerOpcode::new(0x031C);

/// `SMSG_INSTANCE_RESET` (body: `u32 map`). upstream: `Player::SendResetInstanceSuccess`.
/// upstream: classic/src/game/Server/Opcodes.h:836 (`0x31E`).
/// `CMSG_RESET_INSTANCES` — the "Reset all instances" menu item. EMPTY body.
/// upstream: classic/src/game/Server/Opcodes.h:835 (`0x31D`).
pub const CMSG_RESET_INSTANCES: ClientOpcode = ClientOpcode::new(0x031D);

pub const SMSG_INSTANCE_RESET: ServerOpcode = ServerOpcode::new(0x031E);

/// `SMSG_INSTANCE_RESET_FAILED` (body: `u32 reason`, `u32 map`).
/// upstream: classic/src/game/Server/Opcodes.h:837 (`0x31F`).
pub const SMSG_INSTANCE_RESET_FAILED: ServerOpcode = ServerOpcode::new(0x031F);

/// `SMSG_UPDATE_LAST_INSTANCE` (body: `u32 map`): one packet per permanently-bound instance,
/// pushed on every successful far teleport. Sent only when [`SMSG_UPDATE_INSTANCE_OWNERSHIP`]
/// reported a bind.
/// upstream: classic/src/game/Server/Opcodes.h:838 (`0x320`) — `Player::SendSavedInstances`.
pub const SMSG_UPDATE_LAST_INSTANCE: ServerOpcode = ServerOpcode::new(0x0320);

/// `MSG_RAID_TARGET_UPDATE` — raid marker icons; the body shape is chosen by a leading tag/sentinel in both directions. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:839 (`0x321`).
pub const MSG_RAID_TARGET_UPDATE: ServerOpcode = ServerOpcode::new(0x0321);

/// `SMSG_PET_UNLEARN_CONFIRM` — a FULL `u64` pet guid + `u32` reset cost, not a packed guid.
/// See [`crate::server::misc_notices`].
/// upstream: classic/src/game/Server/Opcodes.h:791 (`0x2F1`).
pub const SMSG_PET_UNLEARN_CONFIRM: ServerOpcode = ServerOpcode::new(0x02F1);

/// `MSG_RAID_READY_CHECK` — an EMPTY body starts a check; a non-empty one answers it. See [`crate::server::group`].
/// upstream: classic/src/game/Server/Opcodes.h:840 (`0x322`).
pub const MSG_RAID_READY_CHECK: ServerOpcode = ServerOpcode::new(0x0322);

/// `SMSG_EXPECTED_SPAM_RECORDS` — `u32` count + one cstring per record.
/// See [`crate::server::misc_notices`].
/// upstream: classic/src/game/Server/Opcodes.h:856 (`0x332`).
pub const SMSG_EXPECTED_SPAM_RECORDS: ServerOpcode = ServerOpcode::new(0x0332);

/// `SMSG_PET_ACTION_SOUND` — `u64` guid + `u32` talk id, the OPPOSITE order to
/// `SMSG_PLAY_OBJECT_SOUND`'s id-then-guid. See [`crate::server::sound`].
/// upstream: classic/src/game/Server/Opcodes.h:842 (`0x324`).
pub const SMSG_PET_ACTION_SOUND: ServerOpcode = ServerOpcode::new(0x0324);

/// `SMSG_PET_DISMISS_SOUND` (body: `u32` sound id + `f32` x/y/z): a pet's dismissal sound played at
/// a point. upstream: classic/src/game/Server/Opcodes.h:843 (`0x325`) — `Unit::SendPetDismiss`.
pub const SMSG_PET_DISMISS_SOUND: ServerOpcode = ServerOpcode::new(0x0325);

/// `CMSG_GMSURVEY_SUBMIT` — the satisfaction survey shown after a GM closes a ticket.
/// upstream: classic/src/game/Server/Opcodes.h:848 (`0x32A`).
pub const CMSG_GMSURVEY_SUBMIT: ClientOpcode = ClientOpcode::new(0x032A);

/// `SMSG_UPDATE_INSTANCE_OWNERSHIP` (body: `u32 has_any_permanent_bind`, 0 or 1): pushed
/// unconditionally on every successful far teleport, ahead of the per-bind
/// [`SMSG_UPDATE_LAST_INSTANCE`] run.
/// upstream: classic/src/game/Server/Opcodes.h:849 (`0x32B`) — `Player::SendSavedInstances`.
pub const SMSG_UPDATE_INSTANCE_OWNERSHIP: ServerOpcode = ServerOpcode::new(0x032B);

/// `SMSG_SPELLINSTAKILLLOG` (`{ u64 victim, u32 spell }`): the combat-log line an instant-kill
/// effect writes, broadcast to the caster's observers *before* the damage lands.
/// upstream: classic/src/game/Server/Opcodes.h:853 (`0x32F`) — `Spell::EffectInstaKill`.
pub const SMSG_SPELLINSTAKILLLOG: ServerOpcode = ServerOpcode::new(0x032F);

/// `SMSG_SPELL_UPDATE_CHAIN_TARGETS` (body: `u64` caster + `u32` spell + `u32` count + `count`
/// raw `u64` target guids, the channel target first): the beam list an `IS_CHANNELED` spell draws.
/// upstream: classic/src/game/Server/Opcodes.h:854 (`0x330`) — `Spell::SendChannelStart`.
pub const SMSG_SPELL_UPDATE_CHAIN_TARGETS: ServerOpcode = ServerOpcode::new(0x0330);

/// `SMSG_DEFENSE_MESSAGE`.
/// upstream: classic/src/game/Server/Opcodes.h:865 (`0x33B`).
pub const SMSG_DEFENSE_MESSAGE: ServerOpcode = ServerOpcode::new(0x033B);

#[cfg(test)]
mod tests {
    use super::*;

    /// Names every constant this module declares, paired with its own spelling, so the tests
    /// below can talk about a number and say which symbol owns it.
    macro_rules! declared {
        ($($name:ident),+ $(,)?) => { &[$(($name.get(), stringify!($name))),+] };
    }

    /// The whole table, in declaration order.
    const DECLARED: &[(u16, &str)] = declared![
        CMSG_WORLD_TELEPORT,
        CMSG_CHAR_CREATE,
        CMSG_CHAR_ENUM,
        CMSG_CHAR_DELETE,
        CMSG_PLAYER_LOGIN,
        SMSG_NEW_WORLD,
        SMSG_TRANSFER_PENDING,
        SMSG_TRANSFER_ABORTED,
        SMSG_CHARACTER_LOGIN_FAILED,
        SMSG_LOGIN_SETTIMESPEED,
        CMSG_PLAYER_LOGOUT,
        CMSG_LOGOUT_REQUEST,
        SMSG_LOGOUT_RESPONSE,
        SMSG_LOGOUT_COMPLETE,
        CMSG_LOGOUT_CANCEL,
        CMSG_NAME_QUERY,
        CMSG_PET_NAME_QUERY,
        SMSG_PET_NAME_QUERY_RESPONSE,
        CMSG_ITEM_QUERY_SINGLE,
        CMSG_QUEST_QUERY,
        CMSG_GAMEOBJECT_QUERY,
        CMSG_CREATURE_QUERY,
        SMSG_CREATURE_QUERY_RESPONSE,
        CMSG_WHO,
        SMSG_WHO,
        CMSG_WHOIS,
        SMSG_WHOIS,
        CMSG_FRIEND_LIST,
        SMSG_FRIEND_LIST,
        SMSG_FRIEND_STATUS,
        CMSG_ADD_FRIEND,
        CMSG_DEL_FRIEND,
        SMSG_IGNORE_LIST,
        CMSG_ADD_IGNORE,
        CMSG_DEL_IGNORE,
        CMSG_GROUP_INVITE,
        SMSG_GROUP_INVITE,
        CMSG_GROUP_ACCEPT,
        CMSG_GROUP_DECLINE,
        SMSG_GROUP_DECLINE,
        CMSG_GROUP_UNINVITE,
        CMSG_GROUP_UNINVITE_GUID,
        SMSG_GROUP_UNINVITE,
        CMSG_GROUP_SET_LEADER,
        SMSG_GROUP_SET_LEADER,
        CMSG_LOOT_METHOD,
        CMSG_GROUP_DISBAND,
        SMSG_GROUP_LIST,
        SMSG_PARTY_MEMBER_STATS,
        SMSG_PARTY_COMMAND_RESULT,
        CMSG_GUILD_CREATE,
        CMSG_GUILD_INVITE,
        SMSG_GUILD_INVITE,
        CMSG_GUILD_ACCEPT,
        CMSG_GUILD_DECLINE,
        SMSG_GUILD_DECLINE,
        CMSG_GUILD_INFO,
        SMSG_GUILD_INFO,
        CMSG_GUILD_ROSTER,
        SMSG_GUILD_ROSTER,
        CMSG_GUILD_PROMOTE,
        CMSG_GUILD_DEMOTE,
        CMSG_GUILD_LEAVE,
        CMSG_GUILD_REMOVE,
        CMSG_GUILD_DISBAND,
        CMSG_GUILD_LEADER,
        CMSG_GUILD_MOTD,
        SMSG_GUILD_EVENT,
        SMSG_GUILD_COMMAND_RESULT,
        CMSG_MESSAGECHAT,
        SMSG_MESSAGECHAT,
        CMSG_JOIN_CHANNEL,
        CMSG_LEAVE_CHANNEL,
        SMSG_CHANNEL_NOTIFY,
        CMSG_CHANNEL_LIST,
        SMSG_CHANNEL_LIST,
        CMSG_CHANNEL_PASSWORD,
        CMSG_CHANNEL_SET_OWNER,
        CMSG_CHANNEL_OWNER,
        CMSG_CHANNEL_MODERATOR,
        CMSG_CHANNEL_UNMODERATOR,
        CMSG_CHANNEL_MUTE,
        CMSG_CHANNEL_UNMUTE,
        CMSG_CHANNEL_INVITE,
        CMSG_CHANNEL_KICK,
        CMSG_CHANNEL_BAN,
        CMSG_CHANNEL_UNBAN,
        CMSG_CHANNEL_ANNOUNCEMENTS,
        CMSG_CHANNEL_MODERATE,
        SMSG_UPDATE_OBJECT,
        SMSG_DESTROY_OBJECT,
        CMSG_USE_ITEM,
        CMSG_OPEN_ITEM,
        CMSG_READ_ITEM,
        SMSG_READ_ITEM_OK,
        SMSG_READ_ITEM_FAILED,
        SMSG_ITEM_COOLDOWN,
        CMSG_GAMEOBJ_USE,
        SMSG_GAMEOBJECT_CUSTOM_ANIM,
        CMSG_AREATRIGGER,
        MSG_MOVE_START_FORWARD,
        MSG_MOVE_JUMP,
        MSG_MOVE_TELEPORT,
        MSG_MOVE_TELEPORT_ACK,
        MSG_MOVE_FALL_LAND,
        MSG_MOVE_WORLDPORT_ACK,
        SMSG_MONSTER_MOVE,
        SMSG_MOVE_WATER_WALK,
        SMSG_MOVE_LAND_WALK,
        SMSG_FORCE_RUN_SPEED_CHANGE,
        SMSG_FORCE_RUN_BACK_SPEED_CHANGE,
        SMSG_FORCE_SWIM_SPEED_CHANGE,
        SMSG_FORCE_MOVE_ROOT,
        SMSG_FORCE_MOVE_UNROOT,
        MSG_MOVE_HEARTBEAT,
        SMSG_MOVE_KNOCK_BACK,
        SMSG_MOVE_FEATHER_FALL,
        SMSG_MOVE_NORMAL_FALL,
        SMSG_MOVE_SET_HOVER,
        SMSG_MOVE_UNSET_HOVER,
        SMSG_TRIGGER_CINEMATIC,
        CMSG_NEXT_CINEMATIC_CAMERA,
        CMSG_COMPLETE_CINEMATIC,
        SMSG_TUTORIAL_FLAGS,
        CMSG_TUTORIAL_FLAG,
        CMSG_TUTORIAL_CLEAR,
        CMSG_TUTORIAL_RESET,
        CMSG_STANDSTATECHANGE,
        CMSG_EMOTE,
        SMSG_EMOTE,
        CMSG_TEXT_EMOTE,
        SMSG_TEXT_EMOTE,
        CMSG_AUTOSTORE_LOOT_ITEM,
        CMSG_AUTOEQUIP_ITEM,
        CMSG_AUTOSTORE_BAG_ITEM,
        CMSG_SWAP_ITEM,
        CMSG_SWAP_INV_ITEM,
        CMSG_SPLIT_ITEM,
        CMSG_AUTOEQUIP_ITEM_SLOT,
        CMSG_DESTROYITEM,
        SMSG_INVENTORY_CHANGE_FAILURE,
        SMSG_OPEN_CONTAINER,
        CMSG_INSPECT,
        SMSG_INSPECT,
        CMSG_INITIATE_TRADE,
        CMSG_BEGIN_TRADE,
        CMSG_BUSY_TRADE,
        CMSG_IGNORE_TRADE,
        CMSG_ACCEPT_TRADE,
        CMSG_UNACCEPT_TRADE,
        CMSG_CANCEL_TRADE,
        CMSG_SET_TRADE_ITEM,
        CMSG_CLEAR_TRADE_ITEM,
        CMSG_SET_TRADE_GOLD,
        SMSG_TRADE_STATUS,
        SMSG_TRADE_STATUS_EXTENDED,
        SMSG_INITIALIZE_FACTIONS,
        SMSG_SET_FACTION_VISIBLE,
        SMSG_SET_FACTION_STANDING,
        SMSG_SET_PROFICIENCY,
        CMSG_SET_ACTION_BUTTON,
        SMSG_ACTION_BUTTONS,
        SMSG_INITIAL_SPELLS,
        SMSG_LEARNED_SPELL,
        SMSG_SUPERCEDED_SPELL,
        CMSG_CAST_SPELL,
        CMSG_CANCEL_CAST,
        SMSG_CAST_RESULT,
        SMSG_SPELL_START,
        SMSG_SPELL_GO,
        SMSG_SPELL_FAILURE,
        SMSG_SPELL_COOLDOWN,
        SMSG_COOLDOWN_EVENT,
        CMSG_CANCEL_AURA,
        SMSG_UPDATE_AURA_DURATION,
        SMSG_PET_CAST_FAILED,
        MSG_CHANNEL_START,
        MSG_CHANNEL_UPDATE,
        CMSG_SET_SELECTION,
        SMSG_ATTACKSWING_NOTINRANGE,
        SMSG_ATTACKSWING_BADFACING,
        SMSG_ATTACKSWING_DEADTARGET,
        SMSG_ATTACKERSTATEUPDATE,
        SMSG_CANCEL_COMBAT,
        SMSG_BINDPOINTUPDATE,
        SMSG_PLAYERBOUND,
        SMSG_CLIENT_CONTROL_UPDATE,
        CMSG_REPOP_REQUEST,
        SMSG_RESURRECT_REQUEST,
        CMSG_RESURRECT_RESPONSE,
        CMSG_LOOT_MONEY,
        CMSG_LOOT_RELEASE,
        SMSG_LOOT_RESPONSE,
        SMSG_LOOT_RELEASE_RESPONSE,
        SMSG_LOOT_REMOVED,
        SMSG_LOOT_MONEY_NOTIFY,
        SMSG_LOOT_CLEAR_MONEY,
        SMSG_ITEM_PUSH_RESULT,
        SMSG_DUEL_REQUESTED,
        SMSG_DUEL_OUTOFBOUNDS,
        SMSG_DUEL_INBOUNDS,
        SMSG_DUEL_COMPLETE,
        SMSG_DUEL_WINNER,
        CMSG_DUEL_ACCEPTED,
        CMSG_DUEL_CANCELLED,
        CMSG_MOUNTSPECIAL_ANIM,
        SMSG_MOUNTSPECIAL_ANIM,
        SMSG_PET_TAME_FAILURE,
        CMSG_PET_SET_ACTION,
        CMSG_PET_ACTION,
        CMSG_PET_ABANDON,
        CMSG_PET_RENAME,
        SMSG_PET_NAME_INVALID,
        SMSG_PET_SPELLS,
        SMSG_PET_MODE,
        CMSG_GOSSIP_HELLO,
        CMSG_GOSSIP_SELECT_OPTION,
        SMSG_GOSSIP_MESSAGE,
        CMSG_NPC_TEXT_QUERY,
        SMSG_NPC_TEXT_UPDATE,
        CMSG_QUESTGIVER_STATUS_QUERY,
        SMSG_QUESTGIVER_STATUS,
        CMSG_QUESTGIVER_HELLO,
        SMSG_QUESTGIVER_QUEST_LIST,
        CMSG_QUESTGIVER_QUERY_QUEST,
        CMSG_QUESTGIVER_QUEST_AUTOLAUNCH,
        SMSG_QUESTGIVER_QUEST_DETAILS,
        CMSG_QUESTGIVER_ACCEPT_QUEST,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        SMSG_QUESTGIVER_REQUEST_ITEMS,
        CMSG_QUESTGIVER_REQUEST_REWARD,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        SMSG_QUESTGIVER_QUEST_INVALID,
        CMSG_QUESTGIVER_CANCEL,
        SMSG_QUESTGIVER_QUEST_FAILED,
        CMSG_QUESTLOG_SWAP_QUEST,
        CMSG_QUESTLOG_REMOVE_QUEST,
        SMSG_QUESTLOG_FULL,
        SMSG_QUESTUPDATE_FAILEDTIMER,
        SMSG_QUESTUPDATE_COMPLETE,
        SMSG_QUESTUPDATE_ADD_KILL,
        SMSG_QUESTUPDATE_ADD_ITEM,
        CMSG_QUEST_CONFIRM_ACCEPT,
        SMSG_QUEST_CONFIRM_ACCEPT,
        CMSG_PUSHQUESTTOPARTY,
        CMSG_LIST_INVENTORY,
        SMSG_LIST_INVENTORY,
        CMSG_SELL_ITEM,
        SMSG_SELL_ITEM,
        CMSG_BUY_ITEM,
        CMSG_BUY_ITEM_IN_SLOT,
        SMSG_BUY_ITEM,
        SMSG_BUY_FAILED,
        SMSG_SHOWTAXINODES,
        CMSG_TAXINODE_STATUS_QUERY,
        SMSG_TAXINODE_STATUS,
        CMSG_TAXIQUERYAVAILABLENODES,
        CMSG_ACTIVATETAXI,
        SMSG_ACTIVATETAXIREPLY,
        SMSG_NEW_TAXI_PATH,
        CMSG_TRAINER_LIST,
        SMSG_TRAINER_LIST,
        CMSG_TRAINER_BUY_SPELL,
        SMSG_TRAINER_BUY_SUCCEEDED,
        CMSG_BINDER_ACTIVATE,
        CMSG_BANKER_ACTIVATE,
        SMSG_SHOW_BANK,
        CMSG_BUY_BANK_SLOT,
        SMSG_BUY_BANK_SLOT_RESULT,
        CMSG_PETITION_SHOWLIST,
        SMSG_PETITION_SHOWLIST,
        CMSG_PETITION_BUY,
        CMSG_PETITION_SHOW_SIGNATURES,
        SMSG_PETITION_SHOW_SIGNATURES,
        CMSG_PETITION_SIGN,
        SMSG_PETITION_SIGN_RESULTS,
        MSG_PETITION_DECLINE,
        CMSG_OFFER_PETITION,
        CMSG_TURN_IN_PETITION,
        SMSG_TURN_IN_PETITION_RESULTS,
        CMSG_PETITION_QUERY,
        SMSG_PETITION_QUERY_RESPONSE,
        SMSG_FISH_NOT_HOOKED,
        SMSG_FISH_ESCAPED,
        CMSG_BUG,
        SMSG_NOTIFICATION,
        CMSG_PLAYED_TIME,
        SMSG_PLAYED_TIME,
        CMSG_QUERY_TIME,
        SMSG_QUERY_TIME_RESPONSE,
        SMSG_LOG_XPGAIN,
        CMSG_RECLAIM_CORPSE,
        CMSG_WRAP_ITEM,
        SMSG_LEVELUP_INFO,
        MSG_MINIMAP_PING,
        SMSG_ENCHANTMENTLOG,
        SMSG_START_MIRROR_TIMER,
        SMSG_PAUSE_MIRROR_TIMER,
        SMSG_STOP_MIRROR_TIMER,
        CMSG_PING,
        SMSG_PONG,
        SMSG_CLEAR_COOLDOWN,
        SMSG_GAMEOBJECT_PAGETEXT,
        CMSG_SETSHEATHED,
        SMSG_SPELL_DELAYED,
        SMSG_ITEM_TIME_UPDATE,
        SMSG_ITEM_ENCHANT_TIME_UPDATE,
        SMSG_AUTH_CHALLENGE,
        SMSG_AUTH_RESPONSE,
        CMSG_PET_CAST_SPELL,
        MSG_SAVE_GUILD_EMBLEM,
        MSG_TABARDVENDOR_ACTIVATE,
        SMSG_PLAY_SPELL_VISUAL,
        CMSG_ZONEUPDATE,
        SMSG_PARTYKILLLOG,
        SMSG_PLAY_SPELL_IMPACT,
        SMSG_EXPLORATION_EXPERIENCE,
        MSG_RANDOM_ROLL,
        SMSG_ENVIRONMENTALDAMAGELOG,
        CMSG_UNLEARN_SKILL,
        SMSG_REMOVED_SPELL,
        CMSG_GMTICKET_CREATE,
        CMSG_GMTICKET_UPDATETEXT,
        SMSG_ACCOUNT_DATA_TIMES,
        CMSG_REQUEST_ACCOUNT_DATA,
        CMSG_GMTICKET_GETTICKET,
        SMSG_GAMEOBJECT_SPAWN_ANIM,
        SMSG_GAMEOBJECT_DESPAWN_ANIM,
        MSG_CORPSE_QUERY,
        CMSG_GMTICKET_DELETETICKET,
        SMSG_CHAT_WRONG_FACTION,
        CMSG_GMTICKET_SYSTEMSTATUS,
        CMSG_SPIRIT_HEALER_ACTIVATE,
        SMSG_SET_REST_START,
        SMSG_SPIRIT_HEALER_CONFIRM,
        SMSG_GOSSIP_POI,
        CMSG_CHAT_IGNORED,
        CMSG_GUILD_RANK,
        CMSG_GUILD_ADD_RANK,
        CMSG_GUILD_DEL_RANK,
        CMSG_GUILD_SET_PUBLIC_NOTE,
        CMSG_GUILD_SET_OFFICER_NOTE,
        SMSG_LOGIN_VERIFY_WORLD,
        CMSG_SEND_MAIL,
        SMSG_SEND_MAIL_RESULT,
        CMSG_GET_MAIL_LIST,
        SMSG_MAIL_LIST_RESULT,
        CMSG_BATTLEFIELD_LIST,
        SMSG_BATTLEFIELD_LIST,
        CMSG_ITEM_TEXT_QUERY,
        SMSG_ITEM_TEXT_QUERY_RESPONSE,
        CMSG_MAIL_TAKE_MONEY,
        CMSG_MAIL_TAKE_ITEM,
        CMSG_MAIL_MARK_AS_READ,
        CMSG_MAIL_RETURN_TO_SENDER,
        CMSG_MAIL_DELETE,
        CMSG_MAIL_CREATE_TEXT_ITEM,
        SMSG_SPELLLOGMISS,
        SMSG_SPELLLOGEXECUTE,
        SMSG_PERIODICAURALOG,
        SMSG_SPELLDAMAGESHIELD,
        SMSG_SPELLNONMELEEDAMAGELOG,
        CMSG_LEARN_TALENT,
        SMSG_ZONE_UNDER_ATTACK,
        MSG_AUCTION_HELLO,
        CMSG_AUCTION_SELL_ITEM,
        CMSG_AUCTION_REMOVE_ITEM,
        CMSG_AUCTION_LIST_OWNER_ITEMS,
        CMSG_AUCTION_PLACE_BID,
        SMSG_AUCTION_COMMAND_RESULT,
        SMSG_AUCTION_LIST_RESULT,
        SMSG_AUCTION_OWNER_LIST_RESULT,
        SMSG_AUCTION_BIDDER_NOTIFICATION,
        SMSG_AUCTION_OWNER_NOTIFICATION,
        SMSG_PROCRESIST,
        CMSG_AUCTION_LIST_BIDDER_ITEMS,
        SMSG_AUCTION_BIDDER_LIST_RESULT,
        CMSG_SET_AMMO,
        SMSG_CORPSE_RECLAIM_DELAY,
        CMSG_SET_ACTIVE_MOVER,
        CMSG_PET_CANCEL_AURA,
        CMSG_CANCEL_AUTO_REPEAT_SPELL,
        MSG_LIST_STABLED_PETS,
        CMSG_STABLE_PET,
        CMSG_UNSTABLE_PET,
        CMSG_BUY_STABLE_SLOT,
        SMSG_STABLE_RESULT,
        CMSG_STABLE_REVIVE_PET,
        CMSG_STABLE_SWAP_PET,
        MSG_QUEST_PUSH_RESULT,
        CMSG_REQUEST_PET_INFO,
        CMSG_FAR_SIGHT,
        CMSG_GROUP_CHANGE_SUB_GROUP,
        CMSG_REQUEST_PARTY_MEMBER_STATS,
        CMSG_GROUP_SWAP_SUB_GROUP,
        CMSG_AUTOSTORE_BANK_ITEM,
        CMSG_AUTOBANK_ITEM,
        MSG_QUERY_NEXT_MAIL_TIME,
        SMSG_RECEIVED_MAIL,
        SMSG_RAID_GROUP_ONLY,
        SMSG_PVP_CREDIT,
        SMSG_AUCTION_REMOVED_NOTIFICATION,
        CMSG_GROUP_RAID_CONVERT,
        CMSG_GROUP_ASSISTANT_LEADER,
        CMSG_BUYBACK_ITEM,
        SMSG_SERVER_MESSAGE,
        CMSG_MEETINGSTONE_JOIN,
        CMSG_MEETINGSTONE_LEAVE,
        SMSG_MEETINGSTONE_SETQUEUE,
        CMSG_MEETINGSTONE_INFO,
        SMSG_MEETINGSTONE_COMPLETE,
        SMSG_MEETINGSTONE_IN_PROGRESS,
        SMSG_MEETINGSTONE_MEMBER_ADDED,
        CMSG_CANCEL_GROWTH_AURA,
        SMSG_CANCEL_AUTO_REPEAT,
        SMSG_STANDSTATE_UPDATE,
        SMSG_LOOT_ALL_PASSED,
        SMSG_LOOT_ROLL_WON,
        CMSG_LOOT_ROLL,
        SMSG_LOOT_START_ROLL,
        SMSG_LOOT_ROLL,
        CMSG_LOOT_MASTER_GIVE,
        SMSG_LOOT_MASTER_LIST,
        SMSG_SET_FORCED_REACTIONS,
        SMSG_SPELL_FAILED_OTHER,
        CMSG_REPAIR_ITEM,
        SMSG_CHAT_PLAYER_NOT_FOUND,
        MSG_TALENT_WIPE_CONFIRM,
        SMSG_SUMMON_REQUEST,
        CMSG_SUMMON_RESPONSE,
        SMSG_MONSTER_MOVE_TRANSPORT,
        SMSG_PET_BROKEN,
        CMSG_SELF_RES,
        SMSG_FEIGN_DEATH_RESISTED,
        SMSG_DUEL_COUNTDOWN,
        SMSG_AREA_TRIGGER_MESSAGE,
        CMSG_TOGGLE_HELM,
        CMSG_TOGGLE_CLOAK,
        SMSG_MEETINGSTONE_JOINFAILED,
        SMSG_PLAYER_SKINNED,
        SMSG_DURABILITY_DAMAGE_DEATH,
        CMSG_SET_ACTIONBAR_TOGGLES,
        MSG_PETITION_RENAME,
        SMSG_INIT_WORLD_STATES,
        SMSG_UPDATE_WORLD_STATE,
        CMSG_ITEM_NAME_QUERY,
        SMSG_PET_ACTION_FEEDBACK,
        CMSG_CHAR_RENAME,
        CMSG_MOVE_SPLINE_DONE,
        SMSG_INSTANCE_SAVE_CREATED,
        CMSG_REQUEST_RAID_INFO,
        CMSG_MOVE_TIME_SKIPPED,
        CMSG_BATTLEFIELD_STATUS,
        SMSG_BATTLEFIELD_STATUS,
        CMSG_BATTLEFIELD_PORT,
        MSG_INSPECT_HONOR_STATS,
        CMSG_BATTLEMASTER_HELLO,
        SMSG_FORCE_WALK_SPEED_CHANGE,
        MSG_PVP_LOG_DATA,
        CMSG_LEAVE_BATTLEFIELD,
        CMSG_AREA_SPIRIT_HEALER_QUERY,
        CMSG_AREA_SPIRIT_HEALER_QUEUE,
        SMSG_AREA_SPIRIT_HEALER_TIME,
        CMSG_WARDEN_DATA,
        SMSG_GROUP_JOINED_BATTLEGROUND,
        MSG_BATTLEGROUND_PLAYER_POSITIONS,
        CMSG_PET_STOP_ATTACK,
        SMSG_BINDER_CONFIRM,
        SMSG_BATTLEGROUND_PLAYER_JOINED,
        SMSG_BATTLEGROUND_PLAYER_LEFT,
        CMSG_BATTLEMASTER_JOIN,
        CMSG_PET_UNLEARN,
        SMSG_PARTY_MEMBER_STATS_FULL,
        SMSG_WEATHER,
        SMSG_RAID_INSTANCE_MESSAGE,
        CMSG_GUILD_INFO_TEXT,
        SMSG_SPLINE_SET_RUN_SPEED,
        SMSG_SPLINE_SET_RUN_BACK_SPEED,
        SMSG_SPLINE_SET_SWIM_SPEED,
        SMSG_SPLINE_SET_WALK_SPEED,
        SMSG_SPLINE_MOVE_UNROOT,
        SMSG_SPLINE_MOVE_FEATHER_FALL,
        SMSG_SPLINE_MOVE_NORMAL_FALL,
        SMSG_SPLINE_MOVE_SET_HOVER,
        SMSG_SPLINE_MOVE_UNSET_HOVER,
        SMSG_SPLINE_MOVE_WATER_WALK,
        SMSG_SPLINE_MOVE_LAND_WALK,
        SMSG_SPLINE_MOVE_SET_RUN_MODE,
        SMSG_SPLINE_MOVE_SET_WALK_MODE,
        CMSG_ACTIVATETAXIEXPRESS,
        MSG_MOVE_TIME_SKIPPED,
        SMSG_SPLINE_MOVE_ROOT,
        SMSG_INVALIDATE_PLAYER,
        CMSG_RESET_INSTANCES,
        SMSG_INSTANCE_RESET,
        SMSG_INSTANCE_RESET_FAILED,
        SMSG_UPDATE_LAST_INSTANCE,
        MSG_RAID_TARGET_UPDATE,
        MSG_RAID_READY_CHECK,
        SMSG_PET_DISMISS_SOUND,
        CMSG_GMSURVEY_SUBMIT,
        SMSG_UPDATE_INSTANCE_OWNERSHIP,
        SMSG_SPELLINSTAKILLLOG,
        SMSG_SPELL_UPDATE_CHAIN_TARGETS,
        SMSG_DEFENSE_MESSAGE,
    ];

    /// No two constants claim the same number.
    ///
    /// This is the collision the module exists to make impossible. A same-NAME clash is now a
    /// compile error (one table, one `pub const`); a same-NUMBER clash under two names still is
    /// not, and it is just as wrong — in 1.12 each opcode belongs to exactly one symbol
    /// (`CMSG_GROUP_UNINVITE` is `0x075`, its `SMSG_` twin `0x077`).
    #[test]
    fn no_two_opcodes_share_a_number() {
        let mut seen: Vec<(u16, &str)> = Vec::with_capacity(DECLARED.len());
        for &(opcode, name) in DECLARED {
            assert!(
                !seen.iter().any(|&(o, _)| o == opcode),
                "{name} claims 0x{opcode:04X}, already taken by {}",
                seen.iter()
                    .find(|&&(o, _)| o == opcode)
                    .map_or("", |&(_, other)| other)
            );
            seen.push((opcode, name));
        }
    }

    /// The table stays in ascending numeric order, matching `Opcodes.h`'s own ordering.
    #[test]
    fn the_table_is_in_ascending_opcode_order() {
        for pair in DECLARED.windows(2) {
            let [(lo, lo_name), (hi, hi_name)] = pair else {
                continue;
            };
            assert!(
                lo < hi,
                "{lo_name} (0x{lo:04X}) must precede {hi_name} (0x{hi:04X})"
            );
        }
    }

    /// The nine opcodes that used to be declared more than once, pinned to the number
    /// `Opcodes.h` gives them.
    ///
    /// Each of these was written out in two, three, or four separate places in `world-core`
    /// before they collapsed here; the literals below are a second, independent transcription of
    /// the oracle, so collapsing them onto a wrong survivor fails this test rather than sending a
    /// wrong packet.
    #[test]
    fn the_collapsed_duplicates_keep_their_oracle_number() {
        assert_eq!(SMSG_UPDATE_OBJECT, 0x00A9, "Opcodes.h:207");
        assert_eq!(SMSG_MOVE_FEATHER_FALL, 0x00F2, "Opcodes.h:280");
        assert_eq!(SMSG_MOVE_NORMAL_FALL, 0x00F3, "Opcodes.h:281");
        assert_eq!(SMSG_MOVE_SET_HOVER, 0x00F4, "Opcodes.h:282");
        assert_eq!(SMSG_MOVE_UNSET_HOVER, 0x00F5, "Opcodes.h:283");
        assert_eq!(SMSG_SUPERCEDED_SPELL, 0x012C, "Opcodes.h:338");
        assert_eq!(SMSG_CLEAR_COOLDOWN, 0x01DE, "Opcodes.h:516");
        assert_eq!(SMSG_FEIGN_DEATH_RESISTED, 0x02B4, "Opcodes.h:730");
        assert_eq!(SMSG_DURABILITY_DAMAGE_DEATH, 0x02BD, "Opcodes.h:739");
        assert_eq!(SMSG_UPDATE_WORLD_STATE, 0x02C3, "Opcodes.h:745");
        assert_eq!(SMSG_SPLINE_MOVE_FEATHER_FALL, 0x0305, "Opcodes.h:811");

        // Collapsed when the binaries joined the table. `bin/vanilla-world` kept its own copies of
        // these, so `crates/`-only sweeps could not see them; two of `e2e.rs`'s were declared twice
        // within the one file.
        assert_eq!(SMSG_MONSTER_MOVE, 0x00DD, "Opcodes.h:259");
        assert_eq!(SMSG_MONSTER_MOVE_TRANSPORT, 0x02AE, "Opcodes.h:724");
        assert_eq!(SMSG_GOSSIP_COMPLETE, 0x017E, "Opcodes.h:420");
        assert_eq!(SMSG_PET_TAME_FAILURE, 0x0173, "Opcodes.h:409");
        assert_eq!(SMSG_QUESTGIVER_QUEST_DETAILS, 0x0188, "Opcodes.h:430");
        assert_eq!(SMSG_QUESTGIVER_OFFER_REWARD, 0x018D, "Opcodes.h:435");
        assert_eq!(SMSG_QUESTGIVER_QUEST_COMPLETE, 0x0191, "Opcodes.h:439");
        assert_eq!(SMSG_GROUP_JOINED_BATTLEGROUND, 0x02E8, "Opcodes.h:782");

        // Collapsed out from behind an `OP_` prefix, which hid them from a name-based sweep.
        assert_eq!(SMSG_SPELL_GO, 0x0132, "Opcodes.h:344");
        assert_eq!(SMSG_BINDPOINTUPDATE, 0x0155, "Opcodes.h:379");
    }

    /// The outbound opcodes added by the "opcodes upstream sends that this port never sent" sweep,
    /// pinned to the number `Opcodes.h` gives them.
    ///
    /// Same purpose as the test above: a second, independent transcription of the oracle, so that
    /// a mistyped constant fails here instead of putting a wrong number on the wire. Every one of
    /// these was read by number from `classic/src/game/Server/Opcodes.h` at the cited line.
    ///
    /// `SMSG_CORPSE_RECLAIM_DELAY` is in this list for a different reason than the rest: it was
    /// already being sent, but as a bare `0x269` literal written out twice in `world-core`. That is
    /// exactly the shape this module exists to abolish, so it is now a named constant like the
    /// others.
    #[test]
    fn the_swept_outbound_opcodes_keep_their_oracle_number() {
        assert_eq!(SMSG_GROUP_UNINVITE, 0x0077, "Opcodes.h:157");
        assert_eq!(SMSG_OPEN_CONTAINER, 0x0113, "Opcodes.h:313");
        assert_eq!(SMSG_SPELL_COOLDOWN, 0x0134, "Opcodes.h:346");
        assert_eq!(SMSG_ATTACKSWING_DEADTARGET, 0x0148, "Opcodes.h:366");
        assert_eq!(SMSG_PET_NAME_INVALID, 0x0178, "Opcodes.h:414");
        assert_eq!(SMSG_PET_CAST_FAILED, 0x0138, "Opcodes.h:350");
        assert_eq!(SMSG_PET_MODE, 0x017A, "Opcodes.h:416");
        assert_eq!(SMSG_QUESTGIVER_QUEST_INVALID, 0x018F, "Opcodes.h:437");
        assert_eq!(SMSG_QUESTLOG_FULL, 0x0195, "Opcodes.h:443");
        assert_eq!(SMSG_ENCHANTMENTLOG, 0x01D7, "Opcodes.h:509");
        assert_eq!(SMSG_PARTYKILLLOG, 0x01F5, "Opcodes.h:539");
        assert_eq!(SMSG_CORPSE_RECLAIM_DELAY, 0x0269, "Opcodes.h:655");
        assert_eq!(SMSG_RAID_GROUP_ONLY, 0x0286, "Opcodes.h:684");
        assert_eq!(SMSG_PET_BROKEN, 0x02AF, "Opcodes.h:725");
        assert_eq!(SMSG_UPDATE_LAST_INSTANCE, 0x0320, "Opcodes.h:838");
        assert_eq!(SMSG_UPDATE_INSTANCE_OWNERSHIP, 0x032B, "Opcodes.h:849");
        assert_eq!(SMSG_SPELLINSTAKILLLOG, 0x032F, "Opcodes.h:853");
    }

    /// The two world-driver opcodes the login queue and the rename name-cache invalidation put on
    /// the wire, pinned to the number `Opcodes.h` gives them.
    ///
    /// Both are easy to misplace by one. `SMSG_AUTH_RESPONSE` at `0x1EE` sits three past
    /// `SMSG_ITEM_ENCHANT_TIME_UPDATE` (`0x1EB`) with two unrelated opcodes between them, and
    /// `SMSG_INVALIDATE_PLAYER` at `0x31C` sits between `SMSG_SPLINE_MOVE_ROOT` (`0x31A`) and
    /// `SMSG_INSTANCE_RESET` (`0x31E`), with `0x31D` belonging to neither.
    #[test]
    fn the_world_driver_opcodes_keep_their_oracle_number() {
        assert_eq!(SMSG_AUTH_RESPONSE, 0x01EE, "Opcodes.h:532");
        assert_eq!(SMSG_INVALIDATE_PLAYER, 0x031C, "Opcodes.h:834");
    }

    /// The server-driven movement opcodes added by the second sweep, pinned to the number
    /// `Opcodes.h` gives them.
    ///
    /// These four hid from the first sweep because none of them is *constructed* at a
    /// `WorldPacket data(SMSG_…` site the way most sends are: the two speed opcodes are read out of
    /// `Unit.h`'s `SetSpeed2Opc_table`, an array indexed by `UnitMoveType`, and the root pair is
    /// picked by a ternary inside `Unit::SetRoot`. A sweep that greps for the construction syntax
    /// therefore reports them as "upstream never sends this", which is the opposite of the truth.
    ///
    /// The root pair is the reason this test is worth its space: `SMSG_SPLINE_MOVE_UNROOT` is
    /// `0x304` and `SMSG_SPLINE_MOVE_ROOT` is `0x31A`. They are **22 opcodes apart**, unlike every
    /// other spline-move pair in the table (`SET_HOVER`/`UNSET_HOVER` are `0x307`/`0x308`), so the
    /// natural guess — that `ROOT` sits just below `UNROOT` at `0x303` — is wrong: `0x303` is
    /// `SMSG_SPLINE_SET_TURN_RATE`, a packet that carries a float where root carries nothing.
    #[test]
    fn the_server_driven_movement_opcodes_keep_their_oracle_number() {
        assert_eq!(SMSG_FORCE_RUN_BACK_SPEED_CHANGE, 0x00E4, "Opcodes.h:266");
        assert_eq!(SMSG_SPLINE_SET_RUN_BACK_SPEED, 0x02FF, "Opcodes.h:805");
        assert_eq!(SMSG_SPLINE_MOVE_UNROOT, 0x0304, "Opcodes.h:810");
        assert_eq!(SMSG_SPLINE_MOVE_ROOT, 0x031A, "Opcodes.h:832");
        assert_ne!(
            SMSG_SPLINE_MOVE_ROOT,
            SMSG_SPLINE_MOVE_UNROOT.get() - 1,
            "the root pair is NOT adjacent — 0x303 is SMSG_SPLINE_SET_TURN_RATE",
        );
    }

    /// The live battleground participant-list pair, pinned to the number `Opcodes.h` gives them.
    ///
    /// Both are trivially easy to mis-place: they sit in the run of battleground opcodes between
    /// `MSG_BATTLEGROUND_PLAYER_POSITIONS` (`0x2E9`) and `SMSG_ADDON_INFO` (`0x2EF`), and the
    /// numbers around them that are *not* these (`0x2EA` `CMSG_PET_STOP_ATTACK`, `0x2EB`
    /// `SMSG_BINDER_CONFIRM`, `0x2EE` `CMSG_BATTLEMASTER_JOIN`) belong to unrelated packets — the
    /// run is not all battleground. JOINED is the lower of the pair.
    #[test]
    fn the_battleground_participant_notices_keep_their_oracle_number() {
        assert_eq!(SMSG_BATTLEGROUND_PLAYER_JOINED, 0x02EC, "Opcodes.h:786");
        assert_eq!(SMSG_BATTLEGROUND_PLAYER_LEFT, 0x02ED, "Opcodes.h:787");
        assert_eq!(
            SMSG_BATTLEGROUND_PLAYER_LEFT,
            SMSG_BATTLEGROUND_PLAYER_JOINED.get() + 1,
            "LEFT follows JOINED",
        );
    }

    /// Every opcode this table and the vendored benilla table both name must carry the same
    /// number — the two are derived from *different* references (this one read by line from
    /// CMaNGOS `Opcodes.h`, benilla's from vmangos), so an agreement is an independent
    /// cross-validation and a disagreement is a live protocol bug in one of them.
    ///
    /// At the fork (rev `d88aa932`) all 305 shared names agreed, and no number was claimed by two
    /// different names across the two tables. This test holds that: until the two tables are
    /// merged into one (the tail of the wire-own-protocol migration, once every opcode family has
    /// moved), a fact lives in two places and must not be allowed to disagree with itself.
    ///
    /// The lists below are generated, not hand-curated — the test walks this module's public
    /// constants through the `shared_opcodes!` table, which is the full intersection at fork time.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the body is one generated identifier per line: the full 91-name intersection"
    )]
    fn the_two_opcode_tables_never_disagree() {
        macro_rules! shared_opcodes {
            ($($name:ident),+ $(,)?) => {
                $(assert_eq!(
                    super::$name,
                    crate::messages::opcode::$name,
                    concat!(stringify!($name), ": this table and the vendored benilla table disagree"),
                );)+
                // A guard against the intersection silently shrinking: if a constant is renamed
                // here or there, the macro stops naming it and this count drops.
                const SHARED: usize = [$(stringify!($name)),+].len();
                assert_eq!(SHARED, 350, "the shared-opcode set changed; re-derive this list");
            };
        }
        shared_opcodes!(
            CMSG_ACCEPT_TRADE,
            CMSG_ACTIVATETAXI,
            CMSG_ACTIVATETAXIEXPRESS,
            CMSG_ADD_FRIEND,
            CMSG_ADD_IGNORE,
            CMSG_AREATRIGGER,
            CMSG_AUTOBANK_ITEM,
            CMSG_AUTOEQUIP_ITEM,
            CMSG_AUTOSTORE_BAG_ITEM,
            CMSG_AUTOSTORE_BANK_ITEM,
            CMSG_AUTOSTORE_LOOT_ITEM,
            CMSG_BANKER_ACTIVATE,
            CMSG_BEGIN_TRADE,
            CMSG_BINDER_ACTIVATE,
            CMSG_BUSY_TRADE,
            CMSG_BUYBACK_ITEM,
            CMSG_BUY_BANK_SLOT,
            CMSG_BUY_ITEM,
            CMSG_BUY_ITEM_IN_SLOT,
            CMSG_CANCEL_AURA,
            CMSG_CANCEL_CAST,
            CMSG_CANCEL_TRADE,
            CMSG_CAST_SPELL,
            CMSG_CANCEL_AUTO_REPEAT_SPELL,
            CMSG_CHANNEL_ANNOUNCEMENTS,
            CMSG_CHANNEL_BAN,
            CMSG_CHANNEL_INVITE,
            CMSG_CHANNEL_KICK,
            CMSG_CHANNEL_LIST,
            CMSG_CHANNEL_MODERATE,
            CMSG_CHANNEL_MODERATOR,
            CMSG_CHANNEL_MUTE,
            CMSG_CHANNEL_OWNER,
            CMSG_CHANNEL_PASSWORD,
            CMSG_CHANNEL_SET_OWNER,
            CMSG_CHANNEL_UNBAN,
            CMSG_CHANNEL_UNMODERATOR,
            CMSG_CHANNEL_UNMUTE,
            CMSG_CHAR_CREATE,
            CMSG_CHAR_DELETE,
            CMSG_CHAR_ENUM,
            CMSG_CHAT_IGNORED,
            CMSG_CLEAR_TRADE_ITEM,
            CMSG_COMPLETE_CINEMATIC,
            CMSG_CREATURE_QUERY,
            CMSG_DEL_FRIEND,
            CMSG_DEL_IGNORE,
            CMSG_DESTROYITEM,
            CMSG_DUEL_ACCEPTED,
            CMSG_DUEL_CANCELLED,
            CMSG_FAR_SIGHT,
            CMSG_FRIEND_LIST,
            CMSG_GAMEOBJECT_QUERY,
            CMSG_GAMEOBJ_USE,
            CMSG_GET_MAIL_LIST,
            CMSG_GOSSIP_HELLO,
            CMSG_GOSSIP_SELECT_OPTION,
            CMSG_GROUP_ACCEPT,
            CMSG_GROUP_ASSISTANT_LEADER,
            CMSG_GROUP_CHANGE_SUB_GROUP,
            CMSG_GROUP_DECLINE,
            CMSG_GROUP_DISBAND,
            CMSG_GROUP_INVITE,
            CMSG_GROUP_RAID_CONVERT,
            CMSG_GROUP_SET_LEADER,
            CMSG_GROUP_SWAP_SUB_GROUP,
            CMSG_GROUP_UNINVITE,
            CMSG_GROUP_UNINVITE_GUID,
            CMSG_GUILD_ACCEPT,
            CMSG_GUILD_ADD_RANK,
            CMSG_GUILD_CREATE,
            CMSG_GUILD_DECLINE,
            CMSG_GUILD_DEL_RANK,
            CMSG_GUILD_DEMOTE,
            CMSG_GUILD_DISBAND,
            CMSG_GUILD_INFO,
            CMSG_GUILD_INFO_TEXT,
            CMSG_GUILD_INVITE,
            CMSG_GUILD_LEADER,
            CMSG_GUILD_LEAVE,
            CMSG_GUILD_MOTD,
            CMSG_GUILD_PROMOTE,
            CMSG_GUILD_QUERY,
            CMSG_GUILD_RANK,
            CMSG_GUILD_REMOVE,
            CMSG_GUILD_ROSTER,
            CMSG_GUILD_SET_OFFICER_NOTE,
            CMSG_GUILD_SET_PUBLIC_NOTE,
            CMSG_IGNORE_TRADE,
            CMSG_INITIATE_TRADE,
            CMSG_INSPECT,
            CMSG_ITEM_QUERY_SINGLE,
            CMSG_ITEM_TEXT_QUERY,
            CMSG_JOIN_CHANNEL,
            CMSG_LEARN_TALENT,
            CMSG_LEAVE_CHANNEL,
            CMSG_LIST_INVENTORY,
            CMSG_LOGOUT_CANCEL,
            CMSG_LOGOUT_REQUEST,
            CMSG_LOOT_METHOD,
            CMSG_LOOT_MONEY,
            CMSG_LOOT_RELEASE,
            CMSG_LOOT_ROLL,
            CMSG_MAIL_CREATE_TEXT_ITEM,
            CMSG_MAIL_DELETE,
            CMSG_MAIL_MARK_AS_READ,
            CMSG_MAIL_RETURN_TO_SENDER,
            CMSG_MAIL_TAKE_ITEM,
            CMSG_MAIL_TAKE_MONEY,
            CMSG_MOUNTSPECIAL_ANIM,
            CMSG_MESSAGECHAT,
            CMSG_MOVE_SPLINE_DONE,
            CMSG_NAME_QUERY,
            CMSG_NPC_TEXT_QUERY,
            CMSG_OPEN_ITEM,
            CMSG_PET_ABANDON,
            CMSG_PET_ACTION,
            CMSG_PET_CANCEL_AURA,
            CMSG_PET_NAME_QUERY,
            CMSG_PET_RENAME,
            CMSG_PET_SET_ACTION,
            CMSG_PET_STOP_ATTACK,
            CMSG_PING,
            CMSG_PLAYED_TIME,
            CMSG_PLAYER_LOGIN,
            CMSG_QUERY_TIME,
            CMSG_QUESTGIVER_ACCEPT_QUEST,
            CMSG_QUESTGIVER_CHOOSE_REWARD,
            CMSG_QUESTGIVER_COMPLETE_QUEST,
            CMSG_QUESTGIVER_HELLO,
            CMSG_QUESTGIVER_QUERY_QUEST,
            CMSG_QUESTGIVER_REQUEST_REWARD,
            CMSG_QUESTGIVER_STATUS_QUERY,
            CMSG_QUESTLOG_REMOVE_QUEST,
            CMSG_QUESTLOG_SWAP_QUEST,
            CMSG_QUEST_QUERY,
            CMSG_RECLAIM_CORPSE,
            CMSG_REPAIR_ITEM,
            CMSG_REPOP_REQUEST,
            CMSG_REQUEST_PARTY_MEMBER_STATS,
            CMSG_RESURRECT_RESPONSE,
            CMSG_SELL_ITEM,
            CMSG_SEND_MAIL,
            CMSG_SETSHEATHED,
            CMSG_SET_ACTION_BUTTON,
            CMSG_SET_ACTIVE_MOVER,
            CMSG_SET_AMMO,
            CMSG_SET_SELECTION,
            CMSG_SET_TRADE_GOLD,
            CMSG_SET_TRADE_ITEM,
            CMSG_SPIRIT_HEALER_ACTIVATE,
            CMSG_SPLIT_ITEM,
            CMSG_STANDSTATECHANGE,
            CMSG_SWAP_INV_ITEM,
            CMSG_SWAP_ITEM,
            CMSG_TAXINODE_STATUS_QUERY,
            CMSG_TAXIQUERYAVAILABLENODES,
            CMSG_TEXT_EMOTE,
            CMSG_TRAINER_BUY_SPELL,
            CMSG_TRAINER_LIST,
            CMSG_UNACCEPT_TRADE,
            CMSG_UNLEARN_SKILL,
            CMSG_USE_ITEM,
            CMSG_WHO,
            MSG_CHANNEL_START,
            MSG_CHANNEL_UPDATE,
            MSG_CORPSE_QUERY,
            MSG_MINIMAP_PING,
            MSG_MOVE_FALL_LAND,
            MSG_MOVE_HEARTBEAT,
            MSG_MOVE_JUMP,
            MSG_MOVE_START_FORWARD,
            MSG_MOVE_TELEPORT_ACK,
            MSG_MOVE_WORLDPORT_ACK,
            MSG_QUERY_NEXT_MAIL_TIME,
            MSG_RAID_READY_CHECK,
            MSG_RAID_TARGET_UPDATE,
            MSG_RANDOM_ROLL,
            SMSG_ACTION_BUTTONS,
            SMSG_ACTIVATETAXIREPLY,
            SMSG_AREA_TRIGGER_MESSAGE,
            SMSG_ATTACKERSTATEUPDATE,
            SMSG_AUTH_RESPONSE,
            SMSG_BINDER_CONFIRM,
            SMSG_BINDPOINTUPDATE,
            SMSG_BUY_BANK_SLOT_RESULT,
            SMSG_BUY_FAILED,
            SMSG_BUY_ITEM,
            SMSG_CANCEL_AUTO_REPEAT,
            SMSG_CAST_RESULT,
            SMSG_CHANNEL_NOTIFY,
            SMSG_CHAR_CREATE,
            SMSG_CHAR_DELETE,
            SMSG_CHAR_ENUM,
            SMSG_CHAT_PLAYER_NOT_FOUND,
            SMSG_CHAT_WRONG_FACTION,
            SMSG_CLEAR_COOLDOWN,
            SMSG_CLIENT_CONTROL_UPDATE,
            SMSG_COMPRESSED_UPDATE_OBJECT,
            SMSG_COOLDOWN_EVENT,
            SMSG_CORPSE_RECLAIM_DELAY,
            SMSG_CREATURE_QUERY_RESPONSE,
            SMSG_DESTROY_OBJECT,
            SMSG_DUEL_COMPLETE,
            SMSG_DUEL_COUNTDOWN,
            SMSG_DUEL_INBOUNDS,
            SMSG_DUEL_OUTOFBOUNDS,
            SMSG_DUEL_REQUESTED,
            SMSG_DUEL_WINNER,
            SMSG_DURABILITY_DAMAGE_DEATH,
            SMSG_EMOTE,
            SMSG_ENVIRONMENTALDAMAGELOG,
            SMSG_EXPLORATION_EXPERIENCE,
            SMSG_FISH_ESCAPED,
            SMSG_FISH_NOT_HOOKED,
            SMSG_FORCE_MOVE_ROOT,
            SMSG_FORCE_MOVE_UNROOT,
            SMSG_FORCE_RUN_BACK_SPEED_CHANGE,
            SMSG_FORCE_RUN_SPEED_CHANGE,
            SMSG_FORCE_SWIM_SPEED_CHANGE,
            SMSG_FORCE_WALK_SPEED_CHANGE,
            SMSG_FRIEND_LIST,
            SMSG_FRIEND_STATUS,
            SMSG_GAMEOBJECT_CUSTOM_ANIM,
            SMSG_GAMEOBJECT_DESPAWN_ANIM,
            SMSG_GAMEOBJECT_QUERY_RESPONSE,
            SMSG_GOSSIP_COMPLETE,
            SMSG_GOSSIP_MESSAGE,
            SMSG_GROUP_DECLINE,
            SMSG_GROUP_INVITE,
            SMSG_GROUP_LIST,
            SMSG_GROUP_SET_LEADER,
            SMSG_GROUP_UNINVITE,
            SMSG_GUILD_COMMAND_RESULT,
            SMSG_GUILD_DECLINE,
            SMSG_GUILD_EVENT,
            SMSG_GUILD_INFO,
            SMSG_GUILD_INVITE,
            SMSG_GUILD_QUERY_RESPONSE,
            SMSG_GUILD_ROSTER,
            SMSG_IGNORE_LIST,
            SMSG_INITIALIZE_FACTIONS,
            SMSG_INITIAL_SPELLS,
            SMSG_INIT_WORLD_STATES,
            SMSG_INVENTORY_CHANGE_FAILURE,
            SMSG_ITEM_ENCHANT_TIME_UPDATE,
            SMSG_ITEM_PUSH_RESULT,
            SMSG_ITEM_QUERY_SINGLE_RESPONSE,
            SMSG_ITEM_TEXT_QUERY_RESPONSE,
            SMSG_LEARNED_SPELL,
            SMSG_LEVELUP_INFO,
            SMSG_LIST_INVENTORY,
            SMSG_LOGIN_SETTIMESPEED,
            SMSG_LOGIN_VERIFY_WORLD,
            SMSG_LOGOUT_CANCEL_ACK,
            SMSG_LOGOUT_COMPLETE,
            SMSG_LOGOUT_RESPONSE,
            SMSG_LOG_XPGAIN,
            SMSG_LOOT_ALL_PASSED,
            SMSG_LOOT_CLEAR_MONEY,
            SMSG_LOOT_MONEY_NOTIFY,
            SMSG_LOOT_RELEASE_RESPONSE,
            SMSG_LOOT_REMOVED,
            SMSG_LOOT_RESPONSE,
            SMSG_LOOT_ROLL,
            SMSG_LOOT_ROLL_WON,
            SMSG_LOOT_START_ROLL,
            SMSG_MAIL_LIST_RESULT,
            SMSG_MESSAGECHAT,
            SMSG_MONSTER_MOVE,
            SMSG_MOUNTSPECIAL_ANIM,
            SMSG_MOVE_FEATHER_FALL,
            SMSG_MOVE_LAND_WALK,
            SMSG_MOVE_NORMAL_FALL,
            SMSG_MOVE_SET_HOVER,
            SMSG_MOVE_UNSET_HOVER,
            SMSG_MOVE_WATER_WALK,
            SMSG_NAME_QUERY_RESPONSE,
            SMSG_NEW_TAXI_PATH,
            SMSG_NEW_WORLD,
            SMSG_NOTIFICATION,
            SMSG_NPC_TEXT_UPDATE,
            SMSG_PAGE_TEXT_QUERY_RESPONSE,
            SMSG_PARTY_COMMAND_RESULT,
            SMSG_PARTY_MEMBER_STATS,
            SMSG_PARTY_MEMBER_STATS_FULL,
            SMSG_PAUSE_MIRROR_TIMER,
            SMSG_PERIODICAURALOG,
            SMSG_PET_ACTION_FEEDBACK,
            SMSG_PET_CAST_FAILED,
            SMSG_PET_MODE,
            SMSG_PET_NAME_QUERY_RESPONSE,
            SMSG_PET_SPELLS,
            SMSG_PLAYED_TIME,
            SMSG_PLAYERBOUND,
            SMSG_PLAY_SPELL_VISUAL,
            SMSG_PONG,
            SMSG_QUERY_TIME_RESPONSE,
            SMSG_QUESTGIVER_OFFER_REWARD,
            SMSG_QUESTGIVER_QUEST_COMPLETE,
            SMSG_QUESTGIVER_QUEST_DETAILS,
            SMSG_QUESTGIVER_QUEST_FAILED,
            SMSG_QUESTGIVER_QUEST_INVALID,
            SMSG_QUESTGIVER_QUEST_LIST,
            SMSG_QUESTGIVER_REQUEST_ITEMS,
            SMSG_QUESTGIVER_STATUS,
            SMSG_QUESTLOG_FULL,
            SMSG_QUESTUPDATE_ADD_ITEM,
            SMSG_QUESTUPDATE_ADD_KILL,
            SMSG_QUESTUPDATE_COMPLETE,
            SMSG_QUESTUPDATE_FAILEDTIMER,
            SMSG_QUEST_QUERY_RESPONSE,
            SMSG_RECEIVED_MAIL,
            SMSG_RESURRECT_REQUEST,
            SMSG_SELL_ITEM,
            SMSG_SEND_MAIL_RESULT,
            SMSG_SET_FACTION_STANDING,
            SMSG_SET_FACTION_VISIBLE,
            SMSG_SET_PROFICIENCY,
            SMSG_SHOWTAXINODES,
            SMSG_SHOW_BANK,
            SMSG_SPELLDAMAGESHIELD,
            SMSG_SPELLLOGMISS,
            SMSG_SPELL_COOLDOWN,
            SMSG_SPELL_DELAYED,
            SMSG_SPELL_FAILED_OTHER,
            SMSG_SPELL_GO,
            SMSG_SPELL_START,
            SMSG_SPELL_UPDATE_CHAIN_TARGETS,
            SMSG_SPIRIT_HEALER_CONFIRM,
            SMSG_SPLINE_SET_RUN_BACK_SPEED,
            SMSG_SPLINE_SET_RUN_SPEED,
            SMSG_SPLINE_SET_SWIM_SPEED,
            SMSG_SPLINE_SET_WALK_SPEED,
            SMSG_START_MIRROR_TIMER,
            SMSG_STOP_MIRROR_TIMER,
            SMSG_SUPERCEDED_SPELL,
            SMSG_TAXINODE_STATUS,
            SMSG_TEXT_EMOTE,
            SMSG_TRADE_STATUS_EXTENDED,
            SMSG_TRAINER_BUY_SUCCEEDED,
            SMSG_TRAINER_LIST,
            SMSG_TRANSFER_ABORTED,
            SMSG_TRANSFER_PENDING,
            SMSG_TRIGGER_CINEMATIC,
            SMSG_UPDATE_AURA_DURATION,
            SMSG_UPDATE_OBJECT,
            SMSG_UPDATE_WORLD_STATE,
            SMSG_WEATHER,
            SMSG_WHO,
        );
    }
}
