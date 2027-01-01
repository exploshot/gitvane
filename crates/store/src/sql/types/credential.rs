use shared_errors::{Error, Result};
use text_sources::copy;

use crate::sql::types::text_newtype;

pub const CREDENTIAL_REFERENCE_SCHEME: &str = "keychain";
pub const CREDENTIAL_REFERENCE_MAX_BYTES: usize = 160;
pub const CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES: usize = 1;

const SCHEME_SEPARATOR: char = ':';
const HANDLE_EXTRA_CHARACTERS: [char; 6] = ['.', '_', '-', '@', '/', '+'];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CredentialReference(String);

impl CredentialReference {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.len() > CREDENTIAL_REFERENCE_MAX_BYTES {
            return Err(invalid(copy::OVERSIZED_REFERENCE));
        }
        let handle = match raw.split_once(SCHEME_SEPARATOR) {
            Some((scheme, handle)) if scheme == CREDENTIAL_REFERENCE_SCHEME => handle,
            _ => return Err(invalid(copy::MALFORMED_REFERENCE)),
        };
        if handle.len() < CREDENTIAL_REFERENCE_MIN_HANDLE_BYTES {
            return Err(invalid(copy::EMPTY_HANDLE));
        }
        let acceptable = handle.chars().all(|character| {
            character.is_ascii_alphanumeric() || HANDLE_EXTRA_CHARACTERS.contains(&character)
        });
        if !acceptable {
            return Err(invalid(copy::UNSUPPORTED_HANDLE_CHARACTER));
        }
        Ok(Self(raw.to_string()))
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

text_newtype!(CredentialReference);
