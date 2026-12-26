use public_server_bot::{
    privacy_check::{self, Check, Report, Tally},
    testing::{
        BOT, CHANNEL, GUILD, TOKEN,
        gateway::FakeGateway,
        http::FakeHttp,
        payloads::{message, user},
    },
};
use serde_json::{Value, json};
use std::{collections::HashMap, io::Write as _, time::Duration};
use twilight_model::id::Id;

const PRIVATE: &str = "private-words";

fn application(flags: u64) -> Value {
    json!({
        "id": "101",
        "name": "synthetic",
        "icon": null,
        "description": "",
        "bot_public": false,
        "bot_require_code_grant": false,
        "verify_key": "",
        "team": null,
        "flags": flags,
    })
}

fn check(server: &FakeGateway, http: &FakeHttp) -> Check {
    Check {
        token: TOKEN.into(),
        guild: Id::new(GUILD),
        channel: Id::new(CHANNEL),
        watch: Duration::from_secs(2),
        gateway_url: Some(server.url.clone()),
        http_host: Some(http.host.clone()),
    }
}

#[tokio::test]
async fn reports_counts_and_never_text() {
    let mention = format!("<@{BOT}> {PRIVATE}");
    let server = FakeGateway::start().await;
    let http = FakeHttp::start(vec![
        ("/applications/@me", 200, application(1 << 19)),
        (
            "/channels/300/messages?limit=10",
            200,
            json!([
                message(PRIVATE, &[]),
                message("", &[]),
                message(&mention, &[BOT])
            ]),
        ),
    ])
    .await;
    let check = check(&server, &http);
    let discord = async {
        let (mut connection, identify) = server.accept_ready().await;
        // GUILDS and GUILD_MESSAGES, without MESSAGE_CONTENT.
        assert_eq!(identify["d"]["intents"], 1 | 1 << 9);
        let mut elsewhere = message(PRIVATE, &[]);
        elsewhere["channel_id"] = json!("301");
        let mut own = message(PRIVATE, &[]);
        own["author"] = user(BOT, true);
        let events = [message("", &[]), message(&mention, &[BOT]), elsewhere, own];
        for (sequence, event) in (2..).zip(events) {
            connection.dispatch(sequence, "MESSAGE_CREATE", event).await;
        }
        // Unreadable, so it is skipped.
        connection
            .dispatch(6, "MESSAGE_CREATE", json!({"content": PRIVATE}))
            .await;
        connection.closed().await
    };
    let (report, closed) = tokio::join!(privacy_check::run(&check), discord);
    let report = report.unwrap();
    assert_eq!(closed, Some(1000));
    assert_eq!(
        report,
        Report {
            setting_on: true,
            live: Tally {
                messages: 1,
                with_content: 0
            },
            history: Tally {
                messages: 2,
                with_content: 1
            },
        }
    );
    assert!(report.is_conclusive());
    let text = report.to_string();
    assert!(text.contains("live_content_received: no"), "{text}");
    assert!(text.contains("history_content_received: yes"), "{text}");
    assert!(!text.contains(PRIVATE), "{text}");
}

#[test]
fn a_check_that_saw_nothing_is_inconclusive() {
    let seen = Tally {
        messages: 1,
        with_content: 0,
    };
    let nothing = Tally::default();
    for (setting_on, live, history) in [
        (false, seen, seen),
        (true, nothing, seen),
        (true, seen, nothing),
    ] {
        let report = Report {
            setting_on,
            live,
            history,
        };
        assert!(!report.is_conclusive());
        assert!(report.to_string().ends_with("conclusive: false"));
    }
}

#[tokio::test]
async fn failures_are_reported() {
    let server = FakeGateway::start().await;
    let error = privacy_check::run(&check(&server, &FakeHttp::start(vec![]).await))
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
    let (result, _connection) = tokio::join!(privacy_check::run(&check), refuse);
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
