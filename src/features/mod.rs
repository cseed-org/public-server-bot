//! What a feature is, and the one list of them.

pub mod mentions;
pub mod roles;
pub mod verification;

use crate::{
    Boxed,
    clock::Clock,
    config::Reader,
    dashboard::Dashboard,
    error::{Failure, SendError},
    health::Vitals,
    officer_channel::Audience,
    outbound::{
        AccountList, ChannelHistory, InteractionReplies, MailSender, MemberLookup, Outbound,
        ServerMembers,
    },
    services::Services,
    settings,
    store::{Migrations, Store},
};
use std::{fmt, sync::Arc};
use twilight_model::{
    application::{
        command::{Command, CommandOption, CommandType},
        interaction::{Interaction, InteractionData},
    },
    gateway::{
        Intents,
        payload::incoming::{MemberAdd, MemberRemove, MemberUpdate},
    },
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
    },
};

pub const MIGRATIONS: Migrations<'static> = &[
    (verification::NAME, verification::MIGRATIONS),
    (roles::NAME, roles::MIGRATIONS),
    (mentions::NAME, mentions::MIGRATIONS),
    (settings::NAME, settings::MIGRATIONS),
];

/// Lets every feature read its own settings and register itself.
pub fn register(reader: &mut Reader<'_>, registry: &mut Registry) {
    verification::register(reader, registry);
    roles::register(reader, registry);
    mentions::register(reader, registry);
}

/// Takes the latest result of answering in threads.
pub type ThreadAlert = Arc<dyn Fn(&Result<(), SendError>) + Send + Sync>;

/// What the features contribute at startup.
#[derive(Default)]
pub struct Registry {
    pub features: Vec<Arc<dyn Feature>>,
    /// Set before the features register. Build HTTP clients and addresses with it, so that
    /// end-to-end tests can replace a service.
    pub services: Services,
    /// Sends email. Without one, sending fails with a clear error.
    pub mail: Option<Arc<dyn MailSender>>,
    /// Looks up memberships. Without one, a lookup fails with a clear error.
    pub member_lookup: Option<Arc<dyn MemberLookup>>,
    /// Takes members' Discord accounts. Without one, sending them fails with a clear error.
    pub account_list: Option<Arc<dyn AccountList>>,
    /// Tells officers when the bot cannot answer in threads, and when it can again. Set by the
    /// feature that owns the officers' alerts.
    pub thread_alert: Option<ThreadAlert>,
    /// Where officer notices go. Without one, a notice fails with a clear error.
    pub officer_channel: Option<Id<ChannelMarker>>,
    /// Who may see that channel. Notices are held back while anyone else can.
    pub officer_audience: Audience,
    /// Who counts as an officer.
    pub officer_role: Option<Id<RoleMarker>>,
    /// The officer dashboard. If it is set up, owners can change settings there.
    pub dashboard: Option<Dashboard>,
}

impl fmt::Debug for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.features.iter().map(|feature| feature.name());
        f.debug_list().entries(names).finish()
    }
}

/// Everything a feature may use. It cannot reach Discord or email except through this.
#[derive(Clone)]
pub struct Context {
    pub guild: Id<GuildMarker>,
    pub store: Store,
    pub clock: Arc<dyn Clock>,
    /// Every change outside the bot. Practice mode is enforced inside it.
    pub outbound: Outbound,
    /// Private answers to the person who pressed a button or sent a form.
    pub interactions: Arc<dyn InteractionReplies>,
    pub members: Arc<dyn ServerMembers>,
    /// What was said before a direct @mention. See the rules on the trait.
    pub history: Arc<dyn ChannelHistory>,
    pub member_lookup: Arc<dyn MemberLookup>,
    /// What the health check last saw.
    pub vitals: Arc<Vitals>,
}

/// A message in which a person directly @mentioned the bot.
///
/// It holds nothing else from the message. A reply or a forward carries other people's messages
/// inside it, and they did not mention the bot.
#[derive(Clone, PartialEq, Eq)]
pub struct Mention {
    pub message: Id<MessageMarker>,
    pub channel: Id<ChannelMarker>,
    pub author: Id<UserMarker>,
    /// What the person typed, without the mention of the bot. Never log or store it.
    pub text: String,
}

impl fmt::Debug for Mention {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mention")
            .field("message", &self.message)
            .field("channel", &self.channel)
            .field("author", &self.author)
            .finish_non_exhaustive()
    }
}

/// Something that happened on Discord, already checked to come from the configured server.
#[derive(Clone, Debug)]
pub enum Incoming {
    /// A button or form whose `custom_id` starts with the feature's name, or one of its slash
    /// commands. In a DM it carries no server member: fetch it, and check it again before any
    /// change.
    Interaction(Arc<Interaction>),
    /// A person directly @mentioned the bot.
    Mention(Arc<Mention>),
    MemberJoined(Arc<MemberAdd>),
    MemberUpdated(Arc<MemberUpdate>),
    MemberLeft(Arc<MemberRemove>),
}

pub trait Feature: Send + Sync {
    /// Also the prefix of its `custom_id`s, tables and settings.
    fn name(&self) -> &'static str;

    /// Live events it needs beyond `GUILDS`. See `discord::FORBIDDEN_INTENTS`.
    fn intents(&self) -> Intents {
        Intents::empty()
    }

    /// Its slash commands, built with [`officer_command`]. They are set on the server once, at
    /// every start. Handlers must still check the officer role: server admins can show a command
    /// to anyone.
    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }

    /// Handles one event, outside the gateway loop and at the same time as others. Discord may
    /// repeat an event, and drops an interaction that has no first response within 3 seconds.
    fn handle<'a>(
        &'a self,
        incoming: Incoming,
        context: &'a Context,
    ) -> Boxed<'a, Result<(), Failure>>;

    /// Long-running jobs, started once. They are dropped when the bot stops, so save what they
    /// are about to do first. If one ends, the bot stops: loop forever.
    fn tasks(&self, _context: &Context) -> Vec<Boxed<'static, ()>> {
        Vec::new()
    }

    /// Ends what is under way outside the handlers. It runs when the bot stops, after the jobs were
    /// dropped and the handlers have finished, and it is cut off after a few seconds.
    fn finish(&self, _context: &Context) -> Boxed<'static, ()> {
        Box::pin(async {})
    }
}

/// Who sees a slash command by default: people who may already give out roles.
pub const OFFICER_PERMISSIONS: Permissions = Permissions::MANAGE_ROLES;

/// Builds a slash command that only officers see. `name` is `feature-action`, in lower case.
#[must_use]
#[allow(deprecated)] // The type has a deprecated field that has to be named.
pub fn officer_command(name: &str, description: &str, options: Vec<CommandOption>) -> Command {
    Command {
        application_id: None,
        contexts: None,
        default_member_permissions: Some(OFFICER_PERMISSIONS),
        description: description.to_owned(),
        description_localizations: None,
        dm_permission: None,
        guild_id: None,
        id: None,
        integration_types: None,
        kind: CommandType::ChatInput,
        name: name.to_owned(),
        name_localizations: None,
        nsfw: None,
        options,
        version: Id::new(1),
    }
}

/// The name of the feature that an interaction belongs to: what comes before the first `:` of a
/// `custom_id`, or before the first `-` of a command's name.
#[must_use]
pub fn owner(interaction: &Interaction) -> Option<&str> {
    if let Some(InteractionData::ApplicationCommand(command)) = &interaction.data {
        return command.name.split_once('-').map(|(feature, _)| feature);
    }
    parse_custom_id(interaction).map(|(feature, _)| feature)
}

/// Builds the `custom_id` of a button or form: `feature:action`. Discord allows 100 characters.
#[must_use]
pub fn custom_id(feature: &str, action: &str) -> String {
    format!("{feature}:{action}")
}

/// Splits an interaction's `custom_id` into the feature's name and its action.
#[must_use]
pub fn parse_custom_id(interaction: &Interaction) -> Option<(&str, &str)> {
    let id = match interaction.data.as_ref()? {
        InteractionData::MessageComponent(data) => &data.custom_id,
        InteractionData::ModalSubmit(data) => &data.custom_id,
        _ => return None,
    };
    id.split_once(':')
}
