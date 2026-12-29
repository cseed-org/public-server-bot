//! Reads and checks the file with the answers.

use super::{Entry, Knowledge, Mistake};
use crate::features::mentions::{
    closest::{Closest, Words},
    words::Vocabulary,
};
use std::collections::{BTreeMap, BTreeSet};

/// Discord allows 2000 characters.
const LONGEST_ANSWER: usize = 1500;
/// The most wordings that one line can stand for, so that people can still check it.
const MOST_CHOICES: usize = 100;

const SAME_WORDS: &str = "Same words";
const NO_ANSWER: &str = "No clear answer";
const TOO_MANY: &str = "Too many questions";
const CLOSEST: &str = "Closest questions";
const HELP: &str = "Someone may need help";
const THREAD: &str = "Thread name";
/// Discord's limit for the name of a thread.
const LONGEST_NAME: usize = 100;
/// What a button can hold.
const LONGEST_QUESTION: usize = 80;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status<'a> {
    Draft,
    /// With the hash of what was approved.
    Approved(&'a str),
}

/// A `## ` heading and what is under it, with line numbers.
struct Section<'a> {
    line: usize,
    heading: &'a str,
    status: Option<(usize, Status<'a>)>,
    topic: Option<&'a str>,
    /// The lines that start with `- `.
    items: Vec<(usize, &'a str)>,
    answer: Option<(usize, String)>,
}

const fn mistake(line: usize, problem: &'static str) -> Mistake {
    Mistake { line, problem }
}

fn sections(text: &str) -> Result<Vec<Section<'_>>, Mistake> {
    let mut sections: Vec<Section<'_>> = Vec::new();
    for (line, content) in (1..).zip(text.lines()) {
        if let Some(heading) = content.strip_prefix("## ") {
            sections.push(Section {
                line,
                heading: heading.trim(),
                status: None,
                topic: None,
                items: Vec::new(),
                answer: None,
            });
            continue;
        }
        // Everything before the first heading explains the file to people.
        let Some(section) = sections.last_mut() else {
            continue;
        };
        if let Some((_, answer)) = &mut section.answer {
            answer.push_str(content.trim_end());
            answer.push('\n');
        } else if let Some(status) = content.strip_prefix("Status:") {
            let status = match status.trim().split_once(' ').unwrap_or((status.trim(), "")) {
                ("draft", "") => Status::Draft,
                ("approved", hash) => Status::Approved(hash),
                _ => return Err(mistake(line, "the status must be draft or approved")),
            };
            if section.status.replace((line, status)).is_some() {
                return Err(mistake(line, "there is already a status"));
            }
        } else if let Some(topic) = content.strip_prefix("Topic:") {
            if section.topic.replace(topic.trim()).is_some() {
                return Err(mistake(line, "there is already a topic"));
            }
        } else if let Some(item) = content.strip_prefix("- ") {
            section.items.push((line, item.trim()));
        } else if content.trim_end() == "Answer:" {
            section.answer = Some((line, String::new()));
        } else if !content.trim().is_empty() && !content.starts_with("Note:") {
            return Err(mistake(
                line,
                "this is not a status, a topic, a note, another wording or \"Answer:\"",
            ));
        }
    }
    Ok(sections)
}

fn check_answer(line: usize, answer: &str) -> Result<String, Mistake> {
    let answer = answer.trim();
    if answer.is_empty() {
        return Err(mistake(line, "the answer is empty"));
    }
    if answer.chars().count() > LONGEST_ANSWER {
        return Err(mistake(line, "the answer is longer than 1500 characters"));
    }
    if ["<@", "@everyone", "@here"]
        .iter()
        .any(|ping| answer.contains(ping))
    {
        return Err(mistake(line, "the answer must not mention anyone"));
    }
    if answer.contains("](") || answer.contains("http://") {
        return Err(mistake(
            line,
            "write links in full, starting with https://, so people see where they go",
        ));
    }
    Ok(answer.to_owned())
}

/// Writes out each choice in brackets: "a [b | c]" is "a b" and "a c".
fn choices(line: usize, wording: &str) -> Result<Vec<String>, Mistake> {
    let format = mistake(
        line,
        "write choices as [one | other], without brackets inside",
    );
    let mut written = vec![String::new()];
    let mut rest = wording;
    while let Some((before, after)) = rest.split_once('[') {
        let (inside, after) = after.split_once(']').ok_or(format)?;
        let choices: Vec<_> = inside.split('|').map(str::trim).collect();
        if choices.len() < 2 || choices.contains(&"") || inside.contains('[') {
            return Err(format);
        }
        written = written
            .iter()
            .flat_map(|start| choices.iter().map(move |choice| (start, choice)))
            .map(|(start, choice)| format!("{start}{before}{choice}"))
            .collect();
        if written.len() > MOST_CHOICES {
            return Err(mistake(line, "this stands for more than 100 wordings"));
        }
        rest = after;
    }
    if rest.contains([']', '|']) {
        return Err(format);
    }
    Ok(written.into_iter().map(|start| start + rest).collect())
}

/// A short name for exactly these texts. It finds changes, and is not a protection against
/// someone who wants to hide one: they could also write the new name. (FNV-1a, 64 bits.)
pub(super) fn hash<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for text in texts {
        // No text has this byte, so moving a word from one text to the next changes the hash.
        for byte in text.bytes().chain([0xff]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// Checks what every section with an answer needs. Approval covers the wordings, given by their
/// words, and the rules that decide what else matches them.
fn entry(
    section: &Section<'_>,
    wordings: &BTreeSet<Vec<String>>,
    vocabulary: &Vocabulary,
) -> Result<Entry, Mistake> {
    let (status_line, status) = section
        .status
        .ok_or(mistake(section.line, "the status is missing"))?;
    let (line, answer) = section
        .answer
        .as_ref()
        .ok_or(mistake(section.line, "\"Answer:\" is missing"))?;
    let answer = check_answer(*line, answer)?;
    let topic = section.topic.map(str::to_lowercase);
    let used: BTreeSet<_> = wordings.iter().flatten().cloned().collect();
    let words = wordings.iter().map(|words| words.join(" "));
    let rules: Vec<_> = if wordings.is_empty() {
        Vec::new() // One of the fixed replies, which answers no question.
    } else {
        words.chain(vocabulary.rules(&used)).collect()
    };
    let parts = [section.heading, topic.as_deref().unwrap_or(""), &answer];
    let hash = hash(parts.into_iter().chain(rules.iter().map(String::as_str)));
    let approved = status == Status::Approved(&hash);
    Ok(Entry {
        question: section.heading.to_owned(),
        line: section.line,
        approved,
        approval: format!("Status: approved {hash}"),
        stale: !approved && status != Status::Draft,
        status_line,
        topic,
        answer,
    })
}

/// Removes the section with this heading, which the file must have exactly once.
fn fixed_reply(
    sections: &mut Vec<Section<'_>>,
    heading: &str,
    missing: &'static str,
) -> Result<Entry, Mistake> {
    let position = sections
        .iter()
        .position(|section| section.heading == heading);
    let section = sections.remove(position.ok_or(mistake(1, missing))?);
    if section.topic.is_some() || !section.items.is_empty() {
        return Err(mistake(
            section.line,
            "this reply takes only a status and an answer",
        ));
    }
    entry(&section, &BTreeSet::new(), &Vocabulary::default())
}

fn vocabulary(sections: &mut Vec<Section<'_>>) -> Result<Vocabulary, Mistake> {
    let mut vocabulary = Vocabulary::default();
    for section in &*sections {
        let Some(topic) = section.topic else { continue };
        let topic = topic.to_lowercase();
        if topic.is_empty() || !topic.chars().all(char::is_alphanumeric) {
            return Err(mistake(section.line, "the topic must be one word"));
        }
        vocabulary.topics.insert(topic);
    }
    let Some(position) = sections
        .iter()
        .position(|section| section.heading == SAME_WORDS)
    else {
        return Ok(vocabulary);
    };
    for (line, item) in sections.remove(position).items {
        let format = mistake(line, "write it as \"word: other word, other words\"");
        let (word, others) = item.split_once(':').ok_or(format)?;
        let [word] = vocabulary.split(word).try_into().map_err(|_| format)?;
        for other in others.split(',') {
            let other = vocabulary.split(other);
            let known = |(known, to): &(Vec<String>, String)| {
                *known == other || other == [to.as_str()] || *known == [word.as_str()]
            };
            if other.is_empty() {
                return Err(format);
            }
            if other == [word.as_str()] || vocabulary.same.iter().any(known) {
                return Err(mistake(line, "one of these words is already listed"));
            }
            vocabulary.same.push((other, word.clone()));
        }
    }
    vocabulary
        .same
        .sort_by_key(|(other, _)| std::cmp::Reverse(other.len()));
    Ok(vocabulary)
}

impl Knowledge {
    /// Reads the file and stops at the first mistake. The format is explained in the file.
    pub fn parse(text: &str) -> Result<Self, Mistake> {
        let mut sections = sections(text)?;
        let mut headings = BTreeSet::new();
        for section in &sections {
            if !headings.insert(section.heading) {
                return Err(mistake(section.line, "this heading is already in the file"));
            }
        }
        let vocabulary = vocabulary(&mut sections)?;
        let no_answer = fixed_reply(
            &mut sections,
            NO_ANSWER,
            "the section \"No clear answer\" is missing",
        )?;
        let too_many = fixed_reply(
            &mut sections,
            TOO_MANY,
            "the section \"Too many questions\" is missing",
        )?;
        let closest_reply = fixed_reply(
            &mut sections,
            CLOSEST,
            "the section \"Closest questions\" is missing",
        )?;
        let help_reply = fixed_reply(
            &mut sections,
            HELP,
            "the section \"Someone may need help\" is missing",
        )?;
        let thread_name = fixed_reply(
            &mut sections,
            THREAD,
            "the section \"Thread name\" is missing",
        )?;
        let name = &thread_name.answer;
        if name.contains('\n') || name.chars().count() > LONGEST_NAME {
            return Err(mistake(
                thread_name.line,
                "the name must be one line of at most 100 characters",
            ));
        }

        let mut entries = Vec::new();
        let mut wordings: BTreeMap<Vec<String>, usize> = BTreeMap::new();
        let mut all_words = Vec::new();
        for (index, section) in sections.iter().enumerate() {
            if section.heading.chars().count() > LONGEST_QUESTION {
                return Err(mistake(
                    section.line,
                    "the question is longer than 80 characters, so no button can show it",
                ));
            }
            let topic = section.topic.map(str::to_lowercase);
            let mut own = BTreeSet::new();
            let mut written = vec![(section.line, section.heading.to_owned())];
            for (line, item) in &section.items {
                written.extend(choices(*line, item)?.into_iter().map(|item| (*line, item)));
            }
            for (line, wording) in written {
                let words = vocabulary.words(&wording);
                if words.is_empty() {
                    return Err(mistake(line, "this wording has no words that matter"));
                }
                if topic.as_ref().is_some_and(|topic| !words.contains(topic)) {
                    return Err(mistake(line, "this wording must name the topic"));
                }
                if *wordings.entry(words.clone()).or_insert(index) != index {
                    return Err(mistake(
                        line,
                        "another question already has a wording with the same words",
                    ));
                }
                own.insert(words);
            }
            let entry = entry(section, &own, &vocabulary)?;
            let answer = entry.answer.split_whitespace();
            let answer: Vec<_> = answer.filter(|word| !word.contains("://")).collect();
            all_words.push(Words {
                topic: entry.topic.clone(),
                wordings: own.into_iter().map(BTreeSet::from_iter).collect(),
                answer: vocabulary.words(&answer.join(" ")).into_iter().collect(),
            });
            entries.push(entry);
        }
        if entries.is_empty() {
            return Err(mistake(1, "there are no questions"));
        }
        Ok(Self {
            entries,
            no_answer,
            too_many,
            closest_reply,
            help_reply,
            thread_name,
            closest: Closest::new(all_words, &vocabulary.topics),
            vocabulary,
            longest: wordings.keys().map(Vec::len).max().unwrap_or(0),
            wordings,
        })
    }
}
