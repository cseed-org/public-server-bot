//! The officers' answers: reads and checks the file, and picks the answer to a question.
//!
//! A question gets an answer only when every word that matters in it is also in one of the
//! entry's wordings. The confidence is how much of that wording the question covers. Rare words
//! count more: missing "idea" matters, missing a word that many entries share hardly does.

use super::words::Vocabulary;
use secrecy::{ExposeSecret as _, SecretString};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// The least confidence that gives an answer, from 0 to 1. At 0.75, "where is launchpad?" got the
/// answer to "where do I apply for launchpad?".
pub const THRESHOLD: f64 = 0.85;
/// Discord allows 2000 characters.
const LONGEST_ANSWER: usize = 1500;

const SAME_WORDS: &str = "Same words";
const NO_ANSWER: &str = "No clear answer";
const TOO_MANY: &str = "Too many questions";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The first wording, as written.
    pub question: String,
    /// Where it is in the file. The logs name only this, because the question can be close to
    /// what someone wrote.
    pub line: usize,
    /// Whether officers approved it. A draft is never posted.
    pub approved: bool,
    /// The program it is about. The question or the conversation must name it.
    pub topic: Option<String>,
    pub answer: String,
    wordings: Vec<BTreeSet<String>>,
}

#[derive(Debug)]
pub struct Knowledge {
    pub entries: Vec<Entry>,
    /// Sent when no answer is clear.
    pub no_answer: Entry,
    /// Sent once to someone who asks too often.
    pub too_many: Entry,
    vocabulary: Vocabulary,
    /// How many entries use each word.
    uses: BTreeMap<String, u32>,
}

/// Why an entry was picked.
#[derive(Clone, Copy, Debug)]
pub struct Match<'a> {
    pub entry: &'a Entry,
    pub confidence: f64,
}

#[derive(Clone, Copy, Debug)]
pub enum Lookup<'a> {
    Clear(Match<'a>),
    /// It would be clear if the conversation named a program.
    NeedsTopic,
    Unclear,
}

/// What is wrong with the file, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mistake {
    pub line: usize,
    pub problem: &'static str,
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.problem)
    }
}

impl std::error::Error for Mistake {}

/// A `## ` heading and what is under it, with line numbers.
struct Section<'a> {
    line: usize,
    heading: &'a str,
    status: Option<bool>,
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
            let approved = match status.trim() {
                "approved" => true,
                "draft" => false,
                _ => return Err(mistake(line, "the status must be draft or approved")),
            };
            if section.status.replace(approved).is_some() {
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
        } else if !content.trim().is_empty() {
            return Err(mistake(
                line,
                "this is not a status, a topic, another wording or \"Answer:\"",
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

/// Checks what every section with an answer needs. The wordings are added later.
fn entry(section: &Section<'_>) -> Result<Entry, Mistake> {
    let approved = section
        .status
        .ok_or(mistake(section.line, "the status is missing"))?;
    let (line, answer) = section
        .answer
        .as_ref()
        .ok_or(mistake(section.line, "\"Answer:\" is missing"))?;
    Ok(Entry {
        question: section.heading.to_owned(),
        line: section.line,
        approved,
        topic: section.topic.map(str::to_lowercase),
        answer: check_answer(*line, answer)?,
        wordings: Vec::new(),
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
    entry(&section)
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

        let mut entries = Vec::new();
        let mut owners: BTreeMap<BTreeSet<String>, usize> = BTreeMap::new();
        for (index, section) in sections.iter().enumerate() {
            let mut entry = entry(section)?;
            let heading = (section.line, section.heading);
            for (line, wording) in std::iter::once(heading).chain(section.items.iter().copied()) {
                let words = vocabulary.words(wording);
                if words.is_empty() {
                    return Err(mistake(line, "this wording has no words that matter"));
                }
                if entry
                    .topic
                    .as_ref()
                    .is_some_and(|topic| !words.contains(topic))
                {
                    return Err(mistake(line, "this wording must name the topic"));
                }
                if *owners.entry(words.clone()).or_insert(index) != index {
                    return Err(mistake(
                        line,
                        "another question already has a wording with the same words",
                    ));
                }
                if !entry.wordings.contains(&words) {
                    entry.wordings.push(words);
                }
            }
            entries.push(entry);
        }
        if entries.is_empty() {
            return Err(mistake(1, "there are no questions"));
        }

        let mut uses = BTreeMap::new();
        for entry in &entries {
            let words: BTreeSet<_> = entry.wordings.iter().flatten().collect();
            for word in words {
                *uses.entry(word.clone()).or_default() += 1;
            }
        }
        Ok(Self {
            entries,
            no_answer,
            too_many,
            vocabulary,
            uses,
        })
    }

    /// Looks for the answer with the question alone.
    #[must_use]
    pub fn look_up(&self, question: &str) -> Lookup<'_> {
        let words = self.vocabulary.words(question);
        let found = self.pick(&words).map_or(Lookup::Unclear, Lookup::Clear);
        let helps = |topic: &String| self.pick(&with(&words, topic)).is_some();
        // A greeting asks nothing, and a question that names a program needs no other.
        let open = !words.is_empty() && self.topics_in(&words).next().is_none();
        // "Who can join it?" looks clear, but "it" may be a program.
        let settled = matches!(found, Lookup::Clear(_)) && !self.vocabulary.refers_back(question);
        if open && !settled && self.vocabulary.topics.iter().any(helps) {
            Lookup::NeedsTopic
        } else {
            found
        }
    }

    /// Looks again with the program that the conversation is about. Earlier messages, newest
    /// first, give only that: the first one that names a program decides, if it names just one.
    #[must_use]
    pub fn look_up_after(&self, question: &str, earlier: &[SecretString]) -> Lookup<'_> {
        for message in earlier {
            let said = self.vocabulary.words(message.expose_secret());
            let mut topics = self.topics_in(&said);
            let Some(topic) = topics.next() else { continue };
            if topics.next().is_some() {
                break;
            }
            let words = with(&self.vocabulary.words(question), topic);
            return self.pick(&words).map_or(Lookup::Unclear, Lookup::Clear);
        }
        Lookup::Unclear
    }

    fn topics_in<'a>(&'a self, words: &'a BTreeSet<String>) -> impl Iterator<Item = &'a String> {
        self.vocabulary.topics.intersection(words)
    }

    /// The entry with every word of the question. If several reach the threshold, only one with
    /// exactly the same words is clear, and no two entries have the same words.
    fn pick(&self, words: &BTreeSet<String>) -> Option<Match<'_>> {
        if words.is_empty() {
            return None;
        }
        if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.wordings.contains(words))
        {
            let confidence = 1.0;
            return Some(Match { entry, confidence });
        }
        let mut close = self.entries.iter().filter_map(|entry| {
            let named = entry
                .topic
                .as_ref()
                .is_none_or(|topic| words.contains(topic));
            let confidence = self.confidence(words, entry);
            (named && confidence >= THRESHOLD).then_some(Match { entry, confidence })
        });
        let found = close.next()?;
        close.next().is_none().then_some(found)
    }

    fn confidence(&self, words: &BTreeSet<String>, entry: &Entry) -> f64 {
        let weight = |words: &BTreeSet<String>| -> f64 {
            words
                .iter()
                .map(|word| 1.0 / f64::from(self.uses.get(word).copied().unwrap_or(1)))
                .sum()
        };
        entry
            .wordings
            .iter()
            .filter(|wording| words.is_subset(wording))
            .map(|wording| weight(words) / weight(wording))
            .fold(0.0, f64::max)
    }
}

fn with(words: &BTreeSet<String>, word: &str) -> BTreeSet<String> {
    let mut words = words.clone();
    words.insert(word.to_owned());
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLIES: &str = "\
# Title

Explains the file. - not a wording

## No clear answer
Status: approved
Answer:
Ask an officer.

## Too many questions
Status: approved
Answer:
Later.

## Same words
- join: sign up, register
- alpha: al pha
";

    fn file(entries: &str) -> String {
        format!("{REPLIES}\n{entries}")
    }

    fn problem(text: &str) -> String {
        Knowledge::parse(text).unwrap_err().to_string()
    }

    const TWO: &str = "\
## When does alpha open its doors?
Status: approved
Topic: alpha
- alpha opening doors time
Answer:
Alpha line one.

Line two.

## When does beta open its doors?
Status: draft
Topic: beta
Answer:
Beta.

## Do I need an idea to join?
Status: approved
Answer:
No.
";

    fn found(knowledge: &Knowledge, question: &str) -> Option<String> {
        match knowledge.look_up(question) {
            Lookup::Clear(found) => Some(found.entry.answer.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_file_is_read() {
        let knowledge = Knowledge::parse(&file(TWO)).unwrap();
        assert_eq!(knowledge.entries.len(), 3);
        assert_eq!(knowledge.entries[0].answer, "Alpha line one.\n\nLine two.");
        assert!(knowledge.entries[0].approved && !knowledge.entries[1].approved);
        assert_eq!(knowledge.no_answer.answer, "Ask an officer.");
        // The same with Windows line endings.
        let windows = Knowledge::parse(&file(TWO).replace('\n', "\r\n")).unwrap();
        assert_eq!(windows.entries, knowledge.entries);
    }

    #[test]
    fn a_question_is_matched_by_its_words() {
        let knowledge = Knowledge::parse(&file(TWO)).unwrap();
        let alpha = Some("Alpha line one.\n\nLine two.".to_owned());
        assert_eq!(found(&knowledge, "when does AL PHA open its door??"), alpha);
        assert_eq!(
            found(&knowledge, "do i need an idea to register"),
            Some("No.".into())
        );
        // One word that no wording has is enough to refuse.
        assert_eq!(
            found(&knowledge, "when does alpha open its back doors"),
            None
        );
        // The word that sets the entry apart is missing.
        assert_eq!(found(&knowledge, "do I need to join"), None);
        assert_eq!(found(&knowledge, "alpha"), None);
        assert_eq!(found(&knowledge, "hello"), None);
    }

    #[test]
    fn a_missing_common_word_lowers_the_confidence_only_a_little() {
        let mut entries = String::new();
        for heading in ["alpha one rare", "alpha two", "alpha three", "alpha four"] {
            entries += &format!("## {heading}\nStatus: approved\nAnswer:\n{heading}\n\n");
        }
        let knowledge = Knowledge::parse(&file(&entries)).unwrap();
        let Lookup::Clear(found) = knowledge.look_up("one rare") else {
            panic!("not clear");
        };
        assert_eq!(found.entry.answer, "alpha one rare");
        assert!((found.confidence - 2.0 / 2.25).abs() < 1e-9);
        assert!(matches!(knowledge.look_up("alpha rare"), Lookup::Unclear));
    }

    #[test]
    fn a_word_like_it_asks_for_the_conversation() {
        let entries = "\
## who can join
Status: approved
Answer:
Club.

## who can join alpha
Status: approved
Topic: alpha
Answer:
Alpha.
";
        let knowledge = Knowledge::parse(&file(entries)).unwrap();
        assert_eq!(found(&knowledge, "who can join?"), Some("Club.".into()));
        let question = "who can join it?";
        assert!(matches!(knowledge.look_up(question), Lookup::NeedsTopic));
        let Lookup::Clear(found) = knowledge.look_up_after(question, &["alpha!".into()]) else {
            panic!("not clear");
        };
        assert_eq!(found.entry.answer, "Alpha.");
    }

    #[test]
    fn earlier_messages_only_name_the_program() {
        let knowledge = Knowledge::parse(&file(TWO)).unwrap();
        let question = "when does it open its doors?";
        assert!(matches!(knowledge.look_up(question), Lookup::NeedsTopic));
        // Nothing to find out: a greeting, an unknown word, or a program that is already named.
        for other in ["hi", "when does lunch open its doors", "alpha hours"] {
            assert!(
                matches!(knowledge.look_up(other), Lookup::Unclear),
                "{other}"
            );
        }
        let after = |earlier: &[&str]| {
            let earlier: Vec<_> = earlier.iter().map(|text| (*text).into()).collect();
            match knowledge.look_up_after(question, &earlier) {
                Lookup::Clear(found) => Some(found.entry.answer.as_str()),
                _ => None,
            }
        };
        assert_eq!(after(&["lol", "beta is fun", "alpha"]), Some("Beta."));
        assert_eq!(after(&["alpha or beta?", "beta"]), None);
        assert_eq!(after(&["nothing"]), None);
        assert_eq!(after(&[]), None);
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        let good = "## Alpha?\nStatus: draft\nAnswer:\nYes.\n";
        let long = format!("## Alpha?\nStatus: draft\nAnswer:\n{}\n", "x".repeat(1501));
        let first = REPLIES.lines().count() + 2;
        for (entries, line, expected) in [
            ("", 1, "no questions"),
            ("## Alpha?\nAnswer:\nYes.", first, "status is missing"),
            ("## Alpha?\nStatus: ok\n", first + 1, "draft or approved"),
            (
                "## Alpha?\nStatus: draft\nStatus: draft",
                first + 2,
                "already a status",
            ),
            (
                "## Alpha?\nTopic: a\nTopic: a",
                first + 2,
                "already a topic",
            ),
            ("## Alpha?\nTopic: a b\n", first, "one word"),
            (
                "## Alpha?\nStatus: draft\n",
                first,
                "\"Answer:\" is missing",
            ),
            ("## Alpha?\nStatus: draft\nAnswer:\n\n", first + 2, "empty"),
            (&long, first + 2, "longer"),
            (
                "## Alpha?\nStatus: draft\nAnswer:\n@here",
                first + 2,
                "mention",
            ),
            (
                "## Alpha?\nStatus: draft\nAnswer:\n[a](https://b)",
                first + 2,
                "links in full",
            ),
            ("## Alpha?\nhello\n", first + 1, "this is not"),
            ("## Is it?\nStatus: draft\nAnswer:\nYes.", first, "no words"),
            (
                "## Alpha?\nTopic: beta\nStatus: draft\nAnswer:\nYes.",
                first,
                "name the topic",
            ),
            (&format!("{good}{good}"), first + 4, "already in the file"),
            (
                &format!("{good}{}", good.replace("Al", "The al")),
                first + 4,
                "same words",
            ),
        ] {
            let text = problem(&file(entries));
            assert!(
                text.starts_with(&format!("line {line}: ")),
                "{entries}: {text}"
            );
            assert!(text.contains(expected), "{entries}: {text}");
        }
        for heading in ["No clear answer", "Too many questions"] {
            let text = problem(&file(good).replace(heading, "Other"));
            assert!(text.contains(heading), "{text}");
        }
        let extra = REPLIES.replacen("Answer:", "- wording\nAnswer:", 1);
        assert!(problem(&extra).contains("only a status"));
    }

    #[test]
    fn a_word_is_listed_once() {
        for list in ["- a b: c", "- join", "- join: ", "- join: enter,,"] {
            let text = problem(&REPLIES.replace("- alpha: al pha", list));
            assert!(text.contains("write it as"), "{list}: {text}");
        }
        for list in [
            "- enter: register",
            "- join: joins",
            "- other: join",
            "- register: x",
        ] {
            let text = problem(&REPLIES.replace("- alpha: al pha", list));
            assert!(text.contains("already listed"), "{list}: {text}");
        }
    }
}
