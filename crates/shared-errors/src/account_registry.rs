use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountToolKind {
    ClaudeCode,
    Codex,
    Antigravity,
}

impl std::fmt::Display for AccountToolKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccountRegistryRejection {
    #[error("account registry changed since it was read")]
    RevisionConflict,
    #[error("account {account} has a live model lease")]
    AccountInUse { account: String },
    #[error("account registry field '{field}' has an invalid concurrency cap")]
    InvalidConcurrencyCap { field: &'static str },
    #[error("account registry schema {found} is not the supported schema {expected}")]
    UnsupportedSchemaVersion { found: u16, expected: u16 },
    #[error("the spending limit of a run must be more than zero and at most {max}")]
    InvalidRunLimit { max: String },
    #[error("account registry field '{field}' is not a canonical lowercase uuid")]
    InvalidAccountId { field: &'static str },
    #[error("account registry field '{field}' is not a valid display label")]
    InvalidLabel { field: &'static str },
    #[error("account registry field '{field}' is not a valid credential reference")]
    InvalidCredentialReference { field: &'static str },
    #[error("account registry field '{field}' exceeds its byte limit")]
    ValueTooLarge { field: &'static str },
    #[error("account registry field '{field}' holds {count} entries, more than {max}")]
    TooManyEntries { field: &'static str, count: usize, max: usize },
    #[error("account registry field '{field}' repeats an entry identifier")]
    DuplicateEntry { field: &'static str },
    #[error("account registry field '{field}' names account {account} which is not registered")]
    UnknownAccount { field: &'static str, account: String },
    #[error("account registry field '{field}' names an account registered for another tool")]
    ToolMismatch { field: &'static str },
    #[error("account registry field '{field}' repeats the default account in its fallbacks")]
    DefaultAccountRepeatedInFallbacks { field: &'static str },
    #[error("account registry timestamps move backwards for account {account}")]
    TimestampsOutOfOrder { account: String },
    #[error("remote repository url uses an unsupported scheme")]
    RemoteUrlUnsupportedScheme,
    #[error("remote repository url has no host")]
    RemoteUrlMissingHost,
    #[error("remote repository url has no owner and repository path")]
    RemoteUrlMissingRepository,
    #[error("remote repository url has an unusable path segment")]
    RemoteUrlInvalidSegment,
    #[error("remote repository url exceeds its byte limit")]
    RemoteUrlTooLarge,
    #[error("account registry encodes to {encoded_bytes} bytes, more than {max}")]
    EncodedTooLarge { encoded_bytes: usize, max: usize },
    #[error("account registry could not be encoded for its size budget check")]
    EncodingUnavailable,
}
