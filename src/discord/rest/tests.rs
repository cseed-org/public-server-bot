//! Requests end in time. Unlike in other tests, the library's own limiter is on, as in production.

use super::*;
use crate::testing::{
    BOT, CHANNEL, GUILD, PERSON, TOKEN,
    http::{self, FakeHttp},
    payloads::{button, channel, member_json, role, user},
    within,
};
use tokio::{io::AsyncWriteExt as _, net::TcpListener};

const MEMBER: &str = "GET /api/v10/guilds/200/members/400";
/// Too long for any test to wait for.
const HOUR: &str = "3600";

/// The status line and headers of an answer, and its body.
type Answer = (String, String);

/// A Discord that also sends headers, and can stop in the middle of an answer.
struct Discord {
    host: String,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Discord {
    /// `answer` gets the request line and how often the same request came before.
    async fn start(answer: impl Fn(&str, usize) -> Answer + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let (seen, answer) = (lines.clone(), Arc::new(answer));
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (seen, answer) = (seen.clone(), answer.clone());
                tokio::spawn(async move {
                    // Keeps the connection open, so an answer that is too short never ends.
                    while let Some(request) = http::read(&mut stream).await {
                        let before = count(&seen, &request.line);
                        seen.lock().unwrap().push(request.line.clone());
                        let (head, body) = answer(&request.line, before);
                        let answer = format!("HTTP/1.1 {head}\r\n\r\n{body}");
                        let _ = stream.write_all(answer.as_bytes()).await;
                    }
                });
            }
        });
        Self { host, lines }
    }

    fn count(&self, line: &str) -> usize {
        count(&self.lines, line)
    }

    fn rest(&self) -> Rest {
        let mut rest = Rest::new(
            &TOKEN.into(),
            Id::new(GUILD),
            Some(Id::new(CHANNEL)),
            Some(&self.host),
        );
        let builder = client_builder(&TOKEN.into());
        rest.client = builder.proxy(self.host.clone(), true).build();
        rest
    }
}

fn count(lines: &Mutex<Vec<String>>, line: &str) -> usize {
    let lines = lines.lock().unwrap();
    lines.iter().filter(|seen| *seen == line).count()
}

/// `headers` are whole lines, each with its line break before it.
fn answer(status: u16, headers: &str, body: &Value) -> Answer {
    let body = body.to_string();
    let length = body.len();
    let head = format!("{status} Synthetic\r\ncontent-length: {length}{headers}");
    (head, body)
}

/// An answer that breaks off.
fn half(status: u16) -> Answer {
    let head = format!("{status} Synthetic\r\ncontent-length: 1000");
    (head, "{".into())
}

fn bucket(remaining: u16, reset_after: &str) -> String {
    format!(
        "\r\nx-ratelimit-scope: user\r\nx-ratelimit-bucket: synthetic\r\nx-ratelimit-limit: 5\
         \r\nx-ratelimit-remaining: {remaining}\r\nx-ratelimit-reset-after: {reset_after}"
    )
}

fn found() -> Value {
    member_json(PERSON, &[])
}

fn note() -> Outgoing {
    Outgoing {
        text: "synthetic".into(),
        components: vec![],
    }
}

#[tokio::test]
async fn a_429_that_does_not_say_how_long_to_wait_is_not_repeated_at_once() {
    for headers in [
        String::new(),
        format!("\r\nretry-after: {HOUR}"),
        format!("\r\nretry-after: {HOUR}\r\nx-ratelimit-global: true\r\nx-ratelimit-scope: global"),
        // Without the bucket.
        "\r\nx-ratelimit-scope: shared".into(),
        bucket(0, "soon"),
        bucket(0, "0"),
    ] {
        let limits = headers.clone();
        let discord = Discord::start(move |line, before| match (line, before) {
            (MEMBER, 0..100) => answer(429, &limits, &json!({})),
            (MEMBER, _) => answer(200, "", &found()),
            _ => answer(200, "", &json!([])),
        })
        .await;
        let rest = discord.rest();
        let fetched = within(rest.fetch(Id::new(PERSON))).await;
        assert_eq!(fetched.unwrap_err(), NOT_SENT, "{headers}");
        // One, unless this computer is so slow that the pause passes by itself.
        let sent = discord.count(MEMBER);
        assert!(sent < 5, "{sent} requests: {headers}");
        // Neither this route nor another one is blocked afterwards.
        assert_eq!(within(rest.roles()).await, Ok(vec![]), "{headers}");
        let again = within(rest.fetch(Id::new(PERSON))).await;
        assert_eq!(again.unwrap_err(), NOT_SENT, "{headers}");
        assert!(discord.count(MEMBER) > sent, "{headers}");
    }
}

#[tokio::test]
async fn a_short_wait_that_discord_asks_for_is_waited_out() {
    let discord = Discord::start(|_, before| match before {
        0 => answer(429, &bucket(0, "0.6"), &json!({})),
        _ => answer(200, "", &found()),
    })
    .await;
    let fetched = within(discord.rest().fetch(Id::new(PERSON))).await;
    assert!(fetched.unwrap().is_some());
    assert_eq!(discord.count(MEMBER), 2);
}

#[tokio::test]
async fn a_long_wait_that_discord_asks_for_is_given_up() {
    let discord = Discord::start(|line, _| match line {
        MEMBER => answer(200, &bucket(0, HOUR), &found()),
        _ => answer(429, &bucket(0, HOUR), &json!({})),
    })
    .await;
    let mut rest = discord.rest();
    // The first answer uses the limit up, so the next request has to wait before it is sent.
    assert!(within(rest.fetch(Id::new(PERSON))).await.is_ok());
    rest.time_limit = Duration::from_millis(300);
    for _ in 0..2 {
        let fetched = within(rest.fetch(Id::new(PERSON))).await;
        assert_eq!(fetched.unwrap_err(), NOT_SENT);
    }
    assert_eq!(discord.count(MEMBER), 1);
    // This one has to wait after it was sent. The library does not say that a 429 came.
    let posted = within(rest.notify(&note(), None)).await;
    assert_eq!(posted, Err(TOO_SLOW));
}

#[tokio::test]
async fn other_requests_go_on_while_one_waits() {
    let discord = Discord::start(|line, _| match line {
        MEMBER => answer(429, &bucket(0, HOUR), &json!({})),
        _ => answer(200, "", &json!([])),
    })
    .await;
    let rest = discord.rest();
    let waits = rest.fetch(Id::new(PERSON));
    let others = async {
        crate::testing::until(|| discord.count(MEMBER) == 1).await;
        for _ in 0..3 {
            assert_eq!(rest.roles().await, Ok(vec![]));
        }
    };
    tokio::select! {
        _ = waits => panic!("it did not wait"),
        () = within(others) => {}
    }
    assert_eq!(discord.count(MEMBER), 1);
}

/// Discord may have done what it was asked, so this must never look like a refusal.
#[tokio::test]
async fn an_answer_that_breaks_off_leaves_it_open_what_happened() {
    for status in [200, 403] {
        let discord = Discord::start(move |_, _| half(status)).await;
        let mut rest = discord.rest();
        rest.time_limit = Duration::from_millis(300);
        let fetched = within(rest.fetch(Id::new(PERSON))).await;
        assert_eq!(fetched.unwrap_err(), TOO_SLOW, "{status}");
        let posted = within(rest.notify(&note(), None)).await;
        assert_eq!(posted, Err(TOO_SLOW), "{status}");
    }
    let discord = Discord::start(|_, _| half(403)).await;
    let mut rest = discord.rest();
    rest.time_limit = Duration::from_millis(300);
    let change = RoleChange {
        member: Id::new(PERSON),
        role: Id::new(800),
        action: RoleAction::Remove,
        reason: "synthetic",
    };
    let changed = within(rest.change(change, &AtomicBool::new(false))).await;
    assert_eq!(changed, Err(TOO_SLOW));
}

#[tokio::test]
async fn a_direct_message_is_certainly_not_sent_after_only_429s() {
    const OPEN: &str = "POST /api/v10/users/@me/channels";
    const MESSAGE: &str = "POST /api/v10/channels/301/messages";
    let opened = || answer(200, "", &json!({"id": "301", "type": 1}));
    let limited = || answer(429, "", &json!({}));
    for (stage, expected) in [NOT_SENT, NOT_SENT, NOT_SENT, TOO_SLOW]
        .into_iter()
        .enumerate()
    {
        let discord = Discord::start(move |line, _| match (line, stage) {
            (OPEN, 0) => limited(),
            (OPEN, 1) => half(200),
            (OPEN, _) => opened(),
            (_, 2) => limited(),
            _ => half(200),
        })
        .await;
        let mut rest = discord.rest();
        if matches!(stage, 1 | 3) {
            rest.time_limit = Duration::from_secs(1);
        }
        let sent = within(rest.send(Id::new(PERSON), &note())).await;
        assert_eq!(sent, Err(expected), "stage {stage}");
        assert_eq!(discord.count(MESSAGE) > 0, stage >= 2, "stage {stage}");
    }
}

/// The settings tell this fault of the bot from a wrong setting by comparing the reason.
#[tokio::test]
async fn a_bot_outside_the_server_is_not_a_wrong_channel() {
    let gone = json!({"code": 10_007, "message": "synthetic"});
    let discord = FakeHttp::start(vec![
        ("/channels/300", 200, channel(CHANNEL, &[])),
        ("/guilds/200/roles", 200, json!([role(GUILD, 0)])),
        ("/users/@me", 200, user(BOT, true)),
        ("/guilds/200/members/100", 404, gone),
    ])
    .await;
    let rest = Rest::new(&TOKEN.into(), Id::new(GUILD), None, Some(&discord.host));
    let checked = rest.check_access(Id::new(CHANNEL)).await;
    assert_eq!(checked, Err(NOT_IN_SERVER));
}

#[tokio::test]
async fn a_late_or_dismissed_answer_says_so() {
    const LATE: SendError = SendError::Refused("Discord stopped waiting for this answer");
    const GONE: SendError = SendError::Refused("the message to change is gone");
    const EXPIRED: SendError = SendError::Refused("Discord no longer accepts this answer");
    for (status, code, expected) in [
        (404, 10_062, LATE),
        (404, 10_008, GONE),
        (404, 10_015, EXPIRED),
        (401, 50_027, EXPIRED),
    ] {
        let discord = Discord::start(move |_, _| {
            answer(status, "", &json!({"code": code, "message": "synthetic"}))
        })
        .await;
        let rest = discord.rest();
        let press = button("verification:start", true);
        let response = InteractionResponse {
            kind: InteractionResponseType::Modal,
            data: None,
        };
        let first = within(InteractionReplies::respond(&rest, &press, &response)).await;
        assert_eq!(first, Err(expected), "{code}");
        let edit = within(InteractionReplies::edit(&rest, &press, &note())).await;
        assert_eq!(edit, Err(expected), "{code}");
    }
}

#[tokio::test]
async fn a_token_that_fails_right_after_the_first_response_is_no_dismissed_message() {
    let discord = Discord::start(|line, _| {
        if line.starts_with("PATCH") {
            answer(401, "", &json!({"code": 50_027, "message": "synthetic"}))
        } else {
            answer(200, "", &found())
        }
    })
    .await;
    let rest = discord.rest();
    let press = button("verification:start", true);
    let response = InteractionResponse {
        kind: InteractionResponseType::Modal,
        data: None,
    };
    let first = within(InteractionReplies::respond(&rest, &press, &response)).await;
    assert_eq!(first, Ok(()));
    let edit = within(InteractionReplies::edit(&rest, &press, &note())).await;
    let expired = SendError::Refused("Discord no longer accepts this answer");
    assert_eq!(edit, Err(expired));
    // The bot's own token still counts as good.
    let member = within(rest.fetch(Id::new(PERSON))).await;
    assert!(member.is_ok(), "{member:?}");
}
