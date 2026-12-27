//! Measures, on a TEST server, what message text Discord sends the bot. It reports only counts
//! and booleans, never text. CONTRIBUTING.md says how to run it.

use crate::{
    config::{ConfigError, Reader},
    discord::{self, rest},
    error::Failure,
    outbound,
};
use secrecy::SecretString;
use std::{fmt, process::ExitCode, time::Duration};
use tokio::time;
use twilight_gateway::{Event, EventTypeFlags, Intents, StreamExt as _, queue::InMemoryQueue};
use twilight_model::{
    channel::Message,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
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

/// Messages from other people that do not mention the bot, and how many carried content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub messages: u32,
    pub with_content: u32,
}

impl Tally {
    /// Discord always sends a bot the content of its own messages and of those that mention it,
    /// reply pings included, so they say nothing about the setting.
    fn count(&mut self, message: &Message, bot: Id<UserMarker>) {
        let mentioned = message.mentions.iter().any(|mention| mention.id == bot);
        if mentioned || message.author.id == bot {
            return;
        }
        self.messages += 1;
        // Everything that the Message Content setting covers.
        let has_content = !message.content.is_empty()
            || !message.embeds.is_empty()
            || !message.attachments.is_empty()
            || !message.components.is_empty()
            || message.poll.is_some();
        self.with_content += u32::from(has_content);
    }

    const fn verdict(self) -> &'static str {
        match self {
            Self { messages: 0, .. } => "unknown, no messages seen",
            Self {
                with_content: 0, ..
            } => "no",
            _ => "yes",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// The portal's Message Content setting. While it is off, the other lines prove nothing.
    pub setting_on: bool,
    pub live: Tally,
    pub history: Tally,
}

impl Report {
    /// Whether the check could answer both questions.
    #[must_use]
    pub const fn is_conclusive(&self) -> bool {
        self.setting_on && self.live.messages > 0 && self.history.messages > 0
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "message_content_setting_on: {}", self.setting_on)?;
        writeln!(f, "message_content_intent_requested: false")?;
        for (name, tally) in [("live", self.live), ("history", self.history)] {
            writeln!(f, "{name}_messages_without_mention: {}", tally.messages)?;
            writeln!(f, "{name}_messages_with_content: {}", tally.with_content)?;
            writeln!(f, "{name}_content_received: {}", tally.verdict())?;
        }
        write!(f, "conclusive: {}", self.is_conclusive())
    }
}

/// Counts live messages until `watched` resolves, then looks at the history.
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

    let (bot, live) = watch(check, watched).await?;

    let messages = http
        .channel_messages(check.channel)
        .limit(10)
        .await
        .map_err(|_| Failure("the channel's history could not be fetched"))?
        .models()
        .await
        .map_err(|_| Failure("the channel's history could not be read"))?;
    let mut history = Tally::default();
    for message in &messages {
        history.count(message, bot);
    }
    Ok(Report {
        setting_on,
        live,
        history,
    })
}

async fn watch(
    check: &Check,
    watched: impl Future<Output = ()>,
) -> Result<(Id<UserMarker>, Tally), Failure> {
    let mut shard = discord::shard(
        &check.token,
        INTENTS,
        InMemoryQueue::default(),
        check.gateway_url.as_deref(),
    );
    let mut bot = None;
    let mut tally = Tally::default();
    let watching = async {
        while let Some(item) = shard.next_event(EVENTS).await {
            match item {
                Ok(Event::Ready(ready)) => bot = Some(ready.user.id),
                Ok(Event::MessageCreate(message))
                    if message.guild_id == Some(check.guild)
                        && message.channel_id == check.channel =>
                {
                    if let Some(bot) = bot {
                        tally.count(&message, bot);
                    }
                }
                Ok(_) => {}
                Err(error) => tracing::warn!("{}", discord::describe(&error)),
            }
        }
    };
    tokio::select! {
        () = watching => return Err(Failure("Discord refused the connection")),
        () = watched => {}
    }
    discord::close(&mut shard).await;
    let bot = bot.ok_or(Failure("the connection to Discord was not ready in time"))?;
    Ok((bot, tally))
}

#[allow(clippy::print_stdout, clippy::print_stderr)] // A command-line tool.
pub async fn main(get: &dyn Fn(&str) -> Option<String>) -> ExitCode {
    let check = match Check::load(get) {
        Ok(check) => check,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    eprintln!(
        "Watching for {} seconds. Post text in the test channel without mentioning the bot.",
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
