//! Verification and the officer tools together in the real bot: what one does must fit what the
//! other knows and says.

use public_server_bot::testing::{
    BOT, CHANNEL, GUILD, PERSON,
    app::{Setup, TellsWhenStopping, TestApp, channel_line, dm_line},
    http::{FakeHttp, Request, Route},
    local,
    payloads::{
        button_json, channel, command_json, form_json, member_json, message, overwrite, role, user,
    },
    until, within,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    sync::Notify,
};

const MEMBER: u64 = 801;
const BUILDER: u64 = 802;
const MENTOR: u64 = 803;
const OFFICER_ROLE: u64 = 804;
const BOT_ROLE: u64 = 805;
const OFFICER: u64 = 901;
const OTHER: u64 = 401;
const DAY: i64 = 24 * 60 * 60;
/// The bot has saved that officers were shown a request.
const POSTED: &str = "SELECT 1 FROM roles_requests WHERE posted_at IS NOT NULL";
const VIEW: u64 = 1 << 10;

const LOOKUP: &str = "https://lookup.example.com";
const DASHBOARD: &str = "https://dashboard.example.com";
const EMAIL: &str = "synthetic.person@uw.edu";

const PERSON_LINE: &str = "GET /api/v10/guilds/200/members/400";
const GIVE_PERSON: &str = "PUT /api/v10/guilds/200/members/400/roles/801";
/// What someone sees in place of "the bot is thinking".
const ANSWER_LINE: &str = "PATCH /api/v10/webhooks/";

struct Services {
    website: FakeHttp,
    resend: FakeHttp,
    dashboard: FakeHttp,
}

impl Services {
    async fn start() -> Self {
        let present = json!({"memberIds": ["m-1", "m-2"], "totalMembers": 40});
        Self {
            website: FakeHttp::start(vec![
                ("/member-id", 200, json!({"memberId": "m-1"})),
                ("/members-present", 200, present),
            ])
            .await,
            resend: FakeHttp::start(vec![("POST /emails", 200, json!({"id": "1"}))]).await,
            dashboard: FakeHttp::start(vec![("launchpad-roles", 200, json!({"roles": []}))]).await,
        }
    }

    /// Whose membership every address belongs to from now on.
    fn membership(&self, id: Value) {
        self.website
            .answer(("/member-id", 200, json!({"memberId": id})));
    }

    fn setup(&self) -> Setup {
        let id = |id: u64| id.to_string();
        Setup {
            settings: vec![
                ("VERIFICATION_MEMBER_ROLE_ID", id(MEMBER)),
                ("VERIFICATION_OFFICER_ROLE_ID", id(OFFICER_ROLE)),
                ("VERIFICATION_LOOKUP_URL", LOOKUP.into()),
                ("VERIFICATION_EMAIL_FROM", "cseed <bot@example.com>".into()),
                ("ROLES_MEMBER_ID", id(MEMBER)),
                ("ROLES_BUILDER_ID", id(BUILDER)),
                ("ROLES_MENTOR_ID", id(MENTOR)),
                ("ROLES_OFFICER_ID", id(OFFICER_ROLE)),
                ("ROLES_OFFICER_CHANNEL_ID", id(CHANNEL)),
                ("ROLES_DASHBOARD_URL", DASHBOARD.into()),
            ],
            secrets: vec![
                ("VERIFICATION_LOOKUP_TOKEN_FILE", "synthetic-lookup-token"),
                ("VERIFICATION_RESEND_KEY_FILE", "synthetic-resend-key"),
                (
                    "VERIFICATION_CODE_KEY_FILE",
                    "synthetic-code-key-0123456789abcdef",
                ),
                (
                    "VERIFICATION_ADDRESS_KEY_FILE",
                    "synthetic-address-key-0123456789abc",
                ),
                ("ROLES_DASHBOARD_TOKEN_FILE", "synthetic-dashboard-token"),
                ("ROLES_ACCESS_ID_FILE", "synthetic-access-id"),
                ("ROLES_ACCESS_SECRET_FILE", "synthetic-access-secret"),
            ],
            urls: vec![
                (LOOKUP, self.website.url.clone()),
                ("https://api.resend.com", self.resend.url.clone()),
                (DASHBOARD, self.dashboard.url.clone()),
            ],
            discord: discord(),
            ..Setup::default()
        }
    }

    /// Requests a code for this person, and returns the one in email number `count`.
    async fn code(&self, app: &mut TestApp, who: u64, count: usize) -> String {
        // Each address has limits of its own.
        let address = format!("code{count}@uw.edu");
        app.event("INTERACTION_CREATE", by(who, form("email", &address)))
            .await;
        let mail = body(&self.resend.wait_for("POST /emails", count).await);
        ended(app, count).await;
        let text = mail["text"].as_str().unwrap();
        let is_code = |line: &&str| line.len() == 7 && line.replace(' ', "").parse::<u32>().is_ok();
        text.lines().find(is_code).unwrap().replace(' ', "")
    }
}

/// The officer channel, which only officers can see unless `open`.
fn officer_channel(open: bool) -> Route {
    let hidden = overwrite(GUILD, 0, if open { 0 } else { VIEW });
    let channel = channel(CHANNEL, &[hidden, overwrite(OFFICER_ROLE, VIEW, 0)]);
    ("GET /api/v10/channels/300", 200, channel)
}

fn discord() -> Vec<Route> {
    let mut bot_role = role(BOT_ROLE, 1 << 28);
    bot_role["position"] = json!(5);
    let given = [MEMBER, BUILDER, MENTOR, OFFICER_ROLE].map(|id| role(id, 0));
    let mut roles = vec![role(GUILD, VIEW), bot_role];
    roles.extend(given);
    let roles = json!(roles);
    let own = member_json(BOT, &[BOT_ROLE]);
    vec![
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        ("GET /api/v10/guilds/200/roles", 200, roles),
        officer_channel(false),
        ("GET /api/v10/guilds/200/members/100", 200, own),
        ("PUT /api/v10/guilds/200/members/", 204, Value::Null),
        ("GET /api/v10/guilds/200/members?", 200, json!([])),
        // Everyone else is in the server, without a role.
        (
            "GET /api/v10/guilds/200/members/",
            200,
            member_json(PERSON, &[]),
        ),
        (
            "PATCH /api/v10/channels/300/messages/500",
            200,
            message("", &[]),
        ),
    ]
}

fn body(request: &Request) -> Value {
    serde_json::from_str(&request.body).unwrap()
}

fn form(action: &str, value: &str) -> Value {
    form_json(&format!("verification:{action}"), &[("value", value)])
}

fn by(who: u64, mut interaction: Value) -> Value {
    interaction["member"]["user"] = user(who, false);
    interaction
}

fn by_officer(mut interaction: Value) -> Value {
    interaction["member"]["roles"] = json!([OFFICER_ROLE.to_string()]);
    by(OFFICER, interaction)
}

fn officer_presses(action: &str) -> Value {
    by_officer(button_json(&format!("roles:{action}"), true))
}

/// Waits until this many requests for a code have ended, with their lookup and email.
async fn ended(app: &TestApp, count: usize) {
    let line = "a request for a code has ended";
    until(|| app.logs().matches(line).count() >= count).await;
}

/// How many messages in the officer channel contain all of these texts.
fn notices(app: &TestApp, texts: &[&str]) -> usize {
    let messages = app.discord.matching(&channel_line());
    let with_texts = |sent: &&Request| texts.iter().all(|text| sent.body.contains(text));
    messages.iter().filter(with_texts).count()
}

async fn notice(app: &TestApp, texts: &[&str]) {
    until(|| notices(app, texts) > 0).await;
}

/// Waits for an answer that contains `text`.
async fn told(app: &TestApp, text: &str) {
    until(|| was_told(app, text)).await;
}

fn was_told(app: &TestApp, text: &str) -> bool {
    let contains = |line| {
        let answers = app.discord.matching(line);
        answers.iter().any(|answer| answer.body.contains(text))
    };
    contains(ANSWER_LINE) || contains("/callback")
}

/// The person has the Member role from now on.
fn has_role(app: &TestApp) {
    app.discord
        .answer((PERSON_LINE, 200, member_json(PERSON, &[MEMBER])));
}

#[tokio::test]
async fn a_code_gives_the_role_and_officers_see_it_in_the_role_log() {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    let code = services.code(&mut app, PERSON, 1).await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    app.discord.wait_for(GIVE_PERSON, 1).await;
    told(&app, "Welcome to cseed").await;
    has_role(&app);

    // The officer tools look at every start, and a day later also at the membership list.
    app.restart_after(DAY).await;
    notice(&app, &["<@400> got <@&801> (verified by email)."]).await;
    let shown = "SELECT 1 FROM roles_state WHERE name = 'role-log-shown' AND value > 0";
    app.saved(shown).await;
    services.website.wait_for("/members-present", 1).await;
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", true))
        .await;
    told(&app, "You already have the Member role").await;
    app.restart().await;
    app.stop().await;
    let log = ["**Role log**"];
    assert_eq!(notices(&app, &log), 1, "shown once");
    assert_eq!(app.discord.matching(&channel_line()).len(), 1);
    assert_eq!(app.discord.matching(GIVE_PERSON).len(), 1);
    app.assert_private(&["code1@uw.edu", &code, "user-400"]);
}

/// The help buttons that verification has shown so far.
fn help_buttons(app: &TestApp) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for answer in app.discord.matching(ANSWER_LINE).iter().map(body) {
        let rows = answer["components"].as_array().into_iter().flatten();
        for button in rows.flat_map(|row| row["components"].as_array().unwrap()) {
            let id = button["custom_id"].as_str().unwrap();
            if id.starts_with("roles:help:") {
                found.insert(id.to_owned());
            }
        }
    }
    found
}

#[tokio::test]
async fn every_help_button_tells_officers_the_right_reason() {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    // One person proves a second account.
    let first = services.code(&mut app, OTHER, 1).await;
    app.event("INTERACTION_CREATE", by(OTHER, form("code", &first)))
        .await;
    told(&app, "Welcome to cseed").await;
    let second = services.code(&mut app, 402, 2).await;
    app.event("INTERACTION_CREATE", by(402, form("code", &second)))
        .await;
    told(&app, "can't be linked").await;
    // Another one enters 20 wrong codes, with addresses that belong to nobody.
    services.membership(Value::Null);
    for n in 0..4 {
        let address = format!("p{n}@uw.edu");
        app.event("INTERACTION_CREATE", form("email", &address))
            .await;
        ended(&app, 3 + n).await;
        let before = app.discord.matching(ANSWER_LINE).len();
        for _ in 0..5 {
            app.event("INTERACTION_CREATE", form("code", "000000"))
                .await;
        }
        app.discord.wait_for(ANSWER_LINE, before + 5).await;
        app.clock.advance(DAY);
    }
    app.event("INTERACTION_CREATE", form("email", "p5@uw.edu"))
        .await;
    told(&app, "too many wrong codes").await;

    let reasons = [
        (
            "roles:help:asked",
            "asks an officer for help with verification",
        ),
        (
            "roles:help:lapsed",
            "says they can't use the email address they signed up with",
        ),
        (
            "roles:help:second-account",
            "says their membership is linked to another Discord account",
        ),
        (
            "roles:help:too-many-codes",
            "says they entered too many wrong codes",
        ),
    ];
    let known: BTreeSet<_> = reasons.iter().map(|(id, _)| (*id).to_owned()).collect();
    assert_eq!(help_buttons(&app), known);
    for (who, (button, reason)) in (410..).zip(reasons) {
        let press = by(who, button_json(button, true));
        app.event("INTERACTION_CREATE", press).await;
        let asks = format!("<@{who}> {reason}.");
        notice(&app, &["**Help request", &asks, "gives them <@&801>"]).await;
    }
    app.stop().await;
    assert_eq!(notices(&app, &["**Help request"]), 4);
}

#[tokio::test]
async fn a_second_account_and_its_help_request_tell_one_story() {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    let first = services.code(&mut app, OTHER, 1).await;
    app.event("INTERACTION_CREATE", by(OTHER, form("code", &first)))
        .await;
    told(&app, "Welcome to cseed").await;
    let second = services.code(&mut app, PERSON, 2).await;
    app.event("INTERACTION_CREATE", form("code", &second)).await;
    let proven = "<@400> entered the right code for a membership that is linked to <@401>";
    notice(&app, &[proven, "Nothing was changed"]).await;
    told(&app, "can't be linked").await;

    let ask = button_json("roles:help:second-account", true);
    app.event("INTERACTION_CREATE", ask).await;
    let says = "<@400> says their membership is linked to another Discord account";
    notice(&app, &["**Help request 1**", says]).await;
    // The membership is linked to the other account, so it must not say that this one is.
    assert_eq!(notices(&app, &["This account was linked"]), 0);
    assert!(app.discord.matching(GIVE_PERSON).is_empty());

    app.saved(POSTED).await;
    app.event("INTERACTION_CREATE", officer_presses("yes:1"))
        .await;
    app.discord.wait_for(GIVE_PERSON, 1).await;
    told(&app, "**Approved** by <@901>").await;
    has_role(&app);
    app.restart().await;
    notice(&app, &["<@401> got <@&801> (verified by email)"]).await;
    notice(&app, &["<@400> got <@&801> (approved by an officer)"]).await;
    app.event("INTERACTION_CREATE", form("email", EMAIL)).await;
    told(&app, "already verified").await;
    app.stop().await;
    // One email for each code. A repeat with the same key is the same email.
    let emails = services.resend.matching("POST /emails");
    let key = |email: &Request| {
        let mut headers = email.headers.lines();
        let key = headers.find_map(|header| header.strip_prefix("idempotency-key: "));
        key.map(str::to_owned)
    };
    let keys: BTreeSet<_> = emails.iter().map(key).collect();
    let requests = services.resend.requests();
    let lines: Vec<_> = requests.iter().map(|request| &request.line).collect();
    assert!(!keys.contains(&None), "an email without a key: {lines:?}");
    assert_eq!(keys.len(), 2, "{keys:?} in {lines:?}");
    // The link did not move.
    assert!(app.tables_about(OTHER).contains(&"members".to_owned()));
    assert!(!app.tables_about(PERSON).contains(&"members".to_owned()));
}

#[tokio::test]
async fn a_second_account_waits_for_a_private_channel_and_can_be_deleted() {
    for deleted in [None, Some(PERSON), Some(OTHER)] {
        let services = Services::start().await;
        let mut app = TestApp::start(services.setup()).await;
        let first = services.code(&mut app, OTHER, 1).await;
        app.event("INTERACTION_CREATE", by(OTHER, form("code", &first)))
            .await;
        told(&app, "Welcome to cseed").await;
        let public = officer_channel(true);
        app.discord.answer(public.clone());
        app.event("CHANNEL_UPDATE", public.2).await;
        until(|| !app.is_healthy()).await;
        let second = services.code(&mut app, PERSON, 2).await;
        app.event("INTERACTION_CREATE", form("code", &second)).await;
        told(&app, "can't be linked").await;
        app.saved("SELECT 1 FROM verification_notices").await;
        if let Some(person) = deleted {
            let forget = officer_presses(&format!("forget:{person}"));
            app.event("INTERACTION_CREATE", forget).await;
            told(&app, "stored records about").await;
            app.saved("SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM verification_notices)")
                .await;
        }
        app.stop().await;
        assert_eq!(notices(&app, &["entered the right code"]), 0);
        if deleted.is_none() {
            app.discord.answer(officer_channel(false));
            app.restart_stopped().await;
            let told = ["<@400> entered the right code", "linked to <@401>"];
            // If the first round came before the channel was checked, this takes a second one.
            for _ in 0..30 {
                if notices(&app, &told) > 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            // Otherwise the next run could hide that this one never sent it.
            assert_eq!(notices(&app, &told), 1);
            app.restart().await;
            until(|| app.is_healthy()).await;
            app.stop().await;
            assert_eq!(notices(&app, &told), 1);
        }
    }
}

/// Runs until the reminder is due, and returns how many direct messages the person got.
async fn reminders(approved: bool) -> usize {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    let remind = button_json("verification:remind", true);
    app.event("INTERACTION_CREATE", remind).await;
    told(&app, "I'll remind you once").await;
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", true))
        .await;
    notice(&app, &["**Help request 1**"]).await;
    if approved {
        app.saved(POSTED).await;
        app.event("INTERACTION_CREATE", officer_presses("yes:1"))
            .await;
        app.discord.wait_for(GIVE_PERSON, 1).await;
        told(&app, "**Approved**").await;
        has_role(&app);
    }
    app.clock.advance(4 * DAY);
    let looked = app.discord.matching(PERSON_LINE).len();
    app.restart().await;
    // Just before a message, the bot looks at the person.
    app.discord.wait_for(PERSON_LINE, looked + 1).await;
    if approved {
        app.event("INTERACTION_CREATE", form("email", EMAIL)).await;
        told(&app, "already verified").await;
        assert!(services.website.matching("/member-id").is_empty());
    } else {
        app.discord.wait_for(&dm_line(), 1).await;
    }
    app.stop().await;
    app.discord.matching(&dm_line()).len()
}

#[tokio::test]
async fn an_approved_person_is_done_with_verification() {
    assert_eq!(reminders(false).await, 1, "the reminder must be due");
    assert_eq!(reminders(true).await, 0);
}

/// The list of accounts failed, and then its secret was taken out of the settings.
#[tokio::test]
async fn the_summary_names_the_list_of_accounts_only_while_it_is_set_up() {
    for is_set_up in [true, false] {
        let services = Services::start().await;
        let mut setup = services.setup();
        if is_set_up {
            let secret = ("VERIFICATION_LINK_TOKEN_FILE", "synthetic-link-token");
            setup.secrets.push(secret);
        }
        let mut app = TestApp::start(setup).await;
        app.stop().await;
        app.sql(
            "INSERT INTO roles_alerts (service, failing_since) VALUES
                 ('Email', 1800000000), ('The website''s list of Discord accounts', 1800000000)",
        );
        app.restart_stopped().await;
        // Until the bot has read what failed before.
        let mut summary = String::new();
        for count in 1..=100 {
            let command = by_officer(command_json("roles-summary"));
            app.event("INTERACTION_CREATE", command).await;
            summary = app.discord.wait_for("/callback", count).await.body;
            if summary.contains("Email") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        app.stop().await;
        assert!(summary.contains("Email"), "{summary}");
        let named = summary.contains("The website's list of Discord accounts");
        assert_eq!(named, is_set_up, "{summary}");
    }
}

#[tokio::test]
async fn deletion_leaves_only_that_the_bot_met_the_person() {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    let first = services.code(&mut app, OTHER, 1).await;
    app.event("INTERACTION_CREATE", by(OTHER, form("code", &first)))
        .await;
    told(&app, "Welcome to cseed").await;

    // Leave something in every table: a reminder, a link whose role Discord refuses, a proven
    // second account, a code with a wrong try, and a request to the officers.
    app.event(
        "INTERACTION_CREATE",
        button_json("verification:remind", true),
    )
    .await;
    told(&app, "I'll remind you once").await;
    let refused = json!({"code": 50_013, "message": "synthetic"});
    app.discord.answer((GIVE_PERSON, 403, refused));
    services.membership(json!("m-2"));
    let own = services.code(&mut app, PERSON, 2).await;
    app.event("INTERACTION_CREATE", form("code", &own)).await;
    told(&app, "will arrive in a little while").await;
    app.clock.advance(61);
    services.membership(json!("m-1"));
    let second = services.code(&mut app, PERSON, 3).await;
    app.event("INTERACTION_CREATE", form("code", &second)).await;
    told(&app, "can't be linked").await;
    app.clock.advance(61);
    services.code(&mut app, PERSON, 4).await;
    app.event("INTERACTION_CREATE", form("code", "not it"))
        .await;
    told(&app, "Tries left: 4").await;
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", true))
        .await;
    notice(&app, &["**Help request 1**"]).await;
    app.stop().await;
    assert_eq!(
        app.tables_about(PERSON),
        [
            "members",
            "role_log",
            "roles_requests",
            "verification_codes",
            "verification_failures",
            "verification_met",
            "verification_people",
            "verification_requests",
            "verification_roles_due",
            "verification_second_accounts",
        ]
    );
    let others = app.tables_about(OTHER);

    app.restart_stopped().await;
    let forget = officer_presses(&format!("forget:{PERSON}"));
    app.event("INTERACTION_CREATE", forget).await;
    told(&app, "The bot keeps only their Discord ID").await;
    // Neither a restart nor the look at the member list makes them new again.
    let everyone = json!([member_json(PERSON, &[])]);
    let page = "GET /api/v10/guilds/200/members?";
    app.discord.answer((page, 200, everyone));
    let looked = app.discord.matching(page).len();
    app.clock.advance(4 * DAY);
    app.restart().await;
    app.discord.wait_for(page, looked + 1).await;
    app.restart().await;
    app.stop().await;
    assert_eq!(app.tables_about(PERSON), ["verification_met"]);
    assert_eq!(app.tables_about(OTHER), others);
    assert!(app.discord.matching(&dm_line()).is_empty());
}

/// The person left 30 days ago: their membership is free again, and so are they.
#[tokio::test]
async fn someone_who_left_is_deleted_and_can_verify_again() {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    app.event("GUILD_MEMBER_ADD", member_json(PERSON, &[]))
        .await;
    let code = services.code(&mut app, PERSON, 1).await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    told(&app, "Welcome to cseed").await;
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", true))
        .await;
    notice(&app, &["**Help request 1**"]).await;

    let gone = json!({"code": 10_007, "message": "Unknown Member"});
    app.discord.answer((PERSON_LINE, 404, gone));
    let left = json!({"guild_id": "200", "user": user(PERSON, false)});
    app.event("GUILD_MEMBER_REMOVE", left).await;
    app.stop().await;
    let before = app.tables_about(PERSON);
    for table in ["members", "role_log", "roles_left", "roles_requests"] {
        assert!(before.contains(&table.to_owned()), "{before:?}");
    }

    // The bot sees the list of members, and has been running for 31 days since they left.
    let list = "GET /api/v10/guilds/200/members?";
    app.discord
        .answer((list, 200, json!([member_json(100, &[])])));
    app.sql("DELETE FROM roles_state WHERE name = 'server-checked'");
    app.restart_stopped().await;
    app.saved("SELECT 1 FROM roles_state WHERE name = 'server-list-seen'")
        .await;
    app.stop().await;
    app.sql(&format!(
        "UPDATE roles_left SET left_at = left_at - {}",
        31 * DAY
    ));
    app.restart_stopped().await;
    until(|| app.logs().contains("someone who left 30 days ago")).await;
    // The question to officers is closed, at this start or the next.
    app.restart().await;
    let edits = "PATCH /api/v10/channels/300/messages/500";
    let edit = app.discord.wait_for(edits, 1).await;
    assert!(edit.body.contains("was taken out"), "{}", edit.body);
    app.stop().await;
    assert_eq!(app.tables_about(PERSON), ["verification_met"]);

    // Another account verifies with the same membership, and the person with another one.
    app.restart_stopped().await;
    let welcomes = |app: &TestApp| {
        let answers = app.discord.matching(ANSWER_LINE);
        let is_welcome = |answer: &&Request| answer.body.contains("Welcome to cseed");
        answers.iter().filter(is_welcome).count()
    };
    let code = services.code(&mut app, OTHER, 2).await;
    app.event("INTERACTION_CREATE", by(OTHER, form("code", &code)))
        .await;
    until(|| welcomes(&app) == 2).await;
    app.discord
        .answer((PERSON_LINE, 200, member_json(PERSON, &[])));
    app.event("GUILD_MEMBER_ADD", member_json(PERSON, &[]))
        .await;
    services.membership(json!("m-2"));
    let code = services.code(&mut app, PERSON, 3).await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    until(|| welcomes(&app) == 3).await;
    app.stop().await;
    let after = app.tables_about(PERSON);
    assert!(after.contains(&"members".to_owned()), "{after:?}");
    assert!(!after.contains(&"roles_left".to_owned()), "{after:?}");
}

#[tokio::test]
async fn practice_mode_with_both_features_changes_nothing_outside() {
    let services = Services::start().await;
    let builder = json!({"roles": [{"discordId": PERSON.to_string(), "kind": "builder"}]});
    services.dashboard.answer(("launchpad-roles", 200, builder));
    let mut setup = services.setup();
    setup.practice_mode = true;
    let everyone = json!([member_json(PERSON, &[])]);
    let page = "GET /api/v10/guilds/200/members?";
    setup.discord.insert(0, (page, 200, everyone));
    let mut app = TestApp::start(setup).await;
    until(|| app.logs().contains("would send a role change")).await;

    let button = by_officer(command_json("verification-button"));
    app.event("INTERACTION_CREATE", button).await;
    told(&app, "nothing was posted").await;
    let remind = button_json("verification:remind", true);
    app.event("INTERACTION_CREATE", remind).await;
    told(&app, "I'll remind you once").await;
    app.event("INTERACTION_CREATE", form("email", EMAIL)).await;
    ended(&app, 1).await;
    app.event("INTERACTION_CREATE", button_json("roles:help:asked", true))
        .await;
    told(&app, "Officers have your request").await;
    app.event("INTERACTION_CREATE", officer_presses("yes:1"))
        .await;
    told(&app, "no record of this message").await;
    app.clock.advance(4 * DAY);
    app.restart().await;
    until(|| app.logs().contains("would send a direct message")).await;
    app.stop().await;

    assert!(app.logs().contains("would send an email"));
    assert!(services.resend.requests().is_empty());
    let mut changes = app.discord.requests();
    changes.retain(|request| {
        let line = &request.line;
        let answers = line.contains("/interactions/") || line.contains("/webhooks/");
        !line.starts_with("GET ") && !answers && !line.ends_with("/commands")
    });
    assert!(changes.is_empty(), "{changes:#?}");
    // The dashboard only hears which settings are in use, and how the bot is doing.
    let mut posts = services.dashboard.requests();
    posts.retain(|request| !request.line.starts_with("GET "));
    let allowed = ["POST /api/bot/settings/current", "POST /api/bot/status"];
    posts.retain(|request| !allowed.contains(&request.line.as_str()));
    assert!(posts.is_empty(), "{posts:#?}");
}

/// Someone waits for a code and someone else for an officer when the bot stops.
#[tokio::test]
async fn both_features_finish_when_the_bot_stops() {
    let services = Services::start().await;
    let website = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stopping = Arc::new(Notify::new());
    let (asked, was_asked) = tokio::sync::oneshot::channel();
    let mut setup = services.setup();
    setup.urls[0].1 = format!("http://{}", website.local_addr().unwrap());
    setup.features = vec![Arc::new(TellsWhenStopping(stopping.clone()))];
    tokio::spawn(async move {
        let mut stream = local::accept(&website).await;
        stream.read_u8().await.unwrap();
        asked.send(()).unwrap();
        stopping.notified().await;
        let answer = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                      content-length: 18\r\n\r\n{\"memberId\":\"m-1\"}";
        stream.write_all(answer.as_bytes()).await.unwrap();
        // Keeps the connection open until the bot closes it.
        let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
    });
    let mut app = TestApp::start(setup).await;
    app.event("INTERACTION_CREATE", form("email", EMAIL)).await;
    within(was_asked).await.unwrap();
    let ask = by(OTHER, button_json("roles:help:asked", true));
    app.event("INTERACTION_CREATE", ask).await;
    // This fails after 20 seconds. Docker waits 30.
    app.stop().await;
    let logs = app.logs();
    assert_eq!(services.resend.matching("POST /emails").len(), 1, "{logs}");
    told(&app, "Officers have your request").await;
    assert!(!logs.contains("stopping before"), "{logs}");
    // If the background job had just taken the request, officers see it after the next start.
    app.restart_stopped().await;
    let request = ["**Help request 1**", "<@401>"];
    notice(&app, &request).await;
    app.stop().await;
    // Discord shows a message with the same nonce once, so a repeat after the start is fine.
    let mut shown = app.discord.matching(&channel_line());
    shown.retain(|sent| request.iter().all(|text| sent.body.contains(text)));
    let nonce = |sent: &Request| {
        let body: serde_json::Value = serde_json::from_str(&sent.body).unwrap();
        body["nonce"].to_string()
    };
    let nonces: std::collections::BTreeSet<String> = shown.iter().map(nonce).collect();
    assert_eq!(nonces.len(), 1, "{nonces:?}");
}

/// The website does not answer, and one person presses more often than there is room for.
#[tokio::test]
async fn others_are_answered_while_one_person_waits_for_the_website() {
    let services = Services::start().await;
    let mut app = TestApp::start(services.setup()).await;
    let code = services.code(&mut app, PERSON, 1).await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    told(&app, "Welcome to cseed").await;
    let _held = services.website.hold("/member-name").await;
    for _ in 0..20 {
        let press = button_json("verification:nickname", true);
        app.event("INTERACTION_CREATE", press).await;
    }
    services.website.wait_for("/member-name", 16).await;

    let forms = |app: &TestApp| {
        let answers = app.discord.matching("/callback");
        answers.iter().filter(|a| body(a)["type"] == 9).count()
    };
    assert_eq!(forms(&app), 0);
    let verify = button_json("verification:start", true);
    app.event("INTERACTION_CREATE", by(OTHER, verify)).await;
    until(|| forms(&app) == 1).await;
    let command = by_officer(command_json("roles-summary"));
    app.event("INTERACTION_CREATE", command).await;
    told(&app, "The last 24 hours").await;
    told(&app, "Something went wrong. Please try again").await;
    // The website still has not answered any of them.
    assert!(!was_told(&app, "I don't have a name for you"));
    assert!(!was_told(&app, "something isn't working on my side"));
}
