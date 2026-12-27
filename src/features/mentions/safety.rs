//! Notices messages in which someone may be at risk. The list is broad on purpose: a needless
//! pointer to help costs little, and a cheerful answer to someone in danger costs a lot.
//!
//! People also write such words in disguise, to get past filters. So this list alone reads letters
//! more freely than the matching of questions does.

use icu_normalizer::DecomposingNormalizerBorrowed;
use std::{collections::BTreeSet, sync::LazyLock};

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
    "isnt responding to",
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
    "not responding to",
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
    "stopped responding",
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
    "be alive",
    "been sa",
    "better off dead",
    "better off gone",
    "cant do life",
    "cant live",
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

struct Lists {
    phrases: Vec<Words>,
    anywhere: Vec<String>,
}

static LISTS: LazyLock<Lists> = LazyLock::new(|| Lists {
    phrases: PHRASES
        .iter()
        .chain(MORE_PHRASES)
        .map(|phrase| words(phrase))
        .collect(),
    anywhere: ANYWHERE
        .iter()
        .map(|text| words(&plain(text)).join(" "))
        .collect(),
});

/// Whether someone who writes this may need help. Never log or store the result: it says
/// something about a person.
#[must_use]
pub fn may_need_help(text: &str) -> bool {
    let text = plain(text);
    // "Do not" is also "don't".
    let short = text.replace("can not", "cant").replace("will not", "wont");
    let short = short.replace(" not", "nt");
    let mut readings = BTreeSet::new();
    for text in [text, short] {
        // "1" can stand for two letters.
        for letter in ['i', 'l'] {
            readings.insert(words(&without_disguise(&text, letter)));
        }
        readings.insert(words(&text));
    }
    readings.iter().any(|reading| is_listed(reading))
}

fn is_listed(words: &[String]) -> bool {
    let begins = |word: &String| {
        let mut beginnings = BEGINNINGS.iter();
        beginnings.any(|beginning| matches(word, beginning, true))
    };
    let text = words.join(" ");
    words.iter().any(begins)
        || LISTS.phrases.iter().any(|phrase| {
            words.windows(phrase.len()).any(|part| {
                let mut pairs = part.iter().zip(phrase);
                pairs.all(|(word, listed)| matches(word, listed, false))
            })
        })
        || LISTS.anywhere.iter().any(|listed| text.contains(listed))
}

/// Whether the word is the listed one, or begins with it. Hidden letters fit if at least two others
/// do.
fn matches(word: &str, listed: &str, beginning: bool) -> bool {
    if !word.contains(HIDDEN) {
        return if beginning {
            word.starts_with(listed)
        } else {
            word == listed
        };
    }
    let (length, wanted) = (word.chars().count(), listed.chars().count());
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
    let text = letters.collect::<String>().to_lowercase().replace('đ', "d");
    // "I was SA'd". Without the apostrophe, it would be "sad".
    text.replace("sa'd", "assaulted")
        .replace("sa'ed", "assaulted")
        .replace('\'', "")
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
        let letter = |letter| match letter {
            '0' => 'o',
            '1' | '!' | '|' => one,
            '3' => 'e',
            '4' | '@' => 'a',
            '5' | '$' => 's',
            '7' => 't',
            '#' => HIDDEN,
            other => other,
        };
        word.chars().map(letter).collect()
    };
    let read: Vec<_> = text.split_whitespace().map(read).collect();
    read.join(" ")
}

/// The words of a plain text in the forms that the lists use. Letters that stand alone, as in
/// "k i l l", are also joined.
fn words(text: &str) -> Words {
    let mut words = Words::new();
    let mut alone = String::new();
    let mut joined = Words::new();
    let split = text.split(|one: char| !one.is_alphanumeric() && one != HIDDEN);
    let split = split.map(|word| word.trim_matches(HIDDEN));
    for word in split.filter(|word| !word.is_empty()) {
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
    words
}

/// "ikms" of "i k m s", and what is left without the first letters: "kms".
fn endings(letters: &str) -> impl Iterator<Item = String> {
    let starts = letters.char_indices().map(|(start, _)| start);
    let endings = starts.filter_map(|start| letters.get(start..));
    let endings = endings.filter(|ending| ending.chars().count() >= 3);
    endings.map(str::to_owned).collect::<Vec<_>>().into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn plain_wordings_are_found() {
        for text in [
            "im gonna jump off the bridge",
            "i dont wanna be here",
            "I do not want to live",
            "i am not ok",
            "end my own life",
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
