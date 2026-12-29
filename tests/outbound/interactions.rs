//! Answers to buttons and commands, and the list of slash commands.

use super::*;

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
    let press = elsewhere(button_json("verification:start", true));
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

/// The same press, in another channel than the officers'.
fn elsewhere(mut press: Value) -> Interaction {
    press["channel_id"] = json!("301");
    press["channel"]["id"] = json!("301");
    serde_json::from_value(press).unwrap()
}

/// An edit rebuilds who a message mentions, so without this a name would turn back into a number.
#[tokio::test]
async fn answers_to_officers_may_mention_people_and_nothing_else() {
    use InteractionResponseType::{ChannelMessageWithSource, UpdateMessage};
    let server = FakeHttp::start(vec![
        ("/callback", 204, Value::Null),
        ("PATCH", 200, message("", &[])),
    ])
    .await;
    let rest = rest(&server);
    let private = Some(MessageFlags::EPHEMERAL);
    let on_a_notice = button("roles:no:1", true);
    let command = elsewhere(command_json("roles-summary"));
    for (press, first) in [
        (on_a_notice, response(UpdateMessage, None)),
        (command, response(ChannelMessageWithSource, private)),
    ] {
        rest.respond(&press, &first).await.unwrap();
        InteractionReplies::edit(&rest, &press, &note())
            .await
            .unwrap();
    }
    for request in server.requests() {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let message = body.get("data").unwrap_or(&body);
        assert_eq!(
            message["allowed_mentions"],
            json!({"parse": ["users"]}),
            "{body}"
        );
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
