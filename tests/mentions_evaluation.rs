//! Asks the shipped answers file realistic questions. A wrong answer fails. A refusal is only
//! reported, unless there are too many: a bot that always refuses is never wrong.

use public_server_bot::features::mentions::{
    ANSWERS,
    knowledge::{Knowledge, Lookup},
};
use std::{collections::BTreeSet, env, fmt::Write as _, fs::OpenOptions, io::Write as _};

const CASES: &str = include_str!("mentions_questions.txt");
const MOST_REFUSED_PERCENT: usize = 20;

struct Case {
    expected: Option<&'static str>,
    question: &'static str,
    earlier: Vec<&'static str>,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut expected = None;
    for line in CASES.lines().map(str::trim) {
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
        Lookup::Clear(found) => Some(&found.entry.question),
        _ => None,
    }
}

#[test]
#[allow(clippy::print_stdout)] // The report.
fn no_answer_is_wrong() {
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    let cases = cases();
    let (mut wrong, mut refused) = (String::new(), String::new());
    let (mut wrongs, mut refusals) = (0, 0);
    for case in &cases {
        let answer = answer(&knowledge, case);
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
    let answerable = cases.iter().filter(|case| case.expected.is_some()).count();
    let report = format!(
        "## Answers to @mentions\n\n{} questions, {answerable} of them answerable.\n\n\
         **Wrong answers: {wrongs}**\n\n{wrong}\n\
         **Unnecessary refusals: {refusals} of {answerable}**\n\n{refused}\n",
        cases.len()
    );
    println!("{report}");
    // Shown on the run's page on GitHub.
    if let Some(path) = env::var_os("GITHUB_STEP_SUMMARY") {
        let file = OpenOptions::new().create(true).append(true).open(path);
        file.unwrap().write_all(report.as_bytes()).unwrap();
    }
    assert_eq!(wrongs, 0, "wrong answers:\n{wrong}");
    assert!(
        refusals * 100 <= answerable * MOST_REFUSED_PERCENT,
        "too many refusals:\n{refused}"
    );
}

#[test]
fn the_questions_are_a_fair_check() {
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    let cases = cases();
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
        if let Some(expected) = case.expected {
            let known = |entry: &&str| *entry == expected;
            let mut questions = knowledge
                .entries
                .iter()
                .map(|entry| entry.question.as_str());
            assert!(
                questions.any(|entry| known(&entry)),
                "{expected} is not in the file"
            );
        }
    }
    for entry in &knowledge.entries {
        let asked = |case: &Case| case.expected == Some(entry.question.as_str());
        assert!(cases.iter().any(asked), "nothing asks: {}", entry.question);
    }
}
