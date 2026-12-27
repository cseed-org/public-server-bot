use public_server_bot::{
    discord::mentions_bot,
    testing::{
        BOT, GUILD, PERSON,
        payloads::{message, user},
    },
};
use serde_json::{Value, json};
use twilight_model::id::Id;

fn accepts(message: Value) -> bool {
    let message = serde_json::from_value(message).unwrap();
    mentions_bot(&message, Id::new(BOT), Id::new(GUILD))
}

fn with(mut message: Value, field: &str, value: Value) -> Value {
    message[field] = value;
    message
}

#[test]
fn a_direct_mention_is_accepted() {
    assert!(accepts(message("<@100> when is the next event?", &[BOT])));
    assert!(accepts(message("hello <@!100>", &[PERSON, BOT])));
}

#[test]
fn a_reply_counts_only_with_a_typed_mention() {
    let reply = |content| with(message(content, &[BOT]), "type", json!(19));
    assert!(accepts(reply("<@100> and this?")));
    assert!(!accepts(reply("thanks")));
    assert!(!accepts(reply("")));
}

#[test]
fn role_and_everyone_mentions_are_dropped() {
    let role = with(message("<@&100> hi", &[]), "mention_roles", json!(["100"]));
    assert!(!accepts(role.clone()));
    // The same, as a reply to the bot.
    assert!(!accepts(with(role, "mentions", json!([user(BOT, true)]))));
    for text in ["@everyone", "@here"] {
        assert!(!accepts(with(
            message(text, &[]),
            "mention_everyone",
            json!(true)
        )));
    }
}

#[test]
fn other_text_is_dropped() {
    assert!(!accepts(message("", &[])));
    assert!(!accepts(message("user-100, are you there?", &[])));
    assert!(!accepts(message("<@400> hi", &[PERSON])));
    // Longer IDs, and a mention that Discord itself did not recognise.
    assert!(!accepts(message("<@1001> <@2100>", &[BOT])));
    assert!(!accepts(message("`<@100>`", &[])));
}

#[test]
fn only_people_in_the_configured_server_count() {
    let mention = || message("<@100> hi", &[BOT]);
    assert!(!accepts(with(mention(), "guild_id", json!("201"))));
    assert!(!accepts(with(mention(), "guild_id", Value::Null)));
    assert!(!accepts(with(mention(), "author", user(401, true))));
    assert!(!accepts(with(mention(), "webhook_id", json!("600"))));
    // A system message: someone pinned a message.
    assert!(!accepts(with(mention(), "type", json!(6))));
}
