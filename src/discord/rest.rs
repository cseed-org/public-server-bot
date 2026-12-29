//! Discord's HTTP API behind the shared traits.

use super::permissions::{UNKNOWN_PERMISSION, allowed, bits, can_view, has, refusal};
use crate::{
    Boxed,
    error::SendError,
    features::OFFICER_PERMISSIONS,
    officer_channel::{Audience, ChannelPrivacy, NotPrivate, Viewer},
    outbound::{
        ANSWER_EXPIRED, ANSWER_GONE, ANSWER_TOO_LATE, ChannelHistory, ChannelMessages,
        DirectMessages, Earlier, HISTORY_LIMIT, InteractionReplies, MESSAGE_GONE, NOT_SENT,
        Nicknames, OfficerNotices, Outgoing, PRACTICE_MODE_ON, REQUEST_TIMEOUT, RoleAction,
        RoleChange, RoleChanges, ServerMembers, check_private,
    },
};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::{Value, json};
use std::{
    future::{Ready, ready},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{sync::OnceCell, time};
use twilight_http::{
    Client,
    api_error::ApiError,
    client::ClientBuilder,
    error::ErrorType,
    request::AuditLogReason as _,
    response::{DeserializeBodyError, Response, ResponseFuture},
};
use twilight_model::{
    application::{
        command::Command,
        interaction::{Interaction, InteractionData},
    },
    channel::{
        message::{AllowedMentions, MentionType, MessageType},
        thread::AutoArchiveDuration,
    },
    guild::{Member, Permissions},
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

/// For one request, with everything the library does for it: waiting until Discord's limits allow
/// it, sending it, sending it again after a 429, and reading the answer.
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// After a 429, the library sends the request again as soon as its limiter allows. If Discord did
/// not say in a way that it understands how long to wait, that is at once, so a request that would
/// go out again sooner than this is given up.
const RESEND_AFTER: Duration = Duration::from_millis(500);

const TOO_SLOW: SendError = SendError::Temporary("Discord did not answer in time");

#[derive(Debug)]
pub struct Rest {
    client: Client,
    time_limit: Duration,
    guild: Id<GuildMarker>,
    officer_channel: Option<Id<ChannelMarker>>,
    own_id: OnceCell<Id<UserMarker>>,
}

fn client_builder(token: &SecretString) -> ClientBuilder {
    Client::builder()
        .token(token.expose_secret().to_owned())
        .timeout(REQUEST_TIMEOUT)
        // Nothing may ping anyone, except where `people` is allowed.
        .default_allowed_mentions(AllowedMentions::default())
}

/// For what officers read. Discord's app has the name for a mention only if the message may
/// mention that person, and shows a number otherwise. Those who can see it are pinged.
fn people() -> AllowedMentions {
    AllowedMentions {
        parse: vec![MentionType::Users],
        ..AllowedMentions::default()
    }
}

/// `fake_host` is a fake server's address in tests. `None` connects to Discord.
pub(crate) fn client(token: &SecretString, fake_host: Option<&str>) -> Client {
    let builder = client_builder(token);
    match fake_host {
        Some(host) => builder.proxy(host.to_owned(), true).ratelimiter(None),
        None => builder,
    }
    .build()
}

impl Rest {
    #[must_use]
    pub fn new(
        token: &SecretString,
        guild: Id<GuildMarker>,
        officer_channel: Option<Id<ChannelMarker>>,
        fake_host: Option<&str>,
    ) -> Self {
        Self {
            client: client(token, fake_host),
            time_limit: TIME_LIMIT,
            guild,
            officer_channel,
            own_id: OnceCell::new(),
        }
    }

    /// Every request goes through here or `ask_or`, so that it ends in time.
    async fn ask<T, O, R>(
        &self,
        request: impl IntoFuture<IntoFuture = ResponseFuture<T>>,
        read: impl FnOnce(Response<T>) -> R,
    ) -> Result<O, SendError>
    where
        T: Unpin,
        R: Future<Output = Result<O, DeserializeBodyError>>,
    {
        self.ask_or(request, read, |error| Err(send_error(error)))
            .await
    }

    /// The same, but `explain` says what an error means.
    async fn ask_or<T, O, R>(
        &self,
        request: impl IntoFuture<IntoFuture = ResponseFuture<T>>,
        read: impl FnOnce(Response<T>) -> R,
        explain: impl FnOnce(&twilight_http::Error) -> Result<O, SendError>,
    ) -> Result<O, SendError>
    where
        T: Unpin,
        R: Future<Output = Result<O, DeserializeBodyError>>,
    {
        let mut request = request.into_future();
        let last = Arc::new(Mutex::new(None::<Instant>));
        let sent = last.clone();
        let limited = request.set_pre_flight(move || {
            let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
            let before = last.replace(Instant::now());
            before.is_none_or(|before| before.elapsed() >= RESEND_AFTER)
        });
        let done = self.in_time(async {
            match request.await {
                Ok(answer) => read(answer).await.map_err(|_| UNREADABLE),
                Err(error) => explain(&error),
            }
        });
        let done = done.await;
        // Without the library's limiter, nothing notes when the request goes out.
        let waiting = || {
            sent.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        };
        if matches!(done, Err(TOO_SLOW)) && limited && waiting() {
            return Err(NOT_SENT);
        }
        done
    }

    /// Running out of time is never a refusal: Discord may have done what it was asked.
    async fn in_time<O>(
        &self,
        work: impl Future<Output = Result<O, SendError>>,
    ) -> Result<O, SendError> {
        let done = time::timeout(self.time_limit, work).await;
        done.unwrap_or(Err(TOO_SLOW))
    }

    /// Replaces the server's slash commands with these. One that does not say who may see it is
    /// shown only to officers.
    pub async fn set_commands(&self, mut commands: Vec<Command>) -> Result<(), SendError> {
        for command in &mut commands {
            command
                .default_member_permissions
                .get_or_insert(OFFICER_PERMISSIONS);
        }
        let application = self
            .ask(self.client.current_user_application(), |answer| {
                answer.model()
            })
            .await?;
        let client = self.client.interaction(application.id);
        self.ask(client.set_guild_commands(self.guild, &commands), unread)
            .await
    }

    async fn create(
        &self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &Outgoing,
        marker: Option<u64>,
        allowed: AllowedMentions,
    ) -> Result<Id<MessageMarker>, SendError> {
        // twilight has no `enforce_nonce`, and ignores all its other fields when given a body.
        let mut body = json!({
            "content": message.text,
            "components": message.components,
            "allowed_mentions": allowed,
        });
        if let Some(reply_to) = reply_to {
            // If that message is gone by now, this is posted without the reference. With a marker,
            // it is an answer to that message only, so it is not posted at all.
            let only_as_reply = marker.is_some();
            body["message_reference"] =
                json!({"message_id": reply_to, "fail_if_not_exists": only_as_reply});
        }
        if let Some(marker) = marker {
            body["nonce"] = marker.into();
            body["enforce_nonce"] = true.into();
        }
        let body = body.to_string();
        let request = self.client.create_message(channel);
        let request = request.payload_json(body.as_bytes());
        let sent = self.ask(request, |answer| answer.model()).await?;
        Ok(sent.id)
    }

    /// Officers get what is in their channel, on a button under a notice too, and the answers to
    /// their commands. An edit rebuilds who is mentioned, so it needs this as much as the first
    /// message.
    fn answer_mentions(&self, to: &Interaction) -> AllowedMentions {
        let channel = to.channel.as_ref().map(|channel| channel.id);
        let command = matches!(to.data, Some(InteractionData::ApplicationCommand(_)));
        if command || (channel.is_some() && channel == self.officer_channel) {
            people()
        } else {
            AllowedMentions::default()
        }
    }

    /// The bot's own ID, which never changes.
    async fn own_id(&self) -> Result<Id<UserMarker>, SendError> {
        let read = async || {
            let request = self.client.current_user();
            let user = self.ask(request, |answer| answer.model()).await?;
            Ok(user.id)
        };
        // Whoever comes second waits for the first one's request, and then may need their own.
        let id = self.in_time(self.own_id.get_or_try_init(read)).await;
        id.copied()
    }

    /// The server's roles as Discord sent them: the library drops permissions it does not know.
    async fn roles(&self) -> Result<Vec<Value>, SendError> {
        let request = self.client.roles(self.guild);
        let roles = self.ask(request, |answer| answer.text()).await?;
        serde_json::from_str(&roles).map_err(|_| UNREADABLE)
    }

    /// Fails if anyone can see the officer channel who may not, or if that cannot be found out.
    async fn check_officer_channel(&self, audience: &Audience) -> Result<(), NotPrivate> {
        let id = self.officer_channel.ok_or(NO_CHANNEL)?;
        let request = self.client.channel(id);
        let channel = self.ask(request, |answer| answer.text()).await?;
        let channel: Value = serde_json::from_str(&channel).map_err(|_| UNREADABLE)?;
        let everyone = self.guild.to_string();
        if channel["guild_id"] != everyone.as_str() {
            return Err(NOT_THIS_SERVER.into());
        }
        // Text and announcement channels. A thread, for example, has no settings of its own.
        if channel["type"] != 0 && channel["type"] != 5 {
            return Err(SendError::Refused("the officer channel is not a text channel").into());
        }
        let overwrites = channel["permission_overwrites"]
            .as_array()
            .ok_or(UNREADABLE)?;
        let roles = self.roles().await?;
        let can_see = |role: &str| can_view(&roles, overwrites, &everyone, role).ok_or(UNREADABLE);
        if can_see(&everyone)? {
            return Err(NotPrivate::Seen(vec![Viewer::Everyone]));
        }
        let mut seen = Vec::new();
        let mut others = Vec::new();
        for role in &roles {
            let id: Id<RoleMarker> = id_of(role).ok_or(UNREADABLE)?;
            if !can_see(&id.to_string())? {
                continue;
            }
            if audience.never.contains(&id) {
                seen.push(Viewer::Role(id));
            } else if !audience.allowed.contains(&id.cast())
                && !has(role, Permissions::ADMINISTRATOR).ok_or(UNREADABLE)?
            {
                others.push(role);
            }
        }
        let mut people = Vec::new();
        for overwrite in overwrites {
            match overwrite["type"].as_u64() {
                Some(0) => {}
                Some(1) => {
                    let id: Id<UserMarker> = id_of(overwrite).ok_or(UNREADABLE)?;
                    let allow = bits(&overwrite["allow"]).ok_or(UNREADABLE)?;
                    let sees = allow & u128::from(Permissions::VIEW_CHANNEL.bits()) != 0;
                    if sees && !audience.allowed.contains(&id.cast()) {
                        people.push(id);
                    }
                }
                _ => return Err(UNREADABLE.into()),
            }
        }
        // The bot itself and the owner may see it too. Ask who they are only if it matters.
        if !others.is_empty() || !people.is_empty() {
            let own_id = self.own_id().await?;
            people.retain(|id| *id != own_id);
            // Only the role that Discord made for this bot: people can have its other ones.
            let own_id = own_id.to_string();
            others.retain(|role| role["tags"]["bot_id"] != own_id.as_str());
        }
        if !people.is_empty() {
            let owner = self.owner().await?;
            people.retain(|id| *id != owner);
        }
        for role in others {
            seen.push(Viewer::Role(id_of(role).ok_or(UNREADABLE)?));
        }
        seen.extend(people.into_iter().map(Viewer::Person));
        if seen.is_empty() {
            Ok(())
        } else {
            Err(NotPrivate::Seen(seen))
        }
    }

    async fn owner(&self) -> Result<Id<UserMarker>, SendError> {
        let request = self.client.guild(self.guild);
        let server = self.ask(request, |answer| answer.text()).await?;
        let server: Value = serde_json::from_str(&server).map_err(|_| UNREADABLE)?;
        server["owner_id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or(UNREADABLE)
    }

    async fn channel(&self, channel: Id<ChannelMarker>) -> Result<Value, SendError> {
        let request = self.client.channel(channel);
        let explain = |error: &_| match code(error) {
            Some(50_001) => Err(CANNOT_SEE),
            _ => Err(send_error(error)),
        };
        let found = self
            .ask_or(request, |answer| answer.text(), explain)
            .await?;
        serde_json::from_str(&found).map_err(|_| UNREADABLE)
    }

    async fn check_channel(&self, channel: Id<ChannelMarker>) -> Result<(), SendError> {
        let channel = self.channel(channel).await?;
        let server = channel["guild_id"].as_str();
        if server.is_some_and(|server| server != self.guild.to_string()) {
            return Err(SendError::Refused("the channel is not in this server"));
        }
        // Every post in a forum is a thread that a member started. The bot only replies there.
        let forum = match channel["type"].as_u64() {
            Some(TEXT_CHANNEL | ANNOUNCEMENT_CHANNEL) => false,
            Some(FORUM | MEDIA_CHANNEL) => true,
            Some(kind) if THREADS.contains(&kind) => {
                return Err(IS_THREAD);
            }
            _ => return Err(NO_THREADS),
        };
        let roles = self.roles().await?;
        let bot = self
            .fetch(self.own_id().await?)
            .await?
            .ok_or(NOT_IN_SERVER)?;
        let allowed = allowed(&channel, &roles, &bot, self.guild);
        let lacks = |permission: Permissions| allowed & u128::from(permission.bits()) == 0;
        let problem = match (
            !forum && lacks(Permissions::CREATE_PUBLIC_THREADS),
            lacks(Permissions::SEND_MESSAGES_IN_THREADS),
        ) {
            _ if lacks(Permissions::VIEW_CHANNEL) => return Err(CANNOT_SEE),
            (true, true) => {
                "the bot lacks Create Public Threads and Send Messages in Threads in a channel \
                 where it answers"
            }
            (true, false) => "the bot lacks Create Public Threads in a channel where it answers",
            (false, true) => "the bot lacks Send Messages in Threads in a channel where it answers",
            _ if lacks(Permissions::READ_MESSAGE_HISTORY) => {
                "the bot lacks Read Message History in a channel where it answers"
            }
            // For the reply in the channel when a thread cannot be made.
            _ if !forum && lacks(Permissions::SEND_MESSAGES) => {
                "the bot lacks Send Messages in a channel where it answers"
            }
            _ => return Ok(()),
        };
        Err(SendError::Refused(problem))
    }

    /// Whether the server has this role, whatever it may do.
    pub(crate) async fn check_role_exists(&self, role: Id<RoleMarker>) -> Result<(), SendError> {
        let roles = self.roles().await?;
        let exists = roles.iter().any(|one| id_of(one) == Some(role));
        exists.then_some(()).ok_or(NO_ROLE)
    }

    /// Whether the bot can post in the officer channel. Who else can see it is another check.
    pub(crate) async fn check_officer_access(&self) -> Result<(), SendError> {
        const CANNOT_SEE_IT: SendError =
            SendError::Refused("the bot lacks View Channel in the officer channel");
        let id = self.officer_channel.ok_or(NO_CHANNEL)?;
        let channel = self.channel(id).await.map_err(|error| match error {
            CANNOT_SEE => CANNOT_SEE_IT,
            other => other,
        })?;
        if channel["guild_id"] != self.guild.to_string() {
            return Err(NOT_THIS_SERVER);
        }
        let roles = self.roles().await?;
        let bot = self
            .fetch(self.own_id().await?)
            .await?
            .ok_or(NOT_IN_SERVER)?;
        let allowed = allowed(&channel, &roles, &bot, self.guild);
        let lacks = |permission: Permissions| allowed & u128::from(permission.bits()) == 0;
        if lacks(Permissions::VIEW_CHANNEL) {
            return Err(CANNOT_SEE_IT);
        }
        if lacks(Permissions::SEND_MESSAGES) {
            return Err(SendError::Refused(
                "the bot lacks Send Messages in the officer channel",
            ));
        }
        Ok(())
    }

    async fn check_role(&self, role: Id<RoleMarker>) -> Result<(), SendError> {
        let roles = self.roles().await?;
        let role = roles
            .iter()
            .find(|candidate| candidate["id"].as_str() == Some(role.to_string().as_str()))
            .ok_or(NO_ROLE)?;
        if role["managed"] != false {
            return Err(SendError::Refused(
                "the role is managed by Discord or an integration",
            ));
        }
        let permissions = role["permissions"]
            .as_str()
            .and_then(|raw| raw.parse().ok());
        // A number too large to read holds a permission from the future.
        if let Some(reason) = permissions.map_or(Some(UNKNOWN_PERMISSION), refusal) {
            return Err(SendError::Refused(reason));
        }

        let bot = self
            .fetch(self.own_id().await?)
            .await?
            .ok_or(NOT_IN_SERVER)?;
        // Everyone has the role that shares the server's ID.
        let is_own = |id: Id<RoleMarker>| bot.roles.contains(&id) || id == self.guild.cast();
        let own: Vec<_> = roles
            .iter()
            .filter(|role| {
                let id = role["id"].as_str().and_then(|id| id.parse().ok());
                id.is_some_and(is_own)
            })
            .collect();
        let able = Permissions::ADMINISTRATOR.union(Permissions::MANAGE_ROLES);
        if !own.iter().any(|role| has(role, able) == Some(true)) {
            return Err(SendError::Refused(
                "the bot lacks the Manage Roles permission",
            ));
        }
        // At the same position, Discord ranks the older role higher. Treat that as too high.
        let highest = own
            .iter()
            .filter_map(|role| role["position"].as_i64())
            .max();
        let position = role["position"].as_i64();
        if position.is_none() || highest <= position {
            return Err(SendError::Refused(
                "the role is not below the bot's highest role",
            ));
        }
        Ok(())
    }
}

fn id_of<T>(value: &Value) -> Option<Id<T>> {
    value["id"].as_str()?.parse().ok()
}

const TEXT_CHANNEL: u64 = 0;
const ANNOUNCEMENT_CHANNEL: u64 = 5;
const FORUM: u64 = 15;
const MEDIA_CHANNEL: u64 = 16;
/// In an announcement channel, public and private.
const THREADS: std::ops::RangeInclusive<u64> = 10..=12;

const NO_ROLE: SendError = SendError::Refused("the role does not exist");
const NOT_THIS_SERVER: SendError = SendError::Refused("the officer channel is not in this server");
pub(crate) const IS_THREAD: SendError =
    SendError::Refused("MENTIONS_CHANNEL_IDS names a thread; it needs the channel instead");
const CANNOT_SEE: SendError =
    SendError::Refused("the bot lacks View Channel in a channel where it answers");
const NO_THREADS: SendError =
    SendError::Refused("a channel where the bot answers is of a type that has no such threads");

const UNREADABLE: SendError = SendError::Temporary("Discord's answer could not be read");

pub(crate) const NOT_IN_SERVER: SendError = SendError::Refused("the bot is not in the server");

pub(crate) const BAD_TOKEN: SendError = SendError::Refused("Discord refused the bot's token");

/// Discord's own number for an error.
fn code(error: &twilight_http::Error) -> Option<u64> {
    match error.kind() {
        ErrorType::Response {
            error: ApiError::General(general),
            ..
        } => Some(general.code),
        _ => None,
    }
}

/// Keeps only Discord's error code: the error's own text can hold the whole answer.
fn send_error(error: &twilight_http::Error) -> SendError {
    match error.kind() {
        ErrorType::Response {
            error: ApiError::General(general),
            ..
        } if general.code == 50_007 => SendError::Closed,
        ErrorType::Response {
            error: ApiError::General(general),
            ..
        } if general.code == 40_003 => SendError::Limited,
        ErrorType::Unauthorized => BAD_TOKEN,
        ErrorType::Response { status, .. } if status.get() == 401 => BAD_TOKEN,
        ErrorType::Response { status, .. } if status.get() == 404 => {
            SendError::Refused("Discord does not know this person, role or channel")
        }
        ErrorType::Response { status, .. } if (400..500).contains(&status.get()) => {
            SendError::Refused("Discord refused the request; check the bot's permissions")
        }
        // By `ask_or`, after Discord answered every try with a 429.
        ErrorType::RequestCanceled => NOT_SENT,
        _ => SendError::Temporary("Discord could not be reached"),
    }
}

/// What an error means for an answer to a button or form.
fn answer_error(error: &twilight_http::Error) -> SendError {
    match code(error) {
        Some(10_062) => ANSWER_TOO_LATE,
        Some(10_008) => ANSWER_GONE,
        // Unknown webhook, or its token is invalid. Neither says that anyone dismissed anything.
        Some(10_015 | 50_027) => ANSWER_EXPIRED,
        _ => send_error(error),
    }
}

/// For an answer whose status says all.
fn unread<T>(_: Response<T>) -> Ready<Result<(), DeserializeBodyError>> {
    ready(Ok(()))
}

impl DirectMessages for Rest {
    fn send<'a>(
        &'a self,
        to: Id<UserMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let request = self.client.create_private_channel(to);
            let opened = self.ask(request, |answer| answer.model()).await;
            // The person sees nothing of this step, even if it worked and only the answer was lost.
            let channel = opened.map_err(|error| match error {
                SendError::Temporary(_) => NOT_SENT,
                other => other,
            })?;
            let allowed = AllowedMentions::default();
            let sent = self.create(channel.id, None, message, None, allowed);
            sent.await.map(drop)
        })
    }
}

impl ChannelMessages for Rest {
    fn post<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &'a Outgoing,
        marker: Option<u64>,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            self.create(
                channel,
                reply_to,
                message,
                marker,
                AllowedMentions::default(),
            )
            .await
            .map(drop)
        })
    }

    fn open_thread<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
        name: &'a str,
    ) -> Boxed<'a, Result<Id<ChannelMarker>, SendError>> {
        Box::pin(async move {
            let request = self
                .client
                .create_thread_from_message(channel, message, name)
                .auto_archive_duration(AutoArchiveDuration::Hour);
            let explain = |error: &_| match code(error) {
                // It already has one, perhaps from a try whose answer was lost.
                Some(160_004) => Ok(()),
                Some(10_008) => Err(MESSAGE_GONE),
                Some(160_006 | 160_007) => Err(SendError::Refused(
                    "the server has as many active threads as Discord allows",
                )),
                Some(50_024) => Err(NO_THREADS),
                _ => Err(send_error(error)),
            };
            self.ask_or(request, unread, explain).await?;
            // A thread has the same ID as the message it was started from.
            Ok(message.cast())
        })
    }

    fn check_access(&self, channel: Id<ChannelMarker>) -> Boxed<'_, Result<(), SendError>> {
        Box::pin(self.check_channel(channel))
    }
}

impl ChannelHistory for Rest {
    fn thread_parent(
        &self,
        channel: Id<ChannelMarker>,
    ) -> Boxed<'_, Result<Option<Id<ChannelMarker>>, SendError>> {
        Box::pin(async move {
            let channel = self.channel(channel).await?;
            let kind = channel["type"].as_u64().ok_or(UNREADABLE)?;
            if !THREADS.contains(&kind) {
                return Ok(None);
            }
            let parent = channel["parent_id"].as_str();
            let parent = parent.and_then(|id| id.parse().ok());
            parent.map(Some).ok_or(UNREADABLE)
        })
    }

    fn before(
        &self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
    ) -> Boxed<'_, Result<Vec<Earlier>, SendError>> {
        Box::pin(async move {
            let request = self.client.channel_messages(channel);
            let request = request.before(message).limit(HISTORY_LIMIT);
            let messages = self.ask(request, |answer| answer.models()).await?;
            Ok(messages
                .into_iter()
                .take(HISTORY_LIMIT.into())
                .filter(|message| {
                    !message.author.bot
                        && message.webhook_id.is_none()
                        && matches!(message.kind, MessageType::Regular | MessageType::Reply)
                })
                .map(|message| Earlier {
                    at: message.timestamp.as_secs(),
                    text: message.content.into(),
                })
                .collect())
        })
    }
}

const NO_CHANNEL: SendError = SendError::Refused("the officer channel is not set up");

impl OfficerNotices for Rest {
    fn notify<'a>(
        &'a self,
        message: &'a Outgoing,
        marker: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>> {
        Box::pin(async move {
            let channel = self.officer_channel.ok_or(NO_CHANNEL)?;
            self.create(channel, None, message, marker, people()).await
        })
    }

    fn edit<'a>(
        &'a self,
        notice: Id<MessageMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let channel = self.officer_channel.ok_or(NO_CHANNEL)?;
            let allowed = people();
            let request = self
                .client
                .update_message(channel, notice)
                .allowed_mentions(Some(&allowed))
                .content(Some(&message.text))
                .components(Some(&message.components));
            self.ask(request, unread).await
        })
    }
}

impl ChannelPrivacy for Rest {
    fn check<'a>(&'a self, audience: &'a Audience) -> Boxed<'a, Result<(), NotPrivate>> {
        Box::pin(self.check_officer_channel(audience))
    }
}

impl RoleChanges for Rest {
    fn check(&self, role: Id<RoleMarker>) -> Boxed<'_, Result<(), SendError>> {
        Box::pin(self.check_role(role))
    }

    fn change<'a>(
        &'a self,
        change: RoleChange,
        practice_mode: &'a AtomicBool,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let RoleChange { member, role, .. } = change;
            if change.action == RoleAction::Add {
                self.check_role(role).await?;
            }
            if practice_mode.load(Ordering::SeqCst) {
                return Err(PRACTICE_MODE_ON);
            }
            match change.action {
                RoleAction::Add => {
                    let request = self.client.add_guild_member_role(self.guild, member, role);
                    self.ask(request.reason(change.reason), unread).await
                }
                RoleAction::Remove => {
                    let request = self
                        .client
                        .remove_guild_member_role(self.guild, member, role);
                    self.ask(request.reason(change.reason), unread).await
                }
            }
        })
    }
}

impl Nicknames for Rest {
    fn set<'a>(
        &'a self,
        member: Id<UserMarker>,
        name: &'a str,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let request = self
                .client
                .update_guild_member(self.guild, member)
                .nick(Some(name))
                .reason("asked for with a button");
            self.ask(request, unread).await
        })
    }
}

impl ServerMembers for Rest {
    fn fetch(&self, member: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>> {
        Box::pin(async move {
            let request = self.client.guild_member(self.guild, member);
            let read = async |answer: Response<Member>| answer.model().await.map(Some);
            // Unknown member, or an account that no longer exists. Any other 404, such as one for
            // the server itself, says nothing about the person.
            let explain = |error: &_| match code(error) {
                Some(10_007 | 10_013) => Ok(None),
                _ => Err(send_error(error)),
            };
            self.ask_or(request, read, explain).await
        })
    }

    fn page(&self, after: Option<Id<UserMarker>>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        Box::pin(async move {
            let mut request = self.client.guild_members(self.guild).limit(1000);
            if let Some(after) = after {
                request = request.after(after);
            }
            self.ask(request, |answer| answer.models()).await
        })
    }
}

impl InteractionReplies for Rest {
    fn respond<'a>(
        &'a self,
        to: &'a Interaction,
        response: &'a InteractionResponse,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            check_private(to, response)?;
            // Unlike for other messages, the library does not add the client's default here.
            let mut response = response.clone();
            if let Some(data) = &mut response.data
                && response.kind != InteractionResponseType::Modal
            {
                data.allowed_mentions = Some(self.answer_mentions(to));
            }
            let client = self.client.interaction(to.application_id);
            let request = client.create_response(to.id, &to.token, &response);
            let explain = |error: &_| Err(answer_error(error));
            self.ask_or(request, unread, explain).await
        })
    }

    fn edit<'a>(
        &'a self,
        to: &'a Interaction,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let client = self.client.interaction(to.application_id);
            let allowed = self.answer_mentions(to);
            let request = client
                .update_response(&to.token)
                .allowed_mentions(Some(&allowed))
                .content(Some(&message.text))
                .components(Some(&message.components));
            let explain = |error: &_| Err(answer_error(error));
            self.ask_or(request, unread, explain).await
        })
    }
}

#[cfg(test)]
mod tests;
