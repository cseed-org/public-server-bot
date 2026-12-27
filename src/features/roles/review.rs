//! Gives Launchpad roles, and finds roles that may have to go. It never takes one away itself.

use super::{
    Roles,
    alerts::{Service, Trouble},
    dashboard::{Kind, LaunchpadList},
    messages, state,
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    outbound::{RoleAction, RoleChange, Sent},
};
use std::collections::{BTreeMap, BTreeSet};
use twilight_model::{
    guild::Member,
    id::{
        Id,
        marker::{RoleMarker, UserMarker},
    },
};

/// The website accepts this many memberships in one question.
const LOOKUP: usize = 100;

pub const MEMBERS_TOTAL: &str = "members-total";
pub const MEMBERS_LINKED: &str = "members-linked";
pub const LAUNCHPAD_TOTAL: &str = "launchpad-total";
pub const MEMBERS_CHECKED: &str = "members-checked";
pub const LAUNCHPAD_CHECKED: &str = "launchpad-checked";

const EMPTY: &str = "It is empty, which looks like a fault. No role was put up for review";
const SHRUNK: &str = "It is suddenly much shorter, which may be a fault. No role was put up for \
                      review. If the new list is right, press the button and the bot checks again";

/// What a role change came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed,
    Practice,
    /// The person already had the role, or already did not.
    Already,
    Left,
    /// They have not finished join screening, which a role would let them skip.
    Screening,
}

/// Whether a list lost so many entries that a fault is more likely: at least 5, and over a fifth.
pub const fn sharp_drop(before: i64, now: i64) -> bool {
    let lost = before.saturating_sub(now);
    lost >= 5 && lost.saturating_mul(5) > before
}

/// Changes one role after looking at the person again. Doing it twice does no harm.
pub async fn change_role(context: &Context, change: RoleChange) -> Result<Outcome, SendError> {
    let Some(member) = context.members.fetch(change.member).await? else {
        return Ok(Outcome::Left);
    };
    let adding = change.action == RoleAction::Add;
    if member.roles.contains(&change.role) == adding {
        return Ok(Outcome::Already);
    }
    if adding && member.pending {
        return Ok(Outcome::Screening);
    }
    Ok(match context.outbound.change_role(change).await? {
        Sent::Yes => Outcome::Changed,
        Sent::Practice => Outcome::Practice,
    })
}

/// Whether to give a Launchpad role now. `given_at` is when the bot last gave it to this person.
fn needs_role(member: &Member, role: Id<RoleMarker>, given_at: Option<i64>) -> bool {
    // Given since they joined and gone now: someone took it away on purpose. Do not fight them.
    let taken_away = given_at.is_some_and(|given| {
        member
            .joined_at
            .is_none_or(|joined| joined.as_secs() <= given)
    });
    !member.roles.contains(&role) && !member.pending && !taken_away
}

impl Roles {
    const fn launchpad_role(&self, kind: Kind) -> Id<RoleMarker> {
        match kind {
            Kind::Builder => self.settings.builder,
            Kind::Mentor => self.settings.mentor,
        }
    }

    /// Gives the dashboard's builders and mentors their roles.
    pub(super) async fn give_launchpad_roles(&self, context: &Context) -> Result<(), Failure> {
        let list = self.dashboard.launchpad().await;
        self.signals.note(Service::Dashboard, &list);
        let Ok(list) = list else { return Ok(()) };
        if list.is_empty() {
            return Ok(());
        }
        let members = everyone_on(context, &list).await;
        self.signals.note(Service::Discord, &members);
        let Ok(members) = members else { return Ok(()) };
        let given = BTreeMap::from([
            (
                Kind::Builder,
                state::given(&context.store, self.settings.builder, false).await?,
            ),
            (
                Kind::Mentor,
                state::given(&context.store, self.settings.mentor, false).await?,
            ),
        ]);
        for (person, kind) in list {
            let role = self.launchpad_role(kind);
            let given_at = given[&kind].get(&person).copied();
            let needed = members
                .get(&person)
                .is_some_and(|member| needs_role(member, role, given_at));
            if !needed || self.practised().contains(&(person, role)) {
                continue;
            }
            let change = RoleChange {
                member: person,
                role,
                action: RoleAction::Add,
                reason: match kind {
                    Kind::Builder => "Launchpad builder in the officer dashboard",
                    Kind::Mentor => "Launchpad mentor in the officer dashboard",
                },
            };
            let result = change_role(context, change).await;
            self.signals.note(Service::Discord, &result);
            match result {
                Ok(Outcome::Practice) => {
                    self.practised().insert((person, role));
                }
                // The next run tries the rest again.
                Err(SendError::Temporary(_)) => break,
                _ => {}
            }
        }
        Ok(())
    }

    /// Looks for linked memberships that no longer exist. Returns whether it got an answer.
    pub(super) async fn review_members(&self, context: &Context) -> Result<bool, Failure> {
        let store = &context.store;
        let linked = state::linked(store).await?;
        if linked.is_empty() {
            return Ok(true);
        }
        let ids: Vec<_> = linked.iter().map(|(_, id)| id.clone()).collect();
        let mut existing = BTreeSet::new();
        let mut total = i64::MAX;
        for ids in ids.chunks(LOOKUP) {
            let answer = context.member_lookup.existing(ids).await;
            self.signals.note(Service::Membership, &answer);
            let Ok(answer) = answer else { return Ok(false) };
            existing.extend(answer.ids);
            total = total.min(answer.total.try_into().unwrap_or(i64::MAX));
        }
        let (present, gone): (Vec<_>, Vec<_>) =
            linked.iter().partition(|(_, id)| existing.contains(id));
        let people = |links: Vec<&(Id<UserMarker>, String)>| -> Vec<_> {
            links.into_iter().map(|(person, _)| *person).collect()
        };
        let (present, gone) = (people(present), people(gone));
        let still_linked = count(present.len());
        let linked = count(linked.len());

        let total_before = state::number(store, MEMBERS_TOTAL).await?.unwrap_or(total);
        let linked_before = state::number(store, MEMBERS_LINKED).await?.unwrap_or(linked);
        let trouble = if present.is_empty() || total < still_linked {
            Some((EMPTY, None))
        } else if sharp_drop(total_before, total) {
            Some((SHRUNK, Some(accept(MEMBERS_TOTAL, total))))
        } else if sharp_drop(linked_before, still_linked) {
            Some((SHRUNK, Some(accept(MEMBERS_LINKED, still_linked))))
        } else {
            None
        };
        if self.list_trouble(Service::MembershipList, trouble) {
            return Ok(true);
        }
        let member = self.settings.member;
        state::close_reviews(store, member, present).await?;
        if !self
            .put_up_for_review(context, member, gone, messages::NOT_A_MEMBER)
            .await?
        {
            return Ok(false);
        }
        let sizes = vec![(MEMBERS_TOTAL, total), (MEMBERS_LINKED, still_linked)];
        state::set_numbers(store, sizes).await?;
        Ok(true)
    }

    /// Looks for Launchpad roles that the bot gave to people who are not on the dashboard's list
    /// any more. Returns whether it got an answer.
    pub(super) async fn review_launchpad(&self, context: &Context) -> Result<bool, Failure> {
        let store = &context.store;
        let list = self.dashboard.launchpad().await;
        self.signals.note(Service::Dashboard, &list);
        let Ok(list) = list else { return Ok(false) };
        let mut given = Vec::new();
        for kind in [Kind::Builder, Kind::Mentor] {
            let role = self.launchpad_role(kind);
            given.push((kind, role, state::given(store, role, true).await?));
        }
        let total = count(list.len());
        let before = state::number(store, LAUNCHPAD_TOTAL).await?;
        let nothing_given = given.iter().all(|(_, _, people)| people.is_empty());
        let trouble = if list.is_empty() {
            // Before the first cohort, an empty list is simply right.
            (!nothing_given).then_some((EMPTY, None))
        } else if sharp_drop(before.unwrap_or(total), total) {
            Some((SHRUNK, Some(accept(LAUNCHPAD_TOTAL, total))))
        } else {
            None
        };
        if self.list_trouble(Service::LaunchpadList, trouble) {
            return Ok(true);
        }
        for (kind, role, people) in given {
            let (present, gone): (Vec<_>, Vec<_>) = people
                .into_keys()
                .partition(|person| list.contains(&(*person, kind)));
            state::close_reviews(store, role, present).await?;
            if !self
                .put_up_for_review(context, role, gone, messages::NOT_IN_LAUNCHPAD)
                .await?
            {
                return Ok(false);
            }
        }
        state::set_numbers(store, vec![(LAUNCHPAD_TOTAL, total)]).await?;
        Ok(true)
    }

    fn list_trouble(
        &self,
        list: Service,
        trouble: Option<(&'static str, Option<String>)>,
    ) -> bool {
        let Some((text, accept)) = trouble else {
            self.signals.works(list);
            return false;
        };
        let trouble = Trouble {
            text,
            lasting: true,
            accept,
        };
        self.signals.trouble(list, trouble);
        true
    }

    /// Asks officers about those who are in the server and still have the role. Returns `false`
    /// if Discord did not answer.
    async fn put_up_for_review(
        &self,
        context: &Context,
        role: Id<RoleMarker>,
        gone: Vec<Id<UserMarker>>,
        reason: &'static str,
    ) -> Result<bool, Failure> {
        let reviewed = state::reviewed(&context.store, role).await?;
        for person in gone {
            if reviewed.contains(&person) {
                continue;
            }
            let member = context.members.fetch(person).await;
            self.signals.note(Service::Discord, &member);
            let Ok(member) = member else {
                return Ok(false);
            };
            if member.is_some_and(|member| member.roles.contains(&role)) {
                let now = context.clock.now();
                state::ask_for_review(&context.store, person, role, reason, now).await?;
            }
        }
        Ok(true)
    }
}

fn count(length: usize) -> i64 {
    length.try_into().unwrap_or(i64::MAX)
}

fn accept(size: &str, value: i64) -> String {
    format!("accept:{size}:{value}")
}

/// Everyone on the list who is in the server.
async fn everyone_on(
    context: &Context,
    list: &LaunchpadList,
) -> Result<BTreeMap<Id<UserMarker>, Member>, SendError> {
    let wanted: BTreeSet<_> = list.iter().map(|(person, _)| *person).collect();
    let mut found = BTreeMap::new();
    let mut after = None;
    loop {
        let page = context.members.page(after).await?;
        let last = page.iter().map(|member| member.user.id).max();
        if last <= after {
            return Ok(found);
        }
        after = last;
        let wanted = page
            .into_iter()
            .filter(|member| wanted.contains(&member.user.id));
        found.extend(wanted.map(|member| (member.user.id, member)));
    }
}
