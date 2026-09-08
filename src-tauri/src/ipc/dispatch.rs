mod jobs;

pub use jobs::{GitScheduler, JobContext, SchedulerLimits};

use std::path::PathBuf;
use std::sync::OnceLock;

use serde::Serialize;
use shared_types::{JobCancelRequest, JobId, JobProgress};

use crate::error::IpcError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitOperationKind {
    Read,
    Refresh,
    HeavyRead,
    Mutation,
    TransportMutation,
}

fn scheduler() -> &'static GitScheduler {
    static SCHEDULER: OnceLock<GitScheduler> = OnceLock::new();
    SCHEDULER.get_or_init(GitScheduler::default)
}

pub async fn run_git_operation<T, F>(kind: GitOperationKind, operation: F) -> Result<T, IpcError>
where
    T: Serialize + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    scheduler().run(kind, None, None, move |_| operation()).await
}

async fn identity(repo_path: String) -> Result<(PathBuf, PathBuf), IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        let path = std::path::Path::new(&repo_path);
        let metadata = path.metadata().map_err(|error| shared_errors::Error::Repo {
            operation: "validate_repository_directory",
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })?;
        if !metadata.is_dir() {
            return Err(shared_errors::Error::Validation {
                reason: "repository path must identify a directory".to_string(),
            });
        }
        let canonical = path.canonicalize().map_err(|error| shared_errors::Error::Repo {
            operation: "repository_identity",
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })?;
        let canonical_text = canonical.to_str().ok_or_else(|| {
            shared_errors::Error::Validation { reason: "repository path is not UTF-8".to_string() }
        })?;
        let common = git_engine::repository_identity(canonical_text)?;
        Ok((canonical, common))
    })
    .await
}

pub async fn run_repository_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    let (worktree, identity) = identity(repo_path.clone()).await?;
    scheduler()
        .run(kind, Some(identity.clone()), None, move |_| {
            check_identity(&repo_path, &worktree, &identity)?;
            operation()
        })
        .await
}

pub async fn run_repository_job<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    job: JobId,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Send + 'static,
    F: FnOnce(JobContext) -> shared_errors::Result<T> + Send + 'static,
{
    let (worktree, identity) = identity(repo_path.clone()).await?;
    scheduler()
        .run(kind, Some(identity.clone()), Some(job), move |context| {
            check_identity(&repo_path, &worktree, &identity)?;
            operation(context)
        })
        .await
}

pub fn poll_job(job: &JobId) -> Result<JobProgress, IpcError> {
    scheduler().poll(job).map_err(IpcError::from)
}
pub fn cancel_job(request: &JobCancelRequest) -> Result<JobProgress, IpcError> {
    scheduler().cancel(request).map_err(IpcError::from)
}
pub fn shutdown_jobs() -> Result<(), IpcError> {
    scheduler().shutdown().map_err(IpcError::from)
}

fn check_identity(
    repo_path: &str,
    worktree: &std::path::Path,
    expected: &std::path::Path,
) -> shared_errors::Result<()> {
    let current = std::path::Path::new(repo_path).canonicalize().map_err(|error| {
        shared_errors::Error::Repo {
            operation: "repository_identity",
            path: Some(repo_path.into()),
            detail: error.to_string(),
        }
    })?;
    if current != worktree || git_engine::repository_identity(repo_path)? != expected {
        return Err(shared_errors::Error::Validation {
            reason: "repository identity changed while the Git operation was queued".to_string(),
        });
    }
    Ok(())
}

pub async fn shutdown_jobs_and_drain() -> Result<(), IpcError> {
    scheduler().shutdown_and_drain().await.map_err(IpcError::from)
}
