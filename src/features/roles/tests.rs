//! The whole feature against fakes, one journey per test.

mod left;
mod practice;
mod status;

use super::{
    alerts::{Alerts, Question, Service, Signals, Trouble, Watched},
    messages,
    officers::Action,
    review::{sharp_drop, too_many},
    state::{self, Decision, Kind, LogEntry, Press},
    *,
};
use crate::{
    clock::Clock as _,
    config::ConfigError,
    features::parse_custom_id,
    officer_channel::{NotPrivate, OfficerChannel, Viewer},
    outbound::{
        AccountList, Existing, InteractionReplies, Linked, Mail, MailSender, MemberLookup,
        NOT_SENT, NotSetUp, OfficerNotices, Outbound, Outgoing, RoleAction, RoleChange,
        RoleChanges, Senders, ServerMembers,
    },
    store::Store,
    testing::{
        CHANNEL, Effect, FakeWorld, Fakes, GUILD, Logs, PERSON,
        http::{self, FakeHttp},
        payloads::{button_json, command_json, member, member_json},
    },
};
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::atomic::AtomicBool};
use tracing::Level;
use twilight_model::{
    application::interaction::Interaction,
    channel::message::{Component, MessageFlags},
    guild::Member,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::marker::MessageMarker,
};

const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const MENTOR: u64 = 803;
const OFFICER_ROLE: u64 = 804;
const OFFICER: u64 = 901;
const SECOND_OFFICER: u64 = 902;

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

    /// A decision is pressed on the message about its request, unless the test chose another one.
    async fn press(&self, interaction: &Interaction) -> Result<(), Failure> {
        let mut press = interaction.clone();
        let action = parse_custom_id(&press).and_then(|(_, action)| Action::parse(action));
        if let Some(Action::Decide(request, _)) = action
            && let Some(message) = &mut press.message
            && message.id == Id::new(500)
            && let Some(shown) = self.shown(request).await
        {
            message.id = shown;
        }
        self.roles.interaction(&press, &self.fakes.context).await
    }

    /// The message that the bot recorded for a request.
    async fn shown(&self, request: i64) -> Option<Id<MessageMarker>> {
        let query = "SELECT max(message_id) FROM roles_requests WHERE id = ?1";
        let shown: Option<i64> = self
            .sql(move |db| db.query_row(query, [request], |row| row.get(0)))
            .await;
        shown.map(|id| Id::new(id.cast_unsigned()))
    }

    /// The buttons of the questions about a list, each once, oldest first.
    fn questions(&self, list: &str) -> Vec<String> {
        let mut asked: Vec<_> = self.notices().iter().flat_map(buttons).collect();
        asked.retain(|button| button.starts_with(&format!("roles:accept:{list}:")));
        asked.dedup();
        asked
    }

    /// An officer confirms a list, with the button of its first, second or later question.
    async fn accept(&self, list: &str, question: usize) -> Result<(), Failure> {
        let button = &self.questions(list)[question - 1];
        let action = button.strip_prefix("roles:").unwrap();
        self.press(&officer(action)).await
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

/// How the dashboard itself says no.
fn refusal() -> Value {
    json!({"error": {"code": "unauthenticated", "message": "synthetic"}})
}

#[tokio::test]
async fn the_credential_to_replace_is_named_only_when_it_is_known() {
    for (status, answer, token, both) in [
        (401, refusal(), "expired or was revoked", false),
        (403, refusal(), "lacks the scope", false),
        // Cloudflare Access can answer with the same codes.
        (401, json!({}), "", true),
        (403, json!({"error": "synthetic"}), "", true),
    ] {
        let (roles, _server) = roles(status, answer).await;
        let error = roles.dashboard.launchpad().await.unwrap_err().to_string();
        assert!(error.contains(token), "{error}");
        assert_eq!(error.contains("Check both credentials"), both, "{error}");
    }
}

#[tokio::test]
async fn an_unusable_answer_from_the_dashboard_is_an_error() {
    let good = json!({"discordId": "1", "kind": "builder"});
    for (status, answer, lasting) in [
        (401, json!({}), true),
        (403, json!("text"), true),
        (401, refusal(), true),
        (302, json!({}), true),
        (404, json!({}), false),
        (500, json!({}), false),
        (200, json!("text"), false),
        (200, json!({}), false),
        (200, json!([good]), false),
        (200, json!({"roles": [good, {"discordId": "1"}]}), false),
        (200, json!({"roles": [good, {"kind": "builder"}]}), false),
        // Nobody knows whether these are builders or mentors.
        (200, json!({"roles": [good, "text"]}), false),
        (
            200,
            json!({"roles": [good, {"discordId": "2", "kind": 1}]}),
            false,
        ),
        (
            200,
            json!({"roles": [good, {"discordId": 2, "kind": "mentor"}]}),
            false,
        ),
        // It would look as if everyone had left.
        (200, json!({"roles": [entry(2, "owner")]}), false),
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

/// It arrives in several parts.
#[tokio::test]
async fn a_long_list_from_the_dashboard_is_read_whole() {
    let (roles, _server) = roles(200, builders(1..=2000)).await;
    assert_eq!(roles.dashboard.launchpad().await.unwrap().len(), 2000);
}

#[tokio::test]
async fn a_newer_dashboard_can_add_kinds_and_fields() {
    let mut builder = entry(1, "builder");
    builder["cohort"] = json!({"number": 3, "active": true});
    let newer = json!({"kind": "judge", "discordId": null});
    let list = json!({"roles": [builder, entry(2, "judge"), newer], "version": 2});
    let (roles, _server) = roles(200, list).await;
    let only = BTreeSet::from([(Id::new(1), dashboard::Kind::Builder)]);
    assert_eq!(roles.dashboard.launchpad().await, Ok(only));
}

#[tokio::test]
async fn a_list_that_cannot_be_read_is_told_to_officers_and_reviews_nobody() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    rig.tick().await;
    rig.join(1, &[BUILDER]);
    let unknown = json!({"roles": [entry(1, "judge")]});
    let rig = rig.restart(200, unknown).await;
    rig.next_day().await;
    rig.fakes.clock.advance(LAUNCHPAD_EVERY);
    rig.tick().await;
    assert_eq!(rig.notices_with("could not be read"), 1);
    assert_eq!(rig.requests().await, [""; 0]);
    assert_eq!(rig.changes().len(), 1);
}

// Removal reviews.

/// Each one asks the dashboard and the website about everyone.
#[tokio::test]
async fn the_daily_reviews_do_not_run_every_minute() {
    let rig = Rig::new(builders([1])).await;
    rig.join(1, &[BUILDER]);
    rig.tick().await;
    let asked = || rig.server.matching("launchpad-roles").len();
    let first = asked();
    rig.minutes(9).await;
    assert_eq!(asked(), first);
    // Once for the review, and once to give roles.
    rig.next_day().await;
    assert_eq!(asked(), first + 2);
}

#[tokio::test]
async fn a_role_that_the_bot_did_not_give_is_never_reviewed() {
    let rig = Rig::new(builders([1, 2])).await;
    rig.join(1, &[BUILDER]);
    rig.join(2, &[]);
    rig.join(3, &[MEMBER]);
    rig.tick().await;
    rig.join(2, &[BUILDER]);
    let rig = rig.restart(200, builders([9])).await;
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
    assert_eq!(buttons(&alert), rig.questions("launchpad"));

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
    assert_eq!(buttons(&alert), rig.questions("launchpad"));

    assert!(alert.text.contains("up for review: 6"), "{}", alert.text);

    let accept = buttons(&alert).remove(0);
    let accept = accept.strip_prefix("roles:").unwrap();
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
    assert_eq!(buttons(&alert), rig.questions("members"));
    // Many linked people are gone from a list of the usual length.
    for id in 1..=8 {
        rig.lapse(&format!("m-{id}"));
    }
    for id in 200..308 {
        rig.membership(&format!("m-{id}"));
    }
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("members")[1..]);

    assert_eq!(rig.requests().await, [""; 0]);
    assert_eq!(rig.changes(), []);
    rig.accept("members", 2).await.unwrap();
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
        "accept:members:1",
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
        let shown = rig.shown(1).await;
        state::claim(&store, 1, shown, Id::new(officer), now)
            .await
            .unwrap()
    };
    assert!(matches!(claim(OFFICER).await, Press::Claimed(_)));
    // The bot stops here and starts again.
    assert_eq!(claim(SECOND_OFFICER).await, Press::Settled);
    rig.fakes.clock.advance(5 * 60);
    assert!(matches!(claim(SECOND_OFFICER).await, Press::Claimed(_)));
    // A request that is settled cannot be claimed, however old it is.
    let now = rig.fakes.clock.now();
    state::finish(&store, 1, Decision::No, now).await.unwrap();
    rig.fakes.clock.advance(DAY);
    assert_eq!(claim(OFFICER).await, Press::Settled);
}

#[tokio::test]
async fn approving_in_practice_mode_changes_nothing_and_keeps_the_request() {
    let rig = waiting_help().await;
    rig.fakes.context.outbound.practice_from_now_on();
    rig.press(&officer("yes:1")).await.unwrap();
    assert!(rig.last_edit().text.contains("practice mode is on"));
    assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);
    assert_eq!(rig.changes(), []);
}

/// The database was replaced, so request 1 is about someone else than the old message with that
/// number.
#[tokio::test]
async fn an_old_button_does_not_decide_a_new_request() {
    for practice_mode in [false, true] {
        let rig = Rig::with(Fakes::with_practice_mode(practice_mode), 200, builders([])).await;
        rig.join(PERSON, &[]);
        rig.press(&press_by(PERSON, &[], "help:asked"))
            .await
            .unwrap();
        assert_eq!(rig.shown(1).await.is_none(), practice_mode);
        for action in ["yes:1", "no:1"] {
            let mut press = officer(action);
            press.message.as_mut().unwrap().id = Id::new(12345);
            rig.press(&press).await.unwrap();
            let (_, text, private) = rig.last_response();
            assert!(private && text.contains("Nothing was decided"), "{text}");
            assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);
        }
        assert_eq!(rig.changes(), []);
    }
}

#[tokio::test]
async fn a_request_is_decided_only_once_its_message_is_recorded() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    let quirks = quirks(&mut rig, Fault::AnswerLost);
    rig.press(&press_by(PERSON, &[], "help:asked"))
        .await
        .unwrap();
    // Officers see the message, but the bot does not know which one it is.
    let (_, posted) = *quirks.nonces.lock().unwrap().values().next().unwrap();
    let mut press = officer("no:1");
    press.message.as_mut().unwrap().id = posted;
    rig.press(&press).await.unwrap();
    assert!(rig.last_response().1.contains("try again later"));
    assert_eq!(rig.requests().await, [format!("help {PERSON} open")]);
    // The next try learns that, and posts no second message.
    quirks.set(Fault::None);
    rig.minutes(1).await;
    rig.press(&press).await.unwrap();
    assert_eq!(rig.requests().await, [format!("help {PERSON} no")]);
    assert_eq!(rig.notices_with("Help request 1"), 1);
}

#[tokio::test]
async fn an_old_button_does_not_confirm_a_list_in_a_new_database() {
    // Both ask at the same time, about different people.
    let asked = async |left| {
        let rig = Rig::new(builders(1..=10)).await;
        rig.give(1..=10, BUILDER).await;
        rig.list(builders(1..=left));
        rig.next_day().await;
        rig
    };
    let old = asked(4).await.questions("launchpad").remove(0);
    let rig = asked(3).await;
    let old = officer(old.strip_prefix("roles:").unwrap());
    rig.press(&old).await.unwrap();
    assert!(rig.last_response().1.contains("has changed since"));
    rig.tick().await;
    assert_eq!(rig.requests().await, [""; 0]);
    rig.accept("launchpad", 1).await.unwrap();
    rig.tick().await;
    assert_eq!(rig.requests().await.len(), 7);
}

#[tokio::test]
async fn a_role_that_is_no_longer_in_the_settings_is_not_changed() {
    let mut rig = waiting_help().await;
    rig.roles.settings.member = Id::new(810);
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes(), []);
    assert_eq!(rig.requests().await, [format!("help {PERSON} closed")]);
    let text = rig.last_edit().text;
    assert!(text.contains("Ask them to request help again"), "{text}");
    // They can, and then get the new one.
    rig.press(&press_by(PERSON, &[], "help:asked"))
        .await
        .unwrap();
    rig.press(&officer("yes:2")).await.unwrap();
    assert_eq!(rig.changes(), [(PERSON, 810, RoleAction::Add)]);

    let mut rig = reviewed_builder().await;
    rig.roles.settings.builder = Id::new(810);
    rig.press(&officer("yes:1")).await.unwrap();
    let text = rig.last_edit().text;
    assert!(text.contains("no longer include this role"), "{text}");
    assert_eq!(rig.changes().len(), 2, "nothing was removed");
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
    assert!(question.text.contains("says they can't use the email"));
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

    // Officers were not shown the request, so no button decides it.
    rig.press(&officer("yes:1")).await.unwrap();
    assert!(rig.last_response().1.contains("no record of this message"));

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
    assert!(rig.last_response().2, "only the officer sees it");
    assert!(rig.last_edit().text.contains("cannot be undone"));
    assert_eq!(rig.requests().await.len(), 1, "it asks first");

    rig.press(&officer(&format!("forget:{PERSON}")))
        .await
        .unwrap();
    let answer = rig.last_edit().text;
    let names_officer = "requests they decided can still name them";
    assert!(!answer.contains(names_officer), "{answer}");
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
    let answer = rig.last_edit().text;
    assert!(answer.contains(names_officer), "{answer}");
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
    const NOT_A_PERSON: [&str; 8] = [
        "guild_id",
        "membership_id",
        "role_id",
        "message_id",
        "press_id",
        "request_id",
        "channel_id",
        "application_id",
    ];
    // The deletion clears the first by itself, and the second with the person's link.
    const CLEARED: [&str; 2] = [
        "roles_requests.officer_id",
        "verification_notices.linked_id",
    ];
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
        // SQLite does not care about case, but the deletion does.
        let lower = column.to_lowercase();
        let suspect = lower.ends_with("_id") || person.iter().any(|word| lower.contains(word));
        let known = column == "discord_id"
            || NOT_A_PERSON.contains(&column.as_str())
            || CLEARED.contains(&format!("{table}.{column}").as_str())
            || format!("{table}.{column}") == FEATURE;
        assert!(
            !suspect || known,
            "{table}.{column}: does it hold a person's Discord ID? Then call it discord_id, or the \
             deletion misses it. If not, add it to NOT_A_PERSON."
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
    let text = messages::delete_by_hand(Id::new(GUILD), &by_hand);
    assert!(
        text.contains(&format!("{link}{}", by_hand[0].message)),
        "{text}"
    );
}

#[tokio::test]
async fn the_answer_to_a_deletion_says_if_the_bot_keeps_trying() {
    let rig = Rig::new(builders([])).await;
    let press = officer(&format!("forget:{PERSON}"));
    // One answer names only so many messages. The others come later.
    for (count, more) in [(messages::LINKS, false), (messages::LINKS + 1, true)] {
        // From an officer channel of earlier, where the bot changes nothing.
        rig.sql(move |db| {
            for message in 1..=count {
                db.execute(
                    "INSERT INTO roles_redactions (message_id, channel_id, request_id)
                     VALUES (?1, 999, 1)",
                    [i64::try_from(message).unwrap()],
                )?;
            }
            Ok(())
        })
        .await;
        rig.roles
            .take_out_of_messages(&press, "Deleted.".into(), &rig.fakes.context)
            .await
            .unwrap();
        let answer = rig.last_edit().text;
        assert!(answer.contains("delete them by hand"), "{answer}");
        assert_eq!(answer.contains("keeps trying"), more, "{answer}");
    }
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
    assert_eq!(redactions(), [messages::taken_out(1)], "once");
    assert_eq!(rig.requests().await, [""; 0]);
    // The old button does nothing any more.
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes(), []);

    // The same through the button, for a removal review.
    let rig = reviewed_builder().await;
    rig.press(&officer("forget:1")).await.unwrap();
    let edited = rig.fakes.world.effects().pop().unwrap();
    assert!(matches!(edited, Effect::OfficerEdit(_, message) if message == messages::taken_out(1)));
}

#[tokio::test]
async fn deletion_during_a_decision_or_a_posting_leaves_no_name_behind() {
    let rig = waiting_help().await;
    let store = &rig.fakes.context.store;
    let now = rig.fakes.clock.now();
    let shown = rig.shown(1).await;
    let claimed = state::claim(store, 1, shown, Id::new(OFFICER), now).await;
    assert!(matches!(claimed, Ok(Press::Claimed(_))));
    state::forget(store, Id::new(PERSON)).await.unwrap();
    assert_eq!(state::finish(store, 1, Decision::Yes, now).await, Ok(false));
    assert_eq!(state::release(store, 1).await, Ok(false));
    let late = Posted {
        message: Id::new(77),
        channel: Id::new(CHANNEL),
        request: 1,
    };
    state::mark_posted(store, late, now).await.unwrap();
    let left = state::redactions(store).await.unwrap();
    assert!(left.contains(&late), "{left:?}");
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
        question: None,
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
async fn an_alert_that_was_certainly_not_sent_needs_no_second_failure() {
    let fakes = Fakes::new();
    let (signals, mut alerts) = (Signals::default(), Alerts::default());
    signals.note::<()>(Service::Email, &Err(SendError::Refused("synthetic")));
    fakes.world.fail_with(Some(NOT_SENT));
    alerts.report(&signals, &fakes.context).await;
    fakes.world.fail_with(None);
    for _ in 0..2 {
        alerts.report(&signals, &fakes.context).await;
        assert_eq!(fakes.world.effects().len(), 1);
    }
}

#[tokio::test]
async fn officers_hear_once_that_mentions_get_no_thread() {
    let rig = Rig::new(builders([])).await;
    let alert = thread_alert(rig.roles.signals.clone());
    for _ in 0..3 {
        alert(&Err(SendError::Refused(
            "the bot lacks a synthetic permission",
        )));
        rig.tick().await;
        rig.fakes.clock.advance(60);
    }
    let problem = "Answering mentions in threads**\nthe bot lacks a synthetic permission.";
    assert_eq!(rig.notices_with(problem), 1);
    alert(&Ok(()));
    rig.tick().await;
    assert_eq!(rig.notices_with("Solved: Answering mentions in threads"), 1);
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
    let accounts = Watched::<dyn AccountList> {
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
    assert!(accounts.save(&[]).await.is_err());
    alerts.report(&signals, &fakes.context).await;
    let failing = [
        Service::Email,
        Service::Membership,
        Service::MembershipCheck,
        Service::MemberName,
        Service::Accounts,
    ];
    assert_eq!(alerts.failing(), failing);
    assert!(!format!("{:?}", fakes.world.effects()).contains("example.com"));
}

/// After the bot's settings changed, nothing would ever note that it works again.
#[tokio::test]
async fn a_service_that_is_not_set_up_any_more_is_not_failing() {
    let fakes = Fakes::new();
    let (signals, mut alerts) = (Signals::default(), Alerts::default());
    let refused: Result<(), _> = Err(SendError::Refused("synthetic"));
    signals.note(Service::Accounts, &refused);
    signals.note(Service::Email, &refused);
    alerts.report(&signals, &fakes.context).await;
    assert_eq!(alerts.failing(), [Service::Email, Service::Accounts]);

    let mut restarted = Alerts::default();
    restarted.leave_out(Service::Accounts);
    restarted.report(&signals, &fakes.context).await;
    assert_eq!(restarted.failing(), [Service::Email]);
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
    rig.fakes.clock.advance(state::CHANGE_SECONDS);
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
        "members",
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
            Some(Action::Decide(_, decision)) => prop_assert_ne!(decision, Decision::Closed),
            Some(Action::Accept(..) | Action::Forget(_)) | None => {}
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
    assert!(!too_many(0, 0) && !too_many(1, 1) && too_many(2, 9) && !too_many(2, 10));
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
        let size = |length: usize| i64::try_from(length).unwrap();
        let missing: BTreeSet<_> = given.difference(&listed).copied().collect();
        let doubtful = [BUILDER, MENTOR].into_iter().any(|role| {
            let of_role =
                |set: &BTreeSet<(u64, u64)>| set.iter().filter(|one| one.1 == role).count();
            let gone = of_role(&missing);
            gone > 0 && (of_role(&listed) == 0 || too_many(size(gone), size(of_role(&given))))
        });
        if doubtful || sharp_drop(size(first.len()), size(second.len())) {
            assert_eq!(reviews, BTreeSet::new());
        } else {
            assert_eq!(reviews, missing);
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
        usize::try_from(state::LOG_LINES).unwrap()
    ];
    let link = Posted {
        message: person.cast(),
        channel: person.cast(),
        request: 1,
    };
    let by_hand = messages::delete_by_hand(person.cast(), &[link; messages::LINKS]);
    let forgotten = state::Forgotten {
        rows: usize::MAX,
        unsure: vec![i64::MAX; 30],
        decided: true,
        marker: true,
    };
    let forgotten = messages::forgotten(person, &forgotten, person.cast());
    let trouble = Trouble {
        text: "synthetic",
        lasting: true,
        question: Some(Question {
            accept: format!("accept:launchpad:{}", i64::MAX),
            people: i64::MAX,
        }),
    };
    let mut all = vec![
        messages::role_changes(&entries),
        messages::confirm_forget(person, Some(true)),
        messages::confirm_forget(person, None),
        messages::alert(Service::LaunchpadList, &trouble),
        messages::text(format!("{forgotten}\n\n{by_hand}\n\n{}", "x".repeat(70))),
    ];
    for kind in [Kind::Help, Kind::Review] {
        let request = state::Request {
            id: i64::MAX,
            kind,
            person,
            role,
            reason: "second-account".into(),
            created_at: 0,
            linked: false,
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

// Lists that may be wrong, and faults that last.

/// Discord and the website with one thing wrong, chosen by each test.
struct Quirks {
    world: Arc<FakeWorld>,
    clock: Arc<crate::testing::FakeClock>,
    store: Store,
    fault: Mutex<Fault>,
    /// The nonces of the last minutes, and when each message was posted.
    nonces: Mutex<BTreeMap<u64, (i64, Id<MessageMarker>)>>,
    tries: Mutex<Vec<i64>>,
    posted: Mutex<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    /// The role is above the bot's.
    RoleRefused,
    /// The role is fine, but Discord refuses to give it to these people.
    PeopleRefused,
    MembersRefused,
    /// Discord posts the message or changes the role, but the bot never hears so.
    AnswerLost,
    /// Discord could not take the message, and the bot knows it.
    NotSent,
    /// Posting takes a moment.
    Slow,
    EditRefused,
    /// The website says that fewer people exist than it just named.
    TotalTooSmall,
    /// An officer deletes the person while another one's decision reaches this point.
    DeletedAtResponse,
    DeletedAtFetch,
    DeletedAtChange,
    DeletedAtPost,
    /// At the lookup or the response, this SQL breaks the database, maybe after a deletion.
    Breaks {
        deleted: bool,
        at_lookup: bool,
        sql: &'static str,
    },
    /// Discord takes the press, but refuses the answer to it.
    AnswerRefused,
    /// Writing "Denied" into a question takes a moment.
    SlowDenial,
    /// Changing a message to officers takes a moment.
    SlowOfficerEdit,
    /// The database cannot save any more once a message is posted. Messages cannot be edited.
    FullAtPost,
}

const CANNOT_SAVE: &str = "PRAGMA query_only = 1";
const REPAIR: &str = "PRAGMA query_only = 0";
/// Saving a decision finds no request, as if it was settled, and reading requests fails after that.
const CANNOT_CHECK: &str = "ALTER TABLE roles_requests RENAME TO requests;
    CREATE TABLE broken (value INTEGER);
    CREATE VIEW roles_requests AS SELECT * FROM requests
        WHERE (SELECT abs(value) FROM broken) IS NULL;
    CREATE TRIGGER breaks INSTEAD OF UPDATE ON roles_requests
        BEGIN INSERT INTO broken VALUES (1 << 63); END";

const TOO_HIGH: SendError = SendError::Refused("the role is not below the bot's highest role");

impl Quirks {
    fn has(&self, fault: Fault) -> bool {
        *self.fault.lock().unwrap() == fault
    }

    fn set(&self, fault: Fault) {
        *self.fault.lock().unwrap() = fault;
    }

    async fn delete_at(&self, fault: Fault) {
        if self.has(fault) {
            self.set(Fault::None);
            state::forget(&self.store, Id::new(PERSON)).await.unwrap();
        }
    }

    async fn break_at(&self, lookup: bool) {
        let fault = *self.fault.lock().unwrap();
        if let Fault::Breaks {
            deleted,
            at_lookup,
            sql,
        } = fault
            && at_lookup == lookup
        {
            self.set(Fault::None);
            if deleted {
                state::forget(&self.store, Id::new(PERSON)).await.unwrap();
            }
            let breaks = move |db: &mut rusqlite::Connection| db.execute_batch(sql);
            self.store.call(breaks).await.unwrap();
        }
    }
}

impl RoleChanges for Quirks {
    fn change<'a>(
        &'a self,
        change: RoleChange,
        practice_mode: &'a AtomicBool,
    ) -> Boxed<'a, Result<(), SendError>> {
        if self.has(Fault::RoleRefused) || self.has(Fault::PeopleRefused) {
            return Box::pin(async { Err(TOO_HIGH) });
        }
        if self.has(Fault::DeletedAtChange) {
            return Box::pin(async move {
                state::forget(&self.store, change.member).await.unwrap();
                // The next change gets the number of the deleted entry.
                let next = "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
                            VALUES (0, 3, 801, 'add', 'synthetic', 'started')";
                let added = self.store.call(move |db| db.execute(next, [])).await;
                assert_eq!(added.unwrap(), 1);
                self.world.change(change, practice_mode).await
            });
        }
        if self.has(Fault::AnswerLost) {
            return Box::pin(async move {
                self.world.change(change, practice_mode).await?;
                Err(SendError::Temporary("Discord could not be reached"))
            });
        }
        self.world.change(change, practice_mode)
    }

    fn check(&self, role: Id<RoleMarker>) -> Boxed<'_, Result<(), SendError>> {
        if self.has(Fault::RoleRefused) {
            return Box::pin(async { Err(TOO_HIGH) });
        }
        self.world.check(role)
    }
}

impl OfficerNotices for Quirks {
    fn notify<'a>(
        &'a self,
        message: &'a Outgoing,
        nonce: Option<u64>,
    ) -> Boxed<'a, Result<Id<MessageMarker>, SendError>> {
        Box::pin(async move {
            let now = self.clock.now();
            if nonce.is_some() {
                self.tries.lock().unwrap().push(now);
            }
            if self.has(Fault::NotSent) {
                return Err(NOT_SENT);
            }
            if self.has(Fault::Slow) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // Discord remembers a nonce for a few minutes.
            let known = nonce.and_then(|nonce| self.nonces.lock().unwrap().get(&nonce).copied());
            let id = match known {
                Some((at, id)) if now - at < 180 => id,
                _ => {
                    self.posted.lock().unwrap().push(message.text.clone());
                    let id = self.world.notify(message, nonce).await?;
                    if let Some(nonce) = nonce {
                        self.nonces.lock().unwrap().insert(nonce, (now, id));
                    }
                    id
                }
            };
            if self.has(Fault::DeletedAtPost) {
                self.set(Fault::None);
                state::forget(&self.store, Id::new(2)).await.unwrap();
                let next = "INSERT INTO role_log (at, discord_id, role_id, action, reason, status)
                            VALUES (?1, 3, 801, 'add', 'synthetic', 'done')";
                let added = self.store.call(move |db| db.execute(next, [now])).await;
                assert_eq!(added.unwrap(), 1);
            }
            if self.has(Fault::FullAtPost) {
                let full = |db: &mut rusqlite::Connection| db.execute_batch(CANNOT_SAVE);
                self.store.call(full).await.unwrap();
            }
            if self.has(Fault::AnswerLost) {
                return Err(SendError::Temporary("Discord could not be reached"));
            }
            Ok(id)
        })
    }

    fn edit<'a>(
        &'a self,
        notice: Id<MessageMarker>,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        if self.has(Fault::EditRefused) || self.has(Fault::FullAtPost) {
            return Box::pin(async { Err(SendError::Refused("synthetic")) });
        }
        if self.has(Fault::SlowOfficerEdit) {
            return Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                OfficerNotices::edit(&*self.world, notice, message).await
            });
        }
        OfficerNotices::edit(&*self.world, notice, message)
    }
}

impl ServerMembers for Quirks {
    fn fetch(&self, person: Id<UserMarker>) -> Boxed<'_, Result<Option<Member>, SendError>> {
        Box::pin(async move {
            self.delete_at(Fault::DeletedAtFetch).await;
            self.break_at(true).await;
            self.world.fetch(person).await
        })
    }

    fn page(&self, after: Option<Id<UserMarker>>) -> Boxed<'_, Result<Vec<Member>, SendError>> {
        if self.has(Fault::MembersRefused) {
            return Box::pin(async { Err(SendError::Refused("Discord refused the request")) });
        }
        self.world.page(after)
    }
}

impl InteractionReplies for Quirks {
    fn respond<'a>(
        &'a self,
        to: &'a Interaction,
        response: &'a InteractionResponse,
    ) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            self.delete_at(Fault::DeletedAtResponse).await;
            self.break_at(false).await;
            self.world.respond(to, response).await
        })
    }

    fn edit<'a>(
        &'a self,
        to: &'a Interaction,
        message: &'a Outgoing,
    ) -> Boxed<'a, Result<(), SendError>> {
        if self.has(Fault::AnswerRefused) {
            return Box::pin(async { Err(SendError::Refused("synthetic")) });
        }
        if self.has(Fault::SlowDenial) && message.text.contains("**Denied**") {
            return Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                InteractionReplies::edit(&*self.world, to, message).await
            });
        }
        InteractionReplies::edit(&*self.world, to, message)
    }
}

impl MemberLookup for Quirks {
    fn find<'a>(
        &'a self,
        email: &'a secrecy::SecretString,
    ) -> Boxed<'a, Result<Option<String>, SendError>> {
        self.world.find(email)
    }

    fn existing<'a>(&'a self, ids: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async move {
            let mut answer = self.world.existing(ids).await?;
            if self.has(Fault::TotalTooSmall) {
                answer.total = answer.ids.len() as u64 - 1;
            }
            Ok(answer)
        })
    }

    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        self.world.display_name(id)
    }

    fn linked<'a>(
        &'a self,
        accounts: &'a [Id<UserMarker>],
    ) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        self.world.linked(accounts)
    }
}

/// Puts the quirks between the bot and the fakes.
fn quirks(rig: &mut Rig, fault: Fault) -> Arc<Quirks> {
    let context = &mut rig.fakes.context;
    let world = rig.fakes.world.clone();
    let quirks = Arc::new(Quirks {
        world: world.clone(),
        clock: rig.fakes.clock.clone(),
        store: context.store.clone(),
        fault: Mutex::new(fault),
        nonces: Mutex::default(),
        tries: Mutex::default(),
        posted: Mutex::default(),
    });
    let senders = Senders {
        direct_messages: world.clone(),
        channels: world.clone(),
        mail: world.clone(),
        accounts: world.clone(),
        roles: quirks.clone(),
        nicknames: world,
        officers: quirks.clone(),
    };
    let (store, clock) = (context.store.clone(), context.clock.clone());
    context.outbound = Outbound::new(senders, false, store, clock);
    context.members = quirks.clone();
    context.interactions = quirks.clone();
    context.member_lookup = quirks.clone();
    quirks
}

impl Rig {
    /// Lets this much time pass, with the background job every minute.
    async fn minutes(&self, minutes: usize) {
        for _ in 0..minutes {
            self.fakes.clock.advance(60);
            self.tick().await;
        }
    }

    fn list(&self, list: Value) {
        self.server.answer(("launchpad-roles", 200, list));
    }

    async fn link_all(&self, people: std::ops::RangeInclusive<u64>) {
        for id in people {
            self.link(id, &format!("m-{id}"), true).await;
            self.join(id, &[MEMBER]);
        }
    }

    /// Everyone on the list gets the role from the bot, and has it from then on.
    async fn give(&self, people: std::ops::RangeInclusive<u64>, role: u64) {
        for id in people.clone() {
            self.join(id, &[]);
        }
        self.minutes(10).await;
        for id in people {
            self.join(id, &[role]);
        }
    }

    async fn rows_about(&self, person: u64) -> i64 {
        self.sql(move |db| {
            let mut rows = 0;
            for table in state::tables_about_people(db)? {
                let count = format!("SELECT count(*) FROM {table} WHERE discord_id = {person}");
                rows += db.query_row(&count, [], |row| row.get::<_, i64>(0))?;
            }
            Ok(rows)
        })
        .await
    }
}

#[tokio::test]
async fn a_partial_list_after_growth_reviews_nobody() {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=5).await;
    for id in 1000..1200 {
        rig.membership(&format!("m-{id}"));
    }
    rig.tick().await;
    // Launch week. The next answer knows 10 of the 100, and its total is as usual.
    rig.link_all(6..=100).await;
    for id in 11..=100 {
        rig.lapse(&format!("m-{id}"));
    }
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0]);
    let alert = rig.notices().pop().unwrap();
    assert!(alert.text.contains("up for review: 90"), "{}", alert.text);
    // It keeps looking, but asks once a day.
    rig.minutes(180).await;
    assert_eq!(rig.notices_with("Problem: The membership list"), 1);
    assert_eq!(rig.requests().await, [""; 0]);
}

#[tokio::test]
async fn a_short_list_after_an_empty_start_reviews_nobody() {
    let rig = Rig::new(builders([])).await;
    rig.tick().await;
    rig.list(builders(1..=30));
    rig.give(1..=30, BUILDER).await;
    assert_eq!(rig.changes().len(), 30);
    rig.list(builders(1..=3));
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0]);
    assert_eq!(rig.notices_with("Problem: The Launchpad list"), 1);
}

#[tokio::test]
async fn one_kind_that_disappears_reviews_nobody() {
    let list = |builders: u64| {
        let mut all: Vec<_> = (1..=builders).map(|id| entry(id, "builder")).collect();
        all.extend((100..150).map(|id| entry(id, "mentor")));
        json!({ "roles": all })
    };
    // Also when it was only one person.
    for people in [1, 10] {
        let rig = Rig::new(list(people)).await;
        rig.give(1..=people, BUILDER).await;
        rig.list(list(0));
        rig.next_day().await;
        assert_eq!(rig.requests().await, [""; 0]);
        rig.accept("launchpad", 1).await.unwrap();
        rig.tick().await;
        assert_eq!(rig.requests().await.len() as u64, people);
    }
}

#[tokio::test]
async fn a_small_group_is_protected_too() {
    let rig = Rig::new(builders(1..=5)).await;
    rig.give(1..=5, BUILDER).await;
    rig.list(builders([1]));
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0]);
    // One person at a time can still leave.
    rig.list(builders(1..=4));
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 5 open"]);
    // A second one while the first is undecided would be two of five.
    rig.list(builders(1..=3));
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 5 open"]);
    rig.press(&officer("no:1")).await.unwrap();
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 5 no", "review 4 open"]);
}

/// Whatever part of a list arrives, day after day, no more than a fifth of a group (or one person)
/// waits for a decision, unless an officer confirmed the list.
#[tokio::test]
async fn no_part_of_a_list_puts_many_people_up_for_review() {
    let mut numbers = Numbers(11);
    let mut asked_about_someone = 0;
    for _ in 0..30 {
        let (builders, members) = (1 + numbers.below(25), 1 + numbers.below(25));
        let part = |numbers: &mut Numbers, people: std::ops::RangeInclusive<u64>| -> Vec<u64> {
            let kept = [50, 90, 98, 100][usize::try_from(numbers.below(4)).unwrap()];
            people.filter(|_| numbers.below(100) < kept).collect()
        };
        let list = |ids: &[u64]| {
            // There are always mentors, so the list as a whole is never empty.
            let mut all: Vec<_> = ids.iter().map(|id| entry(*id, "builder")).collect();
            all.extend((500..560).map(|id| entry(id, "mentor")));
            json!({ "roles": all })
        };
        let first: Vec<u64> = (1..=builders).collect();
        let rig = Rig::new(list(&first)).await;
        for id in 1000..1000 + numbers.below(100) {
            rig.membership(&format!("m-{id}"));
        }
        rig.link_all(101..=100 + members).await;
        rig.give(1..=builders, BUILDER).await;
        for _ in 0..4 {
            rig.list(list(&part(&mut numbers, 1..=builders)));
            let there = part(&mut numbers, 101..=100 + members);
            for id in 101..=100 + members {
                if there.contains(&id) {
                    rig.membership(&format!("m-{id}"));
                } else {
                    rig.lapse(&format!("m-{id}"));
                }
            }
            rig.next_day().await;
            for (role, size) in [(BUILDER, builders), (MEMBER, members)] {
                let reviews = state::reviews(&rig.fakes.context.store, Id::new(role)).await;
                let waiting = reviews.unwrap().people.len() as u64;
                let allowed = (size / 5).max(1);
                assert!(waiting <= allowed, "{waiting} of {size}");
                asked_about_someone += waiting;
            }
        }
        assert!(
            rig.changes()
                .iter()
                .all(|change| change.2 == RoleAction::Add)
        );
    }
    assert!(asked_about_someone > 0, "the test must reach the reviews");
}

#[tokio::test]
async fn one_answer_covers_everything_wrong_with_a_list() {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    for id in 100..200 {
        rig.membership(&format!("m-{id}"));
    }
    rig.tick().await;
    // Both the whole list and the part about linked people shrink.
    for id in (100..200).chain(1..=8) {
        rig.lapse(&format!("m-{id}"));
    }
    rig.next_day().await;
    rig.accept("members", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await.len(), 8);
    // The officer said yes to that list only.
    for id in 9..=14 {
        rig.lapse(&format!("m-{id}"));
    }
    rig.next_day().await;
    assert_eq!(rig.requests().await.len(), 8);
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("members")[1..]);
}

#[tokio::test]
async fn an_old_confirmation_does_nothing() {
    let rig = Rig::new(builders(1..=40)).await;
    rig.give(1..=40, BUILDER).await;
    rig.list(builders(1..=4));
    rig.next_day().await;
    rig.list(builders(1..=40));
    rig.next_day().await;
    // The button of the first alert is still there, and the list is broken again.
    rig.list(builders(1..=5));
    for _ in 0..2 {
        rig.accept("launchpad", 1).await.unwrap();
        let (_, text, private) = rig.last_response();
        assert!(private && text.contains("has changed since"), "{text}");
        rig.minutes(1).await;
        assert_eq!(rig.requests().await, [""; 0]);
    }
    // The press made the bot ask about the list as it is now.
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("launchpad")[1..]);
    // If the list got worse before the press, that is another question.
    rig.list(builders(1..=2));
    rig.accept("launchpad", 2).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await, [""; 0]);
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("launchpad")[2..]);
}

#[tokio::test]
async fn an_answer_right_after_a_restart_counts() {
    let rig = Rig::new(builders(1..=40)).await;
    rig.give(1..=40, BUILDER).await;
    rig.list(builders(1..=4));
    rig.next_day().await;
    // The list gets worse, and the officer presses before the bot has looked at anything.
    let rig = rig.restart(200, builders(1..=3)).await;
    rig.accept("launchpad", 1).await.unwrap();
    rig.tick().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("launchpad")[1..]);
}

#[tokio::test]
async fn a_total_smaller_than_the_people_found_is_a_fault() {
    let mut rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    rig.lapse("m-1");
    quirks(&mut rig, Fault::TotalTooSmall);
    rig.tick().await;
    assert_eq!(rig.requests().await, [""; 0]);
    assert_eq!(rig.notices_with("Problem: The membership list"), 1);
}

#[tokio::test]
async fn a_help_reason_is_only_what_the_person_says() {
    for (reason, said) in [
        ("asked", "asks an officer"),
        ("lapsed", "says they can't use the email address"),
        ("second-account", "says their membership is linked"),
        ("too-many-codes", "says they entered"),
    ] {
        let rig = Rig::new(builders([])).await;
        rig.join(PERSON, &[]);
        let press = press_by(PERSON, &[], &format!("help:{reason}"));
        rig.press(&press).await.unwrap();
        let text = rig.notices().pop().unwrap().text;
        assert!(text.contains(said), "{text}");
        assert!(text.contains("does not prove a membership"), "{text}");
    }
}

#[tokio::test]
async fn a_role_that_cannot_be_given_does_not_flood_the_channel() {
    // Without the right role order nobody is tried. If Discord refuses a person, once a day.
    for (fault, tries) in [(Fault::RoleRefused, 0), (Fault::PeopleRefused, 30)] {
        let mut rig = Rig::new(builders(1..=30)).await;
        for id in 1..=30 {
            rig.join(id, &[]);
        }
        let quirks = quirks(&mut rig, fault);
        rig.minutes(120).await;
        let rows = async || {
            rig.sql(|db| db.query_row("SELECT count(*) FROM role_log", [], |row| row.get(0)))
                .await
        };
        let count: i64 = rows().await;
        assert_eq!(count, tries);
        assert!(rig.notices_with("**Role log**") <= 3);
        let alerts = rig.notices_with("Problem: The Launchpad builder role");
        assert_eq!(alerts, usize::from(fault == Fault::RoleRefused));
        // Once it is solved, everyone gets the role.
        quirks.set(Fault::None);
        rig.next_day().await;
        assert_eq!(rig.changes().len(), 30);
    }
}

#[tokio::test]
async fn officers_hear_of_a_problem_that_practice_mode_only_noted() {
    let rig = Rig::with(Fakes::with_practice_mode(true), 401, refusal()).await;
    rig.minutes(30).await;
    // Practice mode ends, with the same database.
    let live = Fakes::new();
    live.clock.advance(rig.fakes.clock.now() - live.clock.now());
    let mut context = live.context.clone();
    context.store = Store::open(&rig.fakes.dir.path().join("bot.sqlite3")).unwrap();
    let (roles, _server) = roles(401, refusal()).await;
    roles.tick(&context).await;
    let told = format!("{:?}", live.world.effects());
    assert_eq!(told.matches("expired or was revoked").count(), 1, "{told}");
}

#[tokio::test]
async fn a_new_problem_does_not_hide_behind_an_old_one() {
    let rig = Rig::with(Fakes::new(), 500, json!({})).await;
    rig.minutes(30).await;
    assert_eq!(rig.notices_with("reported an error"), 1);
    rig.server.answer(("launchpad-roles", 401, refusal()));
    rig.minutes(180).await;
    assert_eq!(rig.notices_with("expired or was revoked"), 1);
    // The first problem again is not news, because it may pass by itself.
    rig.server.answer(("launchpad-roles", 500, json!({})));
    rig.minutes(180).await;
    assert_eq!(rig.notices().len(), 2);
}

#[tokio::test]
async fn a_posted_message_does_not_solve_a_refused_member_list() {
    let mut rig = Rig::new(builders([1])).await;
    rig.join(1, &[]);
    rig.join(PERSON, &[]);
    let quirks = quirks(&mut rig, Fault::MembersRefused);
    rig.tick().await;
    assert_eq!(rig.notices_with("Problem: Reading the server's members"), 1);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    rig.minutes(30).await;
    assert_eq!(rig.notices_with("Solved"), 0);
    quirks.set(Fault::None);
    rig.minutes(10).await;
    assert_eq!(rig.notices_with("Solved: Reading the server's members"), 1);
}

#[tokio::test]
async fn an_officer_learns_that_a_deleted_persons_role_would_come_back() {
    let rig = Rig::new(json!({"roles": [entry(PERSON, "mentor")]})).await;
    let mut command = command_json(officers::FORGET);
    command["data"]["options"] =
        json!([{"name": "person", "type": 6, "value": PERSON.to_string()}]);
    let command = from(command, OFFICER, &[OFFICER_ROLE]);
    let ask = async || {
        rig.press(&command).await.unwrap();
        let question = rig.last_edit();
        assert_eq!(buttons(&question), [format!("roles:forget:{PERSON}")]);
        assert!(question.text.contains("take it away in Discord"));
        assert!(
            question
                .text
                .contains("another Discord account can then use")
        );
        question.text
    };
    let text = ask().await;
    assert!(text.contains("still on the Launchpad list"), "{text}");
    assert!(text.contains("Remove them there first"), "{text}");
    rig.server.answer(("launchpad-roles", 500, json!({})));
    let text = ask().await;
    assert!(text.contains("could not read the Launchpad list"), "{text}");
    rig.list(builders([7]));
    let text = ask().await;
    assert!(!text.contains("Launchpad list"), "{text}");
}

#[tokio::test]
async fn a_lost_answer_does_not_repeat_the_question() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    let quirks = quirks(&mut rig, Fault::AnswerLost);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    let questions = || {
        let posted = quirks.posted.lock().unwrap();
        posted
            .iter()
            .filter(|text| text.contains("Help request"))
            .count()
    };
    rig.minutes(9).await;
    assert_eq!(questions(), 1, "Discord knows the nonce");
    // It waits longer and longer.
    rig.minutes(231).await;
    let start = quirks.tries.lock().unwrap()[0];
    let tries: Vec<_> = quirks
        .tries
        .lock()
        .unwrap()
        .iter()
        .map(|at| (at - start) / 60)
        .collect();
    assert_eq!(tries, [0, 1, 11, 71, 131, 191]);

    // The bot cannot know where the other copies are, so officers have to look.
    quirks.set(Fault::None);
    rig.minutes(60).await;
    rig.press(&officer(&format!("forget:{PERSON}")))
        .await
        .unwrap();
    let text = rig.last_edit().text;
    assert!(text.contains(&format!("Search <#{CHANNEL}>")), "{text}");
    assert!(text.ends_with(": 1"), "{text}");
}

#[tokio::test]
async fn a_question_that_was_certainly_not_sent_leaves_no_copy_to_look_for() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    let quirks = quirks(&mut rig, Fault::NotSent);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    rig.minutes(5).await;
    assert_eq!(quirks.tries.lock().unwrap().len(), 6, "it need not wait");
    quirks.set(Fault::None);
    rig.minutes(1).await;
    assert_eq!(rig.notices_with("Help request"), 1);
    rig.press(&officer(&format!("forget:{PERSON}")))
        .await
        .unwrap();
    let text = rig.last_edit().text;
    assert!(!text.contains("Search"), "{text}");
}

#[tokio::test]
async fn a_question_is_posted_once_however_many_try() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    let quirks = quirks(&mut rig, Fault::Slow);
    let ask = press_by(PERSON, &[], "help:asked");
    let (pressed, (), posted) = tokio::join!(
        rig.press(&ask),
        rig.tick(),
        rig.roles.post_requests(&rig.fakes.context)
    );
    pressed.unwrap();
    posted.unwrap();
    rig.tick().await;
    assert_eq!(quirks.tries.lock().unwrap().len(), 1);
    // Posted at the first try, so there is nothing to search for.
    let person = Id::new(PERSON);
    let forgotten = state::forget(&rig.fakes.context.store, person).await;
    assert_eq!(forgotten.unwrap().unsure, [0; 0]);
}

#[tokio::test]
async fn every_message_to_delete_by_hand_is_named_in_its_own_channel() {
    let mut rig = Rig::new(builders([])).await;
    quirks(&mut rig, Fault::EditRefused);
    rig.sql(|db| {
        for id in 1001..=1015 {
            // The last one is in a channel that is no longer the officers'.
            let channel = if id == 1015 { 301 } else { 300 };
            db.execute(
                "INSERT INTO roles_redactions (message_id, channel_id, request_id)
                 VALUES (?1, ?2, 1)",
                [id, channel],
            )?;
        }
        Ok(())
    })
    .await;
    rig.minutes(2).await;
    let text = format!("{:?}", rig.notices());
    for id in 1001..=1014 {
        assert!(text.contains(&format!("/{GUILD}/300/{id}")), "{id}: {text}");
    }
    assert!(text.contains(&format!("/{GUILD}/301/1015")), "{text}");
    for notice in rig.notices() {
        assert!(notice.text.matches("https://").count() <= messages::LINKS);
    }
    let left = state::redactions(&rig.fakes.context.store).await.unwrap();
    assert_eq!(left, []);
}

#[tokio::test]
async fn a_message_in_an_earlier_officer_channel_is_not_edited() {
    let rig = Rig::new(builders([])).await;
    rig.sql(|db| {
        db.execute(
            "INSERT INTO roles_redactions (message_id, channel_id, request_id)
             VALUES (1001, 301, 1)",
            [],
        )
    })
    .await;
    rig.tick().await;
    // The bot can change messages only in the channel it has now.
    let effects = rig.fakes.world.effects();
    assert!(matches!(&effects[..], [Effect::OfficerNotice(notice)]
        if notice.text.contains(&format!("/{GUILD}/301/1001"))));
}

#[tokio::test]
async fn someone_who_is_back_on_the_list_keeps_the_role() {
    // Launchpad.
    let rig = reviewed_builder().await;
    rig.server.answer(("launchpad-roles", 500, json!({})));
    rig.press(&officer("yes:1")).await.unwrap();
    let text = rig.last_edit().text;
    assert!(text.contains("could not look them up"), "{text}");
    assert_eq!(rig.requests().await, ["review 1 open"]);
    rig.list(builders([]));
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(
        rig.requests().await,
        ["review 1 open"],
        "an empty list is a fault"
    );
    rig.list(builders([1, 2]));
    rig.press(&officer("yes:1")).await.unwrap();
    assert!(rig.last_edit().text.contains("on the list again"));
    assert_eq!(rig.requests().await, ["review 1 closed"]);
    assert_eq!(rig.changes().len(), 2, "nothing was removed");

    // Membership.
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=10).await;
    rig.lapse("m-3");
    rig.tick().await;
    assert_eq!(rig.requests().await, ["review 3 open"]);
    let all = std::mem::take(&mut *rig.fakes.world.memberships.lock().unwrap());
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(
        rig.requests().await,
        ["review 3 open"],
        "an empty list is a fault"
    );
    *rig.fakes.world.memberships.lock().unwrap() = all;
    rig.membership("m-3");
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.requests().await, ["review 3 closed"]);
    assert_eq!(rig.changes(), []);
}

#[tokio::test]
async fn a_role_taken_by_an_officer_is_no_longer_the_bots() {
    let rig = reviewed_builder().await;
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes()[2..], [(1, BUILDER, RoleAction::Remove)]);
    // Someone gives it back by hand. That one is not for the bot to review.
    rig.next_day().await;
    assert_eq!(rig.requests().await, ["review 1 yes"]);
    // Back on the list without the role, they get it again.
    rig.join(1, &[]);
    rig.list(builders([1, 2]));
    rig.minutes(10).await;
    assert_eq!(rig.changes()[3..], [(1, BUILDER, RoleAction::Add)]);
}

#[tokio::test]
async fn a_deletion_during_an_approval_leaves_nothing_behind() {
    // Only at the last point has Discord been asked to change the role.
    for (fault, changes) in [
        (Fault::DeletedAtResponse, 0),
        (Fault::DeletedAtFetch, 0),
        (Fault::DeletedAtChange, 1),
    ] {
        let mut rig = waiting_help().await;
        quirks(&mut rig, fault);
        rig.press(&officer("yes:1")).await.unwrap();
        assert_eq!(rig.changes().len(), changes, "{fault:?}");
        assert_eq!(rig.rows_about(PERSON).await, 0, "{fault:?}");
        let text = rig.last_edit().text;
        assert!(text.contains("data was deleted"), "{text}");
        assert!(!text.contains(&PERSON.to_string()), "{text}");
        assert_eq!(text.contains("check it in Discord"), changes == 1);
    }
}

/// The person comes back between the deletion and the end of the decision.
#[tokio::test]
async fn a_late_decision_keeps_what_was_stored_after_a_deletion() {
    for (decision, at_lookup) in [("no:1", false), ("yes:1", false), ("yes:1", true)] {
        let mut rig = waiting_help().await;
        let fault = Fault::Breaks {
            deleted: true,
            at_lookup,
            sql: "INSERT INTO roles_requests (id, kind, discord_id, role_id, reason, created_at)
                  VALUES (2, 'help', 400, 801, 'asked', 0);
                  INSERT INTO members VALUES (400, 'm-new', 0)",
        };
        quirks(&mut rig, fault);
        rig.press(&officer(decision)).await.unwrap();
        let what = format!("{decision} {at_lookup}");
        let new = [format!("help {PERSON} open")];
        assert_eq!(rig.requests().await, new, "{what}");
        assert_eq!(rig.rows_about(PERSON).await, 2, "{what}");
        assert_eq!(rig.changes(), [], "{what}");
        let text = rig.last_edit().text;
        assert!(!text.contains(&PERSON.to_string()), "{what}: {text}");
    }
}

/// Waits until the only request was denied.
async fn denied(rig: &Rig) {
    while rig.requests().await != [format!("help {PERSON} no")] {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_late_edit_does_not_name_a_deleted_person_again() {
    // The deletion comes while the edit is on its way.
    let mut rig = waiting_help().await;
    quirks(&mut rig, Fault::SlowDenial);
    let (deny, forget) = (officer("no:1"), officer(&format!("forget:{PERSON}")));
    let (pressed, forgotten) = tokio::join!(rig.press(&deny), async {
        denied(&rig).await;
        rig.press(&forget).await
    });
    pressed.unwrap();
    forgotten.unwrap();
    let effects = rig.fakes.world.effects();
    let named = effects.iter().position(
        |effect| matches!(effect, Effect::Edit(message) if message.text.contains("**Denied**")),
    );
    let taken_out = effects.iter().position(
        |effect| matches!(effect, Effect::OfficerEdit(_, message) if *message == messages::taken_out(1)),
    );
    assert!(named.unwrap() < taken_out.unwrap(), "{effects:?}");

    // It comes between the decision and its edit.
    let rig = waiting_help().await;
    let turn = rig.roles.edits.lock().await;
    let (pressed, ()) = tokio::join!(rig.press(&deny), async {
        denied(&rig).await;
        let store = &rig.fakes.context.store;
        state::forget(store, Id::new(PERSON)).await.unwrap();
        drop(turn);
    });
    pressed.unwrap();
    assert_eq!(rig.last_edit(), messages::redacted(1, false));
    assert_eq!(rig.sql(count_redactions).await, 0);
}

#[tokio::test]
async fn an_unsaved_decision_about_a_deleted_person_does_not_name_them() {
    for (decision, at_lookup) in [("yes:1", true), ("no:1", false)] {
        let mut rig = waiting_help().await;
        let fault = Fault::Breaks {
            deleted: true,
            at_lookup,
            sql: CANNOT_SAVE,
        };
        quirks(&mut rig, fault);
        rig.press(&officer(decision)).await.unwrap_err();
        assert_eq!(rig.last_edit(), messages::redacted(1, false), "{decision}");
        assert_eq!(rig.changes(), [], "{decision}");
        assert_eq!(rig.rows_about(PERSON).await, 0, "{decision}");
    }
}

/// After a restart, the bot no longer knows whether the deletion was complete.
#[tokio::test]
async fn a_late_clean_up_does_not_say_that_everything_was_deleted() {
    let mut rig = waiting_help().await;
    let fault = Fault::Breaks {
        deleted: true,
        at_lookup: false,
        sql: CANNOT_SAVE,
    };
    quirks(&mut rig, fault);
    rig.press(&officer("no:1")).await.unwrap_err();
    rig.sql(|db| db.execute_batch(REPAIR)).await;
    let rig = rig.restart(200, builders([])).await;
    rig.minutes(5).await;
    assert_eq!(officer_edits(&rig), [messages::taken_out(1)]);
    let text = messages::taken_out(1).text;
    assert!(!text.contains("deleted"), "{text}");
}

/// The bot cannot read whether the person was deleted, so it may neither name them nor take the
/// buttons off a request that may still be open.
#[tokio::test]
async fn a_message_stays_as_it_is_if_the_bot_cannot_check_the_request() {
    const OFFLINE: &str = "ALTER TABLE roles_requests RENAME TO offline";
    for (deleted, sql) in [(false, CANNOT_CHECK), (false, OFFLINE), (true, OFFLINE)] {
        let mut rig = waiting_help().await;
        let fault = Fault::Breaks {
            deleted,
            at_lookup: false,
            sql,
        };
        quirks(&mut rig, fault);
        rig.press(&officer("no:1")).await.unwrap_err();
        assert_eq!(edits(&rig), [], "{deleted} {sql}");
    }

    // An approval that failed is open again.
    let rig = waiting_help().await;
    rig.fakes.context.outbound.practice_from_now_on();
    let turn = rig.roles.edits.lock().await;
    let press = officer("yes:1");
    let (pressed, ()) = tokio::join!(rig.press(&press), async {
        while rig.sql(count_rehearsals).await == 0
            || rig.requests().await != [format!("help {PERSON} open")]
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        rig.sql(|db| db.execute_batch(OFFLINE)).await;
        drop(turn);
    });
    pressed.unwrap_err();
    assert_eq!(edits(&rig), []);
    rig.sql(|db| db.execute_batch("ALTER TABLE offline RENAME TO roles_requests"))
        .await;
    rig.press(&officer("no:1")).await.unwrap();
    assert_eq!(rig.requests().await, [format!("help {PERSON} no")]);
}

fn count_rehearsals(db: &mut rusqlite::Connection) -> rusqlite::Result<i64> {
    let count = "SELECT count(*) FROM role_log WHERE status = 'practice'";
    db.query_row(count, [], |row| row.get(0))
}

/// Everything written into the messages of presses, after the answer to the request for help.
fn edits(rig: &Rig) -> Vec<Outgoing> {
    let effects = rig.fakes.world.effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            Effect::Edit(message) => Some(message),
            _ => None,
        })
        .skip(1)
        .collect()
}

/// Notes messages that still name deleted people. The bot goes through them in this order.
async fn note_redactions(rig: &Rig, messages: std::ops::RangeInclusive<i64>) {
    rig.sql(move |db| {
        messages.clone().try_for_each(|message| {
            let note = "INSERT INTO roles_redactions VALUES (?1, ?2, 90)";
            db.execute(note, [message, CHANNEL.cast_signed()])
                .map(|_| ())
        })
    })
    .await;
}

#[tokio::test]
async fn a_decision_does_not_wait_for_all_messages_about_deleted_people() {
    let mut rig = waiting_help().await;
    quirks(&mut rig, Fault::SlowOfficerEdit);
    note_redactions(&rig, 1..=10).await;
    let deny = officer("no:1");
    let context = &rig.fakes.context;
    let (cleaned, pressed) = tokio::join!(rig.roles.finish_deletions(context), async {
        while officer_edits(&rig).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let pressed = rig.press(&deny).await;
        assert!(rig.last_edit().text.contains("**Denied**"));
        assert!(officer_edits(&rig).len() < 10);
        pressed
    });
    cleaned.unwrap();
    pressed.unwrap();
    assert_eq!(officer_edits(&rig).len(), 10);
}

#[tokio::test]
async fn a_clean_up_does_not_replace_what_a_decision_wrote() {
    let mut rig = waiting_help().await;
    quirks(&mut rig, Fault::DeletedAtChange);
    note_redactions(&rig, 1..=1).await;
    let turn = rig.roles.edits.lock().await;
    let approve = officer("yes:1");
    let context = &rig.fakes.context;
    let (pressed, cleaned) = tokio::join!(rig.press(&approve), async {
        while rig.changes().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // The decision waits for its turn first, then the clean-up, which has read its list.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let (cleaned, ()) = tokio::join!(rig.roles.finish_deletions(context), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(turn);
        });
        cleaned
    });
    pressed.unwrap();
    cleaned.unwrap();
    assert_eq!(edits(&rig), [messages::redacted(1, true)]);
    assert_eq!(officer_edits(&rig), [messages::taken_out(90)]);
    assert_eq!(rig.sql(count_redactions).await, 0);
}

fn officer_edits(rig: &Rig) -> Vec<Outgoing> {
    let effects = rig.fakes.world.effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            Effect::OfficerEdit(_, message) => Some(message),
            _ => None,
        })
        .collect()
}

fn count_redactions(db: &mut rusqlite::Connection) -> rusqlite::Result<i64> {
    let count = "SELECT count(*) FROM roles_redactions";
    db.query_row(count, [], |row| row.get(0))
}

#[tokio::test]
async fn a_decision_that_someone_else_settled_deletes_nothing() {
    let rig = waiting_help().await;
    rig.link(PERSON, "m-1", true).await;
    let store = &rig.fakes.context.store;
    let now = rig.fakes.clock.now();
    let shown = rig.shown(1).await;
    let claimed = state::claim(store, 1, shown, Id::new(OFFICER), now).await;
    assert!(matches!(claimed, Ok(Press::Claimed(_))));
    state::finish(store, 1, Decision::No, now).await.unwrap();
    assert_eq!(state::finish(store, 1, Decision::Yes, now).await, Ok(false));
    assert_eq!(state::exists(store, 1).await, Ok(true));
    assert_eq!(rig.rows_about(PERSON).await, 2);
}

#[tokio::test]
async fn a_deleted_id_is_gone_from_the_raw_files() {
    const BIG: u64 = 1_234_567_890_123_456_789;
    let rig = Rig::new(builders([])).await;
    rig.join(BIG, &[]);
    let ask = press_by(BIG, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    rig.link(BIG, "m-big", true).await;
    // The write-ahead log included.
    let files_with_it = || {
        let files = std::fs::read_dir(rig.fakes.dir.path()).unwrap();
        let with_it = files.filter(|file| {
            let bytes = std::fs::read(file.as_ref().unwrap().path()).unwrap();
            bytes.windows(8).any(|part| part == BIG.to_be_bytes())
        });
        with_it.count()
    };
    assert!(files_with_it() > 0);
    rig.press(&officer(&format!("forget:{BIG}"))).await.unwrap();
    assert_eq!(files_with_it(), 0);
}

// From the follow-up review.

#[tokio::test]
async fn a_finished_cohort_can_be_settled() {
    let rig = Rig::new(builders(1..=3)).await;
    rig.give(1..=3, BUILDER).await;
    rig.list(builders([]));
    rig.next_day().await;
    assert_eq!(rig.requests().await, [""; 0], "not without an officer");
    let alert = rig.notices().pop().unwrap();
    assert!(alert.text.contains("It is empty"), "{}", alert.text);
    assert_eq!(buttons(&alert), rig.questions("launchpad"));
    rig.accept("launchpad", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await.len(), 3);
    // The list is still empty, but an officer said that this is right.
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes()[3..], [(1, BUILDER, RoleAction::Remove)]);
}

#[tokio::test]
async fn an_empty_launchpad_list_is_fine_once_nobody_has_the_role() {
    for people in [3, 30] {
        let rig = Rig::new(builders(1..=people)).await;
        rig.give(1..=people, BUILDER).await;
        // Officers took the roles away by hand.
        for id in 1..=people {
            rig.join(id, &[]);
        }
        rig.list(builders([]));
        for _ in 0..5 {
            rig.next_day().await;
        }
        assert_eq!(rig.notices_with("Problem: The Launchpad list"), 0);
    }
}

#[tokio::test]
async fn an_empty_membership_list_has_no_button() {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=3).await;
    rig.tick().await;
    rig.fakes.world.memberships.lock().unwrap().clear();
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert!(alert.text.contains("looks like a fault"), "{}", alert.text);
    assert_eq!(buttons(&alert), [""; 0]);
    assert_eq!(rig.requests().await, [""; 0]);
}

#[tokio::test]
async fn a_help_request_says_whether_the_account_is_linked() {
    const LINKED: &str = "This account was linked to a membership earlier. The bot has \
                          not checked whether it is still valid.";
    const NO_PROOF: &str = "This request does not prove a membership.";
    for (linked, said, unsaid) in [(true, LINKED, NO_PROOF), (false, NO_PROOF, LINKED)] {
        let rig = Rig::new(builders([])).await;
        // Someone else's link says nothing about this person.
        rig.link(2, "m-2", true).await;
        if linked {
            rig.link(PERSON, "m-1", true).await;
        }
        rig.join(PERSON, &[]);
        let ask = press_by(PERSON, &[], "help:asked");
        rig.press(&ask).await.unwrap();
        rig.press(&officer("no:1")).await.unwrap();
        // Also once it is settled.
        for text in [rig.notices().pop().unwrap().text, rig.last_edit().text] {
            assert!(text.contains(said) && !text.contains(unsaid), "{text}");
        }
    }
}

/// The website answers only who has an email address.
struct HalfDown(Arc<FakeWorld>);

impl MemberLookup for HalfDown {
    fn find<'a>(
        &'a self,
        email: &'a secrecy::SecretString,
    ) -> Boxed<'a, Result<Option<String>, SendError>> {
        self.0.find(email)
    }

    fn existing<'a>(&'a self, _: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async { Err(SendError::Refused("synthetic")) })
    }

    fn display_name<'a>(&'a self, _: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async { Err(SendError::Refused("synthetic")) })
    }

    fn linked<'a>(
        &'a self,
        accounts: &'a [Id<UserMarker>],
    ) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        self.0.linked(accounts)
    }
}

#[tokio::test]
async fn a_verification_does_not_solve_the_failing_name_lookup() {
    let mut rig = Rig::new(builders([])).await;
    let lookup = Watched::<dyn MemberLookup> {
        inner: Arc::new(HalfDown(rig.fakes.world.clone())),
        signals: rig.roles.signals.clone(),
    };
    rig.fakes.context.member_lookup = Arc::new(lookup);
    for _ in 0..12 {
        let lookup = rig.fakes.context.member_lookup.clone();
        lookup.find(&"someone@example.com".into()).await.unwrap();
        rig.minutes(5).await;
        lookup.display_name("m-1").await.unwrap_err();
        rig.minutes(55).await;
    }
    assert_eq!(rig.notices_with("Problem: The website"), 1);
    assert_eq!(rig.notices_with("Solved"), 0);
}

#[tokio::test]
async fn a_verification_does_not_solve_the_failing_daily_check() {
    let mut rig = Rig::new(builders([])).await;
    rig.link_all(1..=5).await;
    let lookup = Watched::<dyn MemberLookup> {
        inner: Arc::new(HalfDown(rig.fakes.world.clone())),
        signals: rig.roles.signals.clone(),
    };
    rig.fakes.context.member_lookup = Arc::new(lookup);
    for _ in 0..23 {
        rig.minutes(30).await;
        let lookup = &rig.fakes.context.member_lookup;
        lookup.find(&"someone@example.com".into()).await.unwrap();
        rig.minutes(30).await;
    }
    assert_eq!(rig.notices_with("Problem: The website"), 1);
    assert_eq!(rig.notices_with("Solved"), 0);
}

#[tokio::test]
async fn a_deletion_names_what_stays() {
    let rig = reviewed_builder().await;
    let mut command = command_json(officers::FORGET);
    command["data"]["options"] = json!([{"name": "person", "type": 6, "value": "1"}]);
    let command = from(command, OFFICER, &[OFFICER_ROLE]);
    rig.press(&command).await.unwrap();
    let question = rig.last_edit().text;
    rig.press(&officer("forget:1")).await.unwrap();
    let answer = rig.last_edit().text;
    for text in [&question, &answer] {
        let advice = "the Member role or a Launchpad role that they should no longer have";
        assert!(text.contains(advice), "{text}");
    }
    assert!(
        answer.contains("messages about second accounts"),
        "{answer}"
    );
    assert!(
        answer.contains("on their member card, it stays"),
        "{answer}"
    );
    assert!(answer.contains(&format!("<#{CHANNEL}>")), "{answer}");
    assert!(!answer.contains("this channel"), "{answer}");
}

/// Twenty linked people, of whom 1 to 8 are missing. Officers were asked with question 1.
async fn eight_missing() -> Rig {
    let rig = Rig::new(builders([])).await;
    rig.link_all(1..=20).await;
    for id in 100..200 {
        rig.membership(&format!("m-{id}"));
    }
    rig.tick().await;
    for id in 1..=8 {
        rig.lapse(&format!("m-{id}"));
    }
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("members"));
    assert!(
        alert
            .text
            .contains("more than the bot accepts without asking")
    );
    rig
}

#[tokio::test]
async fn a_confirmation_covers_only_the_people_it_was_about() {
    let rig = eight_missing().await;
    rig.accept("members", 1).await.unwrap();
    // As many are missing, but others.
    rig.membership("m-8");
    rig.lapse("m-9");
    rig.minutes(1).await;
    assert_eq!(rig.requests().await, [""; 0]);
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("members")[1..]);
}

#[tokio::test]
async fn a_button_stays_good_while_the_same_people_are_missing() {
    let rig = eight_missing().await;
    // New signups, and restarts.
    for id in 300..303 {
        rig.membership(&format!("m-{id}"));
        rig.minutes(60).await;
    }
    let rig = rig.restart(200, builders([])).await;
    rig.minutes(60).await;
    rig.accept("members", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await.len(), 8);

    // Not if other people are missing by then, however many signed up.
    let rig = eight_missing().await;
    rig.membership("m-8");
    rig.lapse("m-9");
    rig.minutes(60).await;
    rig.accept("members", 1).await.unwrap();
    assert!(rig.last_response().1.contains("has changed since"));
    rig.minutes(1).await;
    assert_eq!(rig.requests().await, [""; 0]);
}

#[tokio::test]
async fn a_confirmation_lasts_an_hour() {
    let down = Some(SendError::Temporary("synthetic"));
    // The website is down for some minutes after the press.
    for (minutes, reviews) in [(30, 8), (59, 0), (90, 0)] {
        let rig = eight_missing().await;
        rig.accept("members", 1).await.unwrap();
        rig.fakes.world.fail_with(down);
        rig.minutes(minutes).await;
        rig.fakes.world.fail_with(None);
        rig.minutes(60).await;
        assert_eq!(rig.requests().await.len(), reviews, "after {minutes}");
        let asked = rig.questions("members");
        assert_eq!(asked.len() > 1, reviews == 0, "{asked:?}");
    }
}

#[tokio::test]
async fn people_an_officer_confirmed_do_not_count_against_later_ones() {
    let rig = Rig::new(builders(1..=10)).await;
    rig.give(1..=10, BUILDER).await;
    rig.list(builders(1..=4));
    rig.next_day().await;
    rig.accept("launchpad", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await.len(), 6);
    // One more leaves while the six are undecided. That needs no second question.
    rig.list(builders(1..=3));
    rig.next_day().await;
    assert_eq!(rig.requests().await.len(), 7);
    assert_eq!(rig.notices_with("Problem: The Launchpad list"), 1);
}

#[tokio::test]
async fn an_open_review_does_not_get_stuck_when_the_list_becomes_empty() {
    let rig = Rig::new(builders(1..=2)).await;
    rig.give(1..=2, BUILDER).await;
    rig.list(builders([2]));
    rig.next_day().await;
    assert_eq!(rig.requests().await.len(), 1);
    // Officers take the other role away by hand, and the cohort ends.
    rig.join(2, &[]);
    rig.list(builders([]));
    rig.next_day().await;
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes().len(), 2, "not before an officer confirms");
    rig.accept("launchpad", 1).await.unwrap();
    rig.minutes(1).await;
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes()[2..], [(1, BUILDER, RoleAction::Remove)]);
    // That settled it.
    let asked = rig.notices_with("Problem: The Launchpad list");
    for _ in 0..3 {
        rig.next_day().await;
    }
    assert_eq!(rig.notices_with("Problem: The Launchpad list"), asked);
}

#[tokio::test]
async fn a_yes_to_a_shorter_list_is_not_one_to_an_empty_list() {
    let rig = Rig::new(builders(1..=10)).await;
    rig.give(1..=10, BUILDER).await;
    rig.list(builders(1..=4));
    rig.next_day().await;
    rig.accept("launchpad", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await.len(), 6);
    rig.list(builders([]));
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes().len(), 10, "nobody loses a role");
}

#[tokio::test]
async fn a_much_shorter_membership_list_is_questioned_whoever_has_the_role() {
    let rig = Rig::new(builders([])).await;
    rig.link(1, "m-1", true).await;
    rig.join(1, &[]);
    for id in 100..200 {
        rig.membership(&format!("m-{id}"));
    }
    rig.tick().await;
    for id in 100..200 {
        rig.lapse(&format!("m-{id}"));
    }
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("members"));
}

#[tokio::test]
async fn an_empty_list_is_questioned_while_confirmed_reviews_are_open() {
    let rig = Rig::new(builders(1..=3)).await;
    rig.give(1..=3, BUILDER).await;
    rig.join(1, &[]);
    rig.list(builders([1]));
    rig.next_day().await;
    rig.accept("launchpad", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await, ["review 2 open", "review 3 open"]);
    // A fault, and nobody new is missing.
    rig.list(builders([]));
    rig.next_day().await;
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("launchpad")[1..]);
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes().len(), 3, "nobody loses a role");
    // If it is right, one yes is enough.
    rig.accept("launchpad", 2).await.unwrap();
    rig.minutes(1).await;
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes()[3..], [(2, BUILDER, RoleAction::Remove)]);
    let asked = rig.notices_with("It is empty");
    for _ in 0..3 {
        rig.next_day().await;
    }
    assert_eq!(rig.notices_with("It is empty"), asked);
}

/// Three builders are up for review, because an officer confirmed that the list is empty.
async fn confirmed_empty_list() -> Rig {
    let rig = Rig::new(builders(1..=3)).await;
    rig.give(1..=3, BUILDER).await;
    rig.list(builders([]));
    rig.next_day().await;
    rig.accept("launchpad", 1).await.unwrap();
    rig.minutes(1).await;
    assert_eq!(rig.requests().await.len(), 3);
    rig
}

#[tokio::test]
async fn reviews_close_soon_after_the_list_is_back() {
    let rig = confirmed_empty_list().await;
    rig.list(builders([1, 2]));
    rig.minutes(11).await;
    let now = ["review 1 closed", "review 2 closed", "review 3 open"];
    assert_eq!(rig.requests().await, now);
}

#[tokio::test]
async fn an_empty_list_is_not_trusted_after_the_list_was_back() {
    let rig = confirmed_empty_list().await;
    rig.list(builders(1..=3));
    // Only the job that gives roles. The review may not get through.
    let context = &rig.fakes.context;
    rig.roles.give_launchpad_roles(context).await.unwrap();
    rig.list(builders([]));
    rig.press(&officer("yes:1")).await.unwrap();
    assert_eq!(rig.changes().len(), 3, "nobody loses a role");
}

#[tokio::test]
async fn a_confirmation_does_not_cover_a_shorter_list() {
    let rig = eight_missing().await;
    rig.accept("members", 1).await.unwrap();
    // The same people are missing, and one who never linked an account.
    rig.lapse("m-100");
    rig.minutes(1).await;
    assert_eq!(rig.requests().await, [""; 0]);
    let alert = rig.notices().pop().unwrap();
    assert_eq!(buttons(&alert), rig.questions("members")[1..]);
}

/// Says that the officer channel is private, or why not.
struct Privacy(Mutex<Result<(), NotPrivate>>);

impl crate::officer_channel::ChannelPrivacy for Privacy {
    fn check<'a>(&'a self, _: &'a Audience) -> Boxed<'a, Result<(), NotPrivate>> {
        let answer = self.0.lock().unwrap().clone();
        Box::pin(async move { answer })
    }
}

#[tokio::test]
async fn nothing_is_lost_while_notices_are_held_back() {
    let mut rig = Rig::with(Fakes::new(), 401, refusal()).await;
    rig.join(PERSON, &[]);
    let privacy = Arc::new(Privacy(Mutex::new(Err(
        SendError::Refused("synthetic").into()
    ))));
    let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy.clone());
    channel.note_connection(true);
    let channel = Arc::new(channel);
    let outbound = rig.fakes.context.outbound.clone();
    rig.fakes.context.outbound = outbound.with_officer_channel(channel.clone());

    // Before the first check, and after one that failed.
    for _ in 0..2 {
        rig.press(&press_by(PERSON, &[], "help:asked"))
            .await
            .unwrap();
        rig.minutes(90).await;
        assert_eq!(rig.notices().len(), 0);
        channel.check_when_due().await;
    }
    let change = RoleChange {
        member: Id::new(PERSON),
        role: Id::new(MEMBER),
        action: RoleAction::Add,
        reason: "synthetic",
    };
    let outbound = &rig.fakes.context.outbound;
    assert_eq!(outbound.change_role(change).await, Ok(Sent::Yes));
    rig.minutes(5).await;
    assert_eq!(rig.notices().len(), 0);

    *privacy.0.lock().unwrap() = Ok(());
    channel.note_change();
    channel.check_when_due().await;
    // One look is enough, although the dashboard is not asked again now.
    rig.tick().await;
    for text in ["Help request 1", "**Role log**", "expired or was revoked"] {
        assert_eq!(rig.notices_with(text), 1, "{text}");
    }
    rig.minutes(30).await;
    assert_eq!(rig.notices().len(), 3, "nothing twice, and no false alert");
}

/// A disk that is really full. Use it in one test only, because tests run at the same time. A limit inside `SQLite` would not do: it fails earlier than a disk.
struct SmallDisk(tempfile::TempDir);

impl SmallDisk {
    fn new() -> Self {
        let place = std::env::var_os("SMALL_DISK");
        let place = place.expect("Set SMALL_DISK to a small file system: see docs/development.md");
        Self(tempfile::tempdir_in(place).unwrap())
    }

    fn fill(&self) {
        let mut file = std::fs::File::create(self.0.path().join("ballast")).unwrap();
        for size in [4096, 1] {
            let mut written = 0;
            while std::io::Write::write_all(&mut file, &vec![1; size]).is_ok() {
                written += size;
                assert!(written < 16 << 20, "SMALL_DISK is not small");
            }
        }
    }

    fn free(&self) {
        std::fs::remove_file(self.0.path().join("ballast")).unwrap();
    }

    /// Lets the bot use this disk from now on. The disk is full from the next role change on.
    fn hold(self: &Arc<Self>, rig: &mut Rig) {
        let world = rig.fakes.world.clone();
        let senders = Senders {
            direct_messages: world.clone(),
            channels: world.clone(),
            mail: world.clone(),
            accounts: world.clone(),
            roles: self.clone(),
            nicknames: world.clone(),
            officers: world,
        };
        let context = &mut rig.fakes.context;
        context.store = Store::open(&self.0.path().join("bot.sqlite3")).unwrap();
        let (store, clock) = (context.store.clone(), context.clock.clone());
        context.outbound = Outbound::new(senders, false, store, clock);
    }
}

impl RoleChanges for SmallDisk {
    fn change<'a>(&'a self, _: RoleChange, _: &'a AtomicBool) -> Boxed<'a, Result<(), SendError>> {
        self.fill();
        Box::pin(async { Ok(()) })
    }

    fn check(&self, _: Id<RoleMarker>) -> Boxed<'_, Result<(), SendError>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
#[ignore = "needs SMALL_DISK, see docs/development.md"]
async fn a_full_disk_is_never_taken_for_success() {
    let disk = Arc::new(SmallDisk::new());
    let mut rig = Rig::new(builders([])).await;
    disk.hold(&mut rig);
    let store = rig.fakes.context.store.clone();
    let now = rig.fakes.clock.now();
    rig.join(PERSON, &[]);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    let role = Id::new(MEMBER);
    let asked = state::ask_for_help(&store, Id::new(7), role, "asked", now).await;
    asked.unwrap();
    let shape = state::Shape {
        total: 1,
        missing: vec![],
    };
    let question = state::question_list(&store, List::Launchpad, shape, now).await;
    let question = question.unwrap().unwrap();

    // Without room for the next change.
    state::clear_log(&store).await;
    disk.fill();
    state::next_unposted(&store, now).await.unwrap_err();
    for action in ["yes:1", "no:1", &format!("accept:launchpad:{question}")] {
        rig.press(&officer(action)).await.unwrap_err();
        let (_, text, private) = rig.last_response();
        assert_eq!((text.as_str(), private), (messages::FAILED, true));
    }
    // This press was answered before, so the question that only the officer sees changes.
    rig.press(&officer("forget:400")).await.unwrap_err();
    assert_eq!(rig.last_edit().text, messages::FAILED);
    let full = Some("the disk is full");
    assert_eq!(store.problem().await, full);
    disk.free();
    assert_eq!(store.problem().await, None);
    assert_eq!(rig.requests().await, ["help 400 open", "help 7 open"]);
    let next = state::next_unposted(&store, now).await.unwrap();
    assert_eq!(next.unwrap().request.person, Id::new(7));

    // Full only after the role has changed.
    state::clear_log(&store).await;
    rig.press(&officer("yes:1")).await.unwrap_err();
    let told = rig.last_edit();
    assert!(told.text.contains("**Not saved.**"), "{}", told.text);
    assert_eq!(buttons(&told), ["roles:yes:1", "roles:no:1"]);
    disk.free();
    rig.join(PERSON, &[MEMBER]);
    rig.fakes.clock.advance(5 * 60);
    rig.press(&officer("yes:1")).await.unwrap();
    assert!(rig.last_edit().text.contains("Nothing left to change"));

    // More than the database file has room for, and only in the log so far.
    let (logs, _guard) = Logs::collect(Level::INFO);
    state::clear_log(&store).await;
    assert_eq!(logs.text(), "");
    let write = "CREATE TABLE synthetic AS SELECT zeroblob(100000) AS x";
    store.call(|db| db.execute_batch(write)).await.unwrap();
    disk.fill();
    state::clear_log(&store).await;
    assert!(logs.text().contains("may stay in the database's log"));
    assert_eq!(store.problem().await, full);
}

#[tokio::test]
async fn officers_hear_once_about_messages_to_delete_by_hand() {
    let mut rig = Rig::new(builders([])).await;
    quirks(&mut rig, Fault::EditRefused);
    rig.join(PERSON, &[]);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    // The job that finishes deletions runs at the same time.
    let job = async {
        for _ in 0..30 {
            let context = &rig.fakes.context;
            rig.roles.finish_deletions(context).await.unwrap();
        }
    };
    let press = officer(&format!("forget:{PERSON}"));
    let (pressed, ()) = tokio::join!(rig.press(&press), job);
    pressed.unwrap();
    assert!(rig.last_edit().text.contains("by hand"));
    assert_eq!(rig.notices_with("by hand"), 0);
}

#[tokio::test]
async fn officers_are_told_once_while_the_bot_cannot_save() {
    for text in ["**Role log**", "by hand"] {
        let mut rig = Rig::new(builders([])).await;
        let quirks = quirks(&mut rig, Fault::None);
        if text == "**Role log**" {
            gives_role(&rig, 1).await;
        } else {
            rig.join(PERSON, &[]);
            let ask = press_by(PERSON, &[], "help:asked");
            rig.press(&ask).await.unwrap();
            let store = &rig.fakes.context.store;
            state::forget(store, Id::new(PERSON)).await.unwrap();
        }
        quirks.set(Fault::FullAtPost);
        rig.minutes(60).await;
        assert_eq!(rig.notices_with(text), 1);
        // Once it can save again, the last try is made again, because it was not noted.
        quirks.set(Fault::EditRefused);
        rig.sql(|db| db.execute_batch("PRAGMA query_only = 0"))
            .await;
        rig.minutes(60).await;
        assert_eq!(rig.notices_with(text), 2, "{text}");
    }
}

/// An index can lack a row. Deleting by that index then skips the row, without an error.
/// The quick check misses this in an index that holds only some rows.
#[tokio::test]
async fn nothing_is_deleted_from_a_damaged_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bot.sqlite3");
    drop(Store::open(&path).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO members VALUES (400, 'm-1', 0);
         CREATE TABLE things (discord_id INTEGER);
         CREATE INDEX things_person ON things (discord_id) WHERE discord_id <> 400;
         INSERT INTO things VALUES (400);
         PRAGMA writable_schema = ON;
         UPDATE sqlite_schema SET sql = 'CREATE INDEX things_person ON things (discord_id)
             WHERE discord_id IS NOT NULL'
         WHERE name = 'things_person';",
    )
    .unwrap();
    drop(db);
    let mut rig = Rig::new(builders([])).await;
    let store = Store::open(&path).unwrap();
    rig.fakes.context.store = store.clone();
    let left = || {
        store.call(|db| {
            let count = "SELECT (SELECT count(*) FROM members)
                         + (SELECT count(*) FROM things NOT INDEXED)";
            db.query_row(count, [], |row| row.get::<_, i64>(0))
        })
    };

    let press = officer(&format!("forget:{PERSON}"));
    let error = rig.press(&press).await.unwrap_err();
    // Alerts to officers quote it.
    assert_eq!(error.0, "the database is damaged and needs a repair");
    assert_eq!(rig.last_edit().text, messages::NOT_DELETED);
    assert_eq!(left().await.unwrap(), 2);
    assert_eq!(store.problem().await, Some("its file is damaged"));

    rig.sql(|db| db.execute_batch("REINDEX things_person"))
        .await;
    assert_eq!(store.problem().await, None);
    rig.press(&press).await.unwrap();
    assert!(rig.last_edit().text.starts_with("Deleted 2 "));
    assert_eq!(left().await.unwrap(), 0);
}

#[tokio::test]
async fn the_summary_says_why_notices_are_held_back() {
    let mut rig = Rig::new(builders([])).await;
    let viewers = |people: u64| {
        let people = (401..401 + people).map(|id| Viewer::Person(Id::new(id)));
        let role = std::iter::once(Viewer::Role(Id::new(806)));
        Err(NotPrivate::Seen(role.chain(people).collect()))
    };
    let privacy = Arc::new(Privacy(Mutex::new(viewers(1))));
    let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy.clone());
    channel.note_connection(true);
    let channel = Arc::new(channel);
    let outbound = rig.fakes.context.outbound.clone();
    rig.fakes.context.outbound = outbound.with_officer_channel(channel.clone());
    let ask = from(command_json(officers::SUMMARY), OFFICER, &[OFFICER_ROLE]);
    let now = rig.fakes.clock.now();
    let unknown = "the bot can't check right now who can see the officer channel.";
    let refused = "the bot can't check who can see the officer channel (synthetic).";
    let many = format!(
        "{}, 6 more can see",
        (401..410)
            .map(|id| format!("<@{id}>"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (answer, expected) in [
        (viewers(1), "<@&806>, <@401> can see the officer channel."),
        (viewers(15), many.as_str()),
        (
            Err(NotPrivate::Seen(vec![Viewer::Everyone])),
            "everyone can see",
        ),
        (Err(SendError::Temporary("synthetic").into()), unknown),
        (Err(SendError::Refused("synthetic").into()), refused),
        (Ok(()), ""),
    ] {
        let open = answer.is_ok();
        *privacy.0.lock().unwrap() = answer;
        channel.note_change();
        channel.check_when_due().await;
        rig.press(&ask).await.unwrap();
        let (_, text, private) = rig.last_response();
        assert!(private);
        assert!(text.contains(expected), "{text}");
        assert!(text.contains("**The last 24 hours**"), "{text}");
        assert_eq!(text.contains("held back"), !open, "{text}");
        let since = (now - 5..=now).any(|at| text.contains(&format!("since <t:{at}:f>")));
        assert_eq!(since, !open, "{text}");
    }
}

#[tokio::test]
async fn another_press_never_replaces_the_first_answer() {
    let mut rig = Rig::new(builders([])).await;
    rig.join(PERSON, &[]);
    // Discord posts the question twice, and the bot knows only where the second one is.
    let quirks = quirks(&mut rig, Fault::AnswerLost);
    let ask = press_by(PERSON, &[], "help:asked");
    rig.press(&ask).await.unwrap();
    quirks.set(Fault::EditRefused);
    rig.minutes(10).await;
    let press = officer(&format!("forget:{PERSON}"));
    let edits = || {
        let effects = rig.fakes.world.effects().into_iter();
        effects
            .filter_map(|effect| match effect {
                Effect::Edit(message) => Some(message.text),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    rig.press(&press).await.unwrap();
    let replaces = InteractionResponseType::DeferredUpdateMessage;
    assert_eq!(rig.last_response().0, replaces);
    let answer = edits().pop().unwrap();
    for text in ["Search <#", "delete them by hand", "/channels/"] {
        assert!(answer.contains(text), "{answer}");
    }

    // Every other press gets a private message of its own, whether it finds nothing, finds
    // something new, or fails.
    let own = InteractionResponseType::DeferredChannelMessageWithSource;
    for expected in ["Deleted 0 ", "Search <#", messages::FAILED] {
        if expected == "Search <#" {
            quirks.set(Fault::AnswerLost);
            let ask = press_by(PERSON, &[], "help:asked");
            rig.press(&ask).await.unwrap();
        }
        let fails = expected == messages::FAILED;
        if fails {
            rig.sql(|db| db.execute_batch(CANNOT_SAVE)).await;
        }
        let before = edits().len();
        assert_eq!(rig.press(&press).await.is_err(), fails);
        let (kind, _, private) = rig.last_response();
        assert_eq!((kind, private), (own, true), "{expected}");
        let answers = edits().split_off(before);
        assert!(answers[0].contains(expected), "{answers:?}");
    }
    rig.sql(|db| db.execute_batch("PRAGMA query_only = 0"))
        .await;

    // Two presses at once.
    let mut again = press;
    again.message.as_mut().unwrap().id = Id::new(501);
    let before = rig.fakes.world.effects().len();
    let (first, second) = tokio::join!(rig.press(&again), rig.press(&again));
    first.and(second).unwrap();
    let effects = rig.fakes.world.effects().split_off(before);
    let kinds: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Response(response) => Some(response.kind),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, [replaces, own]);
}

/// Discord gives up on a press after 3 seconds, and taking turns can take longer.
#[tokio::test]
async fn a_deletion_answers_before_it_waits_for_its_turn() {
    let rig = Rig::new(builders([])).await;
    rig.link(PERSON, "m-1", true).await;
    let before = rig.rows_about(PERSON).await;
    let press = officer(&format!("forget:{PERSON}"));
    let turn = rig.roles.deletions.lock().await;
    let answered = async {
        let answers = || rig.fakes.world.effects().len();
        let answered = async {
            while answers() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let answered = tokio::time::timeout(Duration::from_secs(2), answered).await;
        assert_eq!(rig.rows_about(PERSON).await, before);
        drop(turn);
        answered.is_ok()
    };
    let (pressed, answered) = tokio::join!(rig.press(&press), answered);
    pressed.unwrap();
    assert!(answered);
    assert_eq!(
        rig.last_response().0,
        InteractionResponseType::DeferredUpdateMessage
    );
    assert!(rig.last_edit().text.starts_with("Deleted "));
    assert_eq!(rig.rows_about(PERSON).await, 0);

    // If Discord did not take that answer, it told the officer that the press failed.
    rig.link(PERSON, "m-1", true).await;
    let refused = SendError::Refused("synthetic");
    rig.fakes.world.fail_with(Some(refused));
    rig.press(&press).await.unwrap_err();
    assert!(rig.rows_about(PERSON).await > 0);
}

#[tokio::test]
async fn holding_back_does_not_forget_earlier_tries() {
    for posted_again in [false, true] {
        let mut rig = Rig::new(builders([])).await;
        rig.join(PERSON, &[]);
        let quirks = quirks(&mut rig, Fault::AnswerLost);
        let privacy = Arc::new(Privacy(Mutex::new(Ok(()))));
        let channel = OfficerChannel::new(Id::new(CHANNEL), Audience::default(), privacy.clone());
        channel.note_connection(true);
        let channel = Arc::new(channel);
        let outbound = rig.fakes.context.outbound.clone();
        rig.fakes.context.outbound = outbound.with_officer_channel(channel.clone());
        channel.check_when_due().await;
        let questions = || {
            let posted = quirks.posted.lock().unwrap();
            let is_question = |text: &&String| text.contains("Help request");
            posted.iter().filter(is_question).count()
        };
        // Discord posts it, but the bot never hears so. Then the channel cannot be checked.
        let ask = press_by(PERSON, &[], "help:asked");
        rig.press(&ask).await.unwrap();
        assert_eq!(questions(), 1);
        *privacy.0.lock().unwrap() = Err(SendError::Refused("synthetic").into());
        channel.note_change();
        channel.check_when_due().await;
        rig.minutes(30).await;
        assert_eq!(questions(), 1);
        if posted_again {
            quirks.set(Fault::None);
            *privacy.0.lock().unwrap() = Ok(());
            channel.note_change();
            channel.check_when_due().await;
            rig.minutes(1).await;
            assert_eq!(questions(), 2);
        }
        let forget = officer(&format!("forget:{PERSON}"));
        rig.press(&forget).await.unwrap();
        let text = rig.last_edit().text;
        assert!(text.contains(&format!("Search <#{CHANNEL}>")), "{text}");
        assert!(text.ends_with(": 1"), "{text}");
    }
}

#[tokio::test]
async fn an_unsaved_decision_claims_only_what_is_true() {
    const MAYBE: &str = "The role may already have changed, so check it in Discord.";
    const NO: &str = "This press changed no role.";
    // The bot cannot note that it is about to change a role, so it does not.
    const NO_LOG: &str = "CREATE TRIGGER no_log BEFORE INSERT ON role_log
                          BEGIN SELECT RAISE(ABORT, 'synthetic'); END";
    // An earlier press may have given it.
    const HAS_ROLE: &str = "-- They have the role by now.";
    for (action, fault, sql, problem, role) in [
        ("no:1", Fault::None, "", "", NO),
        ("yes:1", Fault::None, "", "", MAYBE),
        (
            "yes:1",
            Fault::AnswerLost,
            "",
            "could not be reached",
            MAYBE,
        ),
        ("yes:1", Fault::RoleRefused, "", "not below the bot's", NO),
        ("yes:1", Fault::None, NO_LOG, "database", NO),
        ("yes:1", Fault::None, HAS_ROLE, "", MAYBE),
    ] {
        let mut rig = waiting_help().await;
        quirks(&mut rig, fault);
        if sql == HAS_ROLE {
            rig.join(PERSON, &[MEMBER]);
        }
        rig.sql(move |db| {
            db.execute_batch(sql)?;
            db.execute_batch(
                "CREATE TRIGGER unsaved BEFORE UPDATE ON roles_requests
                 WHEN OLD.status = 'claimed' BEGIN SELECT RAISE(ABORT, 'synthetic'); END",
            )
        })
        .await;
        rig.press(&officer(action)).await.unwrap_err();
        let told = rig.last_edit();
        let what = format!("{action} {fault:?} {sql}: {}", told.text);
        let end = format!(
            "**Not saved.** The bot could not record the decision by <@{OFFICER}>. {role} Press \
             the same button again in 5 minutes."
        );
        assert!(told.text.ends_with(&end), "{what}");
        assert!(told.text.contains(problem), "{what}");
        assert_eq!(
            told.text.contains("Not done: "),
            !problem.is_empty(),
            "{what}"
        );
        assert_eq!(buttons(&told), ["roles:yes:1", "roles:no:1"]);
    }
}

/// How often Discord posted a role log message that names each of these people.
fn logged<const N: usize>(quirks: &Quirks, people: [u64; N]) -> [usize; N] {
    let posted = quirks.posted.lock().unwrap();
    people.map(|person| {
        let line = format!("<@{person}> got");
        posted.iter().filter(|text| text.contains(&line)).count()
    })
}

async fn gives_role(rig: &Rig, person: u64) {
    let change = RoleChange {
        member: Id::new(person),
        role: Id::new(MEMBER),
        action: RoleAction::Add,
        reason: "synthetic",
    };
    let sent = rig.fakes.context.outbound.change_role(change).await;
    assert_eq!(sent, Ok(Sent::Yes));
}

#[tokio::test]
async fn the_role_log_is_posted_once_and_misses_nothing() {
    // The bot stops, or cannot save, right after Discord posted the message.
    const NOT_NOTED: &str = "CREATE TRIGGER stopped BEFORE INSERT ON roles_state
        WHEN NEW.name = 'role-log-shown' BEGIN SELECT RAISE(ABORT, 'synthetic'); END";
    for answer_lost in [true, false] {
        let mut rig = Rig::new(builders([])).await;
        let quirks = quirks(&mut rig, Fault::None);
        // The first request and the first change in the same second are not taken for one.
        rig.join(PERSON, &[]);
        let ask = press_by(PERSON, &[], "help:asked");
        rig.press(&ask).await.unwrap();
        gives_role(&rig, 1).await;
        if answer_lost {
            quirks.set(Fault::AnswerLost);
        } else {
            rig.sql(|db| db.execute_batch(NOT_NOTED)).await;
        }
        rig.tick().await;
        assert_eq!(logged(&quirks, [1]), [1]);

        let rig = rig.restart(200, builders([])).await;
        quirks.set(Fault::None);
        rig.sql(|db| db.execute_batch("DROP TRIGGER IF EXISTS stopped"))
            .await;
        // Not part of the message that Discord already has.
        gives_role(&rig, 2).await;
        rig.minutes(2).await;
        gives_role(&rig, 3).await;
        rig.tick().await;
        assert_eq!(logged(&quirks, [1, 2, 3]), [1; 3], "{answer_lost}");
        rig.minutes(5).await;
        assert_eq!(logged(&quirks, [1, 2, 3]), [1; 3], "{answer_lost}");
    }
}

#[tokio::test]
async fn a_deletion_between_two_tries_loses_no_role_change() {
    let mut rig = Rig::new(builders([])).await;
    let quirks = quirks(&mut rig, Fault::None);
    for person in [1, 2] {
        gives_role(&rig, person).await;
    }
    quirks.set(Fault::AnswerLost);
    rig.tick().await;
    quirks.set(Fault::None);
    // The next change gets the number of the one that is deleted.
    rig.press(&officer("forget:2")).await.unwrap();
    gives_role(&rig, 3).await;
    rig.minutes(2).await;
    assert_eq!(logged(&quirks, [1, 2, 3]), [1; 3]);

    // The same with everything that was tried.
    gives_role(&rig, 4).await;
    quirks.set(Fault::AnswerLost);
    rig.minutes(1).await;
    quirks.set(Fault::None);
    rig.press(&officer("forget:4")).await.unwrap();
    gives_role(&rig, 5).await;
    rig.minutes(2).await;
    assert_eq!(logged(&quirks, [4, 5]), [1; 2]);
}

#[tokio::test]
async fn the_role_log_keeps_its_place() {
    // With other changes in the message, and with nothing left of it.
    for before in [vec![1, 2], vec![2]] {
        let mut rig = Rig::new(builders([])).await;
        let quirks = quirks(&mut rig, Fault::None);
        for person in &before {
            gives_role(&rig, *person).await;
        }
        quirks.set(Fault::DeletedAtPost);
        rig.tick().await;
        assert_eq!(logged(&quirks, [2, 3]), [1, 0]);
        // Even in the same second.
        rig.tick().await;
        assert_eq!(logged(&quirks, [2, 3]), [1, 1], "{before:?}");
        rig.minutes(5).await;
        assert_eq!(logged(&quirks, [2, 3]), [1, 1], "{before:?}");
        assert!(logged(&quirks, [1])[0] <= 1);
    }
}

/// Both ways of changing a role, with the officers' real deletion.
#[tokio::test]
async fn a_deletion_during_a_role_change_leaves_nothing_behind() {
    let linked = |db: &rusqlite::Connection, who: Id<UserMarker>| {
        let sql = "SELECT EXISTS (SELECT 1 FROM members WHERE discord_id = ?1)";
        db.query_row(sql, [who.get().cast_signed()], |row| row.get(0))
    };
    let change = RoleChange {
        member: Id::new(PERSON),
        role: Id::new(MEMBER),
        action: RoleAction::Add,
        reason: "synthetic",
    };
    for conditional in [true, false] {
        let mut rig = Rig::new(builders([])).await;
        let quirks = quirks(&mut rig, Fault::DeletedAtChange);
        rig.sql(|db| {
            db.execute_batch("DELETE FROM members; INSERT INTO members VALUES (400, 'm-1', 0)")
        })
        .await;
        let outbound = &rig.fakes.context.outbound;
        if conditional {
            let sent = outbound.change_role_if(change, linked).await;
            assert_eq!(sent, Ok(Some(Sent::Yes)));
        } else {
            let mut touched = false;
            let sent = outbound.try_role_change(change, |_| Ok(true), &mut touched);
            assert_eq!((sent.await, touched), (Ok(Some(Sent::Yes)), true));
        }
        let entries = "SELECT group_concat(discord_id || ' ' || status) FROM role_log";
        let entries: String = rig
            .sql(|db| db.query_row(entries, [], |row| row.get(0)))
            .await;
        assert_eq!(entries, "3 started", "{conditional}");

        // Once the data is gone, the change is no longer due.
        quirks.set(Fault::None);
        if conditional {
            let sent = rig.fakes.context.outbound.change_role_if(change, linked);
            assert_eq!(sent.await, Ok(None));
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
        for name in &SETTINGS[7..] {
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
    settings.push(("DISCORD_GUILD_ID", "200"));
    let mut with_viewers = |viewers: &'static str| {
        settings.push((VIEWERS, viewers));
        registered(&settings)
    };
    for (viewers, expected) in [("", vec![804]), ("7, 806", vec![7, 806, 804])] {
        let (registry, problems) = with_viewers(viewers);
        assert!(problems.is_empty(), "{problems}");
        let expected: Vec<_> = expected.into_iter().map(Id::new).collect();
        assert_eq!(registry.officer_audience.allowed, expected);
        assert_eq!(
            registry.officer_audience.never,
            [801, 802, 803].map(Id::new)
        );
    }
    for (viewers, problem) in [
        ("7,", "must be Discord IDs"),
        ("0", "must be Discord IDs"),
        ("officers", "must be Discord IDs"),
        // Everyone, and each role that the bot gives out.
        ("7,200", "must not name everyone"),
        ("801", "must not name everyone"),
        ("802", "must not name everyone"),
        ("803,7", "must not name everyone"),
    ] {
        let problems = with_viewers(viewers).1.to_string();
        assert!(problems.contains(problem), "{viewers}: {problems}");
    }
    settings.push((VIEWERS, ""));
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
