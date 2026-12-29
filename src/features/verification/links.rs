//! Tells the website which Discord account each membership is linked to, so that officers see it
//! on the member's card.
//!
//! The bot never takes an account off again. The website replaces it if the same membership is
//! linked to another account later. Usernames are kept only in memory. Whatever is lost or changes
//! meanwhile is sent again after the next look at the member list, at every start and every 6
//! hours.

use super::{
    Verification,
    codes::{Person, sql},
    website::in_parts,
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    outbound::MemberAccount,
};
use rusqlite::OptionalExtension as _;
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};
use twilight_model::{guild::Member, user::User};

/// The website takes 50 at once, but only 8 KB. This many always fit, also with the longest names.
const BATCH: usize = 25;
/// How long to wait when the website is unavailable.
const RETRY: i64 = 5 * 60;

/// Usernames to send, by account.
type Names = BTreeMap<Person, String>;

#[derive(Default)]
pub(super) struct Links(Mutex<Waiting>);

#[derive(Default)]
struct Waiting {
    names: Names,
    not_before: i64,
}

impl Links {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn take(&self, now: i64) -> Names {
        let mut waiting = self.waiting();
        if now < waiting.not_before {
            return Names::new();
        }
        let next = std::iter::from_fn(|| waiting.names.pop_first());
        next.take(BATCH).collect()
    }

    pub(super) fn put_back(&self, names: Names, not_before: i64) {
        let mut waiting = self.waiting();
        waiting.not_before = not_before;
        for (who, name) in names {
            // A name that came meanwhile is newer.
            waiting.names.entry(who).or_insert(name);
        }
    }
}

impl Verification {
    /// Sends this account in the next round, so that nobody has to wait for the website.
    pub(super) fn link_soon(&self, user: &User) {
        if let Some(links) = &self.0.links {
            links.waiting().names.insert(user.id, user.name.clone());
        }
    }

    /// Sends the accounts of everyone among these who has verified. The website changes only what
    /// is different there.
    pub(super) async fn link_again(
        &self,
        members: &[Member],
        context: &Context,
    ) -> Result<(), Failure> {
        let Some(links) = &self.0.links else {
            return Ok(());
        };
        let names = members.iter().map(|member| &member.user);
        let mut names: Names = names.map(|user| (user.id, user.name.clone())).collect();
        let linked = memberships(&names, context).await?;
        names.retain(|who, _| linked.contains_key(who));
        links.waiting().names.append(&mut names);
        Ok(())
    }

    pub(super) async fn send_links(&self, context: &Context) -> Result<(), Failure> {
        let Some(links) = &self.0.links else {
            return Ok(());
        };
        let now = context.clock.now();
        let names = links.take(now);
        if names.is_empty() {
            return Ok(());
        }
        let sent = send(&names, context).await;
        if matches!(sent, Err(SendError::Temporary(_))) {
            links.put_back(names, now + RETRY);
        }
        Ok(sent?)
    }
}

/// The website's own check of a username. It refuses all the others in a request too if one is not
/// like this.
fn is_accepted(username: &str) -> bool {
    (1..=32).contains(&username.chars().count()) && !username.contains(char::is_control)
}

async fn send(names: &Names, context: &Context) -> Result<(), SendError> {
    // Looked up only now, because officers may have deleted a link since.
    let mut memberships = memberships(names, context).await?;
    let accounts: Vec<_> = names
        .iter()
        .filter(|(_, name)| is_accepted(name))
        .filter_map(|(who, name)| {
            Some(MemberAccount {
                membership: memberships.remove(who)?,
                account: *who,
                username: name.clone(),
            })
        })
        .collect();
    if accounts.is_empty() {
        return Ok(());
    }
    let save =
        |part: Vec<MemberAccount>| async move { context.outbound.save_accounts(&part).await };
    let parts = in_parts(accounts, save).await;
    if !parts.answers.is_empty() {
        for _ in &parts.refused {
            tracing::warn!("the website refuses one account; it was not sent");
        }
    }
    parts.error.map_or(Ok(()), Err)
}

/// The memberships of those among these people who have verified.
async fn memberships(
    names: &Names,
    context: &Context,
) -> Result<BTreeMap<Person, String>, Failure> {
    let people: Vec<_> = names.keys().copied().collect();
    let found = context.store.call(move |db| {
        let mut query = db.prepare("SELECT membership_id FROM members WHERE discord_id = ?1")?;
        let mut found = BTreeMap::new();
        for who in people {
            let membership = query.query_row([sql(who)], |row| row.get(0)).optional()?;
            if let Some(membership) = membership {
                found.insert(who, membership);
            }
        }
        Ok(found)
    });
    Ok(found.await?)
}
