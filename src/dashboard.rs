//! Requests to the officer dashboard. The features that ask it share one address and one token.

use reqwest::StatusCode;
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::Value;

#[derive(Clone, Debug)]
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

/// Why the dashboard gave no answer. What it means for a feature, the feature says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    Unreachable,
    /// The dashboard or Cloudflare Access refused the bot, and it is not clear which.
    Refused,
    /// The dashboard's token expired or was revoked.
    BadToken,
    /// The token lacks the scope for this request.
    MissingScope,
    /// Cloudflare Access sent the bot to its sign-in page.
    SignIn,
    /// Any other status, such as 404 from a dashboard that is older than the bot.
    Failed,
    /// Not JSON.
    Unreadable,
}

impl Dashboard {
    /// Reads JSON from this path, which starts with a slash.
    pub async fn get(&self, path: &str) -> Result<Value, NoAnswer> {
        let response = self
            .client
            .get(format!("{}{path}", self.url))
            .bearer_auth(self.token.expose_secret())
            .header("CF-Access-Client-Id", self.access_id.expose_secret())
            .header(
                "CF-Access-Client-Secret",
                self.access_secret.expose_secret(),
            )
            .send()
            .await
            .map_err(|_| NoAnswer::Unreachable)?;
        match response.status() {
            StatusCode::OK => response.json().await.map_err(|_| NoAnswer::Unreadable),
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                // Cloudflare Access answers with these too. Only the dashboard's own errors look
                // like {"error": {"code": "…"}}.
                let body: Value = response.json().await.unwrap_or_default();
                Err(if !body["error"]["code"].is_string() {
                    NoAnswer::Refused
                } else if status == StatusCode::UNAUTHORIZED {
                    NoAnswer::BadToken
                } else {
                    NoAnswer::MissingScope
                })
            }
            // Cloudflare Access sends a request it does not accept to its sign-in page.
            status if status.is_redirection() => Err(NoAnswer::SignIn),
            _ => Err(NoAnswer::Failed),
        }
    }
}
