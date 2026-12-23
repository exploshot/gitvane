use std::collections::HashSet;

use serde_json::Value;
use shared_errors::{Error, Result};

use super::secret::OAuthSecret;

pub const MAX_SCOPE_COUNT: usize = 16;
pub const MAX_SCOPE_BYTES: usize = 64;
pub const MAX_LIFETIME_SECONDS: u64 = 60 * 60 * 24 * 365;

const SCOPE_SEPARATORS: [char; 2] = [' ', ','];
const REJECTED_TOKEN: &str = "provider OAuth token response is malformed";

#[derive(Debug)]
pub struct GrantedToken {
    pub access: OAuthSecret,
    pub refresh: Option<OAuthSecret>,
    pub expires_in_seconds: Option<u64>,
    pub scopes: Vec<String>,
}

impl GrantedToken {
    pub fn parse(value: &Value) -> Result<Self> {
        let malformed = || Error::Validation { reason: REJECTED_TOKEN.to_owned() };
        let access = value.get("access_token").and_then(Value::as_str).ok_or_else(malformed)?;
        let refresh = match value.get("refresh_token") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) => Some(OAuthSecret::new(raw)?),
            Some(_) => return Err(malformed()),
        };
        let expires_in_seconds = match value.get("expires_in") {
            None | Some(Value::Null) => None,
            Some(raw) => {
                let seconds = raw.as_u64().ok_or_else(malformed)?;
                if seconds == 0 || seconds > MAX_LIFETIME_SECONDS {
                    return Err(malformed());
                }
                Some(seconds)
            }
        };
        let scopes = match value.get("scope") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::String(raw)) => parse_scopes(raw)?,
            Some(_) => return Err(malformed()),
        };
        Ok(Self { access: OAuthSecret::new(access)?, refresh, expires_in_seconds, scopes })
    }

    pub fn grants(&self, required: &[String]) -> bool {
        required.iter().all(|scope| self.scopes.iter().any(|granted| granted == scope))
    }
}

pub fn parse_scopes(raw: &str) -> Result<Vec<String>> {
    let malformed = || Error::Validation { reason: REJECTED_TOKEN.to_owned() };
    let mut scopes = Vec::new();
    let mut seen = HashSet::with_capacity(MAX_SCOPE_COUNT);
    for scope in raw.split(SCOPE_SEPARATORS).filter(|scope| !scope.is_empty()) {
        if scope.len() > MAX_SCOPE_BYTES || !scope.chars().all(|value| value.is_ascii_graphic()) {
            return Err(malformed());
        }
        if seen.insert(scope) {
            if scopes.len() == MAX_SCOPE_COUNT {
                return Err(malformed());
            }
            scopes.push(scope.to_owned());
        }
    }
    Ok(scopes)
}

pub fn provider_error_code(value: &Value) -> Option<&str> {
    value.get("error").and_then(Value::as_str)
}

pub(crate) const MAX_ERROR_CODE_BYTES: usize = 64;

pub(crate) fn sanitized(code: &str) -> String {
    code.chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .take(MAX_ERROR_CODE_BYTES)
        .collect()
}
