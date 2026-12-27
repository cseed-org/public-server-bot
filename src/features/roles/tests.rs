//! The whole feature against fakes, one journey per test.

use super::{
    alerts::{Alerts, Service, Signals, Trouble, Watched},
    messages,
    officers::Action,
    review::sharp_drop,
    state::{self, Decision, Kind, LogEntry, Request},
    *,
};
use crate::{
    clock::Clock as _,
    config::ConfigError,
    outbound::{Mail, MailSender, MemberLookup, NotSetUp, Outgoing, RoleAction},
    store::Store,
    testing::{
        CHANNEL, Effect, Fakes, GUILD, PERSON,
        http::{self, FakeHttp},
        payloads::{button_json, command_json, member, member_json},
    },
};
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use serde_json::{Value, json};
use std::collections::HashMap;
use twilight_model::{
    application::interaction::Interaction,
    channel::message::{Component, MessageFlags},
    http::interaction::InteractionResponseType,
};

const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const MENTOR: u64 = 803;
const OFFICER_ROLE: u64 = 804;
const OFFICER: u64 = 901;
const SECOND_OFFICER: u64 = 902;
const DAY: i64 = 24 * 60 * 60;

struct Rig {
    fakes: Fakes,
    roles: Roles,
    server: FakeHttp,
}

fn entry(id: u64, kind: &str) -> Value {
    json!({"discordId": id.to_string(), "kind": kind})
}

fn builders(ids: impl IntoIterator<Item = u64>) -> Value {
    let list: Vec<_> = ids.into_iter().map(|id| entry(id, "builder")).collect();
    json!({ "roles": list })
}

async fn roles(status: u16, answer: Value) -> (Roles, FakeHttp) {
    let server = FakeHttp::start(vec![("GET /api/bot/launchpad-roles", status, answer)]).await;
    let settings = Settings {
        member: Id::new(MEMBER),
        builder: Id::new(BUILDER),
        mentor: Id::new(MENTOR),
        officer: Id::new(OFFICER_ROLE),
        channel: Id::new(CHANNEL),
    };
    let dashboard = Dashboard {
        client: http::client(),
        url: server.url.clone(),
        token: "not-a-real-token".into(),
        access_id: "not-a-real-id".into(),
        access_secret: "not-a-real-secret".into(),
    };
    (Roles::new(settings, dashboard), server)
}

impl Rig {
    async fn new(list: Value) -> Self {
        Self::with(Fakes::new(), 200, list).await
    }

    async fn with(fakes: Fakes, status: u16, answer: Value) -> Self {
        let (roles, server) = roles(status, answer).await;
        Self {
            fakes,
            roles,
            server,
        }
    }

    /// Restarts the bot, with another answer from the dashboard.
    async fn restart(self, status: u16, answer: Value) -> Self {
        Self::with(self.fakes, status, answer).await
    }

    async fn tick(&self) {
        self.roles.tick(&self.fakes.context).await;
    }

    async fn next_day(&self) {
        self.fakes.clock.advance(DAY);
        self.tick().await;
    }

    fn join(&self, id: u64, roles: &[u64]) {
        self.fakes.world.join(member(id, roles));
    }

    fn leave(&self, id: u64) {
        self.fakes
            .world
            .members
            .lock()
            .unwrap()
            .remove(&Id::new(id));
    }

    async fn press(&self, interaction: &Interaction) -> Result<(), Failure> {
        self.roles
            .interaction(interaction, &self.fakes.context)
            .await
    }

    /// Links a person to a membership, as verification does.
    async fn link(&self, person: u64, membership: &str, exists: bool) {
        let id = membership.to_owned();
        self.sql(move |db| {
            db.execute(
                "INSERT INTO members (discord_id, membership_id, linked_at) VALUES (?1, ?2, 0)",
                rusqlite::params![person.cast_signed(), id],
            )
        })
        .await;
        if exists {
            self.membership(membership);
        }
    }

    fn membership(&self, id: &str) {
        let mut memberships = self.fakes.world.memberships.lock().unwrap();
        memberships.insert(format!("{id}@example.com"), id.to_owned());
    }

    fn lapse(&self, id: &str) {
        let mut memberships = self.fakes.world.memberships.lock().unwrap();
        memberships.remove(&format!("{id}@example.com"));
    }

    async fn sql<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> T {
        self.fakes.context.store.call(work).await.unwrap()
    }

    /// Every request as `kind person status`, in order.
    async fn requests(&self) -> Vec<String> {
        self.sql(|db| {
            db.prepare(
                "SELECT kind || ' ' || discord_id || ' ' || status FROM roles_requests ORDER BY id",
            )?
            .query_map([], |row| row.get(0))?
            .collect()
        })
        .await
    }

    fn changes(&self) -> Vec<(u64, u64, RoleAction)> {
        let effects = self.fakes.world.effects().into_iter();
        effects
            .filter_map(|effect| match effect {
                Effect::Role(change) => {
                    Some((change.member.get(), change.role.get(), change.action))
                }
                _ => None,
            })
            .collect()
    }

    fn notices(&self) -> Vec<Outgoing> {
        let effects = self.fakes.world.effects().into_iter();
        effects
            .filter_map(|effect| match effect {
                Effect::OfficerNotice(notice) => Some(notice),
                _ => None,
            })
            .collect()
    }

    fn notices_with(&self, text: &str) -> usize {
        let notices = self.notices();
        notices.iter().filter(|one| one.text.contains(text)).count()
    }

    fn last_edit(&self) -> Outgoing {
        let effects = self.fakes.world.effects().into_iter().rev();
        effects
            .filter_map(|effect| match effect {
                Effect::Edit(message) => Some(message),
                _ => None,
            })
            .next()
            .unwrap()
    }

    /// The kind and text of the last first response, and whether only the presser sees it.
    fn last_response(&self) -> (InteractionResponseType, String, bool) {
        let effects = self.fakes.world.effects().into_iter().rev();
        let response = effects
            .filter_map(|effect| match effect {
                Effect::Response(response) => Some(response),
                _ => None,
            })
            .next()
            .unwrap();
        let data = response.data.unwrap_or_default();
        let private = data.flags == Some(MessageFlags::EPHEMERAL);
        (response.kind, data.content.unwrap_or_default(), private)
    }
}

/// The `custom_id`s of a message's buttons.
fn buttons(message: &Outgoing) -> Vec<String> {
    let mut ids = Vec::new();
    for component in &message.components {
        let Component::ActionRow(row) = component else {
            panic!("{component:?}")
        };
        for component in &row.components {
            let Component::Button(button) = component else {
                panic!("{component:?}")
            };
            ids.push(button.custom_id.clone().unwrap());
        }
    }
    ids
}

/// A press in the server by someone with these roles.
fn press_by(who: u64, roles: &[u64], action: &str) -> Interaction {
    from(button_json(&format!("roles:{action}"), true), who, roles)
}

fn from(mut interaction: Value, who: u64, roles: &[u64]) -> Interaction {
    interaction["member"] = member_json(who, roles);
    interaction["member"]["permissions"] = json!("0");
    serde_json::from_value(interaction).unwrap()
}

fn officer(action: &str) -> Interaction {
    press_by(OFFICER, &[OFFICER_ROLE], action)
}

/// A review of a builder who left the list, with its request ID 1, already shown to officers.
async fn reviewed_builder() -> Rig {
    let rig = Rig::new(builders([1, 2])).await;
    rig.join(1, &[]);
    rig.join(2, &[]);
    rig.tick().await;
    assert_eq!(
        rig.changes(),
        [(1, BUILDER, RoleAction::Add), (2, BUILDER, RoleAction::Add)]
    );
    rig.join(1, &[BUILDER]);
    rig.join(2, &[BUILDER]);
    let rig = rig.restart(200, builders([2])).await;
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 1 open"]);
    assert_eq!(rig.notices_with("Role review 1"), 1);
    rig
}

/// A help request with ID 1, already shown to officers.
async fn waiting_help() -> Rig {
    let rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    rig.press(&press_by(PERSON, &[], "help:asked"))
        .await
        .unwrap();
    assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);
    assert_eq!(rig.notices_with("Help request 1"), 1);
    rig
}

// Launchpad roles.

#[tokio::test]
async fn the_dashboards_builders_and_mentors_get_their_roles() {
    let list = json!({"roles": [
        entry(1, "builder"), entry(1, "mentor"), entry(2, "mentor"), entry(3, "builder"),
        entry(4, "builder"), entry(5, "builder"),
    ]});
    let rig = Rig::new(list).await;
    rig.join(1, &[]);
    rig.join(2, &[MENTOR]);
    let mut screening = member(3, &[]);
    screening.pending = true;
    rig.fakes.world.join(screening);
    rig.join(4, &[MENTOR]);
    rig.join(6, &[]);
    rig.tick().await;
    let expected = [
        (1, BUILDER, RoleAction::Add),
        (1, MENTOR, RoleAction::Add),
        (4, BUILDER, RoleAction::Add),
    ];
    assert_eq!(rig.changes(), expected);

    let request = &rig.server.requests()[0];
    assert_eq!(request.line, "GET /api/bot/launchpad-roles");
    for header in [
        "authorization: bearer not-a-real-token",
        "cf-access-client-id: not-a-real-id",
        "cf-access-client-secret: not-a-real-secret",
    ] {
        assert!(request.headers.contains(header), "{}", request.headers);
    }

    // Once screening is over, the next check gives the role. A minute later there is no check.
    rig.join(3, &[]);
    rig.join(1, &[BUILDER, MENTOR]);
    rig.join(4, &[BUILDER, MENTOR]);
    rig.fakes.clock.advance(60);
    rig.tick().await;
    assert_eq!(rig.changes().len(), 3);
    rig.fakes.clock.advance(LAUNCHPAD_EVERY);
    rig.tick().await;
    assert_eq!(rig.changes()[3..], [(3, BUILDER, RoleAction::Add)]);
}

#[tokio::test]
async fn a_role_taken_away_by_hand_stays_away_until_they_rejoin() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    rig.tick().await;
    // Still without the role: an officer took it away.
    rig.next_day().await;
    assert_eq!(rig.changes().len(), 1);
    let mut rejoined = member(1, &[]);
    let now = rig.fakes.clock.now();
    rejoined.joined_at = Some(twilight_model::util::Timestamp::from_secs(now).unwrap());
    rig.fakes.world.join(rejoined);
    rig.next_day().await;
    assert_eq!(rig.changes().len(), 2);
}

#[tokio::test]
async fn an_unusable_answer_from_the_dashboard_is_an_error() {
    let good = json!({"discordId": "1", "kind": "builder"});
    for (status, answer, lasting) in [
        (401, json!({}), true),
        (403, json!({}), true),
        (302, json!({}), true),
        (404, json!({}), false),
        (500, json!({}), false),
        (200, json!("text"), false),
        (200, json!({}), false),
        (200, json!([good]), false),
        (200, json!({"roles": [good, {"discordId": "1"}]}), false),
        (200, json!({"roles": [good, {"kind": "builder"}]}), false),
        (200, json!({"roles": [good, entry(2, "owner")]}), false),
        (200, json!({"roles": [good, entry(0, "builder")]}), false),
    ] {
        let (roles, _server) = roles(status, answer.clone()).await;
        let error = roles.dashboard.launchpad().await.unwrap_err();
        let is_lasting = matches!(error, SendError::Refused(_));
        assert_eq!(is_lasting, lasting, "{status} {answer}: {error}");
    }
    let (mut roles, _server) = roles(200, builders([])).await;
    assert_eq!(roles.dashboard.launchpad().await, Ok(BTreeSet::new()));
    roles.dashboard.url = "http://127.0.0.1:9".into();
    let error = roles.dashboard.launchpad().await.unwrap_err();
    assert!(matches!(error, SendError::Temporary(_)));
}

// Removal reviews.

#[tokio::test]
async fn a_role_that_the_bot_did_not_give_is_never_reviewed() {
    let rig = Rig::new(builders([1, 2])).await;
    rig.join(1, &[BUILDER]);
    rig.join(2, &[]);
    rig.join(3, &[MEMBER]);
    rig.tick().await;
    rig.join(2, &[BUILDER]);
    let rig = rig
        .restart(200, json!({"roles": [entry(9, "mentor")]}))
        .await;
    rig.next_day().await;
    // Only 2 got the role from the bot. Nothing was taken away.
    assert_eq!(rig.requests().await, ["review 2 open"]);
    assert_eq!(rig.changes(), [(2, BUILDER, RoleAction::Add)]);
}

#[tokio::test]
async fn an_error_or_an_empty_list_reviews_nobody() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    rig.tick().await;
    rig.join(1, &[BUILDER]);
    let rig = rig.restart(200, builders([])).await;
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0]);
    let alert = rig.notices().pop().unwrap();
    assert!(alert.text.contains("The Launchpad list"), "{}", alert.text);
    assert_eq!(
        buttons(&alert),
        [""; 0],
        "an empty list cannot be confirmed"
    );

    let rig = rig.restart(500, json!({})).await;
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0]);
    // It tries again within hours, not the next day.
    let rig = rig.restart(200, builders([7])).await;
    rig.fakes.clock.advance(REVIEW_RETRY);
    rig.tick().await;
    assert_eq!(rig.requests().await, ["review 1 open"]);
    assert_eq!(rig.changes().len(), 1);
}

#[tokio::test]
async fn an_empty_list_before_the_first_cohort_is_fine() {
    let rig = Rig::new(builders([])).await;
    rig.tick().await;
    assert_eq!(rig.notices(), []);
}

#[tokio::test]
async fn a_much_shorter_list_needs_an_officers_word() {
    let rig = Rig::new(builders(1..=10)).await;
    for id in 1..=10 {
        rig.join(id, &[]);
    }
    rig.tick().await;
    for id in 1..=10 {
        rig.join(id, &[BUILDER]);
    }
    let rig = rig.restart(200, builders(1..=4)).await;
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0]);
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), ["roles:accept:launchpad-total:4"]);

    let accept = "accept:launchpad-total:4";
    rig.press(&press_by(PERSON, &[], accept)).await.unwrap();
    rig.tick().await;
    assert_eq!(rig.requests().await, [""; 0]);

    rig.press(&officer(accept)).await.unwrap();
    rig.tick().await;
    assert_eq!(rig.requests().await.len(), 6);
    assert_eq!(rig.notices_with("Role review"), 5, "a few at a time");
    rig.tick().await;
    assert_eq!(rig.notices_with("Role review"), 6);
    assert_eq!(rig.changes().len(), 10, "nothing is removed by itself");
}

#[tokio::test]
async fn a_lapsed_membership_is_reviewed() {
    let rig = Rig::new(builders([])).await;
    // More than one question to the website holds.
    for id in 1..=150 {
        rig.link(id, &format!("m-{id}"), true).await;
        rig.join(id, &[MEMBER]);
    }
    // Lapsed, but one does not have the role and the other is not in the server.
    for id in [151, 152] {
        rig.link(id, &format!("m-{id}"), false).await;
    }
    rig.join(151, &[]);
    rig.lapse("m-120");
    rig.tick().await;
    assert_eq!(rig.requests().await, ["review 120 open"]);
    let question = rig.notices().pop().unwrap();
    assert!(question.text.contains("membership list"));
    assert_eq!(buttons(&question), ["roles:yes:1", "roles:no:1"]);
    assert_eq!(rig.changes(), []);

    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes(), [(120, MEMBER, RoleAction::Remove)]);
    assert_eq!(rig.requests().await, ["review 120 yes"]);
    let settled = rig.last_edit();
    assert!(
        settled
            .text
            .contains(&format!("**Removed** by <@{OFFICER}>"))
    );
    assert_eq!(settled.components, []);
}

#[tokio::test]
async fn a_broken_membership_list_reviews_nobody() {
    let rig = Rig::new(builders([])).await;
    for id in 1..=20 {
        rig.link(id, &format!("m-{id}"), true).await;
        rig.join(id, &[MEMBER]);
    }
    rig.tick().await;
    // An error.
    let failure = Some(SendError::Temporary("synthetic"));
    rig.fakes.world.fail_with(failure);
    rig.next_day().await;
    rig.fakes.world.fail_with(None);
    // Empty.
    let all = std::mem::take(&mut *rig.fakes.world.memberships.lock().unwrap());
    rig.next_day().await;
    assert_eq!(rig.notices_with("Problem: The membership list"), 1);
    // The linked people are there, but the list as a whole shrank.
    *rig.fakes.world.memberships.lock().unwrap() = all;
    for id in 100..200 {
        rig.membership(&format!("m-{id}"));
    }
    rig.next_day().await;
    assert_eq!(rig.notices_with("Solved: The membership list"), 1);
    for id in 100..200 {
        rig.lapse(&format!("m-{id}"));
    }
    rig.lapse("m-1");
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), ["roles:accept:members-total:19"]);
    // Many linked people are gone from a list of the usual length.
    for id in 1..=8 {
        rig.lapse(&format!("m-{id}"));
    }
    for id in 200..308 {
        rig.membership(&format!("m-{id}"));
    }
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), ["roles:accept:members-linked:12"]);

    assert_eq!(rig.requests().await, [""; 0]);
    assert_eq!(rig.changes(), []);
    rig.press(&officer("accept:members-linked:12"))
        .await
        .unwrap();
    rig.tick().await;
    assert_eq!(rig.requests().await.len(), 8);
}

#[tokio::test]
async fn keep_is_remembered_until_the_person_returns_to_the_list() {
    let rig = reviewed_builder().await;
    rig.press(&officer("no:1")).await.unwrap();
    assert!(rig.last_edit().text.contains("**Kept**"));
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 1 no"]);
    let rig = rig.restart(200, builders([1, 2])).await;
    rig.next_day().await;
    let rig = rig.restart(200, builders([2])).await;
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 1 closed", "review 1 open"]);
    assert_eq!(rig.changes().len(), 2, "the bot removed nothing");
}

#[tokio::test]
async fn a_review_closes_when_the_person_returns_to_the_list() {
    let rig = reviewed_builder().await;
    let rig = rig.restart(200, builders([1, 2])).await;
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 1 closed"]);
    rig.press(&officer("yes:1")).await.unwrap();
    assert!(rig.last_response().1.contains("already handled"));
    assert_eq!(rig.changes().len(), 2);
}

#[tokio::test]
async fn someone_who_leaves_during_a_review_is_left_alone() {
    let rig = reviewed_builder().await;
    rig.leave(1);
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.requests().await, ["review 1 closed"]);
    assert!(rig.last_edit().text.contains("left the server"));
    assert_eq!(rig.changes().len(), 2);
}

#[tokio::test]
async fn a_change_cut_short_still_counts_as_the_bots() {
    let rig = Rig::new(builders([2])).await;
    rig.join(1, &[BUILDER]);
    rig.sql(|db| {
        db.execute(
            "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
             VALUES (1, 1, 802, 'add', 'synthetic', 'started')",
            [],
        )
    })
    .await;
    rig.tick().await;
    assert_eq!(rig.requests().await, ["review 1 open"]);
    assert_eq!(rig.notices_with("The bot stopped while changing"), 1);
}

// Decisions.

#[tokio::test]
async fn only_one_of_two_officers_decides() {
    let rig = waiting_help().await;
    let first = officer("yes:1");
    let second = press_by(SECOND_OFFICER, &[OFFICER_ROLE], "no:1");
    let (one, two) = tokio::join!(rig.press(&first), rig.press(&second));
    one.unwrap();
    two.unwrap();
    let requests = rig.requests().await;
    let approved = requests == [format!("help {PERSON} yes")];
    assert!(approved || requests == [format!("help {PERSON} no")]);
    assert_eq!(rig.changes().len(), usize::from(approved));
    let refusals = rig.fakes.world.effects().into_iter().filter(|effect| {
        matches!(effect, Effect::Response(response)
            if response.data.as_ref().and_then(|data| data.content.as_deref())
                .is_some_and(|text| text.contains("already handled")))
    });
    assert_eq!(refusals.count(), 1);
}

#[tokio::test]
async fn the_same_button_pressed_many_times_changes_one_role() {
    let rig = waiting_help().await;
    let press = officer("yes:1");
    let presses = (0..8).map(|_| rig.press(&press));
    for result in futures_util::future::join_all(presses).await {
        result.unwrap();
    }
    assert_eq!(rig.changes(), [(PERSON, MEMBER, RoleAction::Add)]);
}

#[tokio::test]
async fn only_officers_can_use_the_officers_buttons_and_commands() {
    let rig = waiting_help().await;
    let mut elsewhere = officer("yes:1");
    elsewhere.guild_id = Some(Id::new(GUILD + 1));
    let mut direct = officer("yes:1");
    direct.guild_id = None;
    direct.user = direct.member.take().unwrap().user;
    let mut presses = vec![elsewhere, direct];
    for action in [
        "yes:1",
        "no:1",
        "accept:members-total:1",
        &format!("forget:{PERSON}"),
        "unknown",
    ] {
        presses.push(press_by(PERSON, &[MEMBER, MENTOR], action));
    }
    for name in [officers::SUMMARY, officers::FORGET] {
        presses.push(from(command_json(name), PERSON, &[MEMBER]));
    }
    for press in presses {
        rig.press(&press).await.unwrap();
        let (_, text, private) = rig.last_response();
        assert_eq!((text.as_str(), private), (messages::OFFICERS_ONLY, true));
    }
    assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);
    assert_eq!(rig.changes(), []);
}

#[tokio::test]
async fn a_failed_change_leaves_the_request_open() {
    let rig = waiting_help().await;
    let mut screening = member(PERSON, &[]);
    screening.pending = true;
    rig.fakes.world.join(screening);
    rig.press(&officer("yes:1")).await.unwrap();
    let again = rig.last_edit();
    assert!(again.text.contains("join screening"), "{}", again.text);
    assert_eq!(buttons(&again), ["roles:yes:1", "roles:no:1"]);
    assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);

    // Discord is down: the press fails, and nothing may happen later.
    rig.join(PERSON, &[]);
    let failure = SendError::Temporary("synthetic");
    rig.fakes.world.fail_with(Some(failure));
    assert_eq!(rig.press(&officer("yes:1")).await, Err(failure.into()));
    rig.fakes.world.fail_with(None);
    assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);
    assert_eq!(rig.changes(), []);

    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes(), [(PERSON, MEMBER, RoleAction::Add)]);
}

#[tokio::test]
async fn a_decision_cut_short_can_be_made_again() {
    let rig = waiting_help().await;
    let store = rig.fakes.context.store.clone();
    let claim = async |officer| {
        let now = rig.fakes.clock.now();
        state::claim(&store, 1, Id::new(officer), now)
            .await
            .unwrap()
    };
    assert!(claim(OFFICER).await.is_some());
    // The bot stops here and starts again.
    assert_eq!(claim(SECOND_OFFICER).await, None);
    rig.fakes.clock.advance(5 * 60);
    assert!(claim(SECOND_OFFICER).await.is_some());
    // A request that is settled cannot be claimed, however old it is.
    let now = rig.fakes.clock.now();
    state::finish(&store, 1, Decision::No, now).await.unwrap();
    rig.fakes.clock.advance(DAY);
    assert_eq!(claim(OFFICER).await, None);
}

// Asking for help.

#[tokio::test]
async fn help_works_from_a_direct_message_and_can_be_denied() {
    let rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    let press = button_json("roles:help:lapsed", false);
    rig.press(&serde_json::from_value(press).unwrap())
        .await
        .unwrap();
    assert!(rig.last_edit().text.contains("Officers have your request"));
    assert!(rig.last_response().2, "only the person sees it");
    let question = rig.notices().pop().unwrap();
    assert!(question.text.contains("can no longer use the email"));
    rig.press(&officer("no:1")).await.unwrap();
    assert!(rig.last_edit().text.contains("**Denied**"));
    assert_eq!(rig.changes(), []);
}

#[tokio::test]
async fn help_is_limited_and_only_for_those_who_need_it() {
    let rig = Rig::new(builders([])).await;
    let ask = async || {
        rig.press(&press_by(PERSON, &[], "help:asked"))
            .await
            .unwrap();
        rig.last_edit().text
    };
    assert!(ask().await.contains("Join the server"));
    rig.join(PERSON, &[MEMBER]);
    assert!(ask().await.contains("already have the Member role"));
    rig.join(PERSON, &[]);
    for id in 1..=3 {
        assert!(ask().await.contains("Officers have"));
        assert!(ask().await.contains("already have your request"));
        rig.press(&officer(&format!("no:{id}"))).await.unwrap();
    }
    assert!(ask().await.contains("message an officer"));
    rig.fakes.clock.advance(31 * DAY);
    assert!(ask().await.contains("Officers have"));
}

#[tokio::test]
async fn nothing_a_person_could_type_is_stored_or_shown() {
    let rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    let press = press_by(PERSON, &[], "help:someone@example.com");
    rig.press(&press).await.unwrap();
    let reason: String = rig
        .sql(|db| db.query_row("SELECT reason FROM roles_requests", [], |row| row.get(0)))
        .await;
    assert_eq!(reason, "asked");
    assert!(!format!("{:?}", rig.fakes.world.effects()).contains("example.com"));
}

#[tokio::test]
async fn a_request_waits_until_officers_can_be_told() {
    let rig = Rig::with(Fakes::with_practice_mode(true), 200, builders([1])).await;
    rig.join(1, &[]);
    rig.join(PERSON, &[]);
    rig.press(&press_by(PERSON, &[], "help:asked"))
        .await
        .unwrap();
    rig.tick().await;
    rig.fakes.clock.advance(LAUNCHPAD_EVERY);
    rig.tick().await;
    assert_eq!(rig.notices(), []);
    assert_eq!(rig.changes(), []);

    // Officers can read what would have happened. The bot noted the same role only once.
    rig.press(&from(
        command_json(officers::SUMMARY),
        OFFICER,
        &[OFFICER_ROLE],
    ))
    .await
    .unwrap();
    let (_, text, private) = rig.last_response();
    assert!(private);
    let expected = format!("Practice mode: would have given <@&{BUILDER}>: 1");
    assert!(text.contains(&expected), "{text}");
    assert!(text.contains("Help requests: 1"), "{text}");

    // Approving during practice changes nothing and keeps the request.
    rig.press(&officer("yes:1")).await.unwrap();
    assert!(rig.last_edit().text.contains("practice mode is on"));

    // Practice mode ends, with the same database.
    let live = Fakes::new();
    let path = rig.fakes.dir.path().join("bot.sqlite3");
    let mut context = live.context.clone();
    context.store = Store::open(&path).unwrap();
    rig.roles.post_requests(&context).await.unwrap();
    rig.roles.post_requests(&context).await.unwrap();
    let shown = live.world.effects();
    assert_eq!(shown.len(), 1, "{shown:?}");
}

// Deletion.

#[tokio::test]
async fn an_officer_can_delete_a_person_from_every_table() {
    let rig = waiting_help().await;
    rig.press(&officer("yes:1")).await.unwrap();
    rig.link(PERSON, "m-1", true).await;
    rig.link(2, "m-2", true).await;
    // Every feature's tables count, whatever they are.
    rig.sql(|db| {
        db.execute_batch(
            "CREATE TABLE later_things (discord_id INTEGER, x);
             INSERT INTO later_things VALUES (400, 1), (400, 2), (2, 3);
             CREATE TABLE later_met (discord_id INTEGER PRIMARY KEY);
             INSERT INTO later_met VALUES (400), (2);",
        )
    })
    .await;

    let mut command = command_json(officers::FORGET);
    command["data"]["options"] =
        json!([{"name": "person", "type": 6, "value": PERSON.to_string()}]);
    rig.press(&from(command, OFFICER, &[OFFICER_ROLE]))
        .await
        .unwrap();
    assert!(rig.last_response().1.contains("cannot be undone"));
    assert_eq!(rig.requests().await.len(), 1, "it asks first");

    rig.press(&officer(&format!("forget:{PERSON}")))
        .await
        .unwrap();
    let answer = rig.last_response().1;
    for expected in [
        "Deleted 5 stored records",
        "limits, such as failed codes, start again",
        "roles did not change",
        "keeps only their Discord ID",
    ] {
        assert!(answer.contains(expected), "{answer}");
    }
    assert_eq!(rig.changes().len(), 1, "their roles did not change");
    let left: Vec<(String, i64)> = rig
        .sql(|db| {
            let mut left = Vec::new();
            for table in state::tables_about_people(db)? {
                let count = format!("SELECT count(*) FROM {table} WHERE discord_id = 400");
                let count = db.query_row(&count, [], |row| row.get(0))?;
                if count > 0 {
                    left.push((table, count));
                }
            }
            Ok(left)
        })
        .await;
    // Only the marker, so that the person does not look new and is not invited again.
    assert_eq!(left, [("later_met".to_owned(), 1)]);
    let others: i64 = rig
        .sql(|db| db.query_row("SELECT count(*) FROM members", [], |row| row.get(0)))
        .await;
    assert_eq!(others, 1);
    // An old button must not reach a newer request that got the same number.
    rig.press(&press_by(PERSON, &[], "help:asked"))
        .await
        .unwrap();
    assert_eq!(rig.notices_with("Help request 2"), 1);
    // The person was also an officer who decided things.
    rig.press(&officer("no:2")).await.unwrap();
    rig.press(&officer(&format!("forget:{OFFICER}")))
        .await
        .unwrap();
    let officers: i64 = rig
        .sql(|db| {
            db.query_row("SELECT count(officer_id) FROM roles_requests", [], |row| {
                row.get(0)
            })
        })
        .await;
    assert_eq!(officers, 0);
}

/// The deletion finds people by the column `discord_id`, in every feature's tables. A new column
/// that ends in `_id` fails here until someone has decided what it holds.
#[tokio::test]
async fn discord_ids_of_people_are_only_in_columns_called_discord_id() {
    const NOT_A_PERSON: [&str; 6] = [
        "membership_id",
        "role_id",
        "message_id",
        "request_id",
        "channel_id",
        "application_id",
    ];
    // The deletion clears this one by itself.
    const CLEARED: &str = "roles_requests.officer_id";
    // The name of a feature.
    const FEATURE: &str = "migrations.owner";
    let rig = Rig::new(builders([])).await;
    let columns: Vec<(String, String)> = rig
        .sql(|db| {
            db.prepare(
                "SELECT t.name, c.name FROM sqlite_schema AS t
                 JOIN pragma_table_info(t.name) AS c WHERE t.type = 'table'",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
        })
        .await;
    assert!(columns.len() > 20);
    for (table, column) in columns {
        let person = ["user", "person", "account", "author", "officer", "owner"];
        let suspect = column.ends_with("_id") || person.iter().any(|word| column.contains(word));
        let known = column == "discord_id"
            || NOT_A_PERSON.contains(&column.as_str())
            || [CLEARED, FEATURE].contains(&format!("{table}.{column}").as_str());
        assert!(
            !suspect || known,
            "{table}.{column}: does it hold a person's Discord ID?"
        );
    }
}

/// A `_met` table survives a deletion, so it may hold nothing about a person but their ID. A
/// table that marks people under another name would be emptied, and they would be invited again.
fn met_tables_hold_only_the_id(db: &rusqlite::Connection) -> rusqlite::Result<bool> {
    let wrong: i64 = db.query_row(
        "SELECT count(*) FROM sqlite_schema AS t WHERE t.type = 'table' AND t.name GLOB '*_met'
         AND (SELECT group_concat(name) FROM pragma_table_info(t.name)) IS NOT 'discord_id'",
        [],
        |row| row.get(0),
    )?;
    Ok(wrong == 0)
}

#[tokio::test]
async fn tables_of_people_the_bot_has_met_hold_only_their_ids() {
    let rig = Rig::new(builders([])).await;
    assert!(rig.sql(|db| met_tables_hold_only_the_id(db)).await);
    // The check itself can fail.
    rig.sql(|db| db.execute_batch("CREATE TABLE later_met (discord_id INTEGER)"))
        .await;
    assert!(rig.sql(|db| met_tables_hold_only_the_id(db)).await);
    rig.sql(|db| db.execute_batch("ALTER TABLE later_met ADD COLUMN at INTEGER"))
        .await;
    assert!(!rig.sql(|db| met_tables_hold_only_the_id(db)).await);
}

#[tokio::test]
async fn officers_learn_which_messages_to_delete_by_hand() {
    let rig = waiting_help().await;
    let store = &rig.fakes.context.store;
    let refused = Some(SendError::Refused("synthetic"));
    let link = format!("https://discord.com/channels/{GUILD}/{CHANNEL}/");

    // At once, in the answer to the officer. The database is done by then.
    state::forget(store, Id::new(PERSON)).await.unwrap();
    rig.fakes.world.fail_with(refused);
    let by_hand = rig.roles.redact(&rig.fakes.context).await.unwrap();
    assert_eq!(by_hand.len(), 1);
    assert_eq!(rig.requests().await, [""; 0]);
    let press = officer(&format!("forget:{PERSON}"));
    let told = rig
        .roles
        .take_out_of_messages(&press, "Deleted.".into(), &rig.fakes.context);
    assert!(told.await.is_err(), "the officer was not told");
    assert_eq!(state::redactions(store).await.unwrap().len(), 1);

    // Later, in the officer channel, and only once.
    rig.roles
        .finish_deletions(&rig.fakes.context)
        .await
        .unwrap();
    assert_eq!(state::redactions(store).await.unwrap().len(), 1);
    rig.fakes.world.fail_with(None);
    let text = messages::delete_by_hand(Id::new(GUILD), Id::new(CHANNEL), &by_hand);
    assert!(text.contains(&format!("{link}{}", by_hand[0])), "{text}");
}

#[tokio::test]
async fn deletion_closes_open_requests_and_takes_the_person_out_of_the_messages() {
    let rig = waiting_help().await;
    let redactions = || {
        let effects = rig.fakes.world.effects().into_iter();
        effects
            .filter_map(|effect| match effect {
                Effect::OfficerEdit(_, message) => Some(message),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // Discord fails at first, so the message is changed later.
    let store = &rig.fakes.context.store;
    state::forget(store, Id::new(PERSON)).await.unwrap();
    rig.fakes
        .world
        .fail_with(Some(SendError::Temporary("synthetic")));
    rig.roles.redact(&rig.fakes.context).await.unwrap();
    rig.fakes.world.fail_with(None);
    assert_eq!(redactions(), []);
    rig.tick().await;
    rig.tick().await;
    assert_eq!(redactions(), [messages::redacted(1)], "once");
    assert_eq!(rig.requests().await, [""; 0]);
    // The old button does nothing any more.
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes(), []);

    // The same through the button, for a removal review.
    let rig = reviewed_builder().await;
    rig.press(&officer("forget:1")).await.unwrap();
    let edited = rig.fakes.world.effects().pop().unwrap();
    assert!(matches!(edited, Effect::OfficerEdit(_, message) if message == messages::redacted(1)));
}

#[tokio::test]
async fn deletion_during_a_decision_or_a_posting_leaves_no_name_behind() {
    let rig = waiting_help().await;
    let store = &rig.fakes.context.store;
    let now = rig.fakes.clock.now();
    state::claim(store, 1, Id::new(OFFICER), now)
        .await
        .unwrap()
        .unwrap();
    state::forget(store, Id::new(PERSON)).await.unwrap();
    assert_eq!(state::finish(store, 1, Decision::Yes, now).await, Ok(false));
    assert_eq!(state::release(store, 1).await, Ok(false));
    state::mark_posted(store, 1, Id::new(77), now)
        .await
        .unwrap();
    let left = state::redactions(store).await.unwrap();
    assert!(left.contains(&(Id::new(77), 1)), "{left:?}");
}

#[tokio::test]
async fn deleting_the_newest_log_entries_does_not_hide_later_ones() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    rig.tick().await;
    assert_eq!(rig.notices_with("<@1> got"), 1);
    rig.press(&officer("forget:1")).await.unwrap();
    // The next entry gets the deleted one's number.
    let rig = rig.restart(200, builders([2])).await;
    rig.join(2, &[]);
    rig.tick().await;
    assert_eq!(rig.notices_with("<@2> got"), 1);
}

// Alerts and the role log.

#[tokio::test]
async fn a_failing_service_is_reported_once_a_day_and_when_it_works_again() {
    let rig = Rig::with(Fakes::new(), 500, json!({})).await;
    let failing = || rig.notices_with("Problem: The officer dashboard");
    rig.tick().await;
    assert_eq!(failing(), 0, "it may pass by itself");
    for _ in 0..12 {
        rig.fakes.clock.advance(LAUNCHPAD_EVERY);
        rig.tick().await;
    }
    assert_eq!(failing(), 1);
    // A restart does not repeat it, and a day later it is still a problem.
    let rig = rig.restart(500, json!({})).await;
    rig.tick().await;
    assert_eq!(rig.notices_with("Problem: The officer dashboard"), 1);
    rig.next_day().await;
    assert_eq!(rig.notices_with("Problem: The officer dashboard"), 2);
    let rig = rig.restart(200, builders([])).await;
    rig.tick().await;
    rig.fakes.clock.advance(LAUNCHPAD_EVERY);
    rig.tick().await;
    assert_eq!(rig.notices_with("Solved: The officer dashboard"), 1);
}

#[tokio::test]
async fn a_service_that_comes_and_goes_does_not_flood_the_channel() {
    let fakes = Fakes::new();
    let (signals, mut alerts) = (Signals::default(), Alerts::default());
    let trouble = Trouble {
        text: "synthetic",
        lasting: true,
        accept: None,
    };
    for _ in 0..30 {
        signals.trouble(Service::Email, trouble.clone());
        alerts.report(&signals, &fakes.context).await;
        assert_eq!(alerts.failing(), [Service::Email]);
        signals.works(Service::Email);
        alerts.report(&signals, &fakes.context).await;
        assert_eq!(alerts.failing(), []);
        fakes.clock.advance(60);
    }
    assert_eq!(fakes.world.effects().len(), 2);
}

#[tokio::test]
async fn an_alert_that_could_not_be_sent_is_sent_later() {
    let fakes = Fakes::new();
    let (signals, mut alerts) = (Signals::default(), Alerts::default());
    let refused: Result<(), _> = Err(SendError::Refused("synthetic"));
    fakes
        .world
        .fail_with(Some(SendError::Temporary("synthetic")));
    signals.note(Service::Email, &refused);
    alerts.report(&signals, &fakes.context).await;
    fakes.world.fail_with(None);
    signals.note(Service::Email, &refused);
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(fakes.world.effects().len(), 1);
    // The same for the news that it works again.
    fakes
        .world
        .fail_with(Some(SendError::Temporary("synthetic")));
    signals.works(Service::Email);
    alerts.report(&signals, &fakes.context).await;
    fakes.world.fail_with(None);
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(fakes.world.effects().len(), 2);
    // One person's closed DMs are not a fault.
    signals.note::<()>(Service::Discord, &Err(SendError::Closed));
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(alerts.failing(), []);
}

#[tokio::test]
async fn officers_hear_about_a_broken_database() {
    let rig = Rig::new(builders([])).await;
    rig.sql(|db| db.execute_batch("DROP TABLE roles_requests"))
        .await;
    rig.tick().await;
    rig.fakes.clock.advance(5 * 60);
    rig.tick().await;
    assert_eq!(rig.notices_with("Problem: The bot's database"), 1);
}

#[tokio::test]
async fn officers_hear_about_a_role_that_cannot_be_given() {
    let rig = Rig::new(builders([])).await;
    let refused = SendError::Refused("the role is not below the bot's highest role");
    rig.fakes.world.fail_with(Some(refused));
    rig.roles.check_roles(&rig.fakes.context).await;
    rig.fakes.world.fail_with(None);
    let mut alerts = rig.roles.alerts.lock().await;
    alerts.report(&rig.roles.signals, &rig.fakes.context).await;
    assert_eq!(rig.notices().len(), 3);
    assert_eq!(rig.notices_with("not below the bot's highest role"), 3);
}

#[tokio::test]
async fn other_features_services_are_watched() {
    let fakes = Fakes::new();
    let (signals, mut alerts) = (Arc::new(Signals::default()), Alerts::default());
    let mail = Watched::<dyn MailSender> {
        inner: Arc::new(NotSetUp),
        signals: signals.clone(),
    };
    let lookup = Watched::<dyn MemberLookup> {
        inner: Arc::new(NotSetUp),
        signals: signals.clone(),
    };
    let letter = Mail {
        to: "person@example.com".into(),
        subject: String::new(),
        text: "".into(),
        idempotency_key: String::new(),
    };
    assert!(mail.send(&letter).await.is_err());
    assert!(lookup.find(&letter.to).await.is_err());
    assert!(lookup.existing(&[]).await.is_err());
    assert!(lookup.display_name("m-1").await.is_err());
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(alerts.failing(), [Service::Email, Service::Membership]);
    assert!(!format!("{:?}", fakes.world.effects()).contains("example.com"));
}

#[tokio::test]
async fn every_role_change_is_shown_once_with_its_result() {
    let rig = Rig::new(builders([])).await;
    let now = rig.fakes.clock.now();
    rig.sql(move |db| {
        for (id, action, status, at) in [
            (1, "add", "done", now),
            (2, "remove", "done", now),
            (3, "add", "failed", now),
            (4, "add", "started", now),
            (5, "add", "done", now),
        ] {
            db.execute(
                "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
                 VALUES (?1, ?2, 801, ?3, 'synthetic', ?4)",
                rusqlite::params![at, id, action, status],
            )?;
        }
        Ok(())
    })
    .await;
    rig.tick().await;
    rig.tick().await;
    assert_eq!(rig.notices().len(), 1);
    let text = rig.notices().pop().unwrap().text;
    for expected in ["<@1> got", "<@2> lost", "Failed: changing <@&801> for <@3>"] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!text.contains("<@4>"), "still running: {text}");
    // It never finishes: show it, and what came after it.
    rig.fakes.clock.advance(CHANGE_SECONDS);
    rig.tick().await;
    let text = rig.notices().pop().unwrap().text;
    assert!(
        text.contains("for <@4>") && text.contains("<@5> got"),
        "{text}"
    );

    rig.press(&from(
        command_json(officers::SUMMARY),
        OFFICER,
        &[OFFICER_ROLE],
    ))
    .await
    .unwrap();
    let text = rig.last_response().1;
    for expected in [
        "Gave <@&801>: 2",
        "Took away <@&801>: 1",
        "Failed to change <@&801>: 1",
        "Did not finish changing <@&801>: 1",
        "Nothing.",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

// Limits and rules that hold for any input.

/// A fixed sequence of numbers that look random.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}

fn custom_id_text() -> impl Strategy<Value = String> {
    let known = [
        "help",
        "yes",
        "no",
        "accept",
        "forget",
        ":",
        "-",
        "0",
        "7",
        "members-total",
        "9223372036854775808",
    ];
    let piece = prop_oneof![
        4 => prop::sample::select(known.to_vec()).prop_map(str::to_owned),
        1 => any::<String>(),
    ];
    prop::collection::vec(piece, 0..7).prop_map(|pieces| pieces.concat())
}

proptest! {
    #![proptest_config(Config {
        rng_seed: RngSeed::Fixed(1),
        failure_persistence: None,
        ..Config::default()
    })]

    #[test]
    fn any_custom_id_is_read_safely(text in custom_id_text()) {
        match Action::parse(&text) {
            Some(Action::Help(reason)) => prop_assert_eq!(messages::help_reason(reason), reason),
            Some(Action::Accept(_, size)) => prop_assert!(size > 0),
            Some(Action::Decide(_, decision)) => prop_assert_ne!(decision, Decision::Closed),
            Some(Action::Forget(_)) | None => {}
        }
    }

    #[test]
    fn a_sharp_drop_is_a_large_loss_and_never_growth(before in 0..500_i64, now in 0..500_i64) {
        let lost = before - now;
        prop_assert_eq!(sharp_drop(before, now), lost >= 5 && lost * 5 > before);
    }
}

#[test]
fn the_edges_of_a_sharp_drop_and_of_custom_ids() {
    assert!(!sharp_drop(0, 100) && !sharp_drop(100, 100) && !sharp_drop(100, 80));
    assert!(!sharp_drop(4, 0) && sharp_drop(5, 0) && sharp_drop(100, 79));
    let yes = Action::Decide(7, Decision::Yes);
    assert_eq!(Action::parse("yes:7"), Some(yes));
    assert_eq!(Action::parse("forget:7"), Some(Action::Forget(Id::new(7))));
    assert_eq!(Action::parse("forget:0"), None);
}

/// Whatever the lists and roles are, the bot gives only missing Launchpad roles to people on the
/// list, takes none away, and asks only about roles that it gave.
#[tokio::test]
async fn role_decisions_hold_for_random_servers() {
    let mut numbers = Numbers(3);
    for _ in 0..25 {
        let random_list = |numbers: &mut Numbers| -> BTreeSet<(u64, bool)> {
            (0..numbers.below(12))
                .map(|_| (1 + numbers.below(8), numbers.below(2) == 0))
                .collect()
        };
        let answer = |list: &BTreeSet<(u64, bool)>| {
            let entries: Vec<_> = list
                .iter()
                .map(|(id, builder)| entry(*id, if *builder { "builder" } else { "mentor" }))
                .collect();
            json!({ "roles": entries })
        };
        let first = random_list(&mut numbers);
        let second = random_list(&mut numbers);
        let rig = Rig::new(answer(&first)).await;
        let mut before = HashMap::new();
        for id in 1..=8 {
            let all = [BUILDER, MENTOR, MEMBER];
            let held: Vec<_> = all.into_iter().filter(|_| numbers.below(3) == 0).collect();
            rig.join(id, &held);
            before.insert(id, held);
        }
        rig.tick().await;
        let role = |builder| if builder { BUILDER } else { MENTOR };
        let expected: BTreeSet<_> = first
            .iter()
            .map(|(id, builder)| (*id, role(*builder)))
            .filter(|(id, role)| !before[id].contains(role))
            .collect();
        let changes = rig.changes();
        assert!(changes.iter().all(|change| change.2 == RoleAction::Add));
        let given: BTreeSet<_> = changes.iter().map(|change| (change.0, change.1)).collect();
        assert_eq!(given, expected);
        assert_eq!(given.len(), changes.len());

        for (id, held) in &before {
            let mut held = held.clone();
            held.extend(
                given
                    .iter()
                    .filter(|(who, _)| who == id)
                    .map(|(_, role)| *role),
            );
            rig.join(*id, &held);
        }
        let rig = rig.restart(200, answer(&second)).await;
        rig.next_day().await;
        let listed: BTreeSet<_> = second.iter().map(|(id, b)| (*id, role(*b))).collect();
        let reviews: BTreeSet<(u64, u64)> = rig
            .sql(|db| {
                db.prepare("SELECT discord_id, role_id FROM roles_requests")?
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, i64>(0)?.cast_unsigned(),
                            row.get::<_, i64>(1)?.cast_unsigned(),
                        ))
                    })?
                    .collect()
            })
            .await;
        let size = |list: &BTreeSet<_>| i64::try_from(list.len()).unwrap();
        if second.is_empty() || (!first.is_empty() && sharp_drop(size(&first), size(&second))) {
            assert_eq!(reviews, BTreeSet::new());
        } else {
            assert_eq!(reviews, given.difference(&listed).copied().collect());
        }
        assert!(
            rig.changes()
                .iter()
                .all(|change| change.2 == RoleAction::Add)
        );
    }
}

#[test]
fn messages_fit_discords_limits() {
    let person = Id::new(u64::MAX >> 1);
    let role = Id::new(u64::MAX >> 1);
    let entries = vec![
        LogEntry {
            id: 1,
            at: 0,
            person,
            role,
            added: true,
            reason: "Launchpad builder in the officer dashboard".into(),
            status: "started".into(),
        };
        usize::try_from(LOG_LINES).unwrap()
    ];
    let links = vec![Id::new(u64::MAX >> 1); 30];
    let by_hand = messages::delete_by_hand(person.cast(), person.cast(), &links);
    let forgotten = state::Forgotten {
        rows: usize::MAX,
        marker: true,
    };
    let forgotten = messages::forgotten(person, forgotten);
    let mut all = vec![
        messages::role_changes(&entries),
        messages::confirm_forget(person),
        messages::text(format!("{forgotten}\n\n{by_hand}")),
    ];
    for kind in [Kind::Help, Kind::Review] {
        let request = Request {
            id: i64::MAX,
            kind,
            person,
            role,
            reason: "second-account".into(),
        };
        all.push(messages::try_again(&request, &"x".repeat(200)));
    }
    for message in all {
        assert!(message.text.chars().count() <= 2000, "{}", message.text);
        for id in buttons(&message) {
            assert!(id.len() <= 100, "{id}");
        }
    }
}

// Registration.

const GOOD: [(&str, &str); 5] = [
    ("ROLES_MEMBER_ID", "801"),
    ("ROLES_BUILDER_ID", "802"),
    ("ROLES_MENTOR_ID", "803"),
    ("ROLES_OFFICER_ID", "804"),
    ("ROLES_OFFICER_CHANNEL_ID", "300"),
];

fn registered(settings: &[(&str, &str)]) -> (Registry, ConfigError) {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret");
    std::fs::write(&secret, "not-a-real-secret").unwrap();
    let mut settings: HashMap<_, _> = settings.iter().copied().collect();
    if !settings.is_empty() {
        for name in &SETTINGS[6..] {
            settings.insert(name, secret.to_str().unwrap());
        }
    }
    let get = |name: &str| settings.get(name).map(|value| (*value).to_owned());
    let mut reader = Reader::new(&get);
    let mut registry = Registry {
        mail: Some(Arc::new(NotSetUp)),
        member_lookup: Some(Arc::new(NotSetUp)),
        ..Registry::default()
    };
    register(&mut reader, &mut registry);
    (registry, reader.finish())
}

#[test]
fn the_feature_needs_all_of_its_settings_or_none() {
    let (registry, problems) = registered(&[]);
    assert!(registry.features.is_empty() && problems.is_empty());

    let mut settings = GOOD.to_vec();
    settings.push(("ROLES_DASHBOARD_URL", "https://dashboard.example.com/"));
    let (registry, problems) = registered(&settings);
    assert!(problems.is_empty(), "{problems}");
    assert_eq!(registry.officer_channel, Some(Id::new(300)));
    assert!(registry.mail.is_some() && registry.member_lookup.is_some());
    let feature = &registry.features[0];
    assert_eq!(feature.name(), "roles");
    let commands = feature.commands();
    let names: Vec<_> = commands
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(names, ["roles-summary", "roles-forget"]);

    let (registry, problems) = registered(&GOOD);
    assert!(registry.features.is_empty());
    assert!(problems.to_string().contains("ROLES_DASHBOARD_URL"));
    for url in [
        "http://dashboard.example.com",
        "https://",
        "https://dashboard.example.com/path",
        "https://user@dashboard.example.com",
    ] {
        settings.push(("ROLES_DASHBOARD_URL", url));
        let problems = registered(&settings).1.to_string();
        assert!(
            problems.contains("must be the dashboard's address"),
            "{url}"
        );
        // The example in the message starts the same way.
        assert!(url == "https://" || !problems.contains(url), "{problems}");
    }
    settings.push(("ROLES_DASHBOARD_URL", "https://dashboard.example.com"));
    settings.push(("ROLES_BUILDER_ID", "804"));
    assert!(
        registered(&settings)
            .1
            .to_string()
            .contains("must all differ")
    );
}

#[tokio::test]
async fn the_background_job_works_and_never_ends() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    let context = rig.fakes.context.clone();
    let feature = RolesFeature(Arc::new(rig.roles));
    let job = feature.tasks(&context).pop().unwrap();
    let job = tokio::spawn(job);
    let world = rig.fakes.world.clone();
    crate::testing::until(|| !world.effects().is_empty()).await;
    assert!(!job.is_finished());
    job.abort();
    // Events that are not for this feature change nothing.
    let joined = serde_json::from_value(member_json(5, &[])).unwrap();
    let joined = Incoming::MemberJoined(Arc::new(joined));
    feature.handle(joined, &context).await.unwrap();
    let press = Incoming::Interaction(Arc::new(officer("unknown")));
    assert!(feature.handle(press, &context).await.is_err());
}
