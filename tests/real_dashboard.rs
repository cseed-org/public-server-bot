//! The real bot with the real officer dashboard: an owner saves each setting, and the bot then
//! behaves that way. Only Discord is a fake. `scripts/real-dashboard.sh` starts the dashboard.

use public_server_bot::testing::{
    BOT, GUILD, PERSON,
    app::{Setup, TestApp},
    http::{Route, client},
    payloads::{button_json, channel, member_json, message, overwrite},
    payloads::{person_overwrite, role, user},
    until,
};
use serde_json::{Value, json};
use std::time::Duration;

const BOT_ROLE: u64 = 805;
const POWERFUL: u64 = 300_000_000_000_000_001;
// The dashboard takes only IDs of a real length. In the bot's files:
const MEMBER: u64 = 300_000_000_000_000_011;
const BUILDER: u64 = 300_000_000_000_000_012;
const MENTOR: u64 = 300_000_000_000_000_013;
const OFFICER: u64 = 300_000_000_000_000_014;
const CHANNEL: u64 = 300_000_000_000_000_015;
// Saved by the owner:
const NEW_MEMBER: u64 = 300_000_000_000_000_021;
const NEW_BUILDER: u64 = 300_000_000_000_000_022;
const NEW_MENTOR: u64 = 300_000_000_000_000_023;
const NEW_OFFICER: u64 = 300_000_000_000_000_024;
const NEW_CHANNEL: u64 = 300_000_000_000_000_025;
const MENTIONS: u64 = 300_000_000_000_000_026;
/// May see the new officer channel, without a role for it.
const VIEWER: u64 = 300_000_000_000_000_027;
/// The builder and the mentor in the dashboard's own test data.
const A_BUILDER: u64 = 100_000_000_000_000_001;
const A_MENTOR: u64 = 200_000_000_000_000_001;
const AN_OFFICER: u64 = 901;

const URL: &str = "https://dashboard.example.com";
const VIEW: u64 = 1 << 10;
const EVERYONE: u64 = VIEW | (1 << 11) | (1 << 16) | (1 << 35) | (1 << 38);

/// The owner, signed in to the dashboard.
struct Owner {
    url: String,
    cookie: String,
}

impl Owner {
    async fn sign_in(url: String) -> Self {
        let sign_in = client()
            .post(format!("{url}/auth/dev"))
            .header("Origin", &url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body("as=owner");
        let answer = sign_in.send().await.unwrap();
        assert_eq!(answer.status(), 303);
        let mut cookies = Vec::new();
        for cookie in answer.headers().get_all("set-cookie") {
            let cookie = cookie.to_str().unwrap();
            cookies.push(cookie.split(';').next().unwrap());
        }
        let cookie = cookies.join("; ");
        Self { url, cookie }
    }

    async fn ask(&self, request: reqwest::RequestBuilder) -> Value {
        let request = request
            .header("Origin", &self.url)
            .header("Cookie", &self.cookie);
        let answer = request.send().await.unwrap();
        let status = answer.status();
        let body = answer.text().await.unwrap();
        assert!(status.is_success(), "{status}: {body}");
        serde_json::from_str(&body).unwrap()
    }

    /// A token for the bot, as an owner makes one.
    async fn token(&self) -> &'static str {
        let scopes = ["bot:settings", "bot:launchpad-roles"];
        let token = json!({"name": "Discord bot", "scopes": scopes, "expiresInDays": 1});
        let make = client().post(format!("{}/api/admin/tokens", self.url));
        let made = self.ask(make.json(&token)).await;
        made["plaintext"].as_str().unwrap().to_owned().leak()
    }

    async fn settings(&self) -> Value {
        let url = format!("{}/api/settings/discord-bot", self.url);
        self.ask(client().get(url)).await
    }

    /// Saves these settings in place of all earlier ones, and returns the new revision.
    async fn save(&self, settings: &Value) -> Value {
        let seen = self.settings().await["revision"].clone();
        let change = json!({"revision": seen, "settings": settings});
        let url = format!("{}/api/settings/discord-bot", self.url);
        let saved = self.ask(client().put(url).json(&change)).await;
        assert_ne!(saved["revision"], seen);
        saved["revision"].clone()
    }

    /// Waits until the dashboard shows that the bot applied and refused these.
    async fn sees(&self, applied: &Value, refused: &Value) -> Value {
        for _ in 0..200 {
            let current = self.settings().await["current"].clone();
            let same = current["appliedRevision"] == *applied && current["refused"] == *refused;
            if current.is_object() && same {
                return current;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no such report: {}", self.settings().await);
    }

    /// Waits until the dashboard's list of bots shows this one, with practice mode like this.
    async fn sees_running(&self, practice_mode: bool) {
        let url = format!("{}/api/settings/bots", self.url);
        for _ in 0..200 {
            let answer = self.ask(client().get(&url)).await;
            let bots = answer["bots"].as_array().unwrap();
            let bot = bots.iter().find(|bot| bot["bot"] == "public").unwrap();
            let this_version = bot["version"] == env!("CARGO_PKG_VERSION");
            if this_version && bot["practiceMode"] == practice_mode {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the dashboard does not show how the bot is doing");
    }
}

fn discord() -> Vec<Route> {
    let mut bot_role = role(BOT_ROLE, 1 << 28);
    bot_role["position"] = json!(5);
    // Discord made this role for the bot.
    bot_role["tags"] = json!({"bot_id": BOT.to_string()});
    let mut roles = vec![role(GUILD, EVERYONE), bot_role, role(POWERFUL, 1 << 3)];
    let from_files = [MEMBER, BUILDER, MENTOR, OFFICER];
    let saved = [NEW_MEMBER, NEW_BUILDER, NEW_MENTOR, NEW_OFFICER];
    roles.extend(from_files.map(|id| role(id, 0)));
    roles.extend(saved.map(|id| role(id, 0)));
    let private = |officer| {
        let hidden = overwrite(GUILD, 0, VIEW);
        let officer = overwrite(officer, VIEW, 0);
        vec![hidden, officer, overwrite(BOT_ROLE, VIEW, 0)]
    };
    let mut with_viewer = private(NEW_OFFICER);
    with_viewer.push(person_overwrite(VIEWER, VIEW, 0));
    let person = |id| member_json(id, &[]);
    let everyone = json!([person(PERSON), person(A_BUILDER), person(A_MENTOR)]);
    vec![
        ("PUT /api/v10/guilds/200/members/", 204, Value::Null),
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        ("GET /api/v10/guilds/200/roles", 200, json!(roles)),
        (
            "GET /api/v10/channels/300000000000000015",
            200,
            channel(CHANNEL, &private(OFFICER)),
        ),
        (
            "GET /api/v10/channels/300000000000000025",
            200,
            channel(NEW_CHANNEL, &with_viewer),
        ),
        (
            "GET /api/v10/channels/300000000000000026",
            200,
            channel(MENTIONS, &[]),
        ),
        ("after=200000000000000001", 200, json!([])),
        ("members?limit=1000", 200, everyone),
        ("members/400", 200, person(PERSON)),
        ("members/100000000000000001", 200, person(A_BUILDER)),
        ("members/200000000000000001", 200, person(A_MENTOR)),
        ("members/100", 200, member_json(BOT, &[BOT_ROLE])),
    ]
}

/// The bot's files, with practice mode on.
fn setup(dashboard: &str, token: &'static str) -> Setup {
    let id = |id: u64| id.to_string();
    Setup {
        practice_mode: true,
        settings: vec![
            ("ROLES_MEMBER_ID", id(MEMBER)),
            ("ROLES_BUILDER_ID", id(BUILDER)),
            ("ROLES_MENTOR_ID", id(MENTOR)),
            ("ROLES_OFFICER_ID", id(OFFICER)),
            ("ROLES_OFFICER_CHANNEL_ID", id(CHANNEL)),
            ("ROLES_DASHBOARD_URL", URL.into()),
        ],
        secrets: vec![
            ("ROLES_DASHBOARD_TOKEN_FILE", token),
            ("ROLES_ACCESS_ID_FILE", "synthetic-access-id"),
            ("ROLES_ACCESS_SECRET_FILE", "synthetic-access-secret"),
        ],
        urls: vec![(URL, dashboard.to_owned())],
        // The dashboard takes 10 reports a minute.
        settings_every: Some(Duration::from_secs(1)),
        discord: discord(),
        ..Setup::default()
    }
}

fn press(action: &str, who: u64, roles: &[u64]) -> Value {
    let mut press = button_json(&format!("roles:{action}"), true);
    press["member"] = member_json(who, roles);
    press["member"]["permissions"] = json!("0");
    press
}

fn given(person: u64, role: u64) -> String {
    format!("PUT /api/v10/guilds/{GUILD}/members/{person}/roles/{role}")
}

/// They left the server and came back after the bot gave them roles.
fn came_back(person: u64) -> Value {
    let mut member = member_json(person, &[]);
    // The fake clock starts a day earlier.
    member["joined_at"] = json!("2027-01-16T08:00:00.000000+00:00");
    member
}

/// Waits until the role log says that practice mode held back this change so many times.
async fn held_back(app: &TestApp, person: u64, role: u64, times: usize) {
    let held_back = format!(
        "SELECT 1 FROM (SELECT count(*) AS times FROM role_log WHERE discord_id = {person}
         AND role_id = {role} AND status = 'practice') WHERE times = {times}"
    );
    app.saved(&held_back).await;
}

/// Waits for a message with this text in this channel.
async fn posted(app: &TestApp, channel: u64, text: &str) {
    let line = format!("POST /api/v10/channels/{channel}/messages");
    let sent = || app.discord.matching(&line);
    until(|| sent().iter().any(|sent| sent.body.contains(text))).await;
}

#[tokio::test]
#[ignore = "needs REAL_DASHBOARD_URL, which scripts/real-dashboard.sh sets"]
async fn the_bot_does_what_an_owner_saves_in_the_real_dashboard() {
    let url = std::env::var("REAL_DASHBOARD_URL");
    let url = url.expect("REAL_DASHBOARD_URL must be set: run scripts/real-dashboard.sh");
    let owner = Owner::sign_in(url).await;
    let mut app = TestApp::start(setup(&owner.url, owner.token().await)).await;

    // Before the first save, the dashboard shows the values from the files.
    let from_files = json!({
        "memberRoleId": MEMBER.to_string(),
        "builderRoleId": BUILDER.to_string(),
        "mentorRoleId": MENTOR.to_string(),
        "officerRoleId": OFFICER.to_string(),
        "officerChannelId": CHANNEL.to_string(),
        "officerChannelViewerIds": [],
        "mentionChannelIds": [],
        "practiceMode": true,
    });
    let current = owner.sees(&Value::Null, &Value::Null).await;
    assert_eq!(current["settings"], from_files);
    assert_eq!(current["setupSettings"], from_files);
    owner.sees_running(true).await;
    held_back(&app, A_BUILDER, BUILDER, 1).await;
    held_back(&app, A_MENTOR, MENTOR, 1).await;

    let mut new = json!({
        "memberRoleId": NEW_MEMBER.to_string(),
        "builderRoleId": NEW_BUILDER.to_string(),
        "mentorRoleId": NEW_MENTOR.to_string(),
        "officerRoleId": NEW_OFFICER.to_string(),
        "officerChannelId": NEW_CHANNEL.to_string(),
        "officerChannelViewerIds": [VIEWER.to_string()],
        "mentionChannelIds": [MENTIONS.to_string()],
        "practiceMode": false,
    });
    let applied = owner.save(&new).await;
    app.restarts_itself().await;
    let current = owner.sees(&applied, &Value::Null).await;
    assert_eq!(current["settings"], new);
    assert_eq!(current["setupSettings"], from_files);
    owner.sees_running(false).await;

    // Practice mode, Builder role and Mentor role.
    let builder = given(A_BUILDER, NEW_BUILDER);
    app.discord.wait_for(&builder, 1).await;
    let mentor = given(A_MENTOR, NEW_MENTOR);
    app.discord.wait_for(&mentor, 1).await;
    // Officer channel, and its extra viewer: the bot posts only if nobody else can see it.
    let ask = press("help:asked", PERSON, &[]);
    app.event("INTERACTION_CREATE", ask).await;
    posted(&app, NEW_CHANNEL, "Help request 1").await;
    app.saved("SELECT 1 FROM roles_requests WHERE posted_at IS NOT NULL")
        .await;
    // Officer role: the one from the files no longer counts.
    let before = press("yes:1", AN_OFFICER, &[OFFICER]);
    app.event("INTERACTION_CREATE", before).await;
    let answers = || app.discord.matching("/callback");
    let no = "Only officers can do this";
    until(|| answers().iter().any(|answer| answer.body.contains(no))).await;
    assert!(app.discord.matching("members/400/roles/").is_empty());
    let now = press("yes:1", AN_OFFICER, &[NEW_OFFICER]);
    app.event("INTERACTION_CREATE", now).await;
    // Member role.
    app.discord.wait_for(&given(PERSON, NEW_MEMBER), 1).await;
    // Channels for @mentions.
    let mut mention = message(&format!("<@{BOT}> what is cseed?"), &[BOT]);
    mention["channel_id"] = json!(MENTIONS.to_string());
    app.event("MESSAGE_CREATE", mention).await;
    let answered = format!("POST /api/v10/channels/{MENTIONS}/");
    app.discord.wait_for(&answered, 1).await;

    // A refused value: the bot keeps what it has, officers and the owner see why.
    let used = new.clone();
    new["builderRoleId"] = json!(POWERFUL.to_string());
    let bad = owner.save(&new).await;
    let refused = json!({"revision": bad, "setting": "builderRoleId"});
    let current = owner.sees(&applied, &refused).await;
    assert_eq!(current["settings"], used);
    posted(&app, NEW_CHANNEL, "New settings were not used").await;

    // Practice mode on: no more role changes, and the rest stays. Both people got their roles, and
    // this Discord shows them without: the bot takes that as an officer's decision, and does not
    // even try to give them back. Only the mentor left and came back meanwhile.
    let people = "GET /api/v10/guilds/200/members?";
    let mentor = "GET /api/v10/guilds/200/members/200000000000000001";
    let builder = member_json(A_BUILDER, &[]);
    let everyone = json!([builder, came_back(A_MENTOR)]);
    app.discord.answer((people, 200, everyone));
    app.discord.answer((mentor, 200, came_back(A_MENTOR)));
    let role_changes = "PUT /api/v10/guilds/200/members/";
    let before = app.discord.matching(role_changes).len();
    let mut stopped = used.clone();
    stopped["practiceMode"] = json!(true);
    let on = owner.save(&stopped).await;
    app.restarts_itself().await;
    let current = owner.sees(&on, &Value::Null).await;
    assert_eq!(current["settings"], stopped);
    // The dashboard names the builder first, so the bot has passed them by then.
    held_back(&app, A_MENTOR, NEW_MENTOR, 1).await;
    held_back(&app, A_BUILDER, NEW_BUILDER, 0).await;
    // Now the builder came back too.
    let builder = "GET /api/v10/guilds/200/members/100000000000000001";
    let everyone = json!([came_back(A_BUILDER), came_back(A_MENTOR)]);
    app.discord.answer((people, 200, everyone));
    app.discord.answer((builder, 200, came_back(A_BUILDER)));
    app.restart().await;
    held_back(&app, A_BUILDER, NEW_BUILDER, 1).await;
    held_back(&app, A_MENTOR, NEW_MENTOR, 2).await;
    // Each try is over, and none reached Discord.
    app.saved("SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM role_log WHERE status = 'started')")
        .await;
    assert_eq!(app.discord.matching(role_changes).len(), before);

    // Back to setup, where practice mode is on too.
    let back = owner.save(&json!({})).await;
    app.restarts_itself().await;
    let current = owner.sees(&back, &Value::Null).await;
    assert_eq!(current["settings"], from_files);
    held_back(&app, A_BUILDER, BUILDER, 2).await;
    held_back(&app, A_MENTOR, MENTOR, 2).await;
    assert_eq!(app.discord.matching(role_changes).len(), before);
    for line in [given(A_BUILDER, BUILDER), given(A_MENTOR, MENTOR)] {
        assert!(app.discord.matching(&line).is_empty(), "{line}");
    }
    let old_channel = format!("POST /api/v10/channels/{CHANNEL}/");
    assert!(app.discord.matching(&old_channel).is_empty());
    app.stop().await;
}
