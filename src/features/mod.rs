//! What a feature is, and the one list of them.

pub mod mentions;
pub mod roles;
pub mod verification;

use crate::{
    Boxed,
    clock::Clock,
    config::Reader,
    error::Failure,
    outbound::{InteractionReplies, MailSender, MemberLookup, Outbound, ServerMembers},
    store::{Migrations, Store},
};
use std::{fmt, sync::Arc};
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::Message,
    gateway::{
        Intents,
        payload::incoming::{MemberAdd, MemberRemove, MemberUpdate},
    },
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

pub const MIGRATIONS: Migrations<'static> = &[
    (verification::NAME, verification::MIGRATIONS),
    (roles::NAME, roles::MIGRATIONS),
    (mentions::NAME, mentions::MIGRATIONS),
];

/// Lets every feature read its own settings and register itself.
pub fn register(reader: &mut Reader<'_>, registry: &mut Registry) {
    verification::register(reader, registry);
    roles::register(reader, registry);
    mentions::register(reader, registry);
}

/// What the features contribute at startup.
#[derive(Default)]
pub struct Registry {
    pub features: Vec<Arc<dyn Feature>>,
    /// Sends email. Without one, sending fails with a clear error.
    pub mail: Option<Arc<dyn MailSender>>,
    /// Looks up memberships. Without one, a lookup fails with a clear error.
    pub member_lookup: Option<Arc<dyn MemberLookup>>,
    /// Where officer notices go. Without one, a notice fails with a clear error.
    pub officer_channel: Option<Id<ChannelMarker>>,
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
    pub member_lookup: Arc<dyn MemberLookup>,
}

/// Something that happened on Discord, already checked to come from the configured server.
#[derive(Clone, Debug)]
pub enum Incoming {
    /// A button or form whose `custom_id` starts with the feature's name. In a DM it carries no
    /// server member: fetch it, and check it again before any change.
    Interaction(Arc<Interaction>),
    /// A person directly @mentioned the bot.
    Mention(Arc<Message>),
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
