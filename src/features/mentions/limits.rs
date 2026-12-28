//! How many mentions and button presses get an answer. The counts are in the database, so they survive restarts.

use crate::{
    features::Mention,
    store::{Store, StoreError},
};
use rusqlite::{Connection, OptionalExtension as _, params};
use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use twilight_model::id::{
    Id,
    marker::{GenericMarker, InteractionMarker, UserMarker},
};

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;

/// For one person.
pub const PER_HOUR: u32 = 5;
pub const PER_DAY: u32 = 15;
/// For everyone together.
pub const ALL_PER_DAY: u32 = 200;
/// Button presses of one person.
pub const PRESSES_PER_HOUR: u32 = 20;
/// How often one person is still pointed to help when they are over a limit, or when the claim
/// failed. Presses of the help button have the same limit of their own.
pub const HELP_PER_HOUR: usize = 5;

/// How long a claim may take. The database can hang, or be busy with other work, and help must not
/// wait for that.
const MENTION_LIMIT: Duration = Duration::from_secs(10);
/// Discord takes the answer to a press only within 3 seconds.
const PRESS_LIMIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Claim {
    Answer,
    /// Over a limit. Say so.
    Refuse,
    /// Over a limit, and already told within the last hour.
    Ignore,
    /// Discord sent the same event again.
    Repeated,
}

/// Decides about a mention, and counts it before anything is sent.
pub(super) async fn claim(store: &Store, mention: &Mention, now: i64) -> Result<Claim, StoreError> {
    let message_id = mention.message.get().cast_signed();
    let person = mention.author.get().cast_signed();
    let claim = store.call(move |db| decide(db, message_id, person, now));
    within(MENTION_LIMIT, claim).await
}

/// Decides about a button press, and counts it before anything is sent.
pub(super) async fn claim_press(
    store: &Store,
    press: Id<InteractionMarker>,
    person: Id<UserMarker>,
    now: i64,
) -> Result<Claim, StoreError> {
    let (press, person) = (press.get().cast_signed(), person.get().cast_signed());
    let claim = store.call(move |db| decide_press(db, press, person, now));
    within(PRESS_LIMIT, claim).await
}

/// A claim that is late may still be saved. Then it counts, and a repeated event is known.
async fn within(
    limit: Duration,
    claim: impl Future<Output = Result<Claim, StoreError>>,
) -> Result<Claim, StoreError> {
    let claim = tokio::time::timeout(limit, claim).await;
    claim.unwrap_or(Err(StoreError::TooSlow))
}

/// Whom the bot pointed to help although they were over a limit or the claim failed. This is only
/// in memory: a row in the database would say that this person may be at risk.
#[derive(Debug, Default)]
pub(super) struct Help(Mutex<VecDeque<Helped>>);

/// When, whom, and the message or press.
type Helped = (i64, Id<UserMarker>, Id<GenericMarker>);

impl Help {
    /// Whether to answer this message or press.
    pub(super) fn claim(&self, person: Id<UserMarker>, event: Id<GenericMarker>, now: i64) -> bool {
        let mut given = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        forget_old(&mut given, now);
        let mut events = given.iter().filter(|(_, helped, _)| *helped == person);
        let repeated = events.any(|(.., known)| *known == event);
        let count = given.iter().filter(|(_, helped, _)| *helped == person);
        let allowed = !repeated && count.count() < HELP_PER_HOUR;
        if allowed {
            given.push_back((now, person, event));
        }
        allowed
    }

    /// Without this, the last ones would stay until somebody else needs help.
    pub(super) fn forget(&self, now: i64) {
        forget_old(
            &mut self.0.lock().unwrap_or_else(PoisonError::into_inner),
            now,
        );
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

fn forget_old(given: &mut VecDeque<Helped>, now: i64) {
    given.retain(|(at, ..)| *at > now - HOUR);
}

/// Forgets everything older than a day.
pub(super) async fn forget(store: &Store, now: i64) -> Result<(), StoreError> {
    store
        .call(move |db| {
            db.execute("DELETE FROM mentions_questions WHERE at <= ?1", [now - DAY])?;
            db.execute("DELETE FROM mentions_presses WHERE at <= ?1", [now - DAY])
        })
        .await?;
    Ok(())
}

fn decide(db: &mut Connection, message: i64, person: i64, now: i64) -> rusqlite::Result<Claim> {
    let transaction = db.transaction()?;
    let seen = transaction
        .query_row(
            "SELECT 1 FROM mentions_questions WHERE message_id = ?1",
            [message],
            |_| Ok(()),
        )
        .optional()?;
    if seen.is_some() {
        return Ok(Claim::Repeated);
    }
    let (hour, day, all, told): (u32, u32, u32, bool) = transaction.query_row(
        "SELECT count(*) FILTER (WHERE NOT refused AND discord_id = ?1 AND at > ?2),
                count(*) FILTER (WHERE NOT refused AND discord_id = ?1),
                count(*) FILTER (WHERE NOT refused),
                count(*) FILTER (WHERE refused AND discord_id = ?1 AND at > ?2) > 0
         FROM mentions_questions WHERE at > ?3",
        [person, now - HOUR, now - DAY],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let refused = hour >= PER_HOUR || day >= PER_DAY || all >= ALL_PER_DAY;
    if refused && told {
        return Ok(Claim::Ignore);
    }
    transaction.execute(
        "INSERT INTO mentions_questions (message_id, discord_id, at, refused)
         VALUES (?1, ?2, ?3, ?4)",
        params![message, person, now, refused],
    )?;
    transaction.commit()?;
    Ok(if refused {
        Claim::Refuse
    } else {
        Claim::Answer
    })
}

fn decide_press(db: &mut Connection, press: i64, person: i64, now: i64) -> rusqlite::Result<Claim> {
    let transaction = db.transaction()?;
    let (seen, hour, told): (bool, u32, bool) = transaction.query_row(
        "SELECT count(*) FILTER (WHERE press_id = ?1) > 0,
                count(*) FILTER (WHERE NOT refused AND discord_id = ?2 AND at > ?3),
                count(*) FILTER (WHERE refused AND discord_id = ?2 AND at > ?3) > 0
         FROM mentions_presses",
        [press, person, now - HOUR],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if seen {
        return Ok(Claim::Repeated);
    }
    let refused = hour >= PRESSES_PER_HOUR;
    if refused && told {
        return Ok(Claim::Ignore);
    }
    transaction.execute(
        "INSERT INTO mentions_presses (press_id, discord_id, at, refused) VALUES (?1, ?2, ?3, ?4)",
        params![press, person, now, refused],
    )?;
    transaction.commit()?;
    Ok(if refused {
        Claim::Refuse
    } else {
        Claim::Answer
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fakes, standing_still};

    #[tokio::test(start_paused = true)]
    async fn a_button_press_counts_until_it_is_a_day_old() {
        let fakes = Fakes::new();
        let store = &fakes.context.store;
        let press = async || {
            let claim = claim_press(store, Id::new(10), Id::new(1), 1000);
            standing_still(claim).await.unwrap()
        };
        assert_eq!(press().await, Claim::Answer);
        forget(store, 1000 + DAY - 1).await.unwrap();
        assert_eq!(press().await, Claim::Repeated);
        forget(store, 1000 + DAY).await.unwrap();
        assert_eq!(press().await, Claim::Answer);
    }

    #[test]
    fn one_person_is_pointed_to_help_a_few_times_an_hour() {
        let help = Help::default();
        for event in 1..=HELP_PER_HOUR as u64 {
            assert!(help.claim(Id::new(1), Id::new(event), 1000), "{event}");
            assert!(!help.claim(Id::new(1), Id::new(event), 1000), "again");
        }
        assert!(!help.claim(Id::new(1), Id::new(100), 1000));
        assert!(help.claim(Id::new(2), Id::new(101), 1000));
        assert!(help.claim(Id::new(1), Id::new(100), 1000 + HOUR));
    }

    #[test]
    fn whom_the_bot_pointed_to_help_is_forgotten_after_an_hour() {
        let help = Help::default();
        assert!(help.claim(Id::new(1), Id::new(10), 1000));
        help.forget(1000 + HOUR - 1);
        assert_eq!(help.count(), 1);
        help.forget(1000 + HOUR);
        assert_eq!(help.count(), 0);
    }
}
