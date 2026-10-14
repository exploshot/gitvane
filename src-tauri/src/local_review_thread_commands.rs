use shared_errors::Error;
use shared_types::{
    JobId, ListLocalReviewThreadsRequest, LocalPullRequestProjection, LocalPullRequestRevisionOid,
    LocalRepositoryIdentity, LocalReviewAuthor, LocalReviewProjectionFailure,
    LocalReviewThreadListOutcome, LocalReviewThreadListing, LocalReviewThreadMutation,
    LocalReviewThreadMutationOutcome, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest,
};
use tauri::Window;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_identity_job_operation,
};
use crate::local_command_support::{
    CLOCK_UNREPRESENTABLE, repository_identity, repository_path_str, store, unix_timestamp_secs,
};
use gitvane_core::stack_journal::block_on;

const LOCAL_REVIEW_PROJECTION_OPERATION: &str = "local_pull_request_projection";
const LOCAL_REVIEW_PROJECTION_TABLE: &str = "local_pull_request_projection";

fn author(value: LocalReviewAuthor) -> git_engine::LocalReviewAuthor {
    match value {
        LocalReviewAuthor::Human => git_engine::LocalReviewAuthor::Human,
        LocalReviewAuthor::Agent { name } => git_engine::LocalReviewAuthor::Agent { name },
    }
}

fn publish(
    projection_store: &store::SqlStore,
    identity: LocalRepositoryIdentity,
    value: &git_engine::LocalPullRequest,
) -> Result<(), Error> {
    let record = workspace_runtime::local_review_quality::record(identity, value);
    let projection = store::LocalPullRequestProjectionRecord {
        record,
        projected_at: unix_timestamp_secs(CLOCK_UNREPRESENTABLE)?,
        generation: None,
    };
    block_on(projection_store.upsert_local_pull_request_projection(projection))?;
    Ok(())
}

pub fn mutation_outcome(
    value: git_engine::LocalReviewThreadMutationOutcome,
    publish: impl FnOnce(&git_engine::LocalPullRequest) -> Result<(), Error>,
) -> LocalReviewThreadMutationOutcome {
    match value {
        git_engine::LocalReviewThreadMutationOutcome::Updated { pull_request, thread } => {
            let (projection, projection_failure) = match publish(&pull_request) {
                Ok(()) => (LocalPullRequestProjection::Current, None),
                Err(Error::Store { operation, table, detail }) => (
                    LocalPullRequestProjection::RebuildPending {
                        authoritative_revision_oid: LocalPullRequestRevisionOid::new(
                            pull_request.revision_oid.clone(),
                        ),
                    },
                    Some(LocalReviewProjectionFailure {
                        operation: operation.to_owned(),
                        table,
                        detail,
                    }),
                ),
                Err(error) => (
                    LocalPullRequestProjection::RebuildPending {
                        authoritative_revision_oid: LocalPullRequestRevisionOid::new(
                            pull_request.revision_oid.clone(),
                        ),
                    },
                    Some(LocalReviewProjectionFailure {
                        operation: LOCAL_REVIEW_PROJECTION_OPERATION.to_owned(),
                        table: LOCAL_REVIEW_PROJECTION_TABLE.to_owned(),
                        detail: error.to_string(),
                    }),
                ),
            };
            LocalReviewThreadMutationOutcome::Updated {
                result: Box::new(LocalReviewThreadMutation {
                    revision_oid: LocalPullRequestRevisionOid::new(pull_request.revision_oid),
                    thread: workspace_runtime::local_review_quality::thread(*thread),
                    projection,
                    projection_failure,
                }),
            }
        }
        git_engine::LocalReviewThreadMutationOutcome::Refused(reason) => {
            LocalReviewThreadMutationOutcome::Refused {
                reason: workspace_runtime::local_review_quality::thread_refusal(reason),
            }
        }
    }
}

fn reply_local_review_thread_impl(
    path: std::path::PathBuf,
    request: ReplyLocalReviewThreadRequest,
    projection_store: &store::SqlStore,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    let (repo_path, identity) = repository_identity(&path)?;
    let engine = git_engine::ReplyLocalReviewThreadRequest {
        id: git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        thread_id: request.thread_id,
        comment_id: request.comment_id,
        author: author(request.author),
        body: request.body,
        created_at: request.created_at,
    };
    let outcome = git_engine::reply_local_review_thread(
        repo_path,
        &engine,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )?;
    Ok(mutation_outcome(outcome, |value| publish(projection_store, identity, value)))
}

fn resolve_local_review_thread_impl(
    path: std::path::PathBuf,
    request: ResolveLocalReviewThreadRequest,
    projection_store: &store::SqlStore,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    block_on(workspace_runtime::local_review_quality::resolve_thread(
        &path,
        projection_store,
        request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    ))
}

fn list_local_review_threads_impl(
    path: std::path::PathBuf,
    request: ListLocalReviewThreadsRequest,
) -> Result<LocalReviewThreadListOutcome, Error> {
    let repo_path = repository_path_str(&path)?;
    let id = git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?;
    match git_engine::list_local_review_threads(
        repo_path,
        &id,
        request.expected_revision_oid.as_str(),
    )? {
        git_engine::ListLocalReviewThreadsOutcome::Listed { revision_oid, threads } => {
            Ok(LocalReviewThreadListOutcome::Listed {
                result: LocalReviewThreadListing {
                    revision_oid: LocalPullRequestRevisionOid::new(revision_oid),
                    threads: threads
                        .into_iter()
                        .map(workspace_runtime::local_review_quality::thread)
                        .collect(),
                },
            })
        }
        git_engine::ListLocalReviewThreadsOutcome::Refused(reason) => {
            Ok(LocalReviewThreadListOutcome::Refused {
                reason: workspace_runtime::local_review_quality::thread_refusal(reason),
            })
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn reply_local_review_thread(
    request: ReplyLocalReviewThreadRequest,
    window: Window,
) -> Result<LocalReviewThreadMutationOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        reply_local_review_thread_impl(path, request, projection_store.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_local_review_thread(
    request: ResolveLocalReviewThreadRequest,
    window: Window,
) -> Result<LocalReviewThreadMutationOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        resolve_local_review_thread_impl(path, request, projection_store.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_review_threads(
    request: ListLocalReviewThreadsRequest,
    job: JobId,
) -> Result<LocalReviewThreadListOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    run_repository_identity_job_operation(repo_path, GitOperationKind::Read, job, move |path| {
        list_local_review_threads_impl(path, request)
    })
    .await
}
