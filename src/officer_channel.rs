//! Holds officer notices back unless the officer channel is known to be private.

use crate::{Boxed, error::SendError, health::Use};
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
    marker::{ChannelMarker, GenericMarker, RoleMarker, UserMarker},
};

/// Discord also reports changes, but one can be missed.
const CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
/// While notices are held back.
const RETRY: Duration = Duration::from_secs(60);

/// What a notice that is held back fails with. It is not lost if the feature tries again later.
pub const HELD_BACK: SendError =
    SendError::Temporary("officer notices are held back until their channel is private");

/// Who may see the officer channel. The bot, the server's owner and roles with the Administrator
/// permission always may, and nobody else.
#[derive(Clone, Debug, Default)]
pub struct Audience {
    /// Roles and people: the officers, and whoever a setting adds.
    pub allowed: Vec<Id<GenericMarker>>,
    /// Roles that never may, whatever else is true. Everyone never may either.
    pub never: Vec<Id<RoleMarker>>,
}

/// Someone who can see the officer channel but may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viewer {
    Everyone,
    Role(Id<RoleMarker>),
    Person(Id<UserMarker>),
}

/// Why the officer channel does not count as private. It is logged, so its text does not say which
/// person can see the channel. `/roles-summary` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotPrivate {
    Seen(Vec<Viewer>),
    /// It could not be found out.
    Unknown(SendError),
}

impl fmt::Display for NotPrivate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Seen(viewers) => {
                let mut people = 0;
                let mut viewers: Vec<_> = viewers
                    .iter()
                    .filter_map(|viewer| match viewer {
                        Viewer::Everyone => Some("everyone".to_owned()),
                        Viewer::Role(id) => Some(format!("role {id}")),
                        Viewer::Person(_) => {
                            people += 1;
                            None
                        }
                    })
                    .collect();
                match people {
                    0 => {}
                    1 => viewers.push("a person".to_owned()),
                    _ => viewers.push(format!("{people} people")),
                }
                write!(f, "{} can see the officer channel", viewers.join(", "))
            }
            Self::Unknown(error) => error.fmt(f),
        }
    }
}

impl From<SendError> for NotPrivate {
    fn from(error: SendError) -> Self {
        Self::Unknown(error)
    }
}

/// Finds out who can see the officer channel.
pub trait ChannelPrivacy: Send + Sync {
    /// An error if anyone can see it who may not, or if that is not known.
    fn check<'a>(&'a self, audience: &'a Audience) -> Boxed<'a, Result<(), NotPrivate>>;
}

#[derive(Debug)]
struct State {
    /// Counts what may have changed who can see the channel.
    changes: u64,
    /// How many of these the last check had seen.
    checked: u64,
    /// What the last check said. `None` before the first one.
    verdict: Option<Result<(), NotPrivate>>,
    next_check: Option<Instant>,
    /// Without a connection, Discord does not report changes.
    disconnected: bool,
    /// Since when notices are held back.
    closed_since: Option<Instant>,
    /// How posting there went.
    posts: Option<Use>,
}

impl State {
    /// A change since the last check may have opened the channel to others.
    fn is_open(&self) -> bool {
        self.verdict == Some(Ok(())) && self.checked == self.changes && !self.disconnected
    }

    /// Call this after every change that can open or close it.
    fn note_since(&mut self) {
        if self.is_open() {
            self.closed_since = None;
        } else {
            self.closed_since.get_or_insert_with(Instant::now);
        }
    }
}

/// The officer channel, and whether notices may go there. Until the bot is connected and has
/// checked, they may not.
pub struct OfficerChannel {
    pub id: Id<ChannelMarker>,
    audience: Audience,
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
        audience: Audience,
        privacy: Arc<dyn ChannelPrivacy>,
    ) -> Self {
        Self {
            id,
            audience,
            privacy,
            state: Mutex::new(State {
                changes: 0,
                checked: 0,
                verdict: None,
                next_check: None,
                disconnected: true,
                closed_since: Some(Instant::now()),
                posts: None,
            }),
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
        let mut state = self.state();
        state.changes += 1;
        state.note_since();
        drop(state);
        self.changed.notify_one();
    }

    /// Changes go unnoticed without a connection, but the bot could still post. Holds notices back
    /// until it is connected again and has checked.
    pub fn note_connection(&self, connected: bool) {
        let mut state = self.state();
        let was_lost = std::mem::replace(&mut state.disconnected, !connected);
        state.note_since();
        drop(state);
        if connected && was_lost {
            self.note_change();
        }
    }

    /// For how long notices have been held back, and why. `None` while they are not.
    #[must_use]
    pub fn held_back(&self) -> Option<(Duration, NotPrivate)> {
        let state = self.state();
        let since = state.closed_since?;
        let reason = match &state.verdict {
            Some(Err(reason)) => reason.clone(),
            // The next check will tell.
            Some(Ok(())) | None => HELD_BACK.into(),
        };
        Some((since.elapsed(), reason))
    }

    /// A notice was posted, or failed with this error.
    pub fn note_post(&self, error: Option<SendError>) {
        let mut state = self.state();
        state.posts = Some(Use::again(state.posts, error.map(SendError::is_lasting)));
    }

    /// Whether posting works. `None` before the first post.
    #[must_use]
    pub fn posting_works(&self) -> Option<bool> {
        self.state().posts.map(Use::works)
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
        let verdict = self.privacy.check(&self.audience).await;
        let (before, opened) = {
            let mut state = self.state();
            let was_open = state.is_open();
            let before = state.verdict.replace(verdict.clone());
            state.checked = changes;
            let wait = if verdict.is_ok() { CHECK_EVERY } else { RETRY };
            state.next_check = Some(Instant::now() + wait);
            state.note_since();
            (before, state.is_open() && !was_open)
        };
        // Once for each reason, however often the check repeats.
        match verdict {
            Err(reason) if before != Some(Err(reason.clone())) => {
                tracing::error!("officer notices are held back: {reason}");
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

    const PUBLIC: NotPrivate = NotPrivate::Unknown(SendError::Refused("synthetic: public"));
    const UNKNOWN: NotPrivate = NotPrivate::Unknown(SendError::Temporary("synthetic: unknown"));

    /// Answers as told, and counts the checks.
    struct Fake {
        answer: Mutex<Result<(), NotPrivate>>,
        checks: Mutex<u64>,
        release: Option<Notify>,
    }

    impl Fake {
        fn answer(&self, answer: Result<(), NotPrivate>) {
            *self.answer.lock().unwrap() = answer;
        }

        fn checks(&self) -> u64 {
            *self.checks.lock().unwrap()
        }
    }

    impl ChannelPrivacy for Fake {
        fn check<'a>(&'a self, _: &'a Audience) -> Boxed<'a, Result<(), NotPrivate>> {
            Box::pin(async {
                *self.checks.lock().unwrap() += 1;
                let answer = self.answer.lock().unwrap().clone();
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
        let channel = OfficerChannel::new(Id::new(1), Audience::default(), fake.clone());
        channel.state().disconnected = false;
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
    async fn it_stays_closed_without_a_connection() {
        let (_, fake) = channel(None);
        let channel = OfficerChannel::new(Id::new(1), Audience::default(), fake);
        // The first check can come before the first connection.
        channel.check_when_due().await;
        assert!(!channel.is_open() && channel.is_private());
        channel.note_connection(true);
        assert!(!channel.is_open());
        channel.check_when_due().await;
        channel.opened().await;
        channel.note_connection(false);
        assert!(!channel.is_open());
        // The usual check cannot open it.
        channel.check_when_due().await;
        assert!(!channel.is_open() && channel.is_private());
        channel.note_connection(true);
        assert!(!channel.is_open(), "something may have changed meanwhile");
        let start = Instant::now();
        channel.check_when_due().await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(channel.is_open());
        channel.opened().await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_says_since_when_and_why_it_is_closed() {
        let (channel, fake) = channel(None);
        let minute = Duration::from_secs(60);
        let unknown = NotPrivate::from(HELD_BACK);
        time::advance(minute).await;
        assert_eq!(channel.held_back(), Some((minute, unknown.clone())));
        channel.check_when_due().await;
        assert_eq!(channel.held_back(), None);

        channel.note_change();
        time::advance(minute).await;
        assert_eq!(channel.held_back(), Some((minute, unknown)));
        fake.answer(Err(PUBLIC));
        channel.check_when_due().await;
        time::advance(minute).await;
        // Since it closed, not since the last check or change.
        channel.note_change();
        assert_eq!(channel.held_back(), Some((2 * minute, PUBLIC)));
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
