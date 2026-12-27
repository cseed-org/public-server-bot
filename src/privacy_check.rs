//! Measures, on a TEST server, what message text Discord sends the bot. It reports only counts
//! and booleans, never text. CONTRIBUTING.md says how to run it.

use crate::{
    app,
    config::{ConfigError, Reader},
    discord::{self, rest},
    error::Failure,
    outbound,
};
use secrecy::SecretString;
use std::{fmt, process::ExitCode, time::Duration};
use tokio::time;
use twilight_gateway::{
    Event, EventTypeFlags, Intents, StreamExt as _, error::ReceiveMessageErrorType,
    queue::InMemoryQueue,
};
use twilight_model::{
    channel::{Message, message::MessageType},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker},
    },
    oauth::ApplicationFlags,
};

/// The live intents that the @mention feature would use. `MESSAGE_CONTENT` is left out on purpose.
pub const INTENTS: Intents = Intents::GUILDS.union(Intents::GUILD_MESSAGES);

const EVENTS: EventTypeFlags = EventTypeFlags::READY.union(EventTypeFlags::MESSAGE_CREATE);

const WATCH: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub struct Check {
    pub token: SecretString,
    pub guild: Id<GuildMarker>,
    pub channel: Id<ChannelMarker>,
    /// Fake servers' addresses in tests. `None` connects to Discord.
    pub gateway_url: Option<String>,
    pub http_host: Option<String>,
}

impl Check {
    pub fn load(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let mut reader = Reader::new(get);
        if reader.text("PRIVACY_CHECK_TEST_SERVER").as_deref() != Some("yes") {
            reader.problem(
                "PRIVACY_CHECK_TEST_SERVER",
                "must be yes, to confirm that this is a test server",
            );
        }
        let token = reader.secret("DISCORD_TOKEN_FILE");
        let guild: Option<Id<GuildMarker>> = reader.id("PRIVACY_CHECK_GUILD_ID");
        let channel = reader.id("PRIVACY_CHECK_CHANNEL_ID");
        if guild.is_some_and(|guild| Some(guild.to_string()) == reader.text("DISCORD_GUILD_ID")) {
            reader.problem("PRIVACY_CHECK_GUILD_ID", "is the bot's real server");
        }
        match (token, guild, channel, reader.finish()) {
            (Some(token), Some(guild), Some(channel), problems) if problems.is_empty() => {
                Ok(Self {
                    token,
                    guild,
                    channel,
                    gateway_url: None,
                    http_host: None,
                })
            }
            (.., problems) => Err(problems),
        }
    }
}

/// What one message showed. Never its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    id: Id<MessageMarker>,
    /// In the message, or in one inside it.
    has_content: bool,
    /// Written by a person, so the history can prove that it held content.
    ordinary: bool,
}

/// A message that mentions the bot and answers or forwards another person's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Nested {
    /// The other person's message.
    id: Id<MessageMarker>,
    has_content: bool,
}

#[derive(Debug, Default)]
struct Watched {
    /// Messages from other people that do not mention the bot.
    others: Vec<Seen>,
    nested: Vec<Nested>,
    /// Any of these could have held text.
    unreadable: u32,
}

impl Watched {
    /// Content counts in any kind of message. Other kinds than ordinary ones, such as the notice
    /// that someone joined, prove nothing when they arrive without it.
    fn note(&mut self, message: &Message, bot: Id<UserMarker>) {
        let ordinary = matches!(message.kind, MessageType::Regular | MessageType::Reply);
        if !may_always_read(message, bot) {
            self.others.push(Seen {
                id: message.id,
                has_content: holds_content(message, bot),
                ordinary,
            });
        } else if message.author.id != bot
            && let Some(nested) = nested(message, bot)
            && (ordinary || nested.has_content)
        {
            self.nested.push(nested);
        }
    }
}

/// Discord always sends a bot the content of its own messages and of those that mention it, reply
/// pings included, so they say nothing about the setting.
fn may_always_read(message: &Message, bot: Id<UserMarker>) -> bool {
    message.author.id == bot || message.mentions.iter().any(|mention| mention.id == bot)
}

/// Everything that the Message Content setting covers. It does not cover stickers. The text of
/// these two notices is only the name of a thread or channel, which the bot may know.
fn has_content(message: &Message) -> bool {
    let name_only = matches!(
        message.kind,
        MessageType::ThreadCreated | MessageType::ChannelNameChange
    );
    !name_only
        && (!message.content.is_empty()
            || !message.embeds.is_empty()
            || !message.attachments.is_empty()
            || !message.components.is_empty()
            || message.poll.is_some())
}

/// Whether the message, or one inside it, carries content that the bot may not read anyway.
fn holds_content(message: &Message, bot: Id<UserMarker>) -> bool {
    !may_always_read(message, bot) && has_content(message) || has_nested_content(message, bot)
}

/// The same for only the replied-to and forwarded messages inside this one, and those inside them.
fn has_nested_content(message: &Message, bot: Id<UserMarker>) -> bool {
    let replied_to = message.referenced_message.as_deref();
    let forwarded = message.message_snapshots.iter().any(|snapshot| {
        let message = &snapshot.message;
        let mentioned = message.mentions.iter().any(|mention| mention.id == bot);
        !mentioned
            && (!message.content.is_empty()
                || !message.embeds.is_empty()
                || !message.attachments.is_empty()
                || !message.components.is_empty())
    });
    forwarded || replied_to.is_some_and(|other| holds_content(other, bot))
}

fn nested(message: &Message, bot: Id<UserMarker>) -> Option<Nested> {
    let id = message.reference.as_ref()?.message_id?;
    let replied_to = message.referenced_message.as_deref();
    let has_content = has_nested_content(message, bot);
    if !has_content && replied_to.is_some_and(|other| may_always_read(other, bot)) {
        return None;
    }
    Some(Nested { id, has_content })
}

/// Messages that hold content for certain, because it arrived or because the history showed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub messages: u32,
    /// How many of them also arrived with it.
    pub received: u32,
}

impl Tally {
    fn add(&mut self, received: bool) {
        self.messages += 1;
        self.received += u32::from(received);
    }

    const fn verdict(self) -> &'static str {
        match self {
            Self { messages: 0, .. } => "unknown",
            Self { received: 0, .. } => "no",
            _ => "yes",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// The portal's Message Content setting. While it is off, the other lines prove nothing.
    pub setting_on: bool,
    /// Live events that could not be read. Any of them could have held text.
    pub unreadable: u32,
    /// Messages without a mention, seen both live and in the history.
    pub compared: u32,
    /// How many of those have content in the history.
    pub history: u32,
    pub live: Tally,
    /// Messages that a message mentioning the bot answers or forwards.
    pub nested: Tally,
}

impl Report {
    fn new(setting_on: bool, watched: &Watched, history: &[Message], bot: Id<UserMarker>) -> Self {
        let mut report = Self {
            setting_on,
            unreadable: watched.unreadable,
            compared: 0,
            history: 0,
            live: Tally::default(),
            nested: Tally::default(),
        };
        // An edited message may not have held its content when it arrived.
        let past = |id| {
            let mut unedited = history
                .iter()
                .filter(|message| message.edited_timestamp.is_none());
            unedited.find(|message| message.id == id)
        };
        for seen in &watched.others {
            let in_history = past(seen.id).filter(|_| seen.ordinary);
            let proven = in_history.is_some_and(|message| holds_content(message, bot));
            report.compared += u32::from(in_history.is_some());
            report.history += u32::from(proven);
            // Content that arrived counts even if the history no longer reaches the message.
            if proven || seen.has_content {
                report.live.add(seen.has_content);
            }
        }
        for nested in &watched.nested {
            let proven = past(nested.id).is_some_and(|message| holds_content(message, bot));
            if proven || nested.has_content {
                report.nested.add(nested.has_content);
            }
        }
        report
    }

    /// Whether the check could say if live messages without a mention carry their content. Content
    /// that arrived is proof by itself. A "no" needs a message that held content for certain, and
    /// that nothing was missed.
    #[must_use]
    pub const fn is_conclusive(&self) -> bool {
        self.live.received > 0 || (self.setting_on && self.unreadable == 0 && self.history > 0)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let history = match (self.compared, self.history) {
            (0, _) => "unknown",
            (_, 0) => "no",
            _ => "yes",
        };
        writeln!(f, "message_content_setting_on: {}", self.setting_on)?;
        writeln!(f, "message_content_intent_requested: false")?;
        writeln!(f, "unreadable_live_events: {}", self.unreadable)?;
        writeln!(f, "messages_seen_live_and_in_history: {}", self.compared)?;
        writeln!(f, "with_content_in_history: {}", self.history)?;
        writeln!(f, "with_content_live: {}", self.live.received)?;
        writeln!(f, "history_content_received: {history}")?;
        writeln!(f, "live_content_received: {}", self.live.verdict())?;
        writeln!(f, "nested_messages_with_content: {}", self.nested.messages)?;
        writeln!(f, "nested_content_received: {}", self.nested.verdict())?;
        write!(f, "conclusive: {}", self.is_conclusive())
    }
}

/// Watches live messages until `watched` resolves, then looks at the history.
pub async fn run(check: &Check, watched: impl Future<Output = ()>) -> Result<Report, Failure> {
    outbound::install_tls();
    let http = rest::client(&check.token, check.http_host.as_deref());
    let application = http
        .current_user_application()
        .await
        .map_err(|_| Failure("the bot's application could not be fetched; check the token"))?
        .model()
        .await
        .map_err(|_| Failure("the bot's application could not be read"))?;
    let setting_on = application.flags.is_some_and(|flags| {
        flags.intersects(
            ApplicationFlags::GATEWAY_MESSAGE_CONTENT
                | ApplicationFlags::GATEWAY_MESSAGE_CONTENT_LIMITED,
        )
    });

    let (bot, seen) = watch(check, watched).await?;

    let messages = http
        .channel_messages(check.channel)
        .limit(10)
        .await
        .map_err(|_| Failure("the channel's history could not be fetched"))?
        .models()
        .await
        .map_err(|_| Failure("the channel's history could not be read"))?;
    Ok(Report::new(setting_on, &seen, &messages, bot))
}

async fn watch(
    check: &Check,
    watched: impl Future<Output = ()>,
) -> Result<(Id<UserMarker>, Watched), Failure> {
    let mut shard = discord::shard(
        &check.token,
        INTENTS,
        InMemoryQueue::default(),
        check.gateway_url.as_deref(),
    );
    let mut bot = None;
    let mut seen = Watched::default();
    let watching = async {
        while let Some(item) = shard.next_event(EVENTS).await {
            match item {
                Ok(Event::Ready(ready)) => bot = Some(ready.user.id),
                Ok(Event::MessageCreate(message))
                    if message.guild_id == Some(check.guild)
                        && message.channel_id == check.channel =>
                {
                    if let Some(bot) = bot {
                        seen.note(&message, bot);
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    if matches!(error.kind(), ReceiveMessageErrorType::Deserializing { .. }) {
                        seen.unreadable += 1;
                    }
                    tracing::warn!("{}", discord::describe(&error));
                }
            }
        }
    };
    tokio::select! {
        () = watching => return Err(Failure("Discord refused the connection")),
        () = watched => {}
    }
    discord::close(&mut shard).await;
    let bot = bot.ok_or(Failure("the connection to Discord was not ready in time"))?;
    Ok((bot, seen))
}

#[allow(clippy::print_stdout, clippy::print_stderr)] // A command-line tool.
pub async fn main(get: &dyn Fn(&str) -> Option<String>) -> ExitCode {
    app::hide_panic_text();
    let check = match Check::load(get) {
        Ok(check) => check,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "Watching for {} seconds. In the test channel, without mentioning the bot, post text, reply \
         to it, and forward it. Then reply to it once more with an @mention of the bot. Do not \
         edit anything, and do not forward the bot's own messages.",
        WATCH.as_secs()
    );
    match run(&check, time::sleep(WATCH)).await {
        Ok(report) => {
            println!("{report}");
            if report.is_conclusive() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
