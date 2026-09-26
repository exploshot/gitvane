use std::sync::Arc;

use shared_errors::Error;
use shared_types::{
    LocalCheckVerdict, LocalCommitOid, LocalMergeProjection, LocalMergeRefusal, LocalPullRequestId,
    LocalPullRequestRecord, LocalPullRequestRevisionOid, LocalPullRequestState,
    LocalRepositoryIdentity, MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest,
};
use tauri::Window;

use workspace_runtime::mutations::MutationOperation;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    run_repository_identity_operation, run_repository_mutation, GitOperationKind,
};
use crate::local_command_support::{repository_path_str, store, unix_timestamp_secs};
use gitvane_core::stack_journal::block_on;

const CLOCK_UNAVAILABLE: &str = "local merge projection timestamp is unavailable";
const MERGED_PULL_REQUEST_MISSING: &str = "merged local pull request is missing";
const MERGED_PULL_REQUEST_UNREADABLE: &str = "merged local pull request is unreadable";

#[derive(serde::Serialize)]
enum MergeGateInputs {
    Ready { checks: LocalCheckVerdict, unresolved_threads: u64 },
    Refused(LocalMergeRefusal),
}

fn unresolved_thread_count_for_merge(
    repo: &str,
    id: &LocalPullRequestId,
) -> Result<usize, LocalMergeRefusal> {
    let id = git_engine::LocalPullRequestId::parse(id.as_str())
        .map_err(|_| LocalMergeRefusal::ThreadStateUnavailable)?;
    git_engine::unresolved_local_review_thread_count(repo, &id)
        .map_err(|_| LocalMergeRefusal::ThreadStateUnavailable)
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
    repo: &str,
    id: &LocalPullRequestId,
    head_oid: &LocalCommitOid,
) -> MergeGateInputs {
    let unresolved_threads = match unresolved_thread_count_for_merge(repo, id) {
        Ok(count) => match u64::try_from(count) {
            Ok(count) => count,
            Err(_) => return MergeGateInputs::Refused(LocalMergeRefusal::ThreadStateUnavailable),
        },
        Err(reason) => return MergeGateInputs::Refused(reason),
    };
    match latest_local_check_verdict(store, repo, id, head_oid) {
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
            return Err(Error::Validation { reason: MERGED_PULL_REQUEST_MISSING.to_owned() })
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(reason) => {
            return Err(Error::Validation {
                reason: format!("{MERGED_PULL_REQUEST_UNREADABLE}: {reason:?}"),
            })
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
    }))
}

fn completed_merge(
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
    let gate_store = Arc::clone(&projection_store);
    let gate_id = request.id.clone();
    let gate_head_oid = request.expected_head_oid.clone();
    let gate =
        run_repository_identity_operation(repo_path.clone(), GitOperationKind::Read, move |path| {
            let path = repository_path_str(&path)?;
            Ok(merge_gate_inputs(gate_store.as_ref(), path, &gate_id, &gate_head_oid))
        })
        .await?;
    let (checks, unresolved_threads) = match gate {
        MergeGateInputs::Ready { checks, unresolved_threads } => (checks, unresolved_threads),
        MergeGateInputs::Refused(reason) => {
            return Ok(MergeLocalPullRequestOutcome::Refused { reason })
        }
    };
    let projection_id = request.id.clone();
    let operation =
        MutationOperation::MergeLocalPullRequest { request, checks, unresolved_threads };
    let outcome = run_repository_mutation(None, repo_path.clone(), operation, None)
        .await?
        .into_merge_local_pull_request()
        .map_err(IpcError::from)?;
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

#[cfg(test)]
#[path = "../tests/unit/local_merge_commands.rs"]
mod local_merge_commands_tests;
