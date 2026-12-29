//! Messages to people and channels, and what a failure to send one means.

use super::*;

/// Discord gives its app a mentioned person's name only if the message may mention them.
#[tokio::test]
async fn only_the_officer_channel_may_mention_people() {
    let server = FakeHttp::start(vec![
        (
            "POST /api/v10/users/@me/channels",
            200,
            json!({"id": "301", "type": 1}),
        ),
        ("POST /api/v10/channels/", 200, message("", &[])),
        ("PATCH /api/v10/channels/", 200, message("", &[])),
    ])
    .await;
    let rest = rest(&server);
    rest.send(Id::new(PERSON), &note()).await.unwrap();
    assert_eq!(rest.notify(&note(), None).await, Ok(Id::new(500)));
    OfficerNotices::edit(&rest, Id::new(500), &note())
        .await
        .unwrap();
    let requests = server.requests();
    let lines: Vec<_> = requests
        .iter()
        .map(|request| request.line.as_str())
        .collect();
    assert_eq!(
        lines,
        [
            "POST /api/v10/users/@me/channels",
            "POST /api/v10/channels/301/messages",
            "POST /api/v10/channels/300/messages",
            "PATCH /api/v10/channels/300/messages/500",
        ]
    );
    let allowed: Vec<_> = requests[1..]
        .iter()
        .map(|request| {
            let body: Value = serde_json::from_str(&request.body).unwrap();
            body["allowed_mentions"].clone()
        })
        .collect();
    // People only: no roles, and not everyone.
    let people = json!({"parse": ["users"]});
    assert_eq!(
        allowed,
        [json!({"parse": []}), people.clone(), people],
        "the direct message, the notice and its edit"
    );
}

#[tokio::test]
async fn a_channel_message_can_reply_without_a_ping() {
    let server = FakeHttp::start(vec![("/channels/300/", 200, message("", &[]))]).await;
    let rest = rest(&server);
    let channel = Id::new(CHANNEL);
    rest.post(channel, None, &note(), Some(7)).await.unwrap();
    rest.post(channel, Some(Id::new(500)), &note(), None)
        .await
        .unwrap();
    let bodies: Vec<Value> = server
        .requests()
        .iter()
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect();
    assert!(bodies[0].get("message_reference").is_none());
    assert_eq!(
        (&bodies[0]["nonce"], &bodies[0]["enforce_nonce"]),
        (&json!(7), &json!(true))
    );
    assert_eq!(bodies[1].get("nonce"), None);
    let reference = &bodies[1]["message_reference"];
    assert_eq!(reference["message_id"], "500");
    // The person may have deleted the message by now.
    assert_eq!(reference["fail_if_not_exists"], false);
    for body in bodies {
        let allowed = &body["allowed_mentions"];
        assert_eq!(allowed["parse"], json!([]), "{body}");
        // Without this, a reply pings its author.
        assert_ne!(allowed["replied_user"], true, "{body}");
        assert_eq!(body["content"], "hello @everyone");
    }
}

#[test]
fn every_message_has_its_own_nonce() {
    // The latest time that fits, and IDs from the ends of what fits.
    let mut seen = std::collections::BTreeSet::new();
    let kinds = [
        NonceFor::Request,
        NonceFor::SecondAccount,
        NonceFor::RoleLog,
        NonceFor::DeletedMeanwhile,
        NonceFor::LeftUnsure,
    ];
    for kind in kinds {
        for at in [0, 1_800_000_000, i64::from(i32::MAX)] {
            for id in [0, 1, 0x7_ffff] {
                let nonce = nonce(kind, at, id);
                assert!(nonce < 1 << 53, "{kind:?} {at} {id}");
                assert!(seen.insert(nonce), "{kind:?} {at} {id}");
            }
        }
    }
}

#[tokio::test]
async fn a_nonce_asks_discord_not_to_post_twice() {
    let server = FakeHttp::start(vec![("/messages", 200, message("", &[]))]).await;
    let rest = rest(&server);
    rest.notify(&note(), Some(7)).await.unwrap();
    rest.notify(&note(), None).await.unwrap();
    let bodies: Vec<Value> = server
        .requests()
        .iter()
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect();
    assert_eq!(bodies[0]["nonce"], 7);
    assert_eq!(bodies[0]["enforce_nonce"], true);
    assert_eq!(bodies[1].get("nonce"), None);
    for body in bodies {
        assert_eq!(body["content"], "hello @everyone");
        assert_eq!(body["allowed_mentions"], json!({"parse": ["users"]}));
    }
}

#[tokio::test]
async fn failures_say_whether_to_try_again() {
    for (status, code, expected) in [
        (403, 50_007, SendError::Closed),
        (400, 40_003, SendError::Limited),
    ] {
        let server = FakeHttp::start(vec![("/users/@me/channels", status, error(code))]).await;
        let result = rest(&server).send(Id::new(PERSON), &note()).await;
        assert_eq!(result, Err(expected));
    }
    let notify = async |status, body| {
        let server = FakeHttp::start(vec![("/channels/", status, body)]).await;
        rest(&server).notify(&note(), None).await.unwrap_err()
    };
    assert!(matches!(
        notify(403, error(50_013)).await,
        SendError::Refused(_)
    ));
    assert!(matches!(
        notify(404, error(10_003)).await,
        SendError::Refused(_)
    ));
    assert!(matches!(
        notify(500, error(0)).await,
        SendError::Temporary(_)
    ));
    assert_eq!(
        notify(401, error(0)).await,
        SendError::Refused("Discord refused the bot's token")
    );
    let SendError::Refused(unknown) = notify(404, error(10_003)).await else {
        panic!("trying again would not help");
    };
    assert!(unknown.contains("does not know"), "{unknown}");
    let nowhere = Rest::new(&TOKEN.into(), Id::new(GUILD), None, Some("127.0.0.1:9"));
    assert!(matches!(
        nowhere.notify(&note(), None).await,
        Err(SendError::Refused(_))
    ));
    assert!(matches!(
        nowhere.fetch(Id::new(1)).await,
        Err(SendError::Temporary(_))
    ));
}

#[tokio::test]
async fn only_a_direct_message_that_was_not_tried_is_certainly_not_sent() {
    let open = "POST /api/v10/users/@me/channels";
    let server = FakeHttp::start(vec![(open, 503, error(0))]).await;
    let rest = rest(&server);
    let send = async || rest.send(Id::new(PERSON), &note()).await;
    assert_eq!(send().await, Err(NOT_SENT));
    server.answer((open, 200, json!({"id": "301", "type": 1})));
    server.answer(("/messages", 503, error(0)));
    let unclear = send().await.unwrap_err();
    assert!(matches!(unclear, SendError::Temporary(_)));
    assert_ne!(unclear, NOT_SENT);
}

/// After Discord refuses the token once, the library stops sending and gives its own error.
#[tokio::test]
async fn a_refused_token_stays_the_reason() {
    let server = FakeHttp::start(vec![("/channels/", 401, error(0))]).await;
    let rest = rest(&server);
    for _ in 0..2 {
        assert_eq!(
            rest.notify(&note(), None).await,
            Err(SendError::Refused("Discord refused the bot's token"))
        );
    }
    assert_eq!(server.matching("/channels/").len(), 1);
}
