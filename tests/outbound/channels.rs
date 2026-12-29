//! Channels and threads: earlier messages, and what the bot may do there.

use super::*;

#[tokio::test]
async fn at_most_ten_earlier_messages_are_read_and_bots_are_skipped() {
    let said = |id: u64| {
        let mut said = message(&format!("text {id}"), &[]);
        said["id"] = json!(id.to_string());
        said
    };
    // More than were asked for, newest first.
    let mut messages: Vec<_> = (0..15).map(|index| said(490 - index)).collect();
    messages[1]["author"]["bot"] = json!(true);
    messages[2]["webhook_id"] = json!("600");
    messages[3]["type"] = json!(6);
    // Only a message's own text counts, not what it replies to or forwards.
    messages[4]["type"] = json!(19);
    messages[4]["referenced_message"] = message("nested", &[]);
    messages[5]["message_snapshots"] = json!([{"message": message("nested", &[])}]);
    let server = FakeHttp::start(vec![("GET", 200, json!(messages))]).await;
    let earlier = rest(&server).before(Id::new(CHANNEL), Id::new(500)).await;
    let earlier = earlier.unwrap();
    // 2026-01-01, the time of every test message.
    assert!(earlier.iter().all(|message| message.at == 1_767_225_600));
    let texts: Vec<_> = earlier
        .iter()
        .map(|message| message.text.expose_secret())
        .collect();
    let expected = [490, 486, 485, 484, 483, 482, 481].map(|id| format!("text {id}"));
    assert_eq!(texts, expected);

    let [request] = server.requests().try_into().unwrap();
    let (path, query) = request.line.split_once('?').unwrap();
    assert_eq!(path, "GET /api/v10/channels/300/messages");
    let mut query: Vec<_> = query.split('&').collect();
    query.sort_unstable();
    assert_eq!(query, ["before=500", "limit=10"]);

    let broken = FakeHttp::start(vec![("GET", 200, json!([{"content": "text"}]))]).await;
    let error = rest(&broken).before(Id::new(CHANNEL), Id::new(500)).await;
    assert!(matches!(error, Err(SendError::Temporary(_))));
}

#[tokio::test]
async fn a_thread_is_started_from_a_message_or_found_again() {
    let server = FakeHttp::start(vec![("/threads", 201, json!({}))]).await;
    let rest = rest(&server);
    let open = async || {
        rest.open_thread(Id::new(CHANNEL), Id::new(500), "name")
            .await
    };
    assert_eq!(open().await, Ok(Id::new(500)));
    let request = server.requests().remove(0);
    let line = "POST /api/v10/channels/300/messages/500/threads";
    assert_eq!(request.line, line);
    let body: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(body, json!({"name": "name", "auto_archive_duration": 60}));

    server.answer(("/threads", 400, error(160_004)));
    assert_eq!(open().await, Ok(Id::new(500)));
    server.answer(("/threads", 404, error(10_008)));
    assert_eq!(open().await, Err(MESSAGE_GONE));
    for (status, code, expected) in [
        (400, 160_006, "as many active threads"),
        (400, 50_024, "has no such threads"),
        (403, 50_013, "permissions"),
    ] {
        server.answer(("/threads", status, error(code)));
        let Err(SendError::Refused(reason)) = open().await else {
            panic!("{code}");
        };
        assert!(reason.contains(expected), "{code}: {reason}");
    }
    server.answer(("/threads", 500, json!({})));
    assert!(matches!(open().await, Err(SendError::Temporary(_))));
}

#[tokio::test]
async fn a_thread_names_its_channel() {
    let server = FakeHttp::start(vec![]).await;
    let rest = rest(&server);
    for (channel, expected) in [
        (
            json!({"id": "900", "type": 10, "parent_id": "300"}),
            Ok(Some(Id::new(CHANNEL))),
        ),
        (
            json!({"id": "900", "type": 11, "parent_id": "300"}),
            Ok(Some(Id::new(CHANNEL))),
        ),
        (
            json!({"id": "900", "type": 12, "parent_id": "300"}),
            Ok(Some(Id::new(CHANNEL))),
        ),
        // The parent of a channel is its category.
        (
            json!({"id": "900", "type": 0, "parent_id": "300"}),
            Ok(None),
        ),
        (json!({"id": "900", "type": 5, "parent_id": null}), Ok(None)),
    ] {
        server.answer(("GET /api/v10/channels/900", 200, channel));
        assert_eq!(rest.thread_parent(Id::new(900)).await, expected);
    }
    for unclear in [json!({"id": "900", "type": 11}), json!({"id": "900"})] {
        server.answer(("GET /api/v10/channels/900", 200, unclear));
        assert!(rest.thread_parent(Id::new(900)).await.is_err());
    }
    server.answer(("GET /api/v10/channels/900", 403, error(50_001)));
    assert!(rest.thread_parent(Id::new(900)).await.is_err());
}

/// Or the background job would work without a pause, and ask Discord without end.
#[tokio::test]
async fn without_an_officer_channel_none_ever_opens() {
    let fakes = Fakes::new();
    let opened = fakes.context.outbound.officer_channel_opened();
    assert!(opened.now_or_never().is_none());
}

#[tokio::test]
async fn the_check_of_a_channel_names_the_missing_permission() {
    const VIEW: Permissions = Permissions::VIEW_CHANNEL;
    const SEND: Permissions = Permissions::SEND_MESSAGES;
    const HISTORY: Permissions = Permissions::READ_MESSAGE_HISTORY;
    const CREATE: Permissions = Permissions::CREATE_PUBLIC_THREADS;
    const IN_THREADS: Permissions = Permissions::SEND_MESSAGES_IN_THREADS;
    let all = VIEW | SEND | HISTORY | CREATE | IN_THREADS;
    let none = Permissions::empty();
    let setting = |id: u64, allow: Permissions, deny: Permissions| {
        json!({
            "id": id.to_string(),
            "type": 0,
            "allow": allow.bits().to_string(),
            "deny": deny.bits().to_string(),
        })
    };
    let server = FakeHttp::start(vec![
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        (
            "GET /api/v10/guilds/200/members/100",
            200,
            member_json(BOT, &[801, 802]),
        ),
    ])
    .await;
    let rest = rest(&server);
    let check = async |everyone: Permissions, own: Permissions, channel: Value| {
        let roles = json!([
            role(GUILD, everyone.bits()),
            role(801, own.bits()),
            role(802, 0),
            // Someone else's.
            role(803, Permissions::ADMINISTRATOR.bits()),
        ]);
        server.answer(("GET /api/v10/guilds/200/roles", 200, roles));
        server.answer(("GET /api/v10/channels/300", 200, channel));
        match rest.check_access(Id::new(CHANNEL)).await {
            Ok(()) => "",
            Err(SendError::Refused(reason)) => reason,
            Err(other) => panic!("{other:?}"),
        }
    };
    let channel = |settings: Vec<Value>| json!({"type": 0, "permission_overwrites": settings});
    for (missing, expected) in [
        (none, ""),
        (VIEW | CREATE, "lacks View Channel"),
        (CREATE, "lacks Create Public Threads in"),
        (IN_THREADS, "lacks Send Messages in Threads in"),
        (
            CREATE | IN_THREADS,
            "lacks Create Public Threads and Send Messages in Threads",
        ),
        (HISTORY, "lacks Read Message History"),
        (SEND, "lacks Send Messages in a channel"),
    ] {
        let as_expected = |reason: &str| {
            assert_eq!(
                reason.is_empty(),
                expected.is_empty(),
                "{expected}: {reason}"
            );
            assert!(reason.contains(expected), "{expected}: {reason}");
        };
        // Missing from the roles, or taken away in the channel, for everyone or for the bot.
        as_expected(check(VIEW - missing, all - missing, channel(vec![])).await);
        for id in [GUILD, 801, BOT] {
            let settings = vec![setting(id, none, missing)];
            as_expected(check(all, none, channel(settings)).await);
        }
        // Someone else's settings do not count.
        let others = vec![setting(803, all, none), setting(PERSON, all, none)];
        as_expected(check(none, all - missing, channel(others)).await);
    }
    // The narrower setting wins: everyone, then roles together, then the bot itself.
    let ordered = [
        (setting(GUILD, none, all), setting(801, all, none), true),
        (setting(801, none, all), setting(802, all, none), true),
        (setting(801, none, all), setting(BOT, all, none), true),
        (setting(801, all, none), setting(BOT, none, all), false),
    ];
    for (one, other, works) in ordered {
        for settings in [vec![one.clone(), other.clone()], vec![other, one]] {
            assert_eq!(check(all, none, channel(settings)).await.is_empty(), works);
        }
    }
    // Settings that say the same do not cancel each other out.
    let both = |allow: Permissions, deny: Permissions| {
        channel(vec![setting(801, allow, deny), setting(802, allow, deny)])
    };
    assert!(!check(all, none, both(none, all)).await.is_empty());
    assert_eq!(check(none, none, both(all, none)).await, "");
    assert_eq!(check(all, none, both(all, none)).await, "");
    let admin = Permissions::ADMINISTRATOR;
    let denied = channel(vec![setting(BOT, none, all)]);
    assert_eq!(check(none, admin, denied).await, "");
    for (kind, expected) in [
        (5, ""),
        (11, "names a thread"),
        (2, "no such threads"),
        (13, "no such"),
        (15, ""),
        (16, ""),
    ] {
        let channel = json!({"type": kind, "permission_overwrites": []});
        let reason = check(all, none, channel).await;
        assert_eq!(reason.is_empty(), expected.is_empty(), "{kind}");
        assert!(reason.contains(expected), "{kind}: {reason}");
    }
    // Members start the threads of a forum, so the bot needs less there.
    let forum = || json!({"type": 15, "permission_overwrites": []});
    assert_eq!(check(VIEW | HISTORY | IN_THREADS, none, forum()).await, "");
    for (missing, expected) in [
        (VIEW, "lacks View Channel"),
        (HISTORY, "lacks Read Message History"),
        (IN_THREADS, "lacks Send Messages in Threads in"),
    ] {
        let reason = check(all - missing, none, forum()).await;
        assert!(reason.contains(expected), "{expected}: {reason}");
    }
    server.answer(("GET /api/v10/channels/300", 403, error(50_001)));
    let hidden = rest.check_access(Id::new(CHANNEL)).await.unwrap_err();
    assert!(hidden.to_string().contains("View Channel"), "{hidden}");
}
