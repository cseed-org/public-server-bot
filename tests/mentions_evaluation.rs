//! Asks the shipped answers file realistic questions. A wrong answer fails. A refusal is only
//! reported, unless there are too many: a bot that always refuses is never wrong.

use public_server_bot::features::mentions::{
    ANSWERS,
    knowledge::{Knowledge, Lookup},
};
use std::{collections::BTreeSet, env, fmt::Write as _, fs::OpenOptions, io::Write as _};

/// Questions that the wordings were chosen with.
const KNOWN: &str = include_str!("mentions_questions.txt");
/// From the independent review.
const REVIEW: &str = include_str!("mentions_review.txt");
/// Written by another agent before the wordings were chosen. Never tune the answers on it.
const UNSEEN: &str = include_str!("mentions_unseen.txt");
const SETS: [(&str, &str); 3] = [
    ("Questions the wordings were written for", KNOWN),
    ("The reviewer's questions", REVIEW),
    ("Unseen questions", UNSEEN),
];
/// In the first set.
const MOST_REFUSED_PERCENT: usize = 20;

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

/// The question that the bot would answer. Drafts count, so that they are tested before
/// officers approve them.
fn answer<'a>(knowledge: &'a Knowledge, case: &Case) -> Option<&'a str> {
    let mut found = knowledge.look_up(case.question);
    if matches!(found, Lookup::NeedsTopic) {
        let earlier: Vec<_> = case.earlier.iter().map(|text| (*text).into()).collect();
        found = knowledge.look_up_after(case.question, &earlier);
    }
    match found {
        Lookup::Clear(entry) => Some(&entry.question),
        _ => None,
    }
}

/// The report, and how many answers were wrong and how many were refused.
fn evaluate(knowledge: &Knowledge, title: &str, cases: &[Case]) -> (String, usize, usize) {
    let (mut wrong, mut refused) = (String::new(), String::new());
    let (mut wrongs, mut refusals) = (0, 0);
    for case in cases {
        let answer = answer(knowledge, case);
        let question = case.question;
        match (case.expected, answer) {
            (expected, answer) if expected == answer => {}
            (Some(expected), None) => {
                refusals += 1;
                writeln!(refused, "- {question} (should be: {expected})").unwrap();
            }
            (expected, answer) => {
                wrongs += 1;
                let (expected, answer) = (expected.unwrap_or("none"), answer.unwrap_or("none"));
                writeln!(wrong, "- {question} (got: {answer}; should be: {expected})").unwrap();
            }
        }
    }
    let answerable = answerable(cases);
    let report = format!(
        "## {title}\n\n{} questions, {answerable} of them answerable.\n\n\
         **Wrong answers: {wrongs}**\n\n{wrong}\n\
         **Unnecessary refusals: {refusals} of {answerable}**\n\n{refused}\n",
        cases.len()
    );
    (report, wrongs, refusals)
}

fn answerable(cases: &[Case]) -> usize {
    cases.iter().filter(|case| case.expected.is_some()).count()
}

#[test]
#[allow(clippy::print_stdout)] // The report.
fn no_answer_is_wrong() {
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    let results = SETS.map(|(title, text)| evaluate(&knowledge, title, &cases(text)));
    let report: String = results.iter().map(|(report, ..)| report.as_str()).collect();
    println!("{report}");
    // Shown on the run's page on GitHub.
    if let Some(path) = env::var_os("GITHUB_STEP_SUMMARY") {
        let file = OpenOptions::new().create(true).append(true).open(path);
        file.unwrap().write_all(report.as_bytes()).unwrap();
    }
    let wrongs: usize = results.iter().map(|(_, wrongs, _)| wrongs).sum();
    assert_eq!(wrongs, 0, "see the wrong answers above");
    let refusals = results[0].2;
    let most = answerable(&cases(KNOWN)) * MOST_REFUSED_PERCENT / 100;
    assert!(refusals <= most, "{refusals} refusals, more than {most}");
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
