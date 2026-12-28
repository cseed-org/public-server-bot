//! The running bot writes the time to a file while it is connected; the container's health
//! check reads it. No port has to be open.

use std::{
    fs, io,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

pub const INTERVAL: Duration = Duration::from_secs(15);
const MAX_AGE: Duration = Duration::from_secs(60);

/// A failure that may pass by itself counts once it has lasted this long.
pub const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// How something did since the bot started, up to its last use.
#[derive(Clone, Copy, Debug)]
pub struct Use {
    pub last: Instant,
    /// Since when it has been failing.
    failing: Option<Instant>,
    lasting: bool,
}

impl Use {
    /// It was used again. `lasting` is `None` if that worked, and otherwise says whether the
    /// failure will not pass by itself.
    #[must_use]
    pub fn again(before: Option<Self>, lasting: Option<bool>) -> Self {
        let now = Instant::now();
        // Only a success ends a failure.
        let before = before.filter(|_| lasting.is_some());
        let since = before.and_then(|one| one.failing).unwrap_or(now);
        Self {
            last: now,
            failing: lasting.map(|_| since),
            lasting: lasting == Some(true) || before.is_some_and(|one| one.lasting),
        }
    }

    /// Time alone changes nothing: without another try, nobody knows whether it still fails.
    #[must_use]
    pub fn works(self) -> bool {
        let failed_for = self.failing.map(|since| self.last.duration_since(since));
        !self.lasting && failed_for.is_none_or(|time| time < PATIENCE)
    }
}

/// What the health check last saw of the connection and the database, for the officer dashboard.
#[derive(Debug)]
pub struct Vitals(Mutex<Seen>);

#[derive(Debug)]
struct Seen {
    disconnected_since: Option<Instant>,
    database_works: bool,
}

impl Default for Vitals {
    fn default() -> Self {
        Self(Mutex::new(Seen {
            disconnected_since: Some(Instant::now()),
            database_works: true,
        }))
    }
}

impl Vitals {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn note(&self, connected: bool, database_works: bool) {
        let mut seen = self.seen();
        seen.database_works = database_works;
        if connected {
            seen.disconnected_since = None;
        } else {
            seen.disconnected_since.get_or_insert_with(Instant::now);
        }
    }

    /// For how long the bot has had no connection to Discord. `None` while it has one.
    #[must_use]
    pub fn disconnected_for(&self) -> Option<Duration> {
        let since = self.seen().disconnected_since;
        since.map(|since| since.elapsed())
    }

    #[must_use]
    pub fn database_works(&self) -> bool {
        self.seen().database_works
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub fn record(path: &Path, healthy: bool) -> io::Result<()> {
    if healthy {
        return fs::write(path, now().to_string());
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[must_use]
pub fn is_healthy(path: &Path) -> bool {
    is_healthy_at(path, now())
}

fn is_healthy_at(path: &Path, now: u64) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .is_some_and(|written| now.abs_diff(written) <= MAX_AGE.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_time_without_a_connection_counts_from_its_loss() {
        let vitals = Vitals::default();
        let minute = Duration::from_secs(60);
        for _ in 0..2 {
            tokio::time::advance(minute).await;
            vitals.note(false, true);
        }
        assert_eq!(vitals.disconnected_for(), Some(2 * minute));
        vitals.note(true, false);
        assert_eq!(vitals.disconnected_for(), None);
        assert!(!vitals.database_works());
        tokio::time::advance(minute).await;
        vitals.note(false, true);
        assert_eq!(vitals.disconnected_for(), Some(Duration::ZERO));
        assert!(vitals.database_works());
    }

    #[test]
    fn healthy_only_while_recent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("health");
        assert!(!is_healthy(&path));
        record(&path, true).unwrap();
        assert!(is_healthy(&path));
        assert!(!is_healthy_at(&path, now() + 120));
        fs::write(&path, "not a time").unwrap();
        assert!(!is_healthy(&path));
        record(&path, false).unwrap();
        record(&path, false).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_file_from_long_ago_is_not_healthy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("health");
        // In 2020.
        fs::write(&path, "1600000000").unwrap();
        assert!(!is_healthy(&path));
        assert!(now() > 1_700_000_000);
    }

    #[test]
    fn an_unwritable_path_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(record(dir.path(), true).is_err());
        assert!(record(dir.path(), false).is_err());
    }
}
