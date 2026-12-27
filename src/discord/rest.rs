//! Discord's HTTP API behind the shared traits.

use crate::{
    Boxed,
    error::SendError,
    features::OFFICER_PERMISSIONS,
    outbound::{
        ChannelHistory, ChannelMessages, DirectMessages, HISTORY_LIMIT, InteractionReplies,
        OfficerNotices, Outgoing, REQUEST_TIMEOUT, RoleAction, RoleChange, RoleChanges,
        ServerMembers,
    },
};
use secrecy::{ExposeSecret as _, SecretString};
use twilight_http::{Client, api_error::ApiError, error::ErrorType, request::AuditLogReason as _};
use twilight_model::{
    application::{command::Command, interaction::Interaction},
    channel::message::{AllowedMentions, MessageType},
    guild::{Member, Permissions},
    http::interaction::InteractionResponse,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

/// The bot never gives out a role with any of these, whatever its settings say.
const POWERS: Permissions = Permissions::ADMINISTRATOR
    .union(Permissions::MANAGE_GUILD)
    .union(Permissions::MANAGE_ROLES)
    .union(Permissions::MANAGE_CHANNELS)
    .union(Permissions::MANAGE_WEBHOOKS)
    .union(Permissions::KICK_MEMBERS)
    .union(Permissions::BAN_MEMBERS)
    .union(Permissions::MODERATE_MEMBERS)
    .union(Permissions::MANAGE_MESSAGES)
    .union(Permissions::MANAGE_THREADS)
    .union(Permissions::MENTION_EVERYONE)
    .union(Permissions::MANAGE_NICKNAMES)
    .union(Permissions::MANAGE_GUILD_EXPRESSIONS)
    .union(Permissions::MANAGE_EVENTS)
    .union(Permissions::MUTE_MEMBERS)
    .union(Permissions::DEAFEN_MEMBERS)
    .union(Permissions::MOVE_MEMBERS)
    .union(Permissions::VIEW_AUDIT_LOG);

#[derive(Debug)]
pub struct Rest {
    client: Client,
    guild: Id<GuildMarker>,
    officer_channel: Option<Id<ChannelMarker>>,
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
        channel: Id<ChannelMarker>,
        reply_to: Option<Id<MessageMarker>>,
        message: &Outgoing,
    ) -> Result<(), SendError> {
        let mut request = self
            .client
            .create_message(channel)
            .content(&message.text)
            .components(&message.components);
        if let Some(reply_to) = reply_to {
            // If that message is gone by now, this is posted without the reference.
            request = request.reply(reply_to).fail_if_not_exists(false);
        }
        request.await.map_err(|error| send_error(&error))?;
        Ok(())
    }

    async fn check_role(&self, role: Id<RoleMarker>) -> Result<(), SendError> {
        let roles = self
            .client
            .roles(self.guild)
            .await
            .map_err(|error| send_error(&error))?
            .models()
            .await
            .map_err(|_| UNREADABLE)?;
        match roles.iter().find(|candidate| candidate.id == role) {
            None => Err(SendError::Refused("the role does not exist")),
            Some(role) if role.managed || role.permissions.intersects(POWERS) => Err(
                SendError::Refused("the role has admin or moderation powers, or is managed"),
            ),
            Some(_) => Ok(()),
        }
    }
}

const UNREADABLE: SendError = SendError::Temporary("Discord's answer could not be read");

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
            self.create(channel.id, None, message).await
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
        Box::pin(self.create(channel, reply_to, message))
    }
}

impl ChannelHistory for Rest {
    fn before(
        &self,
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
    ) -> Boxed<'_, Result<Vec<SecretString>, SendError>> {
        Box::pin(async move {
            let messages = self
                .client
                .channel_messages(channel)
                .before(message)
                .limit(HISTORY_LIMIT)
                .await
                .map_err(|error| send_error(&error))?
                .models()
                .await
                .map_err(|_| UNREADABLE)?;
            Ok(messages
                .into_iter()
                .take(HISTORY_LIMIT.into())
                .filter(|message| {
                    !message.author.bot
                        && message.webhook_id.is_none()
                        && matches!(message.kind, MessageType::Regular | MessageType::Reply)
                })
                .map(|message| message.content.into())
                .collect())
        })
    }
}

impl OfficerNotices for Rest {
    fn notify<'a>(&'a self, message: &'a Outgoing) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            let channel = self
                .officer_channel
                .ok_or(SendError::Refused("the officer channel is not set up"))?;
            self.create(channel, None, message).await
        })
    }
}

impl RoleChanges for Rest {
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
            self.client
                .interaction(to.application_id)
                .create_response(to.id, &to.token, response)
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
