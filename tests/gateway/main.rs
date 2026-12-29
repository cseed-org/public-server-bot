mod connection;
mod dispatch;
mod health_checks;
mod private_text;
mod stopping;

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
