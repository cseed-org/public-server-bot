//! Finds the questions that share the most with one that has no answer. They are only offered,
//! never answered directly, so a rough score is enough: rare words count more than common ones,
//! and words such as "can" or "my" hardly count.

use std::collections::{BTreeMap, BTreeSet};

/// The most questions that are offered.
const MOST: usize = 3;
/// The part of the best score that the others must reach. There is no fixed lowest score, because
/// scores depend on how many entries there are. One word that says something must be shared.
const CLOSE_TO_BEST: f64 = 0.45;

/// How much each kind of word or place counts.
const LITTLE_WORDS: f64 = 0.15;
const ASKING_WORDS: f64 = 0.5;
const ALL_WORDINGS: f64 = 0.3;
const ANSWER: f64 = 0.15;
/// The question names a program, and the entry is not about one.
const NOT_ABOUT_IT: f64 = 0.5;
/// The entry is about a program that the question does not name.
const NOT_NAMED: f64 = 0.8;

/// Words that say little about the subject. Sharing only these is not enough.
const LITTLE: &[&str] = &[
    "a",
    "about",
    "after",
    "all",
    "also",
    "always",
    "am",
    "and",
    "any",
    "anyone",
    "anything",
    "as",
    "at",
    "back",
    "because",
    "been",
    "before",
    "bit",
    "but",
    "by",
    "can",
    "cant",
    "day",
    "did",
    "didnt",
    "doesnt",
    "dont",
    "else",
    "every",
    "everyone",
    "for",
    "from",
    "get",
    "give",
    "go",
    "going",
    "gonna",
    "good",
    "got",
    "guy",
    "had",
    "has",
    "have",
    "he",
    "her",
    "here",
    "him",
    "his",
    "hour",
    "hr",
    "i",
    "id",
    "if",
    "im",
    "in",
    "into",
    "it",
    "its",
    "ive",
    "just",
    "kinda",
    "know",
    "let",
    "like",
    "lil",
    "lot",
    "make",
    "many",
    "may",
    "maybe",
    "me",
    "might",
    "mine",
    "more",
    "most",
    "much",
    "my",
    "need",
    "never",
    "new",
    "no",
    "non",
    "not",
    "now",
    "of",
    "off",
    "on",
    "one",
    "only",
    "onto",
    "or",
    "other",
    "our",
    "out",
    "over",
    "own",
    "people",
    "per",
    "person",
    "put",
    "rather",
    "right",
    "said",
    "say",
    "see",
    "she",
    "should",
    "since",
    "some",
    "someone",
    "something",
    "still",
    "stuff",
    "such",
    "sure",
    "take",
    "tell",
    "than",
    "that",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "think",
    "this",
    "those",
    "time",
    "to",
    "too",
    "try",
    "two",
    "u",
    "up",
    "ur",
    "us",
    "use",
    "used",
    "very",
    "want",
    "was",
    "way",
    "we",
    "well",
    "were",
    "while",
    "will",
    "without",
    "wont",
    "would",
    "ya",
    "yall",
    "yet",
    "you",
    "your",
    "yours",
];

/// Words that say what kind of answer someone wants. Sharing only these is not enough either.
const ASKING: &[&str] = &[
    "how", "howto", "long", "what", "when", "where", "who", "why",
];

const ENDINGS: &[&str] = &[
    "ations", "ation", "ings", "ing", "ance", "ances", "ment", "ers", "er", "ed", "es", "ly",
    "ive", "s", "e", "y",
];

/// What the score needs to know about one entry.
#[derive(Debug)]
pub(super) struct Words {
    pub(super) topic: Option<String>,
    pub(super) wordings: Vec<BTreeSet<String>>,
    pub(super) answer: BTreeSet<String>,
}

#[derive(Debug, Default)]
pub(super) struct Closest {
    entries: Vec<Words>,
    /// The words of all wordings of each entry.
    all: Vec<BTreeSet<String>>,
    /// How many entries use each word.
    uses: BTreeMap<String, u32>,
    topics: BTreeSet<String>,
}

impl Closest {
    pub(super) fn new(entries: Vec<Words>, topics: &BTreeSet<String>) -> Self {
        let shorten = |words: &BTreeSet<String>| -> BTreeSet<String> {
            words.iter().map(|word| shorten(word, topics)).collect()
        };
        let entries: Vec<_> = entries
            .into_iter()
            .map(|entry| Words {
                topic: entry.topic,
                wordings: entry.wordings.iter().map(shorten).collect(),
                answer: shorten(&entry.answer),
            })
            .collect();
        let all: Vec<BTreeSet<_>> = entries
            .iter()
            .map(|entry| entry.wordings.iter().flatten().cloned().collect())
            .collect();
        let mut uses = BTreeMap::new();
        for word in all.iter().flatten() {
            *uses.entry(word.clone()).or_default() += 1;
        }
        Self {
            entries,
            all,
            uses,
            topics: topics.clone(),
        }
    }

    /// Positions of the closest entries among the `allowed` ones, best first.
    pub(super) fn find(
        &self,
        question: &BTreeSet<String>,
        allowed: impl Fn(usize) -> bool,
    ) -> Vec<usize> {
        let mut words: BTreeSet<_> = question
            .iter()
            .map(|word| shorten(word, &self.topics))
            .collect();
        let corrected: Vec<_> = words.iter().filter_map(|word| self.correct(word)).collect();
        words.extend(corrected);
        let mut scores: Vec<_> = (0..self.entries.len())
            .filter(|index| allowed(*index))
            .filter_map(|index| Some((self.score(&words, index)?, index)))
            .collect();
        scores.sort_by(|(one, first), (other, second)| {
            other.total_cmp(one).then_with(|| first.cmp(second))
        });
        let best = scores.first().map_or(0.0, |(score, _)| *score);
        scores
            .into_iter()
            .take_while(|(score, _)| *score >= best * CLOSE_TO_BEST)
            .take(MOST)
            .map(|(_, index)| index)
            .collect()
    }

    fn score(&self, question: &BTreeSet<String>, index: usize) -> Option<f64> {
        let (entry, all) = (self.entries.get(index)?, self.all.get(index)?);
        let says_something =
            |word: &&String| !LITTLE.contains(&word.as_str()) && !ASKING.contains(&word.as_str());
        if !question.intersection(all).any(|word| says_something(&word)) {
            return None;
        }
        let best = entry
            .wordings
            .iter()
            .map(|wording| {
                self.weigh(question.intersection(wording)) / self.weigh(wording).sqrt().max(0.1)
            })
            .fold(0.0, f64::max);
        let answer = question.intersection(&entry.answer).filter(says_something);
        let score = best
            + ALL_WORDINGS * self.weigh(question.intersection(all))
            + ANSWER * self.weigh(answer);

        let mut named = question.intersection(&self.topics).peekable();
        Some(match (&entry.topic, named.peek().is_some()) {
            (Some(topic), true) if !question.contains(topic) => return None,
            (Some(_), false) => score * NOT_NAMED,
            (None, true) if named.all(|topic| !all.contains(topic)) => score * NOT_ABOUT_IT,
            _ => score,
        })
    }

    fn weigh<'a>(&self, words: impl IntoIterator<Item = &'a String>) -> f64 {
        let entries = u32::try_from(self.entries.len()).unwrap_or(u32::MAX);
        let weight = |word: &String| {
            let uses = self.uses.get(word).copied().unwrap_or(1);
            let rarity = (1.0 + f64::from(entries) / f64::from(uses)).ln();
            if LITTLE.contains(&word.as_str()) {
                rarity * LITTLE_WORDS
            } else if ASKING.contains(&word.as_str()) {
                rarity * ASKING_WORDS
            } else {
                rarity
            }
        };
        words.into_iter().map(weight).sum()
    }

    /// The only known word that differs from this long, unknown one by a single slip.
    fn correct(&self, word: &String) -> Option<String> {
        if self.uses.contains_key(word) || word.chars().count() < 6 {
            return None;
        }
        let mut close = self
            .uses
            .keys()
            .filter(|known| known.chars().count() >= 5 && one_slip(word, known));
        let found = close.next()?;
        close.next().is_none().then(|| found.clone())
    }
}

/// Cuts a common ending, so that "applying" and "apply" become the same.
fn shorten(word: &str, topics: &BTreeSet<String>) -> String {
    if topics.contains(word) || LITTLE.contains(&word) || ASKING.contains(&word) {
        return word.to_owned();
    }
    let long = |rest: &&str, least: usize| rest.chars().count() >= least;
    let mut rest = ENDINGS
        .iter()
        .find_map(|ending| word.strip_suffix(ending).filter(|rest| long(rest, 4)))
        .unwrap_or(word);
    // "appli" of "applied", and "apply" of "applying".
    rest = rest
        .strip_suffix(['i', 'y'])
        .filter(|rest| long(rest, 4))
        .unwrap_or(rest);
    // "submitt" of "submitted".
    let mut letters = rest.chars().rev();
    if let (true, Some(last), Some(before)) = (long(&rest, 5), letters.next(), letters.next())
        && last == before
    {
        rest = rest.strip_suffix(last).unwrap_or(rest);
    }
    rest.to_owned()
}

/// Whether one letter more, less or different, or two swapped, makes the words the same.
fn one_slip(one: &str, other: &str) -> bool {
    let (one, other): (Vec<_>, Vec<_>) = (one.chars().collect(), other.chars().collect());
    let same = one.iter().zip(&other).take_while(|(a, b)| a == b).count();
    let (one, other) = (&one[same..], &other[same..]);
    match (one, other) {
        ([], []) => true,
        ([_, a @ ..], [_, b @ ..]) if a == b => true,
        ([_, a @ ..], b) if a == b => true,
        (a, [_, b @ ..]) if a == b => true,
        ([a, b, rest @ ..], [c, d, end @ ..]) => a == d && b == c && rest == end,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(words: &str) -> BTreeSet<String> {
        words.split_whitespace().map(str::to_owned).collect()
    }

    fn closest() -> Closest {
        let entry = |topic: Option<&str>, wordings: &[&str], answer| Words {
            topic: topic.map(str::to_owned),
            wordings: wordings.iter().map(|words| set(words)).collect(),
            answer: set(answer),
        };
        Closest::new(
            vec![
                entry(None, &["howto join", "join form"], "fill in the form"),
                entry(Some("alpha"), &["when alpha start"], "noon laptop"),
                entry(Some("alpha"), &["howto join alpha"], "apply"),
                entry(Some("beta"), &["when beta start"], "one"),
                entry(None, &["who can sponsor"], "write"),
            ],
            &set("alpha beta"),
        )
    }

    fn find(question: &str) -> Vec<usize> {
        closest().find(&set(question), |_| true)
    }

    #[test]
    fn the_closest_come_first() {
        assert_eq!(find("when will alpha be starting"), [1]);
        assert_eq!(find("would alpha start tomorrow when dark"), [1]);
        assert_eq!(find("joining"), [0, 2]);
        // Without a program, each that fits is offered.
        assert_eq!(find("when starts"), [1, 3]);
    }

    #[test]
    fn only_little_words_in_common_is_nothing() {
        for question in ["", "who can", "when howto", "hi there", "lunch"] {
            assert_eq!(find(question), [0; 0], "{question}");
        }
    }

    #[test]
    fn other_programs_and_entries_that_are_not_allowed_are_left_out() {
        assert_eq!(find("when beta start"), [3]);
        let found = closest().find(&set("when alpha start"), |index| index != 1);
        assert_eq!(found, [2]);
    }

    /// Too many ordinary words are one letter apart, and the answer is public.
    #[test]
    fn a_short_word_is_not_taken_for_another() {
        let correct = |word: &str| closest().correct(&word.to_owned());
        assert_eq!(correct("smart"), None, "not start");
        assert!(correct("sponsr").is_some());
    }

    #[test]
    fn endings_and_slips_do_not_matter() {
        let shorten = |word| shorten(word, &set("saturdays"));
        for (word, short) in [
            ("applying", "appl"),
            ("applied", "appl"),
            ("apply", "appl"),
            ("submitted", "submit"),
            ("saturdays", "saturdays"),
            ("does", "does"),
            ("加入加入加入", "加入加入加入"),
        ] {
            assert_eq!(shorten(word), short, "{word}");
        }
        assert_eq!(find("sponosr"), [4]);
        assert_eq!(find("sponsorr"), [4]);
        for (one, other, same) in [
            ("sponsor", "sponsr", true),
            ("sponsr", "sponsor", true),
            ("sponsor", "spomsor", true),
            ("sponsor", "sponosr", true),
            ("sponsor", "spomser", false),
            ("sponsor", "spons", false),
            ("planet", "pallet", false),
        ] {
            assert_eq!(one_slip(one, other), same, "{one} {other}");
        }
    }
}
