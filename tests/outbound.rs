use public_server_bot::{
    discord::rest::Rest,
    error::SendError,
    features::officer_command,
    outbound::{
        ChannelHistory, ChannelMessages, DirectMessages, InteractionReplies, Mail, OfficerNotices,
        Outgoing, RoleAction, RoleChange, RoleChanges, Sent, ServerMembers,
    },
    testing::{
        CHANNEL, Effect, Fakes, GUILD, PERSON, TOKEN,
        http::FakeHttp,
        payloads::{application, button, member_json, message, role},
    },
};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use twilight_model::{
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::Id,
};

const CHANGE: RoleChange = RoleChange {
    member: Id::new(PERSON),
    role: Id::new(800),
    action: RoleAction::Add,
    reason: "verified by email",
};

fn note() -> Outgoing {
    Outgoing {
        text: "hello @everyone".into(),
        components: vec![],
    }
}

fn mail() -> Mail {
    Mail {
        to: "person@example.com".into(),
        subject: "subject".into(),
        text: "text".into(),
        idempotency_key: "key-1".into(),
    }
}

async fn log_statuses(fakes: &Fakes) -> Vec<String> {
    fakes
        .context
        .store
        .call(|db| {
            db.prepare("SELECT status FROM role_log ORDER BY id")?
                .query_map([], |row| row.get(0))?
                .collect()
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn practice_mode_changes_nothing_outside() {
    let fakes = Fakes::with_practice_mode(true);
    let outbound = &fakes.context.outbound;
    let person = Id::new(PERSON);
    assert_eq!(
        outbound.direct_message(person, &note()).await,
        Ok(Sent::Practice)
    );
    assert_eq!(
        outbound.post(Id::new(CHANNEL), None, &note()).await,
        Ok(Sent::Practice)
    );
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Practice));
    assert_eq!(outbound.officer_notice(&note()).await, Ok(Sent::Practice));
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Practice));
    assert_eq!(fakes.world.effects(), []);
    assert_eq!(log_statuses(&fakes).await, ["practice"]);
}

#[tokio::test]
async fn outside_practice_mode_everything_is_sent() {
    let fakes = Fakes::new();
    let outbound = &fakes.context.outbound;
    let person = Id::new(PERSON);
    assert_eq!(
        outbound.direct_message(person, &note()).await,
        Ok(Sent::Yes)
    );
    let reply_to = Some(Id::new(500));
    assert_eq!(
        outbound.post(Id::new(CHANNEL), reply_to, &note()).await,
        Ok(Sent::Yes)
    );
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Yes));
    assert_eq!(outbound.officer_notice(&note()).await, Ok(Sent::Yes));
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Yes));
    assert_eq!(
        fakes.world.effects(),
        [
            Effect::DirectMessage(person, note()),
            Effect::ChannelMessage {
                channel: Id::new(CHANNEL),
                reply_to,
                message: note(),
            },
            Effect::Mail {
                to: "person@example.com".into(),
                subject: "subject".into(),
                text: "text".into(),
                idempotency_key: "key-1".into(),
            },
            Effect::OfficerNotice(note()),
            Effect::Role(CHANGE),
        ]
    );
    fakes.world.fail_with(Some(SendError::Closed));
    assert_eq!(outbound.change_role(CHANGE).await, Err(SendError::Closed));
    assert_eq!(log_statuses(&fakes).await, ["done", "failed"]);
}

fn rest(server: &FakeHttp) -> Rest {
    let officers = Some(Id::new(CHANNEL));
    Rest::new(&TOKEN.into(), Id::new(GUILD), officers, Some(&server.host))
}

fn error(code: u64) -> Value {
    json!({"code": code, "message": "synthetic"})
}

#[tokio::test]
async fn messages_go_out_without_pings() {
    let server = FakeHttp::start(vec![
        (
            "POST /api/v10/users/@me/channels",
            200,
            json!({"id": "301", "type": 1}),
        ),
        ("POST /api/v10/channels/", 200, message("", &[])),
    ])
    .await;
    let rest = rest(&server);
    rest.send(Id::new(PERSON), &note()).await.unwrap();
    rest.notify(&note()).await.unwrap();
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
        ]
    );
    for request in &requests[1..] {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(body["allowed_mentions"]["parse"], json!([]), "{body}");
    }
}

#[tokio::test]
async fn a_channel_message_can_reply_without_a_ping() {
    let server = FakeHttp::start(vec![("/channels/300/", 200, message("", &[]))]).await;
    let rest = rest(&server);
    let channel = Id::new(CHANNEL);
    rest.post(channel, None, &note()).await.unwrap();
    rest.post(channel, Some(Id::new(500)), &note())
        .await
        .unwrap();
    let bodies: Vec<Value> = server
        .requests()
        .iter()
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect();
    assert!(bodies[0].get("message_reference").is_none());
    let reference = &bodies[1]["message_reference"];
    assert_eq!(reference["message_id"], "500");
    // The person may have deleted the message by now.
    assert_eq!(reference["fail_if_not_exists"], false);
    for body in bodies {
        let allowed = &body["allowed_mentions"];
        assert_eq!(allowed["parse"], json!([]), "{body}");
        // Without this, a reply pings its author.
        assert_ne!(allowed["replied_user"], true, "{body}");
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
        rest(&server).notify(&note()).await.unwrap_err()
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
    let nowhere = Rest::new(&TOKEN.into(), Id::new(GUILD), None, Some("127.0.0.1:9"));
    assert!(matches!(
        nowhere.notify(&note()).await,
        Err(SendError::Refused(_))
    ));
    assert!(matches!(
        nowhere.fetch(Id::new(1)).await,
        Err(SendError::Temporary(_))
    ));
}

#[tokio::test]
async fn only_harmless_roles_are_given_out() {
    let mut managed = role(803, 0);
    managed["managed"] = json!(true);
    let server = FakeHttp::start(vec![
        // Administrator, and moderate members.
        (
            "GET /api/v10/guilds/200/roles",
            200,
            json!([
                role(800, 1 << 10),
                role(801, 1 << 3),
                role(802, 1 << 40),
                managed
            ]),
        ),
        ("/members/400/roles/", 204, Value::Null),
    ])
    .await;
    let rest = rest(&server);
    rest.change(CHANGE).await.unwrap();
    let requests = server.requests();
    let change = requests.last().unwrap();
    assert_eq!(change.line, "PUT /api/v10/guilds/200/members/400/roles/800");
    assert!(
        change.headers.contains("x-audit-log-reason: verified"),
        "{}",
        change.headers
    );

    for id in [801, 802, 803, 804] {
        let refused = rest
            .change(RoleChange {
                role: Id::new(id),
                ..CHANGE
            })
            .await;
        assert!(matches!(refused, Err(SendError::Refused(_))), "{id}");
    }
    let changes = |server: &FakeHttp| {
        server
            .requests()
            .iter()
            .filter(|request| !request.line.starts_with("GET"))
            .count()
    };
    assert_eq!(changes(&server), 1);

    // Taking a role away is always allowed.
    let remove = RoleChange {
        action: RoleAction::Remove,
        ..CHANGE
    };
    rest.change(remove).await.unwrap();
    assert_eq!(changes(&server), 2);
}

#[tokio::test]
async fn members_are_read_from_discord() {
    let server = FakeHttp::start(vec![
        ("/members/400", 200, member_json(PERSON, &[800])),
        ("/members?", 200, json!([member_json(PERSON, &[])])),
    ])
    .await;
    let rest = rest(&server);
    let person = rest.fetch(Id::new(PERSON)).await.unwrap().unwrap();
    assert_eq!(person.roles, [Id::new(800)]);
    assert_eq!(rest.fetch(Id::new(401)).await, Ok(None));
    assert_eq!(rest.page(Some(Id::new(7))).await.unwrap().len(), 1);
    let line = server.requests().last().unwrap().line.clone();
    assert!(
        line.contains("limit=1000") && line.contains("after=7"),
        "{line}"
    );
}

#[tokio::test]
async fn interactions_are_answered() {
    let server = FakeHttp::start(vec![
        ("/callback", 204, Value::Null),
        ("PATCH", 200, message("", &[])),
    ])
    .await;
    let rest = rest(&server);
    let press = button("verification:start", false);
    let response = InteractionResponse {
        kind: InteractionResponseType::DeferredChannelMessageWithSource,
        data: None,
    };
    rest.respond(&press, &response).await.unwrap();
    rest.edit(&press, &note()).await.unwrap();
    let requests = server.requests();
    assert!(requests[0].line.contains("/interactions/700/"));
    assert!(requests[1].line.contains("/webhooks/101/"));
}

#[tokio::test]
async fn slash_commands_are_for_officers_by_default() {
    let server = FakeHttp::start(vec![
        ("GET /api/v10/applications/@me", 200, application(0)),
        (
            "PUT /api/v10/applications/101/guilds/200/commands",
            200,
            json!([]),
        ),
    ])
    .await;
    let mut unmarked = officer_command("roles-other", "Synthetic", vec![]);
    unmarked.default_member_permissions = None;
    let queue = officer_command("roles-queue", "Synthetic", vec![]);
    let commands = vec![queue, unmarked];
    rest(&server).set_commands(commands).await.unwrap();

    let body = server.requests().last().unwrap().body.clone();
    let sent: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sent[0]["name"], "roles-queue");
    for command in sent.as_array().unwrap() {
        // Manage Roles.
        assert_eq!(command["default_member_permissions"], "268435456");
    }

    let failing = FakeHttp::start(vec![]).await;
    let result = rest(&failing).set_commands(vec![]).await;
    assert!(matches!(result, Err(SendError::Refused(_))));
}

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
    let texts: Vec<_> = earlier.unwrap();
    let texts: Vec<_> = texts.iter().map(ExposeSecret::expose_secret).collect();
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
