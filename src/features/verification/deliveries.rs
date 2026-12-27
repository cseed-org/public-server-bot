//! The slow part of a request for a code: the lookup and the email. It runs here and not in the
//! handler, because a slow website or mail service would then use up every place for handlers, and
//! Discord gives up on a button after 3 seconds.

use super::{NAME, Verification, journey::Delivery};
use crate::features::Context;
use std::sync::Arc;
use tokio::sync::{
    Mutex, OwnedSemaphorePermit, Semaphore,
    mpsc::{self, OwnedPermit, Receiver, Sender},
};

/// Requests that can wait. For any more, people are asked to try again later.
pub(super) const WAITING: usize = 64;
/// Lookups and emails at the same time.
const AT_ONCE: u32 = 8;

/// A place for one request. Take it before the person is told that a code is coming.
pub(super) type Place = OwnedPermit<Delivery>;

pub(super) struct Deliveries {
    places: Sender<Delivery>,
    waiting: Mutex<Receiver<Delivery>>,
    /// One for each request under way.
    running: Arc<Semaphore>,
}

impl Default for Deliveries {
    fn default() -> Self {
        let (places, waiting) = mpsc::channel(WAITING);
        Self {
            places,
            waiting: Mutex::new(waiting),
            running: Arc::new(Semaphore::new(AT_ONCE as usize)),
        }
    }
}

impl Deliveries {
    /// `None` if too many are waiting.
    pub(super) fn place(&self) -> Option<Place> {
        self.places.clone().try_reserve_owned().ok()
    }

    /// The next one, if there is one now.
    pub(super) async fn take(&self) -> Option<Delivery> {
        self.waiting.lock().await.try_recv().ok()
    }
}

impl Verification {
    /// The job that starts each request as soon as fewer than `AT_ONCE` are under way. When the
    /// bot stops, this job is dropped, but the requests under way go on.
    pub(super) async fn deliver_all(self, context: Context) {
        let deliveries = &self.0.deliveries;
        let mut waiting = deliveries.waiting.lock().await;
        // Between taking a request and starting it, nothing waits, so none can be lost.
        while let Ok(turn) = deliveries.running.clone().acquire_owned().await {
            let Some(delivery) = waiting.recv().await else {
                return;
            };
            self.start_delivery(delivery, turn, &context);
        }
    }

    /// Ends the requests that are waiting or under way. `deliver_all` must have been dropped.
    pub(super) async fn finish_deliveries(self, context: Context) {
        let deliveries = &self.0.deliveries;
        while let Ok(turn) = deliveries.running.clone().acquire_owned().await {
            let Some(delivery) = deliveries.take().await else {
                break;
            };
            self.start_delivery(delivery, turn, &context);
        }
        let _all_ended = deliveries.running.acquire_many(AT_ONCE).await;
    }

    fn start_delivery(&self, delivery: Delivery, turn: OwnedSemaphorePermit, context: &Context) {
        let (feature, context) = (self.clone(), context.clone());
        // In its own task, so that a crash ends only this request.
        let running = tokio::spawn(async move { feature.deliver(delivery, &context).await });
        tokio::spawn(async move {
            match running.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(feature = NAME, "{error}"),
                // Not the panic's text, which can hold anything.
                Err(_) => tracing::error!(feature = NAME, "a request for a code crashed"),
            }
            // The same for every address.
            tracing::debug!("a request for a code has ended");
            drop(turn);
        });
    }
}
