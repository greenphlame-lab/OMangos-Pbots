//! The `LANG_*` string ids — a 1:1 transcription of upstream's `Language.h`.
//!
//! Each constant is a row id in the `mangos_string` table, which
//! [`MangosStrings`](crate::mangos_strings::MangosStrings) resolves per session locale. They are
//! the *only* way this port should name a system message: a Rust string literal at the call site
//! is a divergence, because it cannot be localized and cannot be edited by a realm operator.
//!
//! The ids are `i32` (not an enum) for the same reason upstream's are a plain C enum fed to an
//! `int32` parameter: the id space is open — `MIN_MANGOS_STRING_ID .. MAX_MANGOS_STRING_ID`
//! (`1 .. 2000000000`) — and a realm may add rows this header never named.
//!
//! Not every id here has a row in the shipped `mangos_string` table, and not every row here is
//! reachable from this port yet. Both are upstream's situation too; a lookup that misses logs and
//! degrades (see [`MangosStrings::get`](crate::mangos_strings::MangosStrings::get)).
//!
//! upstream: classic/src/game/Tools/Language.h `enum MangosStrings`

/// `mangos_string` 1 (`LANG_SELECT_CHAR_OR_CREATURE`).
pub const SELECT_CHAR_OR_CREATURE: i32 = 1;
/// `mangos_string` 2 (`LANG_SELECT_CREATURE`).
pub const SELECT_CREATURE: i32 = 2;
/// `mangos_string` 3 (`LANG_SYSTEMMESSAGE`).
pub const SYSTEMMESSAGE: i32 = 3;
/// `mangos_string` 4 (`LANG_EVENTMESSAGE`).
pub const EVENTMESSAGE: i32 = 4;
/// `mangos_string` 5 (`LANG_NO_HELP_CMD`).
pub const NO_HELP_CMD: i32 = 5;
/// `mangos_string` 6 (`LANG_NO_CMD`).
pub const NO_CMD: i32 = 6;
/// `mangos_string` 7 (`LANG_NO_SUBCMD`).
pub const NO_SUBCMD: i32 = 7;
/// `mangos_string` 8 (`LANG_SUBCMDS_LIST`).
pub const SUBCMDS_LIST: i32 = 8;
/// `mangos_string` 9 (`LANG_AVIABLE_CMD`).
pub const AVIABLE_CMD: i32 = 9;
/// `mangos_string` 10 (`LANG_CMD_SYNTAX`).
pub const CMD_SYNTAX: i32 = 10;
/// `mangos_string` 11 (`LANG_ACCOUNT_LEVEL`).
pub const ACCOUNT_LEVEL: i32 = 11;
/// `mangos_string` 12 (`LANG_CONNECTED_USERS`).
pub const CONNECTED_USERS: i32 = 12;
/// `mangos_string` 13 (`LANG_UPTIME`).
pub const UPTIME: i32 = 13;
/// `mangos_string` 14 (`LANG_PLAYER_SAVED`).
pub const PLAYER_SAVED: i32 = 14;
/// `mangos_string` 15 (`LANG_PLAYERS_SAVED`).
pub const PLAYERS_SAVED: i32 = 15;
/// `mangos_string` 16 (`LANG_GMS_ON_SRV`).
pub const GMS_ON_SRV: i32 = 16;
/// `mangos_string` 17 (`LANG_GMS_NOT_LOGGED`).
pub const GMS_NOT_LOGGED: i32 = 17;
/// `mangos_string` 18 (`LANG_YOU_IN_FLIGHT`).
pub const YOU_IN_FLIGHT: i32 = 18;
/// `mangos_string` 21 (`LANG_CHAR_IN_FLIGHT`).
pub const CHAR_IN_FLIGHT: i32 = 21;
/// `mangos_string` 22 (`LANG_CHAR_NON_MOUNTED`).
pub const CHAR_NON_MOUNTED: i32 = 22;
/// `mangos_string` 23 (`LANG_YOU_IN_COMBAT`).
pub const YOU_IN_COMBAT: i32 = 23;
/// `mangos_string` 24 (`LANG_YOU_USED_IT_RECENTLY`).
pub const YOU_USED_IT_RECENTLY: i32 = 24;
/// `mangos_string` 25 (`LANG_COMMAND_NOTCHANGEPASSWORD`).
pub const COMMAND_NOTCHANGEPASSWORD: i32 = 25;
/// `mangos_string` 26 (`LANG_COMMAND_PASSWORD`).
pub const COMMAND_PASSWORD: i32 = 26;
/// `mangos_string` 27 (`LANG_COMMAND_WRONGOLDPASSWORD`).
pub const COMMAND_WRONGOLDPASSWORD: i32 = 27;
/// `mangos_string` 28 (`LANG_COMMAND_ACCLOCKLOCKED`).
pub const COMMAND_ACCLOCKLOCKED: i32 = 28;
/// `mangos_string` 29 (`LANG_COMMAND_ACCLOCKUNLOCKED`).
pub const COMMAND_ACCLOCKUNLOCKED: i32 = 29;
/// `mangos_string` 30 (`LANG_SPELL_RANK`).
pub const SPELL_RANK: i32 = 30;
/// `mangos_string` 31 (`LANG_KNOWN`).
pub const KNOWN: i32 = 31;
/// `mangos_string` 32 (`LANG_LEARN`).
pub const LEARN: i32 = 32;
/// `mangos_string` 33 (`LANG_PASSIVE`).
pub const PASSIVE: i32 = 33;
/// `mangos_string` 34 (`LANG_TALENT`).
pub const TALENT: i32 = 34;
/// `mangos_string` 35 (`LANG_ACTIVE`).
pub const ACTIVE: i32 = 35;
/// `mangos_string` 36 (`LANG_COMPLETE`).
pub const COMPLETE: i32 = 36;
/// `mangos_string` 37 (`LANG_OFFLINE`).
pub const OFFLINE: i32 = 37;
/// `mangos_string` 38 (`LANG_ON`).
pub const ON: i32 = 38;
/// `mangos_string` 39 (`LANG_OFF`).
pub const OFF: i32 = 39;
/// `mangos_string` 40 (`LANG_YOU_ARE`).
pub const YOU_ARE: i32 = 40;
/// `mangos_string` 41 (`LANG_VISIBLE`).
pub const VISIBLE: i32 = 41;
/// `mangos_string` 42 (`LANG_INVISIBLE`).
pub const INVISIBLE: i32 = 42;
/// `mangos_string` 43 (`LANG_DONE`).
pub const DONE: i32 = 43;
/// `mangos_string` 44 (`LANG_YOU`).
pub const YOU: i32 = 44;
/// `mangos_string` 45 (`LANG_UNKNOWN`).
pub const UNKNOWN: i32 = 45;
/// `mangos_string` 46 (`LANG_ERROR`).
pub const ERROR: i32 = 46;
/// `mangos_string` 47 (`LANG_NON_EXIST_CHARACTER`).
pub const NON_EXIST_CHARACTER: i32 = 47;
/// `mangos_string` 48 (`LANG_FRIEND_IGNORE_UNKNOWN`).
pub const FRIEND_IGNORE_UNKNOWN: i32 = 48;
/// `mangos_string` 49 (`LANG_LEVEL_MINREQUIRED`).
pub const LEVEL_MINREQUIRED: i32 = 49;
/// `mangos_string` 50 (`LANG_LEVEL_MINREQUIRED_AND_ITEM`).
pub const LEVEL_MINREQUIRED_AND_ITEM: i32 = 50;
/// `mangos_string` 51 (`LANG_NPC_TAINER_HELLO`).
pub const NPC_TAINER_HELLO: i32 = 51;
/// `mangos_string` 52 (`LANG_COMMAND_INVALID_ITEM_COUNT`).
pub const COMMAND_INVALID_ITEM_COUNT: i32 = 52;
/// `mangos_string` 53 (`LANG_COMMAND_MAIL_ITEMS_LIMIT`).
pub const COMMAND_MAIL_ITEMS_LIMIT: i32 = 53;
/// `mangos_string` 54 (`LANG_NEW_PASSWORDS_NOT_MATCH`).
pub const NEW_PASSWORDS_NOT_MATCH: i32 = 54;
/// `mangos_string` 55 (`LANG_PASSWORD_TOO_LONG`).
pub const PASSWORD_TOO_LONG: i32 = 55;
/// `mangos_string` 56 (`LANG_MOTD_CURRENT`).
pub const MOTD_CURRENT: i32 = 56;
/// `mangos_string` 57 (`LANG_USING_WORLD_DB`).
pub const USING_WORLD_DB: i32 = 57;
/// `mangos_string` 58 (`LANG_USING_SCRIPT_LIB`).
pub const USING_SCRIPT_LIB: i32 = 58;
/// `mangos_string` 59 (`LANG_USING_EVENT_AI`).
pub const USING_EVENT_AI: i32 = 59;
/// `mangos_string` 61 (`LANG_RA_USER`).
pub const RA_USER: i32 = 61;
/// `mangos_string` 62 (`LANG_RA_PASS`).
pub const RA_PASS: i32 = 62;
/// `mangos_string` 63 (`LANG_GM_ACCEPTS_WHISPER`).
pub const GM_ACCEPTS_WHISPER: i32 = 63;
/// `mangos_string` 64 (`LANG_GM_NO_WHISPER`).
pub const GM_NO_WHISPER: i32 = 64;
/// `mangos_string` 66 (`LANG_USING_SCRIPT_LIB_NONE`).
pub const USING_SCRIPT_LIB_NONE: i32 = 66;
/// `mangos_string` 67 (`LANG_GM_ANNOUNCE_COLOR`).
pub const GM_ANNOUNCE_COLOR: i32 = 67;
/// `mangos_string` 100 (`LANG_GLOBAL_NOTIFY`).
pub const GLOBAL_NOTIFY: i32 = 100;
/// `mangos_string` 101 (`LANG_MAP_POSITION`).
pub const MAP_POSITION: i32 = 101;
/// `mangos_string` 102 (`LANG_IS_TELEPORTED`).
pub const IS_TELEPORTED: i32 = 102;
/// `mangos_string` 103 (`LANG_CANNOT_SUMMON_TO_INST`).
pub const CANNOT_SUMMON_TO_INST: i32 = 103;
/// `mangos_string` 104 (`LANG_CANNOT_GO_TO_INST_PARTY`).
pub const CANNOT_GO_TO_INST_PARTY: i32 = 104;
/// `mangos_string` 105 (`LANG_CANNOT_GO_TO_INST_GM`).
pub const CANNOT_GO_TO_INST_GM: i32 = 105;
/// `mangos_string` 106 (`LANG_CANNOT_GO_INST_INST`).
pub const CANNOT_GO_INST_INST: i32 = 106;
/// `mangos_string` 107 (`LANG_CANNOT_SUMMON_INST_INST`).
pub const CANNOT_SUMMON_INST_INST: i32 = 107;
/// `mangos_string` 108 (`LANG_SUMMONING`).
pub const SUMMONING: i32 = 108;
/// `mangos_string` 109 (`LANG_SUMMONED_BY`).
pub const SUMMONED_BY: i32 = 109;
/// `mangos_string` 110 (`LANG_TELEPORTING_TO`).
pub const TELEPORTING_TO: i32 = 110;
/// `mangos_string` 111 (`LANG_TELEPORTED_TO_BY`).
pub const TELEPORTED_TO_BY: i32 = 111;
/// `mangos_string` 112 (`LANG_NO_PLAYER`).
pub const NO_PLAYER: i32 = 112;
/// `mangos_string` 113 (`LANG_APPEARING_AT`).
pub const APPEARING_AT: i32 = 113;
/// `mangos_string` 114 (`LANG_APPEARING_TO`).
pub const APPEARING_TO: i32 = 114;
/// `mangos_string` 115 (`LANG_BAD_VALUE`).
pub const BAD_VALUE: i32 = 115;
/// `mangos_string` 116 (`LANG_NO_CHAR_SELECTED`).
pub const NO_CHAR_SELECTED: i32 = 116;
/// `mangos_string` 117 (`LANG_NOT_IN_GROUP`).
pub const NOT_IN_GROUP: i32 = 117;
/// `mangos_string` 118 (`LANG_YOU_CHANGE_HP`).
pub const YOU_CHANGE_HP: i32 = 118;
/// `mangos_string` 119 (`LANG_YOURS_HP_CHANGED`).
pub const YOURS_HP_CHANGED: i32 = 119;
/// `mangos_string` 120 (`LANG_YOU_CHANGE_MANA`).
pub const YOU_CHANGE_MANA: i32 = 120;
/// `mangos_string` 121 (`LANG_YOURS_MANA_CHANGED`).
pub const YOURS_MANA_CHANGED: i32 = 121;
/// `mangos_string` 122 (`LANG_YOU_CHANGE_ENERGY`).
pub const YOU_CHANGE_ENERGY: i32 = 122;
/// `mangos_string` 123 (`LANG_YOURS_ENERGY_CHANGED`).
pub const YOURS_ENERGY_CHANGED: i32 = 123;
/// `mangos_string` 124 (`LANG_CURRENT_ENERGY`).
pub const CURRENT_ENERGY: i32 = 124;
/// `mangos_string` 125 (`LANG_YOU_CHANGE_RAGE`).
pub const YOU_CHANGE_RAGE: i32 = 125;
/// `mangos_string` 126 (`LANG_YOURS_RAGE_CHANGED`).
pub const YOURS_RAGE_CHANGED: i32 = 126;
/// `mangos_string` 127 (`LANG_YOU_CHANGE_LVL`).
pub const YOU_CHANGE_LVL: i32 = 127;
/// `mangos_string` 128 (`LANG_CURRENT_FACTION`).
pub const CURRENT_FACTION: i32 = 128;
/// `mangos_string` 129 (`LANG_WRONG_FACTION`).
pub const WRONG_FACTION: i32 = 129;
/// `mangos_string` 130 (`LANG_YOU_CHANGE_FACTION`).
pub const YOU_CHANGE_FACTION: i32 = 130;
/// `mangos_string` 131 (`LANG_YOU_CHANGE_SPELLMODS`).
pub const YOU_CHANGE_SPELLMODS: i32 = 131;
/// `mangos_string` 132 (`LANG_YOURS_SPELLMODS_CHANGED`).
pub const YOURS_SPELLMODS_CHANGED: i32 = 132;
/// `mangos_string` 133 (`LANG_YOU_GIVE_TAXIS`).
pub const YOU_GIVE_TAXIS: i32 = 133;
/// `mangos_string` 134 (`LANG_YOU_REMOVE_TAXIS`).
pub const YOU_REMOVE_TAXIS: i32 = 134;
/// `mangos_string` 135 (`LANG_YOURS_TAXIS_ADDED`).
pub const YOURS_TAXIS_ADDED: i32 = 135;
/// `mangos_string` 136 (`LANG_YOURS_TAXIS_REMOVED`).
pub const YOURS_TAXIS_REMOVED: i32 = 136;
/// `mangos_string` 137 (`LANG_YOU_CHANGE_ASPEED`).
pub const YOU_CHANGE_ASPEED: i32 = 137;
/// `mangos_string` 138 (`LANG_YOURS_ASPEED_CHANGED`).
pub const YOURS_ASPEED_CHANGED: i32 = 138;
/// `mangos_string` 139 (`LANG_YOU_CHANGE_SPEED`).
pub const YOU_CHANGE_SPEED: i32 = 139;
/// `mangos_string` 140 (`LANG_YOURS_SPEED_CHANGED`).
pub const YOURS_SPEED_CHANGED: i32 = 140;
/// `mangos_string` 141 (`LANG_YOU_CHANGE_SWIM_SPEED`).
pub const YOU_CHANGE_SWIM_SPEED: i32 = 141;
/// `mangos_string` 142 (`LANG_YOURS_SWIM_SPEED_CHANGED`).
pub const YOURS_SWIM_SPEED_CHANGED: i32 = 142;
/// `mangos_string` 143 (`LANG_YOU_CHANGE_BACK_SPEED`).
pub const YOU_CHANGE_BACK_SPEED: i32 = 143;
/// `mangos_string` 144 (`LANG_YOURS_BACK_SPEED_CHANGED`).
pub const YOURS_BACK_SPEED_CHANGED: i32 = 144;
/// `mangos_string` 147 (`LANG_YOU_CHANGE_SIZE`).
pub const YOU_CHANGE_SIZE: i32 = 147;
/// `mangos_string` 148 (`LANG_YOURS_SIZE_CHANGED`).
pub const YOURS_SIZE_CHANGED: i32 = 148;
/// `mangos_string` 149 (`LANG_NO_MOUNT`).
pub const NO_MOUNT: i32 = 149;
/// `mangos_string` 150 (`LANG_YOU_GIVE_MOUNT`).
pub const YOU_GIVE_MOUNT: i32 = 150;
/// `mangos_string` 151 (`LANG_MOUNT_GIVED`).
pub const MOUNT_GIVED: i32 = 151;
/// `mangos_string` 152 (`LANG_CURRENT_MONEY`).
pub const CURRENT_MONEY: i32 = 152;
/// `mangos_string` 153 (`LANG_YOU_TAKE_ALL_MONEY`).
pub const YOU_TAKE_ALL_MONEY: i32 = 153;
/// `mangos_string` 154 (`LANG_YOURS_ALL_MONEY_GONE`).
pub const YOURS_ALL_MONEY_GONE: i32 = 154;
/// `mangos_string` 155 (`LANG_YOU_TAKE_MONEY`).
pub const YOU_TAKE_MONEY: i32 = 155;
/// `mangos_string` 156 (`LANG_YOURS_MONEY_TAKEN`).
pub const YOURS_MONEY_TAKEN: i32 = 156;
/// `mangos_string` 157 (`LANG_YOU_GIVE_MONEY`).
pub const YOU_GIVE_MONEY: i32 = 157;
/// `mangos_string` 158 (`LANG_YOURS_MONEY_GIVEN`).
pub const YOURS_MONEY_GIVEN: i32 = 158;
/// `mangos_string` 159 (`LANG_YOU_HEAR_SOUND`).
pub const YOU_HEAR_SOUND: i32 = 159;
/// `mangos_string` 160 (`LANG_NEW_MONEY`).
pub const NEW_MONEY: i32 = 160;
/// `mangos_string` 161 (`LANG_REMOVE_BIT`).
pub const REMOVE_BIT: i32 = 161;
/// `mangos_string` 162 (`LANG_SET_BIT`).
pub const SET_BIT: i32 = 162;
/// `mangos_string` 163 (`LANG_COMMAND_TELE_TABLEEMPTY`).
pub const COMMAND_TELE_TABLEEMPTY: i32 = 163;
/// `mangos_string` 164 (`LANG_COMMAND_TELE_NOTFOUND`).
pub const COMMAND_TELE_NOTFOUND: i32 = 164;
/// `mangos_string` 165 (`LANG_COMMAND_TELE_PARAMETER`).
pub const COMMAND_TELE_PARAMETER: i32 = 165;
/// `mangos_string` 166 (`LANG_COMMAND_TELE_NOLOCATION`).
pub const COMMAND_TELE_NOLOCATION: i32 = 166;
/// `mangos_string` 168 (`LANG_COMMAND_TELE_LOCATION`).
pub const COMMAND_TELE_LOCATION: i32 = 168;
/// `mangos_string` 169 (`LANG_MAIL_SENT`).
pub const MAIL_SENT: i32 = 169;
/// `mangos_string` 170 (`LANG_SOUND_NOT_EXIST`).
pub const SOUND_NOT_EXIST: i32 = 170;
/// `mangos_string` 171 (`LANG_CANT_TELEPORT_SELF`).
pub const CANT_TELEPORT_SELF: i32 = 171;
/// `mangos_string` 172 (`LANG_CONSOLE_COMMAND`).
pub const CONSOLE_COMMAND: i32 = 172;
/// `mangos_string` 175 (`LANG_LIQUID_STATUS`).
pub const LIQUID_STATUS: i32 = 175;
/// `mangos_string` 176 (`LANG_COMMAND_CHANNEL_STATIC_PASSWORD`).
pub const COMMAND_CHANNEL_STATIC_PASSWORD: i32 = 176;
/// `mangos_string` 177 (`LANG_COMMAND_CHANNEL_STATIC_GLOBAL`).
pub const COMMAND_CHANNEL_STATIC_GLOBAL: i32 = 177;
/// `mangos_string` 178 (`LANG_COMMAND_CHANNEL_STATIC_SUCCESS`).
pub const COMMAND_CHANNEL_STATIC_SUCCESS: i32 = 178;
/// `mangos_string` 179 (`LANG_CHANNEL_CUSTOM_DETAILS_STATIC`).
pub const CHANNEL_CUSTOM_DETAILS_STATIC: i32 = 179;
/// `mangos_string` 180 (`LANG_CHANNEL_CUSTOM_DETAILS_PASSWORD`).
pub const CHANNEL_CUSTOM_DETAILS_PASSWORD: i32 = 180;
/// `mangos_string` 181 (`LANG_COMMAND_CHANNELS_NO_CHANNELS`).
pub const COMMAND_CHANNELS_NO_CHANNELS: i32 = 181;
/// `mangos_string` 182 (`LANG_COMMAND_CHANNELS_LIST_HEADER`).
pub const COMMAND_CHANNELS_LIST_HEADER: i32 = 182;
/// `mangos_string` 183 (`LANG_DEBUG_AREATRIGGER_ON`).
pub const DEBUG_AREATRIGGER_ON: i32 = 183;
/// `mangos_string` 184 (`LANG_DEBUG_AREATRIGGER_OFF`).
pub const DEBUG_AREATRIGGER_OFF: i32 = 184;
/// `mangos_string` 185 (`LANG_DEBUG_AREATRIGGER_REACHED`).
pub const DEBUG_AREATRIGGER_REACHED: i32 = 185;
/// `mangos_string` 200 (`LANG_NO_SELECTION`).
pub const NO_SELECTION: i32 = 200;
/// `mangos_string` 201 (`LANG_OBJECT_GUID`).
pub const OBJECT_GUID: i32 = 201;
/// `mangos_string` 202 (`LANG_TOO_LONG_NAME`).
pub const TOO_LONG_NAME: i32 = 202;
/// `mangos_string` 203 (`LANG_CHARS_ONLY`).
pub const CHARS_ONLY: i32 = 203;
/// `mangos_string` 204 (`LANG_TOO_LONG_SUBNAME`).
pub const TOO_LONG_SUBNAME: i32 = 204;
/// `mangos_string` 205 (`LANG_NOT_IMPLEMENTED`).
pub const NOT_IMPLEMENTED: i32 = 205;
/// `mangos_string` 206 (`LANG_ITEM_ADDED_TO_LIST`).
pub const ITEM_ADDED_TO_LIST: i32 = 206;
/// `mangos_string` 207 (`LANG_ITEM_NOT_FOUND`).
pub const ITEM_NOT_FOUND: i32 = 207;
/// `mangos_string` 208 (`LANG_ITEM_DELETED_FROM_LIST`).
pub const ITEM_DELETED_FROM_LIST: i32 = 208;
/// `mangos_string` 209 (`LANG_ITEM_NOT_IN_LIST`).
pub const ITEM_NOT_IN_LIST: i32 = 209;
/// `mangos_string` 210 (`LANG_ITEM_ALREADY_IN_LIST`).
pub const ITEM_ALREADY_IN_LIST: i32 = 210;
/// `mangos_string` 211 (`LANG_RESET_SPELLS_ONLINE`).
pub const RESET_SPELLS_ONLINE: i32 = 211;
/// `mangos_string` 212 (`LANG_RESET_SPELLS_OFFLINE`).
pub const RESET_SPELLS_OFFLINE: i32 = 212;
/// `mangos_string` 213 (`LANG_RESET_TALENTS_ONLINE`).
pub const RESET_TALENTS_ONLINE: i32 = 213;
/// `mangos_string` 214 (`LANG_RESET_TALENTS_OFFLINE`).
pub const RESET_TALENTS_OFFLINE: i32 = 214;
/// `mangos_string` 215 (`LANG_RESET_SPELLS`).
pub const RESET_SPELLS: i32 = 215;
/// `mangos_string` 216 (`LANG_RESET_TALENTS`).
pub const RESET_TALENTS: i32 = 216;
/// `mangos_string` 217 (`LANG_RESETALL_UNKNOWN_CASE`).
pub const RESETALL_UNKNOWN_CASE: i32 = 217;
/// `mangos_string` 218 (`LANG_RESETALL_SPELLS`).
pub const RESETALL_SPELLS: i32 = 218;
/// `mangos_string` 219 (`LANG_RESETALL_TALENTS`).
pub const RESETALL_TALENTS: i32 = 219;
/// `mangos_string` 220 (`LANG_WAYPOINT_NOTFOUND`).
pub const WAYPOINT_NOTFOUND: i32 = 220;
/// `mangos_string` 221 (`LANG_WAYPOINT_NOTFOUNDLAST`).
pub const WAYPOINT_NOTFOUNDLAST: i32 = 221;
/// `mangos_string` 222 (`LANG_WAYPOINT_NOTFOUNDPATH`).
pub const WAYPOINT_NOTFOUNDPATH: i32 = 222;
/// `mangos_string` 223 (`LANG_WAYPOINT_NOTFOUNDDBPROBLEM`).
pub const WAYPOINT_NOTFOUNDDBPROBLEM: i32 = 223;
/// `mangos_string` 224 (`LANG_WAYPOINT_NOTFOUND_NPC`).
pub const WAYPOINT_NOTFOUND_NPC: i32 = 224;
/// `mangos_string` 225 (`LANG_WAYPOINT_CREATNOTFOUND`).
pub const WAYPOINT_CREATNOTFOUND: i32 = 225;
/// `mangos_string` 226 (`LANG_WAYPOINT_VP_SELECT`).
pub const WAYPOINT_VP_SELECT: i32 = 226;
/// `mangos_string` 227 (`LANG_WAYPOINT_VP_NOTFOUND`).
pub const WAYPOINT_VP_NOTFOUND: i32 = 227;
/// `mangos_string` 228 (`LANG_WAYPOINT_VP_NOTCREATED`).
pub const WAYPOINT_VP_NOTCREATED: i32 = 228;
/// `mangos_string` 229 (`LANG_WAYPOINT_VP_ALLREMOVED`).
pub const WAYPOINT_VP_ALLREMOVED: i32 = 229;
/// `mangos_string` 230 (`LANG_WAYPOINT_NOTCREATED`).
pub const WAYPOINT_NOTCREATED: i32 = 230;
/// `mangos_string` 231 (`LANG_WAYPOINT_NOGUID`).
pub const WAYPOINT_NOGUID: i32 = 231;
/// `mangos_string` 232 (`LANG_WAYPOINT_NOWAYPOINTGIVEN`).
pub const WAYPOINT_NOWAYPOINTGIVEN: i32 = 232;
/// `mangos_string` 233 (`LANG_WAYPOINT_ARGUMENTREQ`).
pub const WAYPOINT_ARGUMENTREQ: i32 = 233;
/// `mangos_string` 234 (`LANG_WAYPOINT_ADDED`).
pub const WAYPOINT_ADDED: i32 = 234;
/// `mangos_string` 235 (`LANG_WAYPOINT_ADDED_NO`).
pub const WAYPOINT_ADDED_NO: i32 = 235;
/// `mangos_string` 236 (`LANG_WAYPOINT_CHANGED`).
pub const WAYPOINT_CHANGED: i32 = 236;
/// `mangos_string` 237 (`LANG_WAYPOINT_CHANGED_NO`).
pub const WAYPOINT_CHANGED_NO: i32 = 237;
/// `mangos_string` 238 (`LANG_WAYPOINT_EXPORTED`).
pub const WAYPOINT_EXPORTED: i32 = 238;
/// `mangos_string` 239 (`LANG_WAYPOINT_NOTHINGTOEXPORT`).
pub const WAYPOINT_NOTHINGTOEXPORT: i32 = 239;
/// `mangos_string` 240 (`LANG_WAYPOINT_IMPORTED`).
pub const WAYPOINT_IMPORTED: i32 = 240;
/// `mangos_string` 241 (`LANG_WAYPOINT_REMOVED`).
pub const WAYPOINT_REMOVED: i32 = 241;
/// `mangos_string` 242 (`LANG_WAYPOINT_NOTREMOVED`).
pub const WAYPOINT_NOTREMOVED: i32 = 242;
/// `mangos_string` 243 (`LANG_WAYPOINT_TOOFAR1`).
pub const WAYPOINT_TOOFAR1: i32 = 243;
/// `mangos_string` 244 (`LANG_WAYPOINT_TOOFAR2`).
pub const WAYPOINT_TOOFAR2: i32 = 244;
/// `mangos_string` 245 (`LANG_WAYPOINT_TOOFAR3`).
pub const WAYPOINT_TOOFAR3: i32 = 245;
/// `mangos_string` 246 (`LANG_WAYPOINT_INFO_TITLE`).
pub const WAYPOINT_INFO_TITLE: i32 = 246;
/// `mangos_string` 247 (`LANG_WAYPOINT_INFO_WAITTIME`).
pub const WAYPOINT_INFO_WAITTIME: i32 = 247;
/// `mangos_string` 248 (`LANG_WAYPOINT_INFO_ORI`).
pub const WAYPOINT_INFO_ORI: i32 = 248;
/// `mangos_string` 249 (`LANG_WAYPOINT_INFO_SCRIPTID`).
pub const WAYPOINT_INFO_SCRIPTID: i32 = 249;
/// `mangos_string` 250 (`LANG_WAYPOINT_INFO_UNK_SCRIPTID`).
pub const WAYPOINT_INFO_UNK_SCRIPTID: i32 = 250;
/// `mangos_string` 251 (`LANG_WAYPOINT_INFO_TEXT`).
pub const WAYPOINT_INFO_TEXT: i32 = 251;
/// `mangos_string` 252 (`LANG_WAYPOINT_INFO_AISCRIPT`).
pub const WAYPOINT_INFO_AISCRIPT: i32 = 252;
/// `mangos_string` 253 (`LANG_RENAME_PLAYER`).
pub const RENAME_PLAYER: i32 = 253;
/// `mangos_string` 254 (`LANG_RENAME_PLAYER_GUID`).
pub const RENAME_PLAYER_GUID: i32 = 254;
/// `mangos_string` 255 (`LANG_WAYPOINT_WPCREATNOTFOUND`).
pub const WAYPOINT_WPCREATNOTFOUND: i32 = 255;
/// `mangos_string` 256 (`LANG_WAYPOINT_NPCNOTFOUND`).
pub const WAYPOINT_NPCNOTFOUND: i32 = 256;
/// `mangos_string` 257 (`LANG_MOVE_TYPE_SET`).
pub const MOVE_TYPE_SET: i32 = 257;
/// `mangos_string` 258 (`LANG_MOVE_TYPE_SET_NODEL`).
pub const MOVE_TYPE_SET_NODEL: i32 = 258;
/// `mangos_string` 259 (`LANG_USE_BOL`).
pub const USE_BOL: i32 = 259;
/// `mangos_string` 260 (`LANG_VALUE_SAVED`).
pub const VALUE_SAVED: i32 = 260;
/// `mangos_string` 261 (`LANG_VALUE_SAVED_REJOIN`).
pub const VALUE_SAVED_REJOIN: i32 = 261;
/// `mangos_string` 262 (`LANG_COMMAND_GOAREATRNOTFOUND`).
pub const COMMAND_GOAREATRNOTFOUND: i32 = 262;
/// `mangos_string` 263 (`LANG_INVALID_TARGET_COORD`).
pub const INVALID_TARGET_COORD: i32 = 263;
/// `mangos_string` 264 (`LANG_INVALID_ZONE_COORD`).
pub const INVALID_ZONE_COORD: i32 = 264;
/// `mangos_string` 265 (`LANG_INVALID_ZONE_MAP`).
pub const INVALID_ZONE_MAP: i32 = 265;
/// `mangos_string` 266 (`LANG_COMMAND_TARGETOBJNOTFOUND`).
pub const COMMAND_TARGETOBJNOTFOUND: i32 = 266;
/// `mangos_string` 267 (`LANG_COMMAND_GOOBJNOTFOUND`).
pub const COMMAND_GOOBJNOTFOUND: i32 = 267;
/// `mangos_string` 268 (`LANG_COMMAND_GOCREATNOTFOUND`).
pub const COMMAND_GOCREATNOTFOUND: i32 = 268;
/// `mangos_string` 270 (`LANG_COMMAND_DELCREATMESSAGE`).
pub const COMMAND_DELCREATMESSAGE: i32 = 270;
/// `mangos_string` 271 (`LANG_COMMAND_CREATUREMOVED`).
pub const COMMAND_CREATUREMOVED: i32 = 271;
/// `mangos_string` 272 (`LANG_COMMAND_CREATUREATSAMEMAP`).
pub const COMMAND_CREATUREATSAMEMAP: i32 = 272;
/// `mangos_string` 273 (`LANG_COMMAND_OBJNOTFOUND`).
pub const COMMAND_OBJNOTFOUND: i32 = 273;
/// `mangos_string` 274 (`LANG_COMMAND_DELOBJREFERCREATURE`).
pub const COMMAND_DELOBJREFERCREATURE: i32 = 274;
/// `mangos_string` 275 (`LANG_COMMAND_DELOBJMESSAGE`).
pub const COMMAND_DELOBJMESSAGE: i32 = 275;
/// `mangos_string` 276 (`LANG_COMMAND_TURNOBJMESSAGE`).
pub const COMMAND_TURNOBJMESSAGE: i32 = 276;
/// `mangos_string` 277 (`LANG_COMMAND_MOVEOBJMESSAGE`).
pub const COMMAND_MOVEOBJMESSAGE: i32 = 277;
/// `mangos_string` 278 (`LANG_COMMAND_VENDORSELECTION`).
pub const COMMAND_VENDORSELECTION: i32 = 278;
/// `mangos_string` 279 (`LANG_COMMAND_NEEDITEMSEND`).
pub const COMMAND_NEEDITEMSEND: i32 = 279;
/// `mangos_string` 280 (`LANG_COMMAND_ADDVENDORITEMITEMS`).
pub const COMMAND_ADDVENDORITEMITEMS: i32 = 280;
/// `mangos_string` 281 (`LANG_COMMAND_KICKSELF`).
pub const COMMAND_KICKSELF: i32 = 281;
/// `mangos_string` 282 (`LANG_COMMAND_KICKMESSAGE`).
pub const COMMAND_KICKMESSAGE: i32 = 282;
/// `mangos_string` 284 (`LANG_COMMAND_WHISPERACCEPTING`).
pub const COMMAND_WHISPERACCEPTING: i32 = 284;
/// `mangos_string` 285 (`LANG_COMMAND_WHISPERON`).
pub const COMMAND_WHISPERON: i32 = 285;
/// `mangos_string` 286 (`LANG_COMMAND_WHISPEROFF`).
pub const COMMAND_WHISPEROFF: i32 = 286;
/// `mangos_string` 287 (`LANG_COMMAND_CREATGUIDNOTFOUND`).
pub const COMMAND_CREATGUIDNOTFOUND: i32 = 287;
/// `mangos_string` 297 (`LANG_COMMAND_SPAWNDIST`).
pub const COMMAND_SPAWNDIST: i32 = 297;
/// `mangos_string` 298 (`LANG_COMMAND_SPAWNTIME`).
pub const COMMAND_SPAWNTIME: i32 = 298;
/// `mangos_string` 299 (`LANG_COMMAND_MODIFY_HONOR`).
pub const COMMAND_MODIFY_HONOR: i32 = 299;
/// `mangos_string` 300 (`LANG_YOUR_CHAT_DISABLED`).
pub const YOUR_CHAT_DISABLED: i32 = 300;
/// `mangos_string` 301 (`LANG_YOU_DISABLE_CHAT`).
pub const YOU_DISABLE_CHAT: i32 = 301;
/// `mangos_string` 302 (`LANG_CHAT_ALREADY_ENABLED`).
pub const CHAT_ALREADY_ENABLED: i32 = 302;
/// `mangos_string` 303 (`LANG_YOUR_CHAT_ENABLED`).
pub const YOUR_CHAT_ENABLED: i32 = 303;
/// `mangos_string` 304 (`LANG_YOU_ENABLE_CHAT`).
pub const YOU_ENABLE_CHAT: i32 = 304;
/// `mangos_string` 305 (`LANG_COMMAND_MODIFY_REP`).
pub const COMMAND_MODIFY_REP: i32 = 305;
/// `mangos_string` 307 (`LANG_COMMAND_FACTION_NOTFOUND`).
pub const COMMAND_FACTION_NOTFOUND: i32 = 307;
/// `mangos_string` 308 (`LANG_COMMAND_FACTION_UNKNOWN`).
pub const COMMAND_FACTION_UNKNOWN: i32 = 308;
/// `mangos_string` 309 (`LANG_COMMAND_FACTION_INVPARAM`).
pub const COMMAND_FACTION_INVPARAM: i32 = 309;
/// `mangos_string` 310 (`LANG_COMMAND_FACTION_DELTA`).
pub const COMMAND_FACTION_DELTA: i32 = 310;
/// `mangos_string` 311 (`LANG_FACTION_LIST`).
pub const FACTION_LIST: i32 = 311;
/// `mangos_string` 312 (`LANG_FACTION_VISIBLE`).
pub const FACTION_VISIBLE: i32 = 312;
/// `mangos_string` 313 (`LANG_FACTION_ATWAR`).
pub const FACTION_ATWAR: i32 = 313;
/// `mangos_string` 314 (`LANG_FACTION_PEACE_FORCED`).
pub const FACTION_PEACE_FORCED: i32 = 314;
/// `mangos_string` 315 (`LANG_FACTION_HIDDEN`).
pub const FACTION_HIDDEN: i32 = 315;
/// `mangos_string` 316 (`LANG_FACTION_INVISIBLE_FORCED`).
pub const FACTION_INVISIBLE_FORCED: i32 = 316;
/// `mangos_string` 317 (`LANG_FACTION_INACTIVE`).
pub const FACTION_INACTIVE: i32 = 317;
/// `mangos_string` 318 (`LANG_REP_HATED`).
pub const REP_HATED: i32 = 318;
/// `mangos_string` 319 (`LANG_REP_HOSTILE`).
pub const REP_HOSTILE: i32 = 319;
/// `mangos_string` 320 (`LANG_REP_UNFRIENDLY`).
pub const REP_UNFRIENDLY: i32 = 320;
/// `mangos_string` 321 (`LANG_REP_NEUTRAL`).
pub const REP_NEUTRAL: i32 = 321;
/// `mangos_string` 322 (`LANG_REP_FRIENDLY`).
pub const REP_FRIENDLY: i32 = 322;
/// `mangos_string` 323 (`LANG_REP_HONORED`).
pub const REP_HONORED: i32 = 323;
/// `mangos_string` 324 (`LANG_REP_REVERED`).
pub const REP_REVERED: i32 = 324;
/// `mangos_string` 325 (`LANG_REP_EXALTED`).
pub const REP_EXALTED: i32 = 325;
/// `mangos_string` 326 (`LANG_COMMAND_FACTION_NOREP_ERROR`).
pub const COMMAND_FACTION_NOREP_ERROR: i32 = 326;
/// `mangos_string` 327 (`LANG_FACTION_NOREPUTATION`).
pub const FACTION_NOREPUTATION: i32 = 327;
/// `mangos_string` 328 (`LANG_LOOKUP_PLAYER_ACCOUNT`).
pub const LOOKUP_PLAYER_ACCOUNT: i32 = 328;
/// `mangos_string` 329 (`LANG_LOOKUP_PLAYER_CHARACTER`).
pub const LOOKUP_PLAYER_CHARACTER: i32 = 329;
/// `mangos_string` 330 (`LANG_NO_PLAYERS_FOUND`).
pub const NO_PLAYERS_FOUND: i32 = 330;
/// `mangos_string` 331 (`LANG_EXTENDED_COST_NOT_EXIST`).
pub const EXTENDED_COST_NOT_EXIST: i32 = 331;
/// `mangos_string` 332 (`LANG_GM_ON`).
pub const GM_ON: i32 = 332;
/// `mangos_string` 333 (`LANG_GM_OFF`).
pub const GM_OFF: i32 = 333;
/// `mangos_string` 334 (`LANG_GM_CHAT_ON`).
pub const GM_CHAT_ON: i32 = 334;
/// `mangos_string` 335 (`LANG_GM_CHAT_OFF`).
pub const GM_CHAT_OFF: i32 = 335;
/// `mangos_string` 336 (`LANG_YOU_REPAIR_ITEMS`).
pub const YOU_REPAIR_ITEMS: i32 = 336;
/// `mangos_string` 337 (`LANG_YOUR_ITEMS_REPAIRED`).
pub const YOUR_ITEMS_REPAIRED: i32 = 337;
/// `mangos_string` 338 (`LANG_YOU_SET_WATERWALK`).
pub const YOU_SET_WATERWALK: i32 = 338;
/// `mangos_string` 339 (`LANG_YOUR_WATERWALK_SET`).
pub const YOUR_WATERWALK_SET: i32 = 339;
/// `mangos_string` 340 (`LANG_CREATURE_FOLLOW_YOU_NOW`).
pub const CREATURE_FOLLOW_YOU_NOW: i32 = 340;
/// `mangos_string` 341 (`LANG_CREATURE_NOT_FOLLOW_YOU`).
pub const CREATURE_NOT_FOLLOW_YOU: i32 = 341;
/// `mangos_string` 342 (`LANG_CREATURE_NOT_FOLLOW_YOU_NOW`).
pub const CREATURE_NOT_FOLLOW_YOU_NOW: i32 = 342;
/// `mangos_string` 343 (`LANG_CREATURE_NON_TAMEABLE`).
pub const CREATURE_NON_TAMEABLE: i32 = 343;
/// `mangos_string` 344 (`LANG_YOU_ALREADY_HAVE_PET`).
pub const YOU_ALREADY_HAVE_PET: i32 = 344;
/// `mangos_string` 347 (`LANG_COMMAND_GOTAXINODENOTFOUND`).
pub const COMMAND_GOTAXINODENOTFOUND: i32 = 347;
/// `mangos_string` 348 (`LANG_GAMEOBJECT_HAVE_INVALID_DATA`).
pub const GAMEOBJECT_HAVE_INVALID_DATA: i32 = 348;
/// `mangos_string` 357 (`LANG_AREATRIGER_NOT_HAS_TARGET`).
pub const AREATRIGER_NOT_HAS_TARGET: i32 = 357;
/// `mangos_string` 358 (`LANG_COMMAND_NOTRIGGERFOUND`).
pub const COMMAND_NOTRIGGERFOUND: i32 = 358;
/// `mangos_string` 359 (`LANG_TRIGGER_TARGET_LIST_CHAT`).
pub const TRIGGER_TARGET_LIST_CHAT: i32 = 359;
/// `mangos_string` 360 (`LANG_TRIGGER_TARGET_LIST_CONSOLE`).
pub const TRIGGER_TARGET_LIST_CONSOLE: i32 = 360;
/// `mangos_string` 361 (`LANG_TRIGGER_LIST_CHAT`).
pub const TRIGGER_LIST_CHAT: i32 = 361;
/// `mangos_string` 362 (`LANG_TRIGGER_LIST_CONSOLE`).
pub const TRIGGER_LIST_CONSOLE: i32 = 362;
/// `mangos_string` 363 (`LANG_TRIGGER_DIST`).
pub const TRIGGER_DIST: i32 = 363;
/// `mangos_string` 364 (`LANG_TRIGGER_TAVERN`).
pub const TRIGGER_TAVERN: i32 = 364;
/// `mangos_string` 365 (`LANG_TRIGGER_QUEST`).
pub const TRIGGER_QUEST: i32 = 365;
/// `mangos_string` 366 (`LANG_TRIGGER_EXPLORE_QUEST`).
pub const TRIGGER_EXPLORE_QUEST: i32 = 366;
/// `mangos_string` 367 (`LANG_TRIGGER_REQ_LEVEL`).
pub const TRIGGER_REQ_LEVEL: i32 = 367;
/// `mangos_string` 368 (`LANG_TRIGGER_REQ_ITEMS`).
pub const TRIGGER_REQ_ITEMS: i32 = 368;
/// `mangos_string` 369 (`LANG_TRIGGER_REQ_QUEST`).
pub const TRIGGER_REQ_QUEST: i32 = 369;
/// `mangos_string` 376 (`LANG_POOL_ENTRY_LIST_CHAT`).
pub const POOL_ENTRY_LIST_CHAT: i32 = 376;
/// `mangos_string` 377 (`LANG_NO_POOL_FOR_MAP`).
pub const NO_POOL_FOR_MAP: i32 = 377;
/// `mangos_string` 378 (`LANG_POOL_LIST_NON_INSTANCE`).
pub const POOL_LIST_NON_INSTANCE: i32 = 378;
/// `mangos_string` 379 (`LANG_POOL_SPAWNS_NON_INSTANCE`).
pub const POOL_SPAWNS_NON_INSTANCE: i32 = 379;
/// `mangos_string` 380 (`LANG_POOL_CHANCE_CREATURE_LIST_CHAT`).
pub const POOL_CHANCE_CREATURE_LIST_CHAT: i32 = 380;
/// `mangos_string` 381 (`LANG_POOL_CHANCE_CREATURE_LIST_CONSOLE`).
pub const POOL_CHANCE_CREATURE_LIST_CONSOLE: i32 = 381;
/// `mangos_string` 382 (`LANG_POOL_CREATURE_LIST_CHAT`).
pub const POOL_CREATURE_LIST_CHAT: i32 = 382;
/// `mangos_string` 383 (`LANG_POOL_CREATURE_LIST_CONSOLE`).
pub const POOL_CREATURE_LIST_CONSOLE: i32 = 383;
/// `mangos_string` 384 (`LANG_POOL_CHANCE_GO_LIST_CHAT`).
pub const POOL_CHANCE_GO_LIST_CHAT: i32 = 384;
/// `mangos_string` 385 (`LANG_POOL_CHANCE_GO_LIST_CONSOLE`).
pub const POOL_CHANCE_GO_LIST_CONSOLE: i32 = 385;
/// `mangos_string` 386 (`LANG_POOL_GO_LIST_CHAT`).
pub const POOL_GO_LIST_CHAT: i32 = 386;
/// `mangos_string` 387 (`LANG_POOL_GO_LIST_CONSOLE`).
pub const POOL_GO_LIST_CONSOLE: i32 = 387;
/// `mangos_string` 388 (`LANG_POOL_CHANCE_CREATURE_LIST_HEADER`).
pub const POOL_CHANCE_CREATURE_LIST_HEADER: i32 = 388;
/// `mangos_string` 389 (`LANG_POOL_CREATURE_LIST_HEADER`).
pub const POOL_CREATURE_LIST_HEADER: i32 = 389;
/// `mangos_string` 390 (`LANG_POOL_CHANCE_GO_LIST_HEADER`).
pub const POOL_CHANCE_GO_LIST_HEADER: i32 = 390;
/// `mangos_string` 391 (`LANG_POOL_GO_LIST_HEADER`).
pub const POOL_GO_LIST_HEADER: i32 = 391;
/// `mangos_string` 392 (`LANG_POOL_INFO_HEADER_CHAT`).
pub const POOL_INFO_HEADER_CHAT: i32 = 392;
/// `mangos_string` 393 (`LANG_POOL_INFO_HEADER_CONSOLE`).
pub const POOL_INFO_HEADER_CONSOLE: i32 = 393;
/// `mangos_string` 394 (`LANG_POOL_INFO_HEADER`).
pub const POOL_INFO_HEADER: i32 = 394;
/// `mangos_string` 395 (`LANG_NO_POOL`).
pub const NO_POOL: i32 = 395;
/// `mangos_string` 396 (`LANG_POOL_ENTRY_LIST_CONSOLE`).
pub const POOL_ENTRY_LIST_CONSOLE: i32 = 396;
/// `mangos_string` 397 (`LANG_POOL_CHANCE_POOL_LIST_HEADER`).
pub const POOL_CHANCE_POOL_LIST_HEADER: i32 = 397;
/// `mangos_string` 398 (`LANG_POOL_POOL_LIST_HEADER`).
pub const POOL_POOL_LIST_HEADER: i32 = 398;
/// `mangos_string` 399 (`LANG_POOL_CHANCE_POOL_LIST_CHAT`).
pub const POOL_CHANCE_POOL_LIST_CHAT: i32 = 399;
/// `mangos_string` 400 (`LANG_SCRIPTS_RELOADED_ANNOUNCE`).
pub const SCRIPTS_RELOADED_ANNOUNCE: i32 = 400;
/// `mangos_string` 401 (`LANG_YOU_CHANGE_SECURITY`).
pub const YOU_CHANGE_SECURITY: i32 = 401;
/// `mangos_string` 402 (`LANG_YOURS_SECURITY_CHANGED`).
pub const YOURS_SECURITY_CHANGED: i32 = 402;
/// `mangos_string` 403 (`LANG_YOURS_SECURITY_IS_LOW`).
pub const YOURS_SECURITY_IS_LOW: i32 = 403;
/// `mangos_string` 404 (`LANG_CREATURE_MOVE_DISABLED`).
pub const CREATURE_MOVE_DISABLED: i32 = 404;
/// `mangos_string` 405 (`LANG_CREATURE_MOVE_ENABLED`).
pub const CREATURE_MOVE_ENABLED: i32 = 405;
/// `mangos_string` 406 (`LANG_NO_WEATHER`).
pub const NO_WEATHER: i32 = 406;
/// `mangos_string` 407 (`LANG_WEATHER_DISABLED`).
pub const WEATHER_DISABLED: i32 = 407;
/// `mangos_string` 408 (`LANG_BAN_YOUBANNED`).
pub const BAN_YOUBANNED: i32 = 408;
/// `mangos_string` 409 (`LANG_BAN_YOUPERMBANNED`).
pub const BAN_YOUPERMBANNED: i32 = 409;
/// `mangos_string` 410 (`LANG_BAN_NOTFOUND`).
pub const BAN_NOTFOUND: i32 = 410;
/// `mangos_string` 411 (`LANG_UNBAN_UNBANNED`).
pub const UNBAN_UNBANNED: i32 = 411;
/// `mangos_string` 412 (`LANG_UNBAN_ERROR`).
pub const UNBAN_ERROR: i32 = 412;
/// `mangos_string` 413 (`LANG_ACCOUNT_NOT_EXIST`).
pub const ACCOUNT_NOT_EXIST: i32 = 413;
/// `mangos_string` 414 (`LANG_BANINFO_NOCHARACTER`).
pub const BANINFO_NOCHARACTER: i32 = 414;
/// `mangos_string` 415 (`LANG_BANINFO_NOIP`).
pub const BANINFO_NOIP: i32 = 415;
/// `mangos_string` 416 (`LANG_BANINFO_NOACCOUNTBAN`).
pub const BANINFO_NOACCOUNTBAN: i32 = 416;
/// `mangos_string` 417 (`LANG_BANINFO_BANHISTORY`).
pub const BANINFO_BANHISTORY: i32 = 417;
/// `mangos_string` 418 (`LANG_BANINFO_HISTORYENTRY`).
pub const BANINFO_HISTORYENTRY: i32 = 418;
/// `mangos_string` 419 (`LANG_BANINFO_INFINITE`).
pub const BANINFO_INFINITE: i32 = 419;
/// `mangos_string` 420 (`LANG_BANINFO_NEVER`).
pub const BANINFO_NEVER: i32 = 420;
/// `mangos_string` 421 (`LANG_BANINFO_YES`).
pub const BANINFO_YES: i32 = 421;
/// `mangos_string` 422 (`LANG_BANINFO_NO`).
pub const BANINFO_NO: i32 = 422;
/// `mangos_string` 423 (`LANG_BANINFO_IPENTRY`).
pub const BANINFO_IPENTRY: i32 = 423;
/// `mangos_string` 424 (`LANG_BANLIST_NOIP`).
pub const BANLIST_NOIP: i32 = 424;
/// `mangos_string` 425 (`LANG_BANLIST_NOACCOUNT`).
pub const BANLIST_NOACCOUNT: i32 = 425;
/// `mangos_string` 426 (`LANG_BANLIST_NOCHARACTER`).
pub const BANLIST_NOCHARACTER: i32 = 426;
/// `mangos_string` 427 (`LANG_BANLIST_MATCHINGIP`).
pub const BANLIST_MATCHINGIP: i32 = 427;
/// `mangos_string` 428 (`LANG_BANLIST_MATCHINGACCOUNT`).
pub const BANLIST_MATCHINGACCOUNT: i32 = 428;
/// `mangos_string` 429 (`LANG_COMMAND_LEARN_MANY_SPELLS`).
pub const COMMAND_LEARN_MANY_SPELLS: i32 = 429;
/// `mangos_string` 430 (`LANG_COMMAND_LEARN_CLASS_SPELLS`).
pub const COMMAND_LEARN_CLASS_SPELLS: i32 = 430;
/// `mangos_string` 431 (`LANG_COMMAND_LEARN_CLASS_TALENTS`).
pub const COMMAND_LEARN_CLASS_TALENTS: i32 = 431;
/// `mangos_string` 432 (`LANG_COMMAND_LEARN_ALL_LANG`).
pub const COMMAND_LEARN_ALL_LANG: i32 = 432;
/// `mangos_string` 433 (`LANG_COMMAND_LEARN_ALL_CRAFT`).
pub const COMMAND_LEARN_ALL_CRAFT: i32 = 433;
/// `mangos_string` 434 (`LANG_COMMAND_COULDNOTFIND`).
pub const COMMAND_COULDNOTFIND: i32 = 434;
/// `mangos_string` 435 (`LANG_COMMAND_ITEMIDINVALID`).
pub const COMMAND_ITEMIDINVALID: i32 = 435;
/// `mangos_string` 436 (`LANG_COMMAND_NOITEMFOUND`).
pub const COMMAND_NOITEMFOUND: i32 = 436;
/// `mangos_string` 437 (`LANG_COMMAND_LISTOBJINVALIDID`).
pub const COMMAND_LISTOBJINVALIDID: i32 = 437;
/// `mangos_string` 438 (`LANG_COMMAND_LISTITEMMESSAGE`).
pub const COMMAND_LISTITEMMESSAGE: i32 = 438;
/// `mangos_string` 439 (`LANG_COMMAND_LISTOBJMESSAGE`).
pub const COMMAND_LISTOBJMESSAGE: i32 = 439;
/// `mangos_string` 440 (`LANG_COMMAND_INVALIDCREATUREID`).
pub const COMMAND_INVALIDCREATUREID: i32 = 440;
/// `mangos_string` 441 (`LANG_COMMAND_LISTCREATUREMESSAGE`).
pub const COMMAND_LISTCREATUREMESSAGE: i32 = 441;
/// `mangos_string` 442 (`LANG_COMMAND_NOAREAFOUND`).
pub const COMMAND_NOAREAFOUND: i32 = 442;
/// `mangos_string` 443 (`LANG_COMMAND_NOITEMSETFOUND`).
pub const COMMAND_NOITEMSETFOUND: i32 = 443;
/// `mangos_string` 444 (`LANG_COMMAND_NOSKILLFOUND`).
pub const COMMAND_NOSKILLFOUND: i32 = 444;
/// `mangos_string` 445 (`LANG_COMMAND_NOSPELLFOUND`).
pub const COMMAND_NOSPELLFOUND: i32 = 445;
/// `mangos_string` 446 (`LANG_COMMAND_NOQUESTFOUND`).
pub const COMMAND_NOQUESTFOUND: i32 = 446;
/// `mangos_string` 447 (`LANG_COMMAND_NOCREATUREFOUND`).
pub const COMMAND_NOCREATUREFOUND: i32 = 447;
/// `mangos_string` 448 (`LANG_COMMAND_NOGAMEOBJECTFOUND`).
pub const COMMAND_NOGAMEOBJECTFOUND: i32 = 448;
/// `mangos_string` 449 (`LANG_COMMAND_GRAVEYARDNOEXIST`).
pub const COMMAND_GRAVEYARDNOEXIST: i32 = 449;
/// `mangos_string` 450 (`LANG_COMMAND_GRAVEYARDALRLINKED`).
pub const COMMAND_GRAVEYARDALRLINKED: i32 = 450;
/// `mangos_string` 451 (`LANG_COMMAND_GRAVEYARDLINKED`).
pub const COMMAND_GRAVEYARDLINKED: i32 = 451;
/// `mangos_string` 452 (`LANG_COMMAND_GRAVEYARDWRONGZONE`).
pub const COMMAND_GRAVEYARDWRONGZONE: i32 = 452;
/// `mangos_string` 454 (`LANG_COMMAND_GRAVEYARDERROR`).
pub const COMMAND_GRAVEYARDERROR: i32 = 454;
/// `mangos_string` 455 (`LANG_COMMAND_GRAVEYARD_NOTEAM`).
pub const COMMAND_GRAVEYARD_NOTEAM: i32 = 455;
/// `mangos_string` 456 (`LANG_COMMAND_GRAVEYARD_ANY`).
pub const COMMAND_GRAVEYARD_ANY: i32 = 456;
/// `mangos_string` 457 (`LANG_COMMAND_GRAVEYARD_ALLIANCE`).
pub const COMMAND_GRAVEYARD_ALLIANCE: i32 = 457;
/// `mangos_string` 458 (`LANG_COMMAND_GRAVEYARD_HORDE`).
pub const COMMAND_GRAVEYARD_HORDE: i32 = 458;
/// `mangos_string` 459 (`LANG_COMMAND_GRAVEYARDNEAREST`).
pub const COMMAND_GRAVEYARDNEAREST: i32 = 459;
/// `mangos_string` 460 (`LANG_COMMAND_ZONENOGRAVEYARDS`).
pub const COMMAND_ZONENOGRAVEYARDS: i32 = 460;
/// `mangos_string` 461 (`LANG_COMMAND_ZONENOGRAFACTION`).
pub const COMMAND_ZONENOGRAFACTION: i32 = 461;
/// `mangos_string` 462 (`LANG_COMMAND_TP_ALREADYEXIST`).
pub const COMMAND_TP_ALREADYEXIST: i32 = 462;
/// `mangos_string` 463 (`LANG_COMMAND_TP_ADDED`).
pub const COMMAND_TP_ADDED: i32 = 463;
/// `mangos_string` 464 (`LANG_COMMAND_TP_ADDEDERR`).
pub const COMMAND_TP_ADDEDERR: i32 = 464;
/// `mangos_string` 465 (`LANG_COMMAND_TP_DELETED`).
pub const COMMAND_TP_DELETED: i32 = 465;
/// `mangos_string` 466 (`LANG_COMMAND_NOTAXINODEFOUND`).
pub const COMMAND_NOTAXINODEFOUND: i32 = 466;
/// `mangos_string` 467 (`LANG_COMMAND_TARGET_LISTAURAS`).
pub const COMMAND_TARGET_LISTAURAS: i32 = 467;
/// `mangos_string` 468 (`LANG_COMMAND_TARGET_AURADETAIL`).
pub const COMMAND_TARGET_AURADETAIL: i32 = 468;
/// `mangos_string` 469 (`LANG_COMMAND_TARGET_LISTAURATYPE`).
pub const COMMAND_TARGET_LISTAURATYPE: i32 = 469;
/// `mangos_string` 470 (`LANG_COMMAND_TARGET_AURASIMPLE`).
pub const COMMAND_TARGET_AURASIMPLE: i32 = 470;
/// `mangos_string` 471 (`LANG_COMMAND_QUEST_NOTFOUND`).
pub const COMMAND_QUEST_NOTFOUND: i32 = 471;
/// `mangos_string` 472 (`LANG_COMMAND_QUEST_STARTFROMITEM`).
pub const COMMAND_QUEST_STARTFROMITEM: i32 = 472;
/// `mangos_string` 473 (`LANG_COMMAND_QUEST_REMOVED`).
pub const COMMAND_QUEST_REMOVED: i32 = 473;
/// `mangos_string` 474 (`LANG_COMMAND_QUEST_REWARDED`).
pub const COMMAND_QUEST_REWARDED: i32 = 474;
/// `mangos_string` 475 (`LANG_COMMAND_QUEST_COMPLETE`).
pub const COMMAND_QUEST_COMPLETE: i32 = 475;
/// `mangos_string` 476 (`LANG_COMMAND_QUEST_ACTIVE`).
pub const COMMAND_QUEST_ACTIVE: i32 = 476;
/// `mangos_string` 477 (`LANG_COMMAND_FLYMODE_STATUS`).
pub const COMMAND_FLYMODE_STATUS: i32 = 477;
/// `mangos_string` 478 (`LANG_COMMAND_OPCODESENT`).
pub const COMMAND_OPCODESENT: i32 = 478;
/// `mangos_string` 479 (`LANG_COMMAND_IMPORT_SUCCESS`).
pub const COMMAND_IMPORT_SUCCESS: i32 = 479;
/// `mangos_string` 480 (`LANG_COMMAND_IMPORT_FAILED`).
pub const COMMAND_IMPORT_FAILED: i32 = 480;
/// `mangos_string` 481 (`LANG_COMMAND_EXPORT_SUCCESS`).
pub const COMMAND_EXPORT_SUCCESS: i32 = 481;
/// `mangos_string` 482 (`LANG_COMMAND_EXPORT_FAILED`).
pub const COMMAND_EXPORT_FAILED: i32 = 482;
/// `mangos_string` 483 (`LANG_COMMAND_SPELL_BROKEN`).
pub const COMMAND_SPELL_BROKEN: i32 = 483;
/// `mangos_string` 484 (`LANG_SET_SKILL`).
pub const SET_SKILL: i32 = 484;
/// `mangos_string` 485 (`LANG_SET_SKILL_ERROR`).
pub const SET_SKILL_ERROR: i32 = 485;
/// `mangos_string` 486 (`LANG_INVALID_SKILL_ID`).
pub const INVALID_SKILL_ID: i32 = 486;
/// `mangos_string` 487 (`LANG_LEARNING_GM_SKILLS`).
pub const LEARNING_GM_SKILLS: i32 = 487;
/// `mangos_string` 488 (`LANG_YOU_KNOWN_SPELL`).
pub const YOU_KNOWN_SPELL: i32 = 488;
/// `mangos_string` 489 (`LANG_TARGET_KNOWN_SPELL`).
pub const TARGET_KNOWN_SPELL: i32 = 489;
/// `mangos_string` 490 (`LANG_UNKNOWN_SPELL`).
pub const UNKNOWN_SPELL: i32 = 490;
/// `mangos_string` 491 (`LANG_FORGET_SPELL`).
pub const FORGET_SPELL: i32 = 491;
/// `mangos_string` 492 (`LANG_REMOVEALL_COOLDOWN`).
pub const REMOVEALL_COOLDOWN: i32 = 492;
/// `mangos_string` 493 (`LANG_REMOVE_COOLDOWN`).
pub const REMOVE_COOLDOWN: i32 = 493;
/// `mangos_string` 494 (`LANG_ADDITEM`).
pub const ADDITEM: i32 = 494;
/// `mangos_string` 495 (`LANG_ADDITEMSET`).
pub const ADDITEMSET: i32 = 495;
/// `mangos_string` 496 (`LANG_REMOVEITEM`).
pub const REMOVEITEM: i32 = 496;
/// `mangos_string` 497 (`LANG_ITEM_CANNOT_CREATE`).
pub const ITEM_CANNOT_CREATE: i32 = 497;
/// `mangos_string` 498 (`LANG_INSERT_GUILD_NAME`).
pub const INSERT_GUILD_NAME: i32 = 498;
/// `mangos_string` 499 (`LANG_PLAYER_NOT_FOUND`).
pub const PLAYER_NOT_FOUND: i32 = 499;
/// `mangos_string` 500 (`LANG_PLAYER_IN_GUILD`).
pub const PLAYER_IN_GUILD: i32 = 500;
/// `mangos_string` 501 (`LANG_GUILD_NOT_CREATED`).
pub const GUILD_NOT_CREATED: i32 = 501;
/// `mangos_string` 502 (`LANG_NO_ITEMS_FROM_ITEMSET_FOUND`).
pub const NO_ITEMS_FROM_ITEMSET_FOUND: i32 = 502;
/// `mangos_string` 503 (`LANG_DISTANCE`).
pub const DISTANCE: i32 = 503;
/// `mangos_string` 504 (`LANG_ITEM_SLOT`).
pub const ITEM_SLOT: i32 = 504;
/// `mangos_string` 505 (`LANG_ITEM_SLOT_NOT_EXIST`).
pub const ITEM_SLOT_NOT_EXIST: i32 = 505;
/// `mangos_string` 506 (`LANG_ITEM_ADDED_TO_SLOT`).
pub const ITEM_ADDED_TO_SLOT: i32 = 506;
/// `mangos_string` 507 (`LANG_ITEM_SAVE_FAILED`).
pub const ITEM_SAVE_FAILED: i32 = 507;
/// `mangos_string` 508 (`LANG_ITEMLIST_SLOT`).
pub const ITEMLIST_SLOT: i32 = 508;
/// `mangos_string` 509 (`LANG_ITEMLIST_MAIL`).
pub const ITEMLIST_MAIL: i32 = 509;
/// `mangos_string` 510 (`LANG_ITEMLIST_AUCTION`).
pub const ITEMLIST_AUCTION: i32 = 510;
/// `mangos_string` 511 (`LANG_WRONG_LINK_TYPE`).
pub const WRONG_LINK_TYPE: i32 = 511;
/// `mangos_string` 512 (`LANG_ITEM_LIST_CHAT`).
pub const ITEM_LIST_CHAT: i32 = 512;
/// `mangos_string` 513 (`LANG_QUEST_LIST_CHAT`).
pub const QUEST_LIST_CHAT: i32 = 513;
/// `mangos_string` 514 (`LANG_CREATURE_ENTRY_LIST_CHAT`).
pub const CREATURE_ENTRY_LIST_CHAT: i32 = 514;
/// `mangos_string` 515 (`LANG_CREATURE_LIST_CHAT`).
pub const CREATURE_LIST_CHAT: i32 = 515;
/// `mangos_string` 516 (`LANG_GO_ENTRY_LIST_CHAT`).
pub const GO_ENTRY_LIST_CHAT: i32 = 516;
/// `mangos_string` 517 (`LANG_GO_MIXED_LIST_CHAT`).
pub const GO_MIXED_LIST_CHAT: i32 = 517;
/// `mangos_string` 518 (`LANG_ITEMSET_LIST_CHAT`).
pub const ITEMSET_LIST_CHAT: i32 = 518;
/// `mangos_string` 519 (`LANG_TELE_LIST`).
pub const TELE_LIST: i32 = 519;
/// `mangos_string` 520 (`LANG_SPELL_LIST`).
pub const SPELL_LIST: i32 = 520;
/// `mangos_string` 521 (`LANG_SKILL_LIST_CHAT`).
pub const SKILL_LIST_CHAT: i32 = 521;
/// `mangos_string` 522 (`LANG_GAMEOBJECT_NOT_EXIST`).
pub const GAMEOBJECT_NOT_EXIST: i32 = 522;
/// `mangos_string` 523 (`LANG_GAMEOBJECT_CURRENT`).
pub const GAMEOBJECT_CURRENT: i32 = 523;
/// `mangos_string` 524 (`LANG_GAMEOBJECT_DETAIL`).
pub const GAMEOBJECT_DETAIL: i32 = 524;
/// `mangos_string` 525 (`LANG_GAMEOBJECT_ADD`).
pub const GAMEOBJECT_ADD: i32 = 525;
/// `mangos_string` 526 (`LANG_MOVEGENS_LIST`).
pub const MOVEGENS_LIST: i32 = 526;
/// `mangos_string` 527 (`LANG_MOVEGENS_IDLE`).
pub const MOVEGENS_IDLE: i32 = 527;
/// `mangos_string` 528 (`LANG_MOVEGENS_RANDOM`).
pub const MOVEGENS_RANDOM: i32 = 528;
/// `mangos_string` 529 (`LANG_MOVEGENS_WAYPOINT`).
pub const MOVEGENS_WAYPOINT: i32 = 529;
/// `mangos_string` 530 (`LANG_MOVEGENS_ANIMAL_RANDOM`).
pub const MOVEGENS_ANIMAL_RANDOM: i32 = 530;
/// `mangos_string` 531 (`LANG_MOVEGENS_CONFUSED`).
pub const MOVEGENS_CONFUSED: i32 = 531;
/// `mangos_string` 532 (`LANG_MOVEGENS_CHASE_PLAYER`).
pub const MOVEGENS_CHASE_PLAYER: i32 = 532;
/// `mangos_string` 533 (`LANG_MOVEGENS_CHASE_CREATURE`).
pub const MOVEGENS_CHASE_CREATURE: i32 = 533;
/// `mangos_string` 534 (`LANG_MOVEGENS_CHASE_NULL`).
pub const MOVEGENS_CHASE_NULL: i32 = 534;
/// `mangos_string` 535 (`LANG_MOVEGENS_HOME_CREATURE`).
pub const MOVEGENS_HOME_CREATURE: i32 = 535;
/// `mangos_string` 536 (`LANG_MOVEGENS_HOME_PLAYER`).
pub const MOVEGENS_HOME_PLAYER: i32 = 536;
/// `mangos_string` 537 (`LANG_MOVEGENS_FLIGHT`).
pub const MOVEGENS_FLIGHT: i32 = 537;
/// `mangos_string` 538 (`LANG_MOVEGENS_UNKNOWN`).
pub const MOVEGENS_UNKNOWN: i32 = 538;
/// `mangos_string` 539 (`LANG_NPCINFO_CHAR`).
pub const NPCINFO_CHAR: i32 = 539;
/// `mangos_string` 540 (`LANG_NPCINFO_LEVEL`).
pub const NPCINFO_LEVEL: i32 = 540;
/// `mangos_string` 541 (`LANG_NPCINFO_HEALTH`).
pub const NPCINFO_HEALTH: i32 = 541;
/// `mangos_string` 542 (`LANG_NPCINFO_FLAGS`).
pub const NPCINFO_FLAGS: i32 = 542;
/// `mangos_string` 543 (`LANG_NPCINFO_LOOT`).
pub const NPCINFO_LOOT: i32 = 543;
/// `mangos_string` 544 (`LANG_NPCINFO_POSITION`).
pub const NPCINFO_POSITION: i32 = 544;
/// `mangos_string` 545 (`LANG_NPCINFO_VENDOR`).
pub const NPCINFO_VENDOR: i32 = 545;
/// `mangos_string` 546 (`LANG_NPCINFO_TRAINER`).
pub const NPCINFO_TRAINER: i32 = 546;
/// `mangos_string` 547 (`LANG_NPCINFO_DUNGEON_ID`).
pub const NPCINFO_DUNGEON_ID: i32 = 547;
/// `mangos_string` 548 (`LANG_PINFO_ACCOUNT`).
pub const PINFO_ACCOUNT: i32 = 548;
/// `mangos_string` 549 (`LANG_PINFO_LEVEL`).
pub const PINFO_LEVEL: i32 = 549;
/// `mangos_string` 550 (`LANG_PINFO_NO_REP`).
pub const PINFO_NO_REP: i32 = 550;
/// `mangos_string` 551 (`LANG_YOU_SET_EXPLORE_ALL`).
pub const YOU_SET_EXPLORE_ALL: i32 = 551;
/// `mangos_string` 552 (`LANG_YOU_SET_EXPLORE_NOTHING`).
pub const YOU_SET_EXPLORE_NOTHING: i32 = 552;
/// `mangos_string` 553 (`LANG_YOURS_EXPLORE_SET_ALL`).
pub const YOURS_EXPLORE_SET_ALL: i32 = 553;
/// `mangos_string` 554 (`LANG_YOURS_EXPLORE_SET_NOTHING`).
pub const YOURS_EXPLORE_SET_NOTHING: i32 = 554;
/// `mangos_string` 557 (`LANG_YOURS_LEVEL_UP`).
pub const YOURS_LEVEL_UP: i32 = 557;
/// `mangos_string` 558 (`LANG_YOURS_LEVEL_DOWN`).
pub const YOURS_LEVEL_DOWN: i32 = 558;
/// `mangos_string` 559 (`LANG_YOURS_LEVEL_PROGRESS_RESET`).
pub const YOURS_LEVEL_PROGRESS_RESET: i32 = 559;
/// `mangos_string` 560 (`LANG_EXPLORE_AREA`).
pub const EXPLORE_AREA: i32 = 560;
/// `mangos_string` 561 (`LANG_UNEXPLORE_AREA`).
pub const UNEXPLORE_AREA: i32 = 561;
/// `mangos_string` 564 (`LANG_TOO_BIG_INDEX`).
pub const TOO_BIG_INDEX: i32 = 564;
/// `mangos_string` 565 (`LANG_SET_UINT`).
pub const SET_UINT: i32 = 565;
/// `mangos_string` 566 (`LANG_SET_UINT_FIELD`).
pub const SET_UINT_FIELD: i32 = 566;
/// `mangos_string` 567 (`LANG_SET_FLOAT`).
pub const SET_FLOAT: i32 = 567;
/// `mangos_string` 568 (`LANG_SET_FLOAT_FIELD`).
pub const SET_FLOAT_FIELD: i32 = 568;
/// `mangos_string` 569 (`LANG_GET_UINT`).
pub const GET_UINT: i32 = 569;
/// `mangos_string` 570 (`LANG_GET_UINT_FIELD`).
pub const GET_UINT_FIELD: i32 = 570;
/// `mangos_string` 571 (`LANG_GET_FLOAT`).
pub const GET_FLOAT: i32 = 571;
/// `mangos_string` 572 (`LANG_GET_FLOAT_FIELD`).
pub const GET_FLOAT_FIELD: i32 = 572;
/// `mangos_string` 573 (`LANG_AREATRIGGER_LIST`).
pub const AREATRIGGER_LIST: i32 = 573;
/// `mangos_string` 575 (`LANG_CHANGE_INT32`).
pub const CHANGE_INT32: i32 = 575;
/// `mangos_string` 576 (`LANG_CHANGE_INT32_FIELD`).
pub const CHANGE_INT32_FIELD: i32 = 576;
/// `mangos_string` 577 (`LANG_INVISIBLE_INVISIBLE`).
pub const INVISIBLE_INVISIBLE: i32 = 577;
/// `mangos_string` 578 (`LANG_INVISIBLE_VISIBLE`).
pub const INVISIBLE_VISIBLE: i32 = 578;
/// `mangos_string` 579 (`LANG_SELECTED_TARGET_NOT_HAVE_VICTIM`).
pub const SELECTED_TARGET_NOT_HAVE_VICTIM: i32 = 579;
/// `mangos_string` 580 (`LANG_COMMAND_LEARN_ALL_DEFAULT_AND_QUEST`).
pub const COMMAND_LEARN_ALL_DEFAULT_AND_QUEST: i32 = 580;
/// `mangos_string` 581 (`LANG_COMMAND_NEAROBJMESSAGE`).
pub const COMMAND_NEAROBJMESSAGE: i32 = 581;
/// `mangos_string` 582 (`LANG_COMMAND_RAWPAWNTIMES`).
pub const COMMAND_RAWPAWNTIMES: i32 = 582;
/// `mangos_string` 583 (`LANG_EVENT_ENTRY_LIST_CHAT`).
pub const EVENT_ENTRY_LIST_CHAT: i32 = 583;
/// `mangos_string` 584 (`LANG_NOEVENTFOUND`).
pub const NOEVENTFOUND: i32 = 584;
/// `mangos_string` 585 (`LANG_EVENT_NOT_EXIST`).
pub const EVENT_NOT_EXIST: i32 = 585;
/// `mangos_string` 586 (`LANG_EVENT_INFO`).
pub const EVENT_INFO: i32 = 586;
/// `mangos_string` 587 (`LANG_EVENT_ALREADY_ACTIVE`).
pub const EVENT_ALREADY_ACTIVE: i32 = 587;
/// `mangos_string` 588 (`LANG_EVENT_NOT_ACTIVE`).
pub const EVENT_NOT_ACTIVE: i32 = 588;
/// `mangos_string` 589 (`LANG_MOVEGENS_POINT`).
pub const MOVEGENS_POINT: i32 = 589;
/// `mangos_string` 590 (`LANG_MOVEGENS_FEAR`).
pub const MOVEGENS_FEAR: i32 = 590;
/// `mangos_string` 591 (`LANG_MOVEGENS_DISTRACT`).
pub const MOVEGENS_DISTRACT: i32 = 591;
/// `mangos_string` 592 (`LANG_COMMAND_LEARN_ALL_RECIPES`).
pub const COMMAND_LEARN_ALL_RECIPES: i32 = 592;
/// `mangos_string` 593 (`LANG_BANLIST_ACCOUNTS`).
pub const BANLIST_ACCOUNTS: i32 = 593;
/// `mangos_string` 594 (`LANG_BANLIST_ACCOUNTS_HEADER`).
pub const BANLIST_ACCOUNTS_HEADER: i32 = 594;
/// `mangos_string` 595 (`LANG_BANLIST_IPS`).
pub const BANLIST_IPS: i32 = 595;
/// `mangos_string` 596 (`LANG_BANLIST_IPS_HEADER`).
pub const BANLIST_IPS_HEADER: i32 = 596;
/// `mangos_string` 597 (`LANG_GMLIST`).
pub const GMLIST: i32 = 597;
/// `mangos_string` 598 (`LANG_GMLIST_HEADER`).
pub const GMLIST_HEADER: i32 = 598;
/// `mangos_string` 599 (`LANG_GMLIST_EMPTY`).
pub const GMLIST_EMPTY: i32 = 599;
/// `mangos_string` 600 (`LANG_BG_A_WINS`).
pub const BG_A_WINS: i32 = 600;
/// `mangos_string` 601 (`LANG_BG_H_WINS`).
pub const BG_H_WINS: i32 = 601;
/// `mangos_string` 602 (`LANG_BG_WS_START_ONE_MINUTE`).
pub const BG_WS_START_ONE_MINUTE: i32 = 602;
/// `mangos_string` 603 (`LANG_BG_WS_START_HALF_MINUTE`).
pub const BG_WS_START_HALF_MINUTE: i32 = 603;
/// `mangos_string` 604 (`LANG_BG_WS_HAS_BEGUN`).
pub const BG_WS_HAS_BEGUN: i32 = 604;
/// `mangos_string` 605 (`LANG_BG_WS_CAPTURED_HF`).
pub const BG_WS_CAPTURED_HF: i32 = 605;
/// `mangos_string` 606 (`LANG_BG_WS_CAPTURED_AF`).
pub const BG_WS_CAPTURED_AF: i32 = 606;
/// `mangos_string` 607 (`LANG_BG_WS_DROPPED_HF`).
pub const BG_WS_DROPPED_HF: i32 = 607;
/// `mangos_string` 608 (`LANG_BG_WS_DROPPED_AF`).
pub const BG_WS_DROPPED_AF: i32 = 608;
/// `mangos_string` 609 (`LANG_BG_WS_RETURNED_AF`).
pub const BG_WS_RETURNED_AF: i32 = 609;
/// `mangos_string` 610 (`LANG_BG_WS_RETURNED_HF`).
pub const BG_WS_RETURNED_HF: i32 = 610;
/// `mangos_string` 611 (`LANG_BG_WS_PICKEDUP_HF`).
pub const BG_WS_PICKEDUP_HF: i32 = 611;
/// `mangos_string` 612 (`LANG_BG_WS_PICKEDUP_AF`).
pub const BG_WS_PICKEDUP_AF: i32 = 612;
/// `mangos_string` 613 (`LANG_BG_WS_F_PLACED`).
pub const BG_WS_F_PLACED: i32 = 613;
/// `mangos_string` 614 (`LANG_BG_WS_ALLIANCE_FLAG_RESPAWNED`).
pub const BG_WS_ALLIANCE_FLAG_RESPAWNED: i32 = 614;
/// `mangos_string` 615 (`LANG_BG_WS_HORDE_FLAG_RESPAWNED`).
pub const BG_WS_HORDE_FLAG_RESPAWNED: i32 = 615;
/// `mangos_string` 650 (`LANG_BG_ALLY`).
pub const BG_ALLY: i32 = 650;
/// `mangos_string` 651 (`LANG_BG_HORDE`).
pub const BG_HORDE: i32 = 651;
/// `mangos_string` 652 (`LANG_BG_AB_NODE_STABLES`).
pub const BG_AB_NODE_STABLES: i32 = 652;
/// `mangos_string` 653 (`LANG_BG_AB_NODE_BLACKSMITH`).
pub const BG_AB_NODE_BLACKSMITH: i32 = 653;
/// `mangos_string` 654 (`LANG_BG_AB_NODE_FARM`).
pub const BG_AB_NODE_FARM: i32 = 654;
/// `mangos_string` 655 (`LANG_BG_AB_NODE_LUMBER_MILL`).
pub const BG_AB_NODE_LUMBER_MILL: i32 = 655;
/// `mangos_string` 656 (`LANG_BG_AB_NODE_GOLD_MINE`).
pub const BG_AB_NODE_GOLD_MINE: i32 = 656;
/// `mangos_string` 657 (`LANG_BG_AB_NODE_TAKEN`).
pub const BG_AB_NODE_TAKEN: i32 = 657;
/// `mangos_string` 658 (`LANG_BG_AB_NODE_DEFENDED`).
pub const BG_AB_NODE_DEFENDED: i32 = 658;
/// `mangos_string` 659 (`LANG_BG_AB_NODE_ASSAULTED`).
pub const BG_AB_NODE_ASSAULTED: i32 = 659;
/// `mangos_string` 660 (`LANG_BG_AB_NODE_CLAIMED`).
pub const BG_AB_NODE_CLAIMED: i32 = 660;
/// `mangos_string` 661 (`LANG_BG_AB_START_ONE_MINUTE`).
pub const BG_AB_START_ONE_MINUTE: i32 = 661;
/// `mangos_string` 662 (`LANG_BG_AB_START_HALF_MINUTE`).
pub const BG_AB_START_HALF_MINUTE: i32 = 662;
/// `mangos_string` 663 (`LANG_BG_AB_HAS_BEGUN`).
pub const BG_AB_HAS_BEGUN: i32 = 663;
/// `mangos_string` 664 (`LANG_BG_AB_A_NEAR_VICTORY`).
pub const BG_AB_A_NEAR_VICTORY: i32 = 664;
/// `mangos_string` 665 (`LANG_BG_AB_H_NEAR_VICTORY`).
pub const BG_AB_H_NEAR_VICTORY: i32 = 665;
/// `mangos_string` 666 (`LANG_BG_MARK_BY_MAIL`).
pub const BG_MARK_BY_MAIL: i32 = 666;
/// `mangos_string` 705 (`LANG_WAIT_BEFORE_SPEAKING`).
pub const WAIT_BEFORE_SPEAKING: i32 = 705;
/// `mangos_string` 706 (`LANG_NOT_EQUIPPED_ITEM`).
pub const NOT_EQUIPPED_ITEM: i32 = 706;
/// `mangos_string` 707 (`LANG_PLAYER_DND`).
pub const PLAYER_DND: i32 = 707;
/// `mangos_string` 708 (`LANG_PLAYER_AFK`).
pub const PLAYER_AFK: i32 = 708;
/// `mangos_string` 709 (`LANG_PLAYER_DND_DEFAULT`).
pub const PLAYER_DND_DEFAULT: i32 = 709;
/// `mangos_string` 710 (`LANG_PLAYER_AFK_DEFAULT`).
pub const PLAYER_AFK_DEFAULT: i32 = 710;
/// `mangos_string` 711 (`LANG_BG_QUEUE_ANNOUNCE_SELF`).
pub const BG_QUEUE_ANNOUNCE_SELF: i32 = 711;
/// `mangos_string` 712 (`LANG_BG_QUEUE_ANNOUNCE_WORLD`).
pub const BG_QUEUE_ANNOUNCE_WORLD: i32 = 712;
/// `mangos_string` 715 (`LANG_YOUR_BG_LEVEL_REQ_ERROR`).
pub const YOUR_BG_LEVEL_REQ_ERROR: i32 = 715;
/// `mangos_string` 717 (`LANG_BG_STARTED_ANNOUNCE_WORLD`).
pub const BG_STARTED_ANNOUNCE_WORLD: i32 = 717;
/// `mangos_string` 720 (`LANG_BG_GROUP_TOO_LARGE`).
pub const BG_GROUP_TOO_LARGE: i32 = 720;
/// `mangos_string` 727 (`LANG_BG_GROUP_OFFLINE_MEMBER`).
pub const BG_GROUP_OFFLINE_MEMBER: i32 = 727;
/// `mangos_string` 728 (`LANG_BG_GROUP_MIXED_FACTION`).
pub const BG_GROUP_MIXED_FACTION: i32 = 728;
/// `mangos_string` 729 (`LANG_BG_GROUP_MIXED_LEVELS`).
pub const BG_GROUP_MIXED_LEVELS: i32 = 729;
/// `mangos_string` 730 (`LANG_BG_GROUP_MEMBER_ALREADY_IN_QUEUE`).
pub const BG_GROUP_MEMBER_ALREADY_IN_QUEUE: i32 = 730;
/// `mangos_string` 731 (`LANG_BG_GROUP_MEMBER_DESERTER`).
pub const BG_GROUP_MEMBER_DESERTER: i32 = 731;
/// `mangos_string` 732 (`LANG_BG_GROUP_MEMBER_NO_FREE_QUEUE_SLOTS`).
pub const BG_GROUP_MEMBER_NO_FREE_QUEUE_SLOTS: i32 = 732;
/// `mangos_string` 733 (`LANG_CANNOT_TELE_TO_BG`).
pub const CANNOT_TELE_TO_BG: i32 = 733;
/// `mangos_string` 734 (`LANG_CANNOT_SUMMON_TO_BG`).
pub const CANNOT_SUMMON_TO_BG: i32 = 734;
/// `mangos_string` 735 (`LANG_CANNOT_GO_TO_BG_GM`).
pub const CANNOT_GO_TO_BG_GM: i32 = 735;
/// `mangos_string` 736 (`LANG_CANNOT_GO_TO_BG_FROM_BG`).
pub const CANNOT_GO_TO_BG_FROM_BG: i32 = 736;
/// `mangos_string` 739 (`LANG_DEBUG_BG_ON`).
pub const DEBUG_BG_ON: i32 = 739;
/// `mangos_string` 740 (`LANG_DEBUG_BG_OFF`).
pub const DEBUG_BG_OFF: i32 = 740;
/// `mangos_string` 750 (`LANG_BATTLEGROUND_PREMATURE_FINISH_WARNING`).
pub const BATTLEGROUND_PREMATURE_FINISH_WARNING: i32 = 750;
/// `mangos_string` 751 (`LANG_BATTLEGROUND_PREMATURE_FINISH_WARNING_SECS`).
pub const BATTLEGROUND_PREMATURE_FINISH_WARNING_SECS: i32 = 751;
/// `mangos_string` 752 (`LANG_BATTLEGROUND_ONLY_ALLIANCE_USE`).
pub const BATTLEGROUND_ONLY_ALLIANCE_USE: i32 = 752;
/// `mangos_string` 753 (`LANG_BATTLEGROUND_ONLY_HORDE_USE`).
pub const BATTLEGROUND_ONLY_HORDE_USE: i32 = 753;
/// `mangos_string` 759 (`LANG_BG_AV_TOWER_TAKEN`).
pub const BG_AV_TOWER_TAKEN: i32 = 759;
/// `mangos_string` 760 (`LANG_BG_AV_TOWER_ASSAULTED`).
pub const BG_AV_TOWER_ASSAULTED: i32 = 760;
/// `mangos_string` 761 (`LANG_BG_AV_TOWER_DEFENDED`).
pub const BG_AV_TOWER_DEFENDED: i32 = 761;
/// `mangos_string` 762 (`LANG_BG_AV_GRAVE_TAKEN`).
pub const BG_AV_GRAVE_TAKEN: i32 = 762;
/// `mangos_string` 763 (`LANG_BG_AV_GRAVE_DEFENDED`).
pub const BG_AV_GRAVE_DEFENDED: i32 = 763;
/// `mangos_string` 764 (`LANG_BG_AV_GRAVE_ASSAULTED`).
pub const BG_AV_GRAVE_ASSAULTED: i32 = 764;
/// `mangos_string` 765 (`LANG_BG_AV_MINE_TAKEN`).
pub const BG_AV_MINE_TAKEN: i32 = 765;
/// `mangos_string` 766 (`LANG_BG_AV_MINE_NORTH`).
pub const BG_AV_MINE_NORTH: i32 = 766;
/// `mangos_string` 767 (`LANG_BG_AV_MINE_SOUTH`).
pub const BG_AV_MINE_SOUTH: i32 = 767;
/// `mangos_string` 768 (`LANG_BG_AV_NODE_GRAVE_STORM_AID`).
pub const BG_AV_NODE_GRAVE_STORM_AID: i32 = 768;
/// `mangos_string` 769 (`LANG_BG_AV_NODE_TOWER_DUN_S`).
pub const BG_AV_NODE_TOWER_DUN_S: i32 = 769;
/// `mangos_string` 770 (`LANG_BG_AV_NODE_TOWER_DUN_N`).
pub const BG_AV_NODE_TOWER_DUN_N: i32 = 770;
/// `mangos_string` 771 (`LANG_BG_AV_NODE_GRAVE_STORMPIKE`).
pub const BG_AV_NODE_GRAVE_STORMPIKE: i32 = 771;
/// `mangos_string` 772 (`LANG_BG_AV_NODE_TOWER_ICEWING`).
pub const BG_AV_NODE_TOWER_ICEWING: i32 = 772;
/// `mangos_string` 773 (`LANG_BG_AV_NODE_GRAVE_STONE`).
pub const BG_AV_NODE_GRAVE_STONE: i32 = 773;
/// `mangos_string` 774 (`LANG_BG_AV_NODE_TOWER_STONE`).
pub const BG_AV_NODE_TOWER_STONE: i32 = 774;
/// `mangos_string` 775 (`LANG_BG_AV_NODE_GRAVE_SNOW`).
pub const BG_AV_NODE_GRAVE_SNOW: i32 = 775;
/// `mangos_string` 776 (`LANG_BG_AV_NODE_TOWER_ICE`).
pub const BG_AV_NODE_TOWER_ICE: i32 = 776;
/// `mangos_string` 777 (`LANG_BG_AV_NODE_GRAVE_ICE`).
pub const BG_AV_NODE_GRAVE_ICE: i32 = 777;
/// `mangos_string` 778 (`LANG_BG_AV_NODE_TOWER_POINT`).
pub const BG_AV_NODE_TOWER_POINT: i32 = 778;
/// `mangos_string` 779 (`LANG_BG_AV_NODE_GRAVE_FROST`).
pub const BG_AV_NODE_GRAVE_FROST: i32 = 779;
/// `mangos_string` 780 (`LANG_BG_AV_NODE_TOWER_FROST_E`).
pub const BG_AV_NODE_TOWER_FROST_E: i32 = 780;
/// `mangos_string` 781 (`LANG_BG_AV_NODE_TOWER_FROST_W`).
pub const BG_AV_NODE_TOWER_FROST_W: i32 = 781;
/// `mangos_string` 782 (`LANG_BG_AV_NODE_GRAVE_FROST_HUT`).
pub const BG_AV_NODE_GRAVE_FROST_HUT: i32 = 782;
/// `mangos_string` 784 (`LANG_BG_AV_START_ONE_MINUTE`).
pub const BG_AV_START_ONE_MINUTE: i32 = 784;
/// `mangos_string` 785 (`LANG_BG_AV_START_HALF_MINUTE`).
pub const BG_AV_START_HALF_MINUTE: i32 = 785;
/// `mangos_string` 786 (`LANG_BG_AV_HAS_BEGUN`).
pub const BG_AV_HAS_BEGUN: i32 = 786;
/// `mangos_string` 787 (`LANG_BG_AV_A_NEAR_LOSE`).
pub const BG_AV_A_NEAR_LOSE: i32 = 787;
/// `mangos_string` 788 (`LANG_BG_AV_H_NEAR_LOSE`).
pub const BG_AV_H_NEAR_LOSE: i32 = 788;
/// `mangos_string` 789 (`LANG_BG_AV_H_GENERAL_DEAD`).
pub const BG_AV_H_GENERAL_DEAD: i32 = 789;
/// `mangos_string` 790 (`LANG_BG_AV_A_GENERAL_DEAD`).
pub const BG_AV_A_GENERAL_DEAD: i32 = 790;
/// `mangos_string` 801 (`LANG_NOT_ENOUGH_GOLD`).
pub const NOT_ENOUGH_GOLD: i32 = 801;
/// `mangos_string` 802 (`LANG_NOT_FREE_TRADE_SLOTS`).
pub const NOT_FREE_TRADE_SLOTS: i32 = 802;
/// `mangos_string` 803 (`LANG_NOT_PARTNER_FREE_TRADE_SLOTS`).
pub const NOT_PARTNER_FREE_TRADE_SLOTS: i32 = 803;
/// `mangos_string` 804 (`LANG_YOU_NOT_HAVE_PERMISSION`).
pub const YOU_NOT_HAVE_PERMISSION: i32 = 804;
/// `mangos_string` 805 (`LANG_UNKNOWN_LANGUAGE`).
pub const UNKNOWN_LANGUAGE: i32 = 805;
/// `mangos_string` 806 (`LANG_NOT_LEARNED_LANGUAGE`).
pub const NOT_LEARNED_LANGUAGE: i32 = 806;
/// `mangos_string` 807 (`LANG_NEED_CHARACTER_NAME`).
pub const NEED_CHARACTER_NAME: i32 = 807;
/// `mangos_string` 808 (`LANG_PLAYER_NOT_EXIST_OR_OFFLINE`).
pub const PLAYER_NOT_EXIST_OR_OFFLINE: i32 = 808;
/// `mangos_string` 809 (`LANG_ACCOUNT_FOR_PLAYER_NOT_FOUND`).
pub const ACCOUNT_FOR_PLAYER_NOT_FOUND: i32 = 809;
/// `mangos_string` 811 (`LANG_GUILD_MASTER`).
pub const GUILD_MASTER: i32 = 811;
/// `mangos_string` 812 (`LANG_GUILD_OFFICER`).
pub const GUILD_OFFICER: i32 = 812;
/// `mangos_string` 813 (`LANG_GUILD_VETERAN`).
pub const GUILD_VETERAN: i32 = 813;
/// `mangos_string` 814 (`LANG_GUILD_MEMBER`).
pub const GUILD_MEMBER: i32 = 814;
/// `mangos_string` 815 (`LANG_GUILD_INITIATE`).
pub const GUILD_INITIATE: i32 = 815;
/// `mangos_string` 1000 (`LANG_COMMAND_EXIT`).
pub const COMMAND_EXIT: i32 = 1000;
/// `mangos_string` 1001 (`LANG_ACCOUNT_DELETED`).
pub const ACCOUNT_DELETED: i32 = 1001;
/// `mangos_string` 1002 (`LANG_ACCOUNT_NOT_DELETED_SQL_ERROR`).
pub const ACCOUNT_NOT_DELETED_SQL_ERROR: i32 = 1002;
/// `mangos_string` 1003 (`LANG_ACCOUNT_NOT_DELETED`).
pub const ACCOUNT_NOT_DELETED: i32 = 1003;
/// `mangos_string` 1004 (`LANG_ACCOUNT_CREATED`).
pub const ACCOUNT_CREATED: i32 = 1004;
/// `mangos_string` 1005 (`LANG_ACCOUNT_TOO_LONG`).
pub const ACCOUNT_TOO_LONG: i32 = 1005;
/// `mangos_string` 1006 (`LANG_ACCOUNT_ALREADY_EXIST`).
pub const ACCOUNT_ALREADY_EXIST: i32 = 1006;
/// `mangos_string` 1007 (`LANG_ACCOUNT_NOT_CREATED_SQL_ERROR`).
pub const ACCOUNT_NOT_CREATED_SQL_ERROR: i32 = 1007;
/// `mangos_string` 1008 (`LANG_ACCOUNT_NOT_CREATED`).
pub const ACCOUNT_NOT_CREATED: i32 = 1008;
/// `mangos_string` 1009 (`LANG_CHARACTER_DELETED`).
pub const CHARACTER_DELETED: i32 = 1009;
/// `mangos_string` 1010 (`LANG_ACCOUNT_LIST_HEADER`).
pub const ACCOUNT_LIST_HEADER: i32 = 1010;
/// `mangos_string` 1012 (`LANG_ACCOUNT_LIST_BAR`).
pub const ACCOUNT_LIST_BAR: i32 = 1012;
/// `mangos_string` 1013 (`LANG_ACCOUNT_LIST_LINE_CONSOLE`).
pub const ACCOUNT_LIST_LINE_CONSOLE: i32 = 1013;
/// `mangos_string` 1014 (`LANG_ACCOUNT_LIST_EMPTY`).
pub const ACCOUNT_LIST_EMPTY: i32 = 1014;
/// `mangos_string` 1015 (`LANG_QUIT_WRONG_USE_ERROR`).
pub const QUIT_WRONG_USE_ERROR: i32 = 1015;
/// `mangos_string` 1016 (`LANG_CHARACTER_DELETED_LIST_HEADER`).
pub const CHARACTER_DELETED_LIST_HEADER: i32 = 1016;
/// `mangos_string` 1017 (`LANG_CHARACTER_DELETED_LIST_LINE_CONSOLE`).
pub const CHARACTER_DELETED_LIST_LINE_CONSOLE: i32 = 1017;
/// `mangos_string` 1018 (`LANG_CHARACTER_DELETED_LIST_BAR`).
pub const CHARACTER_DELETED_LIST_BAR: i32 = 1018;
/// `mangos_string` 1019 (`LANG_CHARACTER_DELETED_LIST_EMPTY`).
pub const CHARACTER_DELETED_LIST_EMPTY: i32 = 1019;
/// `mangos_string` 1020 (`LANG_CHARACTER_DELETED_RESTORE`).
pub const CHARACTER_DELETED_RESTORE: i32 = 1020;
/// `mangos_string` 1021 (`LANG_CHARACTER_DELETED_DELETE`).
pub const CHARACTER_DELETED_DELETE: i32 = 1021;
/// `mangos_string` 1022 (`LANG_CHARACTER_DELETED_ERR_RENAME`).
pub const CHARACTER_DELETED_ERR_RENAME: i32 = 1022;
/// `mangos_string` 1023 (`LANG_CHARACTER_DELETED_SKIP_ACCOUNT`).
pub const CHARACTER_DELETED_SKIP_ACCOUNT: i32 = 1023;
/// `mangos_string` 1024 (`LANG_CHARACTER_DELETED_SKIP_FULL`).
pub const CHARACTER_DELETED_SKIP_FULL: i32 = 1024;
/// `mangos_string` 1025 (`LANG_CHARACTER_DELETED_SKIP_NAME`).
pub const CHARACTER_DELETED_SKIP_NAME: i32 = 1025;
/// `mangos_string` 1026 (`LANG_CHARACTER_DELETED_LIST_LINE_CHAT`).
pub const CHARACTER_DELETED_LIST_LINE_CHAT: i32 = 1026;
/// `mangos_string` 1027 (`LANG_LOG_FILTERS_STATE_HEADER`).
pub const LOG_FILTERS_STATE_HEADER: i32 = 1027;
/// `mangos_string` 1028 (`LANG_ALL_LOG_FILTERS_SET_TO_S`).
pub const ALL_LOG_FILTERS_SET_TO_S: i32 = 1028;
/// `mangos_string` 1029 (`LANG_RA_ONLY_COMMAND`).
pub const RA_ONLY_COMMAND: i32 = 1029;
/// `mangos_string` 1100 (`LANG_ACCOUNT_SETADDON`).
pub const ACCOUNT_SETADDON: i32 = 1100;
/// `mangos_string` 1101 (`LANG_MOTD_NEW`).
pub const MOTD_NEW: i32 = 1101;
/// `mangos_string` 1102 (`LANG_SENDMESSAGE`).
pub const SENDMESSAGE: i32 = 1102;
/// `mangos_string` 1103 (`LANG_EVENT_ENTRY_LIST_CONSOLE`).
pub const EVENT_ENTRY_LIST_CONSOLE: i32 = 1103;
/// `mangos_string` 1104 (`LANG_CREATURE_ENTRY_LIST_CONSOLE`).
pub const CREATURE_ENTRY_LIST_CONSOLE: i32 = 1104;
/// `mangos_string` 1105 (`LANG_ITEM_LIST_CONSOLE`).
pub const ITEM_LIST_CONSOLE: i32 = 1105;
/// `mangos_string` 1106 (`LANG_ITEMSET_LIST_CONSOLE`).
pub const ITEMSET_LIST_CONSOLE: i32 = 1106;
/// `mangos_string` 1107 (`LANG_GO_ENTRY_LIST_CONSOLE`).
pub const GO_ENTRY_LIST_CONSOLE: i32 = 1107;
/// `mangos_string` 1108 (`LANG_QUEST_LIST_CONSOLE`).
pub const QUEST_LIST_CONSOLE: i32 = 1108;
/// `mangos_string` 1109 (`LANG_SKILL_LIST_CONSOLE`).
pub const SKILL_LIST_CONSOLE: i32 = 1109;
/// `mangos_string` 1110 (`LANG_CREATURE_LIST_CONSOLE`).
pub const CREATURE_LIST_CONSOLE: i32 = 1110;
/// `mangos_string` 1111 (`LANG_GO_LIST_CONSOLE`).
pub const GO_LIST_CONSOLE: i32 = 1111;
/// `mangos_string` 1112 (`LANG_FILE_OPEN_FAIL`).
pub const FILE_OPEN_FAIL: i32 = 1112;
/// `mangos_string` 1113 (`LANG_ACCOUNT_CHARACTER_LIST_FULL`).
pub const ACCOUNT_CHARACTER_LIST_FULL: i32 = 1113;
/// `mangos_string` 1114 (`LANG_DUMP_BROKEN`).
pub const DUMP_BROKEN: i32 = 1114;
/// `mangos_string` 1115 (`LANG_INVALID_CHARACTER_NAME`).
pub const INVALID_CHARACTER_NAME: i32 = 1115;
/// `mangos_string` 1116 (`LANG_INVALID_CHARACTER_GUID`).
pub const INVALID_CHARACTER_GUID: i32 = 1116;
/// `mangos_string` 1117 (`LANG_CHARACTER_GUID_IN_USE`).
pub const CHARACTER_GUID_IN_USE: i32 = 1117;
/// `mangos_string` 1118 (`LANG_ITEMLIST_GUILD`).
pub const ITEMLIST_GUILD: i32 = 1118;
/// `mangos_string` 1119 (`LANG_MUST_MALE_OR_FEMALE`).
pub const MUST_MALE_OR_FEMALE: i32 = 1119;
/// `mangos_string` 1120 (`LANG_YOU_CHANGE_GENDER`).
pub const YOU_CHANGE_GENDER: i32 = 1120;
/// `mangos_string` 1121 (`LANG_YOUR_GENDER_CHANGED`).
pub const YOUR_GENDER_CHANGED: i32 = 1121;
/// `mangos_string` 1122 (`LANG_SKILL_VALUES`).
pub const SKILL_VALUES: i32 = 1122;
/// `mangos_string` 1128 (`LANG_TAXINODE_ENTRY_LIST_CHAT`).
pub const TAXINODE_ENTRY_LIST_CHAT: i32 = 1128;
/// `mangos_string` 1129 (`LANG_TAXINODE_ENTRY_LIST_CONSOLE`).
pub const TAXINODE_ENTRY_LIST_CONSOLE: i32 = 1129;
/// `mangos_string` 1130 (`LANG_EVENT_STARTED`).
pub const EVENT_STARTED: i32 = 1130;
/// `mangos_string` 1131 (`LANG_EVENT_STOPPED`).
pub const EVENT_STOPPED: i32 = 1131;
/// `mangos_string` 1132 (`LANG_MOVEGENS_FOLLOW_PLAYER`).
pub const MOVEGENS_FOLLOW_PLAYER: i32 = 1132;
/// `mangos_string` 1133 (`LANG_MOVEGENS_FOLLOW_CREATURE`).
pub const MOVEGENS_FOLLOW_CREATURE: i32 = 1133;
/// `mangos_string` 1134 (`LANG_MOVEGENS_FOLLOW_NULL`).
pub const MOVEGENS_FOLLOW_NULL: i32 = 1134;
/// `mangos_string` 1135 (`LANG_LIST_TALENTS_TITLE`).
pub const LIST_TALENTS_TITLE: i32 = 1135;
/// `mangos_string` 1136 (`LANG_LIST_TALENTS_COUNT`).
pub const LIST_TALENTS_COUNT: i32 = 1136;
/// `mangos_string` 1137 (`LANG_GO_LIST_CHAT`).
pub const GO_LIST_CHAT: i32 = 1137;
/// `mangos_string` 1138 (`LANG_CHARACTERS_LIST_BAR`).
pub const CHARACTERS_LIST_BAR: i32 = 1138;
/// `mangos_string` 1139 (`LANG_CHARACTERS_LIST_HEADER`).
pub const CHARACTERS_LIST_HEADER: i32 = 1139;
/// `mangos_string` 1140 (`LANG_CHARACTERS_LIST_LINE_CONSOLE`).
pub const CHARACTERS_LIST_LINE_CONSOLE: i32 = 1140;
/// `mangos_string` 1141 (`LANG_CHARACTERS_LIST_LINE_CHAT`).
pub const CHARACTERS_LIST_LINE_CHAT: i32 = 1141;
/// `mangos_string` 1142 (`LANG_ACCOUNT_LIST_LINE_CHAT`).
pub const ACCOUNT_LIST_LINE_CHAT: i32 = 1142;
/// `mangos_string` 1143 (`LANG_NPC_GO_INFO_GAME_EVENT_S`).
pub const NPC_GO_INFO_GAME_EVENT_S: i32 = 1143;
/// `mangos_string` 1144 (`LANG_NPC_GO_INFO_GAME_EVENT_D`).
pub const NPC_GO_INFO_GAME_EVENT_D: i32 = 1144;
/// `mangos_string` 1145 (`LANG_NPC_GO_INFO_POOL`).
pub const NPC_GO_INFO_POOL: i32 = 1145;
/// `mangos_string` 1146 (`LANG_NPC_GO_INFO_TOP_POOL`).
pub const NPC_GO_INFO_TOP_POOL: i32 = 1146;
/// `mangos_string` 1147 (`LANG_NPC_GO_INFO_POOL_GAME_EVENT_S`).
pub const NPC_GO_INFO_POOL_GAME_EVENT_S: i32 = 1147;
/// `mangos_string` 1148 (`LANG_NPC_GO_INFO_POOL_GAME_EVENT_D`).
pub const NPC_GO_INFO_POOL_GAME_EVENT_D: i32 = 1148;
/// `mangos_string` 1149 (`LANG_NPC_GO_INFO_POOL_STRING`).
pub const NPC_GO_INFO_POOL_STRING: i32 = 1149;
/// `mangos_string` 1150 (`LANG_NPC_GO_INFO_EVENT_STRING`).
pub const NPC_GO_INFO_EVENT_STRING: i32 = 1150;
/// `mangos_string` 1151 (`LANG_NPC_GO_INFO_POOL_EVENT_STRING`).
pub const NPC_GO_INFO_POOL_EVENT_STRING: i32 = 1151;
/// `mangos_string` 1152 (`LANG_COMMAND_ITEM_USABLE`).
pub const COMMAND_ITEM_USABLE: i32 = 1152;
/// `mangos_string` 1153 (`LANG_GET_BITSTR`).
pub const GET_BITSTR: i32 = 1153;
/// `mangos_string` 1154 (`LANG_GET_BITSTR_FIELD`).
pub const GET_BITSTR_FIELD: i32 = 1154;
/// `mangos_string` 1155 (`LANG_GET_HEX`).
pub const GET_HEX: i32 = 1155;
/// `mangos_string` 1156 (`LANG_GET_HEX_FIELD`).
pub const GET_HEX_FIELD: i32 = 1156;
/// `mangos_string` 1157 (`LANG_CHANGE_HEX`).
pub const CHANGE_HEX: i32 = 1157;
/// `mangos_string` 1158 (`LANG_CHANGE_HEX_FIELD`).
pub const CHANGE_HEX_FIELD: i32 = 1158;
/// `mangos_string` 1159 (`LANG_CHANGE_FLOAT`).
pub const CHANGE_FLOAT: i32 = 1159;
/// `mangos_string` 1160 (`LANG_CHANGE_FLOAT_FIELD`).
pub const CHANGE_FLOAT_FIELD: i32 = 1160;
/// `mangos_string` 1165 (`LANG_SPELL_NO_HAVE_AURAS`).
pub const SPELL_NO_HAVE_AURAS: i32 = 1165;
/// `mangos_string` 1166 (`LANG_SCRIPTS_NOT_FOUND`).
pub const SCRIPTS_NOT_FOUND: i32 = 1166;
/// `mangos_string` 1167 (`LANG_SCRIPTS_WRONG_API`).
pub const SCRIPTS_WRONG_API: i32 = 1167;
/// `mangos_string` 1168 (`LANG_SCRIPTS_RELOADED_OK`).
pub const SCRIPTS_RELOADED_OK: i32 = 1168;
/// `mangos_string` 1169 (`LANG_SCRIPTS_OUTDATED`).
pub const SCRIPTS_OUTDATED: i32 = 1169;
/// `mangos_string` 1171 (`LANG_AHBOT_RELOAD_OK`).
pub const AHBOT_RELOAD_OK: i32 = 1171;
/// `mangos_string` 1172 (`LANG_AHBOT_RELOAD_FAIL`).
pub const AHBOT_RELOAD_FAIL: i32 = 1172;
/// `mangos_string` 1173 (`LANG_AHBOT_STATUS_BAR_CONSOLE`).
pub const AHBOT_STATUS_BAR_CONSOLE: i32 = 1173;
/// `mangos_string` 1174 (`LANG_AHBOT_STATUS_MIDBAR_CONSOLE`).
pub const AHBOT_STATUS_MIDBAR_CONSOLE: i32 = 1174;
/// `mangos_string` 1175 (`LANG_AHBOT_STATUS_TITLE1_CONSOLE`).
pub const AHBOT_STATUS_TITLE1_CONSOLE: i32 = 1175;
/// `mangos_string` 1176 (`LANG_AHBOT_STATUS_TITLE1_CHAT`).
pub const AHBOT_STATUS_TITLE1_CHAT: i32 = 1176;
/// `mangos_string` 1177 (`LANG_AHBOT_STATUS_FORMAT_CONSOLE`).
pub const AHBOT_STATUS_FORMAT_CONSOLE: i32 = 1177;
/// `mangos_string` 1178 (`LANG_AHBOT_STATUS_FORMAT_CHAT`).
pub const AHBOT_STATUS_FORMAT_CHAT: i32 = 1178;
/// `mangos_string` 1179 (`LANG_AHBOT_STATUS_ITEM_COUNT`).
pub const AHBOT_STATUS_ITEM_COUNT: i32 = 1179;
/// `mangos_string` 1192 (`LANG_MOVEGENS_EFFECT`).
pub const MOVEGENS_EFFECT: i32 = 1192;
/// `mangos_string` 1194 (`LANG_COMMAND_GO_STATUS`).
pub const COMMAND_GO_STATUS: i32 = 1194;
/// `mangos_string` 1195 (`LANG_COMMAND_GO_STATUS_DOOR`).
pub const COMMAND_GO_STATUS_DOOR: i32 = 1195;
/// `mangos_string` 1196 (`LANG_COMMAND_TAXI_DEBUG`).
pub const COMMAND_TAXI_DEBUG: i32 = 1196;
/// `mangos_string` 1197 (`LANG_TAXI_DEBUG_NODE`).
pub const TAXI_DEBUG_NODE: i32 = 1197;
/// `mangos_string` 1198 (`LANG_TAXI_DEBUG_NODE_FINAL`).
pub const TAXI_DEBUG_NODE_FINAL: i32 = 1198;
/// `mangos_string` 1199 (`LANG_TAXI_DEBUG_PATH`).
pub const TAXI_DEBUG_PATH: i32 = 1199;
/// `mangos_string` 1200 (`LANG_CINEMATIC_NOT_EXIST`).
pub const CINEMATIC_NOT_EXIST: i32 = 1200;
/// `mangos_string` 1202 (`LANG_SPELLCOEFS`).
pub const SPELLCOEFS: i32 = 1202;
/// `mangos_string` 1203 (`LANG_DIRECT_HEAL`).
pub const DIRECT_HEAL: i32 = 1203;
/// `mangos_string` 1204 (`LANG_DIRECT_DAMAGE`).
pub const DIRECT_DAMAGE: i32 = 1204;
/// `mangos_string` 1205 (`LANG_DOT_HEAL`).
pub const DOT_HEAL: i32 = 1205;
/// `mangos_string` 1206 (`LANG_DOT_DAMAGE`).
pub const DOT_DAMAGE: i32 = 1206;
/// `mangos_string` 1400 (`LANG_ALI_PRIVATE`).
pub const ALI_PRIVATE: i32 = 1400;
/// `mangos_string` 1401 (`LANG_ALI_CORPORAL`).
pub const ALI_CORPORAL: i32 = 1401;
/// `mangos_string` 1402 (`LANG_ALI_SERGEANT`).
pub const ALI_SERGEANT: i32 = 1402;
/// `mangos_string` 1403 (`LANG_ALI_MASTER_SERGEANT`).
pub const ALI_MASTER_SERGEANT: i32 = 1403;
/// `mangos_string` 1404 (`LANG_ALI_SERGEANT_MAJOR`).
pub const ALI_SERGEANT_MAJOR: i32 = 1404;
/// `mangos_string` 1405 (`LANG_ALI_KNIGHT`).
pub const ALI_KNIGHT: i32 = 1405;
/// `mangos_string` 1406 (`LANG_ALI_KNIGHT_LIEUTENANT`).
pub const ALI_KNIGHT_LIEUTENANT: i32 = 1406;
/// `mangos_string` 1407 (`LANG_ALI_KNIGHT_CAPTAIN`).
pub const ALI_KNIGHT_CAPTAIN: i32 = 1407;
/// `mangos_string` 1408 (`LANG_ALI_KNIGHT_CHAMPION`).
pub const ALI_KNIGHT_CHAMPION: i32 = 1408;
/// `mangos_string` 1409 (`LANG_ALI_LIEUTENANT_COMMANDER`).
pub const ALI_LIEUTENANT_COMMANDER: i32 = 1409;
/// `mangos_string` 1410 (`LANG_ALI_COMMANDER`).
pub const ALI_COMMANDER: i32 = 1410;
/// `mangos_string` 1411 (`LANG_ALI_MARSHAL`).
pub const ALI_MARSHAL: i32 = 1411;
/// `mangos_string` 1412 (`LANG_ALI_FIELD_MARSHAL`).
pub const ALI_FIELD_MARSHAL: i32 = 1412;
/// `mangos_string` 1413 (`LANG_ALI_GRAND_MARSHAL`).
pub const ALI_GRAND_MARSHAL: i32 = 1413;
/// `mangos_string` 1414 (`LANG_HRD_SCOUT`).
pub const HRD_SCOUT: i32 = 1414;
/// `mangos_string` 1415 (`LANG_HRD_GRUNT`).
pub const HRD_GRUNT: i32 = 1415;
/// `mangos_string` 1416 (`LANG_HRD_SERGEANT`).
pub const HRD_SERGEANT: i32 = 1416;
/// `mangos_string` 1417 (`LANG_HRD_SENIOR_SERGEANT`).
pub const HRD_SENIOR_SERGEANT: i32 = 1417;
/// `mangos_string` 1418 (`LANG_HRD_FIRST_SERGEANT`).
pub const HRD_FIRST_SERGEANT: i32 = 1418;
/// `mangos_string` 1419 (`LANG_HRD_STONE_GUARD`).
pub const HRD_STONE_GUARD: i32 = 1419;
/// `mangos_string` 1420 (`LANG_HRD_BLOOD_GUARD`).
pub const HRD_BLOOD_GUARD: i32 = 1420;
/// `mangos_string` 1421 (`LANG_HRD_LEGIONNARE`).
pub const HRD_LEGIONNARE: i32 = 1421;
/// `mangos_string` 1422 (`LANG_HRD_CENTURION`).
pub const HRD_CENTURION: i32 = 1422;
/// `mangos_string` 1423 (`LANG_HRD_CHAMPION`).
pub const HRD_CHAMPION: i32 = 1423;
/// `mangos_string` 1424 (`LANG_HRD_LIEUTENANT_GENERAL`).
pub const HRD_LIEUTENANT_GENERAL: i32 = 1424;
/// `mangos_string` 1425 (`LANG_HRD_GENERAL`).
pub const HRD_GENERAL: i32 = 1425;
/// `mangos_string` 1426 (`LANG_HRD_WARLORD`).
pub const HRD_WARLORD: i32 = 1426;
/// `mangos_string` 1427 (`LANG_HRD_HIGH_WARLORD`).
pub const HRD_HIGH_WARLORD: i32 = 1427;
/// `mangos_string` 1428 (`LANG_GAME_MASTER`).
pub const GAME_MASTER: i32 = 1428;
/// `mangos_string` 1429 (`LANG_NO_RANK`).
pub const NO_RANK: i32 = 1429;
/// `mangos_string` 1430 (`LANG_RANK_DISHONORED`).
pub const RANK_DISHONORED: i32 = 1430;
/// `mangos_string` 1431 (`LANG_RANK_EXILED`).
pub const RANK_EXILED: i32 = 1431;
/// `mangos_string` 1432 (`LANG_RANK_OUTLAW`).
pub const RANK_OUTLAW: i32 = 1432;
/// `mangos_string` 1433 (`LANG_RANK_PARIAH`).
pub const RANK_PARIAH: i32 = 1433;
/// `mangos_string` 1434 (`LANG_RANK`).
pub const RANK: i32 = 1434;
/// `mangos_string` 1435 (`LANG_HONOR_TODAY`).
pub const HONOR_TODAY: i32 = 1435;
/// `mangos_string` 1436 (`LANG_HONOR_YESTERDAY`).
pub const HONOR_YESTERDAY: i32 = 1436;
/// `mangos_string` 1437 (`LANG_HONOR_THIS_WEEK`).
pub const HONOR_THIS_WEEK: i32 = 1437;
/// `mangos_string` 1438 (`LANG_HONOR_LAST_WEEK`).
pub const HONOR_LAST_WEEK: i32 = 1438;
/// `mangos_string` 1439 (`LANG_HONOR_LIFE`).
pub const HONOR_LIFE: i32 = 1439;
/// `mangos_string` 1500 (`LANG_POOL_CHANCE_POOL_LIST_CONSOLE`).
pub const POOL_CHANCE_POOL_LIST_CONSOLE: i32 = 1500;
/// `mangos_string` 1501 (`LANG_POOL_POOL_LIST_CHAT`).
pub const POOL_POOL_LIST_CHAT: i32 = 1501;
/// `mangos_string` 1502 (`LANG_POOL_POOL_LIST_CONSOLE`).
pub const POOL_POOL_LIST_CONSOLE: i32 = 1502;
/// `mangos_string` 1503 (`LANG_NO_FREE_STATIC_GUID_FOR_SPAWN`).
pub const NO_FREE_STATIC_GUID_FOR_SPAWN: i32 = 1503;
/// `mangos_string` 1504 (`LANG_NPC_AI_HEADER`).
pub const NPC_AI_HEADER: i32 = 1504;
/// `mangos_string` 1505 (`LANG_NPC_AI_NAMES`).
pub const NPC_AI_NAMES: i32 = 1505;
/// `mangos_string` 1506 (`LANG_NPC_EVENTAI_PHASE`).
pub const NPC_EVENTAI_PHASE: i32 = 1506;
/// `mangos_string` 1507 (`LANG_NPC_EVENTAI_MOVE`).
pub const NPC_EVENTAI_MOVE: i32 = 1507;
/// `mangos_string` 1508 (`LANG_NPC_EVENTAI_COMBAT`).
pub const NPC_EVENTAI_COMBAT: i32 = 1508;
/// `mangos_string` 1509 (`LANG_POOL_ENTRY_LOWER_MAX_POOL`).
pub const POOL_ENTRY_LOWER_MAX_POOL: i32 = 1509;
/// `mangos_string` 1510 (`LANG_COMMAND_TICKET_NOT_FOUND`).
pub const COMMAND_TICKET_NOT_FOUND: i32 = 1510;
/// `mangos_string` 1511 (`LANG_COMMAND_TICKET_PLAYER_OFFLINE`).
pub const COMMAND_TICKET_PLAYER_OFFLINE: i32 = 1511;
/// `mangos_string` 1512 (`LANG_COMMAND_TICKET_ACCESS_DENIED`).
pub const COMMAND_TICKET_ACCESS_DENIED: i32 = 1512;
/// `mangos_string` 1513 (`LANG_COMMAND_TICKET_NOT_ASSIGNED`).
pub const COMMAND_TICKET_NOT_ASSIGNED: i32 = 1513;
/// `mangos_string` 1514 (`LANG_COMMAND_TICKET_UNSEEN`).
pub const COMMAND_TICKET_UNSEEN: i32 = 1514;
/// `mangos_string` 1520 (`LANG_COMMAND_TICKETS_BAD_CATEGORY`).
pub const COMMAND_TICKETS_BAD_CATEGORY: i32 = 1520;
/// `mangos_string` 1521 (`LANG_COMMAND_TICKETS_NO_NEW_TICKETS`).
pub const COMMAND_TICKETS_NO_NEW_TICKETS: i32 = 1521;
/// `mangos_string` 1522 (`LANG_COMMAND_TICKETS_NO_TICKETS`).
pub const COMMAND_TICKETS_NO_TICKETS: i32 = 1522;
/// `mangos_string` 1523 (`LANG_COMMAND_TICKETS_LISTING`).
pub const COMMAND_TICKETS_LISTING: i32 = 1523;
/// `mangos_string` 1524 (`LANG_COMMAND_TICKETS_LISTING_FOOTER`).
pub const COMMAND_TICKETS_LISTING_FOOTER: i32 = 1524;
/// `mangos_string` 1530 (`LANG_TICKETS_PRINT_SPACER`).
pub const TICKETS_PRINT_SPACER: i32 = 1530;
/// `mangos_string` 1531 (`LANG_TICKET_ASSIGNEE_ALERT_ONLINE`).
pub const TICKET_ASSIGNEE_ALERT_ONLINE: i32 = 1531;
/// `mangos_string` 1532 (`LANG_TICKET_ASSIGNEE_ALERT_OFFLINE`).
pub const TICKET_ASSIGNEE_ALERT_OFFLINE: i32 = 1532;
/// `mangos_string` 1533 (`LANG_TICKET_ASSIGNEE_ALERT_UPDATED`).
pub const TICKET_ASSIGNEE_ALERT_UPDATED: i32 = 1533;
/// `mangos_string` 1534 (`LANG_TICKET_ASSIGNEE_ALERT_ABANDONED`).
pub const TICKET_ASSIGNEE_ALERT_ABANDONED: i32 = 1534;
/// `mangos_string` 1535 (`LANG_TICKET_ASSIGNEE_ALERT_ESCALATED`).
pub const TICKET_ASSIGNEE_ALERT_ESCALATED: i32 = 1535;
/// `mangos_string` 1536 (`LANG_TICKET_MOTD_SYSTEM_STATUS`).
pub const TICKET_MOTD_SYSTEM_STATUS: i32 = 1536;
/// `mangos_string` 1537 (`LANG_TICKET_MOTD_SYSTEM_STATS_CLOSED`).
pub const TICKET_MOTD_SYSTEM_STATS_CLOSED: i32 = 1537;
/// `mangos_string` 1538 (`LANG_TICKET_MOTD_SYSTEM_STATS_OPEN`).
pub const TICKET_MOTD_SYSTEM_STATS_OPEN: i32 = 1538;
/// `mangos_string` 1539 (`LANG_TICKET_MOTD_SYSTEM_ASSIGNED`).
pub const TICKET_MOTD_SYSTEM_ASSIGNED: i32 = 1539;
/// `mangos_string` 1540 (`LANG_TICKET_BROADCAST_NEW`).
pub const TICKET_BROADCAST_NEW: i32 = 1540;
/// `mangos_string` 1541 (`LANG_TICKET_BROADCAST_ABANDONED`).
pub const TICKET_BROADCAST_ABANDONED: i32 = 1541;
/// `mangos_string` 1542 (`LANG_TICKET_BROADCAST_CATEGORY`).
pub const TICKET_BROADCAST_CATEGORY: i32 = 1542;
/// `mangos_string` 1543 (`LANG_TICKET_BROADCAST_COMMENTARY`).
pub const TICKET_BROADCAST_COMMENTARY: i32 = 1543;
/// `mangos_string` 1544 (`LANG_TICKET_BROADCAST_ASSIGNMENT`).
pub const TICKET_BROADCAST_ASSIGNMENT: i32 = 1544;
/// `mangos_string` 1545 (`LANG_TICKET_BROADCAST_ESCALATION`).
pub const TICKET_BROADCAST_ESCALATION: i32 = 1545;
/// `mangos_string` 1546 (`LANG_TICKET_BROADCAST_DEESCALATION`).
pub const TICKET_BROADCAST_DEESCALATION: i32 = 1546;
/// `mangos_string` 1547 (`LANG_TICKET_BROADCAST_CLOSED`).
pub const TICKET_BROADCAST_CLOSED: i32 = 1547;
/// `mangos_string` 1548 (`LANG_TICKET_BROADCAST_SURVEY`).
pub const TICKET_BROADCAST_SURVEY: i32 = 1548;
/// `mangos_string` 1550 (`LANG_TICKET_STATUS_BRIEF_OPEN`).
pub const TICKET_STATUS_BRIEF_OPEN: i32 = 1550;
/// `mangos_string` 1551 (`LANG_TICKET_STATUS_BRIEF_UNSEEN`).
pub const TICKET_STATUS_BRIEF_UNSEEN: i32 = 1551;
/// `mangos_string` 1552 (`LANG_TICKET_STATUS_BRIEF_ASSIGNED`).
pub const TICKET_STATUS_BRIEF_ASSIGNED: i32 = 1552;
/// `mangos_string` 1553 (`LANG_TICKET_STATUS_BRIEF_ESCALATED`).
pub const TICKET_STATUS_BRIEF_ESCALATED: i32 = 1553;
/// `mangos_string` 1554 (`LANG_TICKET_STATUS_BRIEF_CLOSED`).
pub const TICKET_STATUS_BRIEF_CLOSED: i32 = 1554;
/// `mangos_string` 1555 (`LANG_TICKET_STATUS_BRIEF_ABANDONED`).
pub const TICKET_STATUS_BRIEF_ABANDONED: i32 = 1555;
/// `mangos_string` 1556 (`LANG_TICKET_CLOSED_LETTER_TITLE`).
pub const TICKET_CLOSED_LETTER_TITLE: i32 = 1556;
/// `mangos_string` 1557 (`LANG_TICKET_CLOSED_LETTER_RESOLVED`).
pub const TICKET_CLOSED_LETTER_RESOLVED: i32 = 1557;
/// `mangos_string` 1558 (`LANG_TICKET_CLOSED_LETTER_DISCARDED`).
pub const TICKET_CLOSED_LETTER_DISCARDED: i32 = 1558;
/// `mangos_string` 1559 (`LANG_TICKET_CLOSED_LETTER_FOOTNOTE`).
pub const TICKET_CLOSED_LETTER_FOOTNOTE: i32 = 1559;
/// `mangos_string` 1560 (`LANG_TICKET_DETAILS_LINE_SUMMARY`).
pub const TICKET_DETAILS_LINE_SUMMARY: i32 = 1560;
/// `mangos_string` 1561 (`LANG_TICKET_DETAILS_LINE_AUTHOR`).
pub const TICKET_DETAILS_LINE_AUTHOR: i32 = 1561;
/// `mangos_string` 1562 (`LANG_TICKET_DETAILS_LINE_LOCATION`).
pub const TICKET_DETAILS_LINE_LOCATION: i32 = 1562;
/// `mangos_string` 1563 (`LANG_TICKET_DETAILS_LINE_SUBMITTED`).
pub const TICKET_DETAILS_LINE_SUBMITTED: i32 = 1563;
/// `mangos_string` 1564 (`LANG_TICKET_DETAILS_LINE_UPDATED`).
pub const TICKET_DETAILS_LINE_UPDATED: i32 = 1564;
/// `mangos_string` 1565 (`LANG_TICKET_DETAILS_LINE_SEEN`).
pub const TICKET_DETAILS_LINE_SEEN: i32 = 1565;
/// `mangos_string` 1566 (`LANG_TICKET_DETAILS_LINE_ANSWERED`).
pub const TICKET_DETAILS_LINE_ANSWERED: i32 = 1566;
/// `mangos_string` 1567 (`LANG_TICKET_DETAILS_LINE_CLOSED`).
pub const TICKET_DETAILS_LINE_CLOSED: i32 = 1567;
/// `mangos_string` 1568 (`LANG_TICKET_DETAILS_LINE_ASSIGNED`).
pub const TICKET_DETAILS_LINE_ASSIGNED: i32 = 1568;
/// `mangos_string` 1569 (`LANG_TICKET_DETAILS_LINE_TEXT`).
pub const TICKET_DETAILS_LINE_TEXT: i32 = 1569;
/// `mangos_string` 1570 (`LANG_TICKET_DETAILS_LINE_CONCLUSION`).
pub const TICKET_DETAILS_LINE_CONCLUSION: i32 = 1570;
/// `mangos_string` 1571 (`LANG_TICKET_DETAILS_LINE_GM_NOTES`).
pub const TICKET_DETAILS_LINE_GM_NOTES: i32 = 1571;
/// `mangos_string` 1572 (`LANG_TICKET_DETAILS_LINE_QUOTE`).
pub const TICKET_DETAILS_LINE_QUOTE: i32 = 1572;
/// `mangos_string` 1573 (`LANG_TICKET_DETAILS_LINE_QUOTE_GM`).
pub const TICKET_DETAILS_LINE_QUOTE_GM: i32 = 1573;
/// `mangos_string` 1574 (`LANG_TICKET_DETAILS_LINE_ACTIONS`).
pub const TICKET_DETAILS_LINE_ACTIONS: i32 = 1574;
/// `mangos_string` 1575 (`LANG_TICKET_DETAILS_ACTION_WHISPER`).
pub const TICKET_DETAILS_ACTION_WHISPER: i32 = 1575;
/// `mangos_string` 1576 (`LANG_TICKET_DETAILS_ACTION_RESOLVE`).
pub const TICKET_DETAILS_ACTION_RESOLVE: i32 = 1576;
/// `mangos_string` 1577 (`LANG_TICKET_DETAILS_ACTION_DISCARD`).
pub const TICKET_DETAILS_ACTION_DISCARD: i32 = 1577;
/// `mangos_string` 1578 (`LANG_TICKET_DETAILS_ACTION_SORT`).
pub const TICKET_DETAILS_ACTION_SORT: i32 = 1578;
/// `mangos_string` 1579 (`LANG_TICKET_DETAILS_ACTION_NOTE`).
pub const TICKET_DETAILS_ACTION_NOTE: i32 = 1579;
/// `mangos_string` 1581 (`LANG_TICKETS_NOTIFICATIONS`).
pub const TICKETS_NOTIFICATIONS: i32 = 1581;
/// `mangos_string` 1600 (`LANG_OPVP_EP_CAPTURE_NPT_H`).
pub const OPVP_EP_CAPTURE_NPT_H: i32 = 1600;
/// `mangos_string` 1601 (`LANG_OPVP_EP_CAPTURE_NPT_A`).
pub const OPVP_EP_CAPTURE_NPT_A: i32 = 1601;
/// `mangos_string` 1602 (`LANG_OPVP_EP_CAPTURE_CGT_H`).
pub const OPVP_EP_CAPTURE_CGT_H: i32 = 1602;
/// `mangos_string` 1603 (`LANG_OPVP_EP_CAPTURE_CGT_A`).
pub const OPVP_EP_CAPTURE_CGT_A: i32 = 1603;
/// `mangos_string` 1604 (`LANG_OPVP_EP_CAPTURE_EWT_H`).
pub const OPVP_EP_CAPTURE_EWT_H: i32 = 1604;
/// `mangos_string` 1605 (`LANG_OPVP_EP_CAPTURE_EWT_A`).
pub const OPVP_EP_CAPTURE_EWT_A: i32 = 1605;
/// `mangos_string` 1606 (`LANG_OPVP_EP_CAPTURE_PWT_H`).
pub const OPVP_EP_CAPTURE_PWT_H: i32 = 1606;
/// `mangos_string` 1607 (`LANG_OPVP_EP_CAPTURE_PWT_A`).
pub const OPVP_EP_CAPTURE_PWT_A: i32 = 1607;
/// `mangos_string` 1635 (`LANG_OPVP_SI_CAPTURE_H`).
pub const OPVP_SI_CAPTURE_H: i32 = 1635;
/// `mangos_string` 1636 (`LANG_OPVP_SI_CAPTURE_A`).
pub const OPVP_SI_CAPTURE_A: i32 = 1636;
/// `mangos_string` 1702 (`LANG_NPC_THREAT_PLAYER`).
pub const NPC_THREAT_PLAYER: i32 = 1702;
/// `mangos_string` 1703 (`LANG_NPC_THREAT_SELECTED_CREATURE`).
pub const NPC_THREAT_SELECTED_CREATURE: i32 = 1703;
