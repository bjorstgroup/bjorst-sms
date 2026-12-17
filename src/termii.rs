//! Termii (the `termii` feature).
//!
//! * `POST /api/sms/send` with the key in the body; `GET /api/sms/inbox` and
//!   `GET /api/get-balance` with it in the query. An error from here never
//!   shows the address it asked.
//! * Each account has its own base URL, shown on its dashboard, so there is no
//!   default to fall back on.
//! * The word on each text is posted to the address set on the dashboard, and
//!   signed: [`read_webhook`].
//! * Its pages show no error body. The sentences they list are read here, and
//!   whatever else comes is judged by its HTTP status.

use hmac::{Hmac, Mac};
use serde_json::{json, Value};

use crate::{
    ask, by_http, fetch, http_client, loose, refused, text, unsent, words, Delivery, Error,
    Outcome, RefusalKind, Report, Result, Secret, Sms,
};

pub(crate) const NAME: &str = "termii";

/// The header that carries a webhook's signature.
pub const SIGNATURE_HEADER: &str = "X-Termii-Signature";

/// How a text travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Channel {
    /// For transactional texts: reaches every number, Do Not Disturb included,
    /// at any hour. Termii's support has to switch it on for the account.
    #[default]
    Dnd,
    /// For promotions: never reaches a Do Not Disturb number, nor an MTN one
    /// between 20:00 and 08:00 in Lagos.
    Generic,
}

impl Channel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Dnd => "dnd",
            Self::Generic => "generic",
        }
    }
}

/// A Termii account.
#[derive(Debug, Clone)]
pub struct Termii {
    key: Secret,
    base_url: String,
    channel: Channel,
    client: reqwest::Client,
}

impl Termii {
    /// The account whose API key is `key`, at the base URL its dashboard shows.
    #[must_use]
    pub fn new(key: impl Into<String>, base_url: &str) -> Self {
        Self {
            key: Secret(key.into()),
            base_url: base_url.trim_end_matches('/').to_owned(),
            channel: Channel::default(),
            client: http_client(),
        }
    }

    /// Send by `channel`.
    #[must_use]
    pub fn with_channel(mut self, channel: Channel) -> Self {
        self.channel = channel;
        self
    }

    /// See [`crate::Gateway::send`].
    pub async fn send(&self, sms: &Sms) -> Outcome {
        let request = self
            .client
            .post(format!("{}/api/sms/send", self.base_url))
            .json(&json!({
                "api_key": self.key.0,
                "to": sms.to,
                "from": sms.sender,
                "sms": sms.body,
                "type": if text::is_unicode(&sms.body) { "unicode" } else { "plain" },
                "channel": self.channel.as_str(),
            }));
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
        let rows = self
            .question("/api/sms/inbox", &[("message_id", id)])
            .await?;
        let Some(rows) = rows.as_array() else {
            return Err(error(200, &rows));
        };
        // Only the row asked about: with no id it answers with every text.
        let word = rows
            .iter()
            .find(|row| loose(row, "/message_id").as_deref() == Some(id))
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
        let body = self.question("/api/get-balance", &[]).await?;
        loose(&body, "/balance").ok_or_else(|| error(200, &body))
    }

    async fn question(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let request = self
            .client
            .get(format!("{}{path}", self.base_url))
            .query(&[("api_key", &self.key.0)])
            .query(query);
        let (http, body) = ask(NAME, request).await?;
        if (200..300).contains(&http) {
            Ok(body)
        } else {
            Err(error(http, &body))
        }
    }
}

/// Reads what Termii posted to the webhook address, once `signature` (the
/// [`SIGNATURE_HEADER`]) proves it: the HMAC SHA-512 of `body`, as it arrived,
/// under the account's `secret` key. The first word on every text is
/// [`Delivery::Pending`]; a reply from a phone comes the same way, and is too.
///
/// # Errors
/// [`Error::Signature`], or the body is not a delivery event.
pub fn read_webhook(body: &[u8], signature: &str, secret: &str) -> Result<Report> {
    let mut mac = Hmac::<sha2::Sha512>::new_from_slice(secret.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(body);
    // An empty secret would let anybody sign.
    if secret.is_empty()
        || hex::decode(signature.trim()).map_or(true, |s| mac.verify_slice(&s).is_err())
    {
        return Err(Error::Signature { provider: NAME });
    }
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let (Some(id), Some(word)) = (loose(&body, "/message_id"), loose(&body, "/status")) else {
        return Err(Error::Api {
            provider: NAME,
            status: 0,
            message: "not a delivery event".to_owned(),
        });
    };
    Ok(Report {
        id,
        reference: None,
        delivery: Delivery::read(&word),
        word,
    })
}

fn error(status: u16, body: &Value) -> Error {
    Error::Api {
        provider: NAME,
        status,
        message: words(status, body, &["/message"]),
    }
}

fn outcome(http: u16, body: &Value) -> Outcome {
    if (200..300).contains(&http) && body.get("code") == Some(&json!("ok")) {
        // The string first: as a number the id is too long to survive reading.
        let id = ["/message_id_str", "/message_id"]
            .iter()
            .find_map(|p| body.pointer(p)?.as_str().filter(|id| !id.is_empty()));
        return match id {
            Some(id) => Outcome::Accepted {
                id: id.to_owned(),
                note: None,
            },
            None => Outcome::Unknown("accepted, but with no id".to_owned()),
        };
    }
    let message = words(http, body, &["/message"]);
    let said = message.to_ascii_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|p| said.contains(p));
    if says(&[
        "insufficient balance",
        "unauthorized",
        "not active",
        "not set up on this route",
    ]) {
        refused(RefusalKind::Account, message)
    } else if says(&["invalid sender id"]) {
        refused(RefusalKind::Sender, message)
    } else {
        by_http(http, message)
    }
}

#[cfg(all(test, feature = "bulksmsnigeria", feature = "multitexter"))]
mod tests {
    use wiremock::matchers::{body_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::sms;

    const ID: &str = "3017544054459083819856413";

    #[tokio::test]
    async fn a_text_is_sent_by_the_route_that_reaches_everybody() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/sms/send"))
            .and(body_json(json!({
                "api_key": "k", "to": "2348030000001", "from": "BJORST",
                "sms": "Hello", "type": "plain", "channel": "dnd",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "code": "ok", "balance": 1047.57, "message_id": ID,
                "message": "Successfully Sent", "user": "Somebody", "message_id_str": ID
            })))
            .expect(1)
            .mount(&server)
            .await;
        // As somebody would copy it from the dashboard.
        let client = Termii::new("k", &format!("{}/", server.uri()));
        assert_eq!(
            client.send(&sms()).await,
            Outcome::Accepted {
                id: ID.into(),
                note: None
            }
        );
    }

    #[test]
    fn each_answer_says_whether_the_text_may_have_gone() {
        use RefusalKind::{Account, Busy, Message, Sender};
        for (http, message, kind) in [
            (401, "Unauthorized", Some(Account)),
            (400, "Insufficient balance", Some(Account)),
            (400, "You are not set up on this route", Some(Account)),
            (400, "Your account is not active", Some(Account)),
            (400, "Invalid Sender Id", Some(Sender)),
            // Its words are plain even where the status is not.
            (200, "Insufficient balance", Some(Account)),
            (422, "The to field is required", Some(Message)),
            (429, "Too Many Requests", Some(Busy)),
            (503, "Service temporarily unavailable", None),
            (200, "Something new", None),
        ] {
            let expected =
                kind.map_or_else(|| Outcome::Unknown(message.into()), |k| refused(k, message));
            assert_eq!(
                outcome(http, &json!({ "message": message })),
                expected,
                "{message}"
            );
        }
        // A number this long has already lost its last digits.
        let number: Value =
            serde_json::from_str(&format!(r#"{{"code":"ok","message_id":{ID}}}"#)).unwrap();
        assert!(matches!(outcome(200, &number), Outcome::Unknown(_)));
    }

    #[tokio::test]
    async fn a_report_and_a_balance_are_read() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/sms/inbox"))
            .and(query_param("api_key", "k"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "receiver": "2348030000002", "status": "Failed", "message_id": "1" },
                { "receiver": "2348030000001", "status": "Delivered", "message_id": ID },
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/get-balance"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "balance": 785.57, "currency": "NGN" })),
            )
            .mount(&server)
            .await;
        let client = Termii::new("k", &server.uri());
        for (id, delivery) in [
            (ID, Delivery::Delivered),
            ("1", Delivery::Failed),
            ("2", Delivery::Pending),
        ] {
            assert_eq!(client.report(id).await.unwrap().delivery, delivery, "{id}");
        }
        assert_eq!(client.balance().await.unwrap(), "785.57");
    }

    #[tokio::test]
    async fn an_error_never_shows_the_key() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let client = Termii::new("the-key", &url);
        let error = client.balance().await.unwrap_err();
        assert!(matches!(error, Error::Request { .. }));
        for printed in [
            format!("{error}"),
            format!("{error:?}"),
            format!("{client:?}"),
        ] {
            assert!(!printed.contains("the-key"), "{printed}");
        }
    }

    /// The signature was made with `openssl dgst -sha512 -hmac`.
    #[test]
    fn only_a_signed_event_is_read() {
        const BODY: &[u8] = br#"{"message_id":"301","status":"DND Active on Phone Number"}"#;
        const SIGNED: &str = "9e08d721f98bce8e1055f486ed37514352f672484cd56667b8fd9434872e74edd4554c73718a91c2a3e9fbdd269153533c8346b7b4dd366eeec12b68958e9049";
        let report = read_webhook(BODY, SIGNED, "secret").unwrap();
        assert_eq!(
            (report.id.as_str(), report.delivery),
            ("301", Delivery::Failed)
        );

        let altered = [BODY, b" "].concat();
        for (body, signature, secret) in [
            (&altered[..], SIGNED, "secret"),
            (BODY, SIGNED, "another"),
            (BODY, "", "secret"),
            (BODY, "not hex", "secret"),
            (BODY, &SIGNED[..64], "secret"),
        ] {
            assert!(matches!(
                read_webhook(body, signature, secret),
                Err(Error::Signature { .. })
            ));
        }
        let sign = |body: &[u8], secret: &str| {
            let mut mac = Hmac::<sha2::Sha512>::new_from_slice(secret.as_bytes()).unwrap();
            mac.update(body);
            hex::encode(mac.finalize().into_bytes())
        };
        assert!(matches!(
            read_webhook(BODY, &sign(BODY, ""), ""),
            Err(Error::Signature { .. })
        ));
        assert!(matches!(
            read_webhook(b"{}", &sign(b"{}", "secret"), "secret"),
            Err(Error::Api { .. })
        ));
    }
}
