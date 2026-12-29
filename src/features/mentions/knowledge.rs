//! The officers' answers: reads and checks the file, and picks the answer to a question.
//!
//! A question gets an answer only when it has exactly the words of one of the entry's wordings, in
//! the same order, apart from small words, plurals and the "Same words". There is no partial match, so a question
//! that nobody expected is refused instead of guessed.

mod parse;

use super::{
    closest::Closest,
    words::{Vocabulary, is_reference, is_small_talk, without_people},
};
use parse::hash;
use secrecy::{ExposeSecret as _, SecretString};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// How many of the last messages can say what the conversation is about.
const CLOSE_BY: usize = 2;
/// The closest questions are chosen with this many words, so that a long message takes no longer.
const MOST_WORDS: usize = 100;
/// "Do I need an idea?" becomes "Do I need an idea for buildspace?".
const BEFORE_TOPIC: [&str; 5] = ["at", "for", "in", "of", "to"];

/// The question with the answer for someone at risk.
const SAFETY: &str = "I don't feel safe";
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

impl Knowledge {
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
