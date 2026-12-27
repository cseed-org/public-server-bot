//! The officers' answers: reads and checks the file, and picks the answer to a question.
//!
//! A question gets an answer only when it has exactly the words of one of the entry's wordings, in
//! the same order, apart from small words, plurals and the "Same words". There is no partial match, so a question
//! that nobody expected is refused instead of guessed.

use super::{
    closest::{Closest, Words},
    words::{Vocabulary, is_reference, is_small_talk, without_people},
};
use secrecy::{ExposeSecret as _, SecretString};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// Discord allows 2000 characters.
const LONGEST_ANSWER: usize = 1500;
/// The most wordings that one line can stand for, so that people can still check it.
const MOST_CHOICES: usize = 100;
/// How many of the last messages can say what the conversation is about.
const CLOSE_BY: usize = 2;
/// The closest questions are chosen with this many words, so that a long message takes no longer.
const MOST_WORDS: usize = 100;
/// "Do I need an idea?" becomes "Do I need an idea for buildspace?".
const BEFORE_TOPIC: [&str; 5] = ["at", "for", "in", "of", "to"];

const SAME_WORDS: &str = "Same words";
const NO_ANSWER: &str = "No clear answer";
const TOO_MANY: &str = "Too many questions";
const CLOSEST: &str = "Closest questions";
const HELP: &str = "Someone may need help";
const THREAD: &str = "Thread name";
/// Discord's limit for the name of a thread.
const LONGEST_NAME: usize = 100;
/// The question with the answer for someone at risk.
const SAFETY: &str = "I don't feel safe";
/// What a button can hold.
const LONGEST_QUESTION: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The first wording, as written.
    pub question: String,
    /// Where it is in the file.
    pub line: usize,
    /// Whether officers approved exactly this text and these wordings. Nothing else is posted.
    pub approved: bool,
    /// The status that approves the entry as it is now.
    pub approval: String,
    /// The status says approved, but not for this text.
    stale: bool,
    status_line: usize,
    /// The program it is about. The question or the conversation must name it.
    pub topic: Option<String>,
    pub answer: String,
}

impl Entry {
    /// Names the entry in a button. It stays the same until the question is reworded.
    #[must_use]
    pub fn id(&self) -> String {
        hash([self.question.as_str()])
    }

    /// Whether this is the answer for someone at risk.
    #[must_use]
    pub fn is_safety(&self) -> bool {
        self.question == SAFETY
    }
}

#[derive(Debug)]
pub struct Knowledge {
    pub entries: Vec<Entry>,
    /// Sent when no answer is clear.
    pub no_answer: Entry,
    /// Sent once to someone who asks too often.
    pub too_many: Entry,
    /// Sent with the closest questions as buttons.
    pub closest_reply: Entry,
    /// Sent with a button for the safety entry.
    pub help_reply: Entry,
    /// The name of every thread. It shows in the channel list, so it must say nothing about the
    /// question.
    pub thread_name: Entry,
    closest: Closest,
    vocabulary: Vocabulary,
    /// The words of every wording in order, and the position of its entry. No two entries share
    /// one.
    wordings: BTreeMap<Vec<String>, usize>,
    /// How many words the longest wording has.
    longest: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum Lookup<'a> {
    Clear(&'a Entry),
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
fn hash<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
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

    /// Entries whose status approves something other than what they say now. They count as
    /// drafts. Gives the line of each status, and what it must say to approve the entry.
    pub fn stale(&self) -> impl Iterator<Item = (usize, &str)> {
        let fixed = [
            &self.no_answer,
            &self.too_many,
            &self.closest_reply,
            &self.help_reply,
            &self.thread_name,
        ];
        fixed
            .into_iter()
            .chain(&self.entries)
            .filter(|entry| entry.stale)
            .map(|entry| (entry.status_line, entry.approval.as_str()))
    }

    /// What to offer when no answer is clear: at most three approved questions, closest first.
    /// If the writer is `at_risk`, only the safety entry, and nothing until it is approved.
    #[must_use]
    pub fn offers(&self, question: &str, at_risk: bool) -> Vec<&Entry> {
        if at_risk {
            return self.safety().into_iter().collect();
        }
        let mut words = self.vocabulary.words(question);
        words.truncate(MOST_WORDS);
        words.retain(|word| !is_reference(word));
        let words = words.into_iter().collect();
        let offered = |index: usize| {
            let entry = self.entries.get(index);
            entry.is_some_and(|entry| entry.approved && !entry.is_safety())
        };
        let closest = self.closest.find(&words, offered).into_iter();
        closest
            .filter_map(|index| self.entries.get(index))
            .collect()
    }

    /// The answer for someone at risk, if officers approved it.
    #[must_use]
    pub fn safety(&self) -> Option<&Entry> {
        let mut approved = self.entries.iter().filter(|entry| entry.approved);
        approved.find(|entry| entry.is_safety())
    }

    /// The approved entry with this [`Entry::id`].
    #[must_use]
    pub fn by_id(&self, id: &str) -> Option<&Entry> {
        let mut approved = self.entries.iter().filter(|entry| entry.approved);
        approved.find(|entry| entry.id() == id)
    }

    /// Looks for the answer with the question alone.
    #[must_use]
    pub fn look_up(&self, question: &str) -> Lookup<'_> {
        let words = self.vocabulary.words(question);
        if let Some(entry) = self.pick(&words) {
            return Lookup::Clear(entry);
        }
        // A question that names a program needs no other.
        let named = !self.topics_in(&words).is_empty();
        let helps = |topic: &String| self.pick_about(&words, topic).is_some();
        if !named && self.vocabulary.topics.iter().any(helps) {
            Lookup::NeedsTopic
        } else {
            Lookup::Unclear
        }
    }

    /// Looks again with the program that the conversation is about. Earlier messages, newest
    /// first, give only that. Only the last one counts, or the one before it if the last says
    /// nothing, like "ok". It must name exactly one program.
    #[must_use]
    pub fn look_up_after(&self, question: &str, earlier: &[SecretString]) -> Lookup<'_> {
        let said = earlier.iter().take(CLOSE_BY);
        let mut said = said.map(|message| {
            let message = without_people(message.expose_secret());
            self.vocabulary.words(&message)
        });
        let Some(said) = said.find(|words| !is_small_talk(words)) else {
            return Lookup::Unclear;
        };
        let mut topics = self.topics_in(&said);
        let (Some(topic), None) = (topics.pop_first(), topics.pop_first()) else {
            return Lookup::Unclear;
        };
        self.pick_about(&self.vocabulary.words(question), topic)
            .map_or(Lookup::Unclear, Lookup::Clear)
    }

    fn topics_in<'a>(&self, words: &'a [String]) -> BTreeSet<&'a String> {
        let topics = &self.vocabulary.topics;
        words.iter().filter(|word| topics.contains(*word)).collect()
    }

    /// The entry that has a wording with exactly these words in this order.
    fn pick(&self, words: &[String]) -> Option<&Entry> {
        self.entries.get(*self.wordings.get(words)?)
    }

    /// The entry for these words when they are about a program. Its name takes the place of a
    /// word like "it". If there is none, the name can stand anywhere, also after a word like
    /// "for". All that match must be the same entry.
    fn pick_about(&self, words: &[String], topic: &str) -> Option<&Entry> {
        // "@bot hi" and "@bot this" ask nothing.
        if words.len() > self.longest || words.iter().all(|word| is_reference(word)) {
            return None;
        }
        let mut found: BTreeSet<&usize> = BTreeSet::new();
        let mut look = |before: &[String], name: &[&str], after: &[String]| {
            let name = name.iter().map(|word| (*word).to_owned());
            let words = before.iter().cloned().chain(name);
            let words: Vec<_> = words.chain(after.iter().cloned()).collect();
            found.extend(self.wordings.get(&words));
        };
        let mut referred = false;
        for (position, word) in words.iter().enumerate() {
            if is_reference(word) {
                referred = true;
                let (before, after) = words.split_at(position);
                look(before, &[topic], after.get(1..).unwrap_or_default());
            }
        }
        if !referred {
            for position in 0..=words.len() {
                let (before, after) = words.split_at(position);
                look(before, &[topic], after);
                // "Who?" is not "who is buildspace for?".
                if words.len() > 1 {
                    for word in BEFORE_TOPIC {
                        look(before, &[word, topic], after);
                    }
                }
            }
        }
        let index = found.pop_first()?;
        self.entries.get(*index).filter(|_| found.is_empty())
    }
}

/// Approves every entry that says approved, as it is now, for tests with their own answers.
///
/// # Panics
/// If the text has a mistake.
#[cfg(any(test, feature = "testing"))]
#[must_use]
#[allow(clippy::unwrap_used)]
pub fn approve(text: &str) -> String {
    let knowledge = Knowledge::parse(text).unwrap();
    let mut lines: Vec<_> = text.lines().collect();
    for (line, status) in knowledge.stale() {
        *lines.get_mut(line - 1).unwrap() = status;
    }
    lines.join("\n") + "\n"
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

## Closest questions
Status: approved
Answer:
One of these?

## Someone may need help
Status: approved
Answer:
Help is here.

## Thread name
Status: approved
Answer:
Bot answers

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
## When does alpha open the doors?
Status: approved
Topic: alpha
- alpha
- alpha opening time
Note: check the doors every year.
Answer:
Alpha line one.

Line two.

## When does beta open the doors?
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
            Lookup::Clear(entry) => Some(entry.answer.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_file_is_read() {
        let text = approve(&file(TWO));
        let knowledge = Knowledge::parse(&text).unwrap();
        assert_eq!(knowledge.entries.len(), 3);
        assert_eq!(knowledge.entries[0].answer, "Alpha line one.\n\nLine two.");
        assert!(knowledge.entries[0].approved && !knowledge.entries[1].approved);
        assert_eq!(knowledge.no_answer.answer, "Ask an officer.");
        // The same with Windows line endings.
        let windows = Knowledge::parse(&text.replace('\n', "\r\n")).unwrap();
        assert_eq!(windows.entries, knowledge.entries);
    }

    #[test]
    fn a_question_is_matched_by_its_words() {
        let knowledge = Knowledge::parse(&file(TWO)).unwrap();
        let alpha = Some("Alpha line one.\n\nLine two.".to_owned());
        assert_eq!(found(&knowledge, "when does AL PHA open the door??"), alpha);
        assert_eq!(
            found(&knowledge, "do i need an idea to register"),
            Some("No.".into())
        );
        // One word that no wording has is enough to refuse.
        assert_eq!(
            found(&knowledge, "when does alpha open the back doors"),
            None
        );
        // So is a missing one, however common it is.
        for text in [
            "do I need to join",
            "do I need an idea",
            "idea",
            "need",
            "doors",
        ] {
            assert_eq!(found(&knowledge, text), None, "{text}");
        }
        assert_eq!(found(&knowledge, "hello"), None);
    }

    #[test]
    fn choices_are_written_out() {
        let entries = TWO.replacen("- alpha\n", "- [will | when] alpha [run | go]\n", 1);
        let knowledge = Knowledge::parse(&file(&entries)).unwrap();
        for text in [
            "will alpha run",
            "will alpha go",
            "when alpha run",
            "when alpha go",
        ] {
            assert!(found(&knowledge, text).is_some(), "{text}");
        }
        for text in [
            "alpha",
            "will alpha",
            "will alpha run go",
            "will when alpha run",
        ] {
            assert_eq!(found(&knowledge, text), None, "{text}");
        }
    }

    fn after<'a>(knowledge: &'a Knowledge, question: &str, earlier: &[&str]) -> Option<&'a str> {
        let earlier: Vec<_> = earlier.iter().map(|text| (*text).into()).collect();
        match knowledge.look_up_after(question, &earlier) {
            Lookup::Clear(entry) => Some(entry.answer.as_str()),
            _ => None,
        }
    }

    /// Three entries that differ only in the words around the program.
    const CLUB: &str = "\
## who can join
Status: approved
Answer:
Club.

## who can join alpha
Status: approved
Topic: alpha
Answer:
Alpha.

## what is new in alpha
Status: approved
Topic: alpha
Answer:
In.

## what is new for alpha
Status: approved
Topic: alpha
Answer:
For.

## who is alpha for
Status: approved
Topic: alpha
- do I need an idea for alpha
Answer:
Everyone.
";

    #[test]
    fn a_word_like_this_asks_for_the_conversation() {
        let knowledge = Knowledge::parse(&file(CLUB)).unwrap();
        assert_eq!(found(&knowledge, "who can join?"), Some("Club.".into()));
        for reference in ["it", "this", "that", "these", "those", "them"] {
            let question = format!("who can join {reference}?");
            let lookup = knowledge.look_up(&question);
            assert!(matches!(lookup, Lookup::NeedsTopic), "{question}");
            assert_eq!(after(&knowledge, &question, &["alpha!"]), Some("Alpha."));
        }
    }

    #[test]
    fn a_program_is_added_only_where_it_keeps_the_question() {
        let knowledge = Knowledge::parse(&file(CLUB)).unwrap();
        let after = |question| after(&knowledge, question, &["alpha"]);
        assert_eq!(after("do I need an idea?"), Some("Everyone."));
        assert_eq!(after("who is it for?"), Some("Everyone."));
        // Two entries fit, so neither is clear.
        assert_eq!(after("what is new?"), None);
        assert!(matches!(knowledge.look_up("what is new?"), Lookup::Unclear));
        // Not "who is alpha for?".
        for question in ["who?", "who is it?", "who is that?"] {
            assert_eq!(after(question), None, "{question}");
        }
    }

    #[test]
    fn earlier_messages_only_name_the_program() {
        let knowledge = Knowledge::parse(&file(TWO)).unwrap();
        let question = "when does it open the doors?";
        assert!(matches!(knowledge.look_up(question), Lookup::NeedsTopic));
        // Nothing to find out: a greeting, an unknown word, or a program that is already named.
        // "alpha" alone is a wording, so a greeting must not become one.
        for other in [
            "hi",
            "",
            "this",
            "when does lunch open the doors",
            "alpha hours",
        ] {
            assert!(
                matches!(knowledge.look_up(other), Lookup::Unclear),
                "{other}"
            );
        }
        for (earlier, expected) in [
            (&["beta is fun", "alpha"][..], Some("Beta.")),
            (&["lol", "beta is fun", "alpha"], Some("Beta.")),
            (&["ok", "🎉", "beta"], None),
            // The conversation has moved on.
            (&["lunch is at noon", "beta"], None),
            (&["alpha or beta?", "beta"], None),
            (&["nothing"], None),
            (&[], None),
        ] {
            assert_eq!(
                after(&knowledge, question, earlier),
                expected,
                "{earlier:?}"
            );
        }
    }

    /// Lines of the entries that are approved.
    fn approved(text: &str) -> usize {
        let knowledge = Knowledge::parse(text).unwrap();
        knowledge
            .entries
            .iter()
            .filter(|entry| entry.approved)
            .count()
    }

    #[test]
    fn an_approval_is_only_for_what_was_approved() {
        let text = approve(&file(TWO));
        assert_eq!(approved(&text), 2);
        assert_eq!(Knowledge::parse(&text).unwrap().stale().count(), 0);
        let same = "- alpha: al pha\n";
        for (old, new, left) in [
            ("Alpha line one.", "Alpha line 1.", 1),
            ("- alpha opening time\n", "", 1),
            ("- alpha\n", "- alpha\n- alpha news\n", 1),
            ("Topic: alpha\n", "", 1),
            (
                "## When does alpha open the",
                "## When is alpha open for the",
                1,
            ),
            // A new way to say a word approves nothing that uses the word.
            (same, "- alpha: al pha, the first\n", 1),
            (same, "- alpha: al pha\n- idea: plan\n", 1),
            // What nobody was asked to approve can change.
            (same, "- alpha: al pha\n- beta: be ta\n", 2),
            ("Note: check the doors every year.\n", "", 2),
            ("Beta.", "Beta, later.", 2),
        ] {
            assert!(text.contains(old), "{old}");
            let changed = text.replacen(old, new, 1);
            assert_eq!(approved(&changed), left, "{old} -> {new}");
            let stale = Knowledge::parse(&changed).unwrap();
            assert_eq!(stale.stale().count(), 2 - left, "{old} -> {new}");
        }
        // The fixed replies too.
        let changed = text.replacen("Ask an officer.", "Ask me.", 1);
        assert!(!Knowledge::parse(&changed).unwrap().no_answer.approved);
        assert!(!Knowledge::parse(&file(TWO)).unwrap().no_answer.approved);
    }

    #[test]
    fn a_stale_approval_says_what_to_write() {
        let text = file(TWO);
        let knowledge = Knowledge::parse(&text).unwrap();
        let lines: Vec<_> = text.lines().collect();
        let stale: Vec<_> = knowledge.stale().collect();
        assert_eq!(stale.len(), 7);
        for (line, status) in stale {
            assert_eq!(lines[line - 1], "Status: approved");
            let hash = status.strip_prefix("Status: approved ").unwrap();
            assert!(hash.len() == 16 && u64::from_str_radix(hash, 16).is_ok());
        }
        // This must never change by itself: it would withdraw every approval.
        assert_eq!(hash(["a", "b"]), "d2b371819297f98a");
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        let good = "## Alpha?\nStatus: draft\nAnswer:\nYes.\n";
        let long = format!("## Alpha?\nStatus: draft\nAnswer:\n{}\n", "x".repeat(1501));
        let many = format!("## Alpha?\n- {}", "[a | b] ".repeat(7));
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
            ("## Alpha?\n- a [b", first + 1, "write choices"),
            ("## Alpha?\n- a b] c", first + 1, "write choices"),
            ("## Alpha?\n- a [b] c", first + 1, "write choices"),
            ("## Alpha?\n- a [b |] c", first + 1, "write choices"),
            ("## Alpha?\n- a [b [c | d]", first + 1, "write choices"),
            (&many, first + 1, "more than 100"),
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
            (
                "## Is the?\nStatus: draft\nAnswer:\nYes.",
                first,
                "no words",
            ),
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
