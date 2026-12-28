//! The roles feature in the real bot, from the settings to the shutdown.

use public_server_bot::testing::{
    BOT, CHANNEL, GUILD, PERSON,
    app::{Setup, TestApp, channel_line},
    http::{FakeHttp, Route},
    payloads::{button_json, channel, command_json, guild, member_json, overwrite, role, user},
    until,
};
use serde_json::{Value, json};
use std::time::Duration;

const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const MENTOR: u64 = 803;
const OFFICER_ROLE: u64 = 804;
const BOT_ROLE: u64 = 805;
/// A role that has nothing to do with the bot.
const OTHER_ROLE: u64 = 806;
const OFFICER: u64 = 901;
const DAY: i64 = 24 * 60 * 60;
/// What the person in these journeys is called. The bot must never keep it.
const NAME: &str = "user-400";

const PERSON_LINE: &str = "GET /api/v10/guilds/200/members/400";
const CHANGE_LINE: &str = "/members/400/roles/";

fn list(kinds: &[&str]) -> Value {
    let entry = |kind| json!({"discordId": PERSON.to_string(), "kind": kind});
    json!({"roles": kinds.iter().map(entry).collect::<Vec<_>>()})
}

fn person(roles: &[u64]) -> Route {
    (PERSON_LINE, 200, member_json(PERSON, roles))
}

fn everyone(roles: &[u64]) -> Route {
    let people = json!([member_json(PERSON, roles)]);
    ("GET /api/v10/guilds/200/members?limit=1000", 200, people)
}

/// The bot has saved that officers were shown a request.
const POSTED: &str = "SELECT 1 FROM roles_requests WHERE posted_at IS NOT NULL";

const VIEW: u64 = 1 << 10;
const CHANNEL_LINE: &str = "GET /api/v10/channels/300";

/// The officer channel, which only officers can see unless `open`.
fn officer_channel(open: bool) -> Value {
    let hidden = overwrite(GUILD, 0, if open { 0 } else { VIEW });
    channel(CHANNEL, &[hidden, overwrite(OFFICER_ROLE, VIEW, 0)])
}

fn discord() -> Vec<Route> {
    let mut bot_role = role(BOT_ROLE, 1 << 28);
    bot_role["position"] = json!(5);
    let everyone_role = role(GUILD, VIEW);
    let given = [MEMBER, BUILDER, MENTOR].map(|id| role(id, 0));
    let [member, builder, mentor] = given;
    let (officer, other) = (role(OFFICER_ROLE, 0), role(OTHER_ROLE, 0));
    let roles = json!([
        everyone_role,
        member,
        builder,
        mentor,
        officer,
        bot_role,
        other
    ]);
    vec![
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        ("GET /api/v10/guilds/200/roles", 200, roles),
        (CHANNEL_LINE, 200, officer_channel(false)),
        (
            "GET /api/v10/guilds/200/members/100",
            200,
            member_json(BOT, &[BOT_ROLE]),
        ),
        (CHANGE_LINE, 204, Value::Null),
        person(&[]),
        // The page after the last person.
        ("after=400", 200, json!([])),
        everyone(&[]),
    ]
}

fn setup(dashboard: &FakeHttp) -> Setup {
    let id = |id: u64| id.to_string();
    Setup {
        settings: vec![
            ("ROLES_MEMBER_ID", id(MEMBER)),
            ("ROLES_BUILDER_ID", id(BUILDER)),
            ("ROLES_MENTOR_ID", id(MENTOR)),
            ("ROLES_OFFICER_ID", id(OFFICER_ROLE)),
            ("ROLES_OFFICER_CHANNEL_ID", id(CHANNEL)),
            (
                "ROLES_DASHBOARD_URL",
                "https://dashboard.example.com".into(),
            ),
        ],
        secrets: vec![
            ("ROLES_DASHBOARD_TOKEN_FILE", "synthetic-dashboard-token"),
            ("ROLES_ACCESS_ID_FILE", "synthetic-access-id"),
            ("ROLES_ACCESS_SECRET_FILE", "synthetic-access-secret"),
        ],
        urls: vec![("https://dashboard.example.com", dashboard.url.clone())],
        discord: discord(),
        ..Setup::default()
    }
}

async fn dashboard(kinds: &[&str]) -> FakeHttp {
    FakeHttp::start(vec![("GET /api/bot/launchpad-roles", 200, list(kinds))]).await
}

fn by_officer(mut interaction: Value) -> Value {
    interaction["member"] = member_json(OFFICER, &[OFFICER_ROLE]);
    interaction["member"]["permissions"] = json!("0");
    interaction
}

fn officer_presses(action: &str) -> Value {
    by_officer(button_json(&format!("roles:{action}"), true))
}

/// Messages in the officer channel that contain this text.
fn notices(app: &TestApp, text: &str) -> usize {
    let messages = app.discord.matching(&channel_line());
    let with_text = messages.iter().filter(|sent| sent.body.contains(text));
    with_text.count()
}

async fn notice(app: &TestApp, text: &str) {
    until(|| notices(app, text) > 0).await;
}

#[tokio::test]
async fn a_builder_gets_the_role_and_loses_it_only_when_an_officer_says_so() {
    let dashboard = dashboard(&["builder"]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let added = app.discord.wait_for(CHANGE_LINE, 1).await;
    assert_eq!(
        added.line,
        format!("PUT /api/v10/guilds/{GUILD}/members/{PERSON}/roles/{BUILDER}")
    );
    let request = dashboard.wait_for("launchpad-roles", 1).await;
    assert!(request.headers.contains("synthetic-access-secret"));
    notice(&app, "got").await;
    let shown = "SELECT 1 FROM roles_state WHERE name = 'role-log-shown' AND value > 0";
    app.saved(shown).await;

    // A day later they are not on the list, which still has someone else.
    app.discord.answer(person(&[BUILDER]));
    app.discord.answer(everyone(&[BUILDER]));
    let other = json!({"roles": [{"discordId": "7", "kind": "builder"}]});
    dashboard.answer(("launchpad-roles", 200, other));
    app.restart_after(DAY).await;
    notice(&app, "Role review 1").await;
    app.saved(POSTED).await;
    assert_eq!(app.discord.matching(CHANGE_LINE).len(), 1);

    // A restart repeats neither the question nor the log.
    app.restart().await;
    app.event("INTERACTION_CREATE", officer_presses("yes:1"))
        .await;
    let removed = app.discord.wait_for(CHANGE_LINE, 2).await;
    assert!(removed.line.starts_with("DELETE "), "{}", removed.line);
    app.stop().await;
    assert_eq!(notices(&app, "Role review 1"), 1);
    assert_eq!(notices(&app, "got <@&"), 1);
    app.assert_private(&[NAME]);
    assert!(app.history_reads().is_empty());
}

#[tokio::test]
async fn a_help_request_survives_a_restart_and_is_answered_once() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let ask = button_json("roles:help:lapsed", false);
    app.event("INTERACTION_CREATE", ask).await;
    notice(&app, "Help request 1").await;
    app.saved(POSTED).await;
    app.restart().await;

    // Someone else tries first, and then the officer presses twice.
    app.event("INTERACTION_CREATE", button_json("roles:yes:1", true))
        .await;
    app.event("INTERACTION_CREATE", officer_presses("yes:1"))
        .await;
    app.event("INTERACTION_CREATE", officer_presses("yes:1"))
        .await;
    app.stop().await;
    let changes = app.discord.matching(CHANGE_LINE);
    assert_eq!(changes.len(), 1);
    assert!(changes[0].line.ends_with(&format!("roles/{MEMBER}")));
    let answers = app.discord.matching("/callback");
    let said = |text: &str| answers.iter().filter(|one| one.body.contains(text)).count();
    assert_eq!(said("Only officers"), 1);
    assert_eq!(said("already handled"), 1);
    app.assert_private(&[NAME]);
}

/// An older dashboard does not know the request. The bot works the same.
#[tokio::test]
async fn the_dashboard_hears_how_the_bot_is_doing() {
    const STATUS: &str = "POST /api/bot/status";
    let dashboard = dashboard(&["builder"]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let first = dashboard.wait_for(STATUS, 1).await;
    let status: Value = serde_json::from_str(&first.body).unwrap();
    assert_eq!(status["practiceMode"], false);
    assert_eq!(status["checks"][0], json!({"name": "discord", "ok": true}));
    app.discord.wait_for(CHANGE_LINE, 1).await;
    // Right after the start again.
    app.restart().await;
    let second = dashboard.wait_for(STATUS, 2).await;
    for sent in [first, second] {
        assert!(sent.headers.contains("bearer synthetic-dashboard-token"));
        for never in [NAME, &PERSON.to_string(), "synthetic"] {
            assert!(!sent.body.contains(never), "{never}: {}", sent.body);
        }
    }
    app.stop().await;
    app.assert_private(&[NAME]);
}

#[tokio::test]
async fn an_expired_dashboard_token_is_reported_and_changes_nothing() {
    let dashboard = dashboard(&["builder"]).await;
    dashboard.answer((
        "launchpad-roles",
        401,
        json!({"error": {"code": "unauthenticated", "message": "synthetic"}}),
    ));
    let mut app = TestApp::start(setup(&dashboard)).await;
    notice(&app, "expired or was revoked").await;
    app.saved("SELECT 1 FROM roles_alerts WHERE alerted_at IS NOT NULL")
        .await;
    app.restart().await;
    dashboard.wait_for("launchpad-roles", 3).await;
    app.stop().await;
    assert_eq!(notices(&app, "expired or was revoked"), 1);
    assert!(app.discord.matching(CHANGE_LINE).is_empty());
    app.assert_private(&[NAME]);
}

#[tokio::test]
async fn practice_mode_changes_nothing_and_can_be_read() {
    let dashboard = dashboard(&["builder", "mentor"]).await;
    let mut app = TestApp::start(Setup {
        practice_mode: true,
        ..setup(&dashboard)
    })
    .await;
    until(|| app.logs().matches("would send a role change").count() == 2).await;
    let command = by_officer(command_json("roles-summary"));
    app.event("INTERACTION_CREATE", command).await;
    let answer = app.discord.wait_for("/callback", 1).await;
    assert!(answer.body.contains("would have given"), "{}", answer.body);
    app.stop().await;
    assert!(app.discord.matching(CHANGE_LINE).is_empty());
    assert!(app.discord.matching(&channel_line()).is_empty());
}

#[tokio::test]
async fn deletion_takes_the_person_out_of_the_database_and_the_question() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    app.discord.answer((
        "PATCH /api/v10/channels/300/messages/500",
        200,
        public_server_bot::testing::payloads::message("", &[]),
    ));
    let ask = button_json("roles:help:asked", false);
    app.event("INTERACTION_CREATE", ask).await;
    notice(&app, "Help request 1").await;
    app.saved(POSTED).await;
    app.event(
        "INTERACTION_CREATE",
        officer_presses(&format!("forget:{PERSON}")),
    )
    .await;
    let edited = app.discord.wait_for("PATCH /api/v10/channels/300", 1).await;
    assert!(
        !edited.body.contains(&PERSON.to_string()),
        "{}",
        edited.body
    );
    app.stop().await;
    let answers = app.discord.matching("PATCH /api/v10/webhooks/");
    let answer = &answers.last().unwrap().body;
    assert!(answer.contains("roles did not change"), "{answer}");
    app.assert_private(&[NAME]);
}

#[tokio::test]
async fn an_officer_learns_which_message_to_delete_by_hand() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let gone = json!({"code": 10_008, "message": "synthetic"});
    app.discord
        .answer(("PATCH /api/v10/channels/300/messages/500", 404, gone));
    let ask = button_json("roles:help:asked", false);
    app.event("INTERACTION_CREATE", ask).await;
    notice(&app, "Help request 1").await;
    app.saved(POSTED).await;
    let forget = officer_presses(&format!("forget:{PERSON}"));
    app.event("INTERACTION_CREATE", forget).await;
    // The first two answer the person who asked for help, and say that the data is deleted.
    let told = app.discord.wait_for("PATCH /api/v10/webhooks/", 3).await;
    let link = format!("https://discord.com/channels/{GUILD}/{CHANNEL}/500");
    assert!(told.body.contains(&link), "{}", told.body);
    app.restart().await;
    app.stop().await;
    assert_eq!(notices(&app, "by hand"), 0, "told once");
    let changes = app.discord.matching("PATCH /api/v10/channels/300");
    assert_eq!(changes.len(), 1);
}

#[tokio::test]
async fn nothing_is_posted_while_everyone_can_see_the_officer_channel() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    app.discord
        .answer((CHANNEL_LINE, 200, officer_channel(true)));
    app.event("CHANNEL_UPDATE", officer_channel(true)).await;
    until(|| !app.is_healthy()).await;
    let ask = button_json("roles:help:asked", false);
    app.event("INTERACTION_CREATE", ask).await;
    let told = app.discord.wait_for("PATCH /api/v10/webhooks/", 1).await;
    assert!(told.body.contains("have your request"), "{}", told.body);
    assert_eq!(notices(&app, ""), 0);

    // Private again. The request goes out without waiting for the next minute.
    app.discord
        .answer((CHANNEL_LINE, 200, officer_channel(false)));
    app.event("CHANNEL_UPDATE", officer_channel(false)).await;
    notice(&app, "Help request 1").await;
    app.saved(POSTED).await;
    until(|| app.is_healthy()).await;

    // Now through a role, which everyone has.
    let admin = role(GUILD, 1 << 3);
    app.discord
        .answer(("GET /api/v10/guilds/200/roles", 200, json!([admin])));
    let update = json!({"guild_id": GUILD.to_string(), "role": role(GUILD, 1 << 3)});
    app.event("GUILD_ROLE_UPDATE", update).await;
    until(|| !app.is_healthy()).await;
    app.stop().await;
    assert_eq!(notices(&app, ""), 1);
    let logs = app.logs();
    let reason = "held back: everyone can see the officer channel";
    assert_eq!(logs.matches(reason).count(), 2, "once each time");
    app.assert_private(&[NAME]);
}

/// Makes the channel private, and waits until the bot knows and is not checking it any more. A
/// check that is still to come would hide that an event causes none.
async fn private_again(app: &mut TestApp) {
    let channel = officer_channel(false);
    app.discord.answer((CHANNEL_LINE, 200, channel.clone()));
    app.event("CHANNEL_UPDATE", channel).await;
    until(|| app.is_healthy()).await;
    let checks = || app.discord.matching(CHANNEL_LINE).len();
    let mut before = 0;
    while checks() != before {
        before = checks();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

const HELD_BACK: &str = "held back: everyone can see the officer channel";

#[tokio::test]
async fn notices_wait_while_any_other_role_can_see_the_officer_channel() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let hidden = overwrite(GUILD, 0, VIEW);
    let open = channel(CHANNEL, &[hidden, overwrite(OTHER_ROLE, VIEW, 0)]);
    app.discord.answer((CHANNEL_LINE, 200, open.clone()));
    app.event("CHANNEL_UPDATE", open).await;
    until(|| !app.is_healthy()).await;
    let ask = button_json("roles:help:asked", false);
    app.event("INTERACTION_CREATE", ask).await;
    app.discord.wait_for("PATCH /api/v10/webhooks/", 1).await;
    app.stop().await;
    assert_eq!(notices(&app, ""), 0);
    let logs = app.logs();
    assert!(logs.contains("held back: role 806 can see"), "{logs}");
    app.assert_private(&[NAME]);
}

#[tokio::test]
async fn events_that_may_hide_a_change_cause_a_check() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let server = GUILD.to_string();
    let changed = json!({"guild_id": server, "role": role(OTHER_ROLE, 0)});
    let deleted = json!({"guild_id": server, "role_id": OTHER_ROLE.to_string()});
    // Any role, a new session, and an event that the bot cannot read.
    for (event, data) in [
        ("GUILD_ROLE_CREATE", changed.clone()),
        ("GUILD_ROLE_UPDATE", changed),
        ("GUILD_ROLE_DELETE", deleted),
        ("GUILD_CREATE", guild()),
        ("CHANNEL_UPDATE", json!({"id": "synthetic"})),
    ] {
        private_again(&mut app).await;
        app.discord
            .answer((CHANNEL_LINE, 200, officer_channel(true)));
        app.event(event, data).await;
        until(|| !app.is_healthy()).await;
    }
    app.stop().await;
}

#[tokio::test]
async fn a_lost_connection_causes_a_check() {
    let dashboard = dashboard(&[]).await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    private_again(&mut app).await;
    app.discord
        .answer((CHANNEL_LINE, 200, officer_channel(true)));
    app.disconnect().await;
    app.reconnect().await;
    until(|| app.logs().contains(HELD_BACK)).await;
    app.stop().await;
}
