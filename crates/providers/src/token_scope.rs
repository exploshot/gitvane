use shared_errors::Error;

use crate::contract::identity::ProviderKind;

pub fn account_mismatch(kind: ProviderKind) -> Error {
    Error::ProviderAccountMismatch { provider: kind.label().to_owned() }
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
