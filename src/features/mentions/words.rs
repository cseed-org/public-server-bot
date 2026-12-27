//! Turns text into the words that matter for matching.

use std::collections::BTreeSet;

/// Words that cannot change what a question asks: articles, greetings, and the forms of "be" and
/// "do" that only build the sentence. Anything else must be in the wording, even "I", "my" or
/// "in": "am I in cseed?" is not "what is cseed?".
const FILLER: &[&str] = &[
    "a", "an", "are", "be", "do", "does", "even", "exactly", "hello", "hey", "hi", "is", "please",
    "pls", "plz", "really", "so", "thanks", "the", "thx", "yo",
];

/// Ways to start or end a question that ask nothing themselves.
const OPENERS: &[&str] = &[
    "anybody know",
    "anyone know",
    "can anyone tell me",
    "can someone tell me",
    "can you tell me",
    "could anyone tell me",
    "could someone tell me",
    "could you tell me",
    "do you know",
    "does anybody know",
    "does anyone know",
    "i have a question",
    "i was wondering",
    "just wondering",
    "quick question",
    "thank you",
];

/// Words for something said earlier, as in "how do I join this?".
const REFERENCES: &[&str] = &[
    "it", "its", "that", "them", "these", "they", "this", "those",
];

/// All that someone says when they add nothing to a conversation.
const SMALL_TALK: &[&str] = &[
    "cool", "haha", "lmao", "lol", "nice", "oh", "ok", "okay", "omg", "same", "true", "wow",
    "yeah", "yep", "yes",
];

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
        text.replace(['\'', '’'], "")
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

    /// The words that matter, in order and in the form that wordings use.
    pub(super) fn words(&self, text: &str) -> Vec<String> {
        let split = self.split(text);
        let mut words = Vec::new();
        let mut rest = split.as_slice();
        while let Some((first, after)) = rest.split_first() {
            let same = self.same.iter().find(|(other, _)| rest.starts_with(other));
            let opener = OPENERS.iter().find_map(|opener| skip(rest, opener));
            if let Some(after) = opener {
                rest = after;
            } else if let Some((other, word)) = same {
                words.push(word.clone());
                rest = rest.get(other.len()..).unwrap_or_default();
            } else {
                if !FILLER.contains(&first.as_str()) {
                    words.push(first.clone());
                }
                rest = after;
            }
        }
        words
    }

    /// Everything outside an entry that decides which questions match these words. Approval
    /// covers it too.
    pub(super) fn rules<'a>(
        &'a self,
        words: &'a BTreeSet<String>,
    ) -> impl Iterator<Item = String> + 'a {
        let lists = [FILLER, OPENERS, REFERENCES].map(|list| list.join(","));
        let same = self.same.iter().filter(|(_, word)| words.contains(word));
        let mut same: Vec<_> = same
            .map(|(other, word)| format!("{word}:{}", other.join(" ")))
            .collect();
        same.sort();
        lists.into_iter().chain(same)
    }
}

/// What comes after this phrase, if the words start with it.
fn skip<'a>(words: &'a [String], phrase: &str) -> Option<&'a [String]> {
    let mut rest = words;
    for word in phrase.split(' ') {
        let (first, after) = rest.split_first()?;
        if first != word {
            return None;
        }
        rest = after;
    }
    Some(rest)
}

/// Whether a word stands for something said earlier.
pub(super) fn is_reference(word: &str) -> bool {
    REFERENCES.contains(&word)
}

/// Whether a message leaves the conversation where it was, like "ok" or a smiley.
pub(super) fn is_small_talk(words: &[String]) -> bool {
    words.iter().all(|word| SMALL_TALK.contains(&word.as_str()))
}

/// Leaves out mentions of people, such as `<@100>`. Only for earlier messages, which give no more
/// than a program. In a question, a mention stays as a word that no wording has: "how do I donate
/// to @someone" is not about cseed.
pub(super) fn without_people(text: &str) -> String {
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
    fn filler_is_left_out() {
        assert_eq!(
            words("hey, how do I join, please?"),
            ["how", "i", "join"]
        );
        assert_eq!(
            words("Does anyone know what it is? Thank you!"),
            ["what", "it"]
        );
        assert_eq!(words("thank"), ["thank"]);
        assert_eq!(words("hey!"), Vec::<String>::new());
    }

    #[test]
    fn a_person_is_a_word_except_in_earlier_messages() {
        assert_eq!(words("join <@!400>"), ["join", "400"]);
        assert_eq!(without_people("<@!100>join<@400>").trim(), "join");
        assert_eq!(without_people("<@&7> <#8> <@x> <@"), "<@&7> <#8> <@x> <@");
    }

    #[test]
    fn words_that_change_a_question_stay() {
        assert_eq!(
            words("why can't I not join"),
            ["why", "cant", "i", "not", "join"]
        );
        for text in [
            "guys", "my", "am", "bot", "in", "from", "here", "me", "us", "you",
        ] {
            assert_eq!(words(text).len(), 1, "{text}");
        }
        assert_eq!(
            words("join <@&7> <#8> https://x.example"),
            ["join", "7", "8", "http", "x", "example"]
        );
        assert_eq!(words("join <@x> <@"), ["join", "x"]);
        assert_eq!(words("加入 join"), ["加入", "join"]);
    }

    #[test]
    fn plurals_and_other_ways_to_say_a_word_are_joined() {
        assert_eq!(words("sign up for the clubs"), ["join", "for", "cseed"]);
        assert_eq!(words("up sign"), ["up", "sign"]);
        assert_eq!(
            words("When's class? bus thesis"),
            ["when", "class", "bus", "thesis"]
        );
        assert_eq!(words("Saturdays Saturday"), ["saturdays", "saturday"]);
    }
}
