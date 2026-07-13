//! Deserialization helpers for the Sagemcom wire encoding.
//!
//! The GigaHub encodes large counters (byte totals, packet totals) as JSON
//! strings rather than numbers — a 64-bit byte counter exceeds the range a
//! device JSON encoder is willing to emit as a bare number. These helpers
//! accept either a JSON number or a decimal string so a single struct field
//! survives both forms across firmware revisions.

use serde::{Deserialize, Deserializer};

/// Deserialize a `u64` that the device may encode as a JSON number or a
/// decimal string.
pub fn u64_flex<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    match NumOrStr::deserialize(deserializer)? {
        NumOrStr::Num(value) => Ok(value),
        NumOrStr::Str(text) => text.trim().parse().map_err(serde::de::Error::custom),
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NumOrStr {
    Num(u64),
    Str(String),
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    struct Holder {
        #[serde(deserialize_with = "u64_flex")]
        value: u64,
    }

    #[test]
    fn accepts_json_number() {
        let parsed: Holder = serde_json::from_str(r#"{"value": 42}"#).unwrap();
        assert_eq!(parsed.value, 42);
    }

    #[test]
    fn accepts_decimal_string() {
        // A real GigaHub byte counter, wire-encoded as a string.
        let parsed: Holder = serde_json::from_str(r#"{"value": "12217843957812"}"#).unwrap();
        assert_eq!(parsed.value, 12_217_843_957_812);
    }

    #[test]
    fn rejects_non_numeric_string() {
        assert!(serde_json::from_str::<Holder>(r#"{"value": "not a number"}"#).is_err());
    }
}
