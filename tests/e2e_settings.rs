//! Settings from the officer dashboard in the real bot, from a save to the restart with it.

use public_server_bot::testing::{
    BOT, CHANNEL, GUILD, PERSON,
    app::{Setup, TestApp, channel_line},
    http::{FakeHttp, Route},
    payloads::{button_json, channel, guild, member_json, overwrite, role, user},
    until,
};
use serde_json::{Value, json};
use std::time::Duration;

const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const MENTOR: u64 = 803;
const OFFICER_ROLE: u64 = 804;
const BOT_ROLE: u64 = 805;
/// The dashboard takes only IDs of a real length.
const NEW_BUILDER: u64 = 10_000_000_000_000_001;
const NEW_MENTOR: u64 = 10_000_000_000_000_003;
const POWERFUL: u64 = 10_000_000_000_000_002;
const VIEW: u64 = 1 << 10;

const SETTINGS_LINE: &str = "GET /api/bot/settings";
const GIVE: &str = "PUT /api/v10/guilds/200/members/400/roles/";

fn discord() -> Vec<Route> {
    let mut bot_role = role(BOT_ROLE, 1 << 28);
    bot_role["position"] = json!(5);
    let mut roles = vec![role(GUILD, VIEW), bot_role, role(POWERFUL, 1 << 3)];
    let harmless = [
        MEMBER,
        BUILDER,
        MENTOR,
        OFFICER_ROLE,
        NEW_BUILDER,
        NEW_MENTOR,
    ];
    roles.extend(harmless.map(|id| role(id, 0)));
    let overwrites = [overwrite(GUILD, 0, VIEW), overwrite(OFFICER_ROLE, VIEW, 0)];
    let person = member_json(PERSON, &[]);
    vec![
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        ("GET /api/v10/guilds/200/roles", 200, json!(roles)),
        (
            "GET /api/v10/channels/300",
            200,
            channel(CHANNEL, &overwrites),
        ),
        (
            "GET /api/v10/guilds/200/members/100",
            200,
            member_json(BOT, &[BOT_ROLE]),
        ),
        (GIVE, 204, Value::Null),
        ("GET /api/v10/guilds/200/members/400", 200, person.clone()),
        ("after=400", 200, json!([])),
        (
            "GET /api/v10/guilds/200/members?limit=1000",
            200,
            json!([person]),
        ),
    ]
}

/// Practice mode is off in the files, and one person is a builder.
fn setup(dashboard: &FakeHttp) -> Setup {
    let id = |id: u64| id.to_string();
    let url = "https://dashboard.example.com";
    Setup {
        settings: vec![
            ("ROLES_MEMBER_ID", id(MEMBER)),
            ("ROLES_BUILDER_ID", id(BUILDER)),
            ("ROLES_MENTOR_ID", id(MENTOR)),
            ("ROLES_OFFICER_ID", id(OFFICER_ROLE)),
            ("ROLES_OFFICER_CHANNEL_ID", id(CHANNEL)),
            ("ROLES_DASHBOARD_URL", url.into()),
        ],
        secrets: vec![
            ("ROLES_DASHBOARD_TOKEN_FILE", "synthetic-dashboard-token"),
            ("ROLES_ACCESS_ID_FILE", "synthetic-access-id"),
            ("ROLES_ACCESS_SECRET_FILE", "synthetic-access-secret"),
        ],
        urls: vec![(url, dashboard.url.clone())],
        settings_every: Some(Duration::from_millis(50)),
        discord: discord(),
        ..Setup::default()
    }
}

/// What one person is in Launchpad.
fn launchpad(kinds: &[&str]) -> Route {
    let entry = |kind| json!({"discordId": PERSON.to_string(), "kind": kind});
    let list: Vec<_> = kinds.iter().map(entry).collect();
    ("GET /api/bot/launchpad-roles", 200, json!({"roles": list}))
}

async fn dashboard() -> FakeHttp {
    FakeHttp::start(vec![launchpad(&["builder"])]).await
}

fn save(dashboard: &FakeHttp, revision: i64, settings: Value) {
    let body = json!({"revision": revision, "settings": settings});
    dashboard.answer((SETTINGS_LINE, 200, body));
}

/// Until the bot has dealt with an answer that is there now.
async fn asked_again(dashboard: &FakeHttp) {
    let asked = dashboard.matching(SETTINGS_LINE).len();
    // The first may have been under way before.
    dashboard.wait_for(SETTINGS_LINE, asked + 3).await;
}

#[tokio::test]
async fn a_save_in_the_dashboard_restarts_the_bot_with_it() {
    let dashboard = dashboard().await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    app.discord.wait_for(&format!("{GIVE}{BUILDER}"), 1).await;
    asked_again(&dashboard).await;
    let (builder, mentor) = (NEW_BUILDER.to_string(), NEW_MENTOR.to_string());
    let new = json!({"builderRoleId": builder, "mentorRoleId": mentor});
    save(&dashboard, 1, new);
    app.restarts_itself().await;
    app.discord.wait_for(&format!("{GIVE}{builder}"), 1).await;

    // Without the dashboard, it keeps what was saved, and takes no role away.
    dashboard.answer((SETTINGS_LINE, 503, json!({})));
    dashboard.answer(launchpad(&["builder", "mentor"]));
    app.restart().await;
    app.discord.wait_for(&format!("{GIVE}{mentor}"), 1).await;
    assert_eq!(app.discord.matching("DELETE /api/v10/guilds").len(), 0);

    save(&dashboard, 2, json!({"practiceMode": true}));
    app.restarts_itself().await;
    let changes = app.discord.matching(GIVE).len();
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", false))
        .await;
    until(|| {
        app.logs()
            .contains("practice mode: would send an officer notice")
    })
    .await;
    app.stop().await;
    assert_eq!(app.discord.matching(GIVE).len(), changes);
    app.assert_private(&[]);
}

#[tokio::test]
async fn a_refused_save_is_told_once_and_a_good_one_follows() {
    let dashboard = dashboard().await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    let bad = json!({"builderRoleId": POWERFUL.to_string(), "practiceMode": true});
    save(&dashboard, 1, bad);
    let refused = |app: &TestApp| {
        let sent = app.discord.matching(&channel_line());
        let about = sent
            .iter()
            .filter(|sent| sent.body.contains("New settings were not used"));
        about.count()
    };
    until(|| refused(&app) == 1).await;
    asked_again(&dashboard).await;
    app.saved("SELECT 1 FROM settings_dashboard WHERE told_revision = 1")
        .await;
    assert!(app.is_healthy());
    app.restart().await;
    app.event("GUILD_CREATE", guild()).await;
    asked_again(&dashboard).await;
    assert_eq!(refused(&app), 1);
    assert!(!app.logs().contains("practice mode: would send"));

    save(&dashboard, 2, json!({"practiceMode": true}));
    app.restarts_itself().await;
    assert!(app.logs().contains("practice_mode=true"));
    app.stop().await;
    app.assert_private(&[]);
}
