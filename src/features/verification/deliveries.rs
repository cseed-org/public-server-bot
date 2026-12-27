//! The slow part of a request for a code: the lookup and the email. It runs here and not in the
//! handler, because a slow website or mail service would then use up every place for handlers, and
//! Discord gives up on a button after 3 seconds.

use super::{NAME, Verification, journey::Delivery};
use crate::{error::Failure, features::Context};
use std::sync::Arc;
use tokio::sync::{
    Mutex, OwnedSemaphorePermit, Semaphore,
    mpsc::{self, OwnedPermit, Receiver, Sender},
};
use tokio::task::JoinHandle;

/// Requests that can wait. For any more, people are asked to try again later.
pub(super) const WAITING: usize = 64;
/// Lookups at the same time, and emails at the same time.
const AT_ONCE: u32 = 8;

/// A place for one request. Take it before the person is told that a code is coming.
pub(super) type Place = OwnedPermit<Delivery>;

pub(super) struct Deliveries {
    places: Sender<Delivery>,
    waiting: Mutex<Receiver<Delivery>>,
    /// One for each lookup under way.
    lookups: Arc<Semaphore>,
    /// One for each email under way. A slow mail service must not hold up any lookup, so waiting
    /// for this needs none of the others. Few can wait, because the day's requests are limited.
    emails: Arc<Semaphore>,
}

impl Default for Deliveries {
    fn default() -> Self {
        let (places, waiting) = mpsc::channel(WAITING);
        Self {
            places,
            waiting: Mutex::new(waiting),
            lookups: Arc::new(Semaphore::new(AT_ONCE as usize)),
            emails: Arc::new(Semaphore::new(AT_ONCE as usize)),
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
    /// The job that starts each request as soon as fewer than `AT_ONCE` lookups are under way.
    /// When the bot stops, this job is dropped, but the requests under way go on.
    pub(super) async fn deliver_all(self, context: Context) {
        let deliveries = &self.0.deliveries;
        let mut waiting = deliveries.waiting.lock().await;
        // Between taking a request and starting it, nothing waits, so none can be lost.
        while let Ok(turn) = deliveries.lookups.clone().acquire_owned().await {
            let Some(delivery) = waiting.recv().await else {
                return;
            };
            self.start_delivery(delivery, turn, &context);
        }
    }

    /// Ends the requests that are waiting or under way. `deliver_all` must have been dropped.
    pub(super) async fn finish_deliveries(self, context: Context) {
        let deliveries = &self.0.deliveries;
        while let Ok(turn) = deliveries.lookups.clone().acquire_owned().await {
            let Some(delivery) = deliveries.take().await else {
                break;
            };
            self.start_delivery(delivery, turn, &context);
        }
        // Each request gets in line for its email as it gives back its lookup's turn, and turns
        // are given in order. So after these two, nothing is left.
        let _lookups_ended = deliveries.lookups.acquire_many(AT_ONCE).await;
        let _emails_ended = deliveries.emails.acquire_many(AT_ONCE).await;
    }

    fn start_delivery(&self, delivery: Delivery, turn: OwnedSemaphorePermit, context: &Context) {
        let (feature, context) = (self.clone(), context.clone());
        tokio::spawn(async move {
            // Each half in its own task, so that a crash ends only this request.
            let (looking, with) = (feature.clone(), context.clone());
            let looked_up = tokio::spawn(async move { looking.look_up(delivery, &with).await });
            let mut turn = Some(turn);
            let mut _email_turn = None;
            if let Some(Some(mail)) = ended(looked_up).await {
                let emails = feature.0.deliveries.emails.clone();
                // Nothing may wait between these two, or `finish_deliveries` could miss this email.
                turn.take();
                _email_turn = emails.acquire_owned().await.ok();
                ended(tokio::spawn(async move {
                    feature.send_code(mail, &context).await
                }))
                .await;
            }
            // The same for every address.
            tracing::debug!("a request for a code has ended");
        });
    }
}

/// Waits for half of a request, and logs why it failed.
async fn ended<T>(half: JoinHandle<Result<T, Failure>>) -> Option<T> {
    match half.await {
        Ok(Ok(result)) => return Some(result),
        Ok(Err(error)) => tracing::error!(feature = NAME, "{error}"),
        // Not the panic's text, which can hold anything.
        Err(_) => tracing::error!(feature = NAME, "a request for a code crashed"),
    }
    None
}
