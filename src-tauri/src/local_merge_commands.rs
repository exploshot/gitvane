use shared_errors::Error;
use shared_types::{
    LocalCheckVerdict, LocalCommitOid, LocalMergeProjection, LocalMergeRefusal, LocalPullRequestId,
    LocalPullRequestRecord, LocalPullRequestRevisionOid, LocalPullRequestState,
    LocalRepositoryIdentity, MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest,
};
use tauri::Window;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_identity_mutation, run_repository_identity_operation,
};
use crate::local_command_support::{repository_path_str, store, unix_timestamp_secs};
use gitvane_core::stack_journal::block_on;

const CLOCK_UNAVAILABLE: &str = "local merge projection timestamp is unavailable";
const MERGED_PULL_REQUEST_MISSING: &str = "merged local pull request is missing";
const MERGED_PULL_REQUEST_UNREADABLE: &str = "merged local pull request is unreadable";

enum MergeGateInputs {
    Ready { checks: LocalCheckVerdict, unresolved_threads: u64 },
    Refused(LocalMergeRefusal),
    Failed(Error),
}

enum MergeThreadCount {
    Unavailable,
    Available(usize),
}

fn unresolved_thread_count_for_merge(
    repo: &str,
    id: &LocalPullRequestId,
) -> Result<MergeThreadCount, Error> {
    let id = match git_engine::LocalPullRequestId::parse(id.as_str()) {
        Ok(id) => id,
        Err(_) => return Ok(MergeThreadCount::Unavailable),
    };
    let count = git_engine::unresolved_local_review_thread_count(repo, &id)?;
    Ok(MergeThreadCount::Available(count))
}

fn latest_local_check_verdict(
    store: &store::SqlStore,
    repo: &str,
    id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> Result<LocalCheckVerdict, LocalMergeRefusal> {
    block_on(store.latest_local_check_verdict(
        LocalRepositoryIdentity::new(repo),
        id.clone(),
        head_oid.clone(),
    ))
    .map_err(|_| LocalMergeRefusal::CheckStateUnavailable)
}

fn merge_gate_inputs(
    store: &store::SqlStore,
    worktree: &str,
    identity: &str,
    id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> MergeGateInputs {
    let unresolved_threads = match unresolved_thread_count_for_merge(worktree, id) {
        Ok(MergeThreadCount::Available(count)) => match u64::try_from(count) {
            Ok(count) => count,
            Err(_) => return MergeGateInputs::Refused(LocalMergeRefusal::ThreadStateUnavailable),
        },
        Ok(MergeThreadCount::Unavailable) => {
            return MergeGateInputs::Refused(LocalMergeRefusal::ThreadStateUnavailable);
        }
        Err(error) => return MergeGateInputs::Failed(error),
    };
    match latest_local_check_verdict(store, identity, id, head_oid) {
        Ok(checks) => MergeGateInputs::Ready { checks, unresolved_threads },
        Err(reason) => MergeGateInputs::Refused(reason),
    }
}

fn publish_merged_projection(
    store: &store::SqlStore,
    path: &std::path::Path,
    id: &LocalPullRequestId,
) -> Result<(), Error> {
    let repo = repository_path_str(path)?;
    let engine_id = git_engine::LocalPullRequestId::parse(id.as_str())?;
    let value = match git_engine::open_local_pull_request(repo, &engine_id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(value) => value,
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            return Err(Error::Validation { reason: MERGED_PULL_REQUEST_MISSING.to_owned() });
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(reason) => {
            return Err(Error::Validation {
                reason: format!("{MERGED_PULL_REQUEST_UNREADABLE}: {reason:?}"),
            });
        }
    };
    let record = LocalPullRequestRecord {
        repository_identity: LocalRepositoryIdentity::new(repo),
        id: LocalPullRequestId::new(value.id.as_str()),
        title: value.title,
        state: LocalPullRequestState::Closed,
        base_oid: LocalCommitOid::new(value.base_oid),
        head_oid: LocalCommitOid::new(value.head_oid),
        revision: value.revision,
        revision_oid: LocalPullRequestRevisionOid::new(value.revision_oid),
    };
    block_on(store.upsert_local_pull_request_projection(store::LocalPullRequestProjectionRecord {
        record,
        projected_at: unix_timestamp_secs(CLOCK_UNAVAILABLE)?,
        generation: None,
    }))
}

pub fn completed_merge(
    outcome: MergeLocalPullRequestOutcome,
    projection_result: Result<(), IpcError>,
) -> MergeLocalPullRequestOutcome {
    match outcome {
        MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch, .. } => {
            let projection = match projection_result {
                Ok(()) => LocalMergeProjection::Current,
                Err(_) => LocalMergeProjection::RebuildPending,
            };
            MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch, projection }
        }
        refused => refused,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn merge_local_pull_request(
    request: MergeLocalPullRequestRequest,
    window: Window,
) -> Result<MergeLocalPullRequestOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    let projection_id = request.id.clone();
    let gate_store = projection_store.clone();
    let outcome = run_custom_repository_identity_mutation(
        repo_path.clone(),
        move |path, common, checkpoint| {
            let repo = repository_path_str(&path)?;
            let identity = repository_path_str(&common)?;
            checkpoint()?;
            let (checks, unresolved_threads) = match merge_gate_inputs(
                gate_store.as_ref(),
                repo,
                identity,
                &request.id,
                &request.expected_head_oid,
            ) {
                MergeGateInputs::Ready { checks, unresolved_threads } => {
                    (checks, unresolved_threads)
                }
                MergeGateInputs::Refused(reason) => {
                    return Ok(MergeLocalPullRequestOutcome::Refused { reason });
                }
                MergeGateInputs::Failed(error) => return Err(error),
            };
            workspace_runtime::mutations::merge_local_pull_request_mutation(
                repo,
                request,
                checks,
                unresolved_threads,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
        },
    )
    .await?;
    if matches!(outcome, MergeLocalPullRequestOutcome::Merged { .. }) {
        let projection_result =
            run_repository_identity_operation(repo_path, GitOperationKind::Read, move |path| {
                publish_merged_projection(projection_store.as_ref(), &path, &projection_id)
            })
            .await;
        return Ok(completed_merge(outcome, projection_result));
    }
    Ok(outcome)
}
