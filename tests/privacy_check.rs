use public_server_bot::{
    privacy_check::{self, Check, Report, Tally},
    testing::{
        BOT, CHANNEL, GUILD, Logs, TOKEN,
        gateway::FakeGateway,
        http::FakeHttp,
        payloads::{application, message, user},
    },
};
use serde_json::{Value, json};
use std::future::pending;
use std::{collections::HashMap, io::Write as _};
use tokio::sync::Notify;
use tracing::Level;
use twilight_model::id::Id;

const PRIVATE: &str = "private-words";

fn check(server: &FakeGateway, http: &FakeHttp) -> Check {
    Check {
        token: TOKEN.into(),
        guild: Id::new(GUILD),
        channel: Id::new(CHANNEL),
        gateway_url: Some(server.url.clone()),
        http_host: Some(http.host.clone()),
    }
}

fn with(mut message: Value, id: u64, changes: &[(&str, Value)]) -> Value {
    message["id"] = json!(id.to_string());
    for (field, value) in changes {
        message[*field] = value.clone();
    }
    message
}

/// Runs the check with these live messages and this history, and returns the report.
async fn report(live: &[Value], history: &[Value]) -> Report {
    let (logs, _guard) = Logs::collect(Level::DEBUG);
    let server = FakeGateway::start().await;
    let http = FakeHttp::start(vec![
        ("/applications/@me", 200, application(1 << 19)),
        ("/channels/300/messages?limit=10", 200, json!(history)),
    ])
    .await;
    let check = check(&server, &http);
    let all_read = Notify::new();
    let discord = async {
        let (mut connection, identify) = server.accept_ready().await;
        // GUILDS and GUILD_MESSAGES, without MESSAGE_CONTENT.
        assert_eq!(identify["d"]["intents"], 1 | 1 << 9);
        for (sequence, event) in (2..).zip(live) {
            let event = event.clone();
            connection.dispatch(sequence, "MESSAGE_CREATE", event).await;
        }
        connection.synced(1 + live.len() as u64).await;
        all_read.notify_one();
        connection.closed().await
    };
    let (report, closed) = tokio::join!(privacy_check::run(&check, all_read.notified()), discord);
    assert_eq!(closed, Some(1000));
    let report = report.unwrap();
    let text = format!("{report} {}", logs.text());
    assert!(!text.contains(PRIVATE), "{text}");
    report
}

#[tokio::test]
async fn hidden_text_is_proven_by_the_history() {
    let mention = format!("<@{BOT}> {PRIVATE}");
    let live = [
        with(message("", &[]), 1, &[]),
        with(message(&mention, &[BOT]), 2, &[]),
        with(message(PRIVATE, &[]), 3, &[("channel_id", json!("301"))]),
        with(message(PRIVATE, &[]), 4, &[("author", user(BOT, true))]),
        with(message("", &[]), 5, &[]),
    ];
    let history = [
        with(message(PRIVATE, &[]), 1, &[]),
        with(message(&mention, &[BOT]), 2, &[]),
        // Not seen live, so it is not compared.
        with(message(PRIVATE, &[]), 6, &[]),
        // Without content, so it proves nothing.
        with(message("", &[]), 5, &[]),
    ];
    let report = report(&live, &history).await;
    let tally = |messages, received| Tally { messages, received };
    assert_eq!(
        report,
        Report {
            setting_on: true,
            unreadable: 0,
            compared: 2,
            history: 1,
            live: tally(1, 0),
            nested: tally(0, 0),
        }
    );
    let text = report.to_string();
    for line in [
        "history_content_received: yes",
        "live_content_received: no",
        "nested_content_received: unknown",
        "conclusive: true",
    ] {
        assert!(text.contains(line), "{text}");
    }
    let off = Report {
        setting_on: false,
        ..report
    };
    assert!(off.to_string().ends_with("conclusive: false"));
}

#[tokio::test]
async fn text_that_arrives_live_is_reported() {
    let seen = [with(message(PRIVATE, &[]), 1, &[])];
    let text = report(&seen, &seen).await.to_string();
    assert!(text.contains("\nlive_content_received: yes"), "{text}");
    assert!(text.ends_with("conclusive: true"), "{text}");

    // Also when the history no longer reaches it, next to a message whose text was hidden.
    let hidden = with(message("", &[]), 2, &[]);
    let past = with(message(PRIVATE, &[]), 2, &[]);
    let text = report(&[seen[0].clone(), hidden], &[past])
        .await
        .to_string();
    assert!(text.contains("\nlive_content_received: yes"), "{text}");
}

#[tokio::test]
async fn without_proof_that_text_exists_the_check_is_inconclusive() {
    let empty = with(message("", &[]), 1, &[]);
    // Someone joined.
    let notice = with(message("", &[]), 1, &[("type", json!(7))]);
    let filled = with(message(PRIVATE, &[]), 1, &[]);
    for (live, history) in [
        (vec![], vec![filled.clone()]),
        (vec![empty.clone()], vec![]),
        (vec![empty.clone()], vec![empty]),
        (vec![notice.clone()], vec![notice.clone()]),
        // Even if the history held text for it.
        (vec![notice], vec![filled]),
    ] {
        let text = report(&live, &history).await.to_string();
        assert!(text.contains("\nlive_content_received: unknown"), "{text}");
        assert!(text.ends_with("conclusive: false"), "{text}");
    }
}

#[tokio::test]
async fn text_nested_in_a_mention_is_reported() {
    let original = with(message(PRIVATE, &[]), 1, &[]);
    let hidden = with(message("", &[]), 1, &[]);
    let own = with(original.clone(), 1, &[("author", user(BOT, true))]);
    let reply = |nested: Value| {
        let changes = [
            ("type", json!(19)),
            (
                "message_reference",
                json!({"message_id": "1", "channel_id": "300"}),
            ),
            ("referenced_message", nested),
        ];
        with(message(&format!("<@{BOT}>"), &[BOT]), 2, &changes)
    };
    let snapshot = json!([{"message": message(PRIVATE, &[])}]);
    let forward = with(reply(Value::Null), 2, &[("message_snapshots", snapshot)]);
    let history = std::slice::from_ref(&original);
    for (live, verdict) in [
        (reply(original.clone()), "yes"),
        (forward, "yes"),
        (reply(hidden), "no"),
        (reply(Value::Null), "no"),
        // The bot may always read its own messages.
        (reply(own), "unknown"),
    ] {
        let text = report(&[live], history).await.to_string();
        let line = format!("\nnested_content_received: {verdict}\n");
        assert!(text.contains(&line), "{verdict}: {text}");
    }
}

#[tokio::test]
async fn failures_are_reported() {
    let server = FakeGateway::start().await;
    let error = privacy_check::run(&check(&server, &FakeHttp::start(vec![]).await), pending())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("application could not be fetched")
    );

    let http = FakeHttp::start(vec![("/applications/@me", 200, application(0))]).await;
    let check = check(&server, &http);
    let refuse = async {
        let (mut connection, _) = server.accept().await;
        connection.close(4004).await;
        connection
    };
    let (result, _connection) = tokio::join!(privacy_check::run(&check, pending()), refuse);
    assert!(result.unwrap_err().to_string().contains("refused"));
}

#[tokio::test]
async fn refuses_to_run_without_a_confirmed_test_server() {
    let mut token = tempfile::NamedTempFile::new().unwrap();
    token.write_all(TOKEN.as_bytes()).unwrap();
    let settings = |extra: &[(&str, &str)]| {
        let mut settings: HashMap<String, String> = [
            ("DISCORD_TOKEN_FILE", token.path().to_str().unwrap()),
            ("PRIVACY_CHECK_TEST_SERVER", "yes"),
            ("PRIVACY_CHECK_GUILD_ID", "200"),
            ("PRIVACY_CHECK_CHANNEL_ID", "300"),
        ]
        .iter()
        .chain(extra)
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
        settings.retain(|_, value| !value.is_empty());
        move |name: &str| settings.get(name).cloned()
    };
    let check = Check::load(&settings(&[])).unwrap();
    assert_eq!(check.guild.get(), GUILD);
    assert!(check.gateway_url.is_none() && check.http_host.is_none());

    for (extra, name) in [
        (
            ("PRIVACY_CHECK_TEST_SERVER", ""),
            "PRIVACY_CHECK_TEST_SERVER",
        ),
        (("DISCORD_GUILD_ID", "200"), "PRIVACY_CHECK_GUILD_ID"),
        (
            ("PRIVACY_CHECK_CHANNEL_ID", "x"),
            "PRIVACY_CHECK_CHANNEL_ID",
        ),
    ] {
        let error = Check::load(&settings(&[extra])).unwrap_err().to_string();
        assert!(error.contains(name), "{error}");
    }
    let code = privacy_check::main(&settings(&[("PRIVACY_CHECK_TEST_SERVER", "")])).await;
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::from(2))
    );
}

#[tokio::test]
async fn text_nested_in_any_other_message_counts_as_received() {
    let original = with(message(PRIVATE, &[]), 1, &[]);
    let own = with(original.clone(), 1, &[("author", user(BOT, true))]);
    let to_bot = with(message(PRIVATE, &[BOT]), 1, &[]);
    let reply = |text: &str, nested: &Value| {
        let changes = [
            ("type", json!(19)),
            (
                "message_reference",
                json!({"message_id": "1", "channel_id": "300"}),
            ),
            ("referenced_message", nested.clone()),
        ];
        with(message(text, &[]), 2, &changes)
    };
    let forward = |nested: Value| {
        let snapshots = json!([{"message": nested}]);
        with(message("", &[]), 2, &[("message_snapshots", snapshots)])
    };
    let empty = message("", &[]);
    for (live, past, verdict) in [
        (reply("", &original), reply(PRIVATE, &original), "yes"),
        (forward(original.clone()), forward(original.clone()), "yes"),
        (reply("", &empty), reply(PRIVATE, &original), "no"),
        (forward(empty.clone()), forward(original.clone()), "no"),
        // The bot may always read its own messages, and those that mention it.
        (reply("", &own), reply(PRIVATE, &own), "no"),
        (reply("", &to_bot), reply(PRIVATE, &to_bot), "no"),
        (forward(to_bot.clone()), reply(PRIVATE, &empty), "no"),
    ] {
        let text = report(&[live], &[past]).await.to_string();
        let line = format!("\nlive_content_received: {verdict}\n");
        assert!(text.contains(&line), "{verdict}: {text}");
        assert!(text.ends_with("conclusive: true"), "{text}");
    }
}

/// Discord does not hide stickers.
#[tokio::test]
async fn stickers_prove_nothing() {
    let sticker = json!([{"id": "9", "name": "synthetic", "format_type": 1}]);
    let with_sticker = |text| with(message(text, &[]), 1, &[("sticker_items", sticker.clone())]);
    let hidden = report(&[with_sticker("")], &[with_sticker(PRIVATE)]).await;
    let text = hidden.to_string();
    assert!(text.contains("\nlive_content_received: no"), "{text}");
    let alone = report(&[with_sticker("")], &[with_sticker("")]).await;
    assert!(alone.to_string().ends_with("conclusive: false"));
}

#[tokio::test]
async fn the_history_is_unknown_without_a_message_seen_both_ways() {
    let empty = with(message("", &[]), 1, &[]);
    let nothing = report(std::slice::from_ref(&empty), &[]).await.to_string();
    assert!(
        nothing.contains("\nhistory_content_received: unknown"),
        "{nothing}"
    );
    let same = std::slice::from_ref(&empty);
    let text = report(same, same).await.to_string();
    assert!(text.contains("\nhistory_content_received: no"), "{text}");
}

/// An ordinary message whose text was hidden, live and in the history. Alone, it proves a "no".
fn hidden() -> (Value, Value) {
    let live = with(message("", &[]), 9, &[]);
    (live, with(message(PRIVATE, &[]), 9, &[]))
}

#[tokio::test]
async fn an_unreadable_event_makes_a_no_inconclusive() {
    let (live, past) = hidden();
    let unreadable = json!({"content": PRIVATE});
    let text = report(&[live, unreadable.clone()], &[past])
        .await
        .to_string();
    assert!(text.contains("\nunreadable_live_events: 1\n"), "{text}");
    assert!(text.ends_with("conclusive: false"), "{text}");

    // Text that arrived is still proof.
    let seen = with(message(PRIVATE, &[]), 1, &[]);
    let text = report(&[seen, unreadable], &[]).await.to_string();
    assert!(text.contains("\nlive_content_received: yes"), "{text}");
    assert!(text.ends_with("conclusive: true"), "{text}");
}

#[tokio::test]
async fn unusual_ways_for_text_to_arrive_are_noticed() {
    let (live, past) = hidden();
    let snapshots = json!([{"message": message(PRIVATE, &[])}]);
    let forward = with(message("", &[]), 1, &[("message_snapshots", snapshots)]);
    let reference = json!({"message_id": "1", "channel_id": "300"});
    let reply_to_forward = [
        ("type", json!(19)),
        ("message_reference", reference.clone()),
        ("referenced_message", forward.clone()),
    ];
    let thread_starter = [
        ("type", json!(21)),
        ("message_reference", reference),
        ("referenced_message", message(PRIVATE, &[])),
    ];
    let embeds = json!([{"type": "rich", "fields": [], "description": PRIVATE}]);
    let attachments = json!([{
        "id": "7", "filename": PRIVATE, "size": 1,
        "url": "https://example.com", "proxy_url": "https://example.com",
    }]);
    let components = json!([{"type": 10, "content": PRIVATE}]);
    // Each kind of content alone, in the message itself and in a forwarded one.
    let kinds = [
        ("embeds", embeds),
        ("attachments", attachments),
        ("components", components),
    ];
    for (kind, value) in kinds {
        let content = with(message("", &[]), 2, &[(kind, value)]);
        let snapshots = json!([{"message": content.clone()}]);
        let forward = with(message("", &[]), 2, &[("message_snapshots", snapshots)]);
        for unusual in [content, forward] {
            let report = report(&[live.clone(), unusual], std::slice::from_ref(&past)).await;
            let text = report.to_string();
            assert!(
                text.contains("\nlive_content_received: yes"),
                "{kind}: {text}"
            );
        }
    }
    for unusual in [
        with(message("", &[]), 2, &reply_to_forward),
        with(message("", &[]), 2, &thread_starter),
        // A slash command's answer, and AutoMod's notice.
        with(message(PRIVATE, &[]), 2, &[("type", json!(20))]),
        with(message(PRIVATE, &[]), 2, &[("type", json!(24))]),
    ] {
        let report = report(
            &[live.clone(), unusual.clone()],
            std::slice::from_ref(&past),
        )
        .await;
        let text = report.to_string();
        assert!(
            text.contains("\nlive_content_received: yes"),
            "{unusual}: {text}"
        );
    }
    // Also when the reply mentions the bot.
    let mut mention = with(message(&format!("<@{BOT}>"), &[BOT]), 2, &reply_to_forward);
    let text = report(&[mention.clone()], &[]).await.to_string();
    assert!(text.contains("\nnested_content_received: yes"), "{text}");
    mention["referenced_message"] = Value::Null;
    let text = report(&[mention], &[forward]).await.to_string();
    assert!(text.contains("\nnested_content_received: no"), "{text}");
}

/// Its text may have been added later.
#[tokio::test]
async fn an_edited_message_proves_nothing() {
    let (live, past) = hidden();
    let edited = [(
        "edited_timestamp",
        json!("2026-01-02T00:00:00.000000+00:00"),
    )];
    let text = report(&[live], &[with(past, 9, &edited)]).await.to_string();
    assert!(text.contains("\nlive_content_received: unknown"), "{text}");
    assert!(text.ends_with("conclusive: false"), "{text}");
}

/// They hold only a name, which is not hidden from the bot.
#[tokio::test]
async fn names_in_notices_are_not_content() {
    let (live, past) = hidden();
    // A channel was renamed, and a thread was created.
    for kind in [4, 18] {
        let notice = with(message("a-name", &[]), 1, &[("type", json!(kind))]);
        let reply = [
            ("type", json!(19)),
            (
                "message_reference",
                json!({"message_id": "1", "channel_id": "300"}),
            ),
            ("referenced_message", notice.clone()),
        ];
        let reply = with(message("", &[]), 2, &reply);
        let report = report(&[live.clone(), notice, reply], std::slice::from_ref(&past)).await;
        let text = report.to_string();
        assert!(
            text.contains("\nlive_content_received: no"),
            "{kind}: {text}"
        );
        assert!(text.ends_with("conclusive: true"), "{kind}: {text}");
    }
}
