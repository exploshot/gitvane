use std::collections::{BTreeMap, BTreeSet};

use shared_errors::Error;
use shared_types::{
    AdvanceLocalPullRequestHeadRequest, CreateLocalPullRequestRequest, JobId,
    ListLocalPullRequestsRequest, LocalCommitOid, LocalPullRequestAdvanceOutcome,
    LocalPullRequestCreateOutcome, LocalPullRequestCreateRefusal, LocalPullRequestId,
    LocalPullRequestListOutcome, LocalPullRequestOpenOutcome, LocalPullRequestProjection,
    LocalPullRequestReadRefusal, LocalPullRequestRecord, LocalPullRequestSource,
    LocalPullRequestState, LocalRepositoryIdentity, OpenLocalPullRequestRequest,
    ReadLocalPullRequestDiffOutcome, ReadLocalPullRequestDiffRequest,
};
use tauri::Window;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_custom_repository_mutation, run_repository_workdir_job_operation,
    run_repository_workdir_operation,
};
use crate::local_command_support::{
    CLOCK_UNREPRESENTABLE, repository_identity, store, unix_timestamp_secs,
};
use gitvane_core::stack_journal::block_on;

trait LocalPullRequestProjectionWriter: Send + Sync {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error>;
    fn upsert_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
        expected: Option<store::LocalPullRequestProjectionRecord>,
    ) -> Result<bool, Error>;
    fn get(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<store::LocalPullRequestProjectionRecord>, Error>;
    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error>;
    fn delete_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
    ) -> Result<bool, Error>;
}

impl LocalPullRequestProjectionWriter for store::SqlStore {
    fn upsert(&self, projection: store::LocalPullRequestProjectionRecord) -> Result<(), Error> {
        block_on(self.upsert_local_pull_request_projection(projection))
    }

    fn upsert_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
        expected: Option<store::LocalPullRequestProjectionRecord>,
    ) -> Result<bool, Error> {
        block_on(self.upsert_local_pull_request_projection_if_unchanged(projection, expected))
    }

    fn get(
        &self,
        repository_identity: LocalRepositoryIdentity,
        id: LocalPullRequestId,
    ) -> Result<Option<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.get_local_pull_request_projection(repository_identity, id))
    }

    fn list(
        &self,
        repository_identity: LocalRepositoryIdentity,
    ) -> Result<Vec<store::LocalPullRequestProjectionRecord>, Error> {
        block_on(self.list_local_pull_request_projections(repository_identity))
    }

    fn delete_if_unchanged(
        &self,
        projection: store::LocalPullRequestProjectionRecord,
    ) -> Result<bool, Error> {
        block_on(self.delete_local_pull_request_projection_if_unchanged(projection))
    }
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

fn publish(
    store: &dyn LocalPullRequestProjectionWriter,
    value: LocalPullRequestRecord,
) -> Result<LocalPullRequestProjection, Error> {
    let projection = store::LocalPullRequestProjectionRecord {
        record: value.clone(),
        projected_at: unix_timestamp_secs(CLOCK_UNREPRESENTABLE)?,
        generation: None,
    };
    store.upsert(projection)?;
    Ok(LocalPullRequestProjection::Current)
}

fn reconcile(
    store: &dyn LocalPullRequestProjectionWriter,
    value: LocalPullRequestRecord,
    expected: Option<store::LocalPullRequestProjectionRecord>,
) -> Result<(), Error> {
    let projection = store::LocalPullRequestProjectionRecord {
        record: value,
        projected_at: unix_timestamp_secs(CLOCK_UNREPRESENTABLE)?,
        generation: None,
    };
    store.upsert_if_unchanged(projection, expected)?;
    Ok(())
}

fn create_local_pull_request_impl(
    path: std::path::PathBuf,
    request: CreateLocalPullRequestRequest,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestCreateOutcome, Error> {
    let (path, identity) = repository_identity(&path)?;
    let engine = git_engine::CreateLocalPullRequestRequest {
        id: git_engine::LocalPullRequestId::parse(request.id.as_str())?,
        title: request.title,
        base: source(request.base),
        head: source(request.head),
    };
    match git_engine::create_local_pull_request(
        path,
        &engine,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )? {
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

fn advance_local_pull_request_impl(
    path: std::path::PathBuf,
    request: AdvanceLocalPullRequestHeadRequest,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestAdvanceOutcome, Error> {
    block_on(workspace_runtime::local_review_quality::advance_with_publish(
        &path,
        request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |record| async { publish(writer, record) },
    ))
}

fn open_local_pull_request_impl(
    path: std::path::PathBuf,
    request: OpenLocalPullRequestRequest,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestOpenOutcome, Error> {
    let (path, identity) = repository_identity(&path)?;
    let id = git_engine::LocalPullRequestId::parse(request.id.as_str())?;
    let projected_before_open = writer.get(identity.clone(), request.id.clone())?;
    match git_engine::open_local_pull_request(path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(value) => {
            let record = local_pull_request_record(identity, value);
            reconcile(writer, record.clone(), projected_before_open)?;
            Ok(LocalPullRequestOpenOutcome::Found { record })
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => {
            if let Some(stale) = projected_before_open {
                writer.delete_if_unchanged(stale)?;
            }
            Ok(LocalPullRequestOpenOutcome::Missing)
        }
        git_engine::OpenLocalPullRequestOutcome::Refused(value) => {
            Ok(LocalPullRequestOpenOutcome::Refused { reason: read_refusal(value) })
        }
    }
}

fn list_local_pull_requests_impl(
    path: std::path::PathBuf,
    writer: &dyn LocalPullRequestProjectionWriter,
) -> Result<LocalPullRequestListOutcome, Error> {
    let (path, identity) = repository_identity(&path)?;
    let projected_before_listing = writer.list(identity.clone())?;
    let projected_by_id = projected_before_listing
        .iter()
        .map(|projection| (projection.record.id.as_str(), projection))
        .collect::<BTreeMap<_, _>>();
    match git_engine::list_local_pull_requests(path)? {
        git_engine::ListLocalPullRequestsOutcome::Listed(values) => {
            let records = values
                .into_iter()
                .map(|value| local_pull_request_record(identity.clone(), value))
                .collect::<Vec<_>>();
            for record in &records {
                let expected = projected_by_id.get(record.id.as_str()).copied().cloned();
                reconcile(writer, record.clone(), expected)?;
            }
            let current = records.iter().map(|record| record.id.as_str()).collect::<BTreeSet<_>>();
            for stale in projected_before_listing {
                if !current.contains(stale.record.id.as_str()) {
                    writer.delete_if_unchanged(stale)?;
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
    workspace_runtime::local_review_quality::diff(&path, request)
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
    job: JobId,
    window: Window,
) -> Result<LocalPullRequestOpenOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_repository_workdir_job_operation(
        repo_path,
        GitOperationKind::Read,
        Some(job),
        move |path| open_local_pull_request_impl(path, request, projection_store.as_ref()),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_local_pull_requests(
    request: ListLocalPullRequestsRequest,
    job: JobId,
    window: Window,
) -> Result<LocalPullRequestListOutcome, IpcError> {
    let projection_store = store(&window)?;
    let repo_path = request.repository_path.clone();
    run_repository_workdir_job_operation(
        repo_path,
        GitOperationKind::Read,
        Some(job),
        move |path| list_local_pull_requests_impl(path, projection_store.as_ref()),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn read_local_pull_request_diff(
    request: ReadLocalPullRequestDiffRequest,
) -> Result<ReadLocalPullRequestDiffOutcome, IpcError> {
    let repo_path = request.repository_path.clone();
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |path| {
        read_local_pull_request_diff_impl(path, request)
    })
    .await
}

#[cfg(test)]
#[path = "../tests/unit/local_pull_request_commands.rs"]
mod local_pull_request_commands_tests;
