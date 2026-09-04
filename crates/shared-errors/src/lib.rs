use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("repository {operation} failed: {detail}")]
    Repo { operation: &'static str, path: Option<PathBuf>, detail: String },

    #[error("git operation '{operation}' failed: {detail}")]
    Git { operation: &'static str, detail: String },

    #[error("diff parse failed: {detail}")]
    Diff { detail: String },

    #[error("staging operation '{operation}' failed: {detail}")]
    Staging { operation: &'static str, detail: String },

    #[error("rebase step '{step}' failed: {detail}")]
    Rebase { step: String, detail: String },

    #[error("conflict resolution failed for {path}: {detail}")]
    Conflict { path: PathBuf, detail: String },

    #[error("worktree operation '{operation}' failed: {detail}")]
    Worktree { operation: &'static str, detail: String },

    #[error("store operation '{operation}' on table '{table}' failed: {detail}")]
    Store { operation: &'static str, table: String, detail: String },

    #[error("on-disk schema mismatch: found version {version_found}, expected {version_expected}")]
    Migration { version_found: u32, version_expected: u32 },

    #[error("provider '{provider}' request failed: {detail}")]
    Provider { provider: String, detail: String },

    #[error("agent '{agent}' failed during {operation}: {detail}")]
    Agent { agent: String, operation: &'static str, detail: String },

    #[error("IPC boundary error: {detail}")]
    Ipc { detail: String },

    #[error("validation rejected input: {reason}")]
    Validation { reason: String },
}

pub type Result<T> = core::result::Result<T, Error>;
