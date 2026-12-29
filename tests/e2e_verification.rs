//! Verification with the real bot, from a new member to their role, against local servers.

use public_server_bot::testing::{
    BOT, PERSON,
    app::{Setup, TellsWhenStopping, TestApp, channel_line, dm_line},
    http::{FakeHttp, Request},
    local,
    payloads::{button_json, command_json, form_json, member_json, role, user},
    until, within,
};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    sync::Notify,
};

const TYPED: &str = "Synthetic.Person+club@UW.edu";
const EMAIL: &str = "synthetic.person@uw.edu";
const LOOKUP: &str = "https://lookup.example.com";
const RESEND: &str = "https://api.resend.com";

const MEMBER_LINE: &str = "GET /api/v10/guilds/200/members/400";
const BOT_LINE: &str = "GET /api/v10/guilds/200/members/100";
const ROLE_LINE: &str = "PUT /api/v10/guilds/200/members/400/roles/800";
/// What the person sees in place of "the bot is thinking".
const ANSWER_LINE: &str = "PATCH /api/v10/webhooks/";

struct Services {
    website: FakeHttp,
    resend: FakeHttp,
}

impl Services {
    async fn start(member: Value) -> Self {
        Self {
            website: FakeHttp::start(vec![
                ("/member-id", 200, json!({"memberId": member})),
                ("/member-name", 200, json!({"name": "Synthetic Person"})),
            ])
            .await,
            resend: FakeHttp::start(vec![("POST /emails", 200, json!({"id": "1"}))]).await,
        }
    }

    fn setup(&self) -> Setup {
        Setup {
            settings: vec![
                ("VERIFICATION_MEMBER_ROLE_ID", "800".into()),
                ("VERIFICATION_OFFICER_ROLE_ID", "801".into()),
                ("VERIFICATION_LOOKUP_URL", LOOKUP.into()),
                ("VERIFICATION_EMAIL_FROM", "cseed <bot@example.com>".into()),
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
            ],
            urls: vec![
                (LOOKUP, self.website.url.clone()),
                (RESEND, self.resend.url.clone()),
            ],
            discord: vec![
                (ROLE_LINE, 204, Value::Null),
                ("PATCH /api/v10/guilds/200/members/400", 200, member(0)),
                (MEMBER_LINE, 200, member(0)),
                ("GET /api/v10/guilds/200/members?", 200, json!([])),
                ("GET /api/v10/guilds/200/roles", 200, roles()),
                ("GET /api/v10/users/@me", 200, user(BOT, true)),
                (BOT_LINE, 200, member_json(BOT, &[900])),
            ],
            ..Setup::default()
        }
    }
}

/// The person, who joined this many seconds after the bot first started.
fn member(after: i64) -> Value {
    let mut member = member_json(PERSON, &[]);
    // The fake clock starts at 2027-01-15T08:00:00.
    let (minutes, seconds) = (after / 60, after % 60);
    member["joined_at"] = json!(format!(
        "2027-01-15T08:{minutes:02}:{seconds:02}.000000+00:00"
    ));
    member
}

/// The Member role, and above it the bot's own, which can manage roles.
fn roles() -> Value {
    let mut own = role(900, 1 << 28);
    own["position"] = json!(5);
    json!([role(800, 0), own])
}

fn body(request: &Request) -> Value {
    serde_json::from_str(&request.body).unwrap()
}

fn form(action: &str, value: &str) -> Value {
    form_json(&format!("verification:{action}"), &[("value", value)])
}

/// The code in the email number `count`.
async fn code(resend: &FakeHttp, count: usize) -> String {
    let mail = body(&resend.wait_for("POST /emails", count).await);
    let text = mail["text"].as_str().unwrap();
    let is_code = |line: &&str| line.len() == 7 && line.replace(' ', "").parse::<u32>().is_ok();
    text.lines().find(is_code).unwrap().replace(' ', "")
}

/// The text of the answer number `count`.
async fn answer(app: &TestApp, count: usize) -> String {
    let answer = body(&app.discord.wait_for(ANSWER_LINE, count).await);
    answer["content"].as_str().unwrap().to_owned()
}

/// Only the person who pressed sees an answer in a server, and nothing the bot says can ping.
/// Forms are exempt, because Discord shows them to that person only. `answers` is who the opening
/// answers may mention.
fn assert_quiet(app: &TestApp, answers: &Value) {
    let opening = app.discord.matching("/callback");
    let opening: Vec<_> = opening
        .iter()
        .map(body)
        .filter(|r| r["type"] != 9)
        .collect();
    assert!(!opening.is_empty());
    for response in &opening {
        assert_eq!(response["data"]["flags"], 64, "{response}");
        assert_eq!(response["data"]["allowed_mentions"]["parse"], *answers);
    }
    for (line, parse) in [
        (ANSWER_LINE, answers),
        ("POST /api/v10/channels", &json!([])),
    ] {
        for message in app.discord.matching(line).iter().map(body) {
            assert_eq!(message["allowed_mentions"]["parse"], *parse, "{message}");
        }
    }
}

#[tokio::test]
async fn a_member_who_comes_back_gets_the_role_without_a_code() {
    let services = Services::start(Value::Null).await;
    let link = json!({"discordId": PERSON.to_string(), "memberId": "m-1"});
    let known = json!({"links": [link]});
    services.website.answer(("/account-members", 200, known));
    let mut app = TestApp::start(services.setup()).await;
    until(|| app.logs().contains("a round of verification has ended")).await;
    app.clock.advance(30);
    app.discord.answer((MEMBER_LINE, 200, member(30)));
    app.event("GUILD_MEMBER_ADD", member(30)).await;
    // The next round is at the next start.
    app.restart().await;
    app.discord.wait_for(ROLE_LINE, 1).await;
    app.saved("SELECT 1 FROM members WHERE membership_id = 'm-1'")
        .await;
    until(|| {
        app.logs()
            .matches("a round of verification has ended")
            .count()
            >= 2
    })
    .await;
    assert!(app.discord.matching(&dm_line()).is_empty());
}

#[tokio::test]
async fn a_new_member_is_invited_and_verifies_across_restarts() {
    let services = Services::start(json!("m-1")).await;
    let mut app = TestApp::start(services.setup()).await;
    let commands = app.discord.wait_for("/guilds/200/commands", 1).await;
    assert!(commands.body.contains("verification-button"));
    // The first round has to end first: it records who was here before the bot. It could also start
    // to send the invitation, and the bot does not try again after a stop in the middle of that.
    until(|| app.logs().contains("a round of verification has ended")).await;

    app.clock.advance(30);
    app.discord.answer((MEMBER_LINE, 200, member(30)));
    app.event("GUILD_MEMBER_ADD", member(30)).await;
    // The next round is at the next start.
    app.restart().await;
    let invitation = body(&app.discord.wait_for(&dm_line(), 1).await);
    assert!(
        invitation["content"]
            .as_str()
            .unwrap()
            .contains("**Verify**")
    );

    app.event(
        "INTERACTION_CREATE",
        button_json("verification:start", false),
    )
    .await;
    let opened = body(&app.discord.wait_for("/callback", 1).await);
    assert_eq!(opened["type"], 9);
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    let code = code(&services.resend, 1).await;
    let mail = body(&services.resend.requests()[0]);
    assert_eq!(mail["to"], json!([EMAIL]));
    assert_eq!(
        body(&services.website.matching("/member-id")[0]),
        json!({"email": EMAIL})
    );

    app.restart().await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    app.discord.wait_for(ROLE_LINE, 1).await;
    assert!(answer(&app, 2).await.contains("Welcome to cseed"));

    app.event(
        "INTERACTION_CREATE",
        button_json("verification:nickname", true),
    )
    .await;
    let named = app
        .discord
        .wait_for("PATCH /api/v10/guilds/200/members/400", 1)
        .await;
    assert_eq!(body(&named), json!({"nick": "Synthetic Person"}));

    // Using the code again changes nothing, and a restart repeats nothing.
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    assert!(answer(&app, 4).await.contains("already verified"));
    app.restart().await;
    app.discord.wait_for("/members?", 4).await;
    app.stop().await;
    assert_eq!(app.discord.matching(ROLE_LINE).len(), 1);
    assert_eq!(app.discord.matching(&dm_line()).len(), 1);
    assert_eq!(services.resend.requests().len(), 1);
    // Its secret is not set.
    assert!(services.website.matching("/links").is_empty());
    assert_quiet(&app, &json!([]));
    app.assert_private(&[EMAIL, TYPED, "synthetic.person", &code]);
    assert!(app.history_reads().is_empty());
}

/// Someone who verified before the website had this list is sent at the next start.
#[tokio::test]
async fn the_website_learns_the_account_of_a_member() {
    let services = Services::start(json!("m-1")).await;
    services
        .website
        .answer(("/links", 200, json!({"ok": true})));
    let mut setup = services.setup();
    setup
        .secrets
        .push(("VERIFICATION_LINK_TOKEN_FILE", "synthetic-link-token"));
    let mut app = TestApp::start(setup).await;
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    let code = code(&services.resend, 1).await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    app.discord.wait_for(ROLE_LINE, 1).await;
    app.discord
        .answer(("GET /api/v10/guilds/200/members?", 200, json!([member(0)])));
    app.restart().await;
    let sent = services.website.wait_for("/links", 1).await;
    app.stop().await;
    let link = json!({"memberId": "m-1", "discordId": "400", "username": "user-400"});
    assert_eq!(body(&sent), json!({"links": [link]}));
    assert!(sent.headers.contains("bearer synthetic-link-token"));
    for lookup in services.website.matching("/member-id") {
        assert!(lookup.headers.contains("bearer synthetic-lookup-token"));
    }
    app.assert_private(&[EMAIL, TYPED, "user-400", &code]);
}

/// Waits until this many requests for a code have ended, with their lookup and email.
async fn ended(app: &TestApp, count: usize) {
    let line = "a request for a code has ended";
    until(|| app.logs().matches(line).count() >= count).await;
}

/// Runs one request and one wrong code, and returns everything the person saw.
async fn seen(member: Value) -> (Vec<Value>, Services) {
    let services = Services::start(member).await;
    let mut app = TestApp::start(services.setup()).await;
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    answer(&app, 1).await;
    ended(&app, 1).await;
    app.restart().await;
    app.event("INTERACTION_CREATE", form("code", "no code"))
        .await;
    answer(&app, 2).await;
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    answer(&app, 3).await;
    ended(&app, 2).await;
    app.stop().await;
    app.assert_private(&[EMAIL, TYPED]);
    let mut requests = app.discord.matching("/callback");
    requests.extend(app.discord.matching(ANSWER_LINE));
    (requests.iter().map(body).collect(), services)
}

#[tokio::test]
async fn known_and_unknown_addresses_look_the_same() {
    let (known, services) = seen(json!("m-1")).await;
    assert_eq!(services.resend.requests().len(), 2);
    let (unknown, services) = seen(Value::Null).await;
    assert!(services.resend.requests().is_empty());
    assert_eq!(known.len(), 6);
    assert_eq!(known, unknown);
}

#[tokio::test]
async fn each_failing_service_leaves_the_bot_running() {
    let services = Services::start(json!("m-1")).await;
    let mut app = TestApp::start(services.setup()).await;
    // Refusals, because the bot waits before it repeats a request that may still work.
    services
        .website
        .answer(("/member-id", 401, json!({"error": EMAIL})));
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    assert!(answer(&app, 2).await.starts_with("Sorry"));
    ended(&app, 1).await;
    // That one counts too, so the next has to wait a minute.
    app.clock.advance(61);

    services
        .website
        .answer(("/member-id", 200, json!({"memberId": "m-1"})));
    services
        .resend
        .answer(("POST /emails", 422, json!({"message": EMAIL})));
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    code(&services.resend, 1).await;
    ended(&app, 2).await;
    app.restart().await;

    services
        .resend
        .answer(("POST /emails", 200, json!({"id": "1"})));
    // Long enough after the refusal.
    app.clock.advance(5 * 60);
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    let code = code(&services.resend, 2).await;
    app.discord
        .answer((ROLE_LINE, 403, json!({"code": 50_013, "message": EMAIL})));
    ended(&app, 3).await;
    app.restart().await;
    app.event("INTERACTION_CREATE", form("code", &code)).await;
    assert!(answer(&app, 5).await.contains("a little while"));

    // The next start tries the role again.
    app.discord.answer((ROLE_LINE, 204, Value::Null));
    app.restart().await;
    app.discord.wait_for(ROLE_LINE, 2).await;
    app.stop().await;
    assert!(app.logs().contains("refused the bot's token"));
    app.assert_private(&[EMAIL, TYPED, &code]);
}

#[tokio::test]
async fn an_officer_posts_the_button() {
    let services = Services::start(Value::Null).await;
    let mut app = TestApp::start(services.setup()).await;
    app.event("INTERACTION_CREATE", command_json("verification-button"))
        .await;
    assert!(answer(&app, 1).await.contains("Only officers"));
    let mut press = command_json("verification-button");
    press["member"]["roles"] = json!(["801"]);
    app.event("INTERACTION_CREATE", press).await;
    let posted = body(&app.discord.wait_for(&channel_line(), 1).await);
    assert_eq!(
        posted["components"][0]["components"][0]["custom_id"],
        "verification:start"
    );
    app.stop().await;
    assert_eq!(app.discord.matching(&channel_line()).len(), 1);
    // An answer to an officer's command, which only they see.
    assert_quiet(&app, &json!(["users"]));
}

#[tokio::test]
async fn practice_mode_sends_no_email() {
    let services = Services::start(json!("m-1")).await;
    let mut app = TestApp::start(Setup {
        practice_mode: true,
        ..services.setup()
    })
    .await;
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    ended(&app, 1).await;
    app.stop().await;
    assert!(app.logs().contains("would send an email"));
    assert!(services.resend.requests().is_empty());
    app.assert_private(&[EMAIL, TYPED]);
}

/// The website accepts connections and never answers. If those requests kept the bot's places for
/// button presses, the form below would come only once they end, which is later than any wait here.
#[tokio::test]
async fn a_hanging_lookup_does_not_stop_the_buttons() {
    let services = Services::start(json!("m-1")).await;
    let hanging = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", hanging.local_addr().unwrap());
    tokio::spawn(async move {
        let mut open = Vec::new();
        loop {
            open.push(hanging.accept().await.unwrap());
        }
    });
    let mut setup = services.setup();
    setup.urls[0].1 = url;
    let anyone = ("GET /api/v10/guilds/200/members/", 200, member(0));
    setup.discord.push(anyone);
    let mut app = TestApp::start(setup).await;
    for n in 0..16_u64 {
        let mut press = form("email", &format!("person{n}@uw.edu"));
        press["member"]["user"] = user(5000 + n, false);
        app.event("INTERACTION_CREATE", press).await;
    }
    app.discord.wait_for(ANSWER_LINE, 16).await;
    app.event(
        "INTERACTION_CREATE",
        button_json("verification:start", true),
    )
    .await;
    let press = app.discord.wait_for("/callback", 17).await;
    assert_eq!(body(&press)["type"], 9);
}

/// The person was told that a code is on its way, so a restart must not lose it.
#[tokio::test]
async fn a_request_that_is_under_way_ends_before_the_bot_stops() {
    let services = Services::start(json!("m-1")).await;
    let website = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stopping = Arc::new(Notify::new());
    let (asked, was_asked) = tokio::sync::oneshot::channel();
    let mut setup = services.setup();
    setup.urls[0].1 = format!("http://{}", website.local_addr().unwrap());
    setup.features = vec![Arc::new(TellsWhenStopping(stopping.clone()))];
    // The website answers only once the bot is stopping.
    tokio::spawn(async move {
        let mut stream = local::accept(&website).await;
        stream.read_u8().await.unwrap();
        asked.send(()).unwrap();
        stopping.notified().await;
        let body = r#"{"memberId":"m-1"}"#;
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(answer.as_bytes()).await.unwrap();
        // Keeps the connection open until the bot closes it.
        let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
    });
    let mut app = TestApp::start(setup).await;
    app.event("INTERACTION_CREATE", form("email", TYPED)).await;
    within(was_asked).await.unwrap();
    app.stop().await;
    assert_eq!(services.resend.matching("POST /emails").len(), 1);
    app.assert_private(&[EMAIL, TYPED]);
}
