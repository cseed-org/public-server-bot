//! The slow part of a request for a code: the lookup and the email. It runs here and not in the
//! handler, because a slow website or mail service would then use up every place for handlers, and
//! Discord gives up on a button after 3 seconds.

use super::{NAME, Verification, journey::Delivery};
use crate::{Boxed, features::Context};
use tokio::sync::{
    Mutex,
    mpsc::{self, OwnedPermit, Receiver, Sender},
};

/// Requests that can wait. For any more, people are asked to try again later.
pub(super) const WAITING: usize = 64;
/// Lookups and emails at the same time.
const AT_ONCE: usize = 8;

/// A place for one request. Take it before the person is told that a code is coming.
pub(super) type Place = OwnedPermit<Delivery>;

pub(super) struct Deliveries {
    places: Sender<Delivery>,
    waiting: Mutex<Receiver<Delivery>>,
}

impl Default for Deliveries {
    fn default() -> Self {
        let (places, waiting) = mpsc::channel(WAITING);
        Self {
            places,
            waiting: Mutex::new(waiting),
        }
    }
}

impl Deliveries {
    /// `None` if too many are waiting.
    pub(super) fn place(&self) -> Option<Place> {
        self.places.clone().try_reserve_owned().ok()
    }

    async fn next(&self) -> Option<Delivery> {
        self.waiting.lock().await.recv().await
    }

    /// The next one, if there is one now.
    #[cfg(test)]
    pub(super) async fn take(&self) -> Option<Delivery> {
        self.waiting.lock().await.try_recv().ok()
    }
}

impl Verification {
    /// The jobs that work through the requests.
    pub(super) fn deliver_all(&self, context: &Context) -> Vec<Boxed<'static, ()>> {
        let job = |_| -> Boxed<'static, ()> {
            let (feature, context) = (self.clone(), context.clone());
            Box::pin(async move {
                while let Some(delivery) = feature.0.deliveries.next().await {
                    if let Err(error) = feature.deliver(delivery, &context).await {
                        tracing::error!(feature = NAME, "{error}");
                    }
                    // The same for every address.
                    tracing::debug!("a request for a code has ended");
                }
            })
        };
        (0..AT_ONCE).map(job).collect()
    }
}
