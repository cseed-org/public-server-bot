//! Deletes what the bot stores about people 30 days after they left the server.
//!
//! Two things start the 30 days: Discord says that someone left, or someone is missing from the
//! list of members and Discord confirms for that one person that they are not in the server. A list
//! alone never does. Being in the server ends them, and Discord is asked again before a deletion.

use super::{
    CONFIRMED_RETRY, DAY, HOUR, NonceFor, REVIEW_RETRY, Roles,
    alerts::{Question, Service},
    messages, nonce,
    review::{count, read_members, sharp_drop},
    state::{
        self, CHANGE_SECONDS, CLAIM_SECONDS, Forgotten, List, MET, Shape, UNSURE, stored,
        tables_about_people,
    },
};
use crate::{
    error::Failure,
    features::Context,
    store::{Store, check_intact},
};
use rusqlite::{Connection, OptionalExtension as _, params};
use std::{
    collections::BTreeSet,
    sync::{MutexGuard, PoisonError},
};
use twilight_model::id::{Id, marker::UserMarker};

/// How often to look for people who left without the bot noticing.
pub const COMPARE_EVERY: i64 = 6 * HOUR;
/// If the bot did not see the list of members for longer than this, or the clock moved, someone may
/// have come back and left again meanwhile. So everyone's 30 days start again.
pub const UNSURE_AFTER: i64 = 2 * COMPARE_EVERY;
/// The clock may be this far behind the last list without a new start: a computer without its own
/// clock often starts a little behind.
const BEHIND: i64 = HOUR;
/// How long the bot keeps what it stores about someone who left. The clock can be [`BEHIND`] when
/// they leave, and jump forward by up to [`UNSURE_AFTER`] unnoticed. That must not make it less than
/// 30 days.
pub const KEEP: i64 = 30 * DAY + UNSURE_AFTER + BEHIND;
/// Officers are told why someone waits longer than this.
const LONG: i64 = 60 * DAY;
pub const FORGET_EVERY: i64 = HOUR;

const TABLE: &str = "roles_left";
/// When the bot last saw a complete list of members, in `roles_state`.
const SEEN: &str = "server-list-seen";

const SHRUNK: &str = "People are missing from it, more than the bot accepts without asking, so it \
                      treats none of them as having left. If they really left, press the button";

type Person = Id<UserMarker>;

/// What went wrong the last time, for the next alert.
#[derive(Debug, Default)]
pub struct Trouble {
    comparing: Option<Failure>,
    deleting: Option<Failure>,
}

/// Everyone about whom something is stored that a deletion removes, apart from when they left.
fn known(db: &Connection) -> rusqlite::Result<BTreeSet<Person>> {
    // Officers who decided about someone else.
    let mut query =
        String::from("SELECT officer_id FROM roles_requests WHERE officer_id IS NOT NULL");
    for table in tables_about_people(db)? {
        if table != TABLE && !table.ends_with(MET) {
            query.push_str(" UNION SELECT discord_id FROM \"");
            query.push_str(&table.replace('"', "\"\""));
            query.push('"');
        }
    }
    ids(db, &query)
}

fn ids(db: &Connection, query: &str) -> rusqlite::Result<BTreeSet<Person>> {
    db.prepare(query)?
        .query_map([], |row| row.get::<_, i64>(0))?
        .filter_map(|id| id.map(|id| Id::new_checked(id.cast_unsigned())).transpose())
        .collect()
}

/// Starts the 30 days of someone whom Discord just reported as gone, if anything is stored about
/// them. They were here until now, so an earlier start no longer counts. If the clock is behind the
/// last list, it may soon be put right, so the later time counts.
async fn left(store: &Store, person: Person, now: i64) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            if known(&transaction)?.contains(&person) {
                transaction.execute(
                    "INSERT OR REPLACE INTO roles_left (discord_id, left_at, noticed_at) VALUES (?1,
                         max(?2, coalesce((SELECT value FROM roles_state WHERE name = ?3), 0)), ?2)",
                    params![stored(person), now, SEEN],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Starts the 30 days of people who left at an unknown time, unless they run already.
async fn found_gone(store: &Store, gone: Vec<Person>, now: i64) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            for person in gone {
                transaction.execute(
                    "INSERT OR IGNORE INTO roles_left (discord_id, left_at, noticed_at)
                     VALUES (?1, ?2, ?2)",
                    [stored(person), now],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

async fn is_back(store: &Store, person: Person) -> Result<(), Failure> {
    store
        .call(move |db| {
            db.execute(
                "DELETE FROM roles_left WHERE discord_id = ?1",
                [stored(person)],
            )
        })
        .await?;
    Ok(())
}

/// The same for everyone on a complete list of members, unless they left after `read_at`, when the
/// bot began to read it. For the others, the 30 days start again if the last list is too old.
pub async fn list_seen(
    store: &Store,
    present: BTreeSet<Person>,
    read_at: i64,
    now: i64,
) -> Result<(), Failure> {
    let again = store
        .call(move |db| {
            let transaction = db.transaction()?;
            for person in ids(&transaction, "SELECT discord_id FROM roles_left")? {
                if present.contains(&person) {
                    transaction.execute(
                        "DELETE FROM roles_left WHERE discord_id = ?1 AND left_at < ?2",
                        [stored(person), read_at],
                    )?;
                }
            }
            let again = if is_seen(&transaction, now)? {
                0
            } else {
                transaction.execute("UPDATE roles_left SET left_at = ?1", [now])?
            };
            transaction.execute(
                "INSERT OR REPLACE INTO roles_state (name, value) VALUES (?1, ?2)",
                params![SEEN, now],
            )?;
            transaction.commit()?;
            Ok(again)
        })
        .await?;
    if again > 0 {
        tracing::warn!(
            people = again,
            "the 30 days of people who left start again: the bot saw no complete list of members \
             for more than 12 hours, or the clock moved"
        );
    }
    Ok(())
}

/// Whether the bot saw a complete list of members recently. If not, a start of the 30 days may be
/// too early to count.
fn is_seen(db: &Connection, now: i64) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS (SELECT 1 FROM roles_state WHERE name = ?1 AND value BETWEEN ?2 AND ?3)",
        params![SEEN, now - UNSURE_AFTER, now + BEHIND],
        |row| row.get(0),
    )
}

async fn due(store: &Store, now: i64) -> Result<BTreeSet<Person>, Failure> {
    let due = store
        .call(move |db| {
            if !is_seen(db, now)? {
                return Ok(BTreeSet::new());
            }
            let query = format!(
                "SELECT discord_id FROM roles_left WHERE left_at <= {}",
                now - KEEP
            );
            ids(db, &query)
        })
        .await?;
    Ok(due)
}

/// The same deletion as an officer's. It does nothing, and returns `None`, if the person came back
/// meanwhile, or while a role change or an officer's decision about them is being carried out. It
/// notes the requests that officers have to look for.
pub async fn forget_left(
    store: &Store,
    person: Person,
    now: i64,
) -> Result<Option<Forgotten>, Failure> {
    state::forget_if(store, person, move |db| {
        let is_due = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM roles_left WHERE discord_id = ?1 AND left_at <= ?2)
             AND NOT EXISTS (SELECT 1 FROM role_log WHERE discord_id = ?1 AND status = 'started'
                 AND at > ?3)
             AND NOT EXISTS (SELECT 1 FROM roles_requests WHERE discord_id = ?1
                 AND status = 'claimed' AND decided_at > ?4)",
            params![
                stored(person),
                now - KEEP,
                now - CHANGE_SECONDS,
                now - CLAIM_SECONDS
            ],
            |row| row.get(0),
        )?;
        if is_due {
            let note = "INSERT OR IGNORE INTO roles_left_unsure (request_id)";
            db.execute(&format!("{note} {UNSURE}"), [stored(person)])?;
        }
        Ok(is_due)
    })
    .await
}

/// People whose data waits to be deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Left {
    pub people: i64,
    /// Since when the longest one waits, and the likely reason, if that is very long.
    pub longest: Option<(i64, &'static str)>,
}

/// Requests that officers have to look for, as many as fit in one message.
async fn unsure(store: &Store) -> Result<Vec<i64>, Failure> {
    let requests = store
        .call(|db| {
            db.prepare("SELECT request_id FROM roles_left_unsure ORDER BY request_id LIMIT ?1")?
                .query_map([count(messages::LINKS)], |row| row.get(0))?
                .collect()
        })
        .await?;
    Ok(requests)
}

async fn told(store: &Store, requests: Vec<i64>) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            for request in requests {
                let delete = "DELETE FROM roles_left_unsure WHERE request_id = ?1";
                transaction.execute(delete, [request])?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

impl Roles {
    pub(super) async fn member_left(
        &self,
        person: Person,
        context: &Context,
    ) -> Result<(), Failure> {
        left(&context.store, person, context.clock.now()).await
    }

    pub(super) async fn member_joined(
        &self,
        person: Person,
        context: &Context,
    ) -> Result<(), Failure> {
        is_back(&context.store, person).await
    }

    /// Does what is due about people who left. One failure does not stop the rest.
    pub(super) async fn look_after_left(&self, context: &Context) {
        let compared = self.compare_members(context).await;
        let forgotten = self.forget_everyone_due(context).await;
        let failed = [compared.err(), forgotten.and_then(Result::err)];
        for error in failed.iter().flatten() {
            tracing::error!("the data of people who left has to wait: {error}");
        }
        let [comparing, deleting] = failed;
        let mut trouble = self.lock_left_trouble();
        trouble.comparing = comparing;
        // Until it runs again, the last result counts.
        if forgotten.is_some() {
            trouble.deleting = deleting;
        }
    }

    fn lock_left_trouble(&self) -> MutexGuard<'_, Trouble> {
        self.left_trouble
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn left_trouble(&self) -> Option<Failure> {
        let trouble = self.lock_left_trouble();
        trouble.comparing.or(trouble.deleting)
    }

    pub(super) async fn left_summary(&self, context: &Context) -> Result<Left, Failure> {
        let now = context.clock.now();
        let (people, longest, seen) = context
            .store
            .call(move |db| {
                let count = "SELECT count(*) FROM roles_left";
                let people = db.query_row(count, [], |row| row.get(0))?;
                let longest = db
                    .query_row(
                        "SELECT noticed_at, left_at FROM roles_left WHERE noticed_at < ?1
                         ORDER BY noticed_at LIMIT 1",
                        [now - LONG],
                        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                    )
                    .optional()?;
                Ok((people, longest, is_seen(db, now)?))
            })
            .await?;
        let longest = longest.map(|(noticed_at, left_at)| {
            let reason = if !seen {
                "the bot can't read the whole list of the server's members"
            } else if self.lock_left_trouble().deleting.is_some() {
                "the bot's database has a problem"
            } else if left_at <= now - KEEP {
                "Discord does not say whether they are gone"
            } else {
                "the 30 days started again. That happens when the bot could not check for more than \
                 12 hours, or its clock was wrong"
            };
            (noticed_at, reason)
        });
        Ok(Left { people, longest })
    }

    /// Finds people who left, or came back, without the bot noticing.
    async fn compare_members(&self, context: &Context) -> Result<(), Failure> {
        let (store, now) = (&context.store, context.clock.now());
        let name = List::Server.checked();
        let checked = state::number(store, name).await?;
        // A time in the future means that the clock was put back.
        if checked.is_some_and(|checked| (0..COMPARE_EVERY).contains(&(now - checked))) {
            return Ok(());
        }
        let next = if self.compare(context).await? {
            COMPARE_EVERY
        } else if state::is_confirmed(store, List::Server, now).await? {
            CONFIRMED_RETRY
        } else {
            REVIEW_RETRY
        };
        state::set_numbers(store, vec![(name, now - COMPARE_EVERY + next)]).await
    }

    /// Returns whether the comparison is done. If not, it has to be tried again sooner.
    async fn compare(&self, context: &Context) -> Result<bool, Failure> {
        let (store, now) = (&context.store, context.clock.now());
        // Read before the list: whoever joins after that is not taken for missing.
        let (known, counting) = store
            .call(|db| Ok((known(db)?, ids(db, "SELECT discord_id FROM roles_left")?)))
            .await?;
        let mut present = BTreeSet::new();
        let read = read_members(context, |member| {
            present.insert(member.user.id);
        })
        .await;
        self.signals.note(Service::People, &read);
        if read.is_err() {
            return Ok(false);
        }
        // The bot itself is a member, so this cannot be right.
        if present.is_empty() {
            tracing::warn!("Discord's list of the server's members is empty, so it is not used");
            return Ok(false);
        }
        let total = count(present.len());
        let expected = count(known.difference(&counting).count());
        let missing: BTreeSet<_> = known
            .difference(&present)
            .filter(|person| !counting.contains(person))
            .copied()
            .collect();
        list_seen(store, present, now, context.clock.now()).await?;

        let last = state::last_total(store, List::Server).await?;
        let doubtful = !missing.is_empty()
            && (sharp_drop(last.unwrap_or(total), total)
                || sharp_drop(expected, expected - count(missing.len())));
        if doubtful
            && !self
                .is_list_confirmed(total, &missing, now, context)
                .await?
        {
            return Ok(false);
        }
        self.signals.works(Service::ServerList);

        let mut gone = Vec::new();
        let mut done = true;
        for person in missing {
            let member = context.members.fetch(person).await;
            self.signals.note(Service::People, &member);
            match member {
                Ok(None) => gone.push(person),
                // The list was incomplete, or they are back already.
                Ok(Some(_)) => {}
                Err(_) => done = false,
            }
        }
        if doubtful && !done {
            // The officer's yes is about exactly these people, so keep it for the next try.
            return Ok(false);
        }
        found_gone(store, gone, now).await?;
        if done {
            state::accept_list(store, List::Server, total, vec![], vec![], now).await?;
        }
        Ok(done)
    }

    /// Whether an officer has just said that exactly these people left. If not, asks.
    async fn is_list_confirmed(
        &self,
        total: i64,
        missing: &BTreeSet<Person>,
        now: i64,
        context: &Context,
    ) -> Result<bool, Failure> {
        let shape = Shape {
            total,
            missing: self.dashboard.keyed_hash(&format!("{missing:?}"))?,
        };
        let question = state::question_list(&context.store, List::Server, shape, now).await?;
        let Some(question) = question else {
            return Ok(true);
        };
        let question = Question {
            accept: format!("accept:{}:{question}", List::Server.name()),
            people: count(missing.len()),
        };
        self.list_trouble(Service::ServerList, SHRUNK, Some(question));
        Ok(false)
    }

    /// Asks Discord once more about everyone whose 30 days are over, and deletes what is stored
    /// about those who are gone. If Discord does not say, or something is under way, they wait. One
    /// failure does not stop the rest. Returns the last one, or `None` if it was not time yet.
    async fn forget_everyone_due(&self, context: &Context) -> Option<Result<(), Failure>> {
        let (store, now) = (&context.store, context.clock.now());
        if !self.starts(|runs| &mut runs.forget_left, FORGET_EVERY, now) {
            return None;
        }
        let due = match due(store, now).await {
            Ok(due) => due,
            Err(error) => return Some(Err(error)),
        };
        // The check takes long, so it runs once here, and not for each person.
        if !due.is_empty() {
            let intact = store.call(|db| check_intact(db, true)).await;
            if let Err(error) = intact {
                return Some(Err(error.into()));
            }
        }
        let mut result = Ok(());
        for person in due {
            if let Err(error) = self.forget_one(person, now, context).await {
                result = Err(error);
            }
        }
        Some(result)
    }

    async fn forget_one(&self, person: Person, now: i64, context: &Context) -> Result<(), Failure> {
        let member = context.members.fetch(person).await;
        self.signals.note(Service::People, &member);
        match member {
            Ok(None) => {}
            Ok(Some(_)) => return is_back(&context.store, person).await,
            Err(_) => return Ok(()),
        }
        if forget_left(&context.store, person, now).await?.is_some() {
            self.stop_waiting(person);
            tracing::info!("deleted what was stored about someone who left 30 days ago");
        }
        Ok(())
    }

    /// An officer who deletes someone is told in the answer which messages may still name them. Here
    /// nobody waits for an answer, so officers get a notice, but only if there are such messages.
    /// It is kept until it is sent.
    pub(super) async fn tell_unsure(&self, context: &Context) -> Result<(), Failure> {
        let requests = unsure(&context.store).await?;
        let Some(&last) = requests.last() else {
            return Ok(());
        };
        let notice = messages::left_unsure(&requests, self.settings.channel);
        // Requests are only added until it is sent, so these two numbers change with the text.
        let marker = nonce(NonceFor::LeftUnsure, count(requests.len()), last);
        state::note_try(&context.store, context.clock.now()).await?;
        let sent = context.outbound.officer_question(&notice, marker).await;
        self.signals.note(Service::Discord, &sent);
        if let Ok(Some(_)) = sent {
            told(&context.store, requests).await?;
        }
        Ok(())
    }
}
