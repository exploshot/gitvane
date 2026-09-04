#![allow(dead_code)]

use serde::Serialize;
use specta::Type;

#[derive(Debug, Clone, Copy, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum IpcErrorCode {
    Repo,
    Git,
    Diff,
    Staging,
    Rebase,
    Conflict,
    Worktree,
    Store,
    Migration,
    Provider,
    Agent,
    Ipc,
    Validation,
    Unknown,
}

#[derive(Debug, Serialize, Type)]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub message: String,
}

impl From<shared_errors::Error> for IpcError {
    fn from(err: shared_errors::Error) -> Self {
        let message = err.to_string();
        let code = match err {
            shared_errors::Error::Repo { .. } => IpcErrorCode::Repo,
            shared_errors::Error::Git { .. } => IpcErrorCode::Git,
            shared_errors::Error::Diff { .. } => IpcErrorCode::Diff,
            shared_errors::Error::Staging { .. } => IpcErrorCode::Staging,
            shared_errors::Error::Rebase { .. } => IpcErrorCode::Rebase,
            shared_errors::Error::Conflict { .. } => IpcErrorCode::Conflict,
            shared_errors::Error::Worktree { .. } => IpcErrorCode::Worktree,
            shared_errors::Error::Store { .. } => IpcErrorCode::Store,
            shared_errors::Error::Migration { .. } => IpcErrorCode::Migration,
            shared_errors::Error::Provider { .. } => IpcErrorCode::Provider,
            shared_errors::Error::Agent { .. } => IpcErrorCode::Agent,
            shared_errors::Error::Ipc { .. } => IpcErrorCode::Ipc,
            shared_errors::Error::Validation { .. } => IpcErrorCode::Validation,
            _ => IpcErrorCode::Unknown,
        };
        Self { code, message }
    }
}
