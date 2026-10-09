use shared_errors::Error;

use crate::contract::identity::ProviderKind;

pub const ACCOUNT_MISMATCH: &str =
    "the token belongs to a different account than the linked connection";

pub fn account_mismatch(kind: ProviderKind) -> Error {
    Error::Provider { provider: kind.label().to_owned(), detail: ACCOUNT_MISMATCH.to_owned() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenWriteAccess {
    Granted,
    ReadOnly,
    Unverifiable,
}

impl TokenWriteAccess {
    pub fn from_scope_verdict(grants_write: bool) -> Self {
        if grants_write { Self::Granted } else { Self::ReadOnly }
    }

    pub fn permits_write(self) -> bool {
        self == Self::Granted
    }
}
