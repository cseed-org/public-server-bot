//! Which addresses a code may be sent to.

use secrecy::{ExposeSecret as _, SecretString};

/// The same schools as the website's sign-up.
const DOMAINS: [&str; 2] = ["uw.edu", "cs.washington.edu"];

/// A school address in the one form the website stores: lower case and without its `+tag`. The
/// lookup and the email both use it, never the text as typed.
#[derive(Clone, Debug)]
pub(super) struct Address(SecretString);

impl Address {
    /// Checks what was typed first, because dropping the `+tag` would hide what was in it.
    pub(super) fn parse(typed: &str) -> Option<Self> {
        let typed = typed.trim();
        // Some other letters have an ASCII lower case, such as the Kelvin sign.
        if !typed.is_ascii() {
            return None;
        }
        let lower = typed.to_ascii_lowercase();
        let (local, domain) = lower.split_once('@')?;
        if !DOMAINS.contains(&domain) || !is_local_part(local) {
            return None;
        }
        let mailbox = match local.find('+') {
            Some(plus) if plus > 0 => &local[..plus],
            _ => local,
        };
        is_local_part(mailbox).then(|| Self(format!("{mailbox}@{domain}").into()))
    }

    pub(super) const fn secret(&self) -> &SecretString {
        &self.0
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        self.0.expose_secret().as_bytes()
    }
}

/// The website's rule: words of these characters with single full stops between them.
fn is_local_part(local: &str) -> bool {
    let is_word = |word: &str| {
        !word.is_empty()
            && word.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || b"!#$%&'*+-/=?^_`{|}~".contains(&c)
            })
    };
    local.len() <= 64 && local.split('.').all(is_word)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canonical(typed: &str) -> Option<String> {
        Address::parse(typed).map(|address| address.secret().expose_secret().to_owned())
    }

    #[test]
    fn one_mailbox_has_one_form() {
        for (typed, expected) in [
            ("person@uw.edu", "person@uw.edu"),
            ("  PerSon@UW.edu \n", "person@uw.edu"),
            ("person+club@uw.edu", "person@uw.edu"),
            ("person+a+b@uw.edu", "person@uw.edu"),
            (
                "first.last@cs.washington.edu",
                "first.last@cs.washington.edu",
            ),
            // The website keeps these too.
            ("+person@uw.edu", "+person@uw.edu"),
        ] {
            assert_eq!(canonical(typed).as_deref(), Some(expected), "{typed}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        for typed in [
            "",
            "person",
            "@uw.edu",
            "person@",
            "person@example.com",
            "person@uw.edu.example.com",
            "person@x.uw.edu",
            "person@uw.edu@uw.edu",
            "vic+,mal@uw.edu",
            "vic,mal@uw.edu",
            "vic;mal@uw.edu",
            "vic+;mal@uw.edu",
            "\"vic\"@uw.edu",
            "vic+\"x@uw.edu",
            "<vic@uw.edu>",
            "vic+<mal@uw.edu",
            "(vic)mal@uw.edu",
            "vic[mal]@uw.edu",
            "vic mal@uw.edu",
            "vic+ mal@uw.edu",
            "vic+\r\nbcc:mal@uw.edu",
            "vic\\mal@uw.edu",
            ".vic@uw.edu",
            "vic.@uw.edu",
            "vi..c@uw.edu",
            // Fine as typed, but not once the tag is gone.
            "vic.+x@uw.edu",
            // The Kelvin sign, and a full-width letter.
            "\u{212a}im@uw.edu",
            "\u{ff56}ic@uw.edu",
        ] {
            assert_eq!(canonical(typed), None, "{typed:?}");
        }
        assert!(canonical(&format!("{}@uw.edu", "x".repeat(64))).is_some());
        assert!(canonical(&format!("{}@uw.edu", "x".repeat(65))).is_none());
    }

    /// Whatever is typed, an accepted address is one plain mailbox at a school, and typing the
    /// accepted form again changes nothing.
    #[test]
    fn random_text_never_breaks_the_rule() {
        const PIECES: [&str; 24] = [
            "a",
            "Z",
            "7",
            ".",
            "+",
            "@",
            "uw.edu",
            "@uw.edu",
            "@UW.EDU",
            "@cs.washington.edu",
            ",",
            ";",
            "\"",
            "'",
            "<",
            ">",
            "(",
            "[",
            " ",
            "\n",
            "\\",
            "\u{212a}",
            "\0",
            ":",
        ];
        let mut seed: u64 = 0x5eed;
        let mut next = |limit: usize| {
            // Numerical Recipes' generator: the same numbers in every run.
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % limit
        };
        let mut accepted = 0;
        for _ in 0..200_000 {
            let mut typed: String = (0..=next(6)).map(|_| PIECES[next(PIECES.len())]).collect();
            if next(2) == 0 {
                typed.push_str("@uw.edu");
            }
            let Some(address) = canonical(&typed) else {
                continue;
            };
            accepted += 1;
            let (local, domain) = address.split_once('@').unwrap();
            assert!(DOMAINS.contains(&domain), "{typed:?}");
            assert!(
                !address.contains([
                    ',', ';', '"', '<', '>', '(', '[', ' ', '\n', '\\', ':', '\0'
                ]),
                "{typed:?}"
            );
            assert!(
                !local.is_empty() && (local.starts_with('+') || !local.contains('+')),
                "{typed:?}"
            );
            assert_eq!(canonical(&address).as_ref(), Some(&address), "{typed:?}");
        }
        assert!(accepted > 1000, "{accepted}");
    }
}
