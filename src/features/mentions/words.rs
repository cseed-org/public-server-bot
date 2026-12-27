//! Turns text into the words that matter for matching.

use std::collections::BTreeSet;

/// Words that never change what a question asks. Anything that could, such as "not", "last" or
/// "free", must stay out: a word that is not here has to be in the wording for it to match.
const FILLER: &[&str] = &[
    "a", "about", "am", "an", "and", "are", "at", "be", "bot", "can", "could", "do", "does",
    "even", "exactly", "for", "from", "guys", "hello", "here", "hey", "hi", "how", "i", "id", "im",
    "in", "into", "is", "it", "its", "just", "know", "me", "more", "my", "of", "on", "our",
    "please", "pls", "plz", "really", "so", "some", "tell", "thank", "thanks", "that", "the",
    "there", "this", "to", "u", "ur", "us", "wanna", "want", "we", "what", "whats", "which",
    "will", "with", "would", "yo", "you", "your",
];

/// Words for something said earlier.
const REFERENCES: &[&str] = &["it", "its", "that"];

/// How to read words, from the knowledge file.
#[derive(Debug, Default)]
pub(super) struct Vocabulary {
    /// Kept exactly as written, so that "see you Saturday" does not name the saturdays program.
    pub(super) topics: BTreeSet<String>,
    /// Other ways to say a word, longest first.
    pub(super) same: Vec<(Vec<String>, String)>,
}

impl Vocabulary {
    /// Every word in order, without plural endings.
    pub(super) fn split(&self, text: &str) -> Vec<String> {
        without_people(text)
            .replace(['\'', '’'], "")
            .to_lowercase()
            .split(|character: char| !character.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(|word| self.singular(word).to_owned())
            .collect()
    }

    fn singular<'a>(&self, word: &'a str) -> &'a str {
        let exception = ["ss", "us", "is"].iter().any(|end| word.ends_with(end));
        match word.strip_suffix('s') {
            Some(singular)
                if singular.len() > 2
                    && !exception
                    && !FILLER.contains(&word)
                    && !self.topics.contains(word) =>
            {
                singular
            }
            _ => word,
        }
    }

    /// Whether the text may be about something that was said earlier, as in "who can join it?".
    pub(super) fn refers_back(&self, text: &str) -> bool {
        self.split(text)
            .iter()
            .any(|word| REFERENCES.contains(&word.as_str()))
    }

    /// The words that matter, in the form that wordings use.
    pub(super) fn words(&self, text: &str) -> BTreeSet<String> {
        let split = self.split(text);
        let mut words = BTreeSet::new();
        let mut rest = split.as_slice();
        while let Some((first, after)) = rest.split_first() {
            let same = self.same.iter().find(|(other, _)| rest.starts_with(other));
            if let Some((other, word)) = same {
                words.insert(word.clone());
                rest = rest.get(other.len()..).unwrap_or_default();
            } else {
                if !FILLER.contains(&first.as_str()) {
                    words.insert(first.clone());
                }
                rest = after;
            }
        }
        words
    }
}

/// Leaves out mentions of people, such as `<@100>`. Mentions of roles and channels stay, as
/// words that no wording has.
fn without_people(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<@") {
        kept.push_str(before);
        let id = after.trim_start_matches('!');
        let end = id.trim_start_matches(|character: char| character.is_ascii_digit());
        if let (true, Some(end)) = (end.len() < id.len(), end.strip_prefix('>')) {
            kept.push(' ');
            rest = end;
        } else {
            kept.push_str("<@");
            rest = after;
        }
    }
    kept + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocabulary() -> Vocabulary {
        Vocabulary {
            topics: ["saturdays".to_owned()].into(),
            same: vec![
                (vec!["sign".into(), "up".into()], "join".into()),
                (vec!["club".into()], "cseed".into()),
            ],
        }
    }

    fn words(text: &str) -> Vec<String> {
        vocabulary().words(text).into_iter().collect()
    }

    #[test]
    fn filler_and_mentions_of_people_are_left_out() {
        assert_eq!(words("<@100> hey, how do I join?"), ["join"]);
        assert_eq!(words("<@!100>join<@400>"), ["join"]);
        assert_eq!(words("<@100>"), Vec::<String>::new());
    }

    #[test]
    fn words_that_change_a_question_stay() {
        assert_eq!(
            words("why can't I not join"),
            ["cant", "join", "not", "why"]
        );
        assert_eq!(
            words("join <@&7> <#8> https://x.example"),
            ["7", "8", "example", "http", "join", "x"]
        );
        assert_eq!(words("join <@x> <@"), ["join", "x"]);
        assert_eq!(words("加入 join"), ["join", "加入"]);
    }

    #[test]
    fn plurals_and_other_ways_to_say_a_word_are_joined() {
        assert_eq!(words("sign up for the clubs"), ["cseed", "join"]);
        assert_eq!(words("up sign"), ["sign", "up"]);
        assert_eq!(
            words("When's class? bus thesis"),
            ["bus", "class", "thesis", "when"]
        );
        assert_eq!(words("Saturdays Saturday"), ["saturday", "saturdays"]);
    }
}
