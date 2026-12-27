//! Hands events to the features, outside the gateway loop.

use crate::features::{Context, Feature, Incoming, owner};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, mpsc},
    task::{JoinHandle, JoinSet},
    time::{self, Instant},
};

/// Events waiting for a handler, in each lane. When it is full, new ones are dropped.
const QUEUE: usize = 256;
/// Handlers running at the same time, in each lane.
const HANDLERS: usize = 16;
/// Ends a handler that hangs, so it cannot hold its place forever.
const HANDLER_LIMIT: Duration = Duration::from_secs(120);
/// When the bot stops, how long running handlers get to finish, and after them the features. Both
/// and `CLOSE_TIMEOUT` must fit in the `stop_grace_period` in compose.rust.yaml.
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
    let places = Arc::new(Semaphore::new(HANDLERS));
    let mut running = JoinSet::new();
    while let Some(incoming) = events.recv().await {
        for feature in receivers(&incoming, &features) {
            let Ok(place) = places.clone().acquire_owned().await else {
                return;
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
