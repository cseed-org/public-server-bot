//! Codes and the keyed hashes that the database holds instead of codes and addresses.

use super::address::Address;
use crate::error::Failure;
use aws_lc_rs::{
    hmac::{self, HMAC_SHA256},
    rand,
};
use secrecy::{ExposeSecret as _, SecretString};
use std::fmt::Write as _;
use twilight_model::id::{Id, marker::UserMarker};

/// Two separate keys, both kept outside the database and its backups.
pub(super) struct Keys {
    codes: hmac::Key,
    addresses: hmac::Key,
}

/// What a code is good for: one person, one address and one request.
pub(super) struct Binding<'a> {
    pub request: &'a str,
    pub person: Id<UserMarker>,
    pub address_hash: &'a [u8],
}

impl Binding<'_> {
    fn message(&self, code: &str) -> Vec<u8> {
        let mut message = format!("{}|{}|{code}|", self.request, self.person).into_bytes();
        message.extend_from_slice(self.address_hash);
        message
    }
}

impl Keys {
    pub(super) fn new(codes: &SecretString, addresses: &SecretString) -> Self {
        let key =
            |secret: &SecretString| hmac::Key::new(HMAC_SHA256, secret.expose_secret().as_bytes());
        Self {
            codes: key(codes),
            addresses: key(addresses),
        }
    }

    pub(super) fn address_hash(&self, address: &Address) -> Vec<u8> {
        hmac::sign(&self.addresses, address.as_bytes())
            .as_ref()
            .to_vec()
    }

    pub(super) fn code_hash(&self, binding: &Binding<'_>, code: &str) -> Vec<u8> {
        hmac::sign(&self.codes, &binding.message(code))
            .as_ref()
            .to_vec()
    }

    /// A number for each day that nobody else can work out, and that a restart does not change.
    pub(super) fn number_of_day(&self, day: i64) -> u8 {
        // An address has an @, so this can never be the hash of one.
        let hash = hmac::sign(&self.addresses, format!("day {day}").as_bytes());
        hash.as_ref().first().copied().unwrap_or_default()
    }

    /// Compares in constant time.
    pub(super) fn matches(&self, binding: &Binding<'_>, code: &str, hash: &[u8]) -> bool {
        hmac::verify(&self.codes, &binding.message(code), hash).is_ok()
    }
}

fn random<const N: usize>() -> Result<[u8; N], Failure> {
    let mut bytes = [0; N];
    rand::fill(&mut bytes).map_err(|_| Failure("no secure random numbers"))?;
    Ok(bytes)
}

/// Six digits, each code equally likely.
pub(super) fn new_code() -> Result<String, Failure> {
    const CODES: u32 = 1_000_000;
    loop {
        let number = u32::from_le_bytes(random()?);
        // The numbers above the last full million would make some codes more likely.
        if number < u32::MAX - u32::MAX % CODES {
            return Ok(format!("{:06}", number % CODES));
        }
    }
}

/// A name for one request. It is also what stops Resend from sending the same email twice.
pub(super) fn new_request() -> Result<String, Failure> {
    Ok(random::<16>()?
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        }))
}

/// The six digits in what was typed, or `None`. The email shows a space in the middle.
pub(super) fn typed_code(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (code.len() == 6 && code.bytes().all(|c| c.is_ascii_digit())).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_code_works_only_for_its_person_address_and_request() {
        let keys = Keys::new(&"one".into(), &"two".into());
        let address = keys.address_hash(&Address::parse("a@uw.edu").unwrap());
        let other = keys.address_hash(&Address::parse("b@uw.edu").unwrap());
        assert_eq!(
            address,
            keys.address_hash(&Address::parse("A+x@uw.edu").unwrap())
        );
        let binding = |request, person, address_hash| Binding {
            request,
            person: Id::new(person),
            address_hash,
        };
        let right = binding("r1", 1, &address);
        let hash = keys.code_hash(&right, "012345");
        assert!(keys.matches(&right, "012345", &hash));
        assert!(!keys.matches(&right, "012346", &hash));
        assert!(!keys.matches(&binding("r2", 1, &address), "012345", &hash));
        assert!(!keys.matches(&binding("r1", 2, &address), "012345", &hash));
        assert!(!keys.matches(&binding("r1", 1, &other), "012345", &hash));
        let rotated = Keys::new(&"three".into(), &"two".into());
        assert!(!rotated.matches(&right, "012345", &hash));
    }

    #[test]
    fn codes_and_requests_are_random() {
        let codes: HashSet<_> = (0..500).map(|_| new_code().unwrap()).collect();
        assert!(codes.len() > 480, "{}", codes.len());
        assert!(
            codes
                .iter()
                .all(|code| typed_code(code).as_ref() == Some(code))
        );
        assert_ne!(new_request().unwrap(), new_request().unwrap());
        assert_eq!(new_request().unwrap().len(), 32);
    }

    #[test]
    fn a_typed_code_may_have_spaces() {
        assert_eq!(typed_code(" 012 345\n").as_deref(), Some("012345"));
        assert_eq!(typed_code("012-345").as_deref(), Some("012345"));
        for wrong in ["", "12345", "1234567", "12345a", "١٢٣٤٥٦"] {
            assert_eq!(typed_code(wrong), None, "{wrong}");
        }
    }
}
