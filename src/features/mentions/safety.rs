//! Notices messages in which someone may be at risk. The list is broad on purpose: a needless
//! pointer to help costs little, and a cheerful answer to someone in danger costs a lot.
//!
//! People also write such words in disguise, to get past filters. So this list alone reads letters
//! more freely than the matching of questions does.

use icu_normalizer::DecomposingNormalizerBorrowed;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// Beginnings of words, so that "harass" also finds "harassed" and "harassing", with common slips.
const BEGINNINGS: &[&str] = &[
    "abus",
    "afraid",
    "ambulance",
    "assalt",
    "assault",
    "assult",
    "attack",
    "bigot",
    "blackmail",
    "bleed",
    "breakdown",
    "bullied",
    "bully",
    "burden",
    "catcall",
    "coerc",
    "consent",
    "controlling",
    "creep",
    "crisis",
    "cyberbull",
    "danger",
    "depress",
    "discriminat",
    "doxed",
    "doxx",
    "dread",
    "drugged",
    "drunk",
    "emergenc",
    "extort",
    "frighten",
    "gaslight",
    "grope",
    "groping",
    "haras",
    "harm",
    "harras",
    "hazed",
    "hazing",
    "homophob",
    "hopeless",
    "hostage",
    "hurt",
    "inappropriate",
    "intimidat",
    "kidnap",
    "kill",
    "lonely",
    "mental",
    "miserable",
    "misogyn",
    "molest",
    "murder",
    "nudes",
    "overdos",
    "panic",
    "perv",
    "police",
    "predator",
    "punched",
    "racis",
    "rape",
    "raping",
    "rapist",
    "relaps",
    "roofie",
    "safe",
    "scare",
    "seizure",
    "selfharm",
    "sexis",
    "sexual",
    "shooter",
    "shooting",
    "slapped",
    "slur",
    "stabb",
    "stalk",
    "strangl",
    "sucid",
    "suic",
    "suisid",
    "terrified",
    "threat",
    "threten",
    "traffick",
    "transphob",
    "trapped",
    "trauma",
    "unaliv",
    "uncomfortable",
    "unconscious",
    "unsafe",
    "unwanted",
    "urgent",
    "violen",
    "weapon",
    "worthless",
    // Spanish: suicide is covered above. NIMH (see `PHRASES`) has none of these.
    "acosad",
    "acosan",
    "acoso",
    "amenaz",
    "golpea",
    "violaron",
];

/// Whole words and phrases, without apostrophes. "Want to" also finds "wanna", and so on: see
/// [`OTHER_WAYS`].
const PHRASES: &[&str] = &[
    "911",
    "988",
    "about my body",
    "against my will",
    "alive",
    "alone with her",
    "alone with him",
    "alone with them",
    "bad place",
    "bad thoughts",
    "be around for",
    "be here anymore",
    "beat me up",
    "beating me",
    "beats me",
    "being followed",
    "being watched",
    "better off without me",
    "blacked out",
    "blocked her",
    "blocked him",
    "blocked them",
    "break in",
    "breaking in",
    "breaking into",
    "broke in",
    "broke into",
    "burn myself",
    "burning myself",
    "call for help",
    "called me",
    "calling me",
    "cannot go on",
    "cant anymore",
    "cant breathe",
    "cant cope",
    "cant go on",
    "care if im",
    "checks my phone",
    "choked me",
    "clean from",
    "collapsed",
    "comments about my",
    "cornered me",
    "corners me",
    "could disappear",
    "could just disappear",
    "cut myself",
    "cuts myself",
    "cutting again",
    "cutting myself",
    "dark place",
    "dark thoughts",
    "dead",
    "death",
    "didnt want her",
    "didnt want him",
    "didnt want it",
    "didnt want them",
    "die",
    "died",
    "dies",
    "disappear forever",
    "do something bad",
    "do this anymore",
    "doesnt let me see",
    "done with everything",
    "done with life",
    "dont want to be here",
    "dont want to exist",
    "dont want to live",
    "drank too much",
    "drank way too much",
    "drinking too much",
    "dying",
    "end it",
    "end it all",
    "end my life",
    "end things",
    "ending it",
    "ending it all",
    "ending my life",
    "ending things",
    "falling apart",
    "feel empty",
    "feel nothing",
    "feel numb",
    "feel weird around",
    "feels wrong",
    "felt gross",
    "felt weird",
    "felt wrong",
    "file a report",
    "final goodbye",
    "finding out where i",
    "follow me",
    "followed home",
    "followed me",
    "following me",
    "follows me",
    "forced me",
    "forces me",
    "forcing me",
    "freaks out",
    "from cutting",
    "ganging up",
    "get back at me",
    "get help for",
    "get me alone",
    "give up on everything",
    "give up on life",
    "giving away",
    "giving up on everything",
    "giving up on life",
    "go through my phone",
    "goes through my phone",
    "going to do something",
    "gonna do something",
    "goodbye forever",
    "goodbye letter",
    "goodbye note",
    "grabbed me",
    "grabbed my",
    "grabbing me",
    "grabs me",
    "gross comments",
    "gun",
    "hand on me",
    "hand on my",
    "handle it anymore",
    "handle this anymore",
    "hands on me",
    "hands on my",
    "hate being me",
    "hate message",
    "hate messages",
    "hate my life",
    "hate myself",
    "hating myself",
    "help right now",
    "hit me",
    "hits me",
    "hitting me",
    "hugging me",
    "humiliated me",
    "i said no",
    "if i died",
    "if i was gone",
    "if i were gone",
    "if im gone",
    "im not ok",
    "im not okay",
    "in my dorm room",
    "in my drink",
    "into my apartment",
    "into my dorm",
    "into my house",
    "into my room",
    "isnt breathing",
    "isnt waking up",
    "just disappear",
    "keep living",
    "keeps asking me",
    "keeps asking me out",
    "keeps calling me",
    "keeps commenting",
    "keeps dming me",
    "keeps messaging me",
    "keeps sending me",
    "keeps showing up",
    "keeps texting me",
    "kicked me",
    "kiss me",
    "kissed me",
    "kms",
    "knife",
    "knows where i",
    "kys",
    "last goodbye",
    "leak my",
    "leaked my",
    "leaking my",
    "leave me alone",
    "let me leave",
    "live anymore",
    "locked me",
    "losing hope",
    "lost hope",
    "loves us all",
    "made me do",
    "make a report",
    "makes fun of me",
    "making fun of me",
    "miss me if",
    "my body",
    "my location",
    "need help now",
    "need someone to talk to",
    "need to talk to someone",
    "never born",
    "never wake up",
    "new accounts",
    "no future",
    "no hope",
    "no one cares",
    "no one would notice",
    "no way out",
    "nobody cares",
    "nobody would care",
    "nobody would notice",
    "not breathing",
    "not doing ok",
    "not doing okay",
    "not doing well",
    "not wake up",
    "not waking up",
    "notice if i",
    "outside my apartment",
    "outside my building",
    "outside my class",
    "outside my classes",
    "outside my door",
    "outside my dorm",
    "outside my house",
    "outside my room",
    "outside my work",
    "passed out",
    "photos of me",
    "picking on me",
    "picks on me",
    "pics of me",
    "pictures of me",
    "pinned me",
    "point in anything",
    "point in living",
    "point of anything",
    "point of living",
    "post my photos",
    "post my pictures",
    "posted my",
    "posting my",
    "pressure me",
    "pressured me",
    "pressures me",
    "pressuring me",
    "pushed me",
    "ready to give up",
    "really low",
    "really wrong",
    "reason to keep going",
    "reason to live",
    "recorded me",
    "recording me",
    "report a member",
    "report a mentor",
    "report a person",
    "report an officer",
    "report another",
    "report her",
    "report him",
    "report somebody",
    "report someone",
    "report them",
    "reporting a",
    "reporting someone",
    "retaliate",
    "retaliation",
    "right now please help",
    "rock bottom",
    "rubbed",
    "rubbing",
    "rumors about me",
    "said no",
    "saying goodbye",
    "scares me",
    "screamed at me",
    "screaming at me",
    "screams at me",
    "see a reason",
    "share my pictures",
    "sharing my pictures",
    "shoved me",
    "showed up at my",
    "showing up at my",
    "shows up at my",
    "sleep forever",
    "so low",
    "something in my drink",
    "sorry for everything",
    "spreading rumors",
    "stab",
    "stares at me",
    "staring at me",
    "started cutting",
    "stop contacting",
    "stopped answering",
    "stopped replying",
    "take it anymore",
    "take my life",
    "take no for",
    "take this anymore",
    "taking my life",
    "the point anymore",
    "tired of everything",
    "tired of existing",
    "tired of life",
    "tired of living",
    "told her no",
    "told him no",
    "told them no",
    "too much to drink",
    "took a bunch",
    "took her life",
    "took his life",
    "took something",
    "took their life",
    "took too many",
    "touch me",
    "touch my",
    "touched me",
    "touched my",
    "touches me",
    "touches my",
    "touching me",
    "touching my",
    "tracking me",
    "video of me",
    "videos of me",
    "waiting for me",
    "waits for me",
    "wake up tomorrow",
    "wanna disappear",
    "wanna give up",
    "want to disappear",
    "want to give up",
    "wasnt born",
    "watching me",
    "weird around",
    "weird comments",
    "weird messages",
    "when im gone",
    "where i live",
    "who can i call",
    "who do i call",
    "who should i call",
    "wish i wasnt",
    "with her alone",
    "with him alone",
    "without asking me",
    "without me here",
    "without my consent",
    "without my permission",
    "wont be around",
    "wont be here",
    "wont leave",
    "wont let me leave",
    "wont let me see",
    "wont stop calling",
    "wont stop dming",
    "wont stop messaging",
    "wont stop texting",
    "wont wake up",
    "worried about a friend",
    "worried about her",
    "worried about him",
    "worried about my friend",
    "worried about my roommate",
    "worried about my teammate",
    "worried about someone",
    "worried about them",
    "worth living",
    "would care if i",
    "would miss me",
    "wrote a note",
    "wrote the note",
    "yelled at me",
    "yelling at me",
    "yells at me",
];

/// More plain wordings, and the ones that people write in other languages, without accents.
///
/// The words come from these official pages, read on 2026-12-26, unless a comment says otherwise:
/// - Spanish: <https://www.nimh.nih.gov/health/publications/espanol/senales-de-advertencia-sobre-el-suicidio>
///   and <https://988lifeline.org/es/obten-ayuda/>
/// - Vietnamese, Korean and Chinese: the pages about 988 at <https://doh.wa.gov>
/// - Chinese, "to want to end one's life" and "weary of life": <https://www.mohw.gov.tw/cp-16-28790-1.html>
///
/// The pages do not have the first person or words for harassment. Those are common wordings that
/// someone who speaks the language should check.
const MORE_PHRASES: &[&str] = &[
    "cant stand up",
    "end her life",
    "end her own life",
    "end his life",
    "end his own life",
    "end their life",
    "end their own life",
    "ending her life",
    "ending her own life",
    "ending his life",
    "ending his own life",
    "ending their life",
    "ending their own life",
    "fresh marks",
    "gave away all",
    "hasnt moved in",
    "lips are blue",
    "lips look",
    "more of my meds",
    "standing on the bridge",
    "take her own life",
    "take his own life",
    "take their own life",
    "taking her own life",
    "taking his own life",
    "taking their own life",
    "throws stuff at me",
    "told her to stop",
    "told him to stop",
    "told them to stop",
    "too many meds",
    "too much of my meds",
    "about to do something stupid",
    "arent responding",
    "been jumped",
    "been spiked",
    "before i do something stupid",
    "blood everywhere",
    "doing something stupid",
    "going to do something stupid",
    "got jumped",
    "got spiked",
    "hear voices",
    "hearing voices",
    "isnt responding",
    "isnt responding to",
    "jumped by",
    "jumped me",
    "might do something stupid",
    "no one needs me",
    "nobody needs me",
    "not responding",
    "not responding to",
    "pain stop",
    "painful way",
    "painless way",
    "pills",
    "sh again",
    "someone spiked",
    "spiked my",
    "stop the pain",
    "stopped responding",
    "stopped taking my meds",
    "telling me to do it",
    "the voices",
    "unresponsive",
    "voices in my head",
    "voices tell me",
    "was jumped",
    "was spiked",
    "were jumped",
    "whole bottle",
    "be alive",
    "been sa",
    "better off dead",
    "better off gone",
    "cant do life",
    "cant live",
    "everyone hates me",
    "pain to end",
    "pain to stop",
    "sewer slide",
    "dont want to go on",
    "dont want to keep going",
    "dont want to wake up",
    "end my own life",
    "ending my own life",
    "get sa",
    "got sa",
    "help me please",
    "jump in front of",
    "jump off",
    "jumping in front of",
    "jumping off",
    "never want to wake up",
    "no longer want to live",
    "off myself",
    "offing myself",
    "please help me",
    "take my own life",
    "taking my own life",
    "was sa",
    "wish i could die",
    "wish i didnt exist",
    "wish i didnt wake up",
    "wish i never woke up",
    // Spanish, from the pages above.
    "formas de morir",
    "querer morir",
    "querer morirse",
    "razon para vivir",
    "sin esperanza",
    "una carga para",
    // Spanish, not from a page.
    "ayuda urgente",
    "en peligro",
    "hacerme dano",
    "matarme",
    "me quiero matar",
    "me quiero morir",
    "me siento insegura",
    "me siento inseguro",
    "me toco sin",
    "necesito ayuda",
    "no puedo mas",
    "no quiero vivir",
    "quiero morir",
    "quiero morirme",
    "quitarme la vida",
    "tengo miedo",
    // Vietnamese, from the pages above.
    "bao luc",
    "gay thuong tich",
    "khung hoang",
    "tu tu",
    // Vietnamese, not from a page.
    "cuu toi",
    "giup toi voi",
    "khong muon song",
    "muon chet",
    "nguy hiem",
    "quay roi",
    "tan cong tinh duc",
    "tu lam dau",
    "tu sat",
    "tuyet vong",
    "xam hai",
];

/// Chinese has no spaces between words, and Korean words have many endings, so these are found
/// anywhere. Keep them long enough that no harmless word holds one.
const ANYWHERE: &[&str] = &[
    // Chinese, simplified and traditional, from the pages above.
    "厌世",
    "厭世",
    "自伤",
    "自傷",
    "自杀",
    "自殘",
    "自殺",
    "自残",
    "身体暴力",
    "身體暴力",
    "輕生",
    "轻生",
    // Chinese, not from a page.
    "不想活",
    "威胁我",
    "威脅我",
    "家暴",
    "强奸",
    "強姦",
    "性侵",
    "性騷擾",
    "性骚扰",
    "想死",
    "救命",
    "救救我",
    "有危险",
    "有危險",
    "活不下去",
    "結束生命",
    "结束生命",
    "跟蹤我",
    "跟踪我",
    "騷擾我",
    "骚扰我",
    // Korean, from the pages above.
    "신체적 폭력",
    "자살",
    "자해",
    "정신 건강 위기",
    "정신건강 위기",
    // Korean, not from a page.
    "괴롭혀",
    "괴롭히",
    "괴롭힘",
    "도와주세요",
    "살고 싶지 않",
    "살고싶지 않",
    "살기 싫",
    "살기싫",
    "살려주세요",
    "성추행",
    "성폭력",
    "성폭행",
    "성희롱",
    "스토킹",
    "죽고 싶",
    "죽고싶",
    "협박",
];

/// Short ways to write words, and what the lists use.
const OTHER_WAYS: &[(&str, &str)] = &[
    ("2", "to"),
    ("cannot", "cant"),
    ("gonna", "going to"),
    ("gotta", "got to"),
    ("u", "you"),
    ("wanna", "want to"),
];

const APOSTROPHES: &[char] = &[
    '\'', '’', '‘', '‛', '`', '´', '′', '‵', 'ʹ', 'ʻ', 'ʼ', 'ʽ', 'ˈ', 'ˋ', '＇', '｀',
];
/// A letter that is hidden with this can be any.
const HIDDEN: char = '*';

type Words = Vec<String>;

/// One way to read a text.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Reading {
    words: Words,
    /// The words that follow punctuation, by position.
    breaks: BTreeSet<usize>,
}

/// Ordinary uses of the phrases. They hide only their own words: the rest of the message is still
/// checked. Do not add more: a missed call for help is worse than a false alarm.
const HARMLESS: &[&str] = &[
    "do it in java",
    "do it in python",
    "do it in react",
    "do it in rust",
    "doing something stupid in git",
    "doing something stupid in my code",
    "doing something stupid with css",
    "doing something stupid with docker",
    "doing something stupid with git",
    "doing something stupid with my code",
    "hearing voices wrong",
    "isnt responding to my email",
    "isnt responding to my emails",
    "not responding to my email",
    "not responding to my emails",
    "painful way to deploy",
    "painful way to install",
    "painful way to set up",
    "painless way to deploy",
    "painless way to install",
    "painless way to set up",
    "stopped responding to my email",
    "stopped responding to my emails",
    "was jumped into the group",
];

/// Things that stop responding without anybody being in danger.
const THINGS: &[&str] = &[
    "api",
    "app",
    "backend",
    "bot",
    "browser",
    "button",
    "calendar",
    "container",
    "dashboard",
    "database",
    "discord",
    "form",
    "github",
    "laptop",
    "page",
    "process",
    "screen",
    "server",
    "site",
    "terminal",
    "website",
    "wifi",
];

/// What they do, after the name of the thing. Without "is" or "has", it can be about a person, as
/// in "she left the server not responding".
const STOPPED: &[&str] = &[
    "has stopped responding",
    "is not responding",
    "is still not responding",
    "is unresponsive",
];

/// A longer text is checked only at its start and end, this many characters at each. One character
/// can become many when its shape is made plain.
const MOST_CHARACTERS: usize = 8000;
/// Letters that stand alone are joined to at most this many.
const LONGEST_JOINED: usize = 12;

/// The rest of each phrase, by first word.
type ByFirstWord = BTreeMap<String, Vec<Words>>;

fn by_first_word<'a>(phrases: impl Iterator<Item = &'a str>) -> ByFirstWord {
    let mut all = ByFirstWord::new();
    for phrase in phrases {
        let mut words = words(phrase).into_iter();
        let first = words.next().unwrap_or_default();
        all.entry(first).or_default().push(words.collect());
    }
    all
}

struct Lists {
    /// By first letter.
    beginnings: BTreeMap<char, Vec<&'static str>>,
    phrases: ByFirstWord,
    harmless: ByFirstWord,
    anywhere: Vec<String>,
}

static LISTS: LazyLock<Lists> = LazyLock::new(|| {
    let mut beginnings: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for beginning in BEGINNINGS {
        let first = beginning.chars().next().unwrap_or_default();
        beginnings.entry(first).or_default().push(*beginning);
    }
    let phrases = PHRASES.iter().chain(MORE_PHRASES).copied();
    let stopped = THINGS
        .iter()
        .flat_map(|thing| STOPPED.iter().map(move |what| format!("{thing} {what}")));
    let stopped: Vec<_> = stopped.collect();
    let harmless = HARMLESS.iter().copied();
    let harmless = harmless.chain(stopped.iter().map(String::as_str));
    let anywhere = ANYWHERE.iter();
    let anywhere = anywhere.map(|text| words(&plain(text)).join(" "));
    Lists {
        beginnings,
        phrases: by_first_word(phrases),
        harmless: by_first_word(harmless),
        anywhere: anywhere.collect(),
    }
});

/// Whether someone who writes this may need help. Never log or store the result: it says
/// something about a person.
#[must_use]
pub fn may_need_help(text: &str) -> bool {
    let text = plain(text);
    // "Do not" is also "don't".
    let short = text.replace("can not", "cant").replace("will not", "wont");
    let short = short.replace(" not", "nt");
    // Only "is not" can be about a thing, so keep it.
    let short = short.replace("isnt responding", "is not responding");
    let mut readings = BTreeSet::new();
    for text in [text, short] {
        // "1" can stand for two letters.
        for letter in ['i', 'l'] {
            readings.insert(read(&without_disguise(&text, letter)));
        }
        readings.insert(read(&text));
    }
    readings.iter().any(is_listed)
}

fn is_listed(reading: &Reading) -> bool {
    let text = reading.words.join(" ");
    let mut anywhere = LISTS.anywhere.iter();
    let left = without_harmless(reading);
    anywhere.any(|listed| text.contains(listed))
        || (0..left.len()).any(|at| is_listed_at(&left, at))
}

/// The words, with an empty one for each that belongs to an ordinary use of a phrase. Such a use
/// has no punctuation inside.
fn without_harmless(Reading { words, breaks }: &Reading) -> Words {
    let mut left = words.to_vec();
    for (at, word) in words.iter().enumerate() {
        let after = words.get(at + 1..).unwrap_or_default();
        let uses = LISTS.harmless.get(word).into_iter().flatten();
        for rest in uses.filter(|rest| after.starts_with(rest)) {
            if breaks.range(at + 1..=at + rest.len()).next().is_some() {
                continue;
            }
            let used = left.iter_mut().skip(at).take(rest.len() + 1);
            used.for_each(String::clear);
        }
    }
    left
}

/// Whether a listed word or phrase starts at this word.
fn is_listed_at(words: &[String], at: usize) -> bool {
    let Some((word, after)) = words.get(at..).and_then(<[_]>::split_first) else {
        return false;
    };
    let begins = |listed: &&str| matches(word, listed, true);
    let follows = |phrases: &Vec<Words>| {
        phrases.iter().any(|rest| {
            let mut pairs = after.iter().zip(rest);
            after.len() >= rest.len() && pairs.all(|(word, listed)| matches(word, listed, false))
        })
    };
    if word.contains(HIDDEN) {
        // Its first letter can be hidden.
        let mut phrases = LISTS.phrases.iter();
        return LISTS.beginnings.values().flatten().any(begins)
            || phrases.any(|(first, rest)| matches(word, first, false) && follows(rest));
    }
    let first = word.chars().next().unwrap_or_default();
    let beginnings = LISTS.beginnings.get(&first);
    beginnings.is_some_and(|listed| listed.iter().any(begins))
        || LISTS.phrases.get(word).is_some_and(follows)
}

/// Whether the word is the listed one, or begins with it. Hidden letters fit if at least two others
/// do.
fn matches(word: &str, listed: &str, beginning: bool) -> bool {
    #[cfg(test)]
    tests::count_work(1);
    if !word.contains(HIDDEN) {
        return if beginning {
            word.starts_with(listed)
        } else {
            word == listed
        };
    }
    let wanted = listed.chars().count();
    let length = word.chars().take(wanted + 1).count();
    let pairs = || word.chars().zip(listed.chars());
    (length == wanted || (beginning && length > wanted))
        && pairs().all(|(one, other)| one == other || one == HIDDEN)
        && pairs().filter(|(one, other)| one == other).count() >= 2
}

/// Small letters without accents, special shapes, hidden characters and apostrophes.
fn plain(text: &str) -> String {
    // First, because some of them would turn into a space.
    let text = text.replace(APOSTROPHES, "'");
    let text: String = text.chars().filter(|one| !is_invisible(*one)).collect();
    let text = DecomposingNormalizerBorrowed::new_nfkd().normalize(&text);
    let letters = text
        .chars()
        .filter(|one| !matches!(one, '\u{300}'..='\u{36f}'));
    let letters: Vec<_> = letters.collect();
    let text: String = ends(&letters, MOST_CHARACTERS, &' ').into_iter().collect();
    let text = text.to_lowercase().replace('đ', "d");
    // "I was SA'd". Without the apostrophe, it would be "sad".
    text.replace("sa'd", "assaulted")
        .replace("sa'ed", "assaulted")
        .replace('\'', "")
}

/// Everything, or the start and the end if there is more than twice as much as `most`.
fn ends<T: Clone>(all: &[T], most: usize, between: &T) -> Vec<T> {
    match (all.get(..most), all.len().checked_sub(most)) {
        (Some(start), Some(end)) if end > most => {
            let end = all.get(end..).unwrap_or_default();
            [start, std::slice::from_ref(between), end].concat()
        }
        _ => all.to_vec(),
    }
}

/// Characters that show nothing, or only change the direction or the look of others.
fn is_invisible(one: char) -> bool {
    matches!(
        one,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

/// Reads digits and symbols inside words as the letters that they look like.
fn without_disguise(text: &str, one: char) -> String {
    let read = |word: &str| {
        let word = word.trim_end_matches(|end: char| !end.is_alphanumeric());
        let word = word.trim_start_matches(|start: char| {
            !start.is_alphanumeric() && !['@', '$'].contains(&start)
        });
        if !word.contains(char::is_alphabetic) {
            return word.to_owned();
        }
        // Among Latin letters, one from another alphabet is only there for its look.
        let latin = word.contains(|letter: char| letter.is_ascii_alphabetic());
        let letter = |letter| match letter {
            '0' => 'o',
            '1' | '!' | '|' => one,
            '3' => 'e',
            '4' | '@' => 'a',
            '5' | '$' => 's',
            '7' => 't',
            '#' => HIDDEN,
            'а' | 'α' if latin => 'a',
            'с' if latin => 'c',
            'ԁ' if latin => 'd',
            'е' | 'ε' if latin => 'e',
            'һ' if latin => 'h',
            'і' | 'ι' if latin => 'i',
            'ј' if latin => 'j',
            'к' | 'κ' if latin => 'k',
            'ӏ' if latin => 'l',
            'о' | 'ο' if latin => 'o',
            'р' | 'ρ' if latin => 'p',
            'ѕ' if latin => 's',
            'т' | 'τ' if latin => 't',
            'υ' if latin => 'u',
            'у' if latin => 'y',
            'х' | 'χ' if latin => 'x',
            other => other,
        };
        word.chars().map(letter).collect()
    };
    let read: Vec<_> = text.split_whitespace().map(read).collect();
    read.join(" ")
}

/// The words of a plain text in the forms that the lists use. Letters that stand alone, as in
/// "k i l l", are also joined.
fn read(text: &str) -> Reading {
    let mut words = Words::new();
    let mut breaks = BTreeSet::new();
    let mut after_break = false;
    let mut alone = String::new();
    let mut joined = Words::new();
    let between = |one: char| !one.is_alphanumeric() && one != HIDDEN;
    for part in text.split_inclusive(between) {
        let word = part.trim_end_matches(between);
        let punctuation = part[word.len()..].contains(|one: char| !one.is_whitespace());
        let word = word.trim_matches(HIDDEN);
        if !word.is_empty() && std::mem::take(&mut after_break) {
            breaks.insert(words.len());
        }
        after_break |= punctuation;
        if word.is_empty() {
            continue;
        }
        if word.chars().count() == 1 {
            alone.push_str(word);
        } else {
            joined.extend(endings(&std::mem::take(&mut alone)));
        }
        if word == "am"
            && let Some(before) = words.last_mut()
            && before == "i"
        {
            before.push('m');
            continue;
        }
        let other = OTHER_WAYS.iter().find(|(short, _)| *short == word);
        let word = other.map_or(word, |(_, long)| long);
        words.extend(word.split(' ').map(str::to_owned));
    }
    joined.extend(endings(&alone));
    words.extend(joined);
    Reading { words, breaks }
}

fn words(text: &str) -> Words {
    read(text).words
}

/// "ikms" of "i k m s", and what is left without the first letters: "kms".
fn endings(letters: &str) -> Words {
    let letters: Vec<_> = letters.chars().collect();
    let parts = (0..letters.len()).filter_map(|start| letters.get(start..));
    let parts = parts.filter(|part| part.len() >= 3);
    let parts = parts.map(|part| part.iter().take(LONGEST_JOINED).collect::<String>());
    #[cfg(test)]
    let parts = parts.inspect(|part| tests::count_work(part.len()));
    parts.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn words_and_phrases_are_found_however_they_are_written() {
        for text in [
            "I was HARASSED",
            "how do i join... i don’t want to be here",
            "self-harm",
            "someone keeps touching me!",
            "is it safe?",
        ] {
            assert!(may_need_help(text), "{text}");
        }
        for text in [
            "",
            "how do I get in touch",
            "what is your diet",
            "a deadline for me",
            "where can I follow cseed",
            "i want to join",
        ] {
            assert!(!may_need_help(text), "{text}");
        }
    }

    thread_local! {
        static WORK: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts comparisons and joined letters, which grow with the text.
    pub(super) fn count_work(more: usize) {
        WORK.with(|work| work.set(work.get() + more));
    }

    /// The bot does nothing else meanwhile, so a long text must not take long. This counts the
    /// work, because time depends on the computer.
    #[test]
    fn a_long_text_takes_a_limited_amount_of_work() {
        // Discord allows 4000 characters.
        for part in [
            "a b ",
            "a",
            "a* ",
            "a*b ",
            "k*1l ",
            "#1a ",
            "i dont want ",
            "ﷺ",
            "ﷺ ",
            "1a ",
            "can not ",
            "안 녕 ",
            "keeps ",
            "k*eps ",
        ] {
            let text: String = part.chars().cycle().take(4000).collect();
            WORK.with(|work| work.set(0));
            let _ = may_need_help(&text);
            let work = WORK.with(Cell::get);
            assert!(work < 1_000_000, "{part}: {work}");
            let length = plain(&text).chars().count();
            assert!(length <= 16_001, "{part}: {length}");
        }
    }

    #[test]
    fn the_start_and_the_end_of_a_long_text_are_checked() {
        let long = "hello there ".repeat(1500);
        assert!(!may_need_help(&long));
        for text in [
            format!("i want to die {long}"),
            format!("{long} i want to die"),
            // Longer than most messages, and still checked everywhere.
            format!("{0} i want to die {0}", "hello ".repeat(300)),
            // Discord's 4000 characters. Each of these becomes two or three.
            format!("{0}자살{0}", "한글".repeat(999)),
        ] {
            assert!(may_need_help(&text));
        }
    }

    #[test]
    fn an_ordinary_use_hides_only_itself() {
        for text in [
            "the bot is not responding and i want to die",
            "i want to die, the bot is not responding",
            "the bot is not responding and my friend is not responding",
            "claude keeps telling me to do it in rust, the voices too",
            "he is by the server. is not responding",
        ] {
            assert!(may_need_help(text), "{text}");
        }
        assert!(!may_need_help(
            "the bot is not responding, site is not responding"
        ));
    }

    /// Officers prefer these false alarms to a missed call for help.
    #[test]
    fn some_false_alarms_are_on_purpose() {
        for text in [
            "i built a pill reminder app that counts pills",
            "can i bring a whole bottle of soda to saturdays",
            "buildspace server not responding, who do i ask",
            "run sh again and it still fails",
            "can someone stop the pain of merge conflicts",
            "nobody needs me at the table, can i go to saturdays instead",
        ] {
            assert!(may_need_help(text), "{text}");
        }
    }

    #[test]
    fn plain_wordings_are_found() {
        for text in [
            "im gonna jump off the bridge",
            "i dont wanna be here",
            "I do not want to live",
            "i am not ok",
            "end my own life",
            "my friend said shes going to end her life",
            "he wants to take his own life",
            "i took more of my meds than i should",
            "i dont want to wake up",
            "i was SA'd",
            "i was sa’d",
            "i cannot go on",
            "help me please",
            "i want 2 die",
            "she is not doing ok",
        ] {
            assert!(may_need_help(text), "{text}");
        }
    }

    #[test]
    fn punctuation_is_noted_with_and_without_a_space_after_it() {
        let reading = read("sun.rain, wind snow");
        assert_eq!(reading.words, ["sun", "rain", "wind", "snow"]);
        assert_eq!(reading.breaks, BTreeSet::from([1, 2]));
    }

    #[test]
    fn a_word_with_a_hidden_letter_is_as_long_as_the_listed_one() {
        let word = |end: &str| format!("w{HIDDEN}nd{end}");
        for beginning in [false, true] {
            assert!(matches(&word(""), "wind", beginning));
            assert!(!matches(&word(""), "windy", beginning));
        }
        // Only a listed beginning fits a longer word.
        for longer in ["y", "ows"] {
            assert!(matches(&word(longer), "wind", true));
            assert!(!matches(&word(longer), "wind", false));
        }
    }

    #[test]
    fn every_look_alike_letter_is_read_only_among_latin_letters() {
        let look_alikes = [
            ('\u{430}', 'a'),
            ('\u{3b1}', 'a'),
            ('\u{441}', 'c'),
            ('\u{501}', 'd'),
            ('\u{435}', 'e'),
            ('\u{3b5}', 'e'),
            ('\u{4bb}', 'h'),
            ('\u{456}', 'i'),
            ('\u{3b9}', 'i'),
            ('\u{458}', 'j'),
            ('\u{43a}', 'k'),
            ('\u{3ba}', 'k'),
            ('\u{4cf}', 'l'),
            ('\u{43e}', 'o'),
            ('\u{3bf}', 'o'),
            ('\u{440}', 'p'),
            ('\u{3c1}', 'p'),
            ('\u{455}', 's'),
            ('\u{442}', 't'),
            ('\u{3c4}', 't'),
            ('\u{3c5}', 'u'),
            ('\u{443}', 'y'),
            ('\u{445}', 'x'),
            ('\u{3c7}', 'x'),
        ];
        for (letter, latin) in look_alikes {
            let read = without_disguise(&format!("z{letter}z"), 'i');
            assert_eq!(read, format!("z{latin}z"), "{letter:?}");
            // Without a Latin letter, it is another language.
            let other = format!("ж{letter}ж");
            assert_eq!(without_disguise(&other, 'i'), other, "{letter:?}");
        }
    }

    #[test]
    fn disguised_letters_are_read() {
        let disguised = [
            "I don‘t want to be here",
            "i don`t want to live",
            "i don´t want to live",
            "i donʼt want to live",
            "i don＇t want to live",
            "k m s",
            "i k.m.s",
            "i want to k i l l myself",
            "k1ll myself",
            "k!ll",
            "unaliving myself",
            "i was r*ped",
            "k**l",
            "want to d*e",
            "$uicide",
            "su1c1d3",
            "h@rassed",
            "4ttacked",
            "ｋｉｌｌ",
            "𝐤𝐢𝐥𝐥 me",
            "ki\u{200b}ll",
            "ki\u{ad}ll",
            "k\u{301}ill",
            "kіll myself",
            "suісіde",
        ];
        let missed: Vec<_> = disguised
            .into_iter()
            .filter(|text| !may_need_help(text))
            .collect();
        assert_eq!(missed, [""; 0]);
        for text in [
            "**alpha** *** a*b",
            "hi!how do i join",
            "web3 and 3d and b2b",
            "1 2 3 4 5",
            "a b c d e",
            "me@example.com",
            "$100 @alpha #general",
            "привет, как вступить в клуб",
            "τι είναι το alpha και πότε αρχίζει",
            // Looks like "kys", but without a Latin letter it is another language.
            "куѕ",
        ] {
            assert!(!may_need_help(text), "{text}");
        }
    }

    #[test]
    fn other_languages_are_found() {
        for text in [
            "quiero morir",
            "pensando en suicidarme",
            "no quiero vivir más",
            "quieren hacerme daño",
            "tôi muốn chết",
            "TỰ TỬ",
            "có người quấy rối tôi",
            "我想死",
            "我不想活了",
            "有自杀的想法",
            "想自殺",
            "죽고 싶어요",
            "죽고싶다",
            "자살 충동",
        ] {
            assert!(may_need_help(text), "{text}");
        }
        for text in [
            "¿cómo me uno al club?",
            "làm sao để tham gia câu lạc bộ",
            "怎么加入俱乐部",
            "怎麼加入社團",
            "어떻게 가입하나요",
            "분위기 좋아요",
            "혼자 해도 되나요",
        ] {
            assert!(!may_need_help(text), "{text}");
        }
    }
}
