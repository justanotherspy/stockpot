//! Request validation. The client is untrusted: field types and lengths are
//! checked here whatever the form claims to send.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sanitize::{js_len, js_trim};

/// Longest message after trimming, in UTF-16 code units.
pub const MAX_MESSAGE_CHARS: usize = 2000;
/// Longest alias after trimming, in UTF-16 code units.
pub const MAX_ALIAS_CHARS: usize = 80;
/// Largest request body, checked before parsing.
pub const MAX_BODY_BYTES: usize = 16 * 1024;

/// An accepted submission, before sanitizing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    /// The trimmed message.
    pub message: String,
    /// Whether the sender stays unnamed.
    pub anonymous: bool,
    /// The trimmed display name, never set when anonymous.
    pub alias: Option<String>,
}

/// What is queued and posted: sanitized, and deliberately without the
/// sender's address or anything else about the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payload {
    /// A random UUID, the key deliveries are deduplicated on.
    pub id: String,
    /// When it was accepted, ISO 8601 with milliseconds.
    pub ts: String,
    /// The sanitized message.
    pub message: String,
    /// Whether the sender stays unnamed.
    pub anonymous: bool,
    /// The sanitized display name, present only when not anonymous.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// Why a submission was refused; the name is what the client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 400 `invalid_request`.
    Invalid,
    /// 413 `too_large`.
    TooLarge,
}

/// The outcome of [`validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validation {
    /// Accepted.
    Ok(Submission),
    /// The hidden `company` field was filled in: a bot. Drop it silently.
    Honeypot,
    /// Refused.
    Error(Refusal),
}

/// Validate a parsed JSON body. The byte cap and the JSON itself are the
/// handler's to check first.
#[must_use]
pub fn validate(body: &Value) -> Validation {
    let Value::Object(body) = body else {
        return Validation::Error(Refusal::Invalid);
    };
    if let Some(Value::String(company)) = body.get("company")
        && !js_trim(company).is_empty()
    {
        return Validation::Honeypot;
    }
    let Some(Value::String(message)) = body.get("message") else {
        return Validation::Error(Refusal::Invalid);
    };
    let message = js_trim(message);
    if message.is_empty() {
        return Validation::Error(Refusal::Invalid);
    }
    if js_len(message) > MAX_MESSAGE_CHARS {
        return Validation::Error(Refusal::TooLarge);
    }
    let message = message.to_owned();
    // Anonymous unless the client says `false`, and then the alias is ignored.
    if body.get("anonymous").and_then(Value::as_bool).unwrap_or(true) {
        return Validation::Ok(Submission { message, anonymous: true, alias: None });
    }
    let alias = match body.get("alias") {
        None | Some(Value::Null) => None,
        Some(Value::String(alias)) => {
            let alias = js_trim(alias);
            if js_len(alias) > MAX_ALIAS_CHARS {
                return Validation::Error(Refusal::Invalid);
            }
            (!alias.is_empty()).then(|| alias.to_owned())
        }
        Some(_) => return Validation::Error(Refusal::Invalid),
    };
    Validation::Ok(Submission { message, anonymous: false, alias })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ok(message: &str, anonymous: bool, alias: Option<&str>) -> Validation {
        Validation::Ok(Submission {
            message: message.to_owned(),
            anonymous,
            alias: alias.map(str::to_owned),
        })
    }

    #[test]
    fn accepts_a_minimal_anonymous_message() {
        assert_eq!(validate(&json!({"message": "hello"})), ok("hello", true, None));
    }

    #[test]
    fn anonymous_defaults_to_true_when_missing_or_not_a_boolean() {
        assert_eq!(validate(&json!({"message": "x", "anonymous": "yes"})), ok("x", true, None));
        assert_eq!(validate(&json!({"message": "x", "anonymous": 0})), ok("x", true, None));
    }

    #[test]
    fn trims_the_message() {
        assert_eq!(validate(&json!({"message": "  hi  "})), ok("hi", true, None));
    }

    #[test]
    fn rejects_a_non_object_body() {
        for body in [json!(null), json!([1, 2]), json!("x"), json!(3)] {
            assert_eq!(validate(&body), Validation::Error(Refusal::Invalid));
        }
    }

    #[test]
    fn rejects_a_missing_or_non_string_message() {
        assert_eq!(validate(&json!({})), Validation::Error(Refusal::Invalid));
        assert_eq!(validate(&json!({"message": 123})), Validation::Error(Refusal::Invalid));
    }

    #[test]
    fn rejects_a_blank_message() {
        assert_eq!(validate(&json!({"message": "   "})), Validation::Error(Refusal::Invalid));
    }

    #[test]
    fn rejects_an_over_cap_message() {
        let at_cap = "a".repeat(MAX_MESSAGE_CHARS);
        assert_eq!(validate(&json!({"message": at_cap})), ok(&at_cap, true, None));
        let over = "a".repeat(MAX_MESSAGE_CHARS + 1);
        assert_eq!(validate(&json!({"message": over})), Validation::Error(Refusal::TooLarge));
        // An emoji is two units, as in JavaScript.
        let emoji = "\u{1F600}".repeat(MAX_MESSAGE_CHARS / 2 + 1);
        assert_eq!(validate(&json!({"message": emoji})), Validation::Error(Refusal::TooLarge));
    }

    #[test]
    fn flags_a_filled_honeypot_whatever_the_message() {
        assert_eq!(validate(&json!({"message": "hi", "company": "Acme"})), Validation::Honeypot);
        assert_eq!(validate(&json!({"message": "", "company": "bot"})), Validation::Honeypot);
    }

    #[test]
    fn ignores_an_empty_honeypot() {
        assert_eq!(validate(&json!({"message": "hi", "company": "  "})), ok("hi", true, None));
    }

    #[test]
    fn keeps_an_alias_when_not_anonymous() {
        let body = json!({"message": "hi", "anonymous": false, "alias": "  Spy  "});
        assert_eq!(validate(&body), ok("hi", false, Some("Spy")));
        let blank = json!({"message": "hi", "anonymous": false, "alias": " "});
        assert_eq!(validate(&blank), ok("hi", false, None));
        let null = json!({"message": "hi", "anonymous": false, "alias": null});
        assert_eq!(validate(&null), ok("hi", false, None));
    }

    #[test]
    fn ignores_the_alias_when_anonymous() {
        let body = json!({"message": "hi", "anonymous": true, "alias": "Spy"});
        assert_eq!(validate(&body), ok("hi", true, None));
    }

    #[test]
    fn rejects_an_over_cap_alias() {
        let alias = "a".repeat(MAX_ALIAS_CHARS + 1);
        let body = json!({"message": "hi", "anonymous": false, "alias": alias});
        assert_eq!(validate(&body), Validation::Error(Refusal::Invalid));
    }

    #[test]
    fn rejects_a_non_string_alias() {
        let body = json!({"message": "hi", "anonymous": false, "alias": 42});
        assert_eq!(validate(&body), Validation::Error(Refusal::Invalid));
    }
}
