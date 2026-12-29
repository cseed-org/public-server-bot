//! The live connection to Discord.

mod dispatch;
mod identify;
mod permissions;
#[cfg(test)]
pub(crate) use identify::LONGEST_WAIT as LONGEST_SIGN_IN_WAIT;
pub mod rest;

use crate::{
    features::{Context, Feature, Incoming, Mention},
    health,
    officer_channel::OfficerChannel,
    store::Store,
};
use dispatch::Dispatcher;
use futures_util::StreamExt as _;
use identify::IdentifyQueue;
use secrecy::{ExposeSecret as _, SecretString};
use std::{fmt, path::PathBuf, sync::Arc, time::Duration};
use tokio::time::{self, Instant, MissedTickBehavior};
use twilight_gateway::{
    CloseFrame, ConfigBuilder, Event, EventTypeFlags, Intents, Message as Frame, Shard, ShardId,
    error::{ReceiveMessageError, ReceiveMessageErrorType},
    queue::Queue,
};
use twilight_model::{
    channel::{Message, message::MessageType},
    gateway::payload::incoming::GuildCreate,
    id::{
        Id,
        marker::{GuildMarker, UserMarker},
    },
};

/// What the bot always asks for. Features add their own.
pub const BASE_INTENTS: Intents = Intents::GUILDS;

/// No feature may ask for these. The bot must not receive direct messages, or the text of
/// messages that do not mention it.
pub const FORBIDDEN_INTENTS: Intents = Intents::DIRECT_MESSAGES
    .union(Intents::DIRECT_MESSAGE_REACTIONS)
    .union(Intents::DIRECT_MESSAGE_TYPING)
    .union(Intents::DIRECT_MESSAGE_POLLS)
    .union(Intents::MESSAGE_CONTENT)
    .union(Intents::GUILD_PRESENCES);

/// Every other event is dropped by its name, before its contents are read.
const EVENTS: EventTypeFlags = EventTypeFlags::READY
    .union(EventTypeFlags::RESUMED)
    .union(EventTypeFlags::GUILD_CREATE)
    .union(EventTypeFlags::GUILD_DELETE)
    .union(EventTypeFlags::CHANNEL_UPDATE)
    .union(EventTypeFlags::CHANNEL_DELETE)
    .union(EventTypeFlags::ROLE_CREATE)
    .union(EventTypeFlags::ROLE_UPDATE)
    .union(EventTypeFlags::ROLE_DELETE)
    .union(EventTypeFlags::INTERACTION_CREATE)
    .union(EventTypeFlags::MEMBER_ADD)
    .union(EventTypeFlags::MEMBER_UPDATE)
    .union(EventTypeFlags::MEMBER_REMOVE)
    .union(EventTypeFlags::MESSAGE_CREATE);

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// The bot is unhealthy once more health checks than this have passed without an answer from the
/// database. Checks are counted, not time: if the whole bot stood still, that is one late check.
const DATABASE_PATIENCE: u32 = 3;

/// Whether a person @mentioned the bot itself, in `guild`.
///
/// Replying to the bot puts it in `mentions` without the person typing a mention, so the text
/// must hold one too. Mentions of a role or of everyone never name the bot in either place.
#[must_use]
pub fn mentions_bot(message: &Message, bot: Id<UserMarker>, guild: Id<GuildMarker>) -> bool {
    message.guild_id == Some(guild)
        && !message.author.bot
        && message.webhook_id.is_none()
        && matches!(message.kind, MessageType::Regular | MessageType::Reply)
        && message.mentions.iter().any(|mention| mention.id == bot)
        && [format!("<@{bot}>"), format!("<@!{bot}>")]
            .iter()
            .any(|mention| message.content.contains(mention))
}

#[derive(Debug)]
pub struct Gateway {
    pub token: SecretString,
    pub health_file: PathBuf,
    /// Stop, so that Docker restarts the bot, after this long without hearing from Discord.
    /// Even a quiet server answers a heartbeat about every 41 seconds.
    pub silence_limit: Duration,
    /// How often to check the database and refresh the health file. Shorter than the silence limit.
    pub health_interval: Duration,
    /// A fake server's address in tests. `None` connects to Discord.
    pub url: Option<String>,
    /// See `Config::settings_fit`.
    pub settings_fit: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GatewayError {
    /// Discord refused the connection for good, for example because of a wrong token. Trying
    /// again would only use up sign-ins.
    Refused,
    Silent,
    /// A feature's long-running job ended.
    TaskEnded,
    /// The database thread ended. Only a restart brings it back.
    DatabaseEnded,
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refused => {
                "Discord refused the connection; check the bot token and the portal's intents, \
                 then restart the bot"
            }
            Self::Silent => "nothing was heard from Discord for too long",
            Self::TaskEnded => "a background job stopped",
            Self::DatabaseEnded => "the database stopped",
        })
    }
}

impl std::error::Error for GatewayError {}

/// The intents to request, without any that are forbidden.
#[must_use]
pub fn intents(features: &[Arc<dyn Feature>]) -> Intents {
    features
        .iter()
        .fold(BASE_INTENTS, |all, feature| all | feature.intents())
        - FORBIDDEN_INTENTS
}

/// Builds a connection. It reconnects and resumes by itself for as long as it is polled.
pub(crate) fn shard<Q: Queue + Unpin>(
    token: &SecretString,
    intents: Intents,
    queue: Q,
    url: Option<&str>,
) -> Shard<Q> {
    let mut config = ConfigBuilder::new(token.expose_secret().to_owned(), intents);
    if let Some(url) = url {
        config = config.proxy_url(url.to_owned());
    }
    Shard::with_config(ShardId::ONE, config.queue(queue).build())
}

/// Describes an error without its own text, which can hold a whole event, messages included.
pub(crate) const fn describe(error: &ReceiveMessageError) -> &'static str {
    match error.kind() {
        ReceiveMessageErrorType::Deserializing { .. } => "an event could not be read",
        ReceiveMessageErrorType::Reconnect => "reconnecting failed; trying again",
        _ => "the connection reported an error",
    }
}

/// Says goodbye, so that Discord shows the bot offline at once.
pub(crate) async fn close<Q: Queue + Unpin>(shard: &mut Shard<Q>) {
    if !shard.state().is_identified() {
        return;
    }
    shard.close(CloseFrame::NORMAL);
    let closed = async {
        while let Some(item) = shard.next().await {
            if matches!(item, Ok(Frame::Close(_))) {
                break;
            }
        }
    };
    if time::timeout(CLOSE_TIMEOUT, closed).await.is_err() {
        tracing::warn!("Discord did not confirm the disconnect in time");
    }
}

/// The text without mentions of the bot itself. Those of others stay.
fn without_mention(text: &str, bot: Option<Id<UserMarker>>) -> String {
    let Some(bot) = bot else {
        return text.to_owned();
    };
    let text = text.replace(&format!("<@{bot}>"), " ");
    text.replace(&format!("<@!{bot}>"), " ").trim().to_owned()
}

/// What the events so far say about the connection.
#[derive(Debug)]
struct Session {
    guild: Id<GuildMarker>,
    bot: Option<Id<UserMarker>>,
    guild_available: bool,
}

impl Session {
    /// Notes what the event says, and returns it if the features should see it.
    fn read(&mut self, event: Event) -> Option<Incoming> {
        match event {
            Event::Ready(ready) => {
                self.bot = Some(ready.user.id);
                self.guild_available = false;
                if ready.guilds.iter().any(|joined| joined.id == self.guild) {
                    tracing::info!("connected to Discord");
                } else {
                    tracing::error!("the bot is not in the server that DISCORD_GUILD_ID names");
                }
            }
            Event::Resumed => tracing::info!("connection to Discord resumed"),
            Event::GuildCreate(created) if created.id() == self.guild => {
                self.guild_available = matches!(*created, GuildCreate::Available(_));
            }
            Event::GuildDelete(deleted) if deleted.id == self.guild => {
                self.guild_available = false;
                tracing::warn!("the server is unavailable, or the bot was removed from it");
            }
            // Without a server, it comes from the bot's own message in a DM.
            Event::InteractionCreate(interaction)
                if interaction.guild_id.is_none_or(|guild| guild == self.guild) =>
            {
                return Some(Incoming::Interaction(Arc::new((*interaction).0)));
            }
            Event::MessageCreate(message)
                if self
                    .bot
                    .is_some_and(|bot| mentions_bot(&message, bot, self.guild)) =>
            {
                return Some(Incoming::Mention(Arc::new(Mention {
                    message: message.id,
                    channel: message.channel_id,
                    author: message.author.id,
                    text: without_mention(&message.content, self.bot),
                })));
            }
            Event::MemberAdd(member) if member.guild_id == self.guild => {
                return Some(Incoming::MemberJoined(member.into()));
            }
            Event::MemberUpdate(member) if member.guild_id == self.guild => {
                return Some(Incoming::MemberUpdated(member.into()));
            }
            Event::MemberRemove(member) if member.guild_id == self.guild => {
                return Some(Incoming::MemberLeft(member.into()));
            }
            _ => {}
        }
        None
    }
}

/// Whether an event may have changed who can see the officer channel. A category passes its
/// settings on by changing its channels, so its own events do not matter.
fn concerns(event: &Event, channel: &OfficerChannel, guild: Id<GuildMarker>) -> bool {
    match event {
        // A new connection: earlier events may be lost.
        Event::GuildCreate(created) => created.id() == guild,
        Event::ChannelUpdate(updated) => updated.id == channel.id,
        Event::ChannelDelete(deleted) => deleted.id == channel.id,
        // Any role may be able to see it.
        Event::RoleCreate(created) => created.guild_id == guild,
        Event::RoleUpdate(updated) => updated.guild_id == guild,
        Event::RoleDelete(deleted) => deleted.guild_id == guild,
        _ => false,
    }
}

async fn check_officer_channel(channel: Option<&OfficerChannel>) {
    match channel {
        Some(channel) => channel.check_when_due().await,
        None => std::future::pending().await,
    }
}

/// Waits, then asks the database what is wrong with it.
async fn check_database(store: &Store, wait: Duration) -> Option<&'static str> {
    time::sleep(wait).await;
    store.problem().await
}

/// Runs until `shutdown` resolves or the bot has to stop. It only reads events: features handle
/// them elsewhere, because a slow handler here would stop the heartbeats.
pub async fn run(
    gateway: &Gateway,
    features: Vec<Arc<dyn Feature>>,
    context: Context,
    shutdown: impl Future<Output = ()>,
) -> Result<(), GatewayError> {
    let queue = IdentifyQueue {
        store: context.store.clone(),
        clock: context.clock.clone(),
    };
    let mut shard = shard(
        &gateway.token,
        intents(&features),
        queue,
        gateway.url.as_deref(),
    );
    let mut session = Session {
        guild: context.guild,
        bot: None,
        guild_available: false,
    };
    let (store, vitals) = (context.store.clone(), context.vitals.clone());
    // A long job, such as a backup, can keep the database busy. The loop never waits for the
    // answer, and only counts the health checks since one last came.
    let checking = check_database(&store, gateway.health_interval);
    tokio::pin!(checking);
    let mut answer = None;
    let mut unanswered = 0;
    let mut problem = None;
    let officer_channel = context.outbound.officer_channel().cloned();
    let officer_channel = officer_channel.as_deref();
    let watching = check_officer_channel(officer_channel);
    tokio::pin!(watching);
    let mut dispatcher = Dispatcher::start(features, context);
    let mut healthy = false;
    let mut connected = false;
    let mut heard = Instant::now();
    let mut tick = time::interval(gateway.health_interval);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tokio::pin!(shutdown);

    let result = loop {
        let mut ticked = false;
        tokio::select! {
            () = &mut shutdown => {
                close(&mut shard).await;
                break Ok(());
            }
            () = store.ended() => break Err(GatewayError::DatabaseEnded),
            () = dispatcher.task_ended() => break Err(GatewayError::TaskEnded),
            _ = tick.tick() => {
                ticked = true;
                unanswered += 1;
                if heard.elapsed() >= gateway.silence_limit {
                    break Err(GatewayError::Silent);
                }
            }
            latest = &mut checking => {
                answer = latest;
                unanswered = 0;
                checking.set(check_database(&store, gateway.health_interval));
            }
            () = &mut watching => watching.set(check_officer_channel(officer_channel)),
            item = shard.next() => match item {
                None => break Err(GatewayError::Refused),
                Some(Ok(Frame::Text(text))) => {
                    heard = Instant::now();
                    match twilight_gateway::parse(text, EVENTS) {
                        Ok(Some(event)) => {
                            let event = event.into();
                            if let Some(channel) = officer_channel
                                && concerns(&event, channel, session.guild)
                            {
                                channel.note_change();
                            }
                            if let Some(incoming) = session.read(event) {
                                dispatcher.dispatch(incoming);
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            tracing::warn!("{}", describe(&error));
                            // It may have been about the officer channel.
                            if let Some(channel) = officer_channel {
                                channel.note_change();
                            }
                        }
                    }
                }
                Some(Ok(Frame::Close(frame))) => {
                    let code = frame.map(|frame| frame.code);
                    tracing::warn!(?code, "disconnected from Discord");
                }
                Some(Err(error)) => tracing::warn!("{}", describe(&error)),
            },
        }
        let was_connected = std::mem::replace(&mut connected, shard.state().is_identified());
        if was_connected != connected
            && let Some(channel) = officer_channel
        {
            channel.note_connection(connected);
        }
        let late = (unanswered > DATABASE_PATIENCE).then_some("it does not answer");
        let now_problem = late.or(answer);
        if now_problem != problem {
            problem = now_problem;
            match problem {
                Some(reason) => tracing::error!("the database does not work: {reason}"),
                None => tracing::info!("the database works again"),
            }
        }
        vitals.note(connected, problem.is_none());
        let now_healthy = connected
            && gateway.settings_fit
            && session.guild_available
            && problem.is_none()
            && officer_channel.is_none_or(OfficerChannel::is_private);
        if ticked || now_healthy != healthy {
            healthy = now_healthy;
            record_health(gateway, healthy);
        }
    };
    record_health(gateway, false);
    dispatcher.finish().await;
    result
}

fn record_health(gateway: &Gateway, healthy: bool) {
    if let Err(error) = health::record(&gateway.health_file, healthy) {
        tracing::warn!(kind = ?error.kind(), "the health file could not be updated");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Boxed,
        officer_channel::{Audience, ChannelPrivacy, NotPrivate},
    };
    use serde_json::json;
    use twilight_model::{
        channel::Channel,
        gateway::payload::incoming::{ChannelDelete, ChannelUpdate},
    };

    struct Private;

    impl ChannelPrivacy for Private {
        fn check<'a>(&'a self, _: &'a Audience) -> Boxed<'a, Result<(), NotPrivate>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// Each check holds officer notices back. If every event caused one, they would hardly go out.
    #[test]
    fn of_all_channels_only_the_officer_channel_causes_a_check() {
        let officers = OfficerChannel::new(Id::new(300), Audience::default(), Arc::new(Private));
        let concerns = |event| concerns(&event, &officers, Id::new(200));
        for (id, expected) in [("300", true), ("301", false)] {
            let channel = json!({"id": id, "type": 0});
            let channel: Channel = serde_json::from_value(channel).unwrap();
            let updated = ChannelUpdate(channel.clone());
            assert_eq!(concerns(Event::ChannelUpdate(updated.into())), expected);
            let deleted = ChannelDelete(channel);
            assert_eq!(concerns(Event::ChannelDelete(deleted.into())), expected);
        }
        assert!(!concerns(Event::Resumed));
    }

    /// Docker kills a bot that takes longer to stop than this.
    #[test]
    fn stopping_fits_in_the_grace_period() {
        let compose = include_str!("../../compose.yaml");
        let mut lines = compose.lines().map(str::trim);
        let grace = lines.find_map(|line| line.strip_prefix("stop_grace_period: "));
        let grace: u64 = grace.unwrap().strip_suffix('s').unwrap().parse().unwrap();
        // The handlers, then the features. The rest is for the database and slow computers.
        let longest = CLOSE_TIMEOUT + dispatch::FINISH_LIMIT * 2;
        assert!(longest + Duration::from_secs(5) <= Duration::from_secs(grace));
    }
}
