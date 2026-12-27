//! Discord's HTTP API behind the shared traits.

use crate::{
    Boxed,
    error::SendError,
    features::OFFICER_PERMISSIONS,
    officer_channel::{Audience, ChannelPrivacy, NotPrivate, Viewer},
    outbound::{
        ChannelMessages, DirectMessages, InteractionReplies, Nicknames, OfficerNotices, Outgoing,
        REQUEST_TIMEOUT, RoleAction, RoleChange, RoleChanges, ServerMembers, check_private,
    },
};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::{Value, json};
use tokio::sync::OnceCell;
use twilight_http::{Client, api_error::ApiError, error::ErrorType, request::AuditLogReason as _};
use twilight_model::{
    application::{command::Command, interaction::Interaction},
    channel::message::AllowedMentions,
    guild::{Member, Permissions},
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

/// What a role that the bot gives out may allow: taking part, and nothing that acts on others.
/// Everything else is refused, whatever the settings say, and so is a permission that Discord
/// adds later.
const ALLOWED: Permissions = Permissions::CREATE_INVITE
    .union(Permissions::ADD_REACTIONS)
    .union(Permissions::STREAM)
    .union(Permissions::VIEW_CHANNEL)
    .union(Permissions::SEND_MESSAGES)
    .union(Permissions::SEND_TTS_MESSAGES)
    .union(Permissions::EMBED_LINKS)
    .union(Permissions::ATTACH_FILES)
    .union(Permissions::READ_MESSAGE_HISTORY)
    .union(Permissions::USE_EXTERNAL_EMOJIS)
    .union(Permissions::CONNECT)
    .union(Permissions::SPEAK)
    .union(Permissions::USE_VAD)
    .union(Permissions::CHANGE_NICKNAME)
    .union(Permissions::USE_SLASH_COMMANDS)
    .union(Permissions::REQUEST_TO_SPEAK)
    .union(Permissions::CREATE_PUBLIC_THREADS)
    .union(Permissions::CREATE_PRIVATE_THREADS)
    .union(Permissions::USE_EXTERNAL_STICKERS)
    .union(Permissions::SEND_MESSAGES_IN_THREADS)
    .union(Permissions::USE_EMBEDDED_ACTIVITIES)
    .union(Permissions::USE_SOUNDBOARD)
    .union(Permissions::USE_EXTERNAL_SOUNDS)
    .union(Permissions::SEND_VOICE_MESSAGES)
    .union(Permissions::SEND_POLLS)
    .union(Permissions::USE_EXTERNAL_APPS);

/// Names the kinds of refused permissions, so that an officer can fix the role.
const REFUSED: [(Permissions, &str); 6] = [
    (
        Permissions::ADMINISTRATOR,
        "the role has the Administrator permission",
    ),
    (
        Permissions::MANAGE_GUILD
            .union(Permissions::MANAGE_ROLES)
            .union(Permissions::MANAGE_CHANNELS)
            .union(Permissions::MANAGE_WEBHOOKS)
            .union(Permissions::VIEW_AUDIT_LOG)
            .union(Permissions::VIEW_GUILD_INSIGHTS)
            .union(Permissions::VIEW_CREATOR_MONETIZATION_ANALYTICS),
        "the role can manage the server, its roles, channels or webhooks, or see its audit log or \
         insights",
    ),
    (
        Permissions::KICK_MEMBERS
            .union(Permissions::BAN_MEMBERS)
            .union(Permissions::MODERATE_MEMBERS)
            .union(Permissions::MANAGE_NICKNAMES),
        "the role can kick, ban, time out or rename members",
    ),
    (
        Permissions::MANAGE_MESSAGES
            .union(Permissions::MANAGE_THREADS)
            .union(Permissions::PIN_MESSAGES)
            .union(Permissions::BYPASS_SLOWMODE)
            .union(Permissions::MENTION_EVERYONE),
        "the role can manage or pin messages, manage threads, bypass slowmode or mention everyone",
    ),
    (
        Permissions::MUTE_MEMBERS
            .union(Permissions::DEAFEN_MEMBERS)
            .union(Permissions::MOVE_MEMBERS)
            .union(Permissions::PRIORITY_SPEAKER),
        "the role can mute, deafen or move members, or is a priority speaker",
    ),
    (
        Permissions::MANAGE_EVENTS
            .union(Permissions::CREATE_EVENTS)
            .union(Permissions::MANAGE_GUILD_EXPRESSIONS)
            .union(Permissions::CREATE_GUILD_EXPRESSIONS),
        "the role can create or manage events, emoji, stickers or sounds",
    ),
];

/// `None` when a role with these permissions may be given out. Takes the raw number, because the
/// library drops permissions that it does not know.
fn refusal(permissions: u64) -> Option<&'static str> {
    if permissions & !ALLOWED.bits() == 0 {
        return None;
    }
    let known = REFUSED
        .iter()
        .find(|(kind, _)| permissions & kind.bits() != 0);
    Some(known.map_or(UNKNOWN_PERMISSION, |(_, reason)| reason))
}

const UNKNOWN_PERMISSION: &str = "the role has a permission that this bot does not know";

#[derive(Debug)]
pub struct Rest {
    client: Client,
    guild: Id<GuildMarker>,
    officer_channel: Option<Id<ChannelMarker>>,
    own_id: OnceCell<Id<UserMarker>>,
}

/// `fake_host` is a fake server's address in tests. `None` connects to Discord.
pub(crate) fn client(token: &SecretString, fake_host: Option<&str>) -> Client {
    let builder = Client::builder()
        .token(token.expose_secret().to_owned())
        .timeout(REQUEST_TIMEOUT)
        // Nothing the bot sends may ping anyone.
        .default_allowed_mentions(AllowedMentions::default());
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
            guild,
            officer_channel,
            own_id: OnceCell::new(),
        }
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
            .client
            .current_user_application()
            .await
            .map_err(|error| send_error(&error))?
            .model()
            .await
            .map_err(|_| UNREADABLE)?;
        self.client
            .interaction(application.id)
            .set_guild_commands(self.guild, &commands)
            .await
            .map(drop)
            .map_err(|error| send_error(&error))
    }

    async fn create(
        &self,
        to: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &Outgoing,
        marker: Option<u64>,
    ) -> Result<Id<MessageMarker>, SendError> {
        // twilight has no `enforce_nonce`, and ignores all its other fields when given a body.
        let mut body = json!({
            "content": message.text,
            "components": message.components,
            "allowed_mentions": AllowedMentions::default(),
        });
        if let Some(reply_to) = reply_to {
            // If that message is gone by now, this is posted without the reference.
            body["message_reference"] = json!({
                "message_id": reply_to,
                "fail_if_not_exists": false,
            });
        }
        if let Some(marker) = marker {
            body["nonce"] = marker.into();
            body["enforce_nonce"] = true.into();
        }
        let sent = self
            .client
            .create_message(to)
            .payload_json(body.to_string().as_bytes())
            .await
            .map_err(|error| send_error(&error))?
            .model()
            .await
            .map_err(|_| UNREADABLE)?;
        Ok(sent.id)
    }

    /// The bot's own ID, which never changes.
    async fn own_id(&self) -> Result<Id<UserMarker>, SendError> {
        let read = async || {
            let user = self
                .client
                .current_user()
                .await
                .map_err(|error| send_error(&error))?
                .model()
                .await
                .map_err(|_| UNREADABLE)?;
            Ok(user.id)
        };
        self.own_id.get_or_try_init(read).await.copied()
    }

    /// The server's roles as Discord sent them: the library drops permissions it does not know.
    async fn roles(&self) -> Result<Vec<Value>, SendError> {
        let roles = self
            .client
            .roles(self.guild)
            .await
            .map_err(|error| send_error(&error))?
            .text()
            .await
            .map_err(|_| UNREADABLE)?;
        serde_json::from_str(&roles).map_err(|_| UNREADABLE)
    }

    /// Fails if anyone can see the officer channel who may not, or if that cannot be found out.
    async fn check_officer_channel(&self, audience: &Audience) -> Result<(), NotPrivate> {
        let id = self.officer_channel.ok_or(NO_CHANNEL)?;
        let channel = self
            .client
            .channel(id)
            .await
            .map_err(|error| send_error(&error))?
            .text()
            .await
            .map_err(|_| UNREADABLE)?;
        let channel: Value = serde_json::from_str(&channel).map_err(|_| UNREADABLE)?;
        let everyone = self.guild.to_string();
        if channel["guild_id"] != everyone.as_str() {
            return Err(SendError::Refused("the officer channel is not in this server").into());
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
        let server = self
            .client
            .guild(self.guild)
            .await
            .map_err(|error| send_error(&error))?
            .text()
            .await
            .map_err(|_| UNREADABLE)?;
        let server: Value = serde_json::from_str(&server).map_err(|_| UNREADABLE)?;
        server["owner_id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or(UNREADABLE)
    }

    async fn check_role(&self, role: Id<RoleMarker>) -> Result<(), SendError> {
        let roles = self.roles().await?;
        let role = roles
            .iter()
            .find(|candidate| candidate["id"].as_str() == Some(role.to_string().as_str()))
            .ok_or(SendError::Refused("the role does not exist"))?;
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

/// Permissions as Discord sends them. Wider than today's, so that a new one does not hide others.
fn bits(value: &Value) -> Option<u128> {
    value.as_str()?.parse().ok()
}

/// Whether a role has any of these permissions in the whole server.
fn has(role: &Value, any: Permissions) -> Option<bool> {
    Some(bits(&role["permissions"])? & u128::from(any.bits()) != 0)
}

/// Whether someone whose only role is `role` can see a channel, worked out as Discord documents it.
/// `None` if something needed for that cannot be read. `everyone` is the role that all have.
///
/// This also covers people with several of the roles: if they can see it, one of the roles alone
/// is enough. A category's settings do not count: Discord copies them to the channel if they apply.
fn can_view(roles: &[Value], overwrites: &[Value], everyone: &str, role: &str) -> Option<bool> {
    let find = |all: &[Value], id: &str| all.iter().find(|one| one["id"] == id).cloned();
    let base = bits(&find(roles, everyone)?["permissions"])?;
    let Some(own) = find(roles, role) else {
        // Nobody has a role that does not exist.
        return Some(false);
    };
    let all = base | bits(&own["permissions"])?;
    // Administrators see every channel, whatever its settings say.
    if all & u128::from(Permissions::ADMINISTRATOR.bits()) != 0 {
        return Some(true);
    }
    let view = u128::from(Permissions::VIEW_CHANNEL.bits());
    let mut can = all & view != 0;
    // First what the channel says about everyone, then about the role. Allowing beats denying.
    for id in [everyone, role] {
        if let Some(overwrite) = find(overwrites, id) {
            can &= bits(&overwrite["deny"])? & view == 0;
            can |= bits(&overwrite["allow"])? & view != 0;
        }
    }
    Some(can)
}

const UNREADABLE: SendError = SendError::Temporary("Discord's answer could not be read");

const NOT_IN_SERVER: SendError = SendError::Refused("the bot is not in the server");

const BAD_TOKEN: SendError = SendError::Refused("Discord refused the bot's token");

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
        _ => SendError::Temporary("Discord could not be reached"),
    }
}

impl DirectMessages for Rest {
    fn send<'a>(
        &'a self,
        to: Id<UserMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let channel = self
                .client
                .create_private_channel(to)
                .await
                .map_err(|error| send_error(&error))?
                .model()
                .await
                .map_err(|_| UNREADABLE)?;
            self.create(channel.id, None, message, None).await.map(drop)
        })
    }
}

impl ChannelMessages for Rest {
    fn post<'a>(
        &'a self,
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            self.create(channel, reply_to, message, None)
                .await
                .map(drop)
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
            self.create(channel, None, message, marker).await
        })
    }

    fn edit<'a>(
        &'a self,
        notice: Id<MessageMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let channel = self.officer_channel.ok_or(NO_CHANNEL)?;
            self.client
                .update_message(channel, notice)
                .content(Some(&message.text))
                .components(Some(&message.components))
                .await
                .map(drop)
                .map_err(|error| send_error(&error))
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

    fn change(&self, change: RoleChange) -> Boxed<'_, Result<(), SendError>> {
        Box::pin(async move {
            let RoleChange { member, role, .. } = change;
            let result = match change.action {
                RoleAction::Add => {
                    self.check_role(role).await?;
                    self.client
                        .add_guild_member_role(self.guild, member, role)
                        .reason(change.reason)
                        .await
                }
                RoleAction::Remove => {
                    self.client
                        .remove_guild_member_role(self.guild, member, role)
                        .reason(change.reason)
                        .await
                }
            };
            result.map(drop).map_err(|error| send_error(&error))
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
            self.client
                .update_guild_member(self.guild, member)
                .nick(Some(name))
                .reason("asked for with a button")
                .await
                .map(drop)
                .map_err(|error| send_error(&error))
        })
    }
}

impl ServerMembers for Rest {
    fn fetch(&self, member: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>> {
        Box::pin(async move {
            match self.client.guild_member(self.guild, member).await {
                Ok(response) => response.model().await.map(Some).map_err(|_| UNREADABLE),
                Err(error) => match error.kind() {
                    ErrorType::Response { status, .. } if status.get() == 404 => Ok(None),
                    _ => Err(send_error(&error)),
                },
            }
        })
    }

    fn page(&self, after: Option<Id<UserMarker>>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        Box::pin(async move {
            let mut request = self.client.guild_members(self.guild).limit(1000);
            if let Some(after) = after {
                request = request.after(after);
            }
            request
                .await
                .map_err(|error| send_error(&error))?
                .models()
                .await
                .map_err(|_| UNREADABLE)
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
                data.allowed_mentions = Some(AllowedMentions::default());
            }
            self.client
                .interaction(to.application_id)
                .create_response(to.id, &to.token, &response)
                .await
                .map(drop)
                .map_err(|error| send_error(&error))
        })
    }

    fn edit<'a>(
        &'a self,
        to: &'a Interaction,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            self.client
                .interaction(to.application_id)
                .update_response(&to.token)
                .content(Some(&message.text))
                .components(Some(&message.components))
                .await
                .map(drop)
                .map_err(|error| send_error(&error))
        })
    }
}
