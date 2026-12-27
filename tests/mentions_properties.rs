//! Random questions never break the rules of matching. The seed is fixed, so runs are the same.

use public_server_bot::features::mentions::{
    ANSWERS,
    knowledge::{Knowledge, Lookup, THRESHOLD},
};

/// A small generator (SplitMix64), so that this needs no other crate.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((mixed ^ (mixed >> 31)) % end as u64).unwrap()
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    fn sentence(&mut self, words: &[&str], longest: usize) -> String {
        let count = self.below(longest + 1);
        let picked: Vec<_> = (0..count).map(|_| self.pick(words)).collect();
        picked.join(self.pick(&[" ", " ", "  ", "? ", "\n", "-", "'"]))
    }
}

const NOISE: &[&str] = &[
    "<@",
    "<@100>",
    "<@!",
    ">",
    "@everyone",
    "\u{200b}",
    "\u{e0041}",
    "🌱",
    "ﷺ",
    "İ",
    "ß",
    "s",
    "'s",
    "<<",
    "##",
    "Answer:",
    "\0",
    "加入",
    "e\u{301}",
    "https://x.example",
];

fn vocabulary() -> Vec<&'static str> {
    let words = ANSWERS.split_whitespace().chain(NOISE.iter().copied());
    words.collect()
}

fn entry<'a>(lookup: &Lookup<'a>) -> Option<(&'a str, f64)> {
    match lookup {
        Lookup::Clear(found) => Some((&found.entry.question, found.confidence)),
        _ => None,
    }
}

#[test]
fn a_lookup_is_repeatable_and_confident() {
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    let again = Knowledge::parse(ANSWERS).unwrap();
    let words = vocabulary();
    let mut random = Random(1);
    let mut answered = 0;
    for _ in 0..20_000 {
        let question = random.sentence(&words, 5);
        let found = entry(&knowledge.look_up(&question));
        assert_eq!(found, entry(&again.look_up(&question)), "{question:?}");
        if let Some((_, confidence)) = found {
            answered += 1;
            assert!((THRESHOLD..=1.0).contains(&confidence), "{question:?}");
        }
    }
    assert!(answered > 100, "{answered}");
}

/// Case, order, punctuation and mentions of people change nothing. An unknown word stops it.
#[test]
fn only_the_words_decide() {
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    let words: Vec<_> = vocabulary()
        .into_iter()
        .filter(|word| {
            word.chars()
                .all(|character| character.is_ascii_alphabetic())
        })
        .collect();
    let mut random = Random(2);
    for _ in 0..5_000 {
        let question = random.sentence(&words, 5).replace(['\'', '-'], " ");
        let found = entry(&knowledge.look_up(&question));
        for same in [
            question.to_uppercase(),
            format!("<@100> hey!! {question}?!"),
            question.replace(' ', " ... "),
        ] {
            assert_eq!(entry(&knowledge.look_up(&same)), found, "{same:?}");
        }
        let unknown = format!("{question} zzyzx");
        assert_eq!(entry(&knowledge.look_up(&unknown)), None, "{unknown:?}");
    }
}

/// Whatever was said before, the result is what the question gives with one program's name
/// added, or no answer.
#[test]
fn earlier_messages_only_add_a_program() {
    const PROGRAMS: [&str; 4] = ["buildspace", "buildher", "launchpad", "saturdays"];
    let knowledge = Knowledge::parse(ANSWERS).unwrap();
    let words = vocabulary();
    let mut random = Random(3);
    let mut answered = 0;
    for _ in 0..5_000 {
        let question = random.pick(&["when does it start", "how do i apply", "where is it", "who"]);
        let count = random.below(11);
        let mut earlier = Vec::new();
        for _ in 0..count {
            earlier.push(random.sentence(&words, 8).into());
        }
        let Some(found) = entry(&knowledge.look_up_after(question, &earlier)) else {
            continue;
        };
        answered += 1;
        let possible =
            PROGRAMS.map(|program| entry(&knowledge.look_up(&format!("{question} {program}"))));
        assert!(possible.contains(&Some(found)), "{question}: {found:?}");
    }
    assert!(answered > 100, "{answered}");
}
