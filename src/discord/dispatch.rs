//! Hands events to the features, outside the gateway loop.

use crate::features::{Context, Feature, Incoming, parse_custom_id};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, mpsc},
    task::{JoinHandle, JoinSet},
    time,
};

/// Events waiting for a handler. When it is full, new ones are dropped.
const QUEUE: usize = 256;
/// Handlers running at the same time.
const HANDLERS: usize = 16;
/// Ends a handler that hangs, so it cannot hold its place forever.
const HANDLER_LIMIT: Duration = Duration::from_secs(120);
/// How long running handlers get to finish when the bot stops.
const FINISH_LIMIT: Duration = Duration::from_secs(8);

pub(super) struct Dispatcher {
    queue: mpsc::Sender<Incoming>,
    worker: JoinHandle<()>,
    tasks: JoinSet<()>,
}

impl Dispatcher {
    pub(super) fn start(features: Vec<Arc<dyn Feature>>, context: Context) -> Self {
        let mut tasks = JoinSet::new();
        for feature in &features {
            for task in feature.tasks(&context) {
                tasks.spawn(task);
            }
        }
        let (queue, events) = mpsc::channel(QUEUE);
        let worker = tokio::spawn(work(events, features, Arc::new(context)));
        Self {
            queue,
            worker,
            tasks,
        }
    }

    pub(super) fn dispatch(&self, incoming: Incoming) {
        if self.queue.try_send(incoming).is_err() {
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
        drop(self.queue);
        if time::timeout(FINISH_LIMIT, &mut self.worker).await.is_err() {
            tracing::warn!("stopping before every event was handled");
            self.worker.abort();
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

/// An interaction goes to the one feature its `custom_id` names, and anything else to all.
fn receivers<'a>(
    incoming: &Incoming,
    features: &'a [Arc<dyn Feature>],
) -> Vec<&'a Arc<dyn Feature>> {
    let Incoming::Interaction(interaction) = incoming else {
        return features.iter().collect();
    };
    let name = parse_custom_id(interaction).map(|(name, _)| name);
    let receiver = features.iter().find(|feature| Some(feature.name()) == name);
    if receiver.is_none() {
        tracing::warn!("a button or form belongs to no feature");
    }
    receiver.into_iter().collect()
}
