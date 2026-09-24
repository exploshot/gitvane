use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::Error;
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, CreateLocalPullRequestRequest,
    ListLocalPullRequestsRequest, LocalCommitOid, LocalPullRequestAdvanceOutcome,
    LocalPullRequestAdvanceRefusal, LocalPullRequestCreateOutcome, LocalPullRequestCreateRefusal,
    LocalPullRequestDiff, LocalPullRequestDiffRefusal, LocalPullRequestId,
    LocalPullRequestListOutcome, LocalPullRequestOpenOutcome, LocalPullRequestProjection,
    LocalPullRequestReadRefusal, LocalPullRequestRecord, LocalPullRequestSource,
    LocalPullRequestState, LocalRepositoryIdentity, OpenLocalPullRequestRequest,
    ReadLocalPullRequestDiffOutcome, ReadLocalPullRequestDiffRequest,
};
use tauri::{Manager, Window};

use crate::error::IpcError;
use crate::ipc::dispatch::{
    run_custom_repository_mutation, run_repository_identity_operation, GitOperationKind,
};
use gitvane_core::stack_journal::block_on;

const STORE_UNAVAILABLE: &str = "local pull request store is not registered";
const CLOCK_UNREPRESENTABLE: &str = "local pull request projection timestamp is unavailable";

trait LocalPullRequestProjectionWriter: Send + Sync {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error>;
    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error>;
    fn delete(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool, Error>;
}

impl LocalPullRequestProjectionWriter for store::SqlStore {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error> {
        block_on(self.upsert_local_pull_request_projection(projection))
    }

    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.list_local_pull_request_projections(repository_identity))
    }

    fn delete(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<bool, Error> {
        block_on(self.delete_local_pull_request_projection(repository_identity, id))
    }
}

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

fn repository_identity(path: &std::path::Path) -> Result<LocalRepositoryIdentity, Error> {
    let path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    Ok(LocalRepositoryIdentity::new(path))
}

fn source(source: LocalPullRequestSource) -> String {
    match source {
        LocalPullRequestSource::Commit { oid } => oid.as_str().to_owned(),
        LocalPullRequestSource::Branch { name } => name,
    }
}

fn local_pull_request_record(
    identity: LocalRepositoryIdentity,
    value: git_engine::LocalPullRequest,
) -> LocalPullRequestRecord {
    LocalPullRequestRecord {
        repository_identity: identity,
        id: LocalPullRequestId::new(value.id.as_str()),
        title: value.title,
        state: match value.state {
            git_engine::LocalPullRequestState::Open => LocalPullRequestState::Open,
            git_engine::LocalPullRequestState::Merged => LocalPullRequestState::Closed,
        },
        base_oid: LocalCommitOid::new(value.base_oid),
        head_oid: LocalCommitOid::new(value.head_oid),
        revision: value.revision,
        revision_oid: shared_types::LocalPullRequestRevisionOid::new(value.revision_oid),
    }
}

fn read_refusal(value: git_engine::LocalPullRequestReadRefusal) -> LocalPullRequestReadRefusal {
    match value {
        git_engine::LocalPullRequestReadRefusal::NamespaceLimit { observed_at_least, max } => {
            LocalPullRequestReadRefusal::NamespaceLimit {
                observed_at_least: observed_at_least as u64,
                max: max as u64,
            }
        }
        git_engine::LocalPullRequestReadRefusal::Corrupt(cause) => {
            LocalPullRequestReadRefusal::Corrupt { cause: format!("{cause:?}") }
        }
    }
}

fn advance_refusal(
    value: git_engine::LocalPullRequestAdvanceRefusal,
) -> LocalPullRequestAdvanceRefusal {
    match value {
        git_engine::LocalPullRequestAdvanceRefusal::Changed {
            expected_revision_oid,
            observed_revision_oid,
        } => LocalPullRequestAdvanceRefusal::Changed {
            expected_revision_oid: shared_types::LocalPullRequestRevisionOid::new(
                expected_revision_oid,
            ),
            observed_revision_oid: observed_revision_oid
                .map(shared_types::LocalPullRequestRevisionOid::new),
        },
        git_engine::LocalPullRequestAdvanceRefusal::Busy => LocalPullRequestAdvanceRefusal::Busy,
        git_engine::LocalPullRequestAdvanceRefusal::Missing => {
            LocalPullRequestAdvanceRefusal::Missing
        }
        git_engine::LocalPullRequestAdvanceRefusal::Corrupt(cause) => {
            LocalPullRequestAdvanceRefusal::Corrupt { cause: format!("{cause:?}") }
        }
        git_engine::LocalPullRequestAdvanceRefusal::RevisionExhausted => {
            LocalPullRequestAdvanceRefusal::Corrupt { cause: "revision exhausted".to_owned() }
        }
    }
}

fn publish(
    store: &dyn LocalPullRequestProjectionWriter,
    value: LocalPullRequestRecord,
) -> Result<LocalPullRequestProjection, Error> {
    let projection = store::LocalPullRequestProjectionRecord {
        record: value.clone(),
        projected_at: timestamp()?,
    };
    match store.upsert(projection) {
        Ok(()) => Ok(LocalPullRequestProjection::Current),
        Err(_) => Ok(LocalPullRequestProjection::RebuildPending {
            authoritative_revision_oid: value.revision_oid,
        }),
    }
}

fn reconcile(
    store: &dyn LocalPullRequestProjectionWriter,
    value: LocalPullRequestRecord,
) -> Result<(), Error> {
    let projection =
        store::LocalPullRequestProjectionRecord { record: value, projected_at: timestamp()? };
    store.upsert(projection)
}

fn create_local_pull_request_impl(
    path: std::path::PathBuf,
    request: CreateLocalPullRequestRequest,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestCreateOutcome, Error> {
    let identity = repository_identity(&path)?;
    let path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let engine = git_engine::CreateLocalPullRequestRequest {
        id: git_engine::LocalPullRequestId::parse(request.id.as_str())?,
        title: request.title,
        base: source(request.base),
        head: source(request.head),
    };
    match git_engine::create_local_pull_request(path, &engine)? {
        git_engine::CreateLocalPullRequestOutcome::Created(value) => {
            let record = local_pull_request_record(identity, value);
            let projection = publish(writer, record.clone())?;
            Ok(LocalPullRequestCreateOutcome::Created { record, projection })
        }
        git_engine::CreateLocalPullRequestOutcome::Refused(value) => {
            let reason = match value {
                git_engine::LocalPullRequestCreateRefusal::AlreadyExists {
                    observed_revision_oid,
                } => LocalPullRequestCreateRefusal::AlreadyExists {
                    observed_revision_oid: observed_revision_oid
                        .map(shared_types::LocalPullRequestRevisionOid::new),
                },
                git_engine::LocalPullRequestCreateRefusal::Busy => {
                    LocalPullRequestCreateRefusal::Busy
                }
            };
            Ok(LocalPullRequestCreateOutcome::Refused { reason })
        }
    }
}

fn open_local_pull_request_impl(
    path: std::path::PathBuf,
    request: OpenLocalPullRequestRequest,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestOpenOutcome, Error> {
    let identity = repository_identity(&path)?;
    let path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    match git_engine::open_local_pull_request(path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(value) => {
            let record = local_pull_request_record(identity, value);
            reconcile(writer, record.clone())?;
            Ok(LocalPullRequestOpenOutcome::Found { record })
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            writer.delete(identity, request.id)?;
            Ok(LocalPullRequestOpenOutcome::Missing)
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(value) => {
            Ok(LocalPullRequestOpenOutcome::Refused { reason: read_refusal(value) })
        }
    }
}

fn advance_local_pull_request_impl(
    path: std::path::PathBuf,
    request: AdvanceLocalPullRequestHeadRequest,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestAdvanceOutcome, Error> {
    let identity = repository_identity(&path)?;
    let path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let engine = git_engine::AdvanceLocalPullRequestHeadRequest {
        id: git_engine::LocalPullRequestId::parse(request.id.as_str())?,
        expected_revision_oid: request.expected_revision_oid.as_str().to_owned(),
        head: source(request.head),
    };
    match git_engine::advance_local_pull_request_head(path, &engine)? {
        git_engine::AdvanceLocalPullRequestHeadOutcome::Advanced(value) => {
            let record = local_pull_request_record(identity, value);
            let projection = publish(writer, record.clone())?;
            Ok(LocalPullRequestAdvanceOutcome::Advanced { record, projection })
        }
        git_engine::AdvanceLocalPullRequestHeadOutcome::Refused(value) => {
            Ok(LocalPullRequestAdvanceOutcome::Refused { reason: advance_refusal(value) })
        }
    }
}

fn list_local_pull_requests_impl(
    path: std::path::PathBuf,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestListOutcome, Error> {
    let identity = repository_identity(&path)?;
    let path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    match git_engine::list_local_pull_requests(path)? {
        git_engine::ListLocalPullRequestsOutcome::Listed(values) => {
            let records = values
                .into_iter()
                .map(|value| local_pull_request_record(identity.clone(), value))
                .collect::<Vec<_>>();
            for record in &records {
                reconcile(writer, record.clone())?;
            }
            let current = records.iter().map(|record| record.id.as_str()).collect::<BTreeSet<_>>();
            for stale in writer.list(identity.clone())? {
                if !current.contains(stale.record.id.as_str()) {
                    writer.delete(identity.clone(), stale.record.id)?;
                }
            }
            Ok(LocalPullRequestListOutcome::Listed { records })
        }
        git_engine::ListLocalPullRequestsOutcome::Refused(value) => {
            Ok(LocalPullRequestListOutcome::Refused { reason: read_refusal(value) })
        }
    }
}

fn read_local_pull_request_diff_impl(
    path: std::path::PathBuf,
    request: ReadLocalPullRequestDiffRequest,
) -> Result<ReadLocalPullRequestDiffOutcome, Error> {
    let identity = repository_identity(&path)?;
    let path = path.to_str().ok_or_else(|| Error::Validation {
        reason: "repository path is not valid UTF-8".to_owned(),
    })?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    let expected = request.expected_revision_oid;
    match git_engine::open_local_pull_request(path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            Ok(ReadLocalPullRequestDiffOutcome::Refused {
                reason: LocalPullRequestDiffRefusal::Missing,
            })
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(value) => {
            Ok(ReadLocalPullRequestDiffOutcome::Refused {
                reason: LocalPullRequestDiffRefusal::Corrupt { cause: format!("{value:?}") },
            })
        }
        git_engine::OpenLocalPullRequestOutcome::Found(value) => {
            let record = local_pull_request_record(identity, value);
            if record.revision_oid != expected {
                return Ok(ReadLocalPullRequestDiffOutcome::Refused {
                    reason: LocalPullRequestDiffRefusal::Changed {
                        expected_revision_oid: expected,
                        observed_revision_oid: Some(record.revision_oid),
                    },
                });
            }
            let files = git_engine::diff_tree_to_tree(
                path,
                record.base_oid.as_str(),
                record.head_oid.as_str(),
            )?;
            Ok(ReadLocalPullRequestDiffOutcome::Found {
                diff: LocalPullRequestDiff { record, files },
            })
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn create_local_pull_request(
    request: CreateLocalPullRequestRequest,
    window: Window,
) -> Result<LocalPullRequestCreateOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        create_local_pull_request_impl(path, request, projection_store.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn advance_local_pull_request(
    request: AdvanceLocalPullRequestHeadRequest,
    window: Window,
) -> Result<LocalPullRequestAdvanceOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_custom_repository_mutation(repo_path, move |path, checkpoint| {
        checkpoint()?;
        advance_local_pull_request_impl(path, request, projection_store.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn open_local_pull_request(
    request: OpenLocalPullRequestRequest,
    window: Window,
) -> Result<LocalPullRequestOpenOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_repository_identity_operation(repo_path, GitOperationKind::Read, move |path| {
        open_local_pull_request_impl(path, request, projection_store.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_pull_requests(
    request: ListLocalPullRequestsRequest,
    window: Window,
) -> Result<LocalPullRequestListOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_repository_identity_operation(repo_path, GitOperationKind::Read, move |path| {
        list_local_pull_requests_impl(path, projection_store.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn read_local_pull_request_diff(
    request: ReadLocalPullRequestDiffRequest,
) -> Result<ReadLocalPullRequestDiffOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    run_repository_identity_operation(repo_path, GitOperationKind::Read, move |path| {
        read_local_pull_request_diff_impl(path, request)
    })
    .await
}

#[cfg(test)]
#[path = "../tests/unit/local_pull_request_commands.rs"]
mod local_pull_request_commands_tests;
