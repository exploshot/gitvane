pub mod views;

use clap::{Parser, Subcommand};
use serde::Serialize;
use shared_errors::Error;
use std::{path::PathBuf, sync::Arc};
use workspace_runtime::{
    jobs::GitScheduler,
    reads::{execute_read, ReadOperation, ReadResult, ReadServices},
    repository_scope::{repository_identity_from_directory, GrantSource, RepositoryScope},
};

const ABOUT: &str = "Standalone GitVane repository operations";
const WORKTREE_ABOUT: &str = "Inspect local worktrees";
const LIST_ABOUT: &str = "List local worktrees without a GUI process";
const REPO_HELP: &str = "Repository directory; authorizes this process only";
const JSON_HELP: &str = "Emit a versioned JSON response";
const EMPTY_REPOSITORY: &str = "repository directory must not be empty";
const SCHEMA_VERSION: u32 = 1;
const CANONICALIZE_OPERATION: &str = "cli_repository_canonicalize";
const SERIALIZE_OPERATION: &str = "cli_json_serialize";

#[derive(Debug, Parser, PartialEq, Eq)]
#[command(name = "gv", version, about = ABOUT, color = clap::ColorChoice::Never)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    #[command(about = WORKTREE_ABOUT)]
    Worktree {
        #[command(subcommand)]
        command: WorktreeCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum WorktreeCommand {
    #[command(about = LIST_ABOUT)]
    List {
        #[arg(long, value_name = "DIRECTORY", help = REPO_HELP, value_parser = parse_repository)]
        repo: PathBuf,
        #[arg(long, help = JSON_HELP)]
        json: bool,
    },
}

fn parse_repository(value: &str) -> Result<PathBuf, Error> {
    if value.is_empty() {
        return Err(Error::Validation { reason: EMPTY_REPOSITORY.to_owned() });
    }
    Ok(PathBuf::from(value))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RefusalCode {
    InvalidArguments,
    RepositoryReadFailed,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Reply {
    Success { schema_version: u32, result: Box<ReadResult> },
    Failure { schema_version: u32, code: RefusalCode, message: String },
}

impl Reply {
    pub fn succeeded(&self) -> bool {
        matches!(self, Self::Success { .. })
    }

    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|error| Error::Repo {
            operation: SERIALIZE_OPERATION,
            path: None,
            detail: error.to_string(),
        })
    }
}

pub async fn worktree_list(repository: PathBuf) -> Result<ReadResult, Error> {
    let canonical = std::fs::canonicalize(&repository).map_err(|error| Error::Repo {
        operation: CANONICALIZE_OPERATION,
        path: Some(repository),
        detail: error.to_string(),
    })?;
    let identity = repository_identity_from_directory(&canonical)?;
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(identity, &canonical, GrantSource::HostConfiguration)?;
    execute_read(
        scope,
        &GitScheduler::default(),
        ReadServices::default(),
        canonical,
        ReadOperation::Worktrees {},
        None,
    )
    .await
}

pub async fn execute(repository: PathBuf) -> Reply {
    match worktree_list(repository).await {
        Ok(result) => Reply::Success { schema_version: SCHEMA_VERSION, result: Box::new(result) },
        Err(error) => refusal(RefusalCode::RepositoryReadFailed, error),
    }
}

pub fn refusal(code: RefusalCode, error: Error) -> Reply {
    Reply::Failure { schema_version: SCHEMA_VERSION, code, message: error.to_string() }
}
