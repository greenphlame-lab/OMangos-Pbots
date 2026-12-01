//! [`Human`]: the async scenario API over one headless player.
//!
//! Every verb is a real client send (`CMSG_*` / `MSG_MOVE_*` as the 1.12.1 client writes it);
//! every wait reads the [`Mirror`] the session keeps from what the server sent this player.

use std::time::Duration;

use benilla_protocol::messages;
use tokio::sync::{oneshot, watch};

use crate::character::CharSpec;
use crate::error::HumanError;
use crate::mirror::{ChatLine, Mirror};
use crate::path::{self, Pos};
use crate::session::{self, CharacterChoice, Command, Created, ServerConfig, SessionHandle, Verb};

/// How long [`Human::login`] waits for our body to appear in the world.
const ENTER_WORLD_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a GM teleport may take to land (a cross-map one loads a map server-side).
const TELEPORT_TIMEOUT: Duration = Duration::from_secs(30);
/// A logout is instant for a GM or a resting character and 20 s otherwise.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(45);
/// How close a GM teleport must land to the asked spot to count as arrived (the server grounds
/// the z).
const TELEPORT_TOLERANCE: f32 = 5.0;

/// One headless player in the world.
pub struct Human {
    name: String,
    guid: u64,
    session: SessionHandle,
}

impl Human {
    /// Log `account` in and enter the world as its existing character `character`.
    pub async fn login(
        server: &ServerConfig,
        account: &str,
        password: &str,
        character: &str,
    ) -> Result<Self, HumanError> {
        Self::enter(
            server,
            account,
            password,
            CharacterChoice::Existing(character.to_owned()),
        )
        .await
    }

    /// Log in as `spec.name`, creating that character first if the account has none of the name.
    pub async fn login_or_create(
        server: &ServerConfig,
        account: &str,
        password: &str,
        spec: &CharSpec,
    ) -> Result<Self, HumanError> {
        Self::enter(
            server,
            account,
            password,
            CharacterChoice::CreateIfMissing(spec.clone()),
        )
        .await
    }

    /// Create `spec` on the account (at character select, without entering the world).
    pub async fn create_character(
        server: &ServerConfig,
        account: &str,
        password: &str,
        spec: &CharSpec,
    ) -> Result<Created, HumanError> {
        let (server, account, password, spec) = (
            server.clone(),
            account.to_owned(),
            password.to_owned(),
            spec.clone(),
        );
        tokio::task::spawn_blocking(move || {
            session::create_character_blocking(&server, &account, &password, &spec)
        })
        .await
        .map_err(|err| HumanError::Login(format!("the character-create task failed: {err}")))?
    }

    async fn enter(
        server: &ServerConfig,
        account: &str,
        password: &str,
        choice: CharacterChoice,
    ) -> Result<Self, HumanError> {
        let (server, account_owned, password) =
            (server.clone(), account.to_owned(), password.to_owned());
        let entering = tokio::task::spawn_blocking(move || {
            session::enter_world_blocking(&server, &account_owned, &password, &choice)
        })
        .await
        .map_err(|err| HumanError::Login(format!("the login task failed: {err}")))??;
        let human = Self::start(entering).await?;
        tracing::info!(
            account,
            character = %human.name,
            guid = human.guid,
            "entered the world"
        );
        Ok(human)
    }

    /// Run the session of a character whose `CMSG_PLAYER_LOGIN` is sent, until its body is in
    /// the world.
    pub(crate) async fn start(entering: session::Entering) -> Result<Self, HumanError> {
        let (name, guid) = (entering.character.name.clone(), entering.character.guid);
        let human = Self {
            name,
            guid,
            session: session::start(entering)?,
        };
        human
            .wait_for("our body to enter the world", ENTER_WORLD_TIMEOUT, |m| {
                m.in_world || m.login_failed.is_some()
            })
            .await?;
        if let Some(result) = human.view(|m| m.login_failed) {
            return Err(HumanError::Login(format!(
                "the world refused {} (SMSG_CHARACTER_LOGIN_FAILED {result})",
                human.name
            )));
        }
        Ok(human)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn guid(&self) -> u64 {
        self.guid
    }

    /// Read the mirror without cloning it. Do not hold anything borrowed across an await.
    pub fn view<R>(&self, read: impl FnOnce(&Mirror) -> R) -> R {
        read(&self.session.mirror.borrow())
    }

    /// A copy of the whole mirror.
    pub fn snapshot(&self) -> Mirror {
        self.session.mirror.borrow().clone()
    }

    /// Where we stand.
    pub fn position(&self) -> Pos {
        self.view(|m| m.position)
    }

    /// Wait until `predicate` holds on the mirror, failing at `timeout` or when the session ends.
    pub async fn wait_for(
        &self,
        what: &str,
        timeout: Duration,
        mut predicate: impl FnMut(&Mirror) -> bool,
    ) -> Result<(), HumanError> {
        let mut mirror: watch::Receiver<Mirror> = self.session.mirror.clone();
        let waited = tokio::time::timeout(
            timeout,
            mirror.wait_for(|m| m.ended.is_some() || predicate(m)),
        )
        .await;
        match waited {
            Err(_elapsed) => Err(HumanError::Timeout {
                what: what.to_owned(),
                after: timeout,
            }),
            // The actor is gone: the session ended with it.
            Ok(Err(_closed)) => Err(HumanError::SessionEnded(
                "the session actor stopped".to_owned(),
            )),
            Ok(Ok(m)) => match (predicate(&m), &m.ended) {
                (true, _) => Ok(()),
                (false, Some(reason)) => Err(HumanError::SessionEnded(reason.clone())),
                (false, None) => Err(HumanError::SessionEnded(
                    "the mirror stopped updating".to_owned(),
                )),
            },
        }
    }

    /// Wait for a chat line received after `cursor` ([`Mirror::chat_cursor`]) that `predicate`
    /// accepts, and return it.
    pub async fn wait_for_chat(
        &self,
        what: &str,
        cursor: usize,
        timeout: Duration,
        mut predicate: impl FnMut(&ChatLine) -> bool,
    ) -> Result<ChatLine, HumanError> {
        let mut found = None;
        self.wait_for(what, timeout, |m| {
            found = m.chat_since(cursor).iter().find(|l| predicate(l)).cloned();
            found.is_some()
        })
        .await?;
        found.ok_or_else(|| HumanError::Timeout {
            what: what.to_owned(),
            after: timeout,
        })
    }

    async fn send(&self, verb: Verb) -> Result<(), HumanError> {
        let (done, reply) = oneshot::channel();
        self.command(Command::Verb { verb, done }).await?;
        Self::answer(reply).await
    }

    async fn command(&self, command: Command) -> Result<(), HumanError> {
        self.session
            .commands
            .send(command)
            .await
            .map_err(|_closed| HumanError::SessionEnded("the session actor stopped".to_owned()))
    }

    async fn answer<T>(reply: oneshot::Receiver<Result<T, HumanError>>) -> Result<T, HumanError> {
        reply.await.map_err(|_dropped| {
            HumanError::SessionEnded("the session actor stopped mid-command".to_owned())
        })?
    }

    // ---- chat --------------------------------------------------------------------------------

    /// `/say` (`CMSG_MESSAGECHAT`, `CHAT_MSG_SAY`) in our faction tongue.
    pub async fn say(&self, text: &str) -> Result<(), HumanError> {
        let text = text.to_owned();
        self.send(Box::new(move |w, _| w.send_chat(&text))).await
    }

    /// `/yell`.
    pub async fn yell(&self, text: &str) -> Result<(), HumanError> {
        self.chat(messages::CHAT_TYPE_YELL, None, text).await
    }

    /// `/whisper <to> <text>`.
    pub async fn whisper(&self, to: &str, text: &str) -> Result<(), HumanError> {
        self.chat(messages::CHAT_TYPE_WHISPER, Some(to), text).await
    }

    /// Join a chat channel by name (`CMSG_JOIN_CHANNEL`) — `"General - Elwynn Forest"`,
    /// `"Trade - Stormwind City"`, `"LookingForGroup"` — and wait up to `timeout` for the server's
    /// "you joined" notice. A 1.12.1 client joins its zone channels on its own; a headless one must
    /// ask, or it never hears channel chat.
    pub async fn join_channel(&self, name: &str, timeout: Duration) -> Result<(), HumanError> {
        let channel = name.to_owned();
        self.send(Box::new(move |w, _| w.join_channel(&channel, "")))
            .await?;
        let wanted = name.to_owned();
        self.wait_for(&format!("joining channel `{name}`"), timeout, move |m| {
            m.joined_channels.contains(&wanted)
        })
        .await
    }

    /// `/party <text>`.
    pub async fn party(&self, text: &str) -> Result<(), HumanError> {
        self.chat(messages::CHAT_TYPE_PARTY, None, text).await
    }

    async fn chat(&self, chat_type: u32, to: Option<&str>, text: &str) -> Result<(), HumanError> {
        let (to, text) = (to.map(str::to_owned), text.to_owned());
        self.send(Box::new(move |w, _| {
            w.send_message_chat(chat_type, None, to.as_deref(), &text)
        }))
        .await
    }

    /// A GM dot-command, sent as `/say` the way a client types it (the leading `.` is added when
    /// missing).
    pub async fn gm(&self, command: &str) -> Result<(), HumanError> {
        let line = if command.starts_with('.') {
            command.to_owned()
        } else {
            format!(".{command}")
        };
        tracing::info!(player = %self.name, command = %line, "GM command");
        self.say(&line).await
    }

    /// Send a GM command and wait for the first system line after it that `accept` takes,
    /// returning it. A system line `reject` takes instead fails with [`HumanError::Refused`].
    pub async fn gm_expect(
        &self,
        command: &str,
        timeout: Duration,
        mut accept: impl FnMut(&str) -> bool,
        mut reject: impl FnMut(&str) -> bool,
    ) -> Result<String, HumanError> {
        let cursor = self.view(Mirror::chat_cursor);
        self.gm(command).await?;
        let line = self
            .wait_for_chat(&format!("the reply to `{command}`"), cursor, timeout, |l| {
                l.chat_type == messages::CHAT_MSG_SYSTEM && (accept(&l.text) || reject(&l.text))
            })
            .await?;
        if accept(&line.text) {
            Ok(line.text)
        } else {
            Err(HumanError::Refused(format!("`{command}`: {}", line.text)))
        }
    }

    /// `.go xyz <x> <y> <z> <map>` and wait until we land there (a same-map teleport or a
    /// worldport, acked and re-entered).
    pub async fn gm_teleport(&self, to: Pos, map: u32) -> Result<(), HumanError> {
        let before = self.view(|m| m.teleports);
        let [x, y, z] = to;
        self.gm(&format!(".go xyz {x} {y} {z} {map}")).await?;
        self.wait_for(
            &format!("the teleport to ({x:.1}, {y:.1}, {z:.1}) on map {map}"),
            TELEPORT_TIMEOUT,
            |m| {
                m.teleports > before
                    && m.in_world
                    && m.map_id == map
                    && path::distance_2d(m.position, to) <= TELEPORT_TOLERANCE
            },
        )
        .await
    }

    /// `.tele <location>` and wait for the teleport to land.
    pub async fn gm_tele(&self, location: &str) -> Result<(), HumanError> {
        let before = self.view(|m| m.teleports);
        self.gm(&format!(".tele {location}")).await?;
        self.wait_for(
            &format!("the teleport to {location}"),
            TELEPORT_TIMEOUT,
            |m| m.teleports > before && m.in_world,
        )
        .await
    }

    // ---- group --------------------------------------------------------------------------------

    /// `/invite <name>` (`CMSG_GROUP_INVITE`).
    pub async fn invite(&self, name: &str) -> Result<(), HumanError> {
        let name = name.to_owned();
        self.send(Box::new(move |w, _| w.group_invite(&name))).await
    }

    /// Accept the pending invite (`CMSG_GROUP_ACCEPT`).
    pub async fn accept_invite(&self) -> Result<(), HumanError> {
        self.send(Box::new(|w, m| {
            m.pending_invite = None;
            w.group_accept()
        }))
        .await
    }

    /// Decline the pending invite (`CMSG_GROUP_DECLINE`).
    pub async fn decline_invite(&self) -> Result<(), HumanError> {
        self.send(Box::new(|w, m| {
            m.pending_invite = None;
            w.group_decline()
        }))
        .await
    }

    /// Accept the pending summon (`CMSG_SUMMON_RESPONSE` naming the summoner).
    pub async fn accept_summon(&self) -> Result<(), HumanError> {
        self.send(Box::new(|w, m| match m.pending_summon.take() {
            Some(summoner) => w.summon_response(summoner),
            None => Ok(()),
        }))
        .await
    }

    /// Queue at a meeting stone (`CMSG_MEETINGSTONE_JOIN` with the stone's guid).
    pub async fn meeting_stone_join(&self, stone: u64) -> Result<(), HumanError> {
        self.send(Box::new(move |w, _| w.meeting_stone_join(stone)))
            .await
    }

    /// Leave the meeting-stone queue (`CMSG_MEETINGSTONE_LEAVE`).
    pub async fn meeting_stone_leave(&self) -> Result<(), HumanError> {
        self.send(Box::new(|w, _| w.meeting_stone_leave())).await
    }

    /// Leave the group, or disband it as its leader (`CMSG_GROUP_DISBAND`).
    pub async fn leave_group(&self) -> Result<(), HumanError> {
        self.send(Box::new(|w, _| w.group_disband())).await
    }

    // ---- targeting / combat ------------------------------------------------------------------

    /// Select `guid` (`CMSG_SET_SELECTION`).
    pub async fn target(&self, guid: u64) -> Result<(), HumanError> {
        self.send(Box::new(move |w, m| {
            m.own_target = (guid != 0).then_some(guid);
            w.set_selection(guid)
        }))
        .await
    }

    /// Select `guid` and start melee auto-attack on it (`CMSG_SET_SELECTION`, `CMSG_ATTACKSWING`).
    pub async fn attack(&self, guid: u64) -> Result<(), HumanError> {
        self.send(Box::new(move |w, m| {
            m.own_target = Some(guid);
            w.set_selection(guid)?;
            w.attack_swing(guid)
        }))
        .await
    }

    /// Stop melee auto-attack (`CMSG_ATTACKSTOP`).
    pub async fn stop_attack(&self) -> Result<(), HumanError> {
        self.send(Box::new(|w, _| w.attack_stop())).await
    }

    /// Report walking into an `AreaTrigger.dbc` volume (`CMSG_AREATRIGGER`).
    pub async fn enter_area_trigger(&self, trigger_id: u32) -> Result<(), HumanError> {
        self.send(Box::new(move |w, _| w.area_trigger(trigger_id)))
            .await
    }

    /// Ask a player's name (`CMSG_NAME_QUERY`); the answer lands in [`Mirror::player_names`].
    pub async fn name_query(&self, guid: u64) -> Result<(), HumanError> {
        self.send(Box::new(move |w, _| w.name_query(guid))).await
    }

    // ---- movement ----------------------------------------------------------------------------

    /// Run in a straight line to `dest` at our run speed and stop there, returning where we
    /// stopped. Height is interpolated, not sampled from terrain: pick routes over even ground or
    /// give waypoints ([`Self::move_path`]).
    pub async fn move_to(&self, dest: Pos) -> Result<Pos, HumanError> {
        self.move_path(&[dest]).await
    }

    /// Run through `waypoints` in order, turning at each, and stop at the last.
    pub async fn move_path(&self, waypoints: &[Pos]) -> Result<Pos, HumanError> {
        let (done, reply) = oneshot::channel();
        self.command(Command::Walk {
            points: waypoints.to_vec(),
            done,
        })
        .await?;
        Self::answer(reply).await
    }

    /// Run `yards` straight ahead along our facing.
    pub async fn walk_forward(&self, yards: f32) -> Result<Pos, HumanError> {
        let (start, facing) = self.view(|m| (m.position, m.orientation));
        self.move_to(path::ahead(start, facing, yards)).await
    }

    /// Stop a walk in progress where we are (`MSG_MOVE_STOP`).
    pub async fn stop(&self) -> Result<(), HumanError> {
        let (done, reply) = oneshot::channel();
        self.command(Command::Halt { done }).await?;
        Self::answer(reply).await
    }

    /// Log out (`CMSG_LOGOUT_REQUEST`), wait for `SMSG_LOGOUT_COMPLETE`, and close the
    /// connection.
    pub async fn logout(self) -> Result<(), HumanError> {
        let (done, reply) = oneshot::channel();
        self.command(Command::Logout { done }).await?;
        let name = self.name.clone();
        match tokio::time::timeout(LOGOUT_TIMEOUT, Self::answer(reply)).await {
            Ok(result) => {
                result?;
                tracing::info!(character = %name, "logged out");
                Ok(())
            }
            Err(_elapsed) => Err(HumanError::Timeout {
                what: format!("{name}'s logout"),
                after: LOGOUT_TIMEOUT,
            }),
        }
    }
}
