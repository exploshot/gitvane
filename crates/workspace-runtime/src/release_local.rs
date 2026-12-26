use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::ContainedWorkerBackend;
use git_engine::{CredentialSource, GitEnvironmentPolicy};
use shared_errors::{Error, FlowRejection, ReleaseRejection, Result};
use shared_types::agent_runtime::IsolationClass;
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::local_checks::{LocalCheckDefinition, LocalCheckResult, RunLocalChecksOutcome};
use shared_types::release_flow::{
    PromoteBranchOutcome, PromoteBranchRequest, ReleaseAddress, ReleasePlanRequest, ReleasePreview,
    ReleasePushHook,
};
use shared_types::{
    FetchRequest, PushOutcome, PushRefspecRequest, TagCreateOutcome, TagCreateRequest,
};

use crate::agent_runs::resolve_repository_choice;
use crate::blocking::run_blocking;
use crate::flow_execution::FlowProgress;
use crate::flow_live::ScopedFlowCheckGate;
use crate::jobs::GitScheduler;
use crate::local_checks::{
    repository_check_guest_at, resolve_local_check_programs, run_flow_check_suite_contained,
};
use crate::mutations::{
    GuardedMutationSettings, MutationAdmission, MutationOperation, MutationResult,
    execute_guarded_mutation,
};
use crate::reads::{ReadOperation, ReadServices, execute_read};
use crate::release_host::{ReleaseCommandRequest, ReleaseFuture, ReleaseHost, ReleaseRefState};
use crate::repository_scope::RepositoryScope;
use crate::transport::{
    TransportOperation, TransportRequest, TransportResult, execute_guarded_transport,
};

const OPERATION: &str = "release_step";
const COMMAND_SHELL: &str = "sh";
const COMMAND_SHELL_FLAG: &str = "-c";
const COMMAND_NAME: &str = "release";

pub type ReleaseMicroVm = fn() -> Result<Option<Arc<dyn ContainedWorkerBackend>>>;

#[derive(Clone)]
pub struct ReleaseJobs {
    pub scope: Arc<RepositoryScope>,
    pub scheduler: Arc<GitScheduler>,
    pub gate: Arc<dyn MutationAdmission>,
    pub vault: Arc<dyn team_docs::KeyVault + Send + Sync>,
    pub data_dir: PathBuf,
}

#[derive(Clone)]
pub struct LocalReleaseHost {
    path: String,
    credentials: Arc<dyn CredentialSource>,
    store: Arc<store::SqlStore>,
    micro_vm: ReleaseMicroVm,
    jobs: ReleaseJobs,
}

impl LocalReleaseHost {
    pub fn new(
        path: String,
        credentials: Arc<dyn CredentialSource>,
        store: Arc<store::SqlStore>,
        micro_vm: ReleaseMicroVm,
        jobs: ReleaseJobs,
    ) -> Self {
        Self { path, credentials, store, micro_vm, jobs }
    }

    fn blocking<T: Send + 'static>(
        &self,
        task: impl FnOnce(Self) -> Result<T> + Send + 'static,
    ) -> ReleaseFuture<'_, T> {
        let host = self.clone();
        Box::pin(run_blocking(OPERATION, move || task(host)))
    }

    async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult> {
        execute_guarded_mutation(
            Arc::clone(&self.jobs.scope),
            &self.jobs.scheduler,
            PathBuf::from(&self.path),
            operation,
            None,
            Arc::clone(&self.jobs.gate),
            GuardedMutationSettings {
                environment: ENVIRONMENT,
                data_dir: self.jobs.data_dir.clone(),
            },
        )
        .await
    }

    async fn transport(&self, operation: TransportOperation) -> Result<TransportResult> {
        execute_guarded_transport(
            Arc::clone(&self.jobs.scope),
            &self.jobs.scheduler,
            Arc::clone(&self.credentials),
            Arc::clone(&self.jobs.vault),
            Arc::clone(&self.jobs.gate),
            TransportRequest {
                path: PathBuf::from(&self.path),
                operation,
                job: None,
                environment: ENVIRONMENT,
                data_dir: self.jobs.data_dir.clone(),
            },
        )
        .await
    }
}

const ENVIRONMENT: GitEnvironmentPolicy = GitEnvironmentPolicy::HonourCaller;

impl ReleaseHost for LocalReleaseHost {
    fn preview(&self, request: ReleasePlanRequest) -> ReleaseFuture<'_, ReleasePreview> {
        Box::pin(async move {
            let read = execute_read(
                Arc::clone(&self.jobs.scope),
                &self.jobs.scheduler,
                ReadServices::default(),
                PathBuf::from(&self.path),
                ReadOperation::ReleasePlan { request },
                None,
                ENVIRONMENT,
            )
            .await?;
            read.into_release_plan().map(|preview| *preview)
        })
    }

    fn isolation(&self) -> ReleaseFuture<'_, IsolationClass> {
        self.blocking(move |host| {
            let admission = host.jobs.scope.admit(Path::new(&host.path))?;
            resolve_repository_choice(host.store.as_ref(), admission.common())
        })
    }

    fn address(&self, remote: String, push: bool) -> ReleaseFuture<'_, ReleaseAddress> {
        self.blocking(move |host| {
            git_engine::release_address(&host.path, &remote, push, ENVIRONMENT)
        })
    }

    fn refs(&self, remote: String, names: Vec<String>) -> ReleaseFuture<'_, Vec<ReleaseRefState>> {
        self.blocking(move |host| git_engine::release_refs(&host.path, &remote, &names))
    }

    fn push_hook(&self, _remote: String) -> ReleaseFuture<'_, Option<ReleasePushHook>> {
        self.blocking(move |host| git_engine::release_push_hook(&host.path, ENVIRONMENT))
    }

    fn fetch(&self, remote: String) -> ReleaseFuture<'_, u32> {
        Box::pin(async move {
            let name = remote.clone();
            let refspecs = self
                .blocking(move |host| {
                    let refspecs =
                        git_engine::configured_fetch_refspecs(&host.path, &name, ENVIRONMENT)?;
                    if git_engine::fetch_preserves_local_branches(&refspecs)? {
                        return Ok(refspecs);
                    }
                    let reason = ReleaseRejection::UnsafeFetch { remote: name };
                    Err(Error::Release { reason })
                })
                .await?;
            let request =
                FetchRequest { remote_name: remote, refspecs, prune: false, download_tags: true };
            let outcome =
                self.transport(TransportOperation::Fetch { request }).await?.into_fetch_remote()?;
            u32::try_from(outcome.updates.len())
                .map_err(|_| Error::Flow { reason: FlowRejection::SimulationLimit })
        })
    }

    fn promote(&self, request: PromoteBranchRequest) -> ReleaseFuture<'_, PromoteBranchOutcome> {
        Box::pin(async move {
            let outcome = self.mutate(MutationOperation::PromoteBranch { request }).await?;
            outcome.into_promote_branch().map(|outcome| *outcome)
        })
    }

    fn finish_conflict(
        &self,
        session: BranchIntegrationRequest,
        worktree_path: String,
    ) -> ReleaseFuture<'_, Option<String>> {
        self.blocking(move |host| {
            if git_engine::release_conflict_open(&host.path, &session)? {
                let branch = session.target_ref;
                return Err(Error::Release {
                    reason: ReleaseRejection::ConflictOpen { branch, worktree_path },
                });
            }
            let target = git_engine::release_refs(&host.path, "", &[session.target_ref])?.pop();
            Ok(target
                .filter(|state| {
                    state.parents == [session.expected_target_oid, session.expected_source_oid]
                })
                .and_then(|state| state.local))
        })
    }

    fn tag(&self, request: TagCreateRequest) -> ReleaseFuture<'_, TagCreateOutcome> {
        Box::pin(async move {
            self.mutate(MutationOperation::CreateTag { request }).await?.into_create_tag()
        })
    }

    fn remove_tag(&self, name: String, object: String) -> ReleaseFuture<'_, ()> {
        Box::pin(async move {
            let tag = name.clone();
            let found = self.blocking(move |host| git_engine::tag_object(&host.path, &tag)).await?;
            if found != object {
                let reason = ReleaseRejection::TagExists { tag: name, object };
                return Err(Error::Release { reason });
            }
            self.mutate(MutationOperation::DeleteTag { name }).await.map(|_| ())
        })
    }

    fn push(&self, request: PushRefspecRequest) -> ReleaseFuture<'_, PushOutcome> {
        Box::pin(async move {
            self.transport(TransportOperation::PushRefspec { request }).await?.into_push_refspec()
        })
    }

    fn run_command<'a>(
        &'a self,
        request: ReleaseCommandRequest,
        progress: &'a dyn FlowProgress,
    ) -> ReleaseFuture<'a, LocalCheckResult> {
        Box::pin(async move {
            let admission = self.jobs.scope.admit(Path::new(&self.path))?;
            let micro_vm = self.micro_vm;
            let guest = repository_check_guest_at(
                &self.store,
                admission.common(),
                request.isolation,
                micro_vm,
            )?;
            let guest = guest.as_deref();
            let gate = ScopedFlowCheckGate::new(Arc::clone(&self.jobs.scope), self.path.clone());
            let checks = resolve_local_check_programs(
                vec![LocalCheckDefinition {
                    name: COMMAND_NAME.to_owned(),
                    program: COMMAND_SHELL.to_owned(),
                    args: vec![COMMAND_SHELL_FLAG.to_owned(), request.command],
                    timeout_secs: request.timeout_secs,
                }],
                guest,
            );
            let outcome = run_flow_check_suite_contained(
                &self.path,
                COMMAND_NAME,
                &request.commit,
                checks,
                guest,
                progress,
                Some(&gate),
            )
            .await?;
            match outcome {
                RunLocalChecksOutcome::Started { run } => run
                    .checks
                    .into_iter()
                    .next()
                    .ok_or(Error::Release { reason: ReleaseRejection::CommandFailed {} }),
                RunLocalChecksOutcome::Refused { reason } => Err(Error::Validation {
                    reason: format!("the command cannot run here: {reason:?}"),
                }),
            }
        })
    }
}
