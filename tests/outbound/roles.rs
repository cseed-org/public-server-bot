//! Which roles the bot gives out, also in practice mode.

use super::*;

/// Practice mode is off.
static LIVE: AtomicBool = AtomicBool::new(false);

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
