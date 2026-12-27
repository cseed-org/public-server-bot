//! Rules that hold for any input. The seed is fixed, so every run tries the same cases.

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use public_server_bot::{
    discord::mentions_bot,
    features::{custom_id, parse_custom_id},
    testing::{
        BOT, GUILD, PERSON,
        payloads::{button, message},
    },
};
use twilight_model::id::Id;

fn accepts(content: &str, mentions: &[u64]) -> bool {
    let message = serde_json::from_value(message(content, mentions)).unwrap();
    mentions_bot(&message, Id::new(BOT), Id::new(GUILD))
}

/// Text made of the pieces that matter, and of anything else.
fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("<@&100>".to_owned()),
        Just("<@1001>".to_owned()),
        Just("<@400>".to_owned()),
        Just("@everyone".to_owned()),
        Just("<@".to_owned()),
        Just("100".to_owned()),
        Just(">".to_owned()),
        any::<String>(),
    ];
    prop::collection::vec(piece, 0..6).prop_map(|pieces| pieces.concat())
}

proptest! {
    #![proptest_config(Config {
        rng_seed: RngSeed::Fixed(1),
        failure_persistence: None,
        ..Config::default()
    })]

    #[test]
    fn text_without_a_mention_is_never_accepted(text in text()) {
        prop_assume!(!text.contains("<@100>") && !text.contains("<@!100>"));
        prop_assert!(!accepts(&text, &[BOT, PERSON]));
    }

    #[test]
    fn a_mention_is_accepted_wherever_it_is(before in text(), after in text()) {
        let text = format!("{before}<@100>{after}");
        prop_assert!(accepts(&text, &[BOT]));
        // Unless Discord did not count it as one.
        prop_assert!(!accepts(&text, &[PERSON]));
    }

    #[test]
    fn a_custom_id_gives_back_its_parts(feature in "[a-z]{1,20}", action in any::<String>()) {
        let press = button(&custom_id(&feature, &action), true);
        prop_assert_eq!(parse_custom_id(&press), Some((feature.as_str(), action.as_str())));
    }
}
