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
        http::{self, FakeHttp},
        payloads::{button, command, form, member},
    },
};
use serde_json::json;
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
