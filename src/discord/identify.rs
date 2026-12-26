//! Spaces out sign-ins. Discord resets the bot's token after 1000 in a day, and a bot that
//! keeps crashing would otherwise get there, so the count survives restarts.

use crate::{clock::Clock, error::Failure, store::Store};
use std::{sync::Arc, time::Duration};
use tokio::sync::oneshot;
use twilight_gateway::queue::Queue;

const HOUR: i64 = 60 * 60;
/// Discord allows one sign-in every 5 seconds.
const SHORTEST: i64 = 5;
/// Shorter than the watchdog's limit, or it would restart a bot that is only waiting here.
const LONGEST: i64 = 4 * 60;

#[derive(Clone)]
pub(super) struct IdentifyQueue {
    pub store: Store,
    pub clock: Arc<dyn Clock>,
}

/// Seconds to wait, given the sign-ins of the last hour. The first five are only kept 5 seconds
/// apart; each one after that doubles the space.
fn wait(recent: u32, last: Option<i64>, now: i64) -> i64 {
    let space = (SHORTEST << recent.saturating_sub(5).min(6)).min(LONGEST);
    last.map_or(0, |last| (last + space - now).clamp(0, space))
}

impl IdentifyQueue {
    async fn wait_and_record(&self) -> Result<(), Failure> {
        let now = self.clock.now();
        let (recent, last) = self
            .store
            .call(move |db| {
                db.query_row(
                    "SELECT count(*), max(at) FROM identifies WHERE at > ?1",
                    [now - HOUR],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
            })
            .await?;
        let seconds = wait(recent, last, now);
        if seconds > 0 {
            tracing::info!(seconds, recent, "waiting before signing in to Discord");
            tokio::time::sleep(Duration::from_secs(seconds.unsigned_abs())).await;
        }
        let now = self.clock.now();
        self.store
            .call(move |db| {
                db.execute("DELETE FROM identifies WHERE at <= ?1", [now - HOUR])?;
                db.execute("INSERT INTO identifies (at) VALUES (?1)", [now])
            })
            .await?;
        Ok(())
    }
}

impl Queue for IdentifyQueue {
    fn enqueue(&self, _shard: u32) -> oneshot::Receiver<()> {
        let (ready, receiver) = oneshot::channel();
        let queue = self.clone();
        tokio::spawn(async move {
            if let Err(error) = queue.wait_and_record().await {
                // Without a count, assume the worst.
                tracing::error!("sign-ins cannot be counted: {error}");
                tokio::time::sleep(Duration::from_secs(LONGEST.unsigned_abs())).await;
            }
            let _ = ready.send(());
        });
        receiver
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_that_crashes_at_once_all_day_stays_far_below_the_limit() {
        let mut identifies: Vec<i64> = Vec::new();
        let mut now = 0;
        while now < 24 * HOUR {
            let recent = identifies.iter().filter(|at| **at > now - HOUR).count();
            now += wait(recent.try_into().unwrap(), identifies.last().copied(), now);
            identifies.push(now);
        }
        assert!(identifies.len() < 500, "{}", identifies.len());
    }

    #[test]
    fn a_normal_start_does_not_wait() {
        assert_eq!(wait(0, None, 1000), 0);
        assert_eq!(wait(1, Some(900), 1000), 0);
        assert_eq!(wait(1, Some(998), 1000), 3);
        assert_eq!(wait(30, Some(1000), 1000), LONGEST);
        // A clock that jumped back cannot cause a longer wait.
        assert_eq!(wait(1, Some(9000), 1000), SHORTEST);
    }
}
