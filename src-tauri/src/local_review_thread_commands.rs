use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::Error;
use shared_types::{
    CreateLocalReviewThreadRequest, ListLocalReviewThreadsRequest, LocalCommitOid,
    LocalPullRequestId, LocalPullRequestProjection, LocalPullRequestRecord,
    LocalPullRequestRevisionOid, LocalPullRequestState, LocalRepositoryIdentity,
    LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewComment, LocalReviewThread,
    LocalReviewThreadListOutcome, LocalReviewThreadListing, LocalReviewThreadMutation,
    LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal, ReplyLocalReviewThreadRequest,
    ResolveLocalReviewThreadRequest,
};
use tauri::{Manager, Window};

use crate::error::IpcError;
use crate::ipc::dispatch::{
    run_custom_repository_mutation, run_repository_identity_operation, GitOperationKind,
};
use gitvane_core::stack_journal::block_on;

const STORE_UNAVAILABLE: &str = "local pull request store is not registered";
const CLOCK_UNREPRESENTABLE: &str = "local pull request projection timestamp is unavailable";

fn store(window: &Window) -> Result<Arc<store::SqlStore>, IpcError> {
    window
        .try_state::<Arc<store::SqlStore>>()
        .map(|state| Arc::clone(state.inner()))
        .ok_or_else(|| Error::Ipc { detail: STORE_UNAVAILABLE.to_owned() }.into())
}

fn timestamp() -> Result<i64, Error> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: CLOCK_UNREPRESENTABLE.to_owned() })?
        .as_secs();
    i64::try_from(seconds)
        .map_err(|_| Error::Validation { reason: CLOCK_UNREPRESENTABLE.to_owned() })
}

fn author(value: LocalReviewAuthor) -> git_engine::LocalReviewAuthor {
    match value {
        LocalReviewAuthor::Human => git_engine::LocalReviewAuthor::Human,
        LocalReviewAuthor::Agent { name } => git_engine::LocalReviewAuthor::Agent { name },
    }
}

fn dto_author(value: git_engine::LocalReviewAuthor) -> LocalReviewAuthor {
    match value {
        git_engine::LocalReviewAuthor::Human => LocalReviewAuthor::Human,
        git_engine::LocalReviewAuthor::Agent { name } => LocalReviewAuthor::Agent { name },
    }
}

fn dto_thread(value: git_engine::LocalReviewThread) -> LocalReviewThread {
    let anchor_outcome = match value.anchor_outcome {
        git_engine::LocalReviewAnchorOutcome::Kept => LocalReviewAnchorOutcome::Kept,
        git_engine::LocalReviewAnchorOutcome::Moved { previous } => {
            LocalReviewAnchorOutcome::Moved { previous }
        }
        git_engine::LocalReviewAnchorOutcome::Orphaned { reason } => {
            LocalReviewAnchorOutcome::Orphaned { reason }
        }
    };
    LocalReviewThread {
        id: value.id,
        anchor: value.anchor,
        anchor_outcome,
        comments: value
            .comments
            .into_iter()
            .map(|comment| LocalReviewComment {
                id: comment.id,
                author: dto_author(comment.author),
                body: comment.body,
                created_at: comment.created_at,
            })
            .collect(),
        resolved: value.resolved,
    }
}

fn review_thread_refusal(value: git_engine::LocalReviewThreadRefusal) -> LocalReviewThreadRefusal {
    match value {
        git_engine::LocalReviewThreadRefusal::Changed {
            expected_revision_oid,
            observed_revision_oid,
        } => LocalReviewThreadRefusal::Changed {
            expected_revision_oid: LocalPullRequestRevisionOid::new(expected_revision_oid),
            observed_revision_oid: observed_revision_oid.map(LocalPullRequestRevisionOid::new),
        },
        git_engine::LocalReviewThreadRefusal::PullRequestMissing => {
            LocalReviewThreadRefusal::PullRequestMissing
        }
        git_engine::LocalReviewThreadRefusal::PullRequestNotOpen => {
            LocalReviewThreadRefusal::PullRequestNotOpen
        }
        git_engine::LocalReviewThreadRefusal::ThreadMissing => {
            LocalReviewThreadRefusal::ThreadMissing
        }
        git_engine::LocalReviewThreadRefusal::DuplicateThread => {
            LocalReviewThreadRefusal::DuplicateThread
        }
        git_engine::LocalReviewThreadRefusal::DuplicateComment => {
            LocalReviewThreadRefusal::DuplicateComment
        }
        git_engine::LocalReviewThreadRefusal::ThreadLimit { max } => {
            LocalReviewThreadRefusal::ThreadLimit { max: max as u64 }
        }
        git_engine::LocalReviewThreadRefusal::CommentLimit { max } => {
            LocalReviewThreadRefusal::CommentLimit { max: max as u64 }
        }
        git_engine::LocalReviewThreadRefusal::BodyTooLarge { max_bytes } => {
            LocalReviewThreadRefusal::BodyTooLarge { max_bytes: max_bytes as u64 }
        }
        git_engine::LocalReviewThreadRefusal::AnchorOutsideDiff => {
            LocalReviewThreadRefusal::AnchorOutsideDiff
        }
        git_engine::LocalReviewThreadRefusal::Busy => LocalReviewThreadRefusal::Busy,
        git_engine::LocalReviewThreadRefusal::Corrupt(cause) => {
            LocalReviewThreadRefusal::Corrupt { cause: format!("{cause:?}") }
        }
    }
}

fn projection_record(
    identity: LocalRepositoryIdentity,
    value: &git_engine::LocalPullRequest,
) -> LocalPullRequestRecord {
    LocalPullRequestRecord {
        repository_identity: identity,
        id: LocalPullRequestId::new(value.id.as_str()),
        title: value.title.clone(),
        state: LocalPullRequestState::Open,
        base_oid: LocalCommitOid::new(value.base_oid.clone()),
        head_oid: LocalCommitOid::new(value.head_oid.clone()),
        revision: value.revision,
        revision_oid: LocalPullRequestRevisionOid::new(value.revision_oid.clone()),
    }
}

fn publish(
    projection_store: &store::SqlStore,
    identity: LocalRepositoryIdentity,
    value: &git_engine::LocalPullRequest,
) -> Result<LocalPullRequestProjection, Error> {
    let record = projection_record(identity, value);
    let projection = store::LocalPullRequestProjectionRecord { record, projected_at: timestamp()? };
    block_on(projection_store.upsert_local_pull_request_projection(projection))?;
    Ok(LocalPullRequestProjection::Current)
}

fn mutation_outcome(
    projection_store: &store::SqlStore,
    identity: LocalRepositoryIdentity,
    value: git_engine::LocalReviewThreadMutationOutcome,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    match value {
        git_engine::LocalReviewThreadMutationOutcome::Updated { pull_request, thread } => {
            let projection = publish(projection_store, identity, &pull_request)?;
            Ok(LocalReviewThreadMutationOutcome::Updated {
                result: Box::new(LocalReviewThreadMutation {
                    revision_oid: LocalPullRequestRevisionOid::new(pull_request.revision_oid),
                    thread: dto_thread(*thread),
                    projection,
                }),
            })
        }
        git_engine::LocalReviewThreadMutationOutcome::Refused(reason) => {
            Ok(LocalReviewThreadMutationOutcome::Refused { reason: review_thread_refusal(reason) })
        }
    }
}

fn repository_identity(path: &std::path::Path) -> Result<LocalRepositoryIdentity, Error> {
    let value = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    Ok(LocalRepositoryIdentity::new(value))
}

fn create_local_review_thread_impl(
    path: std::path::PathBuf,
    request: CreateLocalReviewThreadRequest,
    projection_store: &store::SqlStore,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    let identity = repository_identity(&path)?;
    let repo_path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let engine = git_engine::CreateLocalReviewThreadRequest {
        id: git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        thread_id: request.thread_id,
        comment_id: request.comment_id,
        author: author(request.author),
        body: request.body,
        created_at: request.created_at,
        file_path: request.file_path,
        side: request.side,
        line: request.line,
    };
    let outcome = git_engine::create_local_review_thread(repo_path, &engine)?;
    mutation_outcome(projection_store, identity, outcome)
}

fn reply_local_review_thread_impl(
    path: std::path::PathBuf,
    request: ReplyLocalReviewThreadRequest,
    projection_store: &store::SqlStore,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    let identity = repository_identity(&path)?;
    let repo_path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let engine = git_engine::ReplyLocalReviewThreadRequest {
        id: git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        thread_id: request.thread_id,
        comment_id: request.comment_id,
        author: author(request.author),
        body: request.body,
        created_at: request.created_at,
    };
    let outcome = git_engine::reply_local_review_thread(repo_path, &engine)?;
    mutation_outcome(projection_store, identity, outcome)
}

fn resolve_local_review_thread_impl(
    path: std::path::PathBuf,
    request: ResolveLocalReviewThreadRequest,
    projection_store: &store::SqlStore,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    let identity = repository_identity(&path)?;
    let repo_path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let engine = git_engine::SetLocalReviewThreadResolutionRequest {
        id: git_engine::LocalPullRequestId::parse(request.local_pull_request_id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        thread_id: request.thread_id,
        resolved: request.resolved,
    };
    let outcome = git_engine::set_local_review_thread_resolution(repo_path, &engine)?;
    mutation_outcome(projection_store, identity, outcome)
}

fn list_local_review_threads_impl(
    path: std::path::PathBuf,
    request: ListLocalReviewThreadsRequest,
) -> Result<LocalReviewThreadListOutcome, Error> {
    let repo_path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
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
                    threads: threads.into_iter().map(dto_thread).collect(),
                },
            })
        }
        git_engine::ListLocalReviewThreadsOutcome::Refused(reason) => {
            Ok(LocalReviewThreadListOutcome::Refused { reason: review_thread_refusal(reason) })
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn create_local_review_thread(
    request: CreateLocalReviewThreadRequest,
    window: Window,
) -> Result<LocalReviewThreadMutationOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        create_local_review_thread_impl(path, request, projection_store.as_ref())
    })
    .await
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
) -> Result<LocalReviewThreadListOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    run_repository_identity_operation(repo_path, GitOperationKind::Read, move |path| {
        list_local_review_threads_impl(path, request)
    })
    .await
}
