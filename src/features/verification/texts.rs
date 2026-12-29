//! What the bot says, read from `messages.txt` or the file that replaces it.

use std::{collections::HashMap, fs};

const DEFAULTS: &str = include_str!("messages.txt");

/// Discord's limit for one message.
const LONGEST: usize = 2000;

macro_rules! texts {
    ($($name:ident),+ $(,)?) => {
        /// Every text, by its name in the file.
        #[derive(Clone, Debug)]
        pub(super) struct Texts { $(pub $name: String,)+ }

        impl Texts {
            fn parse(file: &str, privacy_url: &str) -> Result<Self, &'static str> {
                let mut sections = sections(file)?;
                let texts = Self {
                    $($name: sections
                        .remove(stringify!($name))
                        .filter(|text| !text.is_empty())
                        .ok_or("names a file that lacks one of the texts")?,)+
                };
                if sections.is_empty() {
                    texts.check(privacy_url)
                } else {
                    Err("names a file with a text that the bot does not know")
                }
            }

            /// All that go to Discord.
            fn messages(&self) -> impl Iterator<Item = &str> {
                [$((stringify!($name), self.$name.as_str())),+]
                    .into_iter()
                    .filter(|(name, _)| *name != "email")
                    .map(|(_, text)| text)
            }
        }
    };
}

texts!(
    invite,
    reminder,
    channel,
    code_sent,
    bad_address,
    cooldown,
    person_limit,
    address_limit,
    locked,
    capacity,
    wrong_code,
    out_of_tries,
    no_code,
    verified,
    role_delayed,
    welcome,
    already_verified,
    other_account,
    not_in_server,
    screening,
    trouble,
    reminder_set,
    reminder_used,
    declined,
    nickname_set,
    nickname_unknown,
    nickname_failed,
    email,
);

fn sections(file: &str) -> Result<HashMap<&str, String>, &'static str> {
    let mut sections: HashMap<&str, String> = HashMap::new();
    let mut current = None;
    for line in file.lines() {
        let name = line
            .trim()
            .strip_prefix("=== ")
            .and_then(|rest| rest.strip_suffix(" ==="));
        if let Some(name) = name {
            if sections.insert(name, String::new()).is_some() {
                return Err("names a file that has the same text twice");
            }
            current = Some(name);
        } else if let Some(text) = current.and_then(|name| sections.get_mut(name)) {
            text.push_str(line);
            text.push('\n');
        }
    }
    for text in sections.values_mut() {
        *text = text.trim().to_owned();
    }
    Ok(sections)
}

impl Texts {
    /// Reads the file at `path`, or the built-in texts.
    pub(super) fn load(path: Option<&str>, privacy_url: &str) -> Result<Self, &'static str> {
        match path {
            None => Self::parse(DEFAULTS, privacy_url),
            Some(path) => Self::parse(
                &fs::read_to_string(path)
                    .map_err(|_| "names a file that cannot be read as text")?,
                privacy_url,
            ),
        }
    }

    fn check(mut self, privacy_url: &str) -> Result<Self, &'static str> {
        for text in [&mut self.invite, &mut self.channel] {
            if !text.contains("{privacy_link}") {
                return Err("names a file whose invite or channel text lacks {privacy_link}");
            }
            // Without < and >, Discord adds a large preview of the page.
            *text = text.replace("{privacy_link}", &format!("<{privacy_url}>"));
        }
        let (subject, body) = self.email.split_once('\n').unwrap_or((&self.email, ""));
        if subject.contains('{') {
            // It shows on a locked screen.
            return Err("names a file whose email subject has something to fill in");
        }
        if !body.contains("{code}") || !body.contains("{username}") {
            return Err("names a file whose email lacks {code} or {username}");
        }
        // As it is sent. Discord counts UTF-16. The welcome guide follows one of the other two.
        let length = |text: &str| text.replace("{left}", "4").encode_utf16().count();
        let welcome =
            length(&self.verified).max(length(&self.role_delayed)) + 2 + length(&self.welcome);
        if welcome > LONGEST || self.messages().any(|text| length(text) > LONGEST) {
            return Err("names a file with a text that is too long for Discord");
        }
        Ok(self)
    }

    /// The email's subject and text. No link can come from `username`; see [`plain_username`].
    pub(super) fn email(&self, username: &str, code: &str) -> (String, String) {
        let (subject, body) = self.email.split_once('\n').unwrap_or_default();
        let (first, last) = code.split_at(code.len() / 2);
        let body = body
            .trim()
            .replace("{code}", &format!("{first} {last}"))
            .replace("{username}", &plain_username(username));
        (subject.trim().to_owned(), body)
    }
}

/// The requester chose this name and someone else may read it, so it must not turn into a link
/// or hold a message.
fn plain_username(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(32)
        // Looks like a full stop, but mail programs do not make `free.example` a link.
        .map(|c| if c == '.' { '\u{2024}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    const LINK: &str = "https://example.com/privacy";

    #[test]
    fn the_built_in_texts_are_complete() {
        let texts = Texts::load(None, LINK).unwrap();
        assert!(texts.invite.contains("**Verify**"));
        for text in [&texts.invite, &texts.channel] {
            assert!(text.contains("<https://example.com/privacy>"), "{text}");
        }
        assert!(texts.wrong_code.contains("{left}"));
        let (subject, body) = texts.email("person_1", "012345");
        assert!(!subject.contains("012"), "{subject}");
        assert!(body.contains("012 345") && body.contains("\"person_1\""));
        assert!(!body.contains('{'), "{body}");
        // A code that is typed by hand needs no link, and scanners open links.
        assert!(!body.contains("://"), "{body}");
    }

    #[test]
    fn a_username_cannot_become_a_link_or_a_message() {
        assert_eq!(plain_username("free.example"), "free\u{2024}example");
        assert_eq!(plain_username("a\r\n<b>{code} https://x"), "abcodehttpsx");
        assert_eq!(plain_username(&"x".repeat(99)).len(), 32);
        let texts = Texts::load(None, LINK).unwrap();
        // A name that looks like a placeholder is not filled in.
        assert!(!texts.email("{code}", "012345").1.contains("\"012"));
    }

    #[test]
    fn a_replacement_file_is_checked() {
        let load = |text: &str| {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(text.as_bytes()).unwrap();
            Texts::load(file.path().to_str(), LINK)
        };
        assert_eq!(
            load(DEFAULTS).unwrap().invite,
            Texts::load(None, LINK).unwrap().invite
        );
        let edited = DEFAULTS.replace("=== declined ===", "=== declined ===\nEdited.");
        assert!(load(&edited).unwrap().declined.starts_with("Edited."));
        for (text, problem) in [
            (DEFAULTS.replace("=== invite ===", ""), "lacks one"),
            (format!("{DEFAULTS}\n=== other ===\nx"), "does not know"),
            (format!("{DEFAULTS}\n=== invite ===\nx"), "twice"),
            (DEFAULTS.replace("{code}", "code"), "lacks {code}"),
            (DEFAULTS.replace("{privacy_link}", ""), "{privacy_link}"),
            (DEFAULTS.replace("Your cseed Discord", "{code}"), "subject"),
            (DEFAULTS.replace("Hi again!", &"x".repeat(2000)), "too long"),
        ] {
            let error = load(&text).unwrap_err();
            assert!(error.contains(problem), "{error}");
        }
        assert!(Texts::load(Some("missing"), LINK).is_err());
    }
}
