//! Hands events to the features, outside the gateway loop.

use crate::features::{Context, Feature, Incoming, owner, roles};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
    task::{JoinHandle, JoinSet},
    time::{self, Instant},
};
use twilight_model::{
    application::interaction::Interaction,
    id::{Id, marker::UserMarker},
};

/// Events waiting for a handler, in each lane. When it is full, new ones are dropped.
const QUEUE: usize = 256;
/// Handlers of events running at the same time.
const EVENTS: usize = 16;
/// Handlers of interactions running at the same time. They mostly wait for other services, so many
/// cost little.
const INTERACTIONS: usize = 256;
/// How many of those one person can have. Enough for an officer who decides one request after
/// another, and so few that it takes many people together to use up all places.
const SHARE: usize = 16;
/// Refused interactions being answered at the same time. Any more get no answer.
const REFUSALS: usize = 16;
/// Discord takes no first response after this.
const RESPONSE_LIMIT: Duration = Duration::from_secs(3);
/// Refusals are logged at most this often, so that they cannot push older lines out of the log.
const LOG_EVERY: Duration = Duration::from_secs(60);
/// Ends a handler that hangs, so it cannot hold its place forever.
const HANDLER_LIMIT: Duration = Duration::from_secs(120);
/// When the bot stops, how long running handlers get to finish, and after them the features. Both
/// and `CLOSE_TIMEOUT` must fit in the `stop_grace_period` in compose.yaml.
pub(super) const FINISH_LIMIT: Duration = Duration::from_secs(8);

pub(super) struct Dispatcher {
    /// Discord gives up on a button press after 3 seconds, so presses never wait behind other
    /// events: each kind has its own queue and places.
    interactions: Lane,
    events: Lane,
    tasks: JoinSet<()>,
    features: Vec<Arc<dyn Feature>>,
    context: Arc<Context>,
}

/// The places for handlers of interactions. Nobody waits for one, because Discord would give up on
/// the interaction meanwhile.
struct Places {
    all: Arc<Semaphore>,
    /// The people who have handlers running.
    shares: HashMap<Option<Id<UserMarker>>, Arc<Semaphore>>,
    refusals: Arc<Semaphore>,
    /// When a refusal was last logged.
    logged: Option<Instant>,
}

impl Places {
    fn new() -> Self {
        Self {
            all: Arc::new(Semaphore::new(INTERACTIONS)),
            shares: HashMap::new(),
            refusals: Arc::new(Semaphore::new(REFUSALS)),
            logged: None,
        }
    }

    /// `None` if this person has their share already, or if every place is taken.
    fn take(&mut self, who: Option<Id<UserMarker>>) -> Option<[OwnedSemaphorePermit; 2]> {
        self.shares
            .retain(|_, share| share.available_permits() < SHARE);
        let new = || Arc::new(Semaphore::new(SHARE));
        let share = self.shares.entry(who).or_insert_with(new).clone();
        let share = share.try_acquire_owned().ok()?;
        let place = self.all.clone().try_acquire_owned().ok()?;
        Some([share, place])
    }

    /// Tells the person to try again later. `None` if too many are being told already.
    fn refuse(
        &mut self,
        press: Arc<Interaction>,
        context: Arc<Context>,
    ) -> Option<impl Future<Output = ()> + use<>> {
        if self.logged.is_none_or(|at| at.elapsed() >= LOG_EVERY) {
            self.logged = Some(Instant::now());
            tracing::warn!("too many interactions are running; new ones are being refused");
        }
        let turn = self.refusals.clone().try_acquire_owned().ok()?;
        Some(async move {
            let _turn = turn;
            let answer = roles::private_text(roles::FAILED);
            let answered = context.interactions.respond(&press, &answer);
            // If this fails, Discord itself tells the person that the press failed.
            let _ = time::timeout(RESPONSE_LIMIT, answered).await;
        })
    }
}

struct Lane {
    queue: mpsc::Sender<Incoming>,
    worker: JoinHandle<()>,
}

impl Lane {
    fn start(features: Vec<Arc<dyn Feature>>, context: Arc<Context>) -> Self {
        let (queue, events) = mpsc::channel(QUEUE);
        let worker = tokio::spawn(work(events, features, context));
        Self { queue, worker }
    }

    /// Handles what is already waiting, until `deadline`.
    async fn finish(mut self, deadline: Instant) {
        drop(self.queue);
        if time::timeout_at(deadline, &mut self.worker).await.is_err() {
            tracing::warn!("stopping before every event was handled");
            self.worker.abort();
        }
    }
}

impl Dispatcher {
    pub(super) fn start(features: Vec<Arc<dyn Feature>>, context: Context) -> Self {
        let mut tasks = JoinSet::new();
        for feature in &features {
            for task in feature.tasks(&context) {
                tasks.spawn(task);
            }
        }
        let context = Arc::new(context);
        Self {
            interactions: Lane::start(features.clone(), context.clone()),
            events: Lane::start(features.clone(), context.clone()),
            tasks,
            features,
            context,
        }
    }

    pub(super) fn dispatch(&self, incoming: Incoming) {
        let lane = match incoming {
            Incoming::Interaction(_) => &self.interactions,
            _ => &self.events,
        };
        if lane.queue.try_send(incoming).is_err() {
            tracing::error!("too many events are waiting; one was dropped");
        }
    }

    /// Resolves only when a long-running job ends, which none should. Cancel safe.
    pub(super) async fn task_ended(&mut self) {
        if self.tasks.join_next().await.is_none() {
            std::future::pending().await
        }
    }

    pub(super) async fn finish(mut self) {
        self.tasks.shutdown().await;
        let deadline = Instant::now() + FINISH_LIMIT;
        tokio::join!(
            self.interactions.finish(deadline),
            self.events.finish(deadline)
        );
        let mut finishing = JoinSet::new();
        for feature in &self.features {
            finishing.spawn(feature.finish(&self.context));
        }
        let finished = async { while finishing.join_next().await.is_some() {} };
        if time::timeout(FINISH_LIMIT, finished).await.is_err() {
            tracing::warn!("stopping before every feature had finished");
        }
    }
}

async fn work(
    mut events: mpsc::Receiver<Incoming>,
    features: Vec<Arc<dyn Feature>>,
    context: Arc<Context>,
) {
    let places = Arc::new(Semaphore::new(EVENTS));
    let mut interactions = Places::new();
    let mut running = JoinSet::new();
    while let Some(incoming) = events.recv().await {
        for feature in receivers(&incoming, &features) {
            let place = if let Incoming::Interaction(press) = &incoming {
                let Some(place) = interactions.take(press.author_id()) else {
                    if let Some(answer) = interactions.refuse(press.clone(), context.clone()) {
                        running.spawn(answer);
                    }
                    continue;
                };
                Vec::from(place)
            } else {
                let Ok(place) = places.clone().acquire_owned().await else {
                    return;
                };
                vec![place]
            };
            let (feature, incoming) = (feature.clone(), incoming.clone());
            let context = context.clone();
            running.spawn(async move {
                let _place = place;
                let name = feature.name();
                match time::timeout(HANDLER_LIMIT, feature.handle(incoming, &context)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => tracing::error!(feature = name, "{error}"),
                    Err(_) => tracing::error!(feature = name, "a handler took too long"),
                }
            });
        }
        while let Some(ended) = running.try_join_next() {
            report(&ended);
        }
    }
    while let Some(ended) = running.join_next().await {
        report(&ended);
    }
}

fn report(ended: &Result<(), tokio::task::JoinError>) {
    if ended.is_err() {
        // Not the panic's text, which can hold anything.
        tracing::error!("a handler crashed");
    }
}

/// An interaction goes to the one feature that owns it, and anything else to all.
fn receivers<'a>(
    incoming: &Incoming,
    features: &'a [Arc<dyn Feature>],
) -> Vec<&'a Arc<dyn Feature>> {
    let Incoming::Interaction(interaction) = incoming else {
        return features.iter().collect();
    };
    let name = owner(interaction);
    let receiver = features.iter().find(|feature| Some(feature.name()) == name);
    if receiver.is_none() {
        tracing::warn!("an interaction belongs to no feature");
    }
    receiver.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fakes, Logs, payloads::button};
    use tracing::Level;

    #[tokio::test(start_paused = true)]
    async fn refusals_are_logged_once_a_minute() {
        let (logs, _guard) = Logs::collect(Level::WARN);
        let context = Arc::new(Fakes::new().context);
        let press = Arc::new(button("one:press", true));
        let mut places = Places::new();
        let mut refuse = |times| {
            for _ in 0..times {
                drop(places.refuse(press.clone(), context.clone()));
            }
            logs.text().matches("are being refused").count()
        };
        assert_eq!(refuse(20), 1);
        time::advance(LOG_EVERY - Duration::from_secs(1)).await;
        assert_eq!(refuse(20), 1);
        time::advance(Duration::from_secs(1)).await;
        assert_eq!(refuse(20), 2);
    }
}
