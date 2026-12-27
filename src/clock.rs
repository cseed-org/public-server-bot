use std::time::{SystemTime, UNIX_EPOCH};

/// The current time in Unix seconds. Injected, so tests can move it.
pub trait Clock: Send + Sync {
    fn now(&self) -> i64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| elapsed.as_secs().try_into().ok())
            .unwrap_or_default()
    }
}
