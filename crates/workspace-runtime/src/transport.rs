use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use crate::jujutsu_transport::{self, Prepared};
use crate::mutations::{HeldPublication, MutationAdmission};
use crate::repository_scope::{
    RepositoryAdmission, RepositoryScope, admit_and_validate_scheduled_repository,
};
use crate::team_document_sync::{TeamDocumentSyncOutcome, TeamDocumentSyncRequest};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{
    AdvertisedRef, DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, FetchOutcome,
    FetchRequest, JobId, MissingContents, PullOutcome, PullRequest, PullStatus, PushOutcome,
    PushRequest, SubmoduleAddRequest, SubtreeAddRequest, SubtreeEntry, SubtreePullRequest,
    SubtreePushOutcome, SubtreePushRequest,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[path = "transport_wire.rs"]
mod wire;

const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";
const PEER_UNRESOLVED: &str = "team document sync has no resolved peer";
const RESULT_MISMATCH: &str = "repository transport response does not match its operation";
const SOURCE_NOT_GRANTED: &str =
    "the submodule address changed after it was checked; start the update again";
const SETTLEMENT_OPERATION: &str = "repository_mutation";
#[derive(Debug, Clone)]
pub enum TransportOperation {
    Fetch { request: FetchRequest },
    Unshallow { request: FetchRequest },
    FetchMissing { contents: MissingContents },
    UpdateSubmodule { submodule_path: String },
    AddSubmodule { request: SubmoduleAddRequest },
    Pull { request: PullRequest },
    PullWithChanges { request: PullRequest, changes: shared_types::SwitchWithChangesRequest },
    PullAbortingConflicts { request: PullRequest },
    Push { request: PushRequest },
    PushRefspec { request: shared_types::PushRefspecRequest },
    PushSubtree { request: SubtreePushRequest },
    AddSubtree { request: SubtreeAddRequest },
    PullSubtree { request: SubtreePullRequest },
    DeleteRemoteBranch { request: DeleteRemoteBranchRequest },
    RemoteTip { remote_name: String, branch_name: String },
    RemoteRefs { remote_name: String, pattern: Option<String> },
    TeamDocumentSync { request: TeamDocumentSyncRequest },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase", deny_unknown_fields)]
pub enum TransportResult {
    Fetch(FetchOutcome),
    FetchMissing(u32),
    UpdateSubmodule(()),
    AddSubmodule(()),
    Pull(PullOutcome),
    Push(PushOutcome),
    PushRefspec(PushOutcome),
    PushSubtree(SubtreePushOutcome),
    AddSubtree(SubtreeEntry),
    PullSubtree(SubtreeEntry),
    DeleteRemoteBranch(DeleteRemoteBranchOutcome),
    RemoteTip(String),
    RemoteRefs(Vec<AdvertisedRef>),
    TeamDocumentSync(TeamDocumentSyncOutcome),
}
impl shared_types::remote_protocol::RpcOperation for TransportOperation {
    fn method(&self) -> shared_types::remote_protocol::RpcMethod {
        shared_types::remote_protocol::RpcMethod::RepositoryTransport
    }
}
impl TransportOperation {
    pub fn keeps_jujutsu_state(&self) -> Result<bool, Error> {
        Ok(match self {
            Self::Fetch { request } | Self::Unshallow { request } => {
                engine_git::fetch_preserves_local_branches(&request.refspecs)?
            }
            Self::FetchMissing { .. }
            | Self::Push { .. }
            | Self::PushRefspec { .. }
            | Self::DeleteRemoteBranch { .. }
            | Self::RemoteTip { .. }
            | Self::RemoteRefs { .. }
            | Self::TeamDocumentSync { .. } => true,
            Self::UpdateSubmodule { .. }
            | Self::AddSubmodule { .. }
            | Self::Pull { .. }
            | Self::PullWithChanges { .. }
            | Self::PullAbortingConflicts { .. }
            | Self::PushSubtree { .. }
            | Self::AddSubtree { .. }
            | Self::PullSubtree { .. } => false,
        })
    }

    pub fn command_name(&self) -> &'static str {
        match self {
            Self::Fetch { .. } => "fetch_remote",
            Self::Unshallow { .. } => "unshallow_remote",
            Self::FetchMissing { .. } => "fetch_missing_contents",
            Self::UpdateSubmodule { .. } => "update_submodule_to_recorded_commit",
            Self::AddSubmodule { .. } => "add_submodule",
            Self::Pull { .. } => "pull_pausing_conflicts",
            Self::PullWithChanges { .. } => "pull_with_changes",
            Self::PullAbortingConflicts { .. } => "pull_branch",
            Self::Push { .. } => "push_branch",
            Self::PushRefspec { .. } => "push_refspec",
            Self::PushSubtree { .. } => "push_subtree",
            Self::AddSubtree { .. } => "add_subtree",
            Self::PullSubtree { .. } => "pull_subtree",
            Self::DeleteRemoteBranch { .. } => "delete_remote_branch",
            Self::RemoteTip { .. } => "remote_tip",
            Self::RemoteRefs { .. } => "remote_refs",
            Self::TeamDocumentSync { .. } => "team_document_sync",
        }
    }
}
impl TransportResult {
    crate::result_accessors::result_accessors!(RESULT_MISMATCH;
        into_fetch_remote => Fetch: FetchOutcome,
        into_fetch_missing => FetchMissing: u32,
        into_update_submodule => UpdateSubmodule: (),
        into_add_submodule => AddSubmodule: (),
        into_pull_branch => Pull: PullOutcome,
        into_delete_remote_branch => DeleteRemoteBranch: DeleteRemoteBranchOutcome,
        into_push_branch => Push: PushOutcome,
        into_push_refspec => PushRefspec: PushOutcome,
        into_push_subtree => PushSubtree: SubtreePushOutcome,
        into_add_subtree => AddSubtree: SubtreeEntry,
        into_pull_subtree => PullSubtree: SubtreeEntry,
        into_remote_tip => RemoteTip: String,
        into_remote_refs => RemoteRefs: Vec<AdvertisedRef>,
        into_team_document_sync => TeamDocumentSync: TeamDocumentSyncOutcome,
    );
    pub fn matches(&self, operation: &TransportOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Fetch(_), TransportOperation::Fetch { .. })
                | (Self::Fetch(_), TransportOperation::Unshallow { .. })
                | (Self::FetchMissing(_), TransportOperation::FetchMissing { .. })
                | (Self::UpdateSubmodule(_), TransportOperation::UpdateSubmodule { .. })
                | (Self::AddSubmodule(_), TransportOperation::AddSubmodule { .. })
                | (Self::Pull(_), TransportOperation::Pull { .. })
                | (Self::Pull(_), TransportOperation::PullAbortingConflicts { .. })
                | (Self::Pull(_), TransportOperation::PullWithChanges { .. })
                | (Self::Push(_), TransportOperation::Push { .. })
                | (Self::PushRefspec(_), TransportOperation::PushRefspec { .. })
                | (Self::PushSubtree(_), TransportOperation::PushSubtree { .. })
                | (Self::AddSubtree(_), TransportOperation::AddSubtree { .. })
                | (Self::PullSubtree(_), TransportOperation::PullSubtree { .. })
                | (Self::DeleteRemoteBranch(_), TransportOperation::DeleteRemoteBranch { .. })
                | (Self::RemoteTip(_), TransportOperation::RemoteTip { .. })
                | (Self::RemoteRefs(_), TransportOperation::RemoteRefs { .. })
                | (Self::TeamDocumentSync(_), TransportOperation::TeamDocumentSync { .. })
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmoduleSource {
    Granted(String),
    NetworkOnly,
}

pub struct TransportRequest {
    pub path: PathBuf,
    pub operation: TransportOperation,
    pub job: Option<JobId>,
    pub environment: engine_git::GitEnvironmentPolicy,
    pub data_dir: PathBuf,
}

pub async fn execute_guarded_transport(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    credentials: Arc<dyn engine_git::CredentialSource>,
    vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
    gate: Arc<dyn MutationAdmission>,
    request: TransportRequest,
) -> Result<TransportResult, Error> {
    let TransportRequest { path, operation, job, environment, data_dir } = request;
    let admission =
        admit_and_validate_scheduled_repository(Arc::clone(&scope), scheduler, &path).await?;
    execute_admitted_guarded_transport(
        TransportAuthority::new(scope, admission, credentials, vault, data_dir),
        scheduler,
        operation,
        job,
        gate,
        environment,
        |_| Ok(()),
    )
    .await
}

pub struct TransportAuthority {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    publication_admission: Arc<RepositoryAdmission>,
    credentials: Arc<dyn engine_git::CredentialSource>,
    vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
    data_dir: PathBuf,
    process_limit: Option<std::time::Duration>,
    submodule_source: Option<SubmoduleSource>,
}
impl TransportAuthority {
    pub fn new(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        credentials: Arc<dyn engine_git::CredentialSource>,
        vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            publication_admission: Arc::clone(&admission),
            scope,
            admission,
            credentials,
            vault,
            data_dir,
            process_limit: None,
            submodule_source: None,
        }
    }
    pub fn with_process_limit(mut self, limit: Option<std::time::Duration>) -> Self {
        self.process_limit = limit;
        self
    }
    pub fn with_submodule_source(mut self, source: Option<SubmoduleSource>) -> Self {
        self.submodule_source = source;
        self
    }
    pub fn with_publication_admission(mut self, admission: Arc<RepositoryAdmission>) -> Self {
        self.publication_admission = admission;
        self
    }
}

pub async fn execute_admitted_guarded_transport<F>(
    authority: TransportAuthority,
    scheduler: &GitScheduler,
    operation: TransportOperation,
    job: Option<JobId>,
    gate: Arc<dyn MutationAdmission>,
    environment: engine_git::GitEnvironmentPolicy,
    external_checkpoint: F,
) -> Result<TransportResult, Error>
where
    F: Fn(engine_git::TransportCheckpointPhase) -> Result<(), Error> + Send + Sync + 'static,
{
    wire::validate(&operation)?;
    let job = Some(match job {
        Some(job) => job,
        None => crate::jobs::mutation_submission_job(crate::jobs::named_job_for_request(
            operation.command_name(),
            authority.admission.common(),
            &operation,
        )?)?,
    });
    let TransportAuthority {
        scope,
        admission,
        publication_admission,
        credentials,
        vault,
        data_dir,
        process_limit,
        submodule_source,
    } = authority;
    let team_peer = match &operation {
        TransportOperation::TeamDocumentSync { request } => Some(TeamPeer {
            peer: crate::team_document_sync::team_document_peer(
                &admission,
                &request.document,
                &data_dir,
            )
            .await?,
            common: crate::team_document_sync::repository_key(&admission)?,
        }),
        _ => None,
    };
    let common = admission.common().to_path_buf();
    let kind = if credentials.unattended() {
        GitOperationKind::AutomaticFetch
    } else {
        GitOperationKind::BackgroundTransportMutation
    };
    let jobs = scheduler.clone();
    scheduler
        .run(kind, Some(common), job, move |context| {
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            let unattended = credentials.unattended();
            if unattended {
                gate.try_acquire(Arc::clone(&publication_admission))?.release()?;
            }
            let fetch_publication = std::cell::RefCell::new(None);
            external_checkpoint(engine_git::TransportCheckpointPhase::BeforeDispatch)?;
            let prepared = engine_git::with_process_limit(process_limit, || {
                jujutsu_transport::prepared(
                    &admission,
                    operation,
                    environment,
                    credentials.as_ref(),
                    LazyPublication::new(gate.as_ref(), Arc::clone(&publication_admission))
                        .try_only(unattended),
                    &|phase| {
                        scope.validate_repository_admission(&admission)?;
                        context.checkpoint()?;
                        external_checkpoint(phase)
                    },
                )
            })?;
            let (operation, exchange) = match prepared {
                Prepared::Answered(result) => return Ok(result),
                Prepared::Dispatched(operation, exchange) => (operation, exchange),
            };
            let path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
            let publication = LazyPublication::new(gate.as_ref(), publication_admission)
                .for_transport(&operation)
                .try_only(unattended);
            let pending = std::cell::RefCell::new(None);
            let undo_scope_attempted = std::cell::Cell::new(false);
            let checkpoint = |phase| {
                scope.validate_repository_admission(&admission)?;
                context.checkpoint()?;
                let mut publishing = fetch_publication.borrow_mut();
                if unattended
                    && phase != engine_git::TransportCheckpointPhase::BeforeDispatch
                    && publishing.is_none()
                {
                    *publishing = Some(jobs.begin_fetch_publication(&context)?);
                }
                publication.enter_for(phase)?;
                external_checkpoint(phase)?;
                publication.checkpoint()?;
                if phase == engine_git::TransportCheckpointPhase::FetchBeforeTipUpdate
                    && !undo_scope_attempted.replace(true)
                    && let Some(scope) =
                        crate::undo::transport_undo_scope(path, &operation, environment)
                {
                    *pending.borrow_mut() = crate::undo::begin(path, scope, environment);
                }
                Ok(())
            };
            let dispatched = engine_git::with_process_limit(process_limit, || {
                engine_git::with_repository_binding(
                    admission.canonical(),
                    admission.metadata(),
                    || {
                        let dispatched =
                            crate::jujutsu::with_own_head(admission.canonical(), || {
                                dispatch_transport(
                                    path,
                                    operation.clone(),
                                    credentials.as_ref(),
                                    &context,
                                    environment,
                                    DispatchScope {
                                        data_dir: &data_dir,
                                        team_peer,
                                        vault: vault.as_ref(),
                                        submodule_source: submodule_source.as_ref(),
                                    },
                                    &checkpoint,
                                )
                            });
                        if let Some(pending) = pending.take() {
                            crate::undo::finish(path, pending, environment);
                        }
                        dispatched.and_then(|result| {
                            exchange.settled(admission.canonical(), result, &checkpoint)
                        })
                    },
                )
            });
            match (dispatched, publication.finish()) {
                (Ok(result), Ok(())) => Ok(result),
                (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
                (Err(primary), Err(cleanup)) => Err(Error::LeaseSettlement {
                    operation: SETTLEMENT_OPERATION,
                    primary: Box::new(primary),
                    cleanup: Box::new(cleanup),
                }),
            }
        })
        .await
}

pub(crate) struct LazyPublication<'a> {
    gate: &'a dyn MutationAdmission,
    admission: Arc<RepositoryAdmission>,
    held: std::cell::RefCell<Option<Box<dyn HeldPublication>>>,
    transport: Option<&'a TransportOperation>,
    try_only: bool,
}
impl<'a> LazyPublication<'a> {
    pub(crate) fn new(
        gate: &'a dyn MutationAdmission,
        admission: Arc<RepositoryAdmission>,
    ) -> Self {
        Self {
            gate,
            admission,
            held: std::cell::RefCell::new(None),
            transport: None,
            try_only: false,
        }
    }

    fn for_transport(mut self, operation: &'a TransportOperation) -> Self {
        self.transport = Some(operation);
        self
    }

    fn try_only(mut self, try_only: bool) -> Self {
        self.try_only = try_only;
        self
    }

    pub(crate) fn enter_for(
        &self,
        phase: engine_git::TransportCheckpointPhase,
    ) -> Result<(), Error> {
        let acquiring = matches!(
            phase,
            engine_git::TransportCheckpointPhase::FetchBeforeTipUpdate
                | engine_git::TransportCheckpointPhase::FetchBeforeLocalBranchUpdate
                | engine_git::TransportCheckpointPhase::PushBeforeUpload
        );
        let mut held = self.held.borrow_mut();
        if acquiring && held.is_none() {
            let guard = if self.try_only {
                self.gate.try_acquire(Arc::clone(&self.admission))?
            } else {
                match self.transport {
                    Some(operation)
                        if phase
                            != engine_git::TransportCheckpointPhase::FetchBeforeLocalBranchUpdate =>
                    {
                        self.gate.acquire_for_transport(Arc::clone(&self.admission), operation)?
                    }
                    _ => self.gate.acquire(Arc::clone(&self.admission))?,
                }
            };
            *held = Some(guard.enter_publication()?);
        }
        Ok(())
    }

    pub(crate) fn checkpoint(&self) -> Result<(), Error> {
        match self.held.borrow().as_ref() {
            Some(held) => held.checkpoint(),
            None => Ok(()),
        }
    }

    pub(crate) fn finish(self) -> Result<(), Error> {
        match self.held.into_inner() {
            Some(held) => held.release(),
            None => Ok(()),
        }
    }
}

struct TeamPeer {
    peer: u64,
    common: String,
}

struct DispatchScope<'a> {
    data_dir: &'a Path,
    team_peer: Option<TeamPeer>,
    vault: &'a dyn team_docs::KeyVault,
    submodule_source: Option<&'a SubmoduleSource>,
}

fn granted_submodule_source<'a>(
    path: &str,
    submodule_path: &str,
    source: Option<&'a SubmoduleSource>,
) -> Result<Option<&'a str>, Error> {
    match source {
        None => Ok(None),
        Some(SubmoduleSource::Granted(folder)) => Ok(Some(folder.as_str())),
        Some(SubmoduleSource::NetworkOnly) => {
            let address = engine_git::submodule_fetch_source(path, submodule_path)?;
            if engine_git::remote_credential_identity(&address)?.is_none() {
                return Err(Error::Validation { reason: SOURCE_NOT_GRANTED.to_owned() });
            }
            Ok(None)
        }
    }
}

fn dispatch_transport(
    path: &str,
    operation: TransportOperation,
    credentials: &dyn engine_git::CredentialSource,
    context: &JobContext,
    environment: engine_git::GitEnvironmentPolicy,
    scope: DispatchScope<'_>,
    authority: &dyn Fn(engine_git::TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<TransportResult, Error> {
    let DispatchScope { data_dir, team_peer, vault, submodule_source } = scope;
    authority(engine_git::TransportCheckpointPhase::BeforeDispatch)?;
    let abort_conflicts = matches!(&operation, TransportOperation::PullAbortingConflicts { .. });
    let changes = match &operation {
        TransportOperation::PullWithChanges { changes, .. } => Some(changes.clone()),
        _ => None,
    };
    match operation {
        TransportOperation::Fetch { request } => engine_git::fetch_remote_with_checkpoint(
            path,
            &request,
            credentials,
            authority,
            environment,
        )
        .map(TransportResult::Fetch),
        TransportOperation::Unshallow { request } => {
            let cancelled = || !matches!(context.cancellation_requested(), Ok(false));
            let outcome = engine_git::unshallow_remote(
                path,
                &request,
                credentials,
                &cancelled,
                authority,
                environment,
            );
            if context.cancellation_requested()?
                && (outcome.is_err() || !engine_git::history_cut(path)?.is_empty())
            {
                return Err(context.complete_transport_cancellation()?);
            }
            outcome.map(TransportResult::Fetch)
        }
        TransportOperation::FetchMissing { contents } => {
            let cancelled = || !matches!(context.cancellation_requested(), Ok(false));
            let outcome = engine_git::fetch_missing_contents(
                path,
                &contents,
                credentials,
                &cancelled,
                environment,
            );
            if context.cancellation_requested()? && outcome.is_err() {
                return Err(context.complete_transport_cancellation()?);
            }
            outcome.map(TransportResult::FetchMissing)
        }
        TransportOperation::UpdateSubmodule { submodule_path } => {
            crate::subproject_path::validate_subproject_path(
                std::path::Path::new(path),
                std::path::Path::new(&submodule_path),
            )?;
            let granted = granted_submodule_source(path, &submodule_path, submodule_source)?;
            engine_git::update_submodule_with_credentials(
                path,
                &submodule_path,
                granted,
                credentials,
                authority,
            )
            .map(TransportResult::UpdateSubmodule)
        }
        TransportOperation::AddSubmodule { request } => {
            crate::subproject_path::validate_subproject_path(
                std::path::Path::new(path),
                std::path::Path::new(&request.path),
            )?;
            engine_git::add_submodule(
                path,
                &request,
                credentials,
                &|completed, total| context.report(completed, total),
                authority,
            )
            .map(TransportResult::AddSubmodule)
        }
        TransportOperation::DeleteRemoteBranch { request } => {
            engine_git::delete_remote_branch_with_checkpoint(
                path,
                &request,
                credentials,
                authority,
                environment,
            )
            .map(TransportResult::DeleteRemoteBranch)
        }
        TransportOperation::RemoteTip { remote_name, branch_name } => {
            engine_git::remote_tip(path, &remote_name, &branch_name, credentials, environment)
                .map(TransportResult::RemoteTip)
        }
        TransportOperation::RemoteRefs { remote_name, pattern } => engine_git::remote_refs(
            path,
            &remote_name,
            pattern.as_deref(),
            credentials,
            environment,
        )
        .map(TransportResult::RemoteRefs),
        TransportOperation::TeamDocumentSync { request } => {
            let TeamPeer { peer, common } = team_peer
                .ok_or_else(|| Error::Validation { reason: PEER_UNRESOLVED.to_owned() })?;
            crate::team_document_sync::synchronise(
                path,
                &request,
                crate::team_document_sync::LocalPeer {
                    peer_id: peer,
                    common: &common,
                    data_dir,
                    vault,
                },
                credentials,
                authority,
                environment,
            )
            .map(TransportResult::TeamDocumentSync)
        }
        TransportOperation::Push { request } => engine_git::push_branch_with_progress(
            path,
            &request,
            credentials,
            authority,
            &|completed, total| context.report(completed, total),
            environment,
        )
        .map(TransportResult::Push),
        TransportOperation::PushRefspec { request } => engine_git::push_refspec_with_progress(
            path,
            &request,
            credentials,
            authority,
            &|completed, total| context.report(completed, total),
            environment,
        )
        .map(TransportResult::PushRefspec),
        TransportOperation::PushSubtree { request } => engine_git::push_subtree_with_remote(
            path,
            &request,
            credentials,
            environment,
            authority,
        )
        .map(TransportResult::PushSubtree),
        TransportOperation::AddSubtree { request } => {
            authority(engine_git::TransportCheckpointPhase::FetchBeforeLocalBranchUpdate)?;
            engine_git::add_subtree_with_remote(path, &request, credentials, environment, &|| {
                authority(engine_git::TransportCheckpointPhase::BeforeDispatch)
            })
            .map(TransportResult::AddSubtree)
        }
        TransportOperation::PullSubtree { request } => {
            authority(engine_git::TransportCheckpointPhase::FetchBeforeLocalBranchUpdate)?;
            engine_git::pull_subtree_with_remote(path, &request, credentials, environment, &|| {
                authority(engine_git::TransportCheckpointPhase::BeforeDispatch)
            })
            .map(TransportResult::PullSubtree)
        }
        TransportOperation::Pull { request }
        | TransportOperation::PullAbortingConflicts { request }
        | TransportOperation::PullWithChanges { request, .. } => {
            let failure = std::cell::RefCell::new(None);
            let cancelled = || {
                if failure.borrow().is_some() {
                    return true;
                }
                match authority(engine_git::TransportCheckpointPhase::BeforeDispatch)
                    .and_then(|()| context.cancellation_requested())
                {
                    Ok(requested) => requested,
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        true
                    }
                }
            };
            let result = if let Some(changes) = changes {
                engine_git::pull_branch_with_changes(
                    path,
                    (&request, &changes),
                    credentials,
                    &cancelled,
                    authority,
                    environment,
                    crate::repository_settings::policy_at(data_dir, path)?,
                )
            } else if abort_conflicts {
                engine_git::pull_branch_aborting_conflicts_with_checkpoint(
                    path,
                    &request,
                    credentials,
                    &cancelled,
                    authority,
                    environment,
                    crate::repository_settings::policy_at(data_dir, path)?,
                )
            } else {
                engine_git::pull_branch_with_checkpoint(
                    path,
                    &request,
                    credentials,
                    &cancelled,
                    authority,
                    environment,
                    crate::repository_settings::policy_at(data_dir, path)?,
                )
            };
            if let Some(error) = failure.into_inner() {
                return Err(error);
            }
            let outcome = result?;
            if outcome.status == PullStatus::Cancelled {
                context.complete_transport_cancellation()?;
            }
            Ok(TransportResult::Pull(outcome))
        }
    }
}
