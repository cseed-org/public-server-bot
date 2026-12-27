//! The website's member lookups. `backend/README.md` in cseed-landing-page describes them.

use crate::{
    Boxed,
    error::SendError,
    outbound::{Existing, MemberLookup},
};
use reqwest::StatusCode;
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::{Value, json};
use std::time::Duration;

const UNREADABLE: SendError = SendError::Temporary("the membership lookup's answer was unreadable");

pub(super) struct Website {
    client: reqwest::Client,
    /// Without a slash at the end.
    base: String,
    token: SecretString,
    /// How long to wait before the second try.
    pub pause: Duration,
}

impl Website {
    pub(super) const fn new(client: reqwest::Client, base: String, token: SecretString) -> Self {
        Self {
            client,
            base,
            token,
            pause: Duration::from_secs(1),
        }
    }

    /// Asks once more if the service was briefly unavailable. No failure ever means "no member".
    async fn ask(&self, route: &str, body: &Value) -> Result<Value, SendError> {
        match self.ask_once(route, body).await {
            Err(SendError::Temporary(_)) => {
                tokio::time::sleep(self.pause).await;
                self.ask_once(route, body).await
            }
            result => result,
        }
    }

    async fn ask_once(&self, route: &str, body: &Value) -> Result<Value, SendError> {
        let response = self
            .client
            .post(format!("{}/internal/discord-bot/{route}", self.base))
            .bearer_auth(self.token.expose_secret())
            .json(body)
            .send()
            .await
            .map_err(|_| SendError::Temporary("the membership lookup could not be reached"))?;
        match response.status() {
            StatusCode::OK => response.json().await.map_err(|_| UNREADABLE),
            status => Err(refusal(status)),
        }
    }
}

fn refusal(status: StatusCode) -> SendError {
    match status {
        StatusCode::UNAUTHORIZED => {
            SendError::Refused("the membership lookup refused the bot's token")
        }
        StatusCode::NOT_FOUND => SendError::Refused("the membership lookup is not turned on"),
        // Not worth waiting for: its limit lasts a minute, and someone is waiting for an answer.
        StatusCode::TOO_MANY_REQUESTS => {
            SendError::Refused("the membership lookup got too many requests")
        }
        status if status.is_server_error() => {
            SendError::Temporary("the membership lookup is unavailable")
        }
        _ => SendError::Refused("the membership lookup refused the request"),
    }
}

/// A text or `null`. A missing or different value is an error, never "no member".
fn text_or_null(answer: &Value, name: &str) -> Result<Option<String>, SendError> {
    match answer.get(name) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.clone())),
        _ => Err(UNREADABLE),
    }
}

impl MemberLookup for Website {
    fn find<'a>(&'a self, email: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let body = json!({"email": email.expose_secret()});
            text_or_null(&self.ask("member-id", &body).await?, "memberId")
        })
    }

    fn existing<'a>(&'a self, ids: &'a [String]) -> Boxed<'a, Result<Existing, SendError>> {
        Box::pin(async move {
            let answer = self
                .ask("members-present", &json!({"memberIds": ids}))
                .await?;
            let present = answer.get("memberIds").and_then(Value::as_array);
            let total = answer.get("totalMembers").and_then(Value::as_u64);
            let (Some(present), Some(total)) = (present, total) else {
                return Err(UNREADABLE);
            };
            let ids: Option<_> = present
                .iter()
                .map(|id| id.as_str().map(str::to_owned))
                .collect();
            Ok(Existing {
                ids: ids.ok_or(UNREADABLE)?,
                total,
            })
        })
    }

    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let answer = self.ask("member-name", &json!({"memberId": id})).await?;
            text_or_null(&answer, "name")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::http::{FakeHttp, client};

    const TOKEN: &str = "synthetic-lookup-token";

    async fn website(routes: Vec<(&'static str, u16, Value)>) -> (Website, FakeHttp) {
        let server = FakeHttp::start(routes).await;
        let mut website = Website::new(client(), server.url.clone(), TOKEN.into());
        website.pause = Duration::ZERO;
        (website, server)
    }

    #[tokio::test]
    async fn it_asks_the_three_routes() {
        let (website, server) = website(vec![
            ("/member-id", 200, json!({"memberId": "m-1"})),
            (
                "/members-present",
                200,
                json!({"memberIds": ["m-1"], "totalMembers": 9}),
            ),
            ("/member-name", 200, json!({"name": "Synthetic Person"})),
        ])
        .await;
        assert_eq!(
            website.find(&"a@uw.edu".into()).await,
            Ok(Some("m-1".into()))
        );
        let existing = Existing {
            ids: vec!["m-1".into()],
            total: 9,
        };
        let ids = ["m-1".to_owned(), "m-2".to_owned()];
        assert_eq!(website.existing(&ids).await, Ok(existing));
        assert_eq!(
            website.display_name("m-1").await,
            Ok(Some("Synthetic Person".into()))
        );
        let requests = server.requests();
        assert_eq!(requests[0].line, "POST /internal/discord-bot/member-id");
        assert_eq!(requests[0].body, r#"{"email":"a@uw.edu"}"#);
        assert_eq!(requests[2].body, r#"{"memberId":"m-1"}"#);
        for request in requests {
            assert!(!request.line.contains("uw.edu"));
            assert!(
                request
                    .headers
                    .contains(&format!("authorization: bearer {TOKEN}"))
            );
            assert!(request.headers.contains("content-type: application/json"));
        }
    }

    #[tokio::test]
    async fn only_null_means_nobody() {
        let (website, _server) = website(vec![
            ("/member-id", 200, json!({"memberId": null})),
            ("/member-name", 200, json!({"name": null})),
        ])
        .await;
        assert_eq!(website.find(&"a@uw.edu".into()).await, Ok(None));
        assert_eq!(website.display_name("m-1").await, Ok(None));
    }

    #[tokio::test]
    async fn no_failure_means_nobody() {
        let answers = [
            (200, json!({})),
            (200, json!({"memberId": 7})),
            (200, json!({"memberId": ""})),
            (200, json!([])),
            (200, Value::Null),
            (204, Value::Null),
            (302, json!({"memberId": null})),
            (400, json!({"memberId": null})),
            (401, json!({"memberId": null})),
            (404, json!({"memberId": null})),
            (405, json!({})),
            (413, json!({})),
            (415, json!({})),
            (429, json!({})),
        ];
        for (status, body) in answers {
            let (website, _server) = website(vec![("/member", status, body.clone())]).await;
            let found = website.find(&"a@uw.edu".into()).await;
            assert!(found.is_err(), "{status} {body}: {found:?}");
            assert!(website.existing(&["m-1".into()]).await.is_err(), "{status}");
        }
    }

    #[tokio::test]
    async fn a_malformed_list_is_never_an_empty_one() {
        for answer in [
            json!({"memberIds": []}),
            json!({"totalMembers": 9}),
            json!({"memberIds": null, "totalMembers": 9}),
            json!({"memberIds": [7], "totalMembers": 9}),
            json!({"memberIds": [], "totalMembers": -1}),
        ] {
            let (website, _server) = website(vec![("/members-present", 200, answer)]).await;
            assert_eq!(website.existing(&["m-1".into()]).await, Err(UNREADABLE));
        }
    }

    #[tokio::test]
    async fn it_tries_once_more_when_the_service_is_briefly_unavailable() {
        for (status, tries) in [(503, 2), (401, 1), (429, 1)] {
            let (website, server) = website(vec![("/member-id", status, json!({}))]).await;
            assert!(website.find(&"a@uw.edu".into()).await.is_err());
            assert_eq!(server.requests().len(), tries, "{status}");
        }
        let mut nowhere = Website::new(client(), "http://127.0.0.1:9".into(), TOKEN.into());
        nowhere.pause = Duration::ZERO;
        assert!(matches!(
            nowhere.find(&"a@uw.edu".into()).await,
            Err(SendError::Temporary(_))
        ));
    }
}
