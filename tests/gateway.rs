use public_server_bot::{
    Boxed,
    discord::{self, Gateway, GatewayError},
    error::Failure,
    features::{Context, Feature, Incoming, Mention, parse_custom_id},
    health, outbound,
    testing::{
        BOT, CHANNEL, Effect, Fakes, GUILD, Logs, PERSON, TOKEN,
        gateway::FakeGateway,
        payloads::{button_json, command_json, form_json, guild, member_json, message, user},
        until, within,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, oneshot},
    task::JoinHandle,
};
use tracing::Level;
use twilight_model::{channel::message::MessageFlags, gateway::Intents, id::Id};

/// Stands for a member's private words. It must never show up in the logs.
const PRIVATE: &str = "private-words";

/// A short time between health checks, to see their effect at once.
const SOON: Duration = Duration::from_millis(50);

struct Bot {
    task: JoinHandle<Result<(), GatewayError>>,
    stop: Option<oneshot::Sender<()>>,
    fakes: Fakes,
}

impl Bot {
    fn start(url: &str, features: Vec<Arc<dyn Feature>>) -> Self {
        Self::with_times(url, features, Duration::from_secs(300), health::INTERVAL)
    }

    fn with_times(
        url: &str,
        features: Vec<Arc<dyn Feature>>,
        silence_limit: Duration,
        health_interval: Duration,
    ) -> Self {
        outbound::install_tls();
        let fakes = Fakes::new();
        let gateway = Gateway {
            token: TOKEN.into(),
            health_file: fakes.dir.path().join("health"),
            silence_limit,
            health_interval,
            url: Some(url.to_owned()),
            settings_fit: true,
        };
        let context = fakes.context.clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let shutdown = async {
                let _ = stopped.await;
            };
            discord::run(&gateway, features, context, shutdown).await
        });
        Self {
            task,
            stop: Some(stop),
            fakes,
        }
    }

    fn health_file(&self) -> PathBuf {
        self.fakes.dir.path().join("health")
    }

    fn stop(&mut self) {
        self.stop.take().unwrap().send(()).unwrap();
    }

    async fn finished(self) -> Result<(), GatewayError> {
        within(self.task).await.unwrap()
    }
}

async fn until_healthy(path: &Path, healthy: bool) {
    until(|| health::is_healthy(path) == healthy).await;
}

fn intents(identify: &Value) -> u64 {
    identify["d"]["intents"].as_u64().unwrap()
}

/// Keeps the mentions it is given.
#[derive(Default)]
struct Mentions(Arc<Mutex<Vec<Mention>>>);

impl Feature for Mentions {
    fn name(&self) -> &'static str {
        "counter"
    }

    fn intents(&self) -> Intents {
        Intents::GUILD_MESSAGES | Intents::MESSAGE_CONTENT | Intents::DIRECT_MESSAGES
    }

    fn handle<'a>(&'a self, incoming: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        if let Incoming::Mention(mention) = incoming {
            self.0.lock().unwrap().push((*mention).clone());
        }
        Box::pin(async { Ok(()) })
    }
}

/// Notes what it is given. Its button "crash" panics, "fail" fails and "slow" waits.
struct Recorder {
    name: &'static str,
    seen: Seen,
    /// Lets the button "slow" finish.
    release: Arc<Notify>,
}

impl Feature for Recorder {
    fn name(&self) -> &'static str {
        self.name
    }

    fn handle<'a>(&'a self, incoming: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            let what = match &incoming {
                Incoming::Interaction(interaction) => {
                    let action =
                        parse_custom_id(interaction).map_or("command", |(_, action)| action);
                    match action {
                        "crash" => panic!("synthetic"),
                        "fail" => return Err(Failure("synthetic failure")),
                        "slow" => self.release.notified().await,
                        _ => {}
                    }
                    action.to_owned()
                }
                Incoming::Mention(_) => "mention".into(),
                Incoming::MemberJoined(_) => "joined".into(),
                Incoming::MemberUpdated(_) => "updated".into(),
                Incoming::MemberLeft(_) => "left".into(),
            };
            self.seen
                .lock()
                .unwrap()
                .push(format!("{} {what}", self.name));
            Ok(())
        })
    }
}

type Seen = Arc<Mutex<Vec<String>>>;

fn recorders() -> (Vec<Arc<dyn Feature>>, Seen, Arc<Notify>) {
    let release = Arc::new(Notify::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let feature = |name| -> Arc<dyn Feature> {
        Arc::new(Recorder {
            name,
            seen: seen.clone(),
            release: release.clone(),
        })
    };
    (vec![feature("one"), feature("two")], seen, release)
}

#[tokio::test]
async fn events_reach_the_right_features() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let (features, seen, release) = recorders();
    let mut bot = Bot::start(&server.url, features);
    let (mut connection, _) = within(server.accept_ready()).await;

    let mut elsewhere = button_json("one:elsewhere", true);
    elsewhere["guild_id"] = json!("201");
    let mut other_member = member_json(PERSON, &[]);
    other_member["guild_id"] = json!("201");
    let left = json!({"guild_id": GUILD.to_string(), "user": user(PERSON, false)});
    let mut other_left = left.clone();
    other_left["guild_id"] = json!("201");
    let events = [
        ("INTERACTION_CREATE", button_json("one:slow", true)),
        ("INTERACTION_CREATE", button_json("two:in-dm", false)),
        (
            "INTERACTION_CREATE",
            form_json("two:form", &[("email", PRIVATE)]),
        ),
        ("INTERACTION_CREATE", button_json("one:crash", true)),
        ("INTERACTION_CREATE", button_json("one:fail", true)),
        ("INTERACTION_CREATE", command_json("two-list-all")),
        ("INTERACTION_CREATE", command_json("nobody-x")),
        ("INTERACTION_CREATE", button_json("nobody:x", true)),
        ("INTERACTION_CREATE", button_json("no-separator", true)),
        ("INTERACTION_CREATE", elsewhere),
        ("GUILD_MEMBER_ADD", member_json(PERSON, &[])),
        ("GUILD_MEMBER_ADD", other_member.clone()),
        // Twice, so that mixing up the servers changes the numbers below.
        ("GUILD_MEMBER_UPDATE", other_member.clone()),
        ("GUILD_MEMBER_UPDATE", other_member),
        ("GUILD_MEMBER_REMOVE", other_left.clone()),
        ("GUILD_MEMBER_REMOVE", other_left),
        ("GUILD_MEMBER_UPDATE", member_json(PERSON, &[])),
        ("GUILD_MEMBER_REMOVE", left),
    ];
    for (sequence, (name, event)) in (2..).zip(events) {
        connection.dispatch(sequence, name, event).await;
    }
    // The last event sent has arrived, and the slow handler is still running.
    until(|| {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|what| what.ends_with("left"))
            .count()
            == 2
    })
    .await;
    assert!(!seen.lock().unwrap().contains(&"one slow".to_owned()));

    // Stopping lets it finish.
    bot.stop();
    within(connection.closed()).await;
    release.notify_one();
    bot.finished().await.unwrap();
    let mut seen = seen.lock().unwrap().clone();
    seen.sort();
    assert_eq!(
        seen,
        [
            "one joined",
            "one left",
            "one slow",
            "one updated",
            "two command",
            "two form",
            "two in-dm",
            "two joined",
            "two left",
            "two updated",
        ]
    );
    let text = logs.text();
    assert_eq!(text.matches("a handler crashed").count(), 1, "{text}");
    assert_eq!(text.matches("synthetic failure").count(), 1, "{text}");
    assert_eq!(text.matches("belongs to no feature").count(), 3, "{text}");
    assert!(!text.contains(PRIVATE), "{text}");
}

#[tokio::test]
async fn silence_and_ended_jobs_stop_the_bot() {
    struct ShortJob;
    impl Feature for ShortJob {
        fn name(&self) -> &'static str {
            "short"
        }
        fn handle<'a>(&'a self, _: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
            Box::pin(async { Ok(()) })
        }
        fn tasks(&self, _: &Context) -> Vec<Boxed<'static, ()>> {
            vec![Box::pin(async {})]
        }
    }
    let server = FakeGateway::start().await;
    // The server never says hello.
    let bot = Bot::with_times(&server.url, vec![], SOON, SOON);
    assert_eq!(bot.finished().await, Err(GatewayError::Silent));

    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![Arc::new(ShortJob)]);
    assert_eq!(bot.finished().await, Err(GatewayError::TaskEnded));
}

#[test]
fn features_cannot_ask_for_forbidden_intents() {
    let one = || -> Arc<dyn Feature> { Arc::new(Mentions::default()) };
    // Two that ask for the same get it too.
    assert_eq!(
        discord::intents(&[one(), one()]),
        discord::intents(&[one()])
    );
    let all = discord::intents(&[one()]);
    assert_eq!(all, Intents::GUILDS | Intents::GUILD_MESSAGES);
}

#[tokio::test]
async fn sign_ins_are_counted() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let _connection = within(server.accept()).await;
    let count: i64 = bot
        .fakes
        .context
        .store
        .call(|db| db.query_row("SELECT count(*) FROM identifies", [], |row| row.get(0)))
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn connects_with_the_smallest_intents_and_stops_cleanly() {
    let server = FakeGateway::start().await;
    let mut bot = Bot::start(&server.url, vec![]);
    let (mut connection, identify) = within(server.accept_ready()).await;
    assert_eq!(identify["d"]["token"], format!("Bot {TOKEN}"));
    // GUILDS only: no members, messages, direct messages or message content.
    assert_eq!(intents(&identify), 1);

    let health = bot.health_file();
    assert!(!health::is_healthy(&health));
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&health, true).await;

    bot.stop();
    assert_eq!(within(connection.closed()).await, Some(1000));
    assert_eq!(bot.finished().await, Ok(()));
    assert!(!health.exists());
}

#[tokio::test]
async fn health_follows_the_server() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept_ready()).await;
    let health = bot.health_file();
    let unavailable = json!({"id": GUILD.to_string(), "unavailable": true});
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&health, true).await;
    connection.dispatch(3, "GUILD_DELETE", unavailable).await;
    until_healthy(&health, false).await;
}

#[tokio::test]
async fn resumes_after_a_dropped_connection() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    let health = bot.health_file();
    until_healthy(&health, true).await;

    connection.close(4000).await;
    until_healthy(&health, false).await;
    let (mut connection, resume) = within(server.accept()).await;
    assert_eq!(resume["op"], 6);
    assert_eq!(resume["d"]["session_id"], "synthetic-session");
    assert_eq!(resume["d"]["seq"], 2);
    connection.dispatch(3, "RESUMED", json!({})).await;
    until_healthy(&health, true).await;
    until(|| logs.text().contains("connection to Discord resumed")).await;
}

#[tokio::test]
async fn a_refused_token_ends_the_run() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept()).await;
    connection.close(4004).await;
    assert_eq!(bot.finished().await, Err(GatewayError::Refused));
}

#[tokio::test]
async fn stops_while_disconnected() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    // Nothing listens on this address once the listener is dropped.
    let url = FakeGateway::start().await.url;
    let mut bot = Bot::start(&url, vec![]);
    until(|| logs.text().contains("reconnecting failed")).await;
    bot.stop();
    assert_eq!(bot.finished().await, Ok(()));
}

/// Even if Discord sends messages that were never asked for, and even at the most detailed level.
#[tokio::test]
async fn message_text_and_the_token_never_reach_the_logs() {
    let (logs, _guard) = Logs::collect(Level::DEBUG);
    let server = FakeGateway::start().await;
    let feature = Arc::new(Mentions::default());
    let mentions = feature.0.clone();
    let mut bot = Bot::start(&server.url, vec![feature]);
    let (mut connection, _) = within(server.accept_ready()).await;

    connection
        .dispatch(2, "MESSAGE_CREATE", message(PRIVATE, &[]))
        .await;
    // An event that cannot be read: the library's own error would quote all of it.
    connection
        .dispatch(3, "MESSAGE_CREATE", json!({"content": PRIVATE}))
        .await;
    let mention = format!("<@{BOT}> {PRIVATE}");
    connection
        .dispatch(4, "MESSAGE_CREATE", message(&mention, &[BOT]))
        .await;
    until(|| mentions.lock().unwrap().len() == 1).await;

    bot.stop();
    within(connection.closed()).await;
    bot.finished().await.unwrap();
    let text = logs.text();
    assert!(text.contains("an event could not be read"), "{text}");
    // Only the message that mentions the bot reached the feature.
    assert_eq!(mentions.lock().unwrap().len(), 1);
    for secret in [PRIVATE, TOKEN, "user-400"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test]
async fn a_wrong_server_is_reported() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept()).await;
    connection.dispatch(1, "READY", server.ready(201)).await;
    until(|| logs.text().contains("DISCORD_GUILD_ID")).await;
    assert!(!health::is_healthy(&bot.health_file()));
}

#[tokio::test]
async fn a_mention_leaves_out_other_peoples_messages() {
    let server = FakeGateway::start().await;
    let feature = Arc::new(Mentions::default());
    let mentions = feature.0.clone();
    let _bot = Bot::start(&server.url, vec![feature]);
    let (mut connection, _) = within(server.accept_ready()).await;

    let text = format!("<@{BOT}> what about <@{PERSON}>?<@!{BOT}>");
    let mut reply = message(&text, &[BOT]);
    reply["type"] = json!(19);
    reply["referenced_message"] = message(PRIVATE, &[]);
    reply["message_snapshots"] = json!([{"message": message(PRIVATE, &[])}]);
    connection.dispatch(2, "MESSAGE_CREATE", reply).await;
    until(|| !mentions.lock().unwrap().is_empty()).await;

    let expected = Mention {
        message: Id::new(500),
        channel: Id::new(CHANNEL),
        author: Id::new(PERSON),
        // Only the bot's own name is left out.
        text: format!("what about <@{PERSON}>?"),
    };
    assert_eq!(*mentions.lock().unwrap(), std::slice::from_ref(&expected));
    assert!(!format!("{expected:?}").contains("what about"));
}

/// Holds every join until released, and notes the buttons.
#[derive(Default)]
struct Busy {
    release: Notify,
    joins: Mutex<usize>,
    presses: Mutex<usize>,
}

impl Feature for Busy {
    fn name(&self) -> &'static str {
        "busy"
    }

    fn handle<'a>(&'a self, incoming: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            if matches!(incoming, Incoming::Interaction(_)) {
                *self.presses.lock().unwrap() += 1;
            } else {
                *self.joins.lock().unwrap() += 1;
                self.release.notified().await;
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_button_does_not_wait_behind_other_events() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let feature = Arc::new(Busy::default());
    let _bot = Bot::start(&server.url, vec![feature.clone()]);
    let (mut connection, _) = within(server.accept_ready()).await;

    // Every place is taken.
    let mut sequence = 1;
    for _ in 0..16 {
        sequence += 1;
        let join = member_json(PERSON, &[]);
        connection
            .dispatch(sequence, "GUILD_MEMBER_ADD", join)
            .await;
    }
    until(|| *feature.joins.lock().unwrap() == 16).await;
    let press = button_json("busy:press", true);
    connection
        .dispatch(100, "INTERACTION_CREATE", press.clone())
        .await;
    until(|| *feature.presses.lock().unwrap() == 1).await;

    // The queue is full too, so events are dropped, but not the button.
    for sequence in 101..400 {
        let join = member_json(PERSON, &[]);
        connection
            .dispatch(sequence, "GUILD_MEMBER_ADD", join)
            .await;
    }
    until(|| logs.text().contains("too many events are waiting")).await;
    connection.dispatch(400, "INTERACTION_CREATE", press).await;
    until(|| *feature.presses.lock().unwrap() == 2).await;
    assert_eq!(*feature.joins.lock().unwrap(), 16);
}

/// Holds every press of `held:slow` until released, and counts the presses of each kind.
#[derive(Default)]
struct Held {
    release: Notify,
    slow: Mutex<usize>,
    ended: Mutex<usize>,
    quick: Mutex<usize>,
}

impl Feature for Held {
    fn name(&self) -> &'static str {
        "held"
    }

    fn handle<'a>(&'a self, incoming: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async move {
            let Incoming::Interaction(press) = incoming else {
                return Ok(());
            };
            if parse_custom_id(&press) == Some(("held", "slow")) {
                *self.slow.lock().unwrap() += 1;
                self.release.notified().await;
                *self.ended.lock().unwrap() += 1;
            } else {
                *self.quick.lock().unwrap() += 1;
            }
            Ok(())
        })
    }
}

fn press_by(who: u64, custom_id: &str) -> Value {
    let mut press = button_json(custom_id, true);
    press["member"]["user"] = user(who, false);
    press
}

/// How many presses were refused. Nothing else may have been sent.
fn refusals(bot: &Bot) -> usize {
    let effects = bot.fakes.world.effects();
    for effect in &effects {
        let Effect::Response(response) = effect else {
            panic!("only an answer may go out");
        };
        let data = response.data.as_ref().unwrap();
        assert_eq!(data.flags, Some(MessageFlags::EPHEMERAL));
        let text = "Something went wrong. Please try again in a few minutes.";
        assert_eq!(data.content.as_deref(), Some(text));
    }
    effects.len()
}

#[tokio::test]
async fn one_persons_slow_presses_leave_places_for_others() {
    let server = FakeGateway::start().await;
    let feature = Arc::new(Held::default());
    let bot = Bot::start(&server.url, vec![feature.clone()]);
    let (mut connection, _) = within(server.accept_ready()).await;
    for sequence in 2..22 {
        let slow = press_by(PERSON, "held:slow");
        connection
            .dispatch(sequence, "INTERACTION_CREATE", slow)
            .await;
    }
    until(|| *feature.slow.lock().unwrap() == 16).await;
    let other = press_by(5000, "held:quick");
    connection.dispatch(22, "INTERACTION_CREATE", other).await;
    until(|| *feature.quick.lock().unwrap() == 1).await;
    until(|| refusals(&bot) == 4).await;

    // Once those have ended, the same person has places again.
    feature.release.notify_waiters();
    until(|| *feature.ended.lock().unwrap() == 16).await;
    let again = press_by(PERSON, "held:quick");
    connection.dispatch(23, "INTERACTION_CREATE", again).await;
    until(|| *feature.quick.lock().unwrap() == 2).await;
}

#[tokio::test]
async fn a_press_that_finds_every_place_taken_is_answered() {
    let server = FakeGateway::start().await;
    let feature = Arc::new(Held::default());
    let bot = Bot::start(&server.url, vec![feature.clone()]);
    let (mut connection, _) = within(server.accept_ready()).await;
    let mut sequence = 1;
    for person in 0..16 {
        for _ in 0..16 {
            sequence += 1;
            let slow = press_by(5000 + person, "held:slow");
            connection
                .dispatch(sequence, "INTERACTION_CREATE", slow)
                .await;
        }
        // Not all at once, because the queue holds only 256.
        let sent = 16 * (usize::try_from(person).unwrap() + 1);
        until(|| *feature.slow.lock().unwrap() == sent).await;
    }
    assert_eq!(refusals(&bot), 0);
    let other = press_by(PERSON, "held:quick");
    connection.dispatch(300, "INTERACTION_CREATE", other).await;
    until(|| refusals(&bot) == 1).await;
    assert_eq!(*feature.quick.lock().unwrap(), 0);
}

#[tokio::test]
async fn events_keep_the_bot_running_past_the_silence_limit() {
    const LIMIT: Duration = Duration::from_secs(1);
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::with_times(&server.url, features, LIMIT, SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    let start = Instant::now();
    let mut sequence = 1;
    while start.elapsed() < 2 * LIMIT {
        let handled = seen.lock().unwrap().len();
        sequence += 1;
        let join = member_json(PERSON, &[]);
        connection
            .dispatch(sequence, "GUILD_MEMBER_ADD", join)
            .await;
        until(|| seen.lock().unwrap().len() > handled).await;
    }
    assert!(!bot.task.is_finished());
}

#[tokio::test]
async fn a_dead_database_ends_the_bot() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    let health = bot.health_file();
    until_healthy(&health, true).await;
    let store = bot.fakes.context.store.clone();
    let died = store.call(|_| -> rusqlite::Result<()> { panic!("synthetic") });
    assert!(died.await.is_err());
    // Docker restarts a bot that ends.
    assert_eq!(bot.finished().await, Err(GatewayError::DatabaseEnded));
    assert!(!health::is_healthy(&health));
}

#[tokio::test]
async fn a_database_that_fails_makes_the_bot_unhealthy() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::with_times(&server.url, vec![], Duration::from_secs(300), SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let store = bot.fakes.context.store.clone();
    let broken = store.call(|db| db.execute("DROP TABLE identifies", []));
    broken.await.unwrap();
    until(|| {
        logs.text()
            .contains("the database does not work: it could not be read")
    })
    .await;
    until_healthy(&bot.health_file(), false).await;
    assert!(!bot.task.is_finished());
    // The dashboard hears of it.
    assert!(!bot.fakes.context.vitals.database_works());
}

#[tokio::test]
async fn the_time_without_a_connection_is_noted() {
    let server = FakeGateway::start().await;
    let bot = Bot::start(&server.url, vec![]);
    let vitals = bot.fakes.context.vitals.clone();
    assert!(vitals.disconnected_for().is_some());
    let (mut connection, _) = within(server.accept_ready()).await;
    until(|| vitals.disconnected_for().is_none()).await;
    connection.close(4000).await;
    until(|| vitals.disconnected_for().is_some()).await;
}

#[tokio::test]
async fn stopping_waits_for_running_handlers() {
    let server = FakeGateway::start().await;
    let (features, seen, release) = recorders();
    let mut bot = Bot::start(&server.url, features);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let press = button_json("one:slow", true);
    connection.dispatch(3, "INTERACTION_CREATE", press).await;
    let join = member_json(PERSON, &[]);
    connection.dispatch(4, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 2).await;

    bot.stop();
    within(connection.closed()).await;
    // The bot becomes unhealthy just before it waits.
    until_healthy(&bot.health_file(), false).await;
    assert!(!bot.task.is_finished());
    release.notify_one();
    bot.finished().await.unwrap();
    assert!(seen.lock().unwrap().contains(&"one slow".to_owned()));
}

/// A handler can leave work for `finish`, so `finish` must come after the last handler.
#[tokio::test]
async fn features_finish_after_the_handlers() {
    struct Finishes(Recorder);
    impl Feature for Finishes {
        fn name(&self) -> &'static str {
            self.0.name
        }
        fn handle<'a>(
            &'a self,
            incoming: Incoming,
            context: &'a Context,
        ) -> Boxed<'a, Result<(), Failure>> {
            self.0.handle(incoming, context)
        }
        fn finish(&self, _: &Context) -> Boxed<'static, ()> {
            let seen = self.0.seen.clone();
            Box::pin(async move { seen.lock().unwrap().push("finished".to_owned()) })
        }
    }
    let server = FakeGateway::start().await;
    let (seen, release) = (Seen::default(), Arc::new(Notify::new()));
    let recorder = Recorder {
        name: "one",
        seen: seen.clone(),
        release: release.clone(),
    };
    let mut bot = Bot::start(&server.url, vec![Arc::new(Finishes(recorder))]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    let join = member_json(PERSON, &[]);
    let press = button_json("one:slow", true);
    connection.dispatch(3, "INTERACTION_CREATE", press).await;
    connection.dispatch(4, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 1).await;
    bot.stop();
    within(connection.closed()).await;
    until_healthy(&bot.health_file(), false).await;
    release.notify_one();
    bot.finished().await.unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["one joined", "one slow", "finished"]
    );
}

/// Docker kills a bot that takes too long, so a feature that hangs is cut off.
#[tokio::test]
async fn a_feature_that_never_finishes_is_cut_off() {
    struct Hangs;
    impl Feature for Hangs {
        fn name(&self) -> &'static str {
            "hangs"
        }
        fn handle<'a>(&'a self, _: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
            Box::pin(async { Ok(()) })
        }
        fn finish(&self, _: &Context) -> Boxed<'static, ()> {
            Box::pin(std::future::pending())
        }
    }
    let server = FakeGateway::start().await;
    let mut bot = Bot::start(&server.url, vec![Arc::new(Hangs)]);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let stopped = tokio::time::Instant::now();
    bot.stop();
    within(connection.closed()).await;
    until_healthy(&bot.health_file(), false).await;
    // From here on nothing but the clock is left to wait for, so it can run ahead.
    tokio::time::pause();
    let paused = tokio::time::Instant::now();
    bot.finished().await.unwrap();
    let limit = Duration::from_secs(8);
    // The limit began between the two, up to a millisecond.
    assert!(stopped.elapsed() >= limit, "{:?}", stopped.elapsed());
    assert!(paused.elapsed() <= limit + Duration::from_millis(2));
}

#[tokio::test]
async fn another_server_does_not_change_the_health() {
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::start(&server.url, features);
    let (mut connection, _) = within(server.accept_ready()).await;
    let mut other = guild();
    other["id"] = json!("201");
    // Joins show when the event before them has been read.
    let join = member_json(PERSON, &[]);
    connection.dispatch(2, "GUILD_CREATE", other).await;
    connection
        .dispatch(3, "GUILD_MEMBER_ADD", join.clone())
        .await;
    until(|| seen.lock().unwrap().len() == 2).await;
    assert!(!health::is_healthy(&bot.health_file()));

    connection.dispatch(4, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    let removed = json!({"id": "201", "unavailable": true});
    connection.dispatch(5, "GUILD_DELETE", removed).await;
    connection.dispatch(6, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 4).await;
    assert!(health::is_healthy(&bot.health_file()));
}

/// A backup can keep the database busy for long. Discord waits 3 seconds for an answer to a press.
#[tokio::test]
async fn a_busy_database_does_not_hold_up_events() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::with_times(&server.url, features, Duration::from_secs(300), SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;

    let store = bot.fakes.context.store.clone();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let job = tokio::spawn(async move {
        let wait = move |_: &mut rusqlite::Connection| {
            let _ = released.recv();
            Ok(())
        };
        store.call(wait).await
    });
    // Without a recent answer, the bot does not claim to be healthy.
    until_healthy(&bot.health_file(), false).await;
    for sequence in 3..6 {
        let press = button_json("one:press", true);
        connection
            .dispatch(sequence, "INTERACTION_CREATE", press)
            .await;
        let handled = until(|| seen.lock().unwrap().len() == sequence as usize - 2);
        let handled = tokio::time::timeout(Duration::from_secs(3), handled).await;
        assert!(handled.is_ok(), "the press was handled too late");
    }
    // However long it lasts, it stays a problem.
    tokio::time::sleep(SOON * 10).await;
    let text = logs.text();
    let last = text.lines().rfind(|line| line.contains("the database "));
    let last = last.unwrap_or_default();
    assert!(
        last.ends_with("does not work: it does not answer"),
        "{text}"
    );
    assert!(!health::is_healthy(&bot.health_file()));

    release.send(()).unwrap();
    job.await.unwrap().unwrap();
    until_healthy(&bot.health_file(), true).await;
}

/// A busy computer can stop the whole bot for a moment. That says nothing about the database.
#[tokio::test]
async fn a_moment_without_the_processor_is_not_the_databases_fault() {
    const INTERVAL: Duration = Duration::from_millis(500);
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let (features, seen, _) = recorders();
    let bot = Bot::with_times(&server.url, features, Duration::from_secs(300), INTERVAL);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;
    // The bot shares this test's only thread, and the database has its own.
    std::thread::sleep(INTERVAL * 5);
    let join = member_json(PERSON, &[]);
    connection.dispatch(3, "GUILD_MEMBER_ADD", join).await;
    until(|| seen.lock().unwrap().len() == 2).await;
    let text = logs.text();
    assert!(!text.contains("the database does not work"), "{text}");
}

#[tokio::test]
async fn a_bot_that_cannot_save_is_unhealthy_until_it_can() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let server = FakeGateway::start().await;
    let bot = Bot::with_times(&server.url, vec![], Duration::from_secs(300), SOON);
    let (mut connection, _) = within(server.accept_ready()).await;
    connection.dispatch(2, "GUILD_CREATE", guild()).await;
    until_healthy(&bot.health_file(), true).await;

    let store = bot.fakes.context.store.clone();
    let read_only = async |on: bool| {
        let set = store.call(move |db| db.pragma_update(None, "query_only", on));
        set.await.unwrap();
    };
    read_only(true).await;
    let row = "INSERT INTO members VALUES (400, 'private-words', 0)";
    let failed = store.call(move |db| db.execute(row, [])).await;
    failed.unwrap_err();
    // On a very busy computer the database can also be too slow to answer. Wait for the reason.
    until(|| logs.text().contains("does not work: it is read-only")).await;
    until_healthy(&bot.health_file(), false).await;
    assert!(!bot.task.is_finished());

    // It recovers although nothing else is saved.
    read_only(false).await;
    until_healthy(&bot.health_file(), true).await;
    let text = logs.text();
    let said = text
        .lines()
        .filter_map(|line| line.split_once("the database "));
    let said: Vec<&str> = said.map(|(_, what)| what).collect();
    // Each change is logged once.
    assert_eq!(said.last(), Some(&"works again"), "{text}");
    let mut changes = said.clone();
    changes.dedup();
    assert_eq!(said, changes, "{text}");
    assert!(!text.contains(PRIVATE), "{text}");
}
