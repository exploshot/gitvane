use diesel::deserialize::FromSqlRow;
use diesel::expression::AsExpression;
use shared_errors::{Error, Result};

use crate::sql::types::text_column;

pub const CREDENTIAL_REFERENCE_SCHEME: &str = "keychain";
pub const CREDENTIAL_REFERENCE_MAX_BYTES: usize = 160;
pub const CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES: usize = 1;

const SCHEME_SEPARATOR: char = ':';
const HANDLE_EXTRA_CHARACTERS: [char; 6] = ['.', '_', '-', '@', '/', '+'];

const MALFORMED_REFERENCE: &str =
    "credential reference must be a keychain handle of the form keychain:<handle>";
const OVERSIZED_REFERENCE: &str = "credential reference exceeds its stored budget";
const EMPTY_HANDLE: &str = "credential reference handle must not be empty";
const UNSUPPORTED_HANDLE_CHARACTER: &str =
    "credential reference handle may only contain unreserved identifier characters";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub struct CredentialReference(String);

impl CredentialReference {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.len() > CREDENTIAL_REFERENCE_MAX_BYTES {
            return Err(invalid(OVERSIZED_REFERENCE));
        }
        let handle = match raw.split_once(SCHEME_SEPARATOR) {
            Some((scheme, handle)) if scheme == CREDENTIAL_REFERENCE_SCHEME => handle,
            _ => return Err(invalid(MALFORMED_REFERENCE)),
        };
        if handle.len() < CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES {
            return Err(invalid(EMPTY_HANDLE));
        }
        let acceptable = handle.chars().all(|character| {
            character.is_ascii_alphanumeric() || HANDLE_EXTRA_CHARACTERS.contains(&character)
        });
        if !acceptable {
            return Err(invalid(UNSUPPORTED_HANDLE_CHARACTER));
        }
        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

text_column!(CredentialReference);
