//! Matching rules that hold for any question. The seed is fixed, so every run tries the same.

use proptest::{
    prelude::*,
    sample::select,
    test_runner::{Config, RngSeed},
};
use public_server_bot::features::mentions::{
    ANSWERS,
    knowledge::{Knowledge, Lookup},
};
use std::sync::LazyLock;

const PROGRAMS: [&str; 4] = ["buildspace", "buildher", "launchpad", "saturdays"];

static KNOWLEDGE: LazyLock<Knowledge> = LazyLock::new(|| Knowledge::parse(ANSWERS).unwrap());

/// The question that is answered.
fn found(lookup: Lookup<'_>) -> Option<&str> {
    match lookup {
        Lookup::Clear(entry) => Some(&entry.question),
        _ => None,
    }
}

fn ask(question: &str) -> Option<&str> {
    found(KNOWLEDGE.look_up(question))
}

/// Plain words from the file, so that many questions come close to an entry.
fn words() -> impl Strategy<Value = Vec<&'static str>> {
    let plain = |word: &&str| word.bytes().all(|byte| byte.is_ascii_alphabetic());
    let words: Vec<_> = ANSWERS.split_whitespace().filter(plain).collect();
    prop::collection::vec(select(words), 0..5)
}

/// One of the wordings in the file, without those that hold a choice.
fn wording() -> impl Strategy<Value = &'static str> {
    let wordings = |line: &'static str| {
        let line = line.strip_prefix("- ")?;
        (!line.contains('[')).then_some(line)
    };
    let start = ANSWERS.find("## What is cseed?").unwrap();
    let all: Vec<_> = ANSWERS[start..].lines().filter_map(wordings).collect();
    select(all)
}

/// Anything a person could send.
fn message() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        select(PROGRAMS.to_vec()).prop_map(str::to_owned),
        words().prop_map(|words| words.join(" ")),
        select(vec![
            "<@",
            "<@100>",
            "@everyone",
            "## ",
            "Answer:",
            "\u{200b}",
            "\u{e0041}"
        ])
        .prop_map(str::to_owned),
        any::<String>(),
    ];
    prop::collection::vec(piece, 0..4).prop_map(|pieces| pieces.join(" "))
}

proptest! {
    #![proptest_config(Config {
        cases: 2000,
        rng_seed: RngSeed::Fixed(1),
        failure_persistence: None,
        ..Config::default()
    })]

    #[test]
    fn every_wording_gets_its_answer_until_an_unknown_word_is_added(
        wording in wording(),
        unknown in "zz[a-z]{3,8}zz",
    ) {
        let entry = KNOWLEDGE.entries.iter().find(|entry| {
            ask(wording).is_some_and(|question| question == entry.question)
        });
        prop_assert!(entry.is_some());
        let changed = format!("{wording} {unknown}");
        prop_assert_eq!(ask(&changed), None);
    }

    /// Case, punctuation and greetings change nothing. A person who is mentioned does.
    #[test]
    fn only_the_words_decide(words in words()) {
        let question = words.join(" ");
        let expected = ask(&question);
        let shouted = question.to_uppercase();
        prop_assert_eq!(ask(&shouted), expected);
        let decorated = format!("hey!! {}?!", words.join(" ... "));
        prop_assert_eq!(ask(&decorated), expected);
        let about_a_person = format!("{question} <@400>");
        prop_assert_eq!(ask(&about_a_person), None);
    }

    /// Whatever was said before, the result is what the question gives with one program's name
    /// added, or no answer.
    #[test]
    fn earlier_messages_only_add_a_program(
        question in select(vec!["when does it start", "how do I apply", "where is it", "who"]),
        earlier in prop::collection::vec(message(), 0..10),
    ) {
        let earlier: Vec<_> = earlier.into_iter().map(Into::into).collect();
        let result = found(KNOWLEDGE.look_up_after(question, &earlier));
        let words: Vec<_> = question.split(' ').filter(|word| *word != "it").collect();
        // The name can stand at any place.
        let named = |program: &&str| {
            let mut questions = Vec::new();
            for place in 0..=words.len() {
                let (start, end) = words.split_at(place);
                for before in ["", "at", "for", "in", "of", "to"] {
                    let (start, end) = (start.join(" "), end.join(" "));
                    questions.push(format!("{start} {before} {program} {end}"));
                }
            }
            questions
        };
        let mut named = PROGRAMS.iter().flat_map(named);
        prop_assert!(result.is_none() || named.any(|question| ask(&question) == result));
    }
}
