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
const NEW_OFFICER: u64 = 10_000_000_000_000_004;
const NEW_CHANNEL: u64 = 10_000_000_000_000_005;
const VIEW: u64 = 1 << 10;
const SEND: u64 = 1 << 11;

const SETTINGS_LINE: &str = "GET /api/bot/settings";
const GIVE: &str = "PUT /api/v10/guilds/200/members/400/roles/";

fn discord() -> Vec<Route> {
    let mut bot_role = role(BOT_ROLE, 1 << 28);
    bot_role["position"] = json!(5);
    // Discord made this role for the bot.
    bot_role["tags"] = json!({"bot_id": BOT.to_string()});
    let everyone = role(GUILD, VIEW | SEND);
    let mut roles = vec![everyone, bot_role, role(POWERFUL, 1 << 3)];
    let harmless = [
        MEMBER,
        BUILDER,
        MENTOR,
        OFFICER_ROLE,
        NEW_BUILDER,
        NEW_MENTOR,
        NEW_OFFICER,
    ];
    roles.extend(harmless.map(|id| role(id, 0)));
    let overwrites = [
        overwrite(GUILD, 0, VIEW),
        overwrite(OFFICER_ROLE, VIEW, 0),
        overwrite(BOT_ROLE, VIEW, 0),
    ];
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
    let bad = json!({"builderRoleId": POWERFUL.to_string()});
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
    app.saved("SELECT 1 FROM settings_dashboard WHERE told <> ''")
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

/// Whoever watches the old channel would otherwise not learn that notices moved away.
#[tokio::test]
async fn a_move_of_the_officer_channel_is_told_in_the_old_one() {
    let dashboard = dashboard().await;
    let mut setup = setup(&dashboard);
    let new = [
        overwrite(GUILD, 0, VIEW),
        overwrite(NEW_OFFICER, VIEW, 0),
        overwrite(BOT_ROLE, VIEW, 0),
    ];
    let line = "GET /api/v10/channels/10000000000000005";
    setup.discord.push((line, 200, channel(NEW_CHANNEL, &new)));
    let mut app = TestApp::start(setup).await;
    // Once this arrives, the officer channel is known to be private.
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", false))
        .await;
    app.discord.wait_for(&channel_line(), 1).await;
    let (officer, moved) = (NEW_OFFICER.to_string(), NEW_CHANNEL.to_string());
    let new = json!({"officerRoleId": officer, "officerChannelId": moved});
    save(&dashboard, 1, new);
    app.restarts_itself().await;
    asked_again(&dashboard).await;
    app.stop().await;
    let mut posted = app.discord.matching("POST /api/v10/channels/");
    posted.retain(|sent| sent.body.contains("Settings changed in the dashboard"));
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert_eq!(posted[0].line, channel_line());
    let expected = format!("<@&{OFFICER_ROLE}> → <@&{officer}>");
    assert!(posted[0].body.contains(&expected), "{posted:?}");
    app.assert_private(&[]);
}

/// The files count as they are, so what is wrong in Discord is only logged.
#[tokio::test]
async fn files_that_do_not_fit_discord_are_logged_and_the_bot_starts() {
    let dashboard = dashboard().await;
    let mut setup = setup(&dashboard);
    let mut roles = vec![role(BOT_ROLE, 1 << 28)];
    roles.extend([GUILD, MEMBER, BUILDER, MENTOR].map(|id| role(id, 0)));
    let hidden = channel(CHANNEL, &[overwrite(GUILD, 0, VIEW)]);
    let unusable = [
        ("GET /api/v10/guilds/200/roles", 200, json!(roles)),
        ("GET /api/v10/channels/300", 200, hidden),
    ];
    setup.discord.splice(0..0, unusable);
    let mut app = TestApp::start(setup).await;
    for problem in [
        "ROLES_OFFICER_ID cannot be used: the role does not exist",
        "ROLES_OFFICER_CHANNEL_ID cannot be used: the bot lacks View Channel",
    ] {
        until(|| app.logs().contains(problem)).await;
    }
    app.stop().await;
    app.assert_private(&[]);
}

#[tokio::test]
async fn a_save_while_the_bot_is_off_counts_from_its_first_moment() {
    let dashboard = dashboard().await;
    let mut setup = setup(&dashboard);
    // It asks only before it connects.
    setup.settings_every = None;
    let mut app = TestApp::start(setup).await;
    app.discord.wait_for(&format!("{GIVE}{BUILDER}"), 1).await;
    app.stop().await;
    let builder = NEW_BUILDER.to_string();
    save(&dashboard, 1, json!({"builderRoleId": builder}));
    app.restart_stopped().await;
    app.discord.wait_for(&format!("{GIVE}{builder}"), 1).await;
    app.stop().await;
}

/// After the start, after a restart with new settings, and after a refusal.
#[tokio::test]
async fn the_dashboard_hears_what_the_running_bot_uses() {
    const REPORT: &str = "POST /api/bot/settings/current";
    let dashboard = dashboard().await;
    dashboard.answer((REPORT, 200, json!({"ok": true})));
    let mut app = TestApp::start(setup(&dashboard)).await;
    let report = async |count| {
        let request = dashboard.wait_for(REPORT, count).await;
        serde_json::from_str::<Value>(&request.body).unwrap()
    };
    let first = report(1).await;
    assert_eq!(first["appliedRevision"], Value::Null);
    assert_eq!(first["settings"], first["setupSettings"]);
    let builder = NEW_BUILDER.to_string();
    save(&dashboard, 1, json!({"builderRoleId": builder}));
    app.restarts_itself().await;
    let applied = report(2).await;
    assert_eq!(applied["appliedRevision"], 1);
    assert_eq!(applied["settings"]["builderRoleId"], json!(builder));
    assert_eq!(applied["setupSettings"], first["setupSettings"]);
    let bad = json!({"builderRoleId": POWERFUL.to_string()});
    save(&dashboard, 2, bad);
    let last = report(3).await;
    let refused = json!({"revision": 2, "setting": "builderRoleId"});
    assert_eq!(last["refused"], refused);
    assert_eq!(last["settings"], applied["settings"]);
    app.stop().await;
}

/// Its files say that practice mode is off, but the dashboard's last word was another.
#[tokio::test]
async fn saved_settings_without_a_dashboard_keep_the_bot_in_practice_mode() {
    let dashboard = dashboard().await;
    let mut app = TestApp::start(setup(&dashboard)).await;
    save(&dashboard, 1, json!({"practiceMode": true}));
    app.restarts_itself().await;
    let before = app.logs().matches("practice_mode=true").count();
    app.restart_without("ROLES_").await;
    assert_eq!(app.logs().matches("practice_mode=true").count(), before + 1);
    assert!(app.logs().contains("but no dashboard is set up"));
    assert!(!app.is_healthy());
    app.stop().await;
}

/// Members may still have it, although the files no longer name it.
#[tokio::test]
async fn a_role_that_the_files_named_before_never_makes_an_officer() {
    let dashboard = dashboard().await;
    let mut setup = setup(&dashboard);
    let mentor = NEW_MENTOR.to_string();
    // Nobody is a mentor, so the role log does not know this role.
    let named = ("ROLES_MENTOR_ID", mentor.clone());
    setup.settings.push(named);
    let mut app = TestApp::start(setup).await;
    app.restart_with("ROLES_MENTOR_ID", MENTOR.to_string())
        .await;
    save(&dashboard, 1, json!({"officerRoleId": mentor}));
    let refused = "officerRoleId cannot be used: the bot gives this role to members";
    until(|| app.logs().contains(refused)).await;
    app.stop().await;
}
