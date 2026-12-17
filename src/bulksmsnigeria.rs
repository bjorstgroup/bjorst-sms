//! BulkSMSNigeria, API v2 (the `bulksmsnigeria` feature).
//!
//! * `POST /sms`, `GET /delivery-reports` and `GET /balance`, each with the
//!   token as a bearer token.
//! * The sandbox is another base URL and takes the same token: nothing is sent
//!   or charged. Its test numbers are in the README.
//! * The final word on each text can be posted to a callback URL
//!   ([`BulkSmsNigeria::with_callback_url`]). **It is not signed**: put a long
//!   random secret in the URL's query, check it in constant time, and treat
//!   what arrives as a reason to ask [`crate::Gateway::report`].
//! * An identical text to the same number within a minute is refused, not sent
//!   twice.

use serde_json::{json, Value};

use crate::{
    ask, by_http, fetch, http_client, loose, refused, text, unsent, words, Delivery, Error,
    Outcome, RefusalKind, Report, Result, Secret, Sms,
};

pub(crate) const NAME: &str = "bulksmsnigeria";

/// The live API.
pub const BASE_URL: &str = "https://www.bulksmsnigeria.com/api/v2";

/// The sandbox: the same calls, with nothing sent and nothing charged.
pub const SANDBOX_URL: &str = "https://www.bulksmsnigeria.com/api/sandbox/v2";

/// How a text travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    /// The provider's default. It refuses one-time codes and other
    /// transactional messages (`BSNG-2013`).
    #[default]
    DirectRefund,
    /// For transactional messages only, and only to networks that have approved
    /// the sender name for it. When it reaches nobody the text **goes by
    /// [`Route::DirectRefund`] instead**, and [`Outcome::Accepted`] has a note.
    Corporate,
    /// As [`Route::Corporate`].
    DirectCorporate,
    /// As [`Route::Corporate`], for one-time codes.
    Otp,
}

impl Route {
    fn as_str(self) -> &'static str {
        match self {
            Self::DirectRefund => "direct-refund",
            Self::Corporate => "corporate",
            Self::DirectCorporate => "direct-corporate",
            Self::Otp => "otp",
        }
    }
}

/// A BulkSMSNigeria account.
#[derive(Debug, Clone)]
pub struct BulkSmsNigeria {
    token: Secret,
    base_url: String,
    route: Route,
    /// Secret too: its query carries what proves a callback.
    callback_url: Option<Secret>,
    client: reqwest::Client,
}

impl BulkSmsNigeria {
    /// The account whose API token is `token`.
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: Secret(token.into()),
            base_url: BASE_URL.to_owned(),
            route: Route::default(),
            callback_url: None,
            client: http_client(),
        }
    }

    /// Point at another host: [`SANDBOX_URL`], or a mock server in tests.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Send by `route`.
    #[must_use]
    pub fn with_route(mut self, route: Route) -> Self {
        self.route = route;
        self
    }

    /// Where the provider posts the final word on each text; read it with
    /// [`read_callback`].
    #[must_use]
    pub fn with_callback_url(mut self, url: impl Into<String>) -> Self {
        self.callback_url = Some(Secret(url.into()));
        self
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(&self.token.0)
    }

    /// See [`crate::Gateway::send`].
    pub async fn send(&self, sms: &Sms) -> Outcome {
        let mut body = json!({
            "from": sms.sender,
            "to": sms.to,
            "body": sms.body,
            // So that it charges what `text::parts` counts.
            "unicode": text::is_unicode(&sms.body),
        });
        // Left out when it is the default: the sandbox refuses every route name.
        if self.route != Route::default() {
            body["gateway"] = json!(self.route.as_str());
        }
        if let Some(url) = &self.callback_url {
            body["callback_url"] = json!(url.0);
        }
        if let Some(reference) = &sms.reference {
            body["customer_reference"] = json!(reference);
        }
        match fetch(self.request(reqwest::Method::POST, "/sms").json(&body)).await {
            Ok((http, body)) => outcome(http, &body),
            Err(e) => unsent(&e),
        }
    }

    /// See [`crate::Gateway::report`].
    ///
    /// # Errors
    /// The provider could not be reached or refused the question.
    pub async fn report(&self, id: &str) -> Result<Report> {
        let request = self
            .request(reqwest::Method::GET, "/delivery-reports")
            .query(&[("message_id", id)]);
        let (http, body) = ask(NAME, request).await?;
        if !succeeded(http, &body) {
            return Err(error(http, &body));
        }
        // Another text's report is no answer about this one.
        let word = (loose(&body, "/data/message_id").as_deref() == Some(id))
            .then(|| loose(&body, "/data/reports/0/delivery_status"))
            .flatten()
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
        let (http, body) = ask(NAME, self.request(reqwest::Method::GET, "/balance")).await?;
        // The second is the sandbox's.
        loose(&body, "/balance/total_balance")
            .or_else(|| loose(&body, "/data/balance"))
            .ok_or_else(|| error(http, &body))
    }
}

/// Reads what the provider posted to the callback URL. The caller checks the
/// URL's secret first: the body itself proves nothing.
///
/// The provider posts only a final word, and says that every word but
/// delivered means it was not. It may post the same one again.
///
/// # Errors
/// The body is not a callback.
pub fn read_callback(body: &[u8]) -> Result<Report> {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let (Some(id), Some(word)) = (
        loose(&body, "/message_id"),
        loose(&body, "/delivery_status"),
    ) else {
        return Err(Error::Api {
            provider: NAME,
            status: 0,
            message: "not a delivery callback".to_owned(),
        });
    };
    Ok(Report {
        id,
        reference: loose(&body, "/customer_reference"),
        delivery: match Delivery::read(&word) {
            Delivery::Delivered => Delivery::Delivered,
            _ => Delivery::Failed,
        },
        word,
    })
}

fn succeeded(http: u16, body: &Value) -> bool {
    (200..300).contains(&http) && body.get("status") == Some(&json!("success"))
}

/// The sentence, in either place it is sent, and which field was wrong.
fn sentence(http: u16, body: &Value) -> String {
    let said = words(http, body, &["/error/message", "/message"]);
    match body.pointer("/data/errors").or_else(|| body.get("errors")) {
        Some(fields) => format!("{said}: {fields}").chars().take(300).collect(),
        None => said,
    }
}

fn error(status: u16, body: &Value) -> Error {
    Error::Api {
        provider: NAME,
        status,
        message: sentence(status, body),
    }
}

fn outcome(http: u16, body: &Value) -> Outcome {
    if succeeded(http, body) {
        if ["/data/recipients_count", "/data/recipients"]
            .iter()
            .any(|p| body.pointer(p) == Some(&json!(0)))
        {
            return refused(RefusalKind::Message, "no network took this number");
        }
        // `message_id` in its reference; `id` in its examples and its sandbox.
        return match loose(body, "/data/message_id").or_else(|| loose(body, "/data/id")) {
            Some(id) => Outcome::Accepted {
                id,
                note: loose(body, "/data/route_notice").or_else(|| loose(body, "/route_notice")),
            },
            None => Outcome::Unknown("accepted, but with no id".to_owned()),
        };
    }
    let message = sentence(http, body);
    let code = loose(body, "/code").or_else(|| loose(body, "/error/code"));
    let kind = match code.as_deref().and_then(|c| c.strip_prefix("BSNG-")) {
        _ if http >= 500 => return Outcome::Unknown(message),
        Some("4003") => RefusalKind::Busy,
        Some("2003" | "2004" | "2011") => RefusalKind::Sender,
        Some(c) if c.starts_with('1') || c.starts_with('3') => RefusalKind::Account,
        Some(c) if c.starts_with('2') || c == "4002" => RefusalKind::Message,
        // Processing failed, or the service did: it does not say at what point.
        Some(c) if c.starts_with('4') || c.starts_with('5') => return Outcome::Unknown(message),
        _ => return by_http(http, message),
    };
    refused(kind, message)
}

#[cfg(all(test, feature = "termii", feature = "multitexter"))]
mod tests {
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::sms;

    const ID: &str = "a22f907b-c5aa-44e4-89e4-06fe253e9cbb";

    #[tokio::test]
    async fn a_text_is_sent_with_its_route_callback_and_reference() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sms"))
            .and(header("authorization", "Bearer k"))
            .and(body_json(json!({
                "from": "BJORST", "to": "2348030000001", "body": "Hello",
                "gateway": "corporate", "unicode": false,
                "callback_url": "https://x.test/cb?secret=s", "customer_reference": "text-1",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success", "code": "BSNG-0000", "message": "Message sent successfully",
                "data": { "message_id": ID, "cost": 5.00, "currency": "NGN",
                          "recipients_count": 1, "gateway_used": "direct-refund",
                          "requested_gateway": "corporate", "route_notice": "Sent by direct-refund",
                          "unicode": false, "page_count": 1 }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let client = BulkSmsNigeria::new("k")
            .with_base_url(server.uri())
            .with_route(Route::Corporate)
            .with_callback_url("https://x.test/cb?secret=s");
        assert!(!format!("{client:?}").contains("secret=s"));
        assert_eq!(
            client.send(&sms()).await,
            Outcome::Accepted {
                id: ID.into(),
                note: Some("Sent by direct-refund".into())
            }
        );
    }

    #[test]
    fn each_answer_says_whether_the_text_may_have_gone() {
        use RefusalKind::{Account, Busy, Message, Sender};
        for (http, code, kind) in [
            (401, "BSNG-1000", Some(Account)),
            (403, "BSNG-1003", Some(Account)),
            (422, "BSNG-2001", Some(Message)),
            (422, "BSNG-2004", Some(Sender)),
            // A 403, and yet not the account's fault.
            (403, "BSNG-2011", Some(Sender)),
            (409, "BSNG-2012", Some(Message)),
            (422, "BSNG-2013", Some(Message)),
            (402, "BSNG-3000", Some(Account)),
            (400, "BSNG-4002", Some(Message)),
            (429, "BSNG-4003", Some(Busy)),
            (500, "BSNG-4000", None),
            (503, "BSNG-4001", None),
            (500, "BSNG-5000", None),
            (400, "BSNG-5002", None),
            (200, "BSNG-9999", None),
        ] {
            let expected = kind.map_or_else(|| Outcome::Unknown("no".into()), |k| refused(k, "no"));
            // Both shapes its pages show.
            for body in [
                json!({ "status": "error", "code": code, "message": "no" }),
                json!({ "status": "error", "error": { "code": code, "message": "no" } }),
            ] {
                assert_eq!(outcome(http, &body), expected, "{code}");
            }
        }
        let page = Value::String("<html>".into());
        assert!(matches!(outcome(200, &page), Outcome::Unknown(_)));
    }

    #[test]
    fn the_older_answer_is_read_too_and_a_text_to_nobody_is_not_sent() {
        let older = json!({ "status": "success", "data": { "id": "MSG123456", "recipients": 1 } });
        assert_eq!(
            outcome(200, &older),
            Outcome::Accepted {
                id: "MSG123456".into(),
                note: None
            }
        );
        let nobody = json!({ "status": "success",
                             "data": { "message_id": ID, "recipients_count": 0 } });
        assert!(matches!(outcome(200, &nobody), Outcome::Refused(_)));
    }

    /// As the sandbox answered on 2026-12-17, and the live service to a wrong
    /// token. The sandbox gives HTTP 400 to what its pages call a 402 or a 500.
    #[test]
    fn what_the_service_really_answered_is_read() {
        use RefusalKind::{Account, Message};
        let sent = json!({ "status": "success",
            "message": "SMS sent successfully (SANDBOX MODE - No actual SMS sent)",
            "data": { "id": "MSG-BITOX39OJGHK", "cost": 2.5, "units": 1, "unicode": false,
                      "recipients": 1, "delivery_status": "delivered", "sandbox_mode": true } });
        assert!(matches!(
            outcome(200, &sent),
            Outcome::Accepted { id, .. } if id == "MSG-BITOX39OJGHK"
        ));
        let said = |code: &str, message: &str| json!({ "status": "error", "code": code, "message": message });
        assert_eq!(
            outcome(400, &said("BSNG-3000", "Insufficient balance")),
            refused(Account, "Insufficient balance")
        );
        for (code, message) in [
            ("BSNG-4000", "SMS processing failed"),
            ("BSNG-4001", "Gateway unavailable"),
        ] {
            assert_eq!(
                outcome(400, &said(code, message)),
                Outcome::Unknown(message.into())
            );
        }
        let field = json!({ "status": "error", "code": "BSNG-2000", "message": "Validation error",
            "data": { "errors": { "to": ["The to field is required."] } } });
        assert_eq!(
            outcome(422, &field),
            refused(
                Message,
                r#"Validation error: {"to":["The to field is required."]}"#
            )
        );
        let token = json!({ "status": "error", "code": "BSNG-1001",
            "error": { "message": "Invalid API token.", "code": "BSNG-1001" } });
        assert_eq!(outcome(401, &token), refused(Account, "Invalid API token."));
    }

    #[tokio::test]
    async fn a_report_and_a_balance_are_read() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/delivery-reports"))
            .and(query_param("message_id", ID))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success", "code": "BSNG-0000",
                "data": { "message_id": ID, "reports": [
                    { "recipient": "2348030000001", "delivery_status": "delivrd" }] }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "status": "success" },
                "balance": { "total_balance": 9884.24, "sms_wallet": "5.01" }
            })))
            .mount(&server)
            .await;
        let client = BulkSmsNigeria::new("k").with_base_url(server.uri());
        assert_eq!(
            client.report(ID).await.unwrap().delivery,
            Delivery::Delivered
        );
        assert!(client.report("another").await.is_err());
        assert_eq!(client.balance().await.unwrap(), "9884.24");
    }

    #[test]
    fn a_callback_is_the_last_word() {
        let callback = |word: &str| {
            let body = json!({ "message_id": ID, "recipient": "2348030000001",
                               "delivery_status": word, "customer_reference": "text-1" });
            read_callback(body.to_string().as_bytes())
        };
        let report = callback("delivrd").unwrap();
        assert_eq!(report.delivery, Delivery::Delivered);
        assert_eq!(report.reference.as_deref(), Some("text-1"));
        assert_eq!(
            callback("some new word").unwrap().delivery,
            Delivery::Failed
        );
        for body in [&b"{}"[..], b"nonsense"] {
            assert!(read_callback(body).is_err());
        }
    }
}
