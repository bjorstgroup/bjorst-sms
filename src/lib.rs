//! Provider-neutral text messages for Bjorst services.
//!
//! One [`Sms`] to one person goes in, and [`Gateway::send`] answers with an
//! [`Outcome`]: accepted, certainly not sent, or unknown. `Unknown` is kept
//! apart on purpose. No provider takes an idempotency key, so a text that
//! may have gone must not be sent again by itself, nor its cost given back.
//!
//! | Feature          | Type                               |
//! | ---------------- | ---------------------------------- |
//! | `termii`         | [`termii::Termii`]                 |
//! | `bulksmsnigeria` | [`bulksmsnigeria::BulkSmsNigeria`] |
//! | `multitexter`    | [`multitexter::MultiTexter`]       |
//!
//! [`text`] needs no provider: it counts the parts a text is charged as, writes
//! it in the cheap alphabet, and tidies a Nigerian mobile number.

// With no provider feature on, the shared plumbing has no caller yet.
#![cfg_attr(
    not(any(
        feature = "termii",
        feature = "bulksmsnigeria",
        feature = "multitexter"
    )),
    allow(dead_code, unused_macros, unused_variables)
)]

use std::fmt;

use serde_json::Value;
use thiserror::Error;

#[cfg(feature = "bulksmsnigeria")]
pub mod bulksmsnigeria;
#[cfg(feature = "multitexter")]
pub mod multitexter;
#[cfg(feature = "termii")]
pub mod termii;
pub mod text;

// ── The neutral shapes ───────────────────────────────────────────────────────

/// One text to one person. `Debug` hides the number and the words.
#[derive(Clone, PartialEq, Eq)]
pub struct Sms {
    /// `234XXXXXXXXXX` ([`text::mobile`]).
    pub to: String,
    /// A sender name the provider has approved, 11 characters at most.
    pub sender: String,
    /// Sent as it stands; pass it through [`text::plain`] first.
    pub body: String,
    /// The caller's own id for the text. Only BulkSMSNigeria has a place for
    /// it, and gives it back in its callback.
    pub reference: Option<String>,
}

impl fmt::Debug for Sms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sms")
            .field("sender", &self.sender)
            .field("reference", &self.reference)
            .finish_non_exhaustive()
    }
}

/// What the provider made of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It took the text. That is not delivery: ask [`Gateway::report`].
    Accepted {
        /// The provider's id for the text.
        id: String,
        /// Something the provider wants known, such as a change of route.
        note: Option<String>,
    },
    /// Certainly not sent, so its cost may be given back.
    Refused(Refusal),
    /// No clear answer: the text may have gone. Do not send it again.
    Unknown(String),
}

/// Why a text was certainly not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Whom it concerns.
    pub kind: RefusalKind,
    /// The provider's own words. They may name the recipient.
    pub message: String,
}

/// What has to change before a text like this one goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// The account: its key, its standing or its credit. Every text fails
    /// until somebody puts it right, so tell whoever runs the service.
    Account,
    /// The sender name.
    Sender,
    /// This text: its number, its words or its route.
    Message,
    /// Nothing: the provider was busy or out of reach. It may be sent later.
    Busy,
}

/// Where a text stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The provider's id for the text.
    pub id: String,
    /// [`Sms::reference`], where the provider gives it back.
    pub reference: Option<String>,
    /// What the provider's word means.
    pub delivery: Delivery,
    /// The provider's word, for the record. Empty when it has none yet.
    pub word: String,
}

/// Whether a text reached the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// It did.
    Delivered,
    /// It did not and will not.
    Failed,
    /// Not known yet, or a word the provider does not explain.
    Pending,
}

/// A credential. `Debug` prints `[redacted]`.
#[derive(Clone)]
pub(crate) struct Secret(pub(crate) String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

// ── Errors ───────────────────────────────────────────────────────────────────

/// Why a question ([`Gateway::report`], [`Gateway::balance`]) has no answer.
/// Never carries a credential. Sending has no error: see [`Outcome`].
#[derive(Debug, Error)]
pub enum Error {
    /// The HTTP request itself failed.
    #[error("{provider}: request failed: {source}")]
    Request {
        /// Which provider.
        provider: &'static str,
        /// The transport error.
        #[source]
        source: reqwest::Error,
    },
    /// The provider answered with an error, or with something unreadable.
    #[error("{provider}: HTTP {status}: {message}")]
    Api {
        /// Which provider.
        provider: &'static str,
        /// The HTTP status; 0 for a callback, which has none.
        status: u16,
        /// The provider's own words.
        message: String,
    },
    /// What was posted to a webhook is not signed with the account's key.
    #[error("{provider}: the signature does not match")]
    Signature {
        /// Which provider.
        provider: &'static str,
    },
}

/// The result type of this crate.
pub type Result<T> = std::result::Result<T, Error>;

// ── The gateway ──────────────────────────────────────────────────────────────

/// Whichever provider a deployment configured, chosen at run time.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Gateway {
    /// Termii.
    #[cfg(feature = "termii")]
    Termii(termii::Termii),
    /// BulkSMSNigeria.
    #[cfg(feature = "bulksmsnigeria")]
    BulkSmsNigeria(bulksmsnigeria::BulkSmsNigeria),
    /// MultiTexter.
    #[cfg(feature = "multitexter")]
    MultiTexter(multitexter::MultiTexter),
}

/// Forward a call to whichever provider the gateway holds.
macro_rules! each {
    ($self:ident, $p:ident => $call:expr) => {
        match $self {
            #[cfg(feature = "termii")]
            Gateway::Termii($p) => $call,
            #[cfg(feature = "bulksmsnigeria")]
            Gateway::BulkSmsNigeria($p) => $call,
            #[cfg(feature = "multitexter")]
            Gateway::MultiTexter($p) => $call,
        }
    };
}

#[cfg(any(
    feature = "termii",
    feature = "bulksmsnigeria",
    feature = "multitexter"
))]
impl Gateway {
    /// `termii`, `bulksmsnigeria` or `multitexter`.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            #[cfg(feature = "termii")]
            Self::Termii(_) => termii::NAME,
            #[cfg(feature = "bulksmsnigeria")]
            Self::BulkSmsNigeria(_) => bulksmsnigeria::NAME,
            #[cfg(feature = "multitexter")]
            Self::MultiTexter(_) => multitexter::NAME,
        }
    }

    /// Hand one text to the provider, once.
    pub async fn send(&self, sms: &Sms) -> Outcome {
        each!(self, p => p.send(sms).await)
    }

    /// Where the text with the provider's `id` stands. One it has no report
    /// on is [`Delivery::Pending`].
    ///
    /// # Errors
    /// The provider could not be reached or refused the question.
    pub async fn report(&self, id: &str) -> Result<Report> {
        each!(self, p => p.report(id).await)
    }

    /// The credit left, as a plain decimal in the provider's own measure:
    /// naira at Termii and BulkSMSNigeria, the account's `amount` at MultiTexter.
    ///
    /// # Errors
    /// The provider could not be reached or refused the question.
    pub async fn balance(&self) -> Result<String> {
        each!(self, p => p.balance().await)
    }
}

// ── Shared plumbing ──────────────────────────────────────────────────────────

/// One HTTP client per provider value. It follows no redirect: a `POST` that
/// became a `GET` would answer for something else.
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

/// Send, and read the body as JSON whatever the status.
pub(crate) async fn fetch(
    request: reqwest::RequestBuilder,
) -> std::result::Result<(u16, Value), reqwest::Error> {
    let response = request.header("accept", "application/json").send().await?;
    let status = response.status().as_u16();
    let text = response.text().await?;
    Ok((
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    ))
}

/// [`fetch`] for a question: no text is at stake, so a failure is an error. It
/// loses its address, whose query may carry the key.
pub(crate) async fn ask(
    provider: &'static str,
    request: reqwest::RequestBuilder,
) -> Result<(u16, Value)> {
    fetch(request).await.map_err(|source| Error::Request {
        provider,
        source: source.without_url(),
    })
}

/// What a failed request says about the text it carried: only one that could
/// not be made, or never connected, certainly sent nothing.
pub(crate) fn unsent(e: &reqwest::Error) -> Outcome {
    if e.is_builder() {
        refused(
            RefusalKind::Account,
            "the provider's address or key cannot be used",
        )
    } else if e.is_connect() {
        refused(RefusalKind::Busy, "the provider could not be reached")
    } else if e.is_timeout() {
        Outcome::Unknown("the provider did not answer in time".to_owned())
    } else {
        Outcome::Unknown("the connection to the provider broke".to_owned())
    }
}

/// What an answer says by its HTTP status alone. A 4xx turned the request
/// away; anything else may have sent the text.
pub(crate) fn by_http(status: u16, message: String) -> Outcome {
    match status {
        401..=403 => refused(RefusalKind::Account, message),
        429 => refused(RefusalKind::Busy, message),
        408 => Outcome::Unknown(message),
        400..=499 => refused(RefusalKind::Message, message),
        _ => Outcome::Unknown(message),
    }
}

pub(crate) fn refused(kind: RefusalKind, message: impl Into<String>) -> Outcome {
    Outcome::Refused(Refusal {
        kind,
        message: message.into(),
    })
}

/// The provider's sentence, from the first of `pointers` that has one, or the
/// HTTP status: an unreadable body may be a whole web page.
pub(crate) fn words(status: u16, body: &Value, pointers: &[&str]) -> String {
    pointers
        .iter()
        .find_map(|p| body.pointer(p)?.as_str())
        .map_or_else(
            || format!("HTTP {status} with no reason given"),
            |s| s.chars().take(300).collect(),
        )
}

/// A field as a string, whether the provider sent a string or a number.
pub(crate) fn loose(body: &Value, pointer: &str) -> Option<String> {
    match body.pointer(pointer)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl Delivery {
    /// The words the networks use in a delivery report. One not listed here
    /// is `Pending`: calling it a failure would give money back by a guess.
    pub(crate) fn read(word: &str) -> Self {
        let word = word.trim().to_ascii_lowercase();
        match word.as_str() {
            "delivrd" | "delivered" | "success" => Self::Delivered,
            "undeliv"
            | "undelivered"
            | "undeliverable"
            | "expired"
            | "rejectd"
            | "rejected"
            | "failed"
            | "message failed"
            | "deleted"
            | "dnd active on phone number" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

#[cfg(all(
    test,
    feature = "termii",
    feature = "bulksmsnigeria",
    feature = "multitexter"
))]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sms() -> Sms {
        Sms {
            to: "2348030000001".into(),
            sender: "BJORST".into(),
            body: "Hello".into(),
            reference: Some("text-1".into()),
        }
    }

    #[test]
    fn nothing_private_is_printed() {
        let gateway = Gateway::MultiTexter(multitexter::MultiTexter::new("the-key"));
        let printed = format!("{:?} {gateway:?}", sms());
        for private in ["2348030000001", "Hello", "the-key"] {
            assert!(!printed.contains(private), "{printed}");
        }
    }

    #[test]
    fn a_word_nobody_explained_is_not_a_failure() {
        assert_eq!(Delivery::read("DELIVERED"), Delivery::Delivered);
        assert_eq!(Delivery::read("UNDELIV"), Delivery::Failed);
        for word in [
            "DELIVEREDPP",
            "SENT",
            "Message Sent",
            "sent awaiting status",
            "",
        ] {
            assert_eq!(Delivery::read(word), Delivery::Pending, "{word}");
        }
    }

    #[test]
    fn only_an_answer_that_turned_the_text_away_is_a_refusal() {
        for (status, refusal) in [
            (400, Some(RefusalKind::Message)),
            (401, Some(RefusalKind::Account)),
            (429, Some(RefusalKind::Busy)),
            (408, None),
            (302, None),
            (500, None),
            (504, None),
        ] {
            let kind = match by_http(status, String::new()) {
                Outcome::Refused(r) => Some(r.kind),
                _ => None,
            };
            assert_eq!(kind, refusal, "{status}");
        }
    }

    /// A port nobody listens on, and one that takes the text and never answers.
    #[tokio::test]
    async fn out_of_reach_is_a_refusal_and_silence_is_not() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let gone = multitexter::MultiTexter::new("k").with_base_url(url);
        assert!(matches!(
            gone.send(&sms()).await,
            Outcome::Refused(Refusal {
                kind: RefusalKind::Busy,
                ..
            })
        ));

        let wrong = termii::Termii::new("k", "https://not an address");
        assert!(matches!(
            wrong.send(&sms()).await,
            Outcome::Refused(Refusal {
                kind: RefusalKind::Account,
                ..
            })
        ));

        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap());
        std::thread::spawn(move || drop(silent.accept()));
        let silent = bulksmsnigeria::BulkSmsNigeria::new("k").with_base_url(url);
        assert!(matches!(silent.send(&sms()).await, Outcome::Unknown(_)));
    }
}
