//! What the logs and the database say about a question.

use super::*;

/// The message, the person, the time, and whether it was refused.
type Row = (i64, i64, i64, bool);

/// What someone with the logs and the database would see of one evening.
async fn traces(texts: [&str; 8]) -> (Vec<String>, Vec<Row>) {
    let ((logs, _guard), fakes) = (Logs::collect(Level::TRACE), Fakes::new());
    let feature = feature(false);
    for (id, text) in (500..).zip(texts) {
        let mention = mention(id, PERSON, text);
        feature.handle(mention, &fakes.context).await.unwrap();
        fakes.clock.advance(1);
    }
    let rows = fakes.context.store.call(|db| {
        db.prepare(
            "SELECT message_id, discord_id, at, refused FROM mentions_questions ORDER BY at",
        )?
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect()
    });
    let rows = rows.await.unwrap();
    // Without the time of each line.
    let text = logs.text();
    let lines = text.lines().map(|line| {
        let words = line.split_whitespace().skip(1);
        words.collect::<Vec<_>>().join(" ")
    });
    (lines.collect(), rows)
}

/// Within the limit, when told about it, and after that.
#[tokio::test]
async fn logs_and_stored_rows_say_nothing_about_the_question() {
    let expected = traces(["when does alpha start?"; 8]).await;
    assert_eq!(expected.1.len(), PER_HOUR as usize + 1);
    let ours = expected
        .0
        .iter()
        .filter(|line| line.contains("handled a mention"));
    assert_eq!(ours.count(), 8, "{:?}", expected.0);
    for text in [
        AT_RISK,
        "I don't feel safe",
        "alpha",
        "is gamma open?",
        "hello there",
    ] {
        assert_eq!(traces([text; 8]).await, expected, "{text}");
    }
}

#[tokio::test]
async fn logs_and_stored_rows_say_nothing_about_a_button() {
    let mut seen = Vec::new();
    for text in ["alpha", AT_RISK] {
        let ((logs, _guard), fakes) = (Logs::collect(Level::TRACE), Fakes::new());
        let feature = feature(false);
        say(&feature, &fakes, 500, text).await;
        let (_, id) = buttons(&fakes).remove(0);
        for press_id in 700..=700 + u64::from(PRESSES_PER_HOUR) + 1 {
            press(&feature, &fakes, press_id, &id).await;
        }
        let rows = fakes.context.store.call(|db| {
            db.prepare(
                "SELECT press_id, discord_id, at, refused FROM mentions_presses ORDER BY press_id",
            )?
            .query_map([], |row| {
                Ok::<Row, _>((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()
        });
        let text = logs.text();
        let presses = text.matches("handled a button press").count();
        assert_eq!(presses, PRESSES_PER_HOUR as usize + 2);
        seen.push((text.lines().count(), rows.await.unwrap()));
    }
    assert_eq!(seen[0], seen[1]);
}
