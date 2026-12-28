//! Runs the real bot, from its settings to its shutdown, against local servers.

use super::{
    CHANNEL, FakeClock, GUILD, Logs, TOKEN,
    gateway::{Connection, FakeGateway},
    http::{FakeHttp, Request, Route},
    payloads::{application, guild, message},
    privacy, until, within,
};
use crate::{
    Boxed, app,
    config::Config,
    error::Failure,
    features::{Context, Feature, Incoming},
    health,
    services::{FakeAddresses, Services},
    settings::{self, Files},
};
use serde_json::{Value, json};
use std::{fs, process::ExitCode, sync::Arc, time::Duration};
use tempfile::TempDir;
use tokio::{
    sync::{Notify, oneshot},
    task::JoinHandle,
};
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
    /// How often the bot asks the dashboard for new settings, if not as often as the real one.
    pub settings_every: Option<Duration>,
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
        self.run_until(true).await;
    }

    /// `healthy` says whether to wait until it is.
    async fn run_until(&mut self, healthy: bool) {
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
        let files: Files = Arc::new(move |name: &str| {
            let setting = settings.iter().rev().find(|(key, _)| *key == name);
            setting.map(|(_, value)| value.clone())
        });
        let urls = self.setup.urls.iter();
        let services = Services {
            clock: self.clock.clone(),
            settings_every: self.setup.settings_every.unwrap_or(settings::EVERY),
            fakes: Some(FakeAddresses {
                gateway_url: self.gateway.url.clone(),
                discord_host: self.discord.host.clone(),
                urls: urls
                    .map(|(real, fake)| ((*real).into(), fake.clone()))
                    .collect(),
            }),
        };
        let (config, registry) = Config::load_with(&*files, services).unwrap();
        let extra = self.setup.features.clone();

        let health = config.health_file.clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(app::run(config, registry, files, extra, async {
            let _ = stopped.await;
        }));
        let (mut connection, _) = within(self.gateway.accept_ready()).await;
        connection.dispatch(2, "GUILD_CREATE", guild()).await;
        if healthy {
            until(|| health::is_healthy(&health)).await;
        }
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

    /// Waits until the bot stops by itself, cleanly, and starts it again as Docker does.
    pub async fn restarts_itself(&mut self) {
        let mut running = self.running.take().unwrap();
        assert_eq!(within(running.connection.closed()).await, Some(1000));
        let code = within(running.task).await.unwrap();
        assert_eq!(format!("{code:?}"), format!("{:?}", ExitCode::SUCCESS));
        self.restart_stopped().await;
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

    /// Restarts it with another value for one setting in its files.
    pub async fn restart_with(&mut self, name: &'static str, value: String) {
        self.setup.settings.push((name, value));
        self.restart().await;
    }

    /// Restarts it without the settings and secrets whose names start like this. Unlike the other
    /// starts, it only waits until the bot has read that the server is there, not for its health.
    pub async fn restart_without(&mut self, prefix: &str) {
        self.stop().await;
        self.setup
            .settings
            .retain(|(name, _)| !name.starts_with(prefix));
        self.setup
            .secrets
            .retain(|(name, _)| !name.starts_with(prefix));
        self.clock.advance(60);
        self.run_until(false).await;
        let running = self.running.as_mut().unwrap();
        within(running.connection.synced(running.sequence)).await;
    }

    /// Starts a stopped bot again a minute later, with the same database.
    pub async fn restart_stopped(&mut self) {
        self.clock.advance(60);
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

    /// Changes the bot's database. Stop the bot first.
    pub fn sql(&self, change: &str) {
        assert!(self.running.is_none(), "the bot still runs");
        let db = rusqlite::Connection::open(self.dir.path().join("bot.sqlite3")).unwrap();
        db.execute_batch(change).unwrap();
    }

    /// The tables that hold something about this person. Stop the bot first.
    #[must_use]
    pub fn tables_about(&self, person: u64) -> Vec<String> {
        assert!(self.running.is_none(), "the bot still runs");
        let db = rusqlite::Connection::open(self.dir.path().join("bot.sqlite3")).unwrap();
        let mut tables = db
            .prepare(
                "SELECT t.name FROM sqlite_schema AS t JOIN pragma_table_info(t.name) AS c
                 WHERE t.type = 'table' AND c.name = 'discord_id' ORDER BY t.name",
            )
            .unwrap();
        let tables = tables.query_map([], |row| row.get::<_, String>(0)).unwrap();
        let mut tables: Vec<_> = tables.map(Result::unwrap).collect();
        tables.retain(|table| {
            let any = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE discord_id = ?1)");
            let person = person.cast_signed();
            db.query_row(&any, [person], |row| row.get::<_, bool>(0))
                .unwrap()
        });
        tables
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

/// A feature whose job lasts until the bot stops all jobs, and tells when that happens.
#[derive(Debug)]
pub struct TellsWhenStopping(pub Arc<Notify>);

impl Feature for TellsWhenStopping {
    fn name(&self) -> &'static str {
        "stopping"
    }

    fn handle<'a>(&'a self, _: Incoming, _: &'a Context) -> Boxed<'a, Result<(), Failure>> {
        Box::pin(async { Ok(()) })
    }

    fn tasks(&self, _: &Context) -> Vec<Boxed<'static, ()>> {
        struct Tell(Arc<Notify>);
        impl Drop for Tell {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let tell = Tell(self.0.clone());
        vec![Box::pin(async move {
            let _tell = tell;
            std::future::pending().await
        })]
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
