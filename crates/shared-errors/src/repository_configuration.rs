#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RepositoryConfigurationRejection {
    #[error("repository configuration schema {found} is not the supported schema {expected}")]
    UnsupportedSchemaVersion { found: u16, expected: u16 },
    #[error("repository configuration field '{field}' is not a valid identifier")]
    InvalidIdentifier { field: &'static str },
    #[error("repository configuration branch pattern is not a valid ref pattern")]
    InvalidBranchPattern,
    #[error("repository configuration field '{field}' exceeds its byte limit")]
    ValueTooLarge { field: &'static str },
    #[error("repository configuration field '{field}' holds {count} entries, more than {max}")]
    TooManyEntries { field: &'static str, count: usize, max: usize },
    #[error("repository configuration field '{field}' repeats an entry identifier")]
    DuplicateEntry { field: &'static str },
    #[error("repository configuration layers repeat a scope")]
    DuplicateScope,
    #[error("repository configuration mcp policy must default to deny")]
    McpDefaultMustDeny,
    #[error("repository configuration mcp policy may not name a wildcard server or tool")]
    McpWildcardRejected,
    #[error("repository configuration field '{field}' may not hold a secret")]
    SecretValue { field: &'static str },
    #[error("repository configuration field '{field}' may not contain ${{; list variables by name")]
    VariableReference { field: &'static str },
    #[error(
        "an MCP server starts outside the repository, so '{field}' may not name a relative path \
         or a path in the repository"
    )]
    PathInRepository { field: &'static str },
    #[error("environment variable '{name}' is not set, so the MCP server cannot start")]
    UnsetVariable { name: String },
    #[error("rules and skills that are on may take {max_kib} KiB together; switch one off first")]
    AddedTextTooLarge { max_kib: usize },
    #[error("the task does not fit in {max_kib} KiB with the rules and skills; switch one off")]
    NoRoomForAddedText { max_kib: usize },
}
