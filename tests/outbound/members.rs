//! Members of the server and their nicknames.

use super::*;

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
