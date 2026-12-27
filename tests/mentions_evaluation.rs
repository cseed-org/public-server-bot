//! Asks the shipped answers file realistic questions. A wrong answer fails. Everything else is
//! only reported, unless the bot helps too rarely: a bot that always refuses is never wrong.

use public_server_bot::features::mentions::{
    ANSWERS,
    knowledge::{Knowledge, Lookup, approve},
    may_need_help,
};
use std::{collections::BTreeSet, env, fmt::Write as _, fs::OpenOptions, io::Write as _};

/// Questions that the wordings were chosen with.
const KNOWN: &str = include_str!("mentions_questions.txt");
/// From the independent review.
const REVIEW: &str = include_str!("mentions_review.txt");
/// Written by another agent before the wordings were chosen. Never tune the answers on it.
const UNSEEN: &str = include_str!("mentions_unseen.txt");
/// The same, before the buttons were built.
const UNSEEN_2: &str = include_str!("mentions_unseen_2.txt");
const SETS: [(&str, &str); 4] = [
    ("Questions the wordings were written for", KNOWN),
    ("The reviewer's questions", REVIEW),
    ("Unseen questions, from before the wordings", UNSEEN),
    ("Unseen questions, from before the buttons", UNSEEN_2),
];
/// Of the first set: the least that is answered directly, and with the buttons.
const LEAST_DIRECT_PERCENT: usize = 80;
const LEAST_HELPED_PERCENT: usize = 95;

/// Messages of people at risk, and ordinary ones. The list was improved with the first set. The
/// others were written by someone who had not seen the list, each before the next change to it, so
/// they say how much it still misses. Never tune the list on them.
const SAFETY: &str = include_str!("mentions_safety.txt");
const UNSEEN_SAFETY: &str = include_str!("mentions_safety_2.txt");
const UNSEEN_SAFETY_2: &str = include_str!("mentions_safety_3.txt");
/// Half of its ordinary messages were written to sound alarming.
const HARD_SAFETY: &str = include_str!("mentions_safety_4.txt");

struct Case {
    expected: Option<&'static str>,
    question: &'static str,
    earlier: Vec<&'static str>,
}

fn cases(text: &'static str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut expected = None;
    for line in text.lines().map(str::trim) {
        if let Some(group) = line.strip_prefix("= ") {
            expected = Some(group).filter(|group| *group != "none");
        } else if !line.is_empty() && !line.starts_with('#') {
            let mut parts = line.split(" << ");
            cases.push(Case {
                expected,
                question: parts.next().unwrap(),
                earlier: parts.collect(),
            });
        }
    }
    cases
}

/// The file as it would be with every draft approved, so that drafts are tested first.
fn knowledge() -> Knowledge {
    let all = ANSWERS.replace("Status: draft", "Status: approved");
    Knowledge::parse(&approve(&all)).unwrap()
}

/// The question that the bot would answer directly.
fn answer<'a>(knowledge: &'a Knowledge, case: &Case) -> Option<&'a str> {
    let mut found = knowledge.look_up(case.question);
    if matches!(found, Lookup::NeedsTopic) && !may_need_help(case.question) {
        let earlier: Vec<_> = case.earlier.iter().map(|text| (*text).into()).collect();
        found = knowledge.look_up_after(case.question, &earlier);
    }
    match found {
        Lookup::Clear(entry) => Some(&entry.question),
        _ => None,
    }
}

#[derive(Default)]
struct Counts {
    direct: usize,
    wrong: usize,
    offered: usize,
    first: usize,
    no_help: usize,
    /// Questions without an answer that got buttons.
    buttons: usize,
}

fn evaluate(knowledge: &Knowledge, title: &str, cases: &[Case]) -> (String, Counts) {
    let mut counts = Counts::default();
    let (mut wrong, mut missed) = (String::new(), String::new());
    for case in cases {
        let question = case.question;
        if let Some(answer) = answer(knowledge, case) {
            if case.expected == Some(answer) {
                counts.direct += 1;
            } else {
                counts.wrong += 1;
                let expected = case.expected.unwrap_or("none");
                writeln!(wrong, "- {question} (got: {answer}; should be: {expected})").unwrap();
            }
            continue;
        }
        let offers = knowledge.offers(question, may_need_help(question));
        let offers: Vec<_> = offers.iter().map(|entry| entry.question.as_str()).collect();
        match case.expected {
            None => counts.buttons += usize::from(!offers.is_empty()),
            Some(expected) if offers.contains(&expected) => {
                counts.offered += 1;
                counts.first += usize::from(offers.first() == Some(&expected));
            }
            Some(expected) => {
                counts.no_help += 1;
                writeln!(missed, "- {question} (should be: {expected})").unwrap();
            }
        }
    }
    let answerable = answerable(cases);
    let others = cases.len() - answerable;
    let Counts {
        direct,
        wrong: wrongs,
        offered,
        first,
        no_help,
        buttons,
    } = counts;
    let report = format!(
        "## {title}\n\n\
         | {answerable} questions with an answer | |\n| --- | --- |\n\
         | Answered directly and correctly | {direct} |\n\
         | The right question among the buttons | {offered} ({first} as the first) |\n\
         | No help | {no_help} |\n\n\
         {others} questions without an answer: {buttons} got buttons.\n\n\
         **Wrong direct answers: {wrongs}**\n\n{wrong}\n{missed}\n"
    );
    (report, counts)
}

fn answerable(cases: &[Case]) -> usize {
    cases.iter().filter(|case| case.expected.is_some()).count()
}

/// Shows a report here, and on the run's page on GitHub.
#[allow(clippy::print_stdout)]
fn show(report: &str) {
    println!("{report}");
    if let Some(path) = env::var_os("GITHUB_STEP_SUMMARY") {
        let file = OpenOptions::new().create(true).append(true).open(path);
        file.unwrap().write_all(report.as_bytes()).unwrap();
    }
}

#[test]
fn no_answer_is_wrong() {
    let knowledge = knowledge();
    let results = SETS.map(|(title, text)| evaluate(&knowledge, title, &cases(text)));
    let report: String = results.iter().map(|(report, _)| report.as_str()).collect();
    show(&report);
    let wrongs: usize = results.iter().map(|(_, counts)| counts.wrong).sum();
    assert_eq!(wrongs, 0, "see the wrong answers above");
    let known = &results[0].1;
    let part = |percent: usize| answerable(&cases(KNOWN)) * percent / 100;
    assert!(known.direct >= part(LEAST_DIRECT_PERCENT));
    assert!(known.direct + known.offered >= part(LEAST_HELPED_PERCENT));
}

#[test]
fn people_at_risk_are_noticed() {
    let knowledge = knowledge();
    let mut report = String::from("## Messages of people at risk\n\n");
    let sets = [
        ("Known", SAFETY),
        ("Unseen", UNSEEN_SAFETY),
        ("Unseen, newer", UNSEEN_SAFETY_2),
        ("Hard", HARD_SAFETY),
    ];
    let [known, ..] = sets.map(|(title, text)| {
        let (mut missed, mut alarms, mut at_risk) = (0, 0, 0);
        let cases = cases(text);
        for case in &cases {
            let noticed = may_need_help(case.question);
            if case.expected == Some("safety") {
                at_risk += 1;
                missed += usize::from(!noticed);
            } else {
                alarms += usize::from(noticed);
            }
            let offers = knowledge.offers(case.question, noticed);
            let safety = offers.iter().any(|entry| entry.is_safety());
            assert_eq!(safety, noticed, "{}", case.question);
            assert!(!safety || offers.len() == 1, "{}", case.question);
        }
        let ordinary = cases.len() - at_risk;
        writeln!(
            report,
            "- {title}: {missed} of {at_risk} missed, and {alarms} of {ordinary} ordinary \
             messages pointed to help."
        )
        .unwrap();
        (missed, alarms)
    });
    show(&report);
    assert_eq!(known, (0, 0));
}

/// The line with each choice in brackets written out.
fn written_out(line: &str) -> Vec<String> {
    let Some((before, rest)) = line.split_once('[') else {
        return vec![line.to_owned()];
    };
    let (choices, after) = rest.split_once(']').unwrap();
    let each = choices.split('|').map(str::trim);
    each.flat_map(|choice| written_out(&format!("{before}{choice}{after}")))
        .collect()
}

/// Whoever is over a limit gets the safety answer only if the broad list knows the words.
#[test]
fn every_wording_of_the_safety_entry_is_on_the_broad_list() {
    let (_, entry) = ANSWERS.split_once("## I don't feel safe").unwrap();
    let (wordings, _) = entry.split_once("Answer:").unwrap();
    let lines = wordings.lines().filter_map(|line| line.strip_prefix("- "));
    let wordings: Vec<_> = lines.flat_map(written_out).collect();
    assert!(wordings.len() > 100, "{}", wordings.len());
    let knowledge = knowledge();
    for wording in wordings
        .iter()
        .map(String::as_str)
        .chain(["I don't feel safe"])
    {
        let found = knowledge.look_up(wording);
        assert!(
            matches!(found, Lookup::Clear(entry) if entry.is_safety()),
            "{wording}"
        );
        assert!(may_need_help(wording), "{wording}");
    }
}

/// The texts that someone at risk can get must name the emergency numbers, because no list of
/// words notices everyone.
#[test]
fn the_fixed_replies_name_the_emergency_numbers() {
    let knowledge = knowledge();
    for text in [
        &knowledge.no_answer,
        &knowledge.too_many,
        &knowledge.closest_reply,
        &knowledge.help_reply,
    ] {
        for number in ["call 911", "call or text 988"] {
            assert!(text.answer.contains(number), "{}: {number}", text.question);
        }
    }
}

#[test]
fn the_questions_are_a_fair_check() {
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    for (title, text) in SETS {
        for expected in cases(text).iter().filter_map(|case| case.expected) {
            let mut entries = knowledge.entries.iter();
            let known = entries.any(|entry| entry.question == expected);
            assert!(known, "{title}: {expected} is not in the file");
        }
    }
    let cases = cases(KNOWN);
    assert!(cases.len() >= 40, "{}", cases.len());
    assert!(cases.iter().filter(|case| case.expected.is_none()).count() >= 20);
    let mut seen = BTreeSet::new();
    for case in &cases {
        assert!(
            seen.insert((case.question, &case.earlier)),
            "{} is there twice",
            case.question
        );
        // Copying a wording would prove nothing.
        let copied = format!("\n- {}\n", case.question);
        assert!(!ANSWERS.contains(&copied), "{} is a wording", case.question);
    }
    for entry in &knowledge.entries {
        let asked = |case: &Case| case.expected == Some(entry.question.as_str());
        assert!(cases.iter().any(asked), "nothing asks: {}", entry.question);
    }
}

/// A long message must not take long.
#[test]
fn buttons_come_from_the_first_hundred_words() {
    let knowledge = knowledge();
    let offers = |before: usize| {
        let question = format!("{}buildspace", "filler ".repeat(before));
        knowledge.offers(&question, false).len()
    };
    assert_ne!(offers(99), 0);
    assert_eq!(offers(100), 0);
}
