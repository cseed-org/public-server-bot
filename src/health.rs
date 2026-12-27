//! The running bot writes the time to a file while it is connected; the container's health
//! check reads it. No port has to be open.

use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const INTERVAL: Duration = Duration::from_secs(15);
const MAX_AGE: Duration = Duration::from_secs(60);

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
