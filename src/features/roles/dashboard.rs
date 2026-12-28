//! The officer dashboard's list of Launchpad builders and mentors.

pub use crate::dashboard::Dashboard;

use crate::{
    dashboard::NoAnswer,
    error::{Failure, SendError},
};
use rustls::{SupportedCipherSuite, crypto::aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384};
use secrecy::ExposeSecret as _;
use std::collections::BTreeSet;
use twilight_model::id::{Id, marker::UserMarker};

const PATH: &str = "/api/bot/launchpad-roles";
/// Enough for more than 10,000 people.
const LIST_BYTES: usize = 1024 * 1024;

const UNREADABLE: SendError = SendError::Temporary("the dashboard's answer could not be read");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Builder,
    Mentor,
}

/// Who has which Launchpad role. One person can have both.
pub type LaunchpadList = BTreeSet<(Id<UserMarker>, Kind)>;

/// What a missing answer means for the Launchpad roles.
pub(super) const fn explain(problem: NoAnswer) -> SendError {
    match problem {
        NoAnswer::Unreachable => SendError::Temporary("the dashboard could not be reached"),
        NoAnswer::Refused => SendError::Refused(
            "the dashboard or Cloudflare Access refused the bot, so Launchpad roles are not \
             updated. Check both credentials: the dashboard's token for the bot, and the \
             Cloudflare Access service token",
        ),
        NoAnswer::BadToken => SendError::Refused(
            "the dashboard's token for the bot expired or was revoked, so Launchpad roles are not \
             updated until an officer creates a new token",
        ),
        NoAnswer::MissingScope => SendError::Refused(
            "the dashboard's token for the bot lacks the scope bot:launchpad-roles, or the officer \
             who created it may no longer give it",
        ),
        NoAnswer::SignIn => SendError::Refused("Cloudflare Access refused the bot's credentials"),
        NoAnswer::Invalid | NoAnswer::Failed => {
            SendError::Temporary("the dashboard reported an error")
        }
        NoAnswer::Unreadable => UNREADABLE,
    }
}

impl Dashboard {
    /// A keyed hash of `text`, for comparing it later without storing it. The key comes from the
    /// token, which is not in the database, so nobody can find out from there what `text` was.
    pub fn keyed_hash(&self, text: &str) -> Result<Vec<u8>, Failure> {
        // rustls brings this key derivation along: HKDF with SHA-384.
        let SupportedCipherSuite::Tls13(suite) = TLS13_AES_256_GCM_SHA384 else {
            return Err(Failure("the hash function is missing"));
        };
        let token = self.token.expose_secret().as_bytes();
        let hash = suite.hkdf_provider.extract_from_secret(None, token);
        let hash = hash.expand_block(&[b"missing from a list: ", text.as_bytes()]);
        Ok(hash.as_ref().to_vec())
    }

    /// All builders and mentors or an error, never a part of them: a missing person may lose a
    /// role. Kinds and fields that this bot does not know are left out.
    pub async fn launchpad(&self) -> Result<LaunchpadList, SendError> {
        let body = self.get(PATH, LIST_BYTES).await.map_err(explain)?;
        // {"roles": [{"discordId": "…", "kind": "builder"}]}
        let entries = body["roles"].as_array().ok_or(UNREADABLE)?;
        let mut list = LaunchpadList::new();
        for entry in entries {
            let kind = match entry["kind"].as_str().ok_or(UNREADABLE)? {
                "builder" => Kind::Builder,
                "mentor" => Kind::Mentor,
                _ => continue,
            };
            let id = entry["discordId"].as_str().and_then(|id| id.parse().ok());
            list.insert((id.ok_or(UNREADABLE)?, kind));
        }
        // Otherwise it would look as if everyone had left.
        if list.is_empty() && !entries.is_empty() {
            return Err(UNREADABLE);
        }
        Ok(list)
    }
}
