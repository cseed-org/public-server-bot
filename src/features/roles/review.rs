//! Gives Launchpad roles, and finds roles that may have to go. It never takes one away itself.

use super::{
    DAY, Roles,
    alerts::{Question, Service, Trouble},
    dashboard::Kind,
    messages,
    state::{self, Gone, List, Request, Shape},
};
use crate::{
    error::{Failure, SendError},
    features::Context,
    outbound::{RoleAction, RoleChange, Sent},
};
use rusqlite::Connection;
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

const FAULT: &str = "It is empty or incomplete, which looks like a fault. No role was put up for \
                     review";
const EMPTY: &str = "It is empty. No role was put up for review. If that is right, for example \
                     because the last cohort ended, press the button";
const SHRUNK: &str = "People are missing from it, more than the bot accepts without asking. No role \
                      was put up for review. If the new list is right, press the button";
const UNSURE: Failure =
    Failure("the bot could not look them up on the list again. Try again in a few minutes");

/// What a role change came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed,
    Practice,
    /// The change was no longer due, so nothing happened.
    NotDue,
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

/// Whether a list puts so many of the people with a role up for review that a fault is more likely:
/// over a fifth of them. One person is never too many, or a small group could not change at all.
pub const fn too_many(gone: i64, all: i64) -> bool {
    gone > 1 && gone.saturating_mul(5) > all
}

/// Changes one role after looking at the person again. Doing it twice does no harm.
pub async fn change_role(context: &Context, change: RoleChange) -> Result<Outcome, SendError> {
    try_change(context, change, |_| Ok(true), &mut false).await
}

/// The same, but only if the change is still `due` just before it is made. Also sets `touched` if
/// the role may have changed, now or by an earlier try.
pub async fn try_change(
    context: &Context,
    change: RoleChange,
    due: impl FnOnce(&Connection) -> rusqlite::Result<bool> + Send + 'static,
    touched: &mut bool,
) -> Result<Outcome, SendError> {
    let Some(member) = context.members.fetch(change.member).await? else {
        return Ok(Outcome::Left);
    };
    let adding = change.action == RoleAction::Add;
    if member.roles.contains(&change.role) == adding {
        *touched = true;
        return Ok(Outcome::Already);
    }
    if adding && member.pending {
        return Ok(Outcome::Screening);
    }
    Ok(
        match context
            .outbound
            .try_role_change(change, due, touched)
            .await?
        {
            Some(Sent::Yes) => Outcome::Changed,
            Some(Sent::Practice) => Outcome::Practice,
            None => Outcome::NotDue,
        },
    )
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

    fn kind(&self, role: Id<RoleMarker>) -> Option<Kind> {
        [Kind::Builder, Kind::Mentor]
            .into_iter()
            .find(|kind| self.launchpad_role(*kind) == role)
    }

    /// Gives the dashboard's builders and mentors their roles.
    pub(super) async fn give_launchpad_roles(&self, context: &Context) -> Result<(), Failure> {
        let list = self.dashboard.launchpad().await;
        self.signals.note(Service::Dashboard, &list);
        let Ok(list) = list else { return Ok(()) };
        if !list.is_empty() {
            state::launchpad_has_people(&context.store).await?;
        }
        let people = list.iter().map(|(person, _)| *person).collect();
        let Some(members) = self.members_among(context, people).await else {
            return Ok(());
        };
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
        let mut able = BTreeMap::new();
        for (person, kind) in list {
            let role = self.launchpad_role(kind);
            let given_at = given[&kind].get(&person).copied();
            let needed = members
                .get(&person)
                .is_some_and(|member| needs_role(member, role, given_at));
            let now = context.clock.now();
            let waits = self.waiting().get(&(person, role)).copied();
            if !needed || waits.is_some_and(|until| now < until) {
                continue;
            }
            // Ask once whether the role can be given at all, instead of failing for everyone.
            let is_able = if let Some(known) = able.get(&kind) {
                *known
            } else {
                let check = context.outbound.check_role(role).await;
                let service = match kind {
                    Kind::Builder => Service::BuilderRole,
                    Kind::Mentor => Service::MentorRole,
                };
                self.signals.note(service, &check);
                able.insert(kind, check.is_ok());
                check.is_ok()
            };
            if !is_able {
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
            match change_role(context, change).await {
                Ok(Outcome::Practice) => {
                    self.waiting().insert((person, role), i64::MAX);
                }
                // The role is fine, so it is about this person. The role log shows it.
                Err(SendError::Refused(_)) => {
                    self.waiting().insert((person, role), now + DAY);
                }
                // The next run tries the rest again.
                Err(SendError::Temporary(_)) => break,
                _ => {}
            }
        }
        Ok(())
    }

    /// Looks for linked memberships that no longer exist. Returns whether the check is done for
    /// today.
    pub(super) async fn review_members(&self, context: &Context) -> Result<bool, Failure> {
        let linked = state::linked(&context.store).await?;
        if linked.is_empty() {
            return Ok(true);
        }
        let ids: Vec<_> = linked.iter().map(|(_, id)| id.clone()).collect();
        let mut existing = BTreeSet::new();
        let mut total = i64::MAX;
        for ids in ids.chunks(LOOKUP) {
            let answer = context.member_lookup.existing(ids).await;
            self.signals.note(Service::MembershipCheck, &answer);
            let Ok(answer) = answer else { return Ok(false) };
            existing.extend(answer.ids);
            total = total.min(answer.total.try_into().unwrap_or(i64::MAX));
        }
        let role = Listed {
            role: self.settings.member,
            reason: messages::NOT_A_MEMBER,
            on_list: linked
                .iter()
                .filter(|(_, id)| existing.contains(id))
                .map(|(person, _)| *person)
                .collect(),
            known: linked.iter().map(|(person, _)| *person).collect(),
        };
        // The website always has members, and never fewer than were just found.
        let broken = total == 0 || total < count(role.on_list.len());
        self.review_list(context, List::Members, total, broken, vec![role])
            .await
    }

    /// Looks for Launchpad roles that the bot gave to people who are not on the dashboard's list
    /// any more. Returns whether the check is done for today.
    pub(super) async fn review_launchpad(&self, context: &Context) -> Result<bool, Failure> {
        let list = self.dashboard.launchpad().await;
        self.signals.note(Service::Dashboard, &list);
        let Ok(list) = list else { return Ok(false) };
        let mut roles = Vec::new();
        for kind in [Kind::Builder, Kind::Mentor] {
            let role = self.launchpad_role(kind);
            let given = state::given(&context.store, role, true).await?;
            roles.push(Listed {
                role,
                reason: messages::NOT_IN_LAUNCHPAD,
                on_list: list
                    .iter()
                    .filter(|(_, listed)| *listed == kind)
                    .map(|(person, _)| *person)
                    .collect(),
                known: given.into_keys().collect(),
            });
        }
        self.review_list(context, List::Launchpad, count(list.len()), false, roles)
            .await
    }

    /// Puts people up for review who have a role but are not on its list. If the list may be
    /// wrong, it puts up nobody: officers have to say first that it is right.
    async fn review_list(
        &self,
        context: &Context,
        list: List,
        total: i64,
        broken: bool,
        roles: Vec<Listed>,
    ) -> Result<bool, Failure> {
        let store = &context.store;
        let service = service(list);
        if broken {
            self.list_trouble(service, FAULT, None);
            return Ok(false);
        }
        let known = roles.iter().flat_map(|role| role.known.iter().copied());
        let Some(members) = self.members_among(context, known.collect()).await else {
            return Ok(false);
        };
        let last = state::last_total(store, list).await?;
        let mut doubtful = sharp_drop(last.unwrap_or(total), total);
        let mut nobody_has_a_role = true;
        let mut gone = Vec::new();
        let all_roles: Vec<_> = roles.iter().map(|listed| listed.role).collect();
        for listed in roles {
            let role = listed.role;
            let back = listed.known.intersection(&listed.on_list).copied();
            state::close_reviews(store, role, back.collect()).await?;
            let has_role = |person: &&Id<UserMarker>| {
                let member = members.get(person);
                member.is_some_and(|member| member.roles.contains(&role))
            };
            let holders: Vec<_> = listed.known.iter().filter(has_role).collect();
            nobody_has_a_role &= holders.is_empty();
            let reviews = state::reviews(store, role).await?;
            let new = holders.iter().copied().filter(|person| {
                !listed.on_list.contains(person) && !reviews.people.contains(person)
            });
            let new: Vec<_> = new
                .map(|person| Gone {
                    person: *person,
                    role,
                    reason: listed.reason,
                })
                .collect();
            // An empty list also decides about those who are up for review already: Remove trusts it
            // from now on. An officer's yes to an earlier list does not cover that.
            let undecided = if last == Some(0) {
                reviews.unconfirmed
            } else {
                reviews.open
            };
            if new.is_empty() && (total > 0 || undecided == 0) {
                continue;
            }
            // Those already up for review count too, so that a list that shrinks a little every
            // day does not get past this.
            let missing = count(new.len()) + reviews.unconfirmed;
            doubtful |= listed.on_list.is_empty() || too_many(missing, count(holders.len()));
            gone.extend(new);
        }
        // Then the Launchpad list decides nothing. After the last cohort, it is simply empty.
        doubtful &= !(list == List::Launchpad && nobody_has_a_role);
        let now = context.clock.now();
        let missing: BTreeSet<_> = gone.iter().map(|gone| (gone.role, gone.person)).collect();
        let shape = Shape {
            total,
            missing: self.dashboard.keyed_hash(&format!("{missing:?}"))?,
        };
        if doubtful && let Some(question) = state::question_list(store, list, shape, now).await? {
            let question = Question {
                accept: format!("accept:{}:{question}", list.name()),
                people: count(gone.len()),
            };
            let text = if total == 0 { EMPTY } else { SHRUNK };
            self.list_trouble(service, text, Some(question));
            return Ok(false);
        }
        self.signals.works(service);
        let confirmed = if doubtful { all_roles } else { vec![] };
        state::accept_list(store, list, total, gone, confirmed, now).await?;
        Ok(true)
    }

    pub(super) fn list_trouble(
        &self,
        list: Service,
        text: &'static str,
        question: Option<Question>,
    ) {
        let trouble = Trouble {
            text,
            lasting: true,
            question,
        };
        self.signals.trouble(list, trouble);
    }

    /// Whether the person is on the list again that a review says they left.
    pub(super) async fn is_back(
        &self,
        request: &Request,
        context: &Context,
    ) -> Result<bool, Failure> {
        if request.role == self.settings.member {
            let membership = state::membership(&context.store, request.person).await?;
            let Some(membership) = membership else {
                return Ok(false);
            };
            let answer = context
                .member_lookup
                .existing(std::slice::from_ref(&membership))
                .await
                .map_err(|_| UNSURE)?;
            return match (answer.ids.contains(&membership), answer.total) {
                (false, 0) => Err(UNSURE),
                (back, _) => Ok(back),
            };
        }
        let kind = self
            .kind(request.role)
            .ok_or(Failure("the bot's settings no longer include this role"))?;
        let list = self.dashboard.launchpad().await.map_err(|_| UNSURE)?;
        // An empty list counts only if the last one that was taken as right was empty too.
        if list.is_empty() && state::last_total(&context.store, List::Launchpad).await? != Some(0) {
            return Err(UNSURE);
        }
        Ok(list.contains(&(request.person, kind)))
    }

    /// Those of `people` who are in the server, or `None` if Discord did not say.
    async fn members_among(
        &self,
        context: &Context,
        people: BTreeSet<Id<UserMarker>>,
    ) -> Option<BTreeMap<Id<UserMarker>, Member>> {
        if people.is_empty() {
            return Some(BTreeMap::new());
        }
        let members = find_members(context, &people).await;
        self.signals.note(Service::People, &members);
        members.ok()
    }
}

/// What a list says about one role.
struct Listed {
    role: Id<RoleMarker>,
    reason: &'static str,
    on_list: BTreeSet<Id<UserMarker>>,
    /// Everyone who was linked, or whom the bot gave the role.
    known: BTreeSet<Id<UserMarker>>,
}

pub const fn service(list: List) -> Service {
    match list {
        List::Members => Service::MembershipList,
        List::Launchpad => Service::LaunchpadList,
        List::Server => Service::ServerList,
    }
}

pub fn count(length: usize) -> i64 {
    length.try_into().unwrap_or(i64::MAX)
}

async fn find_members(
    context: &Context,
    wanted: &BTreeSet<Id<UserMarker>>,
) -> Result<BTreeMap<Id<UserMarker>, Member>, SendError> {
    let mut found = BTreeMap::new();
    read_members(context, |member| {
        if wanted.contains(&member.user.id) {
            found.insert(member.user.id, member);
        }
    })
    .await?;
    Ok(found)
}

/// Reads the list of the server's members to its end, or fails.
pub async fn read_members(
    context: &Context,
    mut each: impl FnMut(Member),
) -> Result<(), SendError> {
    let mut after = None;
    loop {
        let page = context.members.page(after).await?;
        let last = page.iter().map(|member| member.user.id).max();
        if last <= after {
            return Ok(());
        }
        after = last;
        page.into_iter().for_each(&mut each);
    }
}
