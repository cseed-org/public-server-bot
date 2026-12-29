//! The website's member lookups, and its list of members' accounts. `backend/README.md` in
//! cseed-landing-page describes them.

use super::codes::Person;
use crate::{
    Boxed,
    error::SendError,
    outbound::{AccountList, Linked, MemberAccount, MemberLookup, read_json},
};
use reqwest::StatusCode;
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    time::Duration,
};

const UNREADABLE: SendError = SendError::Temporary("the membership lookup's answer was unreadable");
const TOO_MANY: &str = "the membership lookup got too many requests";
const BAD_REQUEST: SendError = SendError::Refused("the website does not accept what the bot asked");
const TOO_LARGE: SendError = SendError::Refused("the website found the request too large");
/// The most requests for one batch. The website takes 30 questions a minute.
const MOST_PARTS: usize = 20;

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
            StatusCode::OK => read_json(response, super::ANSWER_LIMIT)
                .await
                .ok_or(UNREADABLE),
            status => Err(refusal(status)),
        }
    }
}

/// Sends members' Discord accounts, with a token that opens nothing else.
pub(super) struct Accounts {
    client: reqwest::Client,
    /// Without a slash at the end.
    base: String,
    token: SecretString,
}

impl Accounts {
    pub(super) const fn new(client: reqwest::Client, base: String, token: SecretString) -> Self {
        Self {
            client,
            base,
            token,
        }
    }
}

impl AccountList for Accounts {
    /// Tries once. The background job tries again later.
    fn save<'a>(&'a self, accounts: &'a [MemberAccount]) -> Boxed<'a, Result<(), SendError>> {
        Box::pin(async move {
            // The ID as text, because JavaScript rounds numbers that long.
            let links = accounts.iter().map(|one| {
                json!({
                    "memberId": one.membership,
                    "discordId": one.account.to_string(),
                    "username": one.username,
                })
            });
            let response = self
                .client
                .post(format!("{}/internal/discord-bot/links", self.base))
                .bearer_auth(self.token.expose_secret())
                .json(&json!({"links": links.collect::<Vec<_>>()}))
                .send()
                .await
                .map_err(|_| SendError::Temporary("the website could not be reached"))?;
            Err(match response.status() {
                StatusCode::OK => return Ok(()),
                StatusCode::UNAUTHORIZED => {
                    SendError::Refused("the website refused the bot's token for this list")
                }
                StatusCode::NOT_FOUND => {
                    SendError::Refused("the website has not turned this list on")
                }
                StatusCode::TOO_MANY_REQUESTS => {
                    SendError::Temporary("the website got too many requests")
                }
                status if status.is_server_error() => {
                    SendError::Temporary("the website is unavailable")
                }
                status => unexpected(status),
            })
            .inspect_err(|error| failed("list", *error))
        })
    }
}

fn refusal(status: StatusCode) -> SendError {
    match status {
        StatusCode::UNAUTHORIZED => {
            SendError::Refused("the membership lookup refused the bot's token")
        }
        StatusCode::NOT_FOUND => SendError::Refused("the membership lookup is not turned on"),
        // Not worth waiting for: its limit lasts a minute, and someone is waiting for an answer.
        StatusCode::TOO_MANY_REQUESTS => SendError::Refused(TOO_MANY),
        status if status.is_server_error() => {
            SendError::Temporary("the membership lookup is unavailable")
        }
        status => unexpected(status),
    }
}

/// An answer that neither route is known to give.
fn unexpected(status: StatusCode) -> SendError {
    match status {
        StatusCode::BAD_REQUEST => BAD_REQUEST,
        StatusCode::FORBIDDEN => {
            SendError::Refused("something in front of the website blocked the request")
        }
        StatusCode::PAYLOAD_TOO_LARGE => TOO_LARGE,
        StatusCode::UNSUPPORTED_MEDIA_TYPE => {
            SendError::Refused("the website does not accept the request's format")
        }
        status if status.is_redirection() => SendError::Refused(
            "the website answered with a redirect, which the bot does not follow",
        ),
        status if status.is_client_error() => {
            SendError::Refused("the website answered with another client error (4xx)")
        }
        status if status.is_success() => SendError::Refused(
            "the website answered with a success status the bot does not expect (2xx)",
        ),
        _ => SendError::Refused("the website answered with an unexpected status"),
    }
}

/// `question` is a fixed word, so that the log shows what failed and nothing about anyone.
fn failed(question: &'static str, error: SendError) {
    tracing::warn!(question, "a request to the website failed: {error}");
}

/// What came of asking about one batch.
pub(super) struct Parts<T, R> {
    pub answers: Vec<R>,
    /// The entries behind `answers`.
    pub answered: Vec<T>,
    /// The entries that the website refuses by themselves. Only a fault of theirs if `answers`
    /// is not empty.
    pub refused: Vec<T>,
    pub error: Option<SendError>,
}

/// If the website refuses what is in a request, asks again in halves, so that one entry cannot
/// stop all the others.
pub(super) async fn in_parts<T: Clone, R, F>(all: Vec<T>, ask: impl Fn(Vec<T>) -> F) -> Parts<T, R>
where
    F: Future<Output = Result<R, SendError>>,
{
    let mut done = Parts {
        answers: Vec::new(),
        answered: Vec::new(),
        refused: Vec::new(),
        error: None,
    };
    let mut waiting = VecDeque::from([all]);
    for _ in 0..MOST_PARTS {
        let Some(mut part) = waiting.pop_front() else {
            break;
        };
        match ask(part.clone()).await {
            Ok(answer) => {
                done.answers.push(answer);
                done.answered.append(&mut part);
            }
            Err(error) => {
                done.error = Some(error);
                if error != BAD_REQUEST && error != TOO_LARGE {
                    break;
                }
                if part.len() > 1 {
                    let second = part.split_off(part.len() / 2);
                    waiting.extend([part, second]);
                } else {
                    done.refused.append(&mut part);
                }
            }
        }
    }
    done
}

/// A text or `null`. A missing or different value is an error, never "no member".
fn text_or_null(answer: &Value, name: &str) -> Result<Option<String>, SendError> {
    match answer.get(name) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.clone())),
        _ => Err(UNREADABLE),
    }
}

fn link(link: &Value) -> Option<Linked> {
    let membership = link.get("memberId")?.as_str()?;
    (!membership.is_empty()).then_some(Linked {
        account: link.get("discordId")?.as_str()?.parse().ok()?,
        membership: membership.to_owned(),
    })
}

impl MemberLookup for Website {
    fn find<'a>(&'a self, email: &'a SecretString) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let body = json!({"email": email.expose_secret()});
            let answer = self.ask("member-id", &body).await;
            answer
                .and_then(|answer| text_or_null(&answer, "memberId"))
                .inspect_err(|error| failed("address", *error))
        })
    }

    fn display_name<'a>(&'a self, id: &'a str) -> Boxed<'a, Result<Option<String>, SendError>> {
        Box::pin(async move {
            let answer = self.ask("member-name", &json!({"memberId": id})).await;
            answer
                .and_then(|answer| text_or_null(&answer, "name"))
                .inspect_err(|error| failed("name", *error))
        })
    }

    /// Tries once. The background job tries again later.
    fn linked<'a>(&'a self, accounts: &'a [Person]) -> Boxed<'a, Result<Vec<Linked>, SendError>> {
        Box::pin(async move {
            let links = self.ask_links(accounts).await;
            links.inspect_err(|error| failed("accounts", *error))
        })
    }
}

impl Website {
    async fn ask_links(&self, accounts: &[Person]) -> Result<Vec<Linked>, SendError> {
        // The ID as text, because JavaScript rounds numbers that long.
        let ids: Vec<_> = accounts.iter().map(ToString::to_string).collect();
        let answer = self
            .ask_once("account-members", &json!({"discordIds": ids}))
            .await
            .map_err(|error| match error {
                SendError::Refused(TOO_MANY) => SendError::Temporary(TOO_MANY),
                error => error,
            })?;
        let links = answer.get("links").and_then(Value::as_array);
        let links: Option<Vec<_>> = links.ok_or(UNREADABLE)?.iter().map(link).collect();
        let links = links.ok_or(UNREADABLE)?;
        let known: BTreeSet<_> = links.iter().map(|link| link.account).collect();
        let memberships: BTreeSet<_> = links.iter().map(|link| &link.membership).collect();
        let once = known.len() == links.len() && memberships.len() == links.len();
        if once && known.iter().all(|account| accounts.contains(account)) {
            Ok(links)
        } else {
            Err(UNREADABLE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{
        Logs,
        http::{FakeHttp, client},
    };

    const TOKEN: &str = "synthetic-lookup-token";

    async fn website(routes: Vec<(&'static str, u16, Value)>) -> (Website, FakeHttp) {
        let server = FakeHttp::start(routes).await;
        let mut website = Website::new(client(), server.url.clone(), TOKEN.into());
        website.pause = Duration::ZERO;
        (website, server)
    }

    #[tokio::test]
    async fn it_asks_both_routes() {
        let (website, server) = website(vec![
            ("/member-id", 200, json!({"memberId": "m-1"})),
            ("/member-name", 200, json!({"name": "Synthetic Person"})),
        ])
        .await;
        assert_eq!(
            website.find(&"a@uw.edu".into()).await,
            Ok(Some("m-1".into()))
        );
        assert_eq!(
            website.display_name("m-1").await,
            Ok(Some("Synthetic Person".into()))
        );
        let requests = server.requests();
        assert_eq!(requests[0].line, "POST /internal/discord-bot/member-id");
        assert_eq!(requests[0].body, r#"{"email":"a@uw.edu"}"#);
        assert_eq!(requests[1].body, r#"{"memberId":"m-1"}"#);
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
    async fn each_refusal_says_what_it_means() {
        for (status, text) in [
            (400, "the website does not accept what the bot asked"),
            (403, "something in front of the website blocked the request"),
            (413, "the website found the request too large"),
            (415, "the website does not accept the request's format"),
            (
                302,
                "the website answered with a redirect, which the bot does not follow",
            ),
            (418, "the website answered with another client error (4xx)"),
            (
                204,
                "the website answered with a success status the bot does not expect (2xx)",
            ),
        ] {
            let expected = SendError::Refused(text);
            let (website, _server) = website(vec![("/", status, json!({}))]).await;
            assert_eq!(website.display_name("m-1").await, Err(expected), "{status}");
            let linked = website.linked(&[Person::new(400)]).await.err();
            assert_eq!(linked, Some(expected), "{status}");
            let server = FakeHttp::start(vec![("/links", status, json!({}))]).await;
            let accounts = Accounts::new(client(), server.url.clone(), TOKEN.into());
            assert_eq!(accounts.save(&[]).await, Err(expected), "{status}");
        }
    }

    #[tokio::test]
    async fn a_failure_says_which_question_and_nothing_about_anyone() {
        let (logs, _guard) = Logs::collect(tracing::Level::DEBUG);
        let (website, server) =
            website(vec![("/", 400, json!({"secret": "synthetic-body"}))]).await;
        let account = MemberAccount {
            membership: "synthetic-membership".into(),
            account: Person::new(1_234_567_890_123_456_789),
            username: "synthetic.name".into(),
        };
        let accounts = Accounts::new(client(), server.url.clone(), TOKEN.into());
        assert!(website.find(&"a@uw.edu".into()).await.is_err());
        assert!(website.display_name("synthetic-membership").await.is_err());
        assert!(website.linked(&[account.account]).await.is_err());
        assert!(accounts.save(&[account]).await.is_err());
        let logs = logs.text();
        for question in ["address", "name", "accounts", "list"] {
            let field = format!("question=\"{question}\"");
            assert!(logs.contains(&field), "{question}: {logs}");
        }
        for private in [
            "uw.edu",
            "synthetic-",
            "synthetic.name",
            "1234567890123456789",
        ] {
            assert!(!logs.contains(private), "{private}: {logs}");
        }
    }

    #[tokio::test]
    async fn accounts_are_sent_as_text_with_their_own_token() {
        let server = FakeHttp::start(vec![("/links", 200, json!({"ok": true}))]).await;
        let accounts = Accounts::new(client(), server.url.clone(), "synthetic-link-token".into());
        let account = MemberAccount {
            membership: "m-1".into(),
            account: twilight_model::id::Id::new(1_234_567_890_123_456_789),
            username: "synthetic.name".into(),
        };
        assert_eq!(accounts.save(&[account]).await, Ok(()));
        let [request] = server.requests().try_into().unwrap();
        assert_eq!(request.line, "POST /internal/discord-bot/links");
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let link = json!({
            "memberId": "m-1",
            "discordId": "1234567890123456789",
            "username": "synthetic.name",
        });
        assert_eq!(body, json!({"links": [link]}));
        let token = "authorization: bearer synthetic-link-token";
        assert!(request.headers.contains(token), "{}", request.headers);
    }

    #[tokio::test]
    async fn accounts_wait_only_for_what_may_pass() {
        for (status, passes) in [
            (429, true),
            (500, true),
            (503, true),
            (302, false),
            (400, false),
            (401, false),
            (404, false),
            (413, false),
        ] {
            let server = FakeHttp::start(vec![("/links", status, json!({}))]).await;
            let accounts = Accounts::new(client(), server.url.clone(), TOKEN.into());
            let error = accounts.save(&[]).await.unwrap_err();
            assert_eq!(!error.is_lasting(), passes, "{status}: {error}");
            assert_eq!(server.requests().len(), 1, "{status}");
        }
        let nowhere = Accounts::new(client(), "http://127.0.0.1:9".into(), TOKEN.into());
        let error = nowhere.save(&[]).await.unwrap_err();
        assert!(!error.is_lasting(), "{error}");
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
    async fn oversized_answer_is_unreadable_even_when_valid() {
        let answer = |extra: &str| json!({"memberId": null, "extra": extra});
        let padding = 64 * 1024 - answer("").to_string().len();
        let body = answer(&"x".repeat(padding));
        let (website, server) = website(vec![("/member-id", 200, body)]).await;
        assert_eq!(website.find(&"a@uw.edu".into()).await, Ok(None));
        server.answer(("/member-id", 200, answer(&"x".repeat(padding + 1))));
        assert_eq!(website.find(&"a@uw.edu".into()).await, Err(UNREADABLE));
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
        }
    }

    #[tokio::test]
    async fn it_asks_for_the_memberships_of_accounts_as_text() {
        let (known, unknown) = (
            Person::new(1_234_567_890_123_456_789),
            Person::new(1_234_567_890_123_456_790),
        );
        let link = json!({"discordId": known.to_string(), "memberId": "m-1"});
        let answer = json!({"links": [link]});
        let (website, server) = website(vec![("/account-members", 200, answer)]).await;
        let links = website.linked(&[known, unknown]).await.unwrap();
        assert!(matches!(&links[..], [link] if link.account == known && link.membership == "m-1"));
        let [request] = server.requests().try_into().unwrap();
        assert_eq!(request.line, "POST /internal/discord-bot/account-members");
        let ids = r#"{"discordIds":["1234567890123456789","1234567890123456790"]}"#;
        assert_eq!(request.body, ids);
    }

    #[tokio::test]
    async fn an_unclear_answer_about_accounts_is_never_an_empty_one() {
        for answer in [
            json!({}),
            json!([]),
            json!({"links": null}),
            json!({"links": [{"discordId": "400"}]}),
            json!({"links": [{"discordId": 400, "memberId": "m-1"}]}),
            json!({"links": [{"discordId": "x", "memberId": "m-1"}]}),
            json!({"links": [{"discordId": "400", "memberId": ""}]}),
            // Nobody asked about this one.
            json!({"links": [{"discordId": "401", "memberId": "m-1"}]}),
            // Two memberships for one account, and two accounts for one membership.
            json!({"links": [{"discordId": "400", "memberId": "m-1"},
                             {"discordId": "400", "memberId": "m-2"}]}),
            json!({"links": [{"discordId": "400", "memberId": "m-1"},
                             {"discordId": "402", "memberId": "m-1"}]}),
        ] {
            let (website, _server) = website(vec![("/account-members", 200, answer)]).await;
            let error = website.linked(&[400, 402].map(Person::new)).await.err();
            assert_eq!(error, Some(UNREADABLE));
        }
    }

    #[tokio::test]
    async fn a_question_about_accounts_waits_only_for_what_may_pass() {
        for (status, passes) in [
            (404, false),
            (401, false),
            (400, false),
            (429, true),
            (503, true),
        ] {
            let (website, server) = website(vec![("/account-members", status, json!({}))]).await;
            let error = website.linked(&[Person::new(400)]).await.err().unwrap();
            assert_eq!(!error.is_lasting(), passes, "{status}: {error}");
            assert_eq!(server.requests().len(), 1, "{status}");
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
