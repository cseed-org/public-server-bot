//! Limits and clean-up when time passes or goes back, long texts, and practice mode's answers.

use super::*;
use crate::clock::Clock as _;

/// Adds a record that is due for deletion now.
async fn add_old_record(bot: &Bot) {
    let at = bot.fakes.clock.now() - codes::MONTH;
    let add = move |db: &mut rusqlite::Connection| {
        let sql = "INSERT INTO verification_second_accounts (discord_id, at) VALUES (402, ?1)";
        db.execute(sql, [at])
    };
    bot.fakes.context.store.call(add).await.unwrap();
}

async fn old_records(bot: &Bot) -> i64 {
    bot.number("SELECT count(*) FROM verification_second_accounts")
        .await
}

#[tokio::test]
async fn a_clock_put_back_does_not_delay_the_clean_up() {
    let mut bot = Bot::new();
    bot.round().await;
    bot.fakes.clock.advance(-7 * DAY);
    add_old_record(&bot).await;
    bot.round().await;
    assert_eq!(old_records(&bot).await, 0);

    // From then on, it runs as often as before.
    add_old_record(&bot).await;
    bot.round().await;
    assert_eq!(old_records(&bot).await, 1);
    bot.fakes.clock.advance(6 * 60 * 60);
    bot.round().await;
    assert_eq!(old_records(&bot).await, 0);
}

#[tokio::test]
async fn wrong_codes_count_for_an_address_for_exactly_30_days() {
    let bot = Bot::new();
    bot.fakes.world.join(member(401, &[]));
    let address = address::Address::parse(EMAIL).unwrap();
    let hash = bot.feature.0.keys.address_hash(&address);
    let now = bot.fakes.clock.now();
    let add = move |db: &mut rusqlite::Connection| {
        for (who, times) in [(1, 6), (2, 6), (3, 6), (4, 2)] {
            for _ in 0..times {
                db.execute(
                    "INSERT INTO verification_failures (at, discord_id, address_hash)
                     VALUES (?1, ?2, ?3)",
                    rusqlite::params![now, who, hash],
                )?;
            }
        }
        Ok(())
    };
    bot.fakes.context.store.call(add).await.unwrap();

    bot.fakes.clock.advance(30 * DAY - 1);
    assert_eq!(mailed(&bot.email(401, EMAIL).await), None);
    // No clean-up has run.
    bot.fakes.clock.advance(1);
    assert!(mailed(&bot.email(PERSON, EMAIL).await).is_some());
}

#[tokio::test]
async fn practice_mode_does_not_say_that_a_nickname_was_set() {
    let mut bot = Bot::new();
    let (_, code) = mailed(&bot.email(PERSON, EMAIL).await).unwrap();
    bot.code(PERSON, &code).await;
    bot.restart_with(true);
    let named = bot.act(press("nickname")).await;
    let set = |effect: &Effect| matches!(effect, Effect::Nickname(..));
    assert!(!named.iter().any(set), "{named:?}");
    assert_eq!(answer(&named).text, bot.feature.0.texts.nickname_failed);
}

#[test]
fn every_text_but_the_email_must_fit_discord() {
    let built_in = include_str!("../messages.txt").replace("\r\n", "\n");
    let names: Vec<_> = built_in
        .lines()
        .filter_map(|line| line.strip_prefix("=== ")?.strip_suffix(" ==="))
        .collect();
    assert!(names.len() > 20, "{names:?}");
    for name in names {
        let title = format!("=== {name} ===\n");
        // The email's first line is its subject.
        let (before, after) = built_in.split_once(&title).unwrap();
        let long = format!("{before}{title}{}\n{after}", "x".repeat(2000));
        let mut file = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut file, long.as_bytes()).unwrap();
        let loaded = Texts::load(file.path().to_str(), PRIVACY_URL);
        if name == "email" {
            assert!(loaded.is_ok());
        } else {
            let error = loaded.expect_err(name);
            assert!(error.contains("too long"), "{name}: {error}");
        }
    }
}
