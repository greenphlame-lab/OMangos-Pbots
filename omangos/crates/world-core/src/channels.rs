//! Chat channels: the in-memory registry of General/Trade/custom channels, their member
//! state (owner/moderator/muted/banned), and the routing of the `SMSG_CHANNEL_NOTIFY` replies
//! they produce.
//!
//! The notice bodies themselves are built by [`wire::server::channel`], which owns the layout and
//! the golden tests; this module decides which notice each request earns and who receives it. (The
//! typed crate's own notify carries only the type and name, dropping every per-notice payload —
//! guids, names, flag bytes — which is why it is not used here.)
//!
//! Channels are deliberately not persisted: the reference keeps no channel tables either —
//! the client's chat config remembers joined channels and re-sends `CMSG_JOIN_CHANNEL` for
//! each at login. Faction separation comes from keying the registry per team.
//!
//! upstream: classic/src/game/Chat/Channel.{h,cpp}, ChannelMgr.{h,cpp}

use std::collections::HashMap;

use shared::ObjectGuid;

pub use wire::server::channel::notify;
use wire::server::channel::{mode_change, plain, with_guid, with_name, with_two_guids, you_joined};

/// Member flag bits. upstream: Channel.h `ChannelMemberFlags`.
pub mod member {
    /// Channel owner.
    pub const OWNER: u8 = 0x01;
    /// Moderator.
    pub const MODERATOR: u8 = 0x02;
    /// Muted.
    pub const MUTED: u8 = 0x08;
}

/// `ChatChannels.dbc` ids of the two defense channels. upstream: classic/src/game/Chat/Channel.h
/// `CHANNEL_ID_LOCAL_DEFENSE` / `CHANNEL_ID_WORLD_DEFENSE`.
pub const CHANNEL_ID_LOCAL_DEFENSE: u32 = 22;
/// upstream: `CHANNEL_ID_WORLD_DEFENSE`.
pub const CHANNEL_ID_WORLD_DEFENSE: u32 = 23;
/// The lowest visual honor rank that may speak in each defense channel. upstream:
/// classic/src/game/Chat/Channel.h `SPEAK_IN_LOCALDEFENSE_RANK` / `SPEAK_IN_WORLDDEFENSE_RANK`.
pub const SPEAK_IN_LOCALDEFENSE_RANK: i8 = 0;
/// upstream: `SPEAK_IN_WORLDDEFENSE_RANK`.
pub const SPEAK_IN_WORLDDEFENSE_RANK: i8 = 11;

/// Whether a speaker of `visual_rank` is muted in the built-in channel `channel_id` (`None` for a
/// custom channel): `LocalDefense` refuses a dishonored (negative) rank, `WorldDefense` anything
/// below rank 11. upstream: classic/src/game/Chat/Channel.cpp `Channel::Say` (:608-611).
#[must_use]
pub fn defense_rank_muted(channel_id: Option<u32>, visual_rank: i8) -> bool {
    match channel_id {
        Some(CHANNEL_ID_LOCAL_DEFENSE) => visual_rank < SPEAK_IN_LOCALDEFENSE_RANK,
        Some(CHANNEL_ID_WORLD_DEFENSE) => visual_rank < SPEAK_IN_WORLDDEFENSE_RANK,
        _ => false,
    }
}

/// One notice, already built, addressed to one recipient.
#[derive(Debug)]
pub struct Send {
    /// Who receives it.
    pub to: ObjectGuid,
    /// The `(opcode, body)` pair from [`wire::server::channel`]. Always `SMSG_CHANNEL_NOTIFY` —
    /// the whole family shares one opcode and the notice byte is the discriminator — but it is
    /// carried rather than re-derived so the body can never be paired with the wrong opcode.
    pub packet: (wire::ServerOpcode, Vec<u8>),
}

/// The security-tier bypasses one caller carries into a channel operation, resolved once per
/// request from their account tier and the two `GM.Channel*Level` knobs.
///
/// **Both knobs disable their bypass at `0`**, which is not the same as "tier 0 and up qualifies":
/// upstream writes `if (const uint32 level = getConfig(...)) if (security >= level)` and
/// `const bool gm = (level && security >= level)`, so a zero level short-circuits the whole test.
/// `GM.ChannelSilentJoinLevel` ships as 0, so silent joining is off until an operator turns it on;
/// reading the zero as "everybody" would silence every join announcement on a default realm.
///
/// upstream: classic/src/game/Chat/Channel.cpp — the `CONFIG_UINT32_GM_LEVEL_CHANNEL_MODERATION`
/// and `CONFIG_UINT32_GM_LEVEL_CHANNEL_SILENT_JOIN` reads repeated across `Channel`'s handlers
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bypass {
    /// `GM.ChannelModerationLevel`: skip the join password, and count as a moderator for every
    /// moderator-gated operation (kick/ban, unban, password, owner, member flags, the announcement
    /// and moderation toggles, and speaking through a moderated channel).
    pub moderation: bool,
    /// `GM.ChannelSilentJoinLevel`: this caller's joins and leaves are not announced.
    pub silent: bool,
}

impl Bypass {
    /// Resolves both bypasses for a caller of account tier `security`. A level of `0` disables its
    /// bypass outright — see the type docs.
    #[must_use]
    pub const fn resolve(security: u32, moderation_level: u32, silent_join_level: u32) -> Self {
        Self {
            moderation: moderation_level != 0 && security >= moderation_level,
            silent: silent_join_level != 0 && security >= silent_join_level,
        }
    }
}

/// One live channel.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per upstream `Channel` member — m_static/m_announcements/m_moderation and the constant flag are four independent switches there, not a state machine"
)]
struct Channel {
    /// Display name (original casing).
    name: String,
    /// Join password (empty = none).
    password: String,
    /// `CHANNEL_FLAG_*` byte for the you-joined notice.
    flags: u8,
    /// Whether the channel is a client-built-in (General/Trade/…): no owners, no announcements.
    constant: bool,
    /// A custom channel converted to STATIC by `.channel static <name> on`: it behaves like a
    /// built-in for ownership purposes — nobody owns it, joining and leaving never reassign an
    /// owner — and it outlives its last member. upstream: `Channel::m_static`.
    is_static: bool,
    /// Join/leave announcements.
    announcements: bool,
    /// Only moderators may speak.
    moderation: bool,
    /// Current owner (custom channels only).
    owner: ObjectGuid,
    /// Members and their flag bytes.
    members: HashMap<ObjectGuid, u8>,
    /// Banned players.
    banned: std::collections::HashSet<ObjectGuid>,
}

impl Channel {
    /// A channel nobody owns: a client built-in, or a custom channel converted to static.
    /// upstream: `Channel::IsPublic` (`IsConstant() || IsStatic()`).
    const fn is_public(&self) -> bool {
        self.constant || self.is_static
    }

    fn is_on(&self, who: ObjectGuid) -> bool {
        self.members.contains_key(&who)
    }

    fn is_moderator(&self, who: ObjectGuid) -> bool {
        self.members
            .get(&who)
            .is_some_and(|&flags| flags & (member::MODERATOR | member::OWNER) != 0)
    }

    fn everyone(&self, packet: &(wire::ServerOpcode, Vec<u8>)) -> Vec<Send> {
        self.members
            .keys()
            .map(|&to| Send {
                to,
                packet: packet.clone(),
            })
            .collect()
    }

    /// Transfers ownership, announcing the change. upstream: `Channel::SetOwner`.
    fn set_owner_internal(&mut self, new_owner: ObjectGuid, out: &mut Vec<Send>) {
        if self.owner == new_owner {
            return;
        }
        if let Some(flags) = self.members.get_mut(&self.owner) {
            let old = *flags;
            *flags &= !member::OWNER;
            out.extend(self.everyone(&mode_change(
                &self.name,
                self.owner.raw(),
                old,
                old & !member::OWNER,
            )));
        }
        self.owner = new_owner;
        if !new_owner.is_empty()
            && let Some(flags) = self.members.get_mut(&new_owner)
        {
            let old = *flags;
            *flags |= member::OWNER | member::MODERATOR;
            let new = *flags;
            out.extend(self.everyone(&mode_change(&self.name, new_owner.raw(), old, new)));
            out.extend(self.everyone(&with_guid(
                notify::OWNER_CHANGED,
                &self.name,
                new_owner.raw(),
            )));
        }
    }

    /// The next owner when the current one leaves: moderators first, else anyone.
    /// upstream: `Channel::SelectNewOwner`.
    fn select_new_owner(&self) -> ObjectGuid {
        self.members
            .iter()
            .find(|&(_, &flags)| flags & member::MODERATOR != 0)
            .or_else(|| self.members.iter().next())
            .map_or_else(ObjectGuid::default, |(&guid, _)| guid)
    }
}

/// What the world task needs to fan a channel line out as `SMSG_MESSAGECHAT`.
#[derive(Debug)]
pub struct ChannelLine {
    /// Channel display name (the wire echoes it).
    pub channel: String,
    /// Everyone who hears it (the speaker included).
    pub recipients: Vec<ObjectGuid>,
    /// The guid each recipient tests its ignore list against before the line is delivered —
    /// `None` when the speaker is a moderator, whose lines nobody can filter out.
    /// upstream: `Channel::Say` handing `(moderator ? ObjectGuid() : guid)` to
    /// `Channel::SendMessage`, whose `if (!sender || !plr->GetSocial()->HasIgnore(sender))`
    /// treats the empty guid as "deliver to everyone".
    pub ignore_source: Option<ObjectGuid>,
}

/// The invitee a caller resolved by name for [`Channels::invite`].
/// upstream: the `Player* target` `Channel::Invite` looks up.
#[derive(Debug, Clone, Copy)]
pub struct InviteTarget {
    /// The resolved player.
    pub guid: ObjectGuid,
    /// Their faction side (`true` = alliance), for the cross-faction refusal.
    pub alliance: bool,
    /// Whether the target's social list ignores the inviter — the invite notice is then never
    /// sent, though the inviter still gets its confirmation.
    /// upstream: `target->GetSocial()->HasIgnore(guid)`.
    pub ignores_inviter: bool,
}

/// A member row for `SMSG_CHANNEL_LIST`.
#[derive(Debug)]
pub struct MemberRow {
    /// The member.
    pub guid: ObjectGuid,
    /// Their `member::*` flag byte.
    pub flags: u8,
}

/// `CHANNEL_FLAG_CUSTOM` — the bit every player-made channel carries and no built-in does.
/// upstream: Channel.h `ChannelFlags`.
const CHANNEL_FLAG_CUSTOM: u8 = 0x01;

/// One row of `.channel list`: a custom channel, its headcount, and the two badges the listing
/// appends. upstream: the `output <<` block in `ChatHandler::HandleChannelListCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomChannelRow {
    /// Display name (original casing).
    pub name: String,
    /// `Channel::GetNumPlayers()`.
    pub members: u32,
    /// Whether the channel is static (`(Static)` badge).
    pub is_static: bool,
    /// Whether a join password is set (`(Password)` badge).
    pub has_password: bool,
}

/// Why `.channel static` refused. upstream: the three `PSendSysMessage` arms of
/// `ChatHandler::HandleChannelStaticCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaticError {
    /// No channel of that name on the caller's side — upstream's `ChannelMgr::GetChannel` refusal,
    /// which answers with a `SMSG_CHANNEL_NOTIFY` packet rather than a chat line.
    NoChannel,
    /// `LANG_COMMAND_CHANNEL_STATIC_PASSWORD` — the channel has a password and must lose it first.
    Password,
    /// `LANG_COMMAND_CHANNEL_STATIC_GLOBAL` — a built-in, or otherwise not a custom channel.
    NotEligible,
}

/// All live channels, keyed by faction side and lowercase name.
///
/// With `shared` set (`AllowTwoSide.Interaction.Channel`), every player keys to one side so the two
/// factions share each named channel; otherwise each faction has its own. upstream:
/// `ChannelMgr` per-team vs the shared instance.
#[derive(Default)]
pub struct Channels {
    /// Keyed by `(side, lowercase name)`; `side` is `true` for alliance, or always `true` when shared.
    channels: HashMap<(bool, String), Channel>,
    /// Whether both factions share each named channel (`AllowTwoSide.Interaction.Channel`).
    shared: bool,
}

/// How wide a channel's audience is, for the `Channel.RestrictedLanguageMode` bands.
///
/// upstream: the `IsConstant()` / `IsPublic() && m_realmzone` / always arms of `Channel::Say`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelReach {
    /// A client built-in channel (`IsConstant`) — General, Trade, `LocalDefense`…
    Constant,
    /// A custom channel converted to static, so nobody owns it (`IsPublic` but not constant).
    Public,
    /// An ordinary player-made channel.
    Custom,
}

impl Channels {
    /// Builds the registry, sharing channels across factions when `shared` is set
    /// (`AllowTwoSide.Interaction.Channel`).
    #[must_use]
    pub fn with_two_side(shared: bool) -> Self {
        Self {
            shared,
            ..Self::default()
        }
    }

    /// The map key for a channel: when channels are shared, every faction collapses to one side so the
    /// two factions land in the same channel.
    fn key(&self, alliance: bool, name: &str) -> (bool, String) {
        (self.shared || alliance, name.to_lowercase())
    }

    /// The faction side a player is filed under (collapsed to `true` when channels are shared).
    fn side_of(&self, alliance: bool) -> bool {
        self.shared || alliance
    }

    /// Joins (creating on first join). `flags`/`constant` come from the ChatChannels.dbc
    /// lookup the caller performed; `guild_id` is the joiner's guild (`0` = guildless).
    /// `bypass` carries the joiner's two GM tiers: `moderation` waives the password, `silent`
    /// suppresses the join announcement.
    /// upstream: `ChannelMgr::GetJoinChannel` + `Channel::Join`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the upstream handler's full argument set; a struct would rename the same values"
    )]
    pub fn join(
        &mut self,
        alliance: bool,
        name: &str,
        password: &str,
        who: ObjectGuid,
        dbc_flags: Option<u8>,
        guild_id: u32,
        bypass: Bypass,
    ) -> Vec<Send> {
        /// `GuildRecruitment`'s flag byte (`GENERAL|NOT_LFG|CITY`) — the one value the
        /// guilded-join gate below compares against.
        const GUILD_RECRUITMENT_FLAGS: u8 = 0x38;
        let channel = self
            .channels
            .entry(self.key(alliance, name))
            .or_insert_with(|| {
                // upstream: the Channel constructor — built-ins are flagged from the dbc and
                // never announce; customs announce by default.
                let (flags, constant) = match dbc_flags {
                    Some(flags) => (flags, true),
                    None => (0x01, false), // CHANNEL_FLAG_CUSTOM
                };
                Channel {
                    name: name.to_owned(),
                    password: String::new(),
                    flags,
                    constant,
                    is_static: false,
                    announcements: !constant,
                    moderation: false,
                    owner: ObjectGuid::default(),
                    members: HashMap::new(),
                    banned: std::collections::HashSet::new(),
                }
            });
        let mut out = Vec::new();
        if channel.is_on(who) {
            if !channel.constant {
                out.push(Send {
                    to: who,
                    packet: with_guid(notify::PLAYER_ALREADY_MEMBER, &channel.name, who.raw()),
                });
            }
            return out;
        }
        if channel.banned.contains(&who) {
            out.push(Send {
                to: who,
                packet: plain(notify::BANNED, &channel.name),
            });
            return out;
        }
        // upstream: `bool checkPassword = (m_password.length() > 0); if (level) if (security >=
        // level) checkPassword = false;` — the GM does not have to know the password, and is not
        // told the channel has one.
        if !bypass.moderation && !channel.password.is_empty() && channel.password != password {
            out.push(Send {
                to: who,
                packet: plain(notify::WRONG_PASSWORD, &channel.name),
            });
            return out;
        }
        // A player who already has a guild is silently kept out of GuildRecruitment. No notice at
        // all, so the client simply never sees the channel open. upstream: `Channel::Join`'s
        // `if (player->GetGuildId() && (GetFlags() == 0x38)) return;`.
        if guild_id != 0 && channel.flags == GUILD_RECRUITMENT_FLAGS {
            return out;
        }
        // upstream: `if (m_announcements && !silent)` — the silent tier hides the JOINED notice but
        // changes nothing else about the join.
        if channel.announcements && !bypass.silent {
            out.extend(channel.everyone(&with_guid(notify::JOINED, &channel.name, who.raw())));
        }
        channel.members.insert(who, 0);
        out.push(Send {
            to: who,
            packet: you_joined(&channel.name, channel.flags),
        });
        // The first joiner of a custom channel owns it — but a STATIC channel is ownerless, like a
        // built-in. upstream: `Channel::Join`'s `if (!IsPublic() && !m_ownerGuid)`.
        if !channel.is_public() && channel.owner.is_empty() {
            channel.set_owner_internal(who, &mut out);
        }
        out
    }

    /// Leaves; empty channels evaporate. `bypass.silent` suppresses the LEFT announcement.
    /// upstream: `Channel::Leave` + `ChannelMgr::LeftChannel`.
    pub fn leave(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        send: bool,
        bypass: Bypass,
    ) -> Vec<Send> {
        let key = self.key(alliance, name);
        let Some(channel) = self.channels.get_mut(&key) else {
            return if send {
                vec![Send {
                    to: who,
                    packet: plain(notify::NOT_MEMBER, name),
                }]
            } else {
                Vec::new()
            };
        };
        let mut out = Vec::new();
        if !channel.is_on(who) {
            if send {
                out.push(Send {
                    to: who,
                    packet: plain(notify::NOT_MEMBER, &channel.name),
                });
            }
            return out;
        }
        if send {
            out.push(Send {
                to: who,
                packet: plain(notify::YOU_LEFT, &channel.name),
            });
        }
        let was_owner = channel.owner == who;
        channel.members.remove(&who);
        // upstream: `if (m_announcements && !silent)` — the silent tier's departure is unannounced
        // too, and it is checked on the LEAVING player, not the channel.
        if channel.announcements && !bypass.silent {
            out.extend(channel.everyone(&with_guid(notify::LEFT, &channel.name, who.raw())));
        }
        // upstream: `Channel::Leave`'s `if (changeowner && !IsPublic())`.
        if was_owner && !channel.is_public() {
            let next = channel.select_new_owner();
            channel.set_owner_internal(next, &mut out);
        }
        // A STATIC channel outlives its last member — that is the point of converting one, and
        // `.channel list static` must still find it. (Upstream's `ChannelMgr` never drops ANY
        // channel; this port drops empty non-static customs, which is a pre-existing divergence
        // kept here so an ordinary custom channel is not leaked forever.)
        if channel.members.is_empty() && !channel.is_static {
            self.channels.remove(&key);
        }
        out
    }

    /// Drops a player from every channel of their side (logout).
    pub fn leave_all(&mut self, alliance: bool, who: ObjectGuid, bypass: Bypass) -> Vec<Send> {
        let want = self.side_of(alliance);
        let names: Vec<String> = self
            .channels
            .iter()
            .filter(|((side, _), channel)| *side == want && channel.is_on(who))
            .map(|(_, channel)| channel.name.clone())
            .collect();
        let mut out = Vec::new();
        for name in names {
            out.extend(self.leave(alliance, &name, who, false, bypass));
        }
        out
    }

    /// A spoken line: who hears it, or the notice refusing it.
    /// upstream: `Channel::Say`.
    ///
    /// `rank_muted` is the defense-channel honor-rank gate the caller resolved
    /// ([`defense_rank_muted`]); it answers like a muted member.
    ///
    /// # Errors
    /// Returns the `SMSG_CHANNEL_NOTIFY` refusal (not a member, muted, moderated).
    pub fn say(
        &self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        bypass: Bypass,
        rank_muted: bool,
        language_ok: impl Fn(ChannelReach) -> bool,
    ) -> Result<ChannelLine, Send> {
        let Some(channel) = self.channels.get(&self.key(alliance, name)) else {
            return Err(Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            });
        };
        let Some(&flags) = channel.members.get(&who) else {
            return Err(Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            });
        };
        // upstream: `if (m_players[guid].IsMuted() || <defense-channel rank gate>) MakeMuted`.
        if flags & member::MUTED != 0 || rank_muted {
            return Err(Send {
                to: who,
                packet: plain(notify::MUTED, &channel.name),
            });
        }
        let moderator = channel.is_moderator(who);
        // upstream: `if (m_moderation && !moderator && !gm)`. The GM tier passes the moderation
        // gate but is NOT folded into `moderator` — the line still carries the speaker's guid, so a
        // recipient who ignores the GM still filters it out. Only a real channel moderator's line
        // goes out unfilterable.
        if channel.moderation && !moderator && !bypass.moderation {
            return Err(Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            });
        }
        // `Channel.RestrictedLanguageMode` — which channels have to be written in a script the
        // realm admits. The caller supplies the character test (it owns the realm zone); this
        // supplies which channels the mode covers. A refused line earns the SAME muted notice a
        // muted member gets: upstream's arm is `MakeMuted(data, m_name); SendToOne(data, guid);`,
        // not a silent return.
        // upstream: classic/src/game/Chat/Channel.cpp `Channel::Say`'s
        // `CONFIG_UINT32_CHANNEL_RESTRICTED_LANGUAGE_MODE` block (:631-649), whose refusal arm is
        // `MakeMuted(data, m_name); SendToOne(data, guid); return;` (:642-648).
        let reach = if channel.constant {
            ChannelReach::Constant
        } else if channel.is_public() {
            ChannelReach::Public
        } else {
            ChannelReach::Custom
        };
        if !language_ok(reach) {
            return Err(Send {
                to: who,
                packet: plain(notify::MUTED, &channel.name),
            });
        }
        Ok(ChannelLine {
            channel: channel.name.clone(),
            recipients: channel.members.keys().copied().collect(),
            // A moderator's line goes out with no sender, so no recipient's ignore list can
            // suppress it. upstream: `Channel::Say`'s `SendMessage(data, moderator ? ObjectGuid() : guid)`.
            ignore_source: (!moderator).then_some(who),
        })
    }

    /// The member list, or the refusing notice.
    ///
    /// `visible` decides, per member, whether that row reaches this asker. Upstream computes
    /// `visibilityCheck = (asker security == SEC_PLAYER)` once and then drops any member whose own
    /// security exceeds `GM.InWhoList.Level` or who is globally invisible; a GM asker sees everyone.
    /// The predicate is supplied by the caller because only the world registry knows each member's
    /// account tier — this registry stores guids and flag bytes and nothing else.
    ///
    /// The count is the count of rows that SURVIVED the filter (upstream back-patches `countpos`
    /// with `count`, not `m_players.size()`), so a hidden GM does not leave a hole the client would
    /// read past.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::SendChannelListResponse`
    ///
    /// # Errors
    /// Returns the `SMSG_CHANNEL_NOTIFY` refusal (not a member).
    pub fn list(
        &self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        visible: impl Fn(ObjectGuid) -> bool,
    ) -> Result<(String, u8, Vec<MemberRow>), Send> {
        let Some(channel) = self.channels.get(&self.key(alliance, name)) else {
            return Err(Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            });
        };
        if !channel.is_on(who) {
            return Err(Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            });
        }
        Ok((
            channel.name.clone(),
            channel.flags,
            channel
                .members
                .iter()
                .filter(|&(&guid, _)| visible(guid))
                .map(|(&guid, &flags)| MemberRow { guid, flags })
                .collect(),
        ))
    }

    /// Moderator-only password change (the `GM.ChannelModerationLevel` tier counts as one).
    /// upstream: `Channel::SetPassword`.
    pub fn set_password(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        password: &str,
        bypass: Bypass,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        // upstream: `if (!m_players[guid].IsModerator() && !gm)` — the same two-term gate on every
        // moderator-only handler, with `gm` from `GM.ChannelModerationLevel`.
        if !channel.is_moderator(who) && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            }];
        }
        password.clone_into(&mut channel.password);
        channel.everyone(&with_guid(
            notify::PASSWORD_CHANGED,
            &channel.name,
            who.raw(),
        ))
    }

    /// Owner inquiry: `CMSG_CHANNEL_OWNER`'s answer.
    ///
    /// The answer names the channel's owner, or "Nobody" when there is none or `owner_visible`
    /// hides it from this asker (a `SEC_PLAYER` asker cannot see an owner above
    /// `GM.InWhoList.Level`).
    ///
    /// The reference resolves that visibility-checked owner into a local it then never uses and
    /// serialises the *requesting* player's guid instead, so every client is told it owns the
    /// channel itself. Fixed here, not mirrored: see `UPSTREAM_BUGS.md` (`/chan owner` names the
    /// asker, not the owner).
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::SendChannelOwnerResponse`
    /// (+ `Channel::MakeChannelOwner`)
    pub fn owner_inquiry(
        &self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        owner_visible: impl Fn(ObjectGuid) -> bool,
        name_of: impl Fn(ObjectGuid) -> Option<String>,
    ) -> Send {
        let Some(channel) = self.channels.get(&self.key(alliance, name)) else {
            return Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            };
        };
        if !channel.is_on(who) {
            return Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            };
        }
        // upstream: `ObjectGuid ownerGuid = m_ownerGuid;`, blanked by the visibility check.
        let owner = if channel.owner.is_empty() || owner_visible(channel.owner) {
            channel.owner
        } else {
            ObjectGuid::default()
        };
        // `MakeChannelOwner`'s name resolution.
        let named = if owner.is_empty() {
            "Nobody".to_owned()
        } else {
            name_of(owner).unwrap_or_else(|| "PLAYER_NOT_FOUND".to_owned())
        };
        Send {
            to: who,
            packet: with_name(notify::CHANNEL_OWNER, &channel.name, &named),
        }
    }

    /// Owner-only ownership transfer to a named member (the `GM.ChannelModerationLevel` tier may
    /// hand the channel over without owning it). The caller resolves the target.
    /// upstream: `Channel::SetOwner` (the handler arm).
    pub fn set_owner(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        target: Option<(ObjectGuid, &str)>,
        target_name: &str,
        bypass: Bypass,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        // upstream: `if (!gm && guid != m_ownerGuid)`.
        if channel.owner != who && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_OWNER, &channel.name),
            }];
        }
        let target_guid = match target {
            Some((guid, _)) if channel.is_on(guid) => guid,
            _ => {
                return vec![Send {
                    to: who,
                    packet: with_name(notify::PLAYER_NOT_FOUND, &channel.name, target_name),
                }];
            }
        };
        let mut out = Vec::new();
        channel.set_owner_internal(target_guid, &mut out);
        out
    }

    /// Moderator-only member-flag change (moderator/mute grants and revokes).
    /// upstream: `Channel::SetModeFlags`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the upstream handler's full argument set; a struct would rename the same values"
    )]
    pub fn set_member_flag(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        target: Option<ObjectGuid>,
        target_name: &str,
        flag: u8,
        set: bool,
        bypass: Bypass,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        // upstream: `if (!m_players[guid].IsModerator() && !gm)` — the same two-term gate on every
        // moderator-only handler, with `gm` from `GM.ChannelModerationLevel`.
        if !channel.is_moderator(who) && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            }];
        }
        // The owner granting or revoking MODERATOR on themself is a silent no-op — checked BEFORE
        // the target is confirmed to be on the channel, so it also short-circuits an owner who
        // somehow is not a member. upstream: `if ((flags & MEMBER_FLAG_MODERATOR) && guid ==
        // m_ownerGuid && targetGuid == m_ownerGuid) return;`
        if flag & member::MODERATOR != 0
            && who == channel.owner
            && target == Some(channel.owner)
            && !channel.owner.is_empty()
        {
            return Vec::new();
        }
        let target_guid = match target {
            Some(guid) if channel.is_on(guid) => guid,
            _ => {
                return vec![Send {
                    to: who,
                    packet: with_name(notify::PLAYER_NOT_FOUND, &channel.name, target_name),
                }];
            }
        };
        // The owner cannot be demoted or muted by others.
        if channel.owner == target_guid && who != target_guid {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_OWNER, &channel.name),
            }];
        }
        let Some(flags) = channel.members.get_mut(&target_guid) else {
            return Vec::new();
        };
        let old = *flags;
        if set {
            *flags |= flag;
        } else {
            *flags &= !flag;
        }
        let new = *flags;
        if old == new {
            return Vec::new();
        }
        channel.everyone(&mode_change(&channel.name, target_guid.raw(), old, new))
    }

    /// Moderator-only kick or ban. upstream: `Channel::KickOrBan`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the upstream handler's full argument set; a struct would rename the same values"
    )]
    pub fn kick_or_ban(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        target: Option<ObjectGuid>,
        target_name: &str,
        ban: bool,
        bypass: Bypass,
    ) -> Vec<Send> {
        let key = self.key(alliance, name);
        let Some(channel) = self.channels.get_mut(&key) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        // upstream: `if (!m_players[guid].IsModerator() && !gm)` — the same two-term gate on every
        // moderator-only handler, with `gm` from `GM.ChannelModerationLevel`.
        if !channel.is_moderator(who) && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            }];
        }
        let target_guid = match target {
            Some(guid) if channel.is_on(guid) => guid,
            _ => {
                return vec![Send {
                    to: who,
                    packet: with_name(notify::PLAYER_NOT_FOUND, &channel.name, target_name),
                }];
            }
        };
        if channel.owner == target_guid && who != target_guid {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_OWNER, &channel.name),
            }];
        }
        let mut out = Vec::new();
        let notice = if ban {
            channel.banned.insert(target_guid);
            with_two_guids(
                notify::PLAYER_BANNED,
                &channel.name,
                target_guid.raw(),
                who.raw(),
            )
        } else {
            with_two_guids(
                notify::PLAYER_KICKED,
                &channel.name,
                target_guid.raw(),
                who.raw(),
            )
        };
        out.extend(channel.everyone(&notice));
        let was_owner = channel.owner == target_guid;
        channel.members.remove(&target_guid);
        // upstream: `Channel::KickOrBan`'s `if (changeowner && !IsPublic())`.
        if was_owner && !channel.is_public() {
            let next = channel.select_new_owner();
            channel.set_owner_internal(next, &mut out);
        }
        if channel.members.is_empty() && !channel.is_static {
            self.channels.remove(&key);
        }
        out
    }

    /// Moderator-only unban. upstream: `Channel::UnBan`.
    pub fn unban(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        target: Option<ObjectGuid>,
        target_name: &str,
        bypass: Bypass,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        // upstream: `if (!m_players[guid].IsModerator() && !gm)` — the same two-term gate on every
        // moderator-only handler, with `gm` from `GM.ChannelModerationLevel`.
        if !channel.is_moderator(who) && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            }];
        }
        let Some(target_guid) = target else {
            return vec![Send {
                to: who,
                packet: with_name(notify::PLAYER_NOT_FOUND, &channel.name, target_name),
            }];
        };
        if !channel.banned.remove(&target_guid) {
            return vec![Send {
                to: who,
                packet: with_name(notify::PLAYER_NOT_BANNED, &channel.name, target_name),
            }];
        }
        channel.everyone(&with_two_guids(
            notify::PLAYER_UNBANNED,
            &channel.name,
            target_guid.raw(),
            who.raw(),
        ))
    }

    /// Moderator-only announcements toggle. upstream: `Channel::SetAnnouncements`.
    pub fn toggle_announcements(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        bypass: Bypass,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        // upstream: `if (!m_players[guid].IsModerator() && !gm)` — the same two-term gate on every
        // moderator-only handler, with `gm` from `GM.ChannelModerationLevel`.
        if !channel.is_moderator(who) && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            }];
        }
        channel.announcements = !channel.announcements;
        let kind = if channel.announcements {
            notify::ANNOUNCEMENTS_ON
        } else {
            notify::ANNOUNCEMENTS_OFF
        };
        channel.everyone(&with_guid(kind, &channel.name, who.raw()))
    }

    /// Moderator-only moderation toggle.
    ///
    /// This gate is `IsModerator() || gm` answering `NOT_MODERATOR`, NOT `owner` answering
    /// `NOT_OWNER` — every other handler in `Channel` that reads `m_ownerGuid` (`SetOwner`) uses the
    /// owner test, and this one does not. The port had the owner test here, which both barred a
    /// promoted moderator from muting the channel and sent them the wrong refusal.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::ToggleModeration` (:558) — `if
    /// (!m_players[guid].IsModerator() && !gm) { MakeNotModerator(...); }`
    pub fn toggle_moderation(
        &mut self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        bypass: Bypass,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        if !channel.is_moderator(who) && !bypass.moderation {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MODERATOR, &channel.name),
            }];
        }
        channel.moderation = !channel.moderation;
        let kind = if channel.moderation {
            notify::MODERATION_ON
        } else {
            notify::MODERATION_OFF
        };
        channel.everyone(&with_guid(kind, &channel.name, who.raw()))
    }

    /// The custom channels of `alliance`'s side matching the static/non-static filter, ordered by
    /// headcount descending and capped at `max` — the body of `.channel list [max] [static]`.
    /// Built-in (constant) channels are never listed.
    ///
    /// The sort is by headcount ALONE, exactly like upstream's `list.sort(...)`, so channels tied on
    /// members keep whatever order the container hands out. A `HashMap` makes that order arbitrary
    /// here where upstream's `std::map` makes it alphabetical; the cap then bites differently on a
    /// tie. Named rather than papered over — matching it would mean sorting by name as a tiebreak,
    /// which upstream does not do.
    ///
    /// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleChannelListCommand` (:2179)
    #[must_use]
    pub fn custom_channels(
        &self,
        alliance: bool,
        statics: bool,
        max: u32,
    ) -> Vec<CustomChannelRow> {
        let want = self.side_of(alliance);
        let mut rows: Vec<CustomChannelRow> = self
            .channels
            .iter()
            .filter(|((side, _), channel)| {
                *side == want && !channel.constant && channel.is_static == statics
            })
            .map(|(_, channel)| CustomChannelRow {
                name: channel.name.clone(),
                members: u32::try_from(channel.members.len()).unwrap_or(u32::MAX),
                is_static: channel.is_static,
                has_password: !channel.password.is_empty(),
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.members));
        rows.truncate(max as usize);
        rows
    }

    /// `.channel static <name> <on|off>` — converts a custom channel to or from static.
    ///
    /// Only the `command = true` path is modelled: upstream's other caller is `Channel::Join`'s
    /// auto-conversion, gated on `Channel.StaticAutoTreshold`, which **defaults to 0 and therefore
    /// returns false immediately** — verified at `World.cpp:686`. Building the auto-conversion would
    /// ship behaviour a default build does not have.
    ///
    /// # Errors
    /// [`StaticError::NoChannel`] when nothing of that name exists on the caller's side,
    /// [`StaticError::Password`] when converting a password-protected channel to static, and
    /// [`StaticError::NotEligible`] for a built-in or a channel already in the asked-for state.
    pub fn set_static(
        &mut self,
        alliance: bool,
        name: &str,
        state: bool,
    ) -> Result<(String, Vec<Send>), StaticError> {
        let Some(channel) = self.channels.get_mut(&self.key(alliance, name)) else {
            return Err(StaticError::NoChannel);
        };
        let display = channel.name.clone();
        // `if (IsConstant() || !HasFlag(CHANNEL_FLAG_CUSTOM) || m_static == state) return false;`
        // — and upstream's caller only calls `SetStatic` when `IsStatic() != state`, so the
        // already-in-that-state arm answers nothing at all rather than an error.
        if channel.is_static == state {
            return Ok((display, Vec::new()));
        }
        if channel.constant || channel.flags & CHANNEL_FLAG_CUSTOM == 0 {
            return Err(StaticError::NotEligible);
        }
        // `if (state && !m_password.empty()) return false;` — the password has to go first.
        if state && !channel.password.is_empty() {
            return Err(StaticError::Password);
        }
        let mut out = Vec::new();
        // Strip moderator privileges: a static channel has no moderators.
        if state {
            let moderators: Vec<ObjectGuid> = channel
                .members
                .iter()
                .filter(|&(_, &flags)| flags & member::MODERATOR != 0)
                .map(|(&guid, _)| guid)
                .collect();
            for guid in moderators {
                if let Some(flags) = channel.members.get_mut(&guid) {
                    let old = *flags;
                    *flags &= !member::MODERATOR;
                    let new = *flags;
                    out.extend(channel.everyone(&mode_change(&channel.name, guid.raw(), old, new)));
                }
            }
        }
        // `if (state == bool(m_ownerGuid)) SetOwner(state ? ObjectGuid() : SelectNewOwner());`
        if state != channel.owner.is_empty() {
            let next = if state {
                ObjectGuid::default()
            } else {
                channel.select_new_owner()
            };
            channel.set_owner_internal(next, &mut out);
        }
        // Premoderation and announcements are both switched off by the conversion TO static, each
        // with its own broadcast; converting back does not switch them on again.
        if state && channel.moderation {
            channel.moderation = false;
            out.extend(channel.everyone(&with_guid(
                notify::MODERATION_OFF,
                &channel.name,
                ObjectGuid::default().raw(),
            )));
        }
        if state && channel.announcements {
            channel.announcements = false;
            out.extend(channel.everyone(&with_guid(
                notify::ANNOUNCEMENTS_OFF,
                &channel.name,
                ObjectGuid::default().raw(),
            )));
        }
        channel.is_static = state;
        Ok((display, out))
    }

    /// Auto-converts a custom channel to STATIC once it reaches `threshold` members, the way a join
    /// does upstream. A `0` threshold never converts, and neither does a channel that is already
    /// static, is a client built-in, or still carries a password. Returns the notices the
    /// conversion produced.
    ///
    /// Only the growing direction is modelled, because that is the only one upstream reaches: the
    /// auto-conversion call sits in `Channel::Join` with `state = true`, and nothing calls it on
    /// leave — a channel that crosses back under the threshold stays static.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::Join`'s trailing `SetStatic(true)`
    /// over `Channel::SetStatic`'s `if (!command && (!treshold || state != (GetNumPlayers() >= treshold)))`
    pub fn auto_static_on_join(&mut self, alliance: bool, name: &str, threshold: u32) -> Vec<Send> {
        if threshold == 0 {
            return Vec::new();
        }
        let key = self.key(alliance, name);
        let Some(channel) = self.channels.get(&key) else {
            return Vec::new();
        };
        if channel.is_static
            || channel.constant
            || channel.flags & CHANNEL_FLAG_CUSTOM == 0
            || !channel.password.is_empty()
            || u32::try_from(channel.members.len()).unwrap_or(u32::MAX) < threshold
        {
            return Vec::new();
        }
        let display = channel.name.clone();
        self.set_static(alliance, &display, true)
            .map(|(_, sends)| sends)
            .unwrap_or_default()
    }

    /// An invite: the target gets the invite notice, the inviter the confirmation (or a
    /// refusal). The caller resolves the target and their faction. upstream: `Channel::Invite`.
    #[must_use]
    pub fn invite(
        &self,
        alliance: bool,
        name: &str,
        who: ObjectGuid,
        target: Option<InviteTarget>,
        target_name: &str,
    ) -> Vec<Send> {
        let Some(channel) = self.channels.get(&self.key(alliance, name)) else {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, name),
            }];
        };
        if !channel.is_on(who) {
            return vec![Send {
                to: who,
                packet: plain(notify::NOT_MEMBER, &channel.name),
            }];
        }
        let Some(InviteTarget {
            guid: target_guid,
            alliance: target_alliance,
            ignores_inviter,
        }) = target
        else {
            return vec![Send {
                to: who,
                packet: with_name(notify::PLAYER_NOT_FOUND, &channel.name, target_name),
            }];
        };
        // The refusals are tested in upstream's order — membership, then the ban, then the
        // faction — so a target who trips several gets the same notice the reference sends.
        if channel.is_on(target_guid) {
            return vec![Send {
                to: who,
                packet: with_guid(
                    notify::PLAYER_ALREADY_MEMBER,
                    &channel.name,
                    target_guid.raw(),
                ),
            }];
        }
        if channel.banned.contains(&target_guid) {
            return vec![Send {
                to: who,
                packet: with_name(notify::PLAYER_INVITE_BANNED, &channel.name, target_name),
            }];
        }
        // A cross-faction invite is refused unless channels are shared. upstream: `Channel::Invite`'s
        // `target->GetTeam() != player->GetTeam() && !ALLOW_TWO_SIDE_INTERACTION_CHANNEL`.
        if !self.shared && target_alliance != alliance {
            return vec![Send {
                to: who,
                packet: plain(notify::INVITE_WRONG_FACTION, &channel.name),
            }];
        }
        // The invite notice is withheld from a target who ignores the inviter; the inviter's
        // confirmation goes out either way. upstream: `Channel::Invite`'s `HasIgnore` guard.
        let mut out = Vec::with_capacity(2);
        if !ignores_inviter {
            out.push(Send {
                to: target_guid,
                packet: with_guid(notify::INVITE, &channel.name, who.raw()),
            });
        }
        out.push(Send {
            to: who,
            packet: with_name(notify::PLAYER_INVITED, &channel.name, target_name),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::HighGuid;

    /// A caller with no security bypass at all — the ordinary player every case below is about
    /// unless it says otherwise. upstream: `security < level` on both `GM.Channel*Level` reads.
    const NO_BYPASS: Bypass = Bypass {
        moderation: false,
        silent: false,
    };

    fn guid(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    #[test]
    fn first_joiner_owns_a_custom_channel() {
        // Arrange
        let mut channels = Channels::default();

        // Act
        let sends = channels.join(true, "MyChat", "", guid(1), None, 0, NO_BYPASS);

        // Assert: the you-joined notice plus the owner/mode handover land on the joiner.
        assert!(
            sends
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::YOU_JOINED))
        );
        let list = channels
            .list(true, "mychat", guid(1), |_| true)
            .expect("member");
        assert_eq!(list.2.len(), 1);
        let first = list.2.first().expect("one member");
        assert_eq!(first.flags & member::OWNER, member::OWNER);
    }

    #[test]
    fn a_guilded_player_is_silently_kept_out_of_guild_recruitment() {
        // Arrange: GuildRecruitment is the one built-in whose flag byte is 0x38
        // (GENERAL|NOT_LFG|CITY), pinned against the shipped ChatChannels.dbc by
        // `the_real_chat_channels_dbc_gives_guild_recruitment_the_guilded_join_gate_flags`.
        let mut channels = Channels::default();
        let name = "GuildRecruitment - Stormwind City";

        // Act: a guildless player joins, then a guilded one.
        let guildless = channels.join(true, name, "", guid(1), Some(0x38), 0, NO_BYPASS);
        let guilded = channels.join(true, name, "", guid(2), Some(0x38), 7, NO_BYPASS);

        // Assert: the guilded join is dropped without a single notice, and leaves no membership.
        assert!(
            guildless
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::YOU_JOINED))
        );
        assert!(guilded.is_empty(), "the gate is silent, not a refusal");
        let members = channels
            .list(true, name, guid(1), |_| true)
            .expect("member")
            .2;
        assert_eq!(members.len(), 1);

        // Assert: the gate is keyed on the exact flag byte — General (0x18) admits guild members.
        let general = channels.join(
            true,
            "General - Elwynn Forest",
            "",
            guid(2),
            Some(0x18),
            7,
            NO_BYPASS,
        );
        assert!(
            general
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::YOU_JOINED))
        );
    }

    #[test]
    fn wrong_password_refuses_the_join() {
        // Arrange
        let mut channels = Channels::default();
        channels.join(true, "Secret", "", guid(1), None, 0, NO_BYPASS);
        channels.set_password(true, "Secret", guid(1), "hunter2", NO_BYPASS);

        // Act
        let sends = channels.join(true, "Secret", "wrong", guid(2), None, 0, NO_BYPASS);

        // Assert
        assert_eq!(sends.len(), 1);
        let refusal = sends.first().expect("one notice");
        assert_eq!(refusal.packet.1.first(), Some(&notify::WRONG_PASSWORD));
        assert!(channels.list(true, "Secret", guid(2), |_| true).is_err());
    }

    #[test]
    fn the_last_leaver_evaporates_the_channel_and_factions_do_not_mix() {
        // Arrange
        let mut channels = Channels::default();
        channels.join(
            true,
            "General - Elwynn Forest",
            "",
            guid(1),
            Some(0x18),
            0,
            NO_BYPASS,
        );
        channels.join(
            false,
            "General - Elwynn Forest",
            "",
            guid(2),
            Some(0x18),
            0,
            NO_BYPASS,
        );

        // Act: the alliance member leaves; the horde channel keeps its member.
        channels.leave(true, "General - Elwynn Forest", guid(1), true, NO_BYPASS);

        // Assert
        assert!(
            channels
                .say(
                    true,
                    "General - Elwynn Forest",
                    guid(1),
                    NO_BYPASS,
                    false,
                    |_| { true }
                )
                .is_err()
        );
        let horde = channels
            .say(
                false,
                "General - Elwynn Forest",
                guid(2),
                NO_BYPASS,
                false,
                |_| true,
            )
            .expect("horde side unaffected");
        assert_eq!(horde.recipients, vec![guid(2)]);
    }

    #[test]
    fn shared_channels_let_the_two_factions_chat_together() {
        // Arrange — AllowTwoSide.Interaction.Channel: an alliance and a horde player join "World".
        let mut channels = Channels::with_two_side(true);
        channels.join(true, "World", "", guid(1), Some(0x18), 0, NO_BYPASS);
        channels.join(false, "World", "", guid(2), Some(0x18), 0, NO_BYPASS);

        // Act — the alliance player speaks.
        let line = channels
            .say(true, "World", guid(1), NO_BYPASS, false, |_| true)
            .expect("alliance speaker is a member");

        // Assert — the horde player is a recipient of the shared channel.
        assert!(
            line.recipients.contains(&guid(2)),
            "the opposite faction shares the channel when two-side is on"
        );
    }

    /// Converting a custom channel to static makes it OWNERLESS and keeps it that way: the owner is
    /// dropped, every moderator is demoted, and neither a later join nor the last member leaving
    /// hands ownership back out. The channel also outlives its last member, which is the only way
    /// `.channel list static` can find it again.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::SetStatic` (:1019) plus the
    /// `!IsPublic()` guards in `Channel::Join` (:119) and `Channel::Leave` (:165)
    #[test]
    fn a_static_channel_is_ownerless_and_outlives_its_last_member() {
        // Arrange — owner 1, moderator 2, and announcements on (the join default).
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.set_member_flag(
            true,
            "Club",
            guid(1),
            Some(guid(2)),
            "Two",
            member::MODERATOR,
            true,
            NO_BYPASS,
        );

        // Act
        let (name, _sends) = channels
            .set_static(true, "Club", true)
            .expect("a password-free custom channel converts");

        // Assert — the display name is echoed, the owner is gone and so is the moderator bit.
        assert_eq!(name, "Club");
        let channel = channels
            .channels
            .get(&(true, "club".to_owned()))
            .expect("the channel is still registered");
        assert!(
            channel.owner.is_empty(),
            "a static channel has no owner (`SetOwner(ObjectGuid())`)"
        );
        assert_eq!(
            channel.members.get(&guid(2)).copied(),
            Some(0),
            "moderator privileges are stripped by the conversion"
        );
        assert!(
            !channel.announcements,
            "announcements are switched off by the conversion to static"
        );

        // Act — a new joiner must NOT become the owner, and emptying it must not delete it.
        channels.join(true, "Club", "", guid(3), None, 0, NO_BYPASS);
        assert!(
            channels
                .channels
                .get(&(true, "club".to_owned()))
                .is_some_and(|channel| channel.owner.is_empty()),
            "joining a static channel never assigns an owner"
        );
        for who in [guid(1), guid(2), guid(3)] {
            channels.leave(true, "Club", who, false, NO_BYPASS);
        }

        // Assert
        assert!(
            channels.channels.contains_key(&(true, "club".to_owned())),
            "a static channel survives its last member leaving"
        );
        assert_eq!(
            channels.custom_channels(true, true, 10),
            vec![CustomChannelRow {
                name: "Club".to_owned(),
                members: 0,
                is_static: true,
                has_password: false,
            }],
            "`.channel list static` finds the empty static channel"
        );
    }

    /// A password blocks the conversion TO static and nothing else — upstream refuses rather than
    /// silently dropping the password, and the channel is left exactly as it was.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::SetStatic`'s
    /// `if (state && !m_password.empty()) return false;` (:1026)
    #[test]
    fn a_password_protected_channel_refuses_to_go_static() {
        // Arrange
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.set_password(true, "Club", guid(1), "hunter2", NO_BYPASS);

        // Act
        let refusal = channels.set_static(true, "Club", true);

        // Assert
        assert_eq!(refusal.err(), Some(StaticError::Password));
        assert!(
            channels
                .channels
                .get(&(true, "club".to_owned()))
                .is_some_and(|channel| !channel.is_static && channel.owner == guid(1)),
            "the refusal leaves the channel untouched"
        );
        // Ordinary custom channels are what the unfiltered listing shows.
        assert_eq!(
            channels.custom_channels(true, false, 10),
            vec![CustomChannelRow {
                name: "Club".to_owned(),
                members: 1,
                is_static: false,
                has_password: true,
            }]
        );
        assert!(channels.custom_channels(true, true, 10).is_empty());
    }

    #[test]
    fn kicked_owner_hands_the_channel_over() {
        // Arrange: owner 1, member 2 promoted to moderator, member 3.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(3), None, 0, NO_BYPASS);
        channels.set_member_flag(
            true,
            "Club",
            guid(1),
            Some(guid(2)),
            "Two",
            member::MODERATOR,
            true,
            NO_BYPASS,
        );

        // Act: the owner leaves; the moderator inherits.
        channels.leave(true, "Club", guid(1), true, NO_BYPASS);

        // Assert
        let list = channels
            .list(true, "Club", guid(2), |_| true)
            .expect("still open");
        let two = list.2.iter().find(|row| row.guid == guid(2)).expect("two");
        assert_eq!(two.flags & member::OWNER, member::OWNER);
    }

    #[test]
    fn the_owner_inquiry_names_the_owner_not_the_asker() {
        // Arrange: guid(1) owns the channel, guid(2) is a plain member.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        let name_of = |who: ObjectGuid| match who.counter() {
            1 => Some("One".to_owned()),
            2 => Some("Two".to_owned()),
            _ => None,
        };

        // Act: the plain member asks who owns the channel.
        let send = channels.owner_inquiry(true, "Club", guid(2), |_| true, name_of);

        // Assert: the answer goes to the asker and names the owner. Upstream serialises the
        // asker's own guid; fixed here, see UPSTREAM_BUGS.md (`/chan owner` names the asker).
        assert_eq!(send.to, guid(2));
        assert_eq!(send.packet.1.first(), Some(&notify::CHANNEL_OWNER));
        assert_eq!(send.packet.1.get(1..), Some(&b"Club\0One\0"[..]));
    }

    #[test]
    fn an_owner_hidden_from_the_asker_is_answered_as_nobody() {
        // Arrange: guid(1) owns the channel, guid(2) is a plain member who cannot see guid(1).
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);

        // Act
        let send = channels.owner_inquiry(
            true,
            "Club",
            guid(2),
            |owner| owner != guid(1),
            |_| Some("One".to_owned()),
        );

        // Assert: upstream's visibility check blanks `ownerGuid`, which `MakeChannelOwner` names
        // "Nobody".
        assert_eq!(send.packet.1.get(1..), Some(&b"Club\0Nobody\0"[..]));
    }

    #[test]
    fn a_moderators_line_is_broadcast_past_every_ignore_list() {
        // Arrange: owner 1 (a moderator) and plain member 2.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);

        // Act
        let plain_line = channels
            .say(true, "Club", guid(2), NO_BYPASS, false, |_| true)
            .expect("member speaks");
        let moderator_line = channels
            .say(true, "Club", guid(1), NO_BYPASS, false, |_| true)
            .expect("owner speaks");

        // Assert: a plain member's line is filtered against their own guid; a moderator's is
        // broadcast with no sender at all, so no ignore list can drop it.
        assert_eq!(plain_line.ignore_source, Some(guid(2)));
        assert_eq!(moderator_line.ignore_source, None);
    }

    #[test]
    fn an_invite_notice_is_withheld_from_a_target_who_ignores_the_inviter() {
        // Arrange
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        let target = InviteTarget {
            guid: guid(2),
            alliance: true,
            ignores_inviter: true,
        };

        // Act
        let sends = channels.invite(true, "Club", guid(1), Some(target), "Two");

        // Assert: only the inviter's confirmation goes out.
        assert_eq!(sends.len(), 1);
        let confirmation = sends.first().expect("one notice");
        assert_eq!(confirmation.to, guid(1));
        assert_eq!(confirmation.packet.1.first(), Some(&notify::PLAYER_INVITED));

        // Act: the same invite to someone who does not ignore the inviter.
        let sends = channels.invite(
            true,
            "Club",
            guid(1),
            Some(InviteTarget {
                ignores_inviter: false,
                ..target
            }),
            "Two",
        );

        // Assert: the target's invite notice rides along, ahead of the confirmation.
        assert_eq!(sends.len(), 2);
        let invite = sends.first().expect("invite notice");
        assert_eq!(invite.to, guid(2));
        assert_eq!(invite.packet.1.first(), Some(&notify::INVITE));
    }

    #[test]
    fn an_invite_reports_the_ban_before_the_wrong_faction() {
        // Arrange: a banned member of the opposite faction.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.kick_or_ban(true, "Club", guid(1), Some(guid(2)), "Two", true, NO_BYPASS);

        // Act: guid(2) is both banned and (now) on the other side.
        let sends = channels.invite(
            true,
            "Club",
            guid(1),
            Some(InviteTarget {
                guid: guid(2),
                alliance: false,
                ignores_inviter: false,
            }),
            "Two",
        );

        // Assert: upstream checks the ban first, so the ban notice wins.
        let refusal = sends.first().expect("one notice");
        assert_eq!(
            refusal.packet.1.first(),
            Some(&notify::PLAYER_INVITE_BANNED)
        );
    }

    #[test]
    fn an_invite_to_an_existing_member_outranks_every_other_refusal() {
        // Arrange: guid(2) is on the channel and banned would never apply — upstream tests
        // membership before the ban and the faction.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);

        // Act
        let sends = channels.invite(
            true,
            "Club",
            guid(1),
            Some(InviteTarget {
                guid: guid(2),
                alliance: false,
                ignores_inviter: false,
            }),
            "Two",
        );

        // Assert
        let refusal = sends.first().expect("one notice");
        assert_eq!(
            refusal.packet.1.first(),
            Some(&notify::PLAYER_ALREADY_MEMBER)
        );
    }

    /// A line the realm's language restriction refuses earns the **muted** notice, exactly as a
    /// muted member's line does. Upstream's `CONFIG_UINT32_CHANNEL_RESTRICTED_LANGUAGE_MODE` arm
    /// is `MakeMuted(data, m_name); SendToOne(data, guid); return;` — it is not a silent drop, and
    /// an empty body here would put a zero-length `SMSG_CHANNEL_NOTIFY` on the wire for the client
    /// to read a notice byte out of.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::Say` (:642-648).
    #[test]
    fn a_line_the_realm_language_check_refuses_earns_the_muted_notice() {
        // Arrange: a member in good standing — not muted, no moderation on the channel.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);

        // Act: the realm's character check rejects the text.
        let refused = channels
            .say(true, "Club", guid(1), NO_BYPASS, false, |_| false)
            .expect_err("the language check refuses the line");

        // Assert: the muted notice naming the channel, not an empty body.
        assert_eq!(refused.to, guid(1));
        assert_eq!(refused.packet.0, wire::opcodes::SMSG_CHANNEL_NOTIFY);
        assert_eq!(refused.packet.1, plain(notify::MUTED, "Club").1);
        assert!(!refused.packet.1.is_empty(), "a body the client can parse");
    }

    #[test]
    fn muted_members_cannot_speak_until_unmuted() {
        // Arrange
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.set_member_flag(
            true,
            "Club",
            guid(1),
            Some(guid(2)),
            "Two",
            member::MUTED,
            true,
            NO_BYPASS,
        );

        // Act + Assert
        let refused = channels
            .say(true, "Club", guid(2), NO_BYPASS, false, |_| true)
            .expect_err("muted");
        assert_eq!(refused.packet.1.first(), Some(&notify::MUTED));
        channels.set_member_flag(
            true,
            "Club",
            guid(1),
            Some(guid(2)),
            "Two",
            member::MUTED,
            false,
            NO_BYPASS,
        );
        assert!(
            channels
                .say(true, "Club", guid(2), NO_BYPASS, false, |_| true)
                .is_ok()
        );
    }

    /// A zero `GM.Channel*Level` DISABLES its bypass; it does not mean "tier 0 and up qualifies".
    /// Upstream writes both reads as `level && security >= level`, and the shipped
    /// `GM.ChannelSilentJoinLevel` IS zero — reading it the other way would silence every join and
    /// leave announcement on a default realm.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp — `if (const uint32 level = getConfig(
    /// CONFIG_UINT32_GM_LEVEL_CHANNEL_MODERATION))` (:83) and `const bool silent = (level &&
    /// player->GetSession()->GetSecurity() >= level);` (:100)
    #[test]
    fn a_zero_channel_gm_level_switches_its_bypass_off_rather_than_admitting_everybody() {
        // Arrange / Act / Assert: level 0 refuses even the top tier.
        assert_eq!(
            Bypass::resolve(4, 0, 0),
            Bypass {
                moderation: false,
                silent: false
            },
            "a zero level disables the bypass for every security tier"
        );
        // The shipped defaults: moderation at SEC_MODERATOR, silent join off.
        assert_eq!(
            Bypass::resolve(0, 1, 0),
            Bypass {
                moderation: false,
                silent: false
            },
            "a plain player is below GM.ChannelModerationLevel 1"
        );
        assert_eq!(
            Bypass::resolve(1, 1, 0),
            Bypass {
                moderation: true,
                silent: false
            },
            "SEC_MODERATOR meets GM.ChannelModerationLevel 1, and silent join stays off at level 0"
        );
        assert_eq!(
            Bypass::resolve(2, 1, 2),
            Bypass {
                moderation: true,
                silent: true
            },
            "`security >= level` is inclusive on both knobs"
        );
    }

    /// `GM.ChannelModerationLevel` waives the join password — the GM is not asked for it and is not
    /// told the channel has one. The plain player next to them still is.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::Join` (:83) — `bool checkPassword =
    /// (m_password.length() > 0); if (const uint32 level = ...) if (security >= level)
    /// checkPassword = false;`
    #[test]
    fn the_channel_moderation_tier_joins_a_password_channel_without_the_password() {
        // Arrange: One owns "Secret" and sets a password.
        let mut channels = Channels::default();
        let gm = Bypass {
            moderation: true,
            silent: false,
        };
        channels.join(true, "Secret", "", guid(1), None, 0, NO_BYPASS);
        channels.set_password(true, "Secret", guid(1), "hunter2", NO_BYPASS);

        // Act: a plain player and a GM both try the empty password.
        let plain = channels.join(true, "Secret", "", guid(2), None, 0, NO_BYPASS);
        let bypassing = channels.join(true, "Secret", "", guid(3), None, 0, gm);

        // Assert
        assert!(
            plain
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::WRONG_PASSWORD)),
            "a plain player without the password is refused"
        );
        assert!(
            bypassing
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::YOU_JOINED)),
            "the moderation tier joins without ever supplying the password"
        );
        let members = channels
            .list(true, "Secret", guid(1), |_| true)
            .expect("member")
            .2;
        assert_eq!(
            members.len(),
            2,
            "the owner and the GM, not the plain player"
        );
    }

    /// `GM.ChannelSilentJoinLevel` hides the joiner's JOINED notice and, on the way out, their LEFT
    /// notice — and the test is on the MOVING player's tier, not the channel's.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::Join` (:100) and `Channel::Leave`
    /// (:155) — `const bool silent = (level && security >= level); if (m_announcements && !silent)`
    #[test]
    fn the_silent_join_tier_slips_in_and_out_without_an_announcement() {
        // Arrange: a custom channel announces by default; One is watching.
        let mut channels = Channels::default();
        let silent = Bypass {
            moderation: false,
            silent: true,
        };
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);

        // Act
        let loud_join = channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        let quiet_join = channels.join(true, "Club", "", guid(3), None, 0, silent);
        let quiet_leave = channels.leave(true, "Club", guid(3), true, silent);
        let loud_leave = channels.leave(true, "Club", guid(2), true, NO_BYPASS);

        // Assert
        assert!(
            loud_join
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::JOINED)),
            "an ordinary join is announced"
        );
        assert!(
            !quiet_join
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::JOINED)),
            "the silent tier's join is not announced"
        );
        assert!(
            quiet_join
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::YOU_JOINED)),
            "the silent joiner still gets their own you-joined confirmation"
        );
        assert!(
            !quiet_leave
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::LEFT)),
            "the silent tier's departure is not announced either"
        );
        assert!(
            loud_leave
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::LEFT)),
            "an ordinary departure still is"
        );
    }

    /// Every moderator-gated handler takes the same `IsModerator() || gm` gate, so one GM passes all
    /// of them without holding a single channel flag — kick, unban, password, owner, member flags,
    /// and both toggles.
    ///
    /// The moderation toggle in particular is `NOT_MODERATOR`, not `NOT_OWNER`: the port used to
    /// demand ownership there, which barred a promoted moderator from muting the channel at all.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `KickOrBan` (:181), `UnBan` (:251),
    /// `SetPassword` (:300), `SetModeFlags` (:337), `SetOwner` (:405), `ToggleAnnouncements` (:535),
    /// `ToggleModeration` (:570)
    #[test]
    fn the_channel_moderation_tier_passes_every_moderator_gate_without_being_a_moderator() {
        // Arrange: One owns "Club"; Two is a plain member; Three is a flag-less GM.
        let mut channels = Channels::default();
        let gm = Bypass {
            moderation: true,
            silent: false,
        };
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(3), None, 0, gm);

        // Act + Assert: the plain member is refused each gate; the GM is not.
        for refused in [
            channels.toggle_announcements(true, "Club", guid(2), NO_BYPASS),
            channels.toggle_moderation(true, "Club", guid(2), NO_BYPASS),
            channels.set_password(true, "Club", guid(2), "x", NO_BYPASS),
            channels.unban(true, "Club", guid(2), Some(guid(1)), "One", NO_BYPASS),
        ] {
            assert_eq!(
                refused.first().and_then(|send| send.packet.1.first()),
                Some(&notify::NOT_MODERATOR),
                "a plain member is NOT_MODERATOR on every moderator-gated handler"
            );
        }
        // A promoted moderator — not the owner — may toggle moderation, which the owner-only gate
        // this replaced refused with NOT_OWNER.
        channels.set_member_flag(
            true,
            "Club",
            guid(1),
            Some(guid(2)),
            "Two",
            member::MODERATOR,
            true,
            NO_BYPASS,
        );
        let by_moderator = channels.toggle_moderation(true, "Club", guid(2), NO_BYPASS);
        assert_eq!(
            by_moderator.first().and_then(|send| send.packet.1.first()),
            Some(&notify::MODERATION_ON),
            "a channel moderator toggles moderation; upstream's gate is IsModerator(), not owner"
        );

        // The flag-less GM passes the same gates.
        let gm_moderation = channels.toggle_moderation(true, "Club", guid(3), gm);
        assert_eq!(
            gm_moderation.first().and_then(|send| send.packet.1.first()),
            Some(&notify::MODERATION_OFF),
            "the moderation tier toggles moderation back off"
        );
        let gm_announce = channels.toggle_announcements(true, "Club", guid(3), gm);
        assert_eq!(
            gm_announce.first().and_then(|send| send.packet.1.first()),
            Some(&notify::ANNOUNCEMENTS_OFF),
            "the moderation tier toggles announcements"
        );
        let gm_owner = channels.set_owner(true, "Club", guid(3), Some((guid(2), "Two")), "Two", gm);
        assert!(
            gm_owner
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::OWNER_CHANGED)),
            "the moderation tier hands the channel over without owning it"
        );
        let gm_kick = channels.kick_or_ban(true, "Club", guid(3), Some(guid(1)), "One", true, gm);
        assert!(
            gm_kick
                .iter()
                .any(|send| send.packet.1.first() == Some(&notify::PLAYER_BANNED)),
            "the moderation tier bans"
        );
        let gm_unban = channels.unban(true, "Club", guid(3), Some(guid(1)), "One", gm);
        assert_eq!(
            gm_unban.first().and_then(|send| send.packet.1.first()),
            Some(&notify::PLAYER_UNBANNED),
            "the moderation tier unbans"
        );
    }

    /// A moderated channel silences plain members; the `GM.ChannelModerationLevel` tier speaks
    /// through it. Their line still carries their guid, though — the GM is not folded into
    /// `moderator`, so a recipient who ignores them still filters it out. Only a real channel
    /// moderator's line is unfilterable.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::Say` (:620) — `if (m_moderation &&
    /// !moderator && !gm)`, then `SendMessage(data, (moderator ? ObjectGuid() : guid))`
    #[test]
    fn the_channel_moderation_tier_speaks_through_moderation_but_stays_ignorable() {
        // Arrange: One owns and moderates "Club"; Two is plain; Three is a flag-less GM.
        let mut channels = Channels::default();
        let gm = Bypass {
            moderation: true,
            silent: false,
        };
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(3), None, 0, gm);
        channels.toggle_moderation(true, "Club", guid(1), NO_BYPASS);

        // Act
        let plain = channels.say(true, "Club", guid(2), NO_BYPASS, false, |_| true);
        let bypassing = channels
            .say(true, "Club", guid(3), gm, false, |_| true)
            .expect("the moderation tier speaks");
        let owner = channels
            .say(true, "Club", guid(1), NO_BYPASS, false, |_| true)
            .expect("the owner is a moderator");

        // Assert
        assert_eq!(
            plain.err().and_then(|send| send.packet.1.first().copied()),
            Some(notify::NOT_MODERATOR),
            "a plain member is silenced by moderation"
        );
        assert_eq!(
            bypassing.ignore_source,
            Some(guid(3)),
            "the GM's line still names them as the sender, so an ignore list can drop it"
        );
        assert_eq!(
            owner.ignore_source, None,
            "a real moderator's line carries no sender and reaches every ignore list"
        );
    }

    /// The member list is filtered per asker: a hidden member is dropped from the rows AND from the
    /// count, so the client never reads past the end of the list it was sent.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::SendChannelListResponse` — the
    /// `visibilityCheck && (security > visibilityThreshold || !IsVisibleGloballyFor(player))`
    /// `continue`, with `data.put<uint32>(countpos, count)` writing the SURVIVING count.
    #[test]
    fn the_channel_member_list_drops_hidden_members_from_the_rows_and_the_count() {
        // Arrange: three members, of whom guid(3) is hidden from this asker.
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(2), None, 0, NO_BYPASS);
        channels.join(true, "Club", "", guid(3), None, 0, NO_BYPASS);

        // Act
        let all = channels
            .list(true, "Club", guid(1), |_| true)
            .expect("member")
            .2;
        let filtered = channels
            .list(true, "Club", guid(1), |member| member != guid(3))
            .expect("member")
            .2;

        // Assert
        assert_eq!(all.len(), 3, "an unfiltered asker sees every member");
        assert_eq!(
            filtered.len(),
            2,
            "the hidden member is gone from the rows, and the row count is what the wire carries"
        );
        assert!(
            filtered.iter().all(|row| row.guid != guid(3)),
            "the hidden member is the one that went"
        );
    }

    /// The owner granting or revoking MODERATOR on THEMSELF is a silent no-op — no packet at all,
    /// not even the mode-change the same call makes for anybody else. Without the short-circuit an
    /// owner could strip their own moderator bit and lose every moderator-gated handler while still
    /// owning the channel.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::SetModeFlags` (:359) — `if ((flags &
    /// MEMBER_FLAG_MODERATOR) && guid == m_ownerGuid && targetGuid == m_ownerGuid) return;`
    #[test]
    fn an_owner_cannot_strip_their_own_moderator_bit() {
        // Arrange: One owns "Club" (and so carries OWNER|MODERATOR).
        let mut channels = Channels::default();
        channels.join(true, "Club", "", guid(1), None, 0, NO_BYPASS);

        // Act
        let sends = channels.set_member_flag(
            true,
            "Club",
            guid(1),
            Some(guid(1)),
            "One",
            member::MODERATOR,
            false,
            NO_BYPASS,
        );

        // Assert
        assert!(sends.is_empty(), "the self-demotion sends nothing at all");
        let flags = channels
            .list(true, "Club", guid(1), |_| true)
            .expect("member")
            .2
            .first()
            .map(|row| row.flags)
            .expect("one member");
        assert_eq!(
            flags & member::MODERATOR,
            member::MODERATOR,
            "the owner keeps their moderator bit"
        );
    }
}
