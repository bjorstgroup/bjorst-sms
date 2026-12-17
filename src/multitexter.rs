//! MultiTexter, API v2 (the `multitexter` feature).
//!
//! * `POST /sendsms`, `/message/report`, `/balance`, each with the key as a
//!   bearer token.
//! * The answer is the body's `status`, not the HTTP one: a wrong key is HTTP
//!   200 with `-2`, and an empty number HTTP 422 with `-6` (both tried on
//!   2026-12-17). The older call that carries the account's email and password
//!   is not used.
//! * It calls nobody back, so a report has to be asked for.

use serde_json::{json, Value};

use crate::{
    ask, by_http, fetch, http_client, loose, refused, unsent, words, Delivery, Error, Outcome,
    RefusalKind, Report, Result, Secret, Sms,
};

pub(crate) const NAME: &str = "multitexter";

/// MultiTexter's API.
pub const BASE_URL: &str = "https://app.multitexter.com/v2/app";

/// A MultiTexter account.
#[derive(Debug, Clone)]
pub struct MultiTexter {
    key: Secret,
    base_url: String,
    client: reqwest::Client,
}

impl MultiTexter {
    /// The account whose API key is `key`.
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: Secret(key.into()),
            base_url: BASE_URL.to_owned(),
            client: http_client(),
        }
    }

    /// Point at another host: a mock server in tests.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    fn post(&self, path: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}{path}", self.base_url))
            .bearer_auth(&self.key.0)
            .json(body)
    }

    /// See [`crate::Gateway::send`].
    pub async fn send(&self, sms: &Sms) -> Outcome {
        let request = self.post(
            "/sendsms",
            &json!({ "message": sms.body, "sender_name": sms.sender, "recipients": sms.to }),
        );
        match fetch(request).await {
            Ok((http, body)) => outcome(http, &body),
            Err(e) => unsent(&e),
        }
    }

    /// See [`crate::Gateway::report`].
    ///
    /// # Errors
    /// The provider could not be reached or refused the question.
    pub async fn report(&self, id: &str) -> Result<Report> {
        let body = self
            .question("/message/report", &json!({ "msgids": id }))
            .await?;
        // Only the row asked about: with no id it answers with every text.
        let word = body
            .pointer("/data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|row| loose(row, "/remotemsgid").as_deref() == Some(id))
            .and_then(|row| loose(row, "/status"))
            .unwrap_or_default();
        Ok(Report {
            id: id.to_owned(),
            reference: None,
            delivery: Delivery::read(&word),
            word,
        })
    }

    /// See [`crate::Gateway::balance`].
    ///
    /// # Errors
    /// The provider could not be reached or refused the question.
    pub async fn balance(&self) -> Result<String> {
        let body = self.question("/balance", &json!({})).await?;
        loose(&body, "/amount")
            .map(|amount| amount.replace(',', ""))
            .ok_or_else(|| error(200, &body))
    }

    async fn question(&self, path: &str, body: &Value) -> Result<Value> {
        let (http, answer) = ask(NAME, self.post(path, body)).await?;
        if code(&answer) == Some(1) {
            Ok(answer)
        } else {
            Err(error(http, &answer))
        }
    }
}

fn code(body: &Value) -> Option<i64> {
    loose(body, "/status")?.parse().ok()
}

fn error(status: u16, body: &Value) -> Error {
    Error::Api {
        provider: NAME,
        status,
        message: words(status, body, &["/msg"]),
    }
}

fn outcome(http: u16, body: &Value) -> Outcome {
    let message = words(http, body, &["/msg"]);
    let kind = match code(body) {
        Some(1) => {
            return match loose(body, "/msgid") {
                Some(id) => Outcome::Accepted { id, note: None },
                None => Outcome::Unknown("accepted, but with no id".to_owned()),
            }
        }
        // One code for a bad parameter and for a bad key.
        Some(-2) if message.to_ascii_lowercase().contains("unauthenticated") => {
            RefusalKind::Account
        }
        Some(-3 | -7 | 401) => RefusalKind::Account,
        Some(-4) => RefusalKind::Sender,
        Some(-2 | -5 | -6) => RefusalKind::Message,
        Some(_) => return Outcome::Unknown(message),
        None => return by_http(http, message),
    };
    refused(kind, message)
}

#[cfg(all(test, feature = "termii", feature = "bulksmsnigeria"))]
mod tests {
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::sms;

    async fn answering(at: &str, sent: Value, http: u16, body: Value) -> (MockServer, MultiTexter) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(at))
            .and(header("authorization", "Bearer k"))
            .and(body_json(sent))
            .respond_with(ResponseTemplate::new(http).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
        let client = MultiTexter::new("k").with_base_url(server.uri());
        (server, client)
    }

    #[tokio::test]
    async fn a_text_is_sent_and_read_by_the_bodys_status() {
        let sent =
            json!({ "message": "Hello", "sender_name": "BJORST", "recipients": "2348030000001" });
        let accepted = json!({ "status": 1, "msg": "Message sent successfully",
                               "msgid": "msg_1", "units": 2, "balance": "98.00" });
        let (_s, client) = answering("/sendsms", sent.clone(), 200, accepted).await;
        assert_eq!(
            client.send(&sms()).await,
            Outcome::Accepted {
                id: "msg_1".into(),
                note: None
            }
        );
        // As the live service answered on 2026-12-17.
        let wrong_key = json!({ "msg": "Unauthenticated.", "status": -2 });
        let (_s, client) = answering("/sendsms", sent, 200, wrong_key).await;
        assert_eq!(
            client.send(&sms()).await,
            refused(RefusalKind::Account, "Unauthenticated.")
        );
    }

    #[test]
    fn each_answer_says_whether_the_text_may_have_gone() {
        use RefusalKind::{Account, Message, Sender};
        for (status, kind) in [
            (json!(-2), Some(Message)),
            (json!(-3), Some(Account)),
            (json!("-4"), Some(Sender)),
            (json!(-5), Some(Message)),
            (json!(-6), Some(Message)),
            (json!(-7), Some(Account)),
            (json!(401), Some(Account)),
            (json!(-10), None),
            (json!(7), None),
        ] {
            let expected = kind.map_or_else(|| Outcome::Unknown("no".into()), |k| refused(k, "no"));
            let body = json!({ "status": status, "msg": "no" });
            assert_eq!(outcome(200, &body), expected, "{status}");
        }
        let page = Value::String("<html>".into());
        assert!(matches!(outcome(200, &page), Outcome::Unknown(_)));
        assert!(matches!(
            outcome(200, &json!({ "status": 1 })),
            Outcome::Unknown(_)
        ));
    }

    #[tokio::test]
    async fn a_report_is_only_ever_about_the_text_asked_for() {
        let rows = json!({ "status": 1, "data": [
            { "messageid": 1, "status": "FAILED", "remotemsgid": "msg_2" },
            { "messageid": 2, "status": "DELIVERED", "remotemsgid": "msg_1" },
        ]});
        let (_s, client) = answering(
            "/message/report",
            json!({ "msgids": "msg_1" }),
            200,
            rows.clone(),
        )
        .await;
        let report = client.report("msg_1").await.unwrap();
        assert_eq!(report.delivery, Delivery::Delivered);
        let (_s, client) =
            answering("/message/report", json!({ "msgids": "msg_3" }), 200, rows).await;
        let report = client.report("msg_3").await.unwrap();
        assert_eq!(
            (report.delivery, report.word),
            (Delivery::Pending, "".into())
        );
    }

    #[tokio::test]
    async fn the_balance_is_a_plain_number_and_a_refusal_an_error() {
        let full = json!({ "amount": "172,536.00", "status": 1 });
        let (_s, client) = answering("/balance", json!({}), 200, full).await;
        assert_eq!(client.balance().await.unwrap(), "172536.00");
        let wrong_key = json!({ "msg": "Unauthenticated.", "status": -2 });
        let (_s, client) = answering("/balance", json!({}), 200, wrong_key).await;
        assert!(client.balance().await.is_err());
    }
}
