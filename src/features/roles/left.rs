//! Deletes what the bot stores about people 30 days after they left the server.
//!
//! Two things start the 30 days: Discord says that someone left, or someone is missing from the
//! list of members and Discord confirms for that one person that they are not in the server. A list
//! alone never does. Being in the server ends them, and Discord is asked again before a deletion.

use super::{
    CHANGE_SECONDS, CONFIRMED_RETRY, DAY, HOUR, REVIEW_RETRY, Roles,
    alerts::{Question, Service},
    messages,
    review::{count, read_members, sharp_drop},
    state::{self, CLAIM_SECONDS, Forgotten, List, MET, Shape, stored, tables_about_people},
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    store::Store,
};
use rusqlite::{Connection, params};
use std::collections::BTreeSet;
use twilight_model::id::{Id, marker::UserMarker};

/// How long the bot keeps what it stores about someone who left.
pub const KEEP: i64 = 30 * DAY;
/// How often to look for people who left without the bot noticing.
pub const COMPARE_EVERY: i64 = 6 * HOUR;
pub const FORGET_EVERY: i64 = HOUR;

const TABLE: &str = "roles_left";

const SHRUNK: &str = "People are missing from it, more than the bot accepts without asking, so it \
                      treats none of them as having left. If they really left, press the button";

type Person = Id<UserMarker>;

/// Everyone about whom something is stored that a deletion removes, apart from when they left.
fn known(db: &Connection) -> rusqlite::Result<BTreeSet<Person>> {
    // Officers who decided about someone else.
    let mut query = String::from(
        "SELECT officer_id FROM roles_requests WHERE officer_id IS NOT NULL",
    );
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
        .filter_map(|id| {
            id.map(|id| Id::new_checked(id.cast_unsigned()))
                .transpose()
        })
        .collect()
}

/// Starts the 30 days of someone whom Discord just reported as gone, if anything is stored about
/// them. They were here until now, so an earlier start no longer counts.
async fn left(store: &Store, person: Person, now: i64) -> Result<(), Failure> {
    store
        .call(move |db| {
            let transaction = db.transaction()?;
            if known(&transaction)?.contains(&person) {
                transaction.execute(
                    "INSERT OR REPLACE INTO roles_left (discord_id, left_at) VALUES (?1, ?2)",
                    [stored(person), now],
                )?;
            }
            transaction.commit()
        })
        .await?;
    Ok(())
}

/// Starts the 30 days of someone who left at an unknown time, unless they run already.
async fn found_gone(store: &Store, person: Person, now: i64) -> Result<(), Failure> {
    store
        .call(move |db| {
            db.execute(
                "INSERT OR IGNORE INTO roles_left (discord_id, left_at) VALUES (?1, ?2)",
                [stored(person), now],
            )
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

/// The same for everyone on a list of members, unless they left after `read_at`, when the bot began
/// to read it.
async fn are_back(store: &Store, present: BTreeSet<Person>, read_at: i64) -> Result<(), Failure> {
    store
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
            transaction.commit()
        })
        .await?;
    Ok(())
}

async fn due(store: &Store, now: i64) -> Result<BTreeSet<Person>, Failure> {
    let due = store
        .call(move |db| {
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
/// meanwhile, or while a role change or an officer's decision about them is being carried out.
pub async fn forget_left(
    store: &Store,
    person: Person,
    now: i64,
) -> Result<Option<Forgotten>, Failure> {
    state::forget_if(store, person, move |db| {
        db.query_row(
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
        )
    })
    .await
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
        for error in [compared, forgotten].into_iter().filter_map(Result::err) {
            tracing::error!("the data of people who left has to wait: {error}");
            let error = Err::<(), _>(SendError::from(error));
            self.signals.note(Service::Database, &error);
        }
    }

    /// Finds people who left, or came back, without the bot noticing.
    async fn compare_members(&self, context: &Context) -> Result<(), Failure> {
        let (store, now) = (&context.store, context.clock.now());
        let name = List::Server.checked();
        let checked = state::number(store, name).await?;
        if checked.is_some_and(|checked| now - checked < COMPARE_EVERY) {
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
        are_back(store, present, now).await?;

        let last = state::last_total(store, List::Server).await?;
        let doubtful = !missing.is_empty()
            && (sharp_drop(last.unwrap_or(total), total)
                || sharp_drop(expected, expected - count(missing.len())));
        if doubtful && !self.is_list_confirmed(total, &missing, now, context).await? {
            return Ok(false);
        }
        self.signals.works(Service::ServerList);

        let mut done = true;
        for person in missing {
            let member = context.members.fetch(person).await;
            self.signals.note(Service::People, &member);
            match member {
                Ok(None) => found_gone(store, person, now).await?,
                // The list was incomplete, or they are back already.
                Ok(Some(_)) => {}
                Err(_) => done = false,
            }
        }
        state::accept_list(store, List::Server, total, vec![], vec![], now).await?;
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
    /// about those who are gone. If Discord does not say, or something is under way, they wait.
    async fn forget_everyone_due(&self, context: &Context) -> Result<(), Failure> {
        let (store, now) = (&context.store, context.clock.now());
        if !self.starts(|runs| &mut runs.forget_left, FORGET_EVERY, now) {
            return Ok(());
        }
        for person in due(store, now).await? {
            let member = context.members.fetch(person).await;
            self.signals.note(Service::People, &member);
            match member {
                Ok(None) => {}
                Ok(Some(_)) => {
                    is_back(store, person).await?;
                    continue;
                }
                Err(_) => continue,
            }
            let turn = self.deletions.lock().await;
            let forgotten = forget_left(store, person, now).await?;
            drop(turn);
            let Some(forgotten) = forgotten else { continue };
            self.stop_waiting(person);
            tracing::info!("deleted what was stored about someone who left 30 days ago");
            self.name_unsure_messages(&forgotten, context).await;
        }
        Ok(())
    }

    /// An officer who deletes someone is told in the answer which messages may still name them. Here
    /// nobody waits for an answer, so officers get a notice, but only if there are such messages.
    async fn name_unsure_messages(&self, forgotten: &Forgotten, context: &Context) {
        if forgotten.unsure.is_empty() {
            return;
        }
        let notice = messages::left_unsure(&forgotten.unsure, self.settings.channel);
        if let Err(error) = context.outbound.officer_notice(&notice).await {
            let requests = &forgotten.unsure;
            tracing::error!(
                "messages about requests {requests:?} may still name someone who was deleted, and \
                 officers could not be told: {error}"
            );
        }
    }
}
