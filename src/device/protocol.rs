//! Sagemcom wire shape: hash chain, envelope builders, reply parsers.
//!
//! All wire-shape knowledge lives here. If a live capture disagrees,
//! only this file and fixtures change.

use serde_json::{Value, json};
use sha2::{Digest, Sha512};

use crate::device::DeviceError;

pub const ENDPOINT_PATH: &str = "/cgi/json-req";
pub const HASH_SUFFIX: &str = ":JSON:/cgi/json-req";

// ---------------------------------------------------------------------------
// Error classification constants (unverified — confirm on device)
// ---------------------------------------------------------------------------

const SUCCESS_CODES: &[i64] = &[16777216];
const SUCCESS_DESCRIPTIONS: &[&str] = &["XMO_REQUEST_NO_ERR"];
const AUTH_ERROR_SUBSTRINGS: &[&str] = &["AUTH", "SESSION"];

// ---------------------------------------------------------------------------
// Hash chain (REQ §8.6)
// ---------------------------------------------------------------------------

/// sha512_hex of password, lowercase.
pub fn password_hash(password: &str) -> String {
    let mut hasher = Sha512::new();
    hasher.update(password.as_bytes());
    hex::encode(hasher.finalize())
}

/// sha512_hex(username + ":" + server_nonce + ":" + password_hash)
pub fn credential_hash(username: &str, server_nonce: &str, password_hash: &str) -> String {
    let mut hasher = Sha512::new();
    hasher.update(username.as_bytes());
    hasher.update(b":");
    hasher.update(server_nonce.as_bytes());
    hasher.update(b":");
    hasher.update(password_hash.as_bytes());
    hex::encode(hasher.finalize())
}

/// sha512_hex(credential_hash + ":" + request_id + ":" + cnonce + ":JSON:/cgi/json-req")
pub fn auth_key(credential_hash: &str, request_id: u64, cnonce: &str) -> String {
    let mut hasher = Sha512::new();
    hasher.update(credential_hash.as_bytes());
    hasher.update(b":");
    hasher.update(request_id.to_string().as_bytes());
    hasher.update(b":");
    hasher.update(cnonce.as_bytes());
    hasher.update(HASH_SUFFIX.as_bytes());
    hex::encode(hasher.finalize())
}

// ---------------------------------------------------------------------------
// Request envelope builders
// ---------------------------------------------------------------------------

/// Build the logIn JSON envelope. `cnonce` is a decimal u32.
pub fn build_login(username: &str, cnonce: u32, auth_key: &str) -> String {
    let body = json!({
        "request": {
            "id": 0,
            "session-id": -1,
            "priority": true,
            "actions": [{
                "id": 0,
                "method": "logIn",
                "parameters": {
                    "user": username,
                    "persistent": "true",
                    "session-options": {
                        "nss": [{"name": "gtw", "uri": "http://sagemcom.com/gateway-data"}],
                        "language": "ident",
                        "context-flags": {"get-content-name": true, "local-time": true},
                        "capability-depth": 2,
                        "capability-flags": {
                            "name": true,
                            "default-value": false,
                            "restriction": true,
                            "description": false
                        },
                        "time-format": "ISO_8601"
                    }
                }
            }],
            "cnonce": cnonce,
            "auth-key": auth_key
        }
    });
    body.to_string()
}

/// Build the getValue JSON envelope.
pub fn build_get_value(
    session_id: i64,
    request_id: u64,
    xpath: &str,
    cnonce: u32,
    auth_key: &str,
) -> String {
    let body = json!({
        "request": {
            "id": request_id,
            "session-id": session_id,
            "priority": false,
            "actions": [{
                "id": 0,
                "method": "getValue",
                "xpath": xpath,
                "options": null
            }],
            "cnonce": cnonce,
            "auth-key": auth_key
        }
    });
    body.to_string()
}

// ---------------------------------------------------------------------------
// Reply parsing
// ---------------------------------------------------------------------------

/// Parsed logIn reply.
#[derive(Debug, Clone)]
pub struct LoginReply {
    pub session_id: i64,
    pub server_nonce: String,
}

/// Parse the logIn reply body. Returns LoginReply on success.
pub fn parse_login_reply(body: &[u8]) -> Result<LoginReply, DeviceError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| DeviceError::Parse("malformed login reply JSON"))?;

    let reply = v
        .get("reply")
        .ok_or(DeviceError::Parse("missing reply in login response"))?;

    classify_reply_error(reply, true)?;

    let actions = reply
        .get("actions")
        .and_then(|a| a.as_array())
        .ok_or(DeviceError::Parse("missing actions array in login reply"))?;

    let action = actions
        .first()
        .ok_or(DeviceError::Parse("empty actions in login reply"))?;

    classify_action_error(action, true)?;

    let callbacks = action
        .get("callbacks")
        .and_then(|c| c.as_array())
        .ok_or(DeviceError::Parse("missing callbacks in login action"))?;

    let cb = callbacks
        .first()
        .ok_or(DeviceError::Parse("empty callbacks in login action"))?;

    let params = cb
        .get("parameters")
        .ok_or(DeviceError::Parse("missing parameters in login callback"))?;

    let session_id = params
        .get("id")
        .and_then(|v| v.as_i64())
        .ok_or(DeviceError::Parse("missing session id in login reply"))?;

    let server_nonce = params
        .get("nonce")
        .and_then(|v| v.as_str())
        .ok_or(DeviceError::Parse("missing server nonce in login reply"))?
        .to_string();

    Ok(LoginReply {
        session_id,
        server_nonce,
    })
}

/// Parse the getValue reply body. Returns the parameters.value subtree.
pub fn parse_get_value_reply(body: &[u8]) -> Result<Value, DeviceError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| DeviceError::Parse("malformed getValue reply JSON"))?;

    let reply = v
        .get("reply")
        .ok_or(DeviceError::Parse("missing reply in getValue response"))?;

    classify_reply_error(reply, false)?;

    let actions = reply
        .get("actions")
        .and_then(|a| a.as_array())
        .ok_or(DeviceError::Parse("missing actions in getValue reply"))?;

    let action = actions
        .first()
        .ok_or(DeviceError::Parse("empty actions in getValue reply"))?;

    classify_action_error(action, false)?;

    let callbacks = action
        .get("callbacks")
        .and_then(|c| c.as_array())
        .ok_or(DeviceError::Parse("missing callbacks in getValue action"))?;

    let cb = callbacks
        .first()
        .ok_or(DeviceError::Parse("empty callbacks in getValue action"))?;

    let params = cb.get("parameters").ok_or(DeviceError::Parse(
        "missing parameters in getValue callback",
    ))?;

    let value = params
        .get("value")
        .cloned()
        .ok_or(DeviceError::Parse("missing value in getValue parameters"))?;

    Ok(value)
}

// ---------------------------------------------------------------------------
// Error classification
// ---------------------------------------------------------------------------

fn classify_reply_error(reply: &Value, is_login: bool) -> Result<(), DeviceError> {
    let error = reply
        .get("error")
        .ok_or(DeviceError::Parse("missing reply error object"))?;

    let code = error.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    let desc = error
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if is_success(code, desc) {
        return Ok(());
    }

    if is_auth_error(desc) {
        return if is_login {
            Err(DeviceError::Auth)
        } else {
            Err(DeviceError::Session)
        };
    }

    Err(DeviceError::Parse("device error reply"))
}

fn classify_action_error(action: &Value, is_login: bool) -> Result<(), DeviceError> {
    let error = action
        .get("error")
        .ok_or(DeviceError::Parse("missing action error object"))?;

    let code = error.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    let desc = error
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if is_success(code, desc) {
        return Ok(());
    }

    if is_auth_error(desc) {
        return if is_login {
            Err(DeviceError::Auth)
        } else {
            Err(DeviceError::Session)
        };
    }

    Err(DeviceError::Parse("device error reply"))
}

fn is_success(code: i64, desc: &str) -> bool {
    SUCCESS_CODES.contains(&code) || SUCCESS_DESCRIPTIONS.contains(&desc)
}

fn is_auth_error(desc: &str) -> bool {
    let upper = desc.to_uppercase();
    AUTH_ERROR_SUBSTRINGS.iter().any(|s| upper.contains(*s))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_is_128_hex_chars() {
        let h = password_hash("testpass");
        assert_eq!(h.len(), 128);
    }

    #[test]
    fn password_hash_golden() {
        let h = password_hash("testpass");
        assert_eq!(
            h,
            "78ddc8555bb1677ff5af75ba5fc02cb30bb592b0610277ae15055e189b77fe3fda496e5027a3d99ec85d54941adee1cc174b50438fdc21d82d0a79f85b58cf44"
        );
    }

    #[test]
    fn credential_hash_golden() {
        let pw_hash = password_hash("testpass");
        let cred = credential_hash("admin", "nonce", &pw_hash);
        assert_eq!(
            cred,
            "746f12b6194256040c5cefe513017a8d19d0739e07d7235c862253a7216d630933392c4d2d985e7a7d7264de1b8b21aa557241feafef1aa3fb76fc2798550f65"
        );
        let pw_hash = password_hash("testpass");
        let cred = credential_hash("admin", "nonce", &pw_hash);
        let ak = auth_key(&cred, 0, "42");
        // Just verify it's deterministic and 128 hex chars
        assert_eq!(ak.len(), 128);
        let ak2 = auth_key(&cred, 0, "42");
        assert_eq!(ak, ak2);
    }

    #[test]
    fn hash_chain_deterministic() {
        let pw_hash = password_hash("secret");
        let cred = credential_hash("admin", "server_nonce_123", &pw_hash);
        let ak1 = auth_key(&cred, 1, "42");
        let ak2 = auth_key(&cred, 1, "42");
        assert_eq!(ak1, ak2);
    }

    #[test]
    fn auth_key_changes_with_request_id() {
        let pw_hash = password_hash("secret");
        let cred = credential_hash("admin", "nonce", &pw_hash);
        let ak1 = auth_key(&cred, 0, "42");
        let ak2 = auth_key(&cred, 1, "42");
        assert_ne!(ak1, ak2);
    }

    #[test]
    fn auth_key_changes_with_cnonce() {
        let pw_hash = password_hash("secret");
        let cred = credential_hash("admin", "nonce", &pw_hash);
        let ak1 = auth_key(&cred, 0, "42");
        let ak2 = auth_key(&cred, 0, "99");
        assert_ne!(ak1, ak2);
    }

    #[test]
    fn login_envelope_golden() {
        let body = build_login("admin", 12345, "abc123");
        let v: Value = serde_json::from_str(&body).unwrap();
        let req = &v["request"];
        assert_eq!(req["id"], 0);
        assert_eq!(req["session-id"], -1);
        assert_eq!(req["cnonce"], 12345);
        assert_eq!(req["auth-key"], "abc123");
        assert_eq!(req["actions"][0]["method"], "logIn");
    }

    #[test]
    fn get_value_envelope_golden() {
        let body = build_get_value(42, 7, "Device/Info", 999, "key");
        let v: Value = serde_json::from_str(&body).unwrap();
        let req = &v["request"];
        assert_eq!(req["id"], 7);
        assert_eq!(req["session-id"], 42);
        assert_eq!(req["actions"][0]["method"], "getValue");
        assert_eq!(req["actions"][0]["xpath"], "Device/Info");
    }

    #[test]
    fn parse_login_reply_success() {
        let reply = json!({
            "reply": {
                "uid": 0, "id": 0,
                "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                "actions": [{
                    "uid": 0, "id": 0,
                    "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                    "callbacks": [{
                        "uid": 0, "result": {"id":0,"nonce":""}, "xpath": "",
                        "parameters": {"id": 99, "nonce": "server_nonce_value"}
                    }]
                }]
            }
        });
        let body = reply.to_string();
        let result = parse_login_reply(body.as_bytes()).unwrap();
        assert_eq!(result.session_id, 99);
        assert_eq!(result.server_nonce, "server_nonce_value");
    }

    #[test]
    fn parse_get_value_reply_success() {
        let reply = json!({
            "reply": {
                "uid": 0, "id": 1,
                "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                "actions": [{
                    "uid": 0, "id": 0,
                    "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                    "callbacks": [{
                        "uid": 0, "result": {"id":0,"nonce":""}, "xpath": "Device/Info",
                        "parameters": {"value": {"ModelName": "5690"}}
                    }]
                }]
            }
        });
        let body = reply.to_string();
        let result = parse_get_value_reply(body.as_bytes()).unwrap();
        assert_eq!(result["ModelName"], "5690");
    }

    #[test]
    fn parse_login_reply_auth_error() {
        let reply = json!({
            "reply": {
                "uid": 0, "id": 0,
                "error": {"code": 1, "description": "AUTH_ERROR"},
                "actions": []
            }
        });
        let body = reply.to_string();
        let err = parse_login_reply(body.as_bytes()).unwrap_err();
        assert!(matches!(err, DeviceError::Auth));
    }

    #[test]
    fn parse_get_value_reply_session_error() {
        let reply = json!({
            "reply": {
                "uid": 0, "id": 1,
                "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                "actions": [{
                    "uid": 0, "id": 0,
                    "error": {"code": 2, "description": "SESSION_EXPIRED"},
                    "callbacks": []
                }]
            }
        });
        let body = reply.to_string();
        let err = parse_get_value_reply(body.as_bytes()).unwrap_err();
        assert!(matches!(err, DeviceError::Session));
    }
}
