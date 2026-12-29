//! How often people get an answer, and how long that is remembered.

use super::*;

#[tokio::test]
async fn one_person_is_limited_and_told_once_an_hour() {
    let mut fakes = Fakes::new();
    let feature = feature(false);
    let mut id = 1000;
    let mut ask = async |fakes: &Fakes, person| {
        id += 1;
        let mention = mention(id, person, "when does alpha start?");
        let before = replies(fakes).len();
        feature.handle(mention, &fakes.context).await.unwrap();
        replies(fakes).get(before).cloned()
    };
    let answer = Some("Alpha starts at noon.".to_owned());
    for _ in 0..PER_HOUR {
        assert_eq!(ask(&fakes, PERSON).await, answer);
    }
    // The limit survives a restart.
    fakes.context.store = Store::open(&fakes.dir.path().join("bot.sqlite3")).unwrap();
    assert_eq!(ask(&fakes, PERSON).await, Some("Later.".into()));
    let opened = threads(&fakes).len();
    assert_eq!(opened, PER_HOUR as usize + 1);
    for _ in 0..3 {
        assert_eq!(ask(&fakes, PERSON).await, None);
    }
    // No more threads either.
    assert_eq!(threads(&fakes).len(), opened);
    assert_eq!(ask(&fakes, 401).await, answer);

    let mut answers = PER_HOUR;
    while answers < PER_DAY {
        fakes.clock.advance(HOUR);
        for _ in 0..PER_HOUR {
            assert_eq!(ask(&fakes, PERSON).await, answer);
            answers += 1;
        }
    }
    fakes.clock.advance(HOUR);
    assert_eq!(ask(&fakes, PERSON).await, Some("Later.".into()));
    fakes.clock.advance(24 * HOUR);
    assert_eq!(ask(&fakes, PERSON).await, answer);
}

#[tokio::test]
async fn everyone_together_is_limited() {
    let fakes = Fakes::new();
    let feature = feature(false);
    for person in 0..=u64::from(ALL_PER_DAY) {
        let mention = mention(1000 + person, 5000 + person, "when does alpha start?");
        feature.handle(mention, &fakes.context).await.unwrap();
    }
    let replies = replies(&fakes);
    let (last, answers) = replies.split_last().unwrap();
    assert_eq!(last, "Later.");
    assert!(answers.iter().all(|reply| reply == "Alpha starts at noon."));
}

#[tokio::test]
async fn a_repeated_event_is_answered_once() {
    let fakes = Fakes::new();
    let feature = feature(false);
    let ask = || feature.handle(mention(500, PERSON, "alpha"), &fakes.context);
    let (first, second) = tokio::join!(ask(), ask());
    first.and(second).unwrap();
    assert_eq!(replies(&fakes).len(), 1);
}

/// The daily limits count on these rows, so none may go too early.
#[tokio::test]
async fn who_asked_is_forgotten_after_a_day_and_not_before() {
    let fakes = Fakes::new();
    let feature = feature(false);
    for id in [500, 501] {
        let ask = mention(id, PERSON, "alpha");
        feature.handle(ask, &fakes.context).await.unwrap();
        press(&feature, &fakes, id, "mentions:show-x").await;
        fakes.clock.advance(HOUR);
    }
    // The first is now 24 hours old, and the second 23.
    fakes.clock.advance(22 * HOUR);
    let store = &fakes.context.store;
    let mut tasks = feature.tasks(&fakes.context);
    tokio::time::pause();
    let task = tokio::spawn(tasks.remove(0));
    // Paused time jumps ahead, so this takes no real time.
    for _ in 0..100 {
        if rows(store).await < 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(60 * 60)).await;
    }
    let left = "SELECT message_id FROM mentions_questions";
    let left = store.call(move |db| db.query_row(left, [], |row| row.get::<_, i64>(0)));
    assert_eq!(left.await.unwrap(), 501);

    fakes.clock.advance(HOUR);
    for _ in 0..100 {
        if rows(store).await == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(60 * 60)).await;
    }
    assert_eq!(rows(store).await, 0);
    let presses = "SELECT count(*) FROM mentions_presses";
    let presses = store.call(move |db| db.query_row(presses, [], |row| row.get::<_, u32>(0)));
    assert_eq!(presses.await.unwrap(), 0);
    assert!(!task.is_finished());
    task.abort();
}
