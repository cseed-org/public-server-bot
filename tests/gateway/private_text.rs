//! What features and the logs get to see of messages.

use super::*;

/// Even if Discord sends messages that were never asked for, and even at the most detailed level.
#[tokio::test]
async fn message_text_and_the_token_never_reach_the_logs() {
    let (logs, _guard) = Logs::collect(Level::DEBUG);
    let server = FakeGateway::start().await;
    let feature = Arc::new(Mentions::default());
    let mentions = feature.0.clone();
    let mut bot = Bot::start(&server.url, vec![feature]);
    let (mut connection, _) = within(server.accept_ready()).await;

    connection
        .dispatch(2, "MESSAGE_CREATE", message(PRIVATE, &[]))
        .await;
    // An event that cannot be read: the library's own error would quote all of it.
    connection
        .dispatch(3, "MESSAGE_CREATE", json!({"content": PRIVATE}))
        .await;
    let mention = format!("<@{BOT}> {PRIVATE}");
    connection
        .dispatch(4, "MESSAGE_CREATE", message(&mention, &[BOT]))
        .await;
    until(|| mentions.lock().unwrap().len() == 1).await;

    bot.stop();
    within(connection.closed()).await;
    bot.finished().await.unwrap();
    let text = logs.text();
    assert!(text.contains("an event could not be read"), "{text}");
    // Only the message that mentions the bot reached the feature.
    assert_eq!(mentions.lock().unwrap().len(), 1);
    for secret in [PRIVATE, TOKEN, "user-400"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test]
async fn a_mention_leaves_out_other_peoples_messages() {
    let server = FakeGateway::start().await;
    let feature = Arc::new(Mentions::default());
    let mentions = feature.0.clone();
    let _bot = Bot::start(&server.url, vec![feature]);
    let (mut connection, _) = within(server.accept_ready()).await;

    let text = format!("<@{BOT}> what about <@{PERSON}>?<@!{BOT}>");
    let mut reply = message(&text, &[BOT]);
    reply["type"] = json!(19);
    reply["referenced_message"] = message(PRIVATE, &[]);
    reply["message_snapshots"] = json!([{"message": message(PRIVATE, &[])}]);
    connection.dispatch(2, "MESSAGE_CREATE", reply).await;
    until(|| !mentions.lock().unwrap().is_empty()).await;

    let expected = Mention {
        message: Id::new(500),
        channel: Id::new(CHANNEL),
        author: Id::new(PERSON),
        // Only the bot's own name is left out.
        text: format!("what about <@{PERSON}>?"),
    };
    assert_eq!(*mentions.lock().unwrap(), std::slice::from_ref(&expected));
    assert!(!format!("{expected:?}").contains("what about"));
}
