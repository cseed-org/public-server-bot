//! Holds officer notices back unless the officer channel is known to be private.

use crate::{Boxed, error::SendError};
use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::Notify,
    time::{self, Instant},
};
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, RoleMarker},
};

/// Discord also reports changes, but one can be missed.
const CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
/// While notices are held back.
const RETRY: Duration = Duration::from_secs(60);

/// What a notice that is held back fails with. It is not lost if the feature tries again later.
pub const HELD_BACK: SendError =
    SendError::Temporary("officer notices are held back until their channel is private");

/// Finds out who can see the officer channel.
pub trait ChannelPrivacy: Send + Sync {
    /// An error if everyone, or someone with one of `roles`, can see it, or if that is not known.
    fn check<'a>(&'a self, roles: &'a [Id<RoleMarker>]) -> Boxed<'a, Result<(), SendError>>;
}

#[derive(Debug, Default)]
struct State {
    /// Counts what may have changed who can see the channel.
    changes: u64,
    /// How many of these the last check had seen.
    checked: u64,
    /// What the last check said. `None` before the first one.
    verdict: Option<Result<(), SendError>>,
    next_check: Option<Instant>,
}

impl State {
    /// A change since the last check may have opened the channel to everyone.
    fn is_open(&self) -> bool {
        self.verdict == Some(Ok(())) && self.checked == self.changes
    }
}

/// The officer channel, and whether notices may go there. Until the first check they may not.
pub struct OfficerChannel {
    pub id: Id<ChannelMarker>,
    /// Roles whose members must not see it, besides everyone.
    pub roles: Vec<Id<RoleMarker>>,
    privacy: Arc<dyn ChannelPrivacy>,
    state: Mutex<State>,
    changed: Notify,
    opened: Notify,
}

impl fmt::Debug for OfficerChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfficerChannel")
            .field("id", &self.id)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl OfficerChannel {
    #[must_use]
    pub fn new(
        id: Id<ChannelMarker>,
        roles: Vec<Id<RoleMarker>>,
        privacy: Arc<dyn ChannelPrivacy>,
    ) -> Self {
        Self {
            id,
            roles,
            privacy,
            state: Mutex::default(),
            changed: Notify::new(),
            opened: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a notice may be posted now.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.state().is_open()
    }

    /// Whether the last check found the channel private. The bot is unhealthy while not.
    #[must_use]
    pub fn is_private(&self) -> bool {
        self.state().verdict == Some(Ok(()))
    }

    /// The channel or a role may have changed. Holds notices back until the next check, which is
    /// then due at once.
    pub fn note_change(&self) {
        self.state().changes += 1;
        self.changed.notify_one();
    }

    /// Resolves when notices may go out again. Only one job can wait for it.
    pub async fn opened(&self) {
        self.opened.notified().await;
    }

    /// Waits until a check is due, and does it.
    pub async fn check_when_due(&self) {
        let next = self.state().next_check;
        if let Some(next) = next {
            // Either is a reason to check.
            let _ = time::timeout_at(next, self.changed.notified()).await;
        }
        // A change during the check is not covered by it.
        let changes = self.state().changes;
        let verdict = self.privacy.check(&self.roles).await;
        let (before, opened) = {
            let mut state = self.state();
            let was_open = state.is_open();
            let before = state.verdict.replace(verdict);
            state.checked = changes;
            let wait = if verdict.is_ok() { CHECK_EVERY } else { RETRY };
            state.next_check = Some(Instant::now() + wait);
            (before, state.is_open() && !was_open)
        };
        // Once for each reason, however often the check repeats.
        match verdict {
            Err(error) if before != Some(verdict) => {
                tracing::error!("officer notices are held back: {error}");
            }
            Ok(()) if matches!(before, Some(Err(_))) => {
                tracing::info!("the officer channel is private again");
            }
            _ => {}
        }
        if opened {
            self.opened.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Logs;
    use tracing::Level;

    const PUBLIC: SendError = SendError::Refused("synthetic: public");
    const UNKNOWN: SendError = SendError::Temporary("synthetic: unknown");

    /// Answers as told, and counts the checks.
    struct Fake {
        answer: Mutex<Result<(), SendError>>,
        checks: Mutex<u64>,
        release: Option<Notify>,
    }

    impl Fake {
        fn answer(&self, answer: Result<(), SendError>) {
            *self.answer.lock().unwrap() = answer;
        }

        fn checks(&self) -> u64 {
            *self.checks.lock().unwrap()
        }
    }

    impl ChannelPrivacy for Fake {
        fn check<'a>(&'a self, _: &'a [Id<RoleMarker>]) -> Boxed<'a, Result<(), SendError>> {
            Box::pin(async {
                *self.checks.lock().unwrap() += 1;
                let answer = *self.answer.lock().unwrap();
                if let Some(release) = &self.release {
                    release.notified().await;
                }
                answer
            })
        }
    }

    fn channel(release: Option<Notify>) -> (Arc<OfficerChannel>, Arc<Fake>) {
        let fake = Arc::new(Fake {
            answer: Mutex::new(Ok(())),
            checks: Mutex::default(),
            release,
        });
        let channel = OfficerChannel::new(Id::new(1), vec![], fake.clone());
        (Arc::new(channel), fake)
    }

    #[tokio::test(start_paused = true)]
    async fn it_opens_only_after_a_check_and_closes_at_a_change() {
        let (channel, fake) = channel(None);
        assert!(!channel.is_open() && !channel.is_private());
        channel.check_when_due().await;
        assert!(channel.is_open() && channel.is_private());
        channel.opened().await;

        // At once, before anyone knows what changed. That alone is no reason to be unhealthy.
        channel.note_change();
        assert!(!channel.is_open() && channel.is_private());
        fake.answer(Err(PUBLIC));
        channel.check_when_due().await;
        assert!(!channel.is_open() && !channel.is_private());

        fake.answer(Ok(()));
        channel.note_change();
        channel.check_when_due().await;
        assert!(channel.is_open() && channel.is_private());
        channel.opened().await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_checked_again_without_any_event() {
        let (channel, fake) = channel(None);
        channel.check_when_due().await;
        let start = Instant::now();
        fake.answer(Err(UNKNOWN));
        channel.check_when_due().await;
        assert!(start.elapsed() <= Duration::from_secs(60 * 60));
        assert!(!channel.is_open());
        // Sooner while closed.
        let start = Instant::now();
        fake.answer(Ok(()));
        channel.check_when_due().await;
        assert!(start.elapsed() <= Duration::from_secs(61));
        assert!(channel.is_open());
        assert_eq!(fake.checks(), 3);
    }

    #[tokio::test]
    async fn a_change_during_a_check_needs_another_one() {
        let (channel, fake) = channel(Some(Notify::new()));
        let release = || fake.release.as_ref().unwrap().notify_one();
        let checking = tokio::spawn({
            let channel = channel.clone();
            async move { channel.check_when_due().await }
        });
        crate::testing::until(|| fake.checks() == 1).await;
        channel.note_change();
        release();
        checking.await.unwrap();
        assert!(!channel.is_open());
        release();
        channel.check_when_due().await;
        assert!(channel.is_open());
    }

    #[tokio::test(start_paused = true)]
    async fn each_reason_is_logged_once() {
        let (logs, _guard) = Logs::collect(Level::INFO);
        let (channel, fake) = channel(None);
        for (answer, times) in [(Err(PUBLIC), 5), (Err(UNKNOWN), 3), (Ok(()), 2)] {
            fake.answer(answer);
            for _ in 0..times {
                channel.check_when_due().await;
            }
        }
        let logs = logs.text();
        let count = |text: &str| logs.matches(text).count();
        assert_eq!(count("held back: synthetic: public"), 1, "{logs}");
        assert_eq!(count("held back: synthetic: unknown"), 1, "{logs}");
        assert_eq!(count("is private again"), 1, "{logs}");
        assert_eq!(logs.lines().count(), 3, "{logs}");
    }
}
