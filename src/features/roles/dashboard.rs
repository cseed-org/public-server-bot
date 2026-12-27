//! The officer dashboard's list of Launchpad builders and mentors.

use crate::error::{Failure, SendError};
use reqwest::StatusCode;
use rustls::{SupportedCipherSuite, crypto::aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use twilight_model::id::{Id, marker::UserMarker};

const PATH: &str = "/api/bot/launchpad-roles";

const UNREADABLE: SendError = SendError::Temporary("the dashboard's answer could not be read");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Builder,
    Mentor,
}

/// Who has which Launchpad role. One person can have both.
pub type LaunchpadList = BTreeSet<(Id<UserMarker>, Kind)>;

pub struct Dashboard {
    pub client: reqwest::Client,
    /// Without a slash at the end.
    pub url: String,
    /// The dashboard's own service token.
    pub token: SecretString,
    /// Cloudflare Access lets a request through to the dashboard only with these two.
    pub access_id: SecretString,
    pub access_secret: SecretString,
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

    /// All of the list or an error, never a part of it: a missing person may lose a role.
    pub async fn launchpad(&self) -> Result<LaunchpadList, SendError> {
        let response = self
            .client
            .get(format!("{}{PATH}", self.url))
            .bearer_auth(self.token.expose_secret())
            .header("CF-Access-Client-Id", self.access_id.expose_secret())
            .header(
                "CF-Access-Client-Secret",
                self.access_secret.expose_secret(),
            )
            .send()
            .await
            .map_err(|_| SendError::Temporary("the dashboard could not be reached"))?;
        match response.status() {
            StatusCode::OK => {}
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                // Cloudflare Access answers with these too. Only the dashboard's own errors look
                // like {"error": {"code": "…"}}.
                let body: Value = response.json().await.unwrap_or_default();
                return Err(SendError::Refused(if !body["error"]["code"].is_string() {
                    "the dashboard or Cloudflare Access refused the bot, so Launchpad roles are \
                     not updated. Check both credentials: the dashboard's token for the bot, and \
                     the Cloudflare Access service token"
                } else if status == StatusCode::UNAUTHORIZED {
                    "the dashboard's token for the bot expired or was revoked, so Launchpad \
                     roles are not updated until an officer creates a new token"
                } else {
                    "the dashboard's token for the bot lacks the scope bot:launchpad-roles, or \
                     the officer who created it may no longer give it"
                }));
            }
            // Cloudflare Access sends a request it does not accept to its sign-in page.
            status if status.is_redirection() => {
                return Err(SendError::Refused(
                    "Cloudflare Access refused the bot's credentials",
                ));
            }
            _ => return Err(SendError::Temporary("the dashboard reported an error")),
        }
        // {"roles": [{"discordId": "…", "kind": "builder"}]}
        let mut body: HashMap<String, Vec<HashMap<String, String>>> =
            response.json().await.map_err(|_| UNREADABLE)?;
        body.remove("roles")
            .ok_or(UNREADABLE)?
            .iter()
            .map(|entry| person(entry).ok_or(UNREADABLE))
            .collect()
    }
}

fn person(entry: &HashMap<String, String>) -> Option<(Id<UserMarker>, Kind)> {
    let id = entry.get("discordId")?.parse().ok()?;
    let kind = match entry.get("kind")?.as_str() {
        "builder" => Kind::Builder,
        "mentor" => Kind::Mentor,
        _ => return None,
    };
    Some((id, kind))
}
