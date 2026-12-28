//! The fakes behave like the services they stand for, because every feature's tests trust them.

use public_server_bot::{
    clock::{Clock as _, SystemClock},
    error::SendError,
    features::{custom_id, owner, parse_custom_id},
    outbound::{
        Existing, InteractionReplies as _, MemberLookup as _, Outgoing, ServerMembers as _,
    },
    testing::{
        Effect, Fakes,
        gateway::FakeGateway,
        http::{self, FakeHttp},
        payloads::{button, command, form, member},
        within,
    },
};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};
use twilight_model::{
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::Id,
};

#[tokio::test]
async fn the_membership_service_answers_and_fails() {
    let world = Fakes::default().world;
    let email = "person@example.com";
    world
        .memberships
        .lock()
        .unwrap()
        .insert(email.into(), "m-1".into());
    assert_eq!(world.find(&email.into()).await, Ok(Some("m-1".into())));
    assert_eq!(world.find(&"other@example.com".into()).await, Ok(None));
    let ids = ["m-1".to_owned(), "m-2".to_owned()];
    assert_eq!(
        world.existing(&ids).await,
        Ok(Existing {
            ids: vec!["m-1".into()],
            total: 1
        })
    );
    assert_eq!(
        world.display_name("m-1").await,
        Ok(Some("Name of m-1".into()))
    );
    assert_eq!(world.display_name("m-2").await, Ok(None));
    let failure = SendError::Temporary("synthetic");
    world.fail_with(Some(failure));
    assert_eq!(world.find(&email.into()).await, Err(failure));
}

#[tokio::test]
async fn members_come_in_pages() {
    let world = Fakes::new().world;
    world.join(member(1, &[]));
    world.join(member(2, &[800]));
    assert_eq!(world.page(None).await.unwrap().len(), 2);
    assert_eq!(
        world.page(Some(Id::new(1))).await.unwrap(),
        [member(2, &[800])]
    );
    assert_eq!(world.page(Some(Id::new(2))).await.unwrap(), []);
    assert_eq!(world.fetch(Id::new(3)).await, Ok(None));
}

#[tokio::test]
async fn interaction_replies_are_recorded() {
    let world = Fakes::new().world;
    let response = InteractionResponse {
        kind: InteractionResponseType::DeferredUpdateMessage,
        data: None,
    };
    let press = button("roles:keep", true);
    world.respond(&press, &response).await.unwrap();
    world.edit(&press, &Outgoing::default()).await.unwrap();
    assert_eq!(
        world.effects(),
        [
            Effect::Response(Box::new(response)),
            Effect::Edit(Outgoing::default())
        ]
    );
}

#[test]
fn custom_ids_round_trip() {
    let id = custom_id("verification", "code:7");
    let expected = Some(("verification", "code:7"));
    assert_eq!(parse_custom_id(&button(&id, false)), expected);
    assert_eq!(parse_custom_id(&form(&id, &[("code", "000000")])), expected);
    assert_eq!(parse_custom_id(&button("none", true)), None);
}

#[test]
fn interactions_name_their_feature() {
    assert_eq!(owner(&button("roles:keep:7", true)), Some("roles"));
    assert_eq!(owner(&command("roles-queue-all")), Some("roles"));
    assert_eq!(owner(&command("roles")), None);
    assert_eq!(parse_custom_id(&command("roles-queue")), None);
}

#[test]
fn clocks_tell_the_time() {
    let clock = Fakes::new().clock;
    let before = clock.now();
    clock.advance(60);
    assert_eq!(clock.now(), before + 60);
    assert!(SystemClock.now() > 1_700_000_000);
}

#[tokio::test]
async fn the_http_server_records_requests() {
    let server = FakeHttp::start(vec![("POST /emails", 200, json!({"id": "1"}))]).await;
    let send = async |path: &str| {
        let request = http::client().post(format!("{}{path}", server.url));
        request.body("synthetic").send().await.unwrap().status()
    };
    assert_eq!(send("/emails").await, 200);
    assert_eq!(send("/other").await, 404);
    let requests = server.requests();
    assert_eq!(requests[0].line, "POST /emails");
    assert_eq!(requests[0].body, "synthetic");
    assert!(
        requests[0]
            .headers
            .contains("user-agent: public-server-bot/")
    );
}

async fn connect(address: &str, text: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(text.as_bytes()).await.unwrap();
    stream
}

/// Looks at the port as other programs do. Two connections stay open: one that sent nothing, and
/// one that sent only the start of its request.
async fn look_at(address: &str) -> [TcpStream; 2] {
    let port = address.rsplit_once(':').unwrap().1;
    let look = format!("HEAD / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    drop(connect(address, "").await);
    drop(connect(address, &look).await);
    [
        connect(address, "").await,
        connect(address, "HEAD / HTTP/1.1\r\nHost: loc").await,
    ]
}

#[tokio::test]
async fn the_http_server_ignores_other_programs() {
    let server = FakeHttp::start(vec![]).await;
    let [_idle, mut partial] = look_at(&server.host).await;
    let wrong = format!("HEAD / HTTP/1.1\r\nHost: {}\r\n\r\n", server.host);
    let mut wrong = connect(&server.host, &wrong).await;
    within(wrong.read_to_end(&mut Vec::new())).await.unwrap();
    partial.write_all(b"alhost:1\r\n\r\n").await.unwrap();
    let mut answer = Vec::new();
    within(partial.read_to_end(&mut answer)).await.unwrap();
    assert!(answer.is_empty());
    let requests = server.requests();
    let lines: Vec<_> = requests.iter().map(|request| &request.line).collect();
    assert_eq!(lines, ["HEAD /"]);
}

#[tokio::test]
#[should_panic(expected = "MissingConnectionUpgradeHeader")]
async fn the_gateway_ignores_other_programs_but_no_wrong_request() {
    let server = FakeGateway::start().await;
    let address = server.url.strip_prefix("ws://").unwrap();
    let _open = look_at(address).await;
    let wrong = format!("GET / HTTP/1.1\r\nHost: {address}\r\n\r\n");
    let _wrong = connect(address, &wrong).await;
    server.accept().await;
}

#[tokio::test]
#[should_panic(expected = "a wrong request: HEAD /")]
async fn the_gateway_refuses_the_same_request_from_the_bot() {
    let server = FakeGateway::start().await;
    let address = server.url.strip_prefix("ws://").unwrap();
    let wrong = format!("HEAD / HTTP/1.1\r\nHost: {address}\r\n\r\n");
    let _wrong = connect(address, &wrong).await;
    server.accept().await;
}
