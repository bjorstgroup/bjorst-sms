# bjorst-sms

Provider-neutral text messages shared across Bjorst services, with integrations
for **Termii**, **BulkSMSNigeria** (API v2) and **MultiTexter** (API v2).

One text to one person goes in, and the answer says which of three things is
true: the provider took it, it certainly was not sent, or nobody can tell.
Choosing a provider, storing keys, charging for texts and deciding who may be
texted stay in the caller.

## Features

| Feature          | Adds                             |
| ---------------- | -------------------------------- |
| `termii`         | `termii::Termii`                 |
| `bulksmsnigeria` | `bulksmsnigeria::BulkSmsNigeria` |
| `multitexter`    | `multitexter::MultiTexter`       |

No feature is on by default. `Gateway` is an enum over the enabled providers.
The `text` module is always there.

## Usage

```rust,ignore
use bjorst_sms::{termii::Termii, text, Gateway, Outcome, Sms};

let gateway = Gateway::Termii(Termii::new(key, base_url)); // both from its dashboard
let body = text::plain("Ọlá owes ₦45,000"); // "Ola owes NGN 45,000"
let parts = text::parts(&body);             // what it will be charged as
match gateway
    .send(&Sms {
        to: text::mobile("0803 123 4567").ok_or("not a Nigerian mobile number")?,
        sender: "BJORST".into(),
        body,
        reference: None,
    })
    .await
{
    Outcome::Accepted { id, note } => { /* keep the id; ask gateway.report(&id) later */ }
    Outcome::Refused(why) => { /* not sent: give the cost back; look at why.kind */ }
    Outcome::Unknown(why) => { /* it may have gone: never send it again by itself */ }
}
```

`RefusalKind::Account` means every text will fail until somebody puts the
account right (key, standing or credit), so it should reach whoever runs the
service.

A caller with several providers may try the next one after a `Refused`, since
nothing was sent. Never after an `Unknown`.

## The three providers

|                        | Termii                        | BulkSMSNigeria                         | MultiTexter            |
| ---------------------- | ----------------------------- | -------------------------------------- | ---------------------- |
| Practice mode          | None stated                   | Yes: `with_base_url(SANDBOX_URL)`      | None                   |
| Delivery               | Posted and signed, or asked   | Posted to a callback URL, or asked     | Asked for only         |
| A reference of ours    | None                          | Given back in the callback             | None                   |
| The same text repeated | Not stated                    | Refused within a minute                | Not stated             |
| `balance()`            | Naira                         | Naira                                  | The account's `amount` |

**Termii sends by its `dnd` channel** unless told otherwise: it reaches Do Not
Disturb numbers, and its support has to switch it on first. Until then every
text is refused with "You are not set up on this route".

**Termii's webhook** is set on its dashboard. Give `termii::read_webhook` the
body as it arrived, the `X-Termii-Signature` header and the account's secret key.

**BulkSMSNigeria's callbacks are not signed.** Put a long random secret in the
callback URL's query, compare it in constant time, and treat what arrives as a
reason to ask `report(id)`.

**BulkSMSNigeria changes route by itself.** When `Route::Corporate` reaches
nobody, the text goes by the ordinary route, and `Accepted` carries a `note`.

### What the BulkSMSNigeria sandbox does

Tried on 2026-12-17. It answers without a valid token, so no account is needed.
`2348000000001` succeeds, `2348000000402` has no credit, `2348000000404` fails
while processing and `2348000000503` finds no gateway.

It is **not** the live service in small, whatever its pages say:

- it refuses every documented route name ("The selected gateway is invalid"), so
  use the default route there;
- its delivery report call answers HTTP 500;
- it accepts any sender name, and its answers have the older shape.

## Where the documentation is ambiguous

Checked on 2026-12-17: <https://www.bulksmsnigeria.com/api>, its code examples
and its published Postman collections; <https://developers.termii.com>; MultiTexter's API document v2.0 and its
Postman collection.

1. **BulkSMSNigeria's answers** have two shapes: its reference gives
   `data.message_id` and `error.message`, its examples and its sandbox `data.id`
   and `message`. Both are read. The live service has been tried only with a wrong
   token, and the route names not at all.
2. **BulkSMSNigeria's 5xx codes** do not say whether the text went. They are
   `Unknown`, its "gateway unavailable" included.
3. **BulkSMSNigeria and Do Not Disturb:** it does not say what its default route
   does with such a number. Ask, or try one.
4. **MultiTexter's delivery words:** `DELIVERED`, `SENT` and an unexplained
   `DELIVEREDPP` are all that is shown. A word no provider explains is
   `Pending`, never `Failed`.
5. **MultiTexter's `-2`** is both a bad parameter and a bad key. The message tells
   them apart.
6. **Termii has not been tried at all**, for want of an account. Its pages show no
   error body, no sample event and no encoding for the signature (read as hex).
   They speak of "your secret key" without saying whether that is the API key.
7. **Termii's special characters:** it lists `; // ^ { } \ [ ~ ] | € ' ”` as cutting
   a page from 160 characters to 70. By the GSM alphabet an apostrophe and a
   semicolon do not, and `text::parts` counts them as ordinary. Compare its
   charge with `parts` before trusting a price.

## Tests

`cargo test --all-features`: each provider against a local mock server, no
network and no text sent.

## License

MIT
