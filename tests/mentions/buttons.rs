//! The closest questions as buttons, and what a press does.

use super::*;

fn feature_with(answers: &str) -> Mentions {
    let knowledge = Knowledge::parse(&approve(answers)).unwrap();
    Mentions::new([Id::new(CHANNEL)].into(), false, knowledge)
}

#[tokio::test]
async fn the_closest_approved_questions_are_offered() {
    let (fakes, feature) = (Fakes::new(), feature(false));
    let reply = say(
        &feature,
        &fakes,
        500,
        "will alpha start tomorrow, private-words",
    )
    .await;
    assert_eq!(reply, "One of these?");
    let [(label, id)] = buttons(&fakes).try_into().unwrap();
    assert_eq!(label, "When does alpha start?");
    // The entry's ID, and nothing from the question.
    let hash = id.strip_prefix("mentions:show-").unwrap();
    assert!(
        hash.len() == 16 && u64::from_str_radix(hash, 16).is_ok(),
        "{id}"
    );

    say(&feature, &fakes, 501, "what starts today").await;
    assert_eq!(
        labels(&fakes),
        ["When does alpha start?", "When does beta start?"]
    );
    // A draft is never offered, not even when it is the closest.
    assert_eq!(
        say(&feature, &fakes, 502, "gamma open today").await,
        "Ask an officer."
    );
    assert_eq!(labels(&fakes), [""; 0]);
}

#[tokio::test]
async fn nothing_is_offered_before_officers_approve_the_text() {
    let answers = ANSWERS.replacen(
        "## Closest questions\nStatus: approved",
        "## Closest questions\nStatus: draft",
        1,
    );
    let fakes = Fakes::new();
    let reply = say(&feature_with(&answers), &fakes, 500, "alpha tomorrow").await;
    assert_eq!(reply, "Ask an officer.");
    assert_eq!(labels(&fakes), [""; 0]);
}

#[tokio::test]
async fn at_most_three_questions_are_offered() {
    let mut answers = ANSWERS.to_owned();
    for day in ["one", "two", "three", "four"] {
        answers +=
            &format!("\n## Is lunch served on day {day}?\nStatus: approved\nAnswer:\nYes.\n");
    }
    let fakes = Fakes::new();
    say(&feature_with(&answers), &fakes, 500, "lunch served?").await;
    assert_eq!(labels(&fakes).len(), 3);
}

#[tokio::test]
async fn a_press_answers_only_the_person_who_pressed() {
    for practice_mode in [false, true] {
        let fakes = Fakes::with_practice_mode(practice_mode);
        let feature = feature(false);
        let offered = Fakes::new();
        say(&feature, &offered, 500, "alpha tomorrow").await;
        let (_, id) = buttons(&offered).remove(0);
        assert_eq!(
            press(&feature, &fakes, 700, &id).await,
            ["Alpha starts at noon."]
        );
        // Discord sends it again.
        assert_eq!(press(&feature, &fakes, 700, &id).await, [""; 0]);
    }
}

#[tokio::test]
async fn a_withdrawn_or_unknown_entry_leads_to_an_officer() {
    let offered = Fakes::new();
    say(&feature(false), &offered, 500, "alpha tomorrow").await;
    let (_, id) = buttons(&offered).remove(0);
    let question = "## When does alpha start?\nStatus: ";
    let draft = ANSWERS.replacen(
        &format!("{question}approved"),
        &format!("{question}draft"),
        1,
    );
    let gone = ANSWERS.replacen("When does alpha start?", "What time is alpha?", 1);
    let fakes = Fakes::new();
    for (press_id, answers) in (700..).zip([&draft, &gone]) {
        assert_ne!(answers, ANSWERS);
        let answer = press(&feature_with(answers), &fakes, press_id, &id).await;
        assert_eq!(answer, ["Ask an officer."]);
    }
    let answer = press(&feature(false), &fakes, 710, "mentions:show-").await;
    assert_eq!(answer, ["Ask an officer."]);
}

#[tokio::test]
async fn presses_have_their_own_limit() {
    let mut fakes = Fakes::new();
    let feature = feature(false);
    say(&feature, &fakes, 500, "alpha tomorrow").await;
    let (_, id) = buttons(&fakes).remove(0);
    let mut presses = 700..;
    for _ in 0..PRESSES_PER_HOUR {
        let answer = press(&feature, &fakes, presses.next().unwrap(), &id).await;
        assert_eq!(answer, ["Alpha starts at noon."]);
    }
    // The limit survives a restart.
    fakes.context.store = Store::open(&fakes.dir.path().join("bot.sqlite3")).unwrap();
    for expected in [&["Later."][..], &[], &[]] {
        let answer = press(&feature, &fakes, presses.next().unwrap(), &id).await;
        assert_eq!(answer, expected);
    }
    // Someone else can still press, and questions are counted apart.
    let mut other = payloads::button(&id, true);
    other.id = Id::new(1);
    other.member.as_mut().unwrap().user.as_mut().unwrap().id = Id::new(401);
    let other = Incoming::Interaction(Arc::new(other));
    handle_press(&feature, &fakes, other).await;
    let Some(Effect::Response(response)) = fakes.world.effects().pop() else {
        panic!("no answer");
    };
    assert_eq!(
        response.data.unwrap().content.unwrap(),
        "Alpha starts at noon."
    );
    let asked = rows(&fakes.context.store).await;
    assert_eq!(asked, 1);
    fakes.clock.advance(HOUR);
    let answer = press(&feature, &fakes, presses.next().unwrap(), &id).await;
    assert_eq!(answer, ["Alpha starts at noon."]);
}
