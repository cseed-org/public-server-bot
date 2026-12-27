use public_server_bot::{
    discord::rest::Rest,
    error::SendError,
    features::officer_command,
    outbound::{
        DirectMessages, InteractionReplies, Mail, OfficerNotices, Outgoing, RoleAction, RoleChange,
        RoleChanges, Sent, ServerMembers,
    },
    testing::{
        BOT, CHANNEL, Effect, Fakes, GUILD, PERSON, TOKEN,
        http::FakeHttp,
        payloads::{application, button, member_json, message, role, user},
    },
};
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
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Practice));
    assert_eq!(outbound.officer_notice(&note()).await, Ok(Sent::Practice));
    assert_eq!(outbound.officer_question(&note(), 7).await, Ok(None));
    assert_eq!(
        outbound.edit_officer_notice(Id::new(500), &note()).await,
        Ok(Sent::Practice)
    );
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Practice));
    // Reading is allowed, so officers hear about a wrong role before practice mode ends.
    assert_eq!(outbound.check_role(CHANGE.role).await, Ok(()));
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
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Yes));
    assert_eq!(outbound.officer_notice(&note()).await, Ok(Sent::Yes));
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Yes));
    assert_eq!(
        fakes.world.effects(),
        [
            Effect::DirectMessage(person, note()),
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
    for request in &requests[1..] {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(body["allowed_mentions"]["parse"], json!([]), "{body}");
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
        assert_eq!(body["allowed_mentions"]["parse"], json!([]));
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

const BOT_ROLE: u64 = 810;

/// A role at this position in the server's list. A higher one ranks above a lower one.
fn role_at(id: u64, permissions: u64, position: i64) -> Value {
    let mut role = role(id, permissions);
    role["position"] = json!(position);
    role
}

/// A server with these roles, in which the bot has `BOT_ROLE`.
async fn server_with(roles: &[Value]) -> FakeHttp {
    FakeHttp::start(vec![
        ("GET /api/v10/guilds/200/roles", 200, json!(roles)),
        ("GET /api/v10/users/@me", 200, user(BOT, true)),
        (
            "GET /api/v10/guilds/200/members/100",
            200,
            member_json(BOT, &[BOT_ROLE]),
        ),
        ("/members/400/roles/", 204, Value::Null),
    ])
    .await
}

const MANAGE_ROLES: u64 = 1 << 28;

fn changes(server: &FakeHttp) -> usize {
    let requests = server.requests();
    let changes = requests
        .iter()
        .filter(|request| !request.line.starts_with("GET"));
    changes.count()
}

#[tokio::test]
async fn only_harmless_roles_are_given_out() {
    let mut managed = role(803, 0);
    managed["managed"] = json!(true);
    // Administrator, and moderate members.
    let server = server_with(&[
        role(800, 1 << 10),
        role(801, 1 << 3),
        role(802, 1 << 40),
        managed,
        role_at(BOT_ROLE, MANAGE_ROLES, 5),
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
        assert_eq!(rest.check(Id::new(id)).await, refused);
    }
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
async fn a_role_must_rank_below_the_bot() {
    let everyone = |permissions| role_at(GUILD, permissions, 0);
    for (own, permissions, wanted, expected) in [
        (5, MANAGE_ROLES, 4, Ok(())),
        // Administrator includes every permission.
        (5, 1 << 3, 4, Ok(())),
        (
            5,
            MANAGE_ROLES,
            5,
            Err("the role is not below the bot's highest role"),
        ),
        (
            5,
            MANAGE_ROLES,
            6,
            Err("the role is not below the bot's highest role"),
        ),
        (5, 0, 4, Err("the bot lacks the Manage Roles permission")),
    ] {
        let server = server_with(&[
            everyone(0),
            role_at(800, 0, wanted),
            role_at(BOT_ROLE, permissions, own),
        ])
        .await;
        let expected = expected.map_err(SendError::Refused);
        let rest = rest(&server);
        assert_eq!(rest.check(CHANGE.role).await, expected);
        assert_eq!(changes(&server), 0, "a check changes nothing");
        // It is checked again at every change, because the order can change.
        assert_eq!(rest.change(CHANGE).await, expected);
        assert_eq!(changes(&server), usize::from(expected.is_ok()));
    }
    // The permission can also come from the role that everyone has.
    let server = server_with(&[
        everyone(MANAGE_ROLES),
        role_at(800, 0, 1),
        role_at(BOT_ROLE, 0, 5),
    ])
    .await;
    assert_eq!(rest(&server).check(CHANGE.role).await, Ok(()));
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
    InteractionReplies::edit(&rest, &press, &note())
        .await
        .unwrap();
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
