use futures_util::FutureExt as _;
use public_server_bot::{
    discord::rest::Rest,
    error::SendError,
    features::officer_command,
    outbound::{
        ChannelHistory, ChannelMessages, DirectMessages, InteractionReplies, MESSAGE_GONE, Mail,
        MemberAccount, NOT_SENT, Nicknames, NonceFor, OfficerNotices, Outbound, Outgoing,
        PRACTICE_MODE_ON, RoleAction, RoleChange, RoleChanges, Senders, Sent, ServerMembers, nonce,
    },
    testing::{
        BOT, CHANNEL, Effect, Fakes, GUILD, Logs, PERSON, TOKEN,
        http::FakeHttp,
        payloads::{application, button, member_json, message, role, user},
    },
};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};
use tracing::Level;
use twilight_model::{
    channel::message::{AllowedMentions, MentionType, MessageFlags},
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::Id,
};

const CHANGE: RoleChange = RoleChange {
    member: Id::new(PERSON),
    role: Id::new(800),
    action: RoleAction::Add,
    reason: "verified by email",
};

/// Practice mode is off.
static LIVE: AtomicBool = AtomicBool::new(false);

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

fn account() -> MemberAccount {
    MemberAccount {
        membership: "m-1".into(),
        account: Id::new(PERSON),
        username: "synthetic.name".into(),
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
    let channel = Id::new(CHANNEL);
    let posted = outbound.post_once(channel, None, &note(), 7).await;
    assert_eq!(posted, Ok(Sent::Practice));
    let thread = outbound.open_thread(channel, Id::new(500), "name").await;
    assert_eq!(thread, Ok(None));
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Practice));
    let saved = outbound.save_accounts(&[account()]).await;
    assert_eq!(saved, Ok(Sent::Practice));
    assert_eq!(
        outbound.set_nickname(person, "Name").await,
        Ok(Sent::Practice)
    );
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
    let reply_to = Some(Id::new(500));
    assert_eq!(
        outbound.post(Id::new(CHANNEL), reply_to, &note()).await,
        Ok(Sent::Yes)
    );
    assert_eq!(outbound.mail(&mail()).await, Ok(Sent::Yes));
    let saved = outbound.save_accounts(&[account()]).await;
    assert_eq!(saved, Ok(Sent::Yes));
    assert_eq!(outbound.set_nickname(person, "Name").await, Ok(Sent::Yes));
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
            Effect::Accounts(vec![("m-1".into(), PERSON, "synthetic.name".into())]),
            Effect::Nickname(person, "Name".into()),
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

/// Every permission that a role from the bot may have, by its bit.
const HARMLESS: [u32; 26] = [
    0, 6, 9, 10, 11, 12, 14, 15, 16, 18, 20, 21, 25, 26, 31, 32, 35, 36, 37, 38, 39, 42, 45, 46,
    49, 50,
];

#[tokio::test]
async fn only_harmless_roles_are_given_out() {
    let mut roles: Vec<_> = (0..64).map(|bit| role(1000 + bit, 1 << bit)).collect();
    let mut managed = role(801, 0);
    managed["managed"] = json!(true);
    let mut unreadable = role(802, 0);
    unreadable["permissions"] = json!("many");
    let mut huge = role(803, 0);
    huge["permissions"] = json!("36893488147419103232"); // Bit 65.
    let ordinary = role(800, HARMLESS.iter().map(|bit| 1 << bit).sum());
    let mixed = role(804, 1 << 10 | 1 << 2);
    roles.extend([ordinary, managed, unreadable, huge, mixed]);
    roles.push(role_at(BOT_ROLE, MANAGE_ROLES, 5));
    let server = server_with(&roles).await;
    let rest = rest(&server);
    rest.change(CHANGE, &LIVE).await.unwrap();
    let change = server.wait_for("PUT", 1).await;
    assert_eq!(change.line, "PUT /api/v10/guilds/200/members/400/roles/800");
    assert!(
        change.headers.contains("x-audit-log-reason: verified"),
        "{}",
        change.headers
    );

    let give = async |id: u64| {
        let role = Id::new(id);
        let change = RoleChange { role, ..CHANGE };
        rest.change(change, &LIVE).await
    };
    for bit in 0..64 {
        let given = give(1000 + u64::from(bit)).await;
        assert_eq!(
            given.is_ok(),
            HARMLESS.contains(&bit),
            "bit {bit}: {given:?}"
        );
        assert_eq!(rest.check(Id::new(1000 + u64::from(bit))).await, given);
    }
    let given = server.matching("PUT").len();
    assert_eq!(given, 1 + HARMLESS.len());

    // The reason tells an officer what to change in the role.
    for (id, reason) in [
        (1003, "Administrator"),
        (1005, "manage the server"),
        (1019, "insights"),
        (1002, "ban"),
        (804, "ban"),
        (1052, "slowmode"),
        (1008, "priority speaker"),
        (1044, "events"),
        (1053, "does not know"),
        (801, "managed"),
        (802, "does not know"),
        (803, "does not know"),
        (805, "does not exist"),
    ] {
        let error = give(id).await.unwrap_err();
        assert!(matches!(error, SendError::Refused(_)), "{id}");
        assert!(error.to_string().contains(reason), "{id}: {error}");
    }
    assert_eq!(server.matching("PUT").len(), given);

    // Taking a role away is always allowed.
    let remove = RoleChange {
        role: Id::new(1003),
        action: RoleAction::Remove,
        ..CHANGE
    };
    rest.change(remove, &LIVE).await.unwrap();
    assert_eq!(server.matching("DELETE").len(), 1);
}

#[tokio::test]
async fn practice_mode_says_when_a_role_would_be_refused() {
    let (logs, _guard) = Logs::collect(Level::INFO);
    let fakes = Fakes::with_practice_mode(true);
    let outbound = &fakes.context.outbound;
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Practice));
    assert!(
        !logs.text().contains("would not be given"),
        "{}",
        logs.text()
    );

    let refused = SendError::Refused("synthetic reason");
    fakes.world.fail_with(Some(refused));
    assert_eq!(outbound.change_role(CHANGE).await, Ok(Sent::Practice));
    let text = logs.text();
    assert!(
        text.contains("would not be given: synthetic reason"),
        "{text}"
    );
    assert_eq!(log_statuses(&fakes).await, ["practice", "practice"]);
    assert_eq!(fakes.world.effects(), []);
}

/// Checking a role can take a while, for example if Discord limits the bot's requests.
#[tokio::test]
async fn practice_mode_stops_a_role_change_that_was_still_being_checked() {
    let roles = [role(800, 0), role_at(BOT_ROLE, MANAGE_ROLES, 5)];
    let server = server_with(&roles).await;
    let fakes = Fakes::new();
    let world = &fakes.world;
    let senders = Senders {
        direct_messages: world.clone(),
        channels: world.clone(),
        mail: world.clone(),
        accounts: world.clone(),
        roles: Arc::new(rest(&server)),
        nicknames: world.clone(),
        officers: world.clone(),
    };
    let store = fakes.context.store.clone();
    let outbound = Outbound::new(senders, false, store, fakes.clock.clone());
    // The last thing that the check asks for.
    let last = "/members/100";
    let held = server.hold(last).await;
    let turns_on = async {
        server.wait_for(last, 1).await;
        outbound.practice_from_now_on();
        drop(held);
    };
    let (sent, ()) = tokio::join!(outbound.change_role(CHANGE), turns_on);
    assert_eq!(sent, Ok(Sent::Practice));
    assert_eq!(changes(&server), 0);
    // The role log then says that nobody got it.
    assert_eq!(log_statuses(&fakes).await, ["practice"]);

    // Taking a role away needs no check, but reads it too.
    let action = RoleAction::Remove;
    let change = RoleChange { action, ..CHANGE };
    let turned_on = AtomicBool::new(true);
    let sent = rest(&server).change(change, &turned_on).await;
    assert_eq!(sent, Err(PRACTICE_MODE_ON));
    assert_eq!(changes(&server), 0);
}

#[tokio::test]
async fn a_nickname_is_set() {
    let route = ("/members/400", 200, member_json(PERSON, &[]));
    let server = FakeHttp::start(vec![route]).await;
    rest(&server).set(Id::new(PERSON), "Name").await.unwrap();
    let request = &server.requests()[0];
    assert_eq!(request.line, "PATCH /api/v10/guilds/200/members/400");
    assert_eq!(request.body, r#"{"nick":"Name"}"#);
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
        assert_eq!(rest.change(CHANGE, &LIVE).await, expected);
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
    for code in [10_007, 10_013] {
        server.answer(("/members/401", 404, error(code)));
        assert_eq!(rest.fetch(Id::new(401)).await, Ok(None));
    }
    // An unknown server, for example, says nothing about the person.
    server.answer(("/members/401", 404, error(10_004)));
    let unsure = rest.fetch(Id::new(401)).await;
    assert!(matches!(unsure, Err(SendError::Refused(_))), "{unsure:?}");
    // A failure must not look like someone who left.
    server.answer(("/members/402", 500, error(0)));
    let failed = rest.fetch(Id::new(402)).await;
    assert!(matches!(failed, Err(SendError::Temporary(_))), "{failed:?}");
    assert_eq!(rest.page(Some(Id::new(7))).await.unwrap().len(), 1);
    let line = server.requests().last().unwrap().line.clone();
    assert!(
        line.contains("limit=1000") && line.contains("after=7"),
        "{line}"
    );
}

fn response(kind: InteractionResponseType, flags: Option<MessageFlags>) -> InteractionResponse {
    InteractionResponse {
        kind,
        data: Some(InteractionResponseData {
            content: Some("<@400> @everyone".into()),
            flags,
            ..InteractionResponseData::default()
        }),
    }
}

#[tokio::test]
async fn interactions_are_answered_without_pings() {
    use InteractionResponseType::{ChannelMessageWithSource, UpdateMessage};
    let server = FakeHttp::start(vec![
        ("/callback", 204, Value::Null),
        ("PATCH", 200, message("", &[])),
    ])
    .await;
    let rest = rest(&server);
    let press = button("verification:start", true);
    let private = Some(MessageFlags::EPHEMERAL);
    let mut asks_to_ping = response(UpdateMessage, None);
    asks_to_ping.data.as_mut().unwrap().allowed_mentions = Some(AllowedMentions {
        parse: vec![MentionType::Everyone],
        ..AllowedMentions::default()
    });
    for response in [response(ChannelMessageWithSource, private), asks_to_ping] {
        rest.respond(&press, &response).await.unwrap();
    }
    InteractionReplies::edit(&rest, &press, &note())
        .await
        .unwrap();
    let requests = server.requests();
    assert!(requests[0].line.contains("/interactions/700/"));
    assert!(requests[2].line.contains("/webhooks/101/"));
    for request in requests {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let message = body.get("data").unwrap_or(&body);
        assert_eq!(message["allowed_mentions"]["parse"], json!([]), "{body}");
    }
}

#[tokio::test]
async fn a_new_response_in_a_server_channel_must_be_private() {
    use InteractionResponseType::{
        ChannelMessageWithSource, DeferredChannelMessageWithSource, DeferredUpdateMessage, Modal,
    };
    let server = FakeHttp::start(vec![("/callback", 204, Value::Null)]).await;
    let rest = rest(&server);
    let fakes = Fakes::new();
    let private = Some(MessageFlags::EPHEMERAL);
    let other = Some(MessageFlags::SUPPRESS_EMBEDS);
    let nothing = InteractionResponse {
        kind: DeferredChannelMessageWithSource,
        data: None,
    };
    for (in_server, response, allowed) in [
        (true, response(ChannelMessageWithSource, None), false),
        (true, response(ChannelMessageWithSource, other), false),
        (
            true,
            response(DeferredChannelMessageWithSource, None),
            false,
        ),
        (true, nothing.clone(), false),
        (true, response(ChannelMessageWithSource, private), true),
        (
            true,
            response(DeferredChannelMessageWithSource, private),
            true,
        ),
        (true, response(DeferredUpdateMessage, None), true),
        (true, response(Modal, None), true),
        (false, response(ChannelMessageWithSource, None), true),
        (false, nothing, true),
    ] {
        let press = button("verification:start", in_server);
        // The fake refuses the same, so that a feature's own tests notice.
        for replies in [&rest as &dyn InteractionReplies, &*fakes.world] {
            let sent = replies.respond(&press, &response).await;
            assert_eq!(sent.is_ok(), allowed, "{in_server} {response:?}");
        }
    }
    assert_eq!(server.requests().len(), 6);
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

    server.answer(("PUT ", 503, json!({"code": 0, "message": "synthetic"})));
    let result = rest(&server).set_commands(vec![]).await;
    assert!(matches!(result, Err(SendError::Temporary(_))));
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
