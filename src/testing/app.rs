//! Runs the real bot, from its settings to its shutdown, against local servers.

use super::{
    CHANNEL, FakeClock, GUILD, Logs, TOKEN,
    gateway::{Connection, FakeGateway},
    http::{FakeHttp, Request, Route},
    payloads::{application, guild, message},
    privacy, until, within,
};
use crate::{
    app,
    config::Config,
    features::Feature,
    health,
    services::{FakeAddresses, Services},
};
use serde_json::{Value, json};
use std::{fs, process::ExitCode, sync::Arc};
use tempfile::TempDir;
use tokio::{sync::oneshot, task::JoinHandle};
use tracing::{Level, subscriber::DefaultGuard};

/// The channel that a DM goes to.
pub const DM_CHANNEL: u64 = 301;

/// What the bot starts with. Practice mode is off, unlike in the real bot.
#[derive(Clone, Default)]
pub struct Setup {
    pub practice_mode: bool,
    pub settings: Vec<(&'static str, String)>,
    /// Settings that name a file, and what the file holds. The privacy check looks for these too.
    pub secrets: Vec<(&'static str, &'static str)>,
    /// Added to the features that the settings turn on.
    pub features: Vec<Arc<dyn Feature>>,
    /// The real address of a service that a feature gets from `Services::url`, and the fake's.
    pub urls: Vec<(&'static str, String)>,
    /// Discord's answers. They come before the usual ones.
    pub discord: Vec<Route>,
}

pub struct TestApp {
    /// Discord's HTTP API.
    pub discord: FakeHttp,
    pub clock: Arc<FakeClock>,
    setup: Setup,
    gateway: FakeGateway,
    dir: TempDir,
    logs: Logs,
    _logging: DefaultGuard,
    running: Option<Running>,
}

struct Running {
    task: JoinHandle<ExitCode>,
    stop: oneshot::Sender<()>,
    connection: Connection,
    sequence: u64,
}

impl TestApp {
    /// Starts the bot and waits until it is healthy. Use it in a `#[tokio::test]` as it is: the
    /// logs are collected only on the test's own thread.
    pub async fn start(setup: Setup) -> Self {
        let (logs, logging) = Logs::collect(Level::DEBUG);
        let mut routes = setup.discord.clone();
        routes.extend([
            ("GET /api/v10/applications/@me", 200, application(0)),
            (
                "PUT /api/v10/applications/101/guilds/200/commands",
                200,
                json!([]),
            ),
            (
                "POST /api/v10/users/@me/channels",
                200,
                json!({"id": DM_CHANNEL.to_string(), "type": 1}),
            ),
            ("POST /api/v10/channels/", 200, message("", &[])),
            ("POST /api/v10/interactions/", 204, Value::Null),
            ("PATCH /api/v10/webhooks/", 200, message("", &[])),
        ]);
        let mut app = Self {
            discord: FakeHttp::start(routes).await,
            clock: Arc::default(),
            setup,
            gateway: FakeGateway::start().await,
            dir: tempfile::tempdir().unwrap(),
            logs,
            _logging: logging,
            running: None,
        };
        app.run().await;
        app
    }

    async fn run(&mut self) {
        let path = |name: &str| self.dir.path().join(name).to_str().unwrap().to_owned();
        let mut settings = vec![
            ("DISCORD_GUILD_ID", GUILD.to_string()),
            ("PRACTICE_MODE", self.setup.practice_mode.to_string()),
            ("DATABASE_FILE", path("bot.sqlite3")),
            ("HEALTH_FILE", path("health")),
        ];
        for (name, secret) in self.secrets() {
            fs::write(path(name), secret).unwrap();
            settings.push((name, path(name)));
        }
        settings.extend(self.setup.settings.iter().cloned());
        let get = |name: &str| {
            let setting = settings.iter().rev().find(|(key, _)| *key == name);
            setting.map(|(_, value)| value.clone())
        };
        let urls = self.setup.urls.iter();
        let services = Services {
            clock: self.clock.clone(),
            fakes: Some(FakeAddresses {
                gateway_url: self.gateway.url.clone(),
                discord_host: self.discord.host.clone(),
                urls: urls
                    .map(|(real, fake)| ((*real).into(), fake.clone()))
                    .collect(),
            }),
        };
        let (config, mut registry) = Config::load_with(&get, services).unwrap();
        registry
            .features
            .extend(self.setup.features.iter().cloned());

        let health = config.health_file.clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(app::run(config, registry, async {
            let _ = stopped.await;
        }));
        let (mut connection, _) = within(self.gateway.accept_ready()).await;
        connection.dispatch(2, "GUILD_CREATE", guild()).await;
        until(|| health::is_healthy(&health)).await;
        self.running = Some(Running {
            task,
            stop,
            connection,
            sequence: 2,
        });
    }

    fn secrets(&self) -> Vec<(&'static str, &'static str)> {
        let mut secrets = vec![("DISCORD_TOKEN_FILE", TOKEN)];
        secrets.extend(&self.setup.secrets);
        secrets
    }

    /// Sends the bot a live event, such as `INTERACTION_CREATE`.
    pub async fn event(&mut self, name: &str, data: Value) {
        let running = self.running.as_mut().unwrap();
        running.sequence += 1;
        running
            .connection
            .dispatch(running.sequence, name, data)
            .await;
    }

    /// Stops the bot, once it has read every event and its handlers have finished.
    pub async fn stop(&mut self) {
        let mut running = self.running.take().unwrap();
        within(running.connection.synced(running.sequence)).await;
        running.stop.send(()).unwrap();
        assert_eq!(within(running.connection.closed()).await, Some(1000));
        let code = within(running.task).await.unwrap();
        assert_eq!(format!("{code:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    /// Closes the connection with a code that Discord uses to refuse the bot for good. Checks that
    /// the bot stays up but unhealthy, and stops only when told to, as a failure.
    pub async fn assert_stays_up_when_refused(mut self, code: u16) {
        let mut running = self.running.take().unwrap();
        running.connection.close(code).await;
        until(|| self.logs().contains("Discord refused the connection")).await;
        assert!(!running.task.is_finished(), "a restart uses up a sign-in");
        assert!(!health::is_healthy(&self.dir.path().join("health")));
        running.stop.send(()).unwrap();
        let code = within(running.task).await.unwrap();
        assert_eq!(format!("{code:?}"), format!("{:?}", ExitCode::FAILURE));
    }

    /// Drops the connection. The bot tries to come back, but Discord does not answer until
    /// [`Self::reconnect`].
    pub async fn disconnect(&mut self) {
        let running = self.running.as_mut().unwrap();
        running.connection.close(4000).await;
    }

    pub async fn reconnect(&mut self) {
        let (connection, _) = within(self.gateway.accept()).await;
        self.running.as_mut().unwrap().connection = connection;
        self.event("RESUMED", json!({})).await;
    }

    /// Stops the bot and starts it again a minute later, with the same database.
    pub async fn restart(&mut self) {
        self.restart_after(60).await;
    }

    /// The same, after this many seconds. Do not move the clock before a restart: the bot could
    /// begin what is then due, and be stopped in the middle.
    pub async fn restart_after(&mut self, seconds: i64) {
        self.stop().await;
        self.clock.advance(seconds);
        self.run().await;
    }

    /// Waits until this query on the bot's database finds something. Before a restart, wait for what
    /// the bot saves after sending: a stop in between makes it send again.
    pub async fn saved(&self, query: &str) {
        let database = rusqlite::Connection::open(self.dir.path().join("bot.sqlite3")).unwrap();
        until(|| database.prepare(query).unwrap().exists([]).unwrap()).await;
    }

    /// What the container's health check would say.
    #[must_use]
    pub fn is_healthy(&self) -> bool {
        health::is_healthy(&self.dir.path().join("health"))
    }

    /// Everything logged so far, at the most detailed level.
    #[must_use]
    pub fn logs(&self) -> String {
        self.logs.text()
    }

    /// Every time the bot read messages from a channel. Without a direct mention, never.
    #[must_use]
    pub fn history_reads(&self) -> Vec<Request> {
        let mut requests = self.discord.matching("/messages");
        requests.retain(|request| request.line.starts_with("GET "));
        requests
    }

    /// Fails if any of `private`, or a secret, is in the logs or the database. Call it at the end
    /// of every journey, with each message, email and code that the journey used.
    pub fn assert_private(&self, private: &[&str]) {
        let mut private = private.to_vec();
        private.extend(self.secrets().iter().map(|(_, secret)| secret));
        let leaks = privacy::leaks(&self.logs(), self.dir.path(), &private);
        assert!(leaks.is_empty(), "{leaks:#?}");
    }
}

/// The request line of a message sent as a DM.
#[must_use]
pub fn dm_line() -> String {
    format!("POST /api/v10/channels/{DM_CHANNEL}/messages")
}

/// The request line of a message sent to the test channel.
#[must_use]
pub fn channel_line() -> String {
    format!("POST /api/v10/channels/{CHANNEL}/messages")
}
