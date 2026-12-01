//! The game-state mirror: what one headless player knows about the world, folded from the
//! [`SessionEvent`]s benilla-protocol decodes off the world stream.
//!
//! [`Mirror::apply`] is pure: it updates the state and returns the [`Reaction`]s a 1.12.1 client
//! owes the server for that event (mover claim, teleport/worldport/speed/mode acks, name queries).
//! The session actor ([`crate::session`]) sends them; tests feed canned packets straight in.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use benilla_protocol::messages::{GroupMemberEntry, JumpInfo, MoveMode, SpeedKind};
use benilla_protocol::{Character, EntityKind, ObjectFields, SessionEvent};

use crate::path::{self, Pos};

/// The 1.12.1 base run speed (yd/s), used until the server's create block or a forced speed
/// change says otherwise.
pub const DEFAULT_RUN_SPEED: f32 = 7.0;

/// The most chat lines the mirror keeps; older lines are dropped first.
const CHAT_HISTORY: usize = 2048;

/// A server-driven path a unit is walking, interpolated by time.
#[derive(Debug, Clone)]
pub struct Spline {
    /// Start to end, travel order.
    pub points: Vec<Pos>,
    pub duration: Duration,
    /// When the unit was at `points[0]` (already shifted back by any time ridden before create).
    pub started: Instant,
}

impl Spline {
    /// Where the unit is at `now`: by arc length, time-uniform, clamped to the end.
    pub fn position_at(&self, now: Instant) -> Pos {
        if self.duration.is_zero() {
            return self.points.last().copied().unwrap_or([0.0; 3]);
        }
        let t =
            now.saturating_duration_since(self.started).as_secs_f32() / self.duration.as_secs_f32();
        path::along_fraction(&self.points, t)
    }
}

/// Another unit or player in view.
#[derive(Debug, Clone)]
pub struct MirrorUnit {
    pub guid: u64,
    pub kind: EntityKind,
    /// The creature template (`OBJECT_FIELD_ENTRY`); players carry none worth reading.
    pub entry: Option<u32>,
    /// From the name query (players) or the creature query (creatures); `None` until answered.
    pub name: Option<String>,
    /// Last authoritative position; [`Self::position`] adds the spline in progress.
    pub last_position: Pos,
    pub orientation: f32,
    pub spline: Option<Spline>,
    /// The full descriptor as last merged.
    pub fields: ObjectFields,
}

impl MirrorUnit {
    /// The unit's position at `now`, following a server spline in progress.
    pub fn position(&self, now: Instant) -> Pos {
        self.spline
            .as_ref()
            .map_or(self.last_position, |spline| spline.position_at(now))
    }

    pub fn is_player(&self) -> bool {
        self.kind == EntityKind::Player
    }

    pub fn health(&self) -> Option<u32> {
        self.fields.unit_health()
    }

    pub fn max_health(&self) -> Option<u32> {
        self.fields.unit_max_health()
    }

    pub fn level(&self) -> Option<u32> {
        self.fields.unit_level()
    }

    /// `UNIT_FIELD_TARGET`: who this unit has selected or is attacking.
    pub fn target(&self) -> Option<u64> {
        self.fields.unit_target()
    }
}

/// A name-query answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerName {
    pub name: String,
    pub race: u32,
    pub class: u32,
}

/// One received chat line.
#[derive(Debug, Clone)]
pub struct ChatLine {
    /// The `CHAT_MSG_*` type byte (`messages::CHAT_MSG_SYSTEM`, `CHAT_MSG_WHISPER`, …).
    pub chat_type: u8,
    pub sender_guid: u64,
    /// The inline name of monster shapes; players resolve through [`Mirror::player_names`].
    pub sender_name: Option<String>,
    pub channel: Option<String>,
    pub text: String,
    pub received: Instant,
}

/// One emote another unit played where we could see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteSeen {
    pub guid: u64,
    /// `SMSG_TEXT_EMOTE`: the `TEXTEMOTE_*` id (`/wave` 101, `/hello` 55, …).
    pub text_emote: Option<u32>,
    /// `SMSG_EMOTE`: the `Emotes.dbc` animation id (`EMOTE_ONESHOT_TALK` 1, …).
    pub anim: Option<u32>,
    /// Who a text emote was aimed at (empty when at nobody).
    pub target_name: String,
    pub received: Instant,
}

/// The most emotes the mirror keeps; older ones are dropped first.
const EMOTE_HISTORY: usize = 4096;

/// `SMSG_CHANNEL_NOTIFY` notices: we joined / left a channel. upstream: Channel.h `ChatNotify`.
const CHAT_YOU_JOINED_NOTICE: u8 = 0x02;
const CHAT_YOU_LEFT_NOTICE: u8 = 0x03;

/// One group member as the roster lists them (our own row excluded, as on the wire).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    pub guid: u64,
    pub name: String,
    pub online: bool,
}

impl From<&GroupMemberEntry> for GroupMember {
    fn from(entry: &GroupMemberEntry) -> Self {
        Self {
            guid: entry.guid,
            name: entry.name.clone(),
            online: entry.listed_online(),
        }
    }
}

/// The group we are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRoster {
    /// 0 party, 1 raid.
    pub group_type: u8,
    pub leader: u64,
    pub members: Vec<GroupMember>,
}

impl GroupRoster {
    /// Whether a member of that name (case-insensitive) is listed.
    pub fn has_member(&self, name: &str) -> bool {
        self.members
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(name))
    }
}

/// A group command's verdict (`SMSG_PARTY_COMMAND_RESULT`); `result` 0 is success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyResult {
    pub operation: u32,
    pub member: String,
    pub result: u32,
    pub received: Instant,
}

/// What the client owes the server in answer to an event.
#[derive(Debug, Clone, PartialEq)]
pub enum Reaction {
    /// Our own body was created: claim it as the active mover (`CMSG_SET_ACTIVE_MOVER`).
    ClaimMover(u64),
    /// `SMSG_NEW_WORLD` needs `MSG_MOVE_WORLDPORT_ACK` before the object stream resumes.
    WorldportAck,
    /// A same-map teleport needs `MSG_MOVE_TELEPORT_ACK`.
    TeleportAck { guid: u64, counter: u32 },
    /// A forced speed change needs its `CMSG_FORCE_*_SPEED_CHANGE_ACK`.
    SpeedAck {
        kind: SpeedKind,
        guid: u64,
        counter: u32,
        speed: f32,
    },
    /// A granted root / water walk / feather fall / hover needs its ack.
    MoveModeAck {
        guid: u64,
        counter: u32,
        mode: MoveMode,
        apply: bool,
    },
    /// A knockback needs `CMSG_MOVE_KNOCK_BACK_ACK`, then the landing.
    KnockBackAck {
        guid: u64,
        counter: u32,
        launch: JumpInfo,
    },
    /// A triggered cinematic is owed `CMSG_COMPLETE_CINEMATIC` (no camera here to watch it).
    CompleteCinematic,
    /// An unknown player guid: `CMSG_NAME_QUERY`.
    NameQuery(u64),
    /// An unknown creature template: `CMSG_CREATURE_QUERY`.
    CreatureQuery { entry: u32, guid: u64 },
    /// A server spline moves our own body: `CMSG_MOVE_SPLINE_DONE` at its end, `after` from now.
    SplineDone {
        spline_id: u32,
        end: Pos,
        after: Duration,
    },
}

/// One headless player's view of the world.
#[derive(Debug, Clone)]
pub struct Mirror {
    pub self_guid: u64,
    pub self_name: String,
    pub race: u8,
    pub class: u8,
    /// Our own descriptor (health, level, target …), merged like any unit's.
    pub self_fields: ObjectFields,
    pub map_id: u32,
    /// Our body exists in the world: set by its create, cleared by a worldport and a logout.
    pub in_world: bool,
    pub position: Pos,
    pub orientation: f32,
    pub run_speed: f32,
    /// Teleports and worldports seen so far, so a caller can wait for "the next one".
    pub teleports: u32,
    pub units: HashMap<u64, MirrorUnit>,
    pub player_names: HashMap<u64, PlayerName>,
    pub creature_names: HashMap<u32, String>,
    /// Creature elite rank (`0` normal, `1` elite, `2` rare elite, `3` boss, `4` rare) by template
    /// entry, from the creature query.
    pub creature_ranks: HashMap<u32, u32>,
    queried_players: HashSet<u64>,
    queried_entries: HashSet<u32>,
    pub group: Option<GroupRoster>,
    /// The inviter's name while an invite waits for an answer.
    pub pending_invite: Option<String>,
    /// Who is summoning us while a summon (`SMSG_SUMMON_REQUEST`) waits for an answer.
    pub pending_summon: Option<u64>,
    /// Summon offers received so far.
    pub summons_offered: u32,
    /// The last meeting-stone queue state (`SMSG_MEETINGSTONE_SETQUEUE`): area and status.
    pub meeting_stone_queue: Option<(u32, u8)>,
    pub party_results: Vec<PartyResult>,
    /// Names whose invite was declined.
    pub declined: Vec<String>,
    pub chat: Vec<ChatLine>,
    /// Lines dropped off the front of [`Self::chat`], so a cursor stays meaningful.
    pub chat_dropped: usize,
    /// Emotes other units played in view (`SMSG_TEXT_EMOTE` / `SMSG_EMOTE`), oldest first.
    pub emotes: Vec<EmoteSeen>,
    /// The channels the server confirmed we joined (`SMSG_CHANNEL_NOTIFY` `CHAT_YOU_JOINED_NOTICE`).
    pub joined_channels: HashSet<String>,
    /// UI-error style notices: `SMSG_NOTIFICATION`, area-trigger refusals, whisper targets not
    /// found.
    pub notices: Vec<String>,
    /// What we have selected (`CMSG_SET_SELECTION`, set by the session when it sends one).
    pub own_target: Option<u64>,
    /// Who our melee auto-attack is swinging at (`SMSG_ATTACKSTART`/`STOP` naming us).
    pub attacking: Option<u64>,
    /// The last `SMSG_LOGOUT_RESPONSE` reason (0 accepted).
    pub logout_response: Option<u32>,
    pub logged_out: bool,
    /// The world refused our character (`SMSG_CHARACTER_LOGIN_FAILED`).
    pub login_failed: Option<u8>,
    /// The session ended (socket closed / server dropped us), with the reason.
    pub ended: Option<String>,
}

impl Mirror {
    /// A mirror for `character`, before its world entry.
    pub fn new(character: &Character) -> Self {
        let mut player_names = HashMap::new();
        player_names.insert(
            character.guid,
            PlayerName {
                name: character.name.clone(),
                race: u32::from(character.race),
                class: u32::from(character.class),
            },
        );
        Self {
            self_guid: character.guid,
            self_name: character.name.clone(),
            race: character.race,
            class: character.class,
            self_fields: ObjectFields::default(),
            map_id: character.map,
            in_world: false,
            position: [
                character.position.x,
                character.position.y,
                character.position.z,
            ],
            orientation: 0.0,
            run_speed: DEFAULT_RUN_SPEED,
            teleports: 0,
            units: HashMap::new(),
            player_names,
            creature_names: HashMap::new(),
            creature_ranks: HashMap::new(),
            queried_players: HashSet::new(),
            queried_entries: HashSet::new(),
            group: None,
            pending_invite: None,
            pending_summon: None,
            summons_offered: 0,
            meeting_stone_queue: None,
            party_results: Vec::new(),
            declined: Vec::new(),
            chat: Vec::new(),
            chat_dropped: 0,
            emotes: Vec::new(),
            joined_channels: HashSet::new(),
            notices: Vec::new(),
            own_target: None,
            attacking: None,
            logout_response: None,
            logged_out: false,
            login_failed: None,
            ended: None,
        }
    }

    /// The first unit in view with this name (case-insensitive).
    pub fn unit_named(&self, name: &str) -> Option<&MirrorUnit> {
        self.units.values().find(|unit| {
            unit.name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
    }

    /// A player's name: ours, a name-query answer, or `None`.
    pub fn name_of(&self, guid: u64) -> Option<&str> {
        self.player_names.get(&guid).map(|p| p.name.as_str())
    }

    /// Keep `emote`, dropping the oldest past [`EMOTE_HISTORY`].
    fn push_emote(&mut self, emote: EmoteSeen) {
        self.emotes.push(emote);
        if self.emotes.len() > EMOTE_HISTORY {
            let excess = self.emotes.len() - EMOTE_HISTORY;
            self.emotes.drain(..excess);
        }
    }

    /// The speaker of a chat line, resolved through the name cache where the line carries none.
    pub fn speaker(&self, line: &ChatLine) -> Option<String> {
        line.sender_name
            .clone()
            .or_else(|| self.name_of(line.sender_guid).map(str::to_owned))
    }

    /// A cursor past every chat line received so far, for "lines after this point" waits.
    pub fn chat_cursor(&self) -> usize {
        self.chat_dropped + self.chat.len()
    }

    /// Chat lines received after `cursor` (see [`Self::chat_cursor`]).
    pub fn chat_since(&self, cursor: usize) -> &[ChatLine] {
        let skip = cursor
            .saturating_sub(self.chat_dropped)
            .min(self.chat.len());
        self.chat.get(skip..).unwrap_or_default()
    }

    /// Fold one event into the mirror at time `now`, returning what the client owes the server.
    pub fn apply(&mut self, event: SessionEvent, now: Instant) -> Vec<Reaction> {
        let mut owed = Vec::new();
        match event {
            SessionEvent::ObjectCreate {
                guid,
                kind,
                position,
                orientation,
                speeds,
                spline,
                fields,
                ..
            } => {
                if guid == self.self_guid {
                    self.position = position;
                    self.orientation = orientation;
                    if let Some(speeds) = speeds {
                        self.run_speed = speeds.run;
                    }
                    self.self_fields = fields;
                    self.in_world = true;
                    owed.push(Reaction::ClaimMover(guid));
                } else if matches!(kind, EntityKind::Player | EntityKind::Unit) {
                    let entry = (kind == EntityKind::Unit)
                        .then(|| fields.object_entry())
                        .flatten();
                    let name = match kind {
                        EntityKind::Player => self.name_of(guid).map(str::to_owned),
                        _ => entry.and_then(|id| self.creature_names.get(&id).cloned()),
                    };
                    if name.is_none() {
                        owed.extend(self.query_for(guid, kind, entry));
                    }
                    let spline = spline.filter(|s| s.path.len() >= 2).map(|s| Spline {
                        started: now
                            .checked_sub(Duration::from_millis(u64::from(s.time_passed_ms)))
                            .unwrap_or(now),
                        duration: Duration::from_millis(u64::from(s.duration_ms)),
                        points: s.path,
                    });
                    self.units.insert(
                        guid,
                        MirrorUnit {
                            guid,
                            kind,
                            entry,
                            name,
                            last_position: position,
                            orientation,
                            spline,
                            fields,
                        },
                    );
                }
            }
            SessionEvent::ObjectValues { guid, fields } => {
                if guid == self.self_guid {
                    self.self_fields.merge(fields);
                } else if let Some(unit) = self.units.get_mut(&guid) {
                    unit.fields.merge(fields);
                }
            }
            SessionEvent::ObjectMove {
                guid,
                position,
                orientation,
            }
            | SessionEvent::UnitMove {
                guid,
                position,
                orientation,
                ..
            } => self.place(guid, position, orientation),
            SessionEvent::MonsterMove {
                guid,
                transport,
                start,
                spline_id,
                path,
                stop,
                duration_ms,
                ..
            } => {
                let end = path.last().copied().unwrap_or(start);
                let duration = Duration::from_millis(u64::from(duration_ms));
                if guid == self.self_guid {
                    if !stop && !path.is_empty() && transport.is_none() {
                        // The server walks our body (a charge, a scripted move); the client
                        // reports the arrival.
                        owed.push(Reaction::SplineDone {
                            spline_id,
                            end,
                            after: duration,
                        });
                        self.position = end;
                    } else {
                        self.position = start;
                    }
                } else if let Some(unit) = self.units.get_mut(&guid) {
                    if stop || path.is_empty() || transport.is_some() {
                        unit.last_position = if transport.is_some() {
                            unit.position(now)
                        } else {
                            start
                        };
                        unit.spline = None;
                    } else {
                        let mut points = Vec::with_capacity(path.len() + 1);
                        points.push(start);
                        points.extend(path);
                        unit.last_position = end;
                        unit.spline = Some(Spline {
                            points,
                            duration,
                            started: now,
                        });
                    }
                }
            }
            SessionEvent::ObjectsRemoved(guids) => {
                for guid in guids {
                    self.units.remove(&guid);
                }
            }
            SessionEvent::ObjectDestroyed(guid) => {
                self.units.remove(&guid);
            }
            SessionEvent::Teleport {
                guid,
                counter,
                position,
                orientation,
            } => {
                if guid == self.self_guid {
                    self.position = position;
                    self.orientation = orientation;
                    self.teleports += 1;
                }
                owed.push(Reaction::TeleportAck { guid, counter });
            }
            SessionEvent::Worldport {
                map_id,
                position,
                orientation,
                needs_ack,
            } => {
                // A worldport purges the streamed world; our body is created afresh after it.
                self.map_id = map_id;
                self.position = position;
                self.orientation = orientation;
                self.units.clear();
                self.in_world = false;
                if needs_ack {
                    self.teleports += 1;
                    owed.push(Reaction::WorldportAck);
                }
            }
            SessionEvent::ForceSpeedChange {
                guid,
                kind,
                counter,
                speed,
            } => {
                if guid == self.self_guid && kind == SpeedKind::Run {
                    self.run_speed = speed;
                }
                owed.push(Reaction::SpeedAck {
                    kind,
                    guid,
                    counter,
                    speed,
                });
            }
            SessionEvent::MoveMode {
                guid,
                counter,
                mode,
                apply,
            } => owed.push(Reaction::MoveModeAck {
                guid,
                counter,
                mode,
                apply,
            }),
            SessionEvent::KnockBack {
                guid,
                counter,
                launch,
            } => owed.push(Reaction::KnockBackAck {
                guid,
                counter,
                launch,
            }),
            SessionEvent::CinematicTriggered { .. } => owed.push(Reaction::CompleteCinematic),
            SessionEvent::PlayerName {
                guid,
                name,
                race,
                class,
                ..
            } => {
                if !name.is_empty() {
                    if let Some(unit) = self.units.get_mut(&guid) {
                        unit.name = Some(name.clone());
                    }
                    self.player_names
                        .insert(guid, PlayerName { name, race, class });
                }
            }
            SessionEvent::CreatureName {
                entry,
                name: Some(name),
                rank,
                ..
            } => {
                self.creature_ranks.insert(entry, rank);
                for unit in self.units.values_mut() {
                    if unit.entry == Some(entry) {
                        unit.name = Some(name.clone());
                    }
                }
                self.creature_names.insert(entry, name);
            }
            SessionEvent::Chat(message) => {
                if message.sender_name.is_none()
                    && message.sender_guid != 0
                    && benilla_protocol::guid::is_player(message.sender_guid)
                    && !self.player_names.contains_key(&message.sender_guid)
                    && self.queried_players.insert(message.sender_guid)
                {
                    owed.push(Reaction::NameQuery(message.sender_guid));
                }
                self.chat.push(ChatLine {
                    chat_type: message.chat_type,
                    sender_guid: message.sender_guid,
                    sender_name: message.sender_name,
                    channel: message.channel,
                    text: message.text,
                    received: now,
                });
                if self.chat.len() > CHAT_HISTORY {
                    let excess = self.chat.len() - CHAT_HISTORY;
                    self.chat.drain(..excess);
                    self.chat_dropped += excess;
                }
            }
            SessionEvent::TextEmote {
                guid,
                text_emote,
                target_name,
            } => self.push_emote(EmoteSeen {
                guid,
                text_emote: Some(text_emote),
                anim: None,
                target_name,
                received: now,
            }),
            SessionEvent::Emote { guid, emote_id } => self.push_emote(EmoteSeen {
                guid,
                text_emote: None,
                anim: Some(emote_id),
                target_name: String::new(),
                received: now,
            }),
            SessionEvent::ChannelNotify {
                notice, channel, ..
            } => match notice {
                CHAT_YOU_JOINED_NOTICE => {
                    self.joined_channels.insert(channel);
                }
                CHAT_YOU_LEFT_NOTICE => {
                    self.joined_channels.remove(&channel);
                }
                _ => {}
            },
            SessionEvent::ChatPlayerNotFound { name } => {
                self.notices
                    .push(format!("no player named {name} is online"));
            }
            SessionEvent::Notification { text } | SessionEvent::AreaTriggerMessage { text } => {
                self.notices.push(text);
            }
            SessionEvent::GroupInvite { inviter } => self.pending_invite = Some(inviter),
            SessionEvent::MeetingStoneSetQueue { area, status } => {
                self.meeting_stone_queue = Some((area, status));
            }
            SessionEvent::SummonRequest { summoner, .. } => {
                self.pending_summon = Some(summoner);
                self.summons_offered += 1;
            }
            SessionEvent::GroupDecline { name } => self.declined.push(name),
            SessionEvent::GroupList {
                group_type,
                members,
                leader,
                ..
            } => {
                self.pending_invite = None;
                self.group = (!members.is_empty()).then(|| GroupRoster {
                    group_type,
                    leader,
                    members: members.iter().map(GroupMember::from).collect(),
                });
            }
            SessionEvent::GroupUninvited | SessionEvent::GroupDestroyed => self.group = None,
            SessionEvent::PartyCommandResult {
                operation,
                member,
                result,
            } => self.party_results.push(PartyResult {
                operation,
                member,
                result,
                received: now,
            }),
            SessionEvent::AttackStart { attacker, victim } => {
                if attacker == self.self_guid {
                    self.attacking = Some(victim);
                }
            }
            SessionEvent::AttackStop { attacker, .. } => {
                if attacker == self.self_guid {
                    self.attacking = None;
                }
            }
            SessionEvent::LogoutResponse { reason, .. } => self.logout_response = Some(reason),
            SessionEvent::LoggedOut => {
                self.logged_out = true;
                self.in_world = false;
            }
            SessionEvent::CharacterLoginFailed { result } => self.login_failed = Some(result),
            SessionEvent::Disconnected { reason, .. } => self.ended = Some(reason),
            _ => {}
        }
        owed
    }

    /// A name or creature query for a unit we cannot name yet, once per guid / entry.
    fn query_for(&mut self, guid: u64, kind: EntityKind, entry: Option<u32>) -> Option<Reaction> {
        match (kind, entry) {
            (EntityKind::Player, _) => self
                .queried_players
                .insert(guid)
                .then_some(Reaction::NameQuery(guid)),
            (_, Some(entry)) => self
                .queried_entries
                .insert(entry)
                .then_some(Reaction::CreatureQuery { entry, guid }),
            _ => None,
        }
    }

    /// An authoritative pose for `guid`: ours or a unit's, ending any spline it rode.
    fn place(&mut self, guid: u64, position: Pos, orientation: f32) {
        if guid == self.self_guid {
            self.position = position;
            self.orientation = orientation;
        } else if let Some(unit) = self.units.get_mut(&guid) {
            unit.last_position = position;
            unit.orientation = orientation;
            unit.spline = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use benilla_protocol::messages::{self, opcode};
    use benilla_protocol::wire::Vector3d;
    use benilla_protocol::{MoveSpeeds, ServerPacket, decode};

    use super::*;

    const ME: u64 = 0x10;
    const BOT: u64 = 0x22;
    // 1.12.1 descriptor indices (UpdateFields_1_12_1.h): UNIT_FIELD_TARGET, HEALTH, MAXHEALTH.
    const UNIT_FIELD_TARGET: u16 = 16;
    const UNIT_FIELD_HEALTH: u16 = 22;
    const UNIT_FIELD_MAXHEALTH: u16 = 28;
    const OBJECT_FIELD_ENTRY: u16 = 3;

    fn character() -> Character {
        Character {
            guid: ME,
            name: "Fakehuman".to_owned(),
            race: 1,
            class: 1,
            gender: 0,
            skin: 0,
            face: 0,
            hair_style: 0,
            hair_color: 0,
            facial_hair: 0,
            level: 1,
            new_character: false,
            zone: 12,
            map: 0,
            position: Vector3d {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            flags: 0,
            equipment: Default::default(),
            pet_display_id: 0,
            pet_level: 0,
            pet_family: 0,
        }
    }

    fn create(guid: u64, kind: EntityKind, position: Pos, fields: ObjectFields) -> SessionEvent {
        SessionEvent::ObjectCreate {
            guid,
            kind,
            display_id: None,
            position,
            orientation: 0.0,
            scale: 1.0,
            speeds: None,
            mover: None,
            transport_progress: None,
            transport: None,
            spline: None,
            fields,
        }
    }

    /// Parse a server packet body exactly as the reader thread does and fold every event in.
    fn feed(mirror: &mut Mirror, op: u16, body: &[u8], now: Instant) -> Vec<Reaction> {
        let packet: ServerPacket = messages::parse_server(op, body).expect("canned packet parses");
        decode(packet)
            .into_iter()
            .flat_map(|event| mirror.apply(event, now))
            .collect()
    }

    fn cstr(s: &str) -> Vec<u8> {
        let mut out = s.as_bytes().to_vec();
        out.push(0);
        out
    }

    #[test]
    fn our_own_create_enters_the_world_and_claims_the_mover() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        assert!(!mirror.in_world);
        let mut event = create(
            ME,
            EntityKind::Player,
            [10.0, 20.0, 30.0],
            ObjectFields::default(),
        );
        if let SessionEvent::ObjectCreate { speeds, .. } = &mut event {
            *speeds = Some(MoveSpeeds {
                walk: 2.5,
                run: 9.0,
                run_back: 4.5,
                swim: 4.7,
                swim_back: 2.5,
                turn_rate: 3.0,
            });
        }
        let owed = mirror.apply(event, now);
        assert_eq!(owed, vec![Reaction::ClaimMover(ME)]);
        assert!(mirror.in_world);
        assert_eq!(mirror.position, [10.0, 20.0, 30.0]);
        assert!((mirror.run_speed - 9.0).abs() < f32::EPSILON);
        assert!(
            mirror.units.is_empty(),
            "our own body is not a 'unit in view'"
        );
    }

    #[test]
    fn a_player_create_asks_its_name_once_and_the_answer_names_it() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        let fields = ObjectFields::from_pairs(&[
            (UNIT_FIELD_HEALTH, 80),
            (UNIT_FIELD_MAXHEALTH, 100),
            (UNIT_FIELD_TARGET, ME as u32),
        ]);
        let owed = mirror.apply(
            create(BOT, EntityKind::Player, [5.0, 5.0, 0.0], fields),
            now,
        );
        assert_eq!(owed, vec![Reaction::NameQuery(BOT)]);
        // A re-create (out of range and back) does not re-ask.
        let again = mirror.apply(
            create(
                BOT,
                EntityKind::Player,
                [5.0, 5.0, 0.0],
                ObjectFields::default(),
            ),
            now,
        );
        assert!(again.is_empty());
        mirror.apply(
            create(
                BOT,
                EntityKind::Player,
                [5.0, 5.0, 0.0],
                ObjectFields::from_pairs(&[
                    (UNIT_FIELD_HEALTH, 80),
                    (UNIT_FIELD_MAXHEALTH, 100),
                    (UNIT_FIELD_TARGET, ME as u32),
                ]),
            ),
            now,
        );
        mirror.apply(
            SessionEvent::PlayerName {
                guid: BOT,
                name: "Botty".to_owned(),
                race: 3,
                gender: 0,
                class: 2,
            },
            now,
        );
        let bot = mirror.unit_named("botty").expect("named after the answer");
        assert_eq!(bot.health(), Some(80));
        assert_eq!(bot.max_health(), Some(100));
        assert_eq!(bot.target(), Some(ME));
        assert_eq!(mirror.name_of(BOT), Some("Botty"));
    }

    #[test]
    fn a_creature_create_asks_its_template_once_per_entry() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        let fields = || ObjectFields::from_pairs(&[(OBJECT_FIELD_ENTRY, 299)]);
        let creature_guid = 0xF130_0000_0000_0042;
        let owed = mirror.apply(
            create(creature_guid, EntityKind::Unit, [0.0; 3], fields()),
            now,
        );
        assert_eq!(
            owed,
            vec![Reaction::CreatureQuery {
                entry: 299,
                guid: creature_guid
            }]
        );
        let other = mirror.apply(
            create(creature_guid + 1, EntityKind::Unit, [0.0; 3], fields()),
            now,
        );
        assert!(other.is_empty(), "one query per template entry");
    }

    #[test]
    fn a_monster_move_is_interpolated_until_its_end() {
        let start = Instant::now();
        let mut mirror = Mirror::new(&character());
        mirror.apply(
            create(BOT, EntityKind::Player, [0.0; 3], ObjectFields::default()),
            start,
        );
        mirror.apply(
            SessionEvent::MonsterMove {
                guid: BOT,
                transport: None,
                start: [0.0, 0.0, 0.0],
                spline_id: 7,
                path: vec![[20.0, 0.0, 0.0]],
                facing: benilla_protocol::MonsterMoveFacing::None,
                stop: false,
                duration_ms: 2000,
                flying: false,
                run_mode: true,
            },
            start,
        );
        let bot = mirror.units.get(&BOT).expect("bot in view");
        let mid = bot.position(start + Duration::from_millis(1000));
        assert!((mid[0] - 10.0).abs() < 1e-3, "{mid:?}");
        let end = bot.position(start + Duration::from_secs(10));
        assert!((end[0] - 20.0).abs() < 1e-3, "{end:?}");
    }

    #[test]
    fn a_relayed_heartbeat_moves_the_unit_round_trip() {
        // What our own client encodes for MSG_MOVE_HEARTBEAT, relayed by the server behind the
        // mover's packed guid, must decode back to the same pose in another client's mirror.
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        mirror.apply(
            create(BOT, EntityKind::Player, [0.0; 3], ObjectFields::default()),
            now,
        );
        let info = messages::MovementInfo {
            flags: 0x1,
            timestamp: 1234,
            position: Vector3d {
                x: -8949.95,
                y: -132.493,
                z: 83.5312,
            },
            orientation: 1.5,
            transport: None,
            pitch: 0.0,
            fall_time: 0,
            jump: None,
        };
        let mut relay = Vec::new();
        benilla_protocol::wire::write_packed_guid(BOT, &mut relay).expect("in-memory write");
        relay.extend_from_slice(&messages::movement(&info));
        feed(&mut mirror, opcode::MSG_MOVE_HEARTBEAT, &relay, now);
        let bot = mirror.units.get(&BOT).expect("bot in view");
        let pos = bot.position(now);
        assert!(
            path::distance_3d(pos, [-8949.95, -132.493, 83.5312]) < 1e-3,
            "{pos:?}"
        );
        assert!((bot.orientation - 1.5).abs() < 1e-6);
    }

    #[test]
    fn a_teleport_packet_moves_us_and_owes_the_ack() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        // MSG_MOVE_TELEPORT_ACK: packed guid, counter, then a MovementInfo.
        let mut body = Vec::new();
        benilla_protocol::wire::write_packed_guid(ME, &mut body).expect("in-memory write");
        body.extend_from_slice(&5u32.to_le_bytes());
        body.extend_from_slice(&messages::movement(&messages::MovementInfo {
            flags: 0,
            timestamp: 1,
            position: Vector3d {
                x: 100.0,
                y: 200.0,
                z: 50.0,
            },
            orientation: 0.25,
            transport: None,
            pitch: 0.0,
            fall_time: 0,
            jump: None,
        }));
        let owed = feed(&mut mirror, opcode::MSG_MOVE_TELEPORT_ACK, &body, now);
        assert_eq!(
            owed,
            vec![Reaction::TeleportAck {
                guid: ME,
                counter: 5
            }]
        );
        assert_eq!(mirror.position, [100.0, 200.0, 50.0]);
        assert_eq!(mirror.teleports, 1);
    }

    #[test]
    fn invite_then_roster_from_canned_packets() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        feed(&mut mirror, opcode::SMSG_GROUP_INVITE, &cstr("Leader"), now);
        assert_eq!(mirror.pending_invite.as_deref(), Some("Leader"));

        // SMSG_GROUP_LIST: type, own flags, count, rows (name, guid, status, flags), leader, loot.
        let mut body = vec![0u8, 0u8];
        body.extend_from_slice(&2u32.to_le_bytes());
        for (name, guid) in [("Leader", 0x30u64), ("Botty", BOT)] {
            body.extend_from_slice(&cstr(name));
            body.extend_from_slice(&guid.to_le_bytes());
            body.push(messages::member_status::ONLINE);
            body.push(0);
        }
        body.extend_from_slice(&0x30u64.to_le_bytes());
        body.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0]);
        feed(&mut mirror, opcode::SMSG_GROUP_LIST, &body, now);
        let group = mirror.group.as_ref().expect("in a group");
        assert_eq!(group.leader, 0x30);
        assert!(group.has_member("botty"));
        assert!(group.members.iter().all(|m| m.online));
        assert!(
            mirror.pending_invite.is_none(),
            "the roster answers the invite"
        );

        feed(&mut mirror, opcode::SMSG_GROUP_DESTROYED, &[], now);
        assert!(mirror.group.is_none());
    }

    #[test]
    fn a_whisper_is_kept_and_its_unknown_sender_is_queried() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        // SMSG_MESSAGECHAT, whisper shape: type, language, sender guid, len, text, tag.
        let mut body = vec![messages::CHAT_MSG_WHISPER];
        body.extend_from_slice(&7u32.to_le_bytes());
        body.extend_from_slice(&BOT.to_le_bytes());
        let text = cstr("following you");
        body.extend_from_slice(&u32::try_from(text.len()).expect("short").to_le_bytes());
        body.extend_from_slice(&text);
        body.push(0);
        let cursor = mirror.chat_cursor();
        let owed = feed(&mut mirror, opcode::SMSG_MESSAGECHAT, &body, now);
        assert_eq!(owed, vec![Reaction::NameQuery(BOT)]);
        let lines = mirror.chat_since(cursor);
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines.first().map(|l| l.text.as_str()),
            Some("following you")
        );
        assert_eq!(
            lines.first().map(|l| l.chat_type),
            Some(messages::CHAT_MSG_WHISPER)
        );
    }

    #[test]
    fn a_worldport_purges_the_world_and_owes_the_ack() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        mirror.apply(
            create(ME, EntityKind::Player, [0.0; 3], ObjectFields::default()),
            now,
        );
        mirror.apply(
            create(BOT, EntityKind::Player, [0.0; 3], ObjectFields::default()),
            now,
        );
        let owed = mirror.apply(
            SessionEvent::Worldport {
                map_id: 1,
                position: [1.0, 2.0, 3.0],
                orientation: 0.0,
                needs_ack: true,
            },
            now,
        );
        assert_eq!(owed, vec![Reaction::WorldportAck]);
        assert!(
            !mirror.in_world,
            "out of the world until our body is re-created"
        );
        assert!(mirror.units.is_empty());
        assert_eq!(mirror.map_id, 1);
    }

    #[test]
    fn a_forced_run_speed_change_is_adopted_and_acked() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        let owed = mirror.apply(
            SessionEvent::ForceSpeedChange {
                guid: ME,
                kind: SpeedKind::Run,
                counter: 3,
                speed: 10.5,
            },
            now,
        );
        assert_eq!(
            owed,
            vec![Reaction::SpeedAck {
                kind: SpeedKind::Run,
                guid: ME,
                counter: 3,
                speed: 10.5
            }]
        );
        assert!((mirror.run_speed - 10.5).abs() < f32::EPSILON);
    }

    #[test]
    fn chat_history_is_bounded_and_cursors_survive_the_trim() {
        let now = Instant::now();
        let mut mirror = Mirror::new(&character());
        let line = |text: &str| {
            SessionEvent::Chat(messages::ChatMessage {
                chat_type: messages::CHAT_MSG_SYSTEM,
                language: 0,
                sender_guid: 0,
                target_guid: 0,
                sender_name: None,
                channel: None,
                text: text.to_owned(),
                chat_tag: 0,
            })
        };
        for i in 0..CHAT_HISTORY {
            mirror.apply(line(&i.to_string()), now);
        }
        let cursor = mirror.chat_cursor();
        mirror.apply(line("newest"), now);
        assert_eq!(mirror.chat.len(), CHAT_HISTORY);
        assert_eq!(mirror.chat_dropped, 1);
        let since = mirror.chat_since(cursor);
        assert_eq!(since.len(), 1);
        assert_eq!(since.first().map(|l| l.text.as_str()), Some("newest"));
    }
}
