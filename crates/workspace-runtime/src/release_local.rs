use std::sync::Arc;

use git_engine::{CredentialSource, GitEnvironmentPolicy};
use shared_errors::{Error, FlowRejection, ReleaseRejection, Result};
use shared_types::agent_runtime::IsolationClass;
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::local_checks::{LocalCheckDefinition, LocalCheckResult, RunLocalChecksOutcome};
use shared_types::release_flow::{
    PromoteBranchOutcome, PromoteBranchRequest, ReleasePlanRequest, ReleasePreview, ReleasePushHook,
};
use shared_types::{
    FetchRequest, PushOutcome, PushRefspecRequest, TagCreateOutcome, TagCreateRequest,
};

use crate::blocking::run_blocking;
use crate::flow_execution::FlowProgress;
use crate::local_checks::{
    LocalCheckGuest, resolve_local_check_programs, run_flow_check_suite_contained,
};
use crate::release_host::{ReleaseCommandRequest, ReleaseFuture, ReleaseHost, ReleaseRefState};

const OPERATION: &str = "release_step";
const COMMAND_SHELL: &str = "sh";
const COMMAND_SHELL_FLAG: &str = "-c";
const COMMAND_NAME: &str = "release";

#[derive(Clone)]
pub struct LocalReleaseHost {
    path: String,
    credentials: Arc<dyn CredentialSource>,
    guest: Option<Arc<dyn LocalCheckGuest>>,
}

impl LocalReleaseHost {
    pub fn new(
        path: String,
        credentials: Arc<dyn CredentialSource>,
        guest: Option<Arc<dyn LocalCheckGuest>>,
    ) -> Self {
        Self { path, credentials, guest }
    }

    fn blocking<'a, T: Send + 'static>(
        &'a self,
        task: impl FnOnce(Self) -> Result<T> + Send + 'static,
    ) -> ReleaseFuture<'a, T> {
        let host = self.clone();
        Box::pin(run_blocking(OPERATION, move || task(host)))
    }
}

const ENVIRONMENT: GitEnvironmentPolicy = GitEnvironmentPolicy::HonourCaller;

impl ReleaseHost for LocalReleaseHost {
    fn preview(&self, request: ReleasePlanRequest) -> ReleaseFuture<'_, ReleasePreview> {
        self.blocking(move |host| git_engine::release_preview(&host.path, &request, ENVIRONMENT))
    }

    fn refs(&self, remote: String, names: Vec<String>) -> ReleaseFuture<'_, Vec<ReleaseRefState>> {
        self.blocking(move |host| git_engine::release_refs(&host.path, &remote, &names))
    }

    fn push_hook(&self, _remote: String) -> ReleaseFuture<'_, Option<ReleasePushHook>> {
        self.blocking(move |host| git_engine::release_push_hook(&host.path, ENVIRONMENT))
    }

    fn fetch(&self, remote: String) -> ReleaseFuture<'_, u32> {
        self.blocking(move |host| {
            let refspecs = git_engine::configured_fetch_refspecs(&host.path, &remote, ENVIRONMENT)?;
            if !git_engine::fetch_preserves_local_branches(&refspecs)? {
                return Err(Error::Release { reason: ReleaseRejection::UnsafeFetch { remote } });
            }
            let request = FetchRequest {
                remote_name: remote,
                refspecs: Vec::new(),
                prune: false,
                download_tags: true,
            };
            let outcome = git_engine::fetch_remote(
                &host.path,
                &request,
                host.credentials.as_ref(),
                ENVIRONMENT,
            )?;
            u32::try_from(outcome.updates.len())
                .map_err(|_| Error::Flow { reason: FlowRejection::SimulationLimit })
        })
    }

    fn promote(&self, request: PromoteBranchRequest) -> ReleaseFuture<'_, PromoteBranchOutcome> {
        self.blocking(move |host| git_engine::promote_branch(&host.path, &request, ENVIRONMENT))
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
        self.blocking(move |host| git_engine::create_tag(&host.path, &request, ENVIRONMENT))
    }

    fn remove_tag(&self, name: String, object: String) -> ReleaseFuture<'_, ()> {
        self.blocking(move |host| {
            if git_engine::tag_object(&host.path, &name)? != object {
                return Err(Error::Release {
                    reason: ReleaseRejection::TagExists { tag: name, object },
                });
            }
            git_engine::delete_tag(&host.path, &name, ENVIRONMENT).map(|_| ())
        })
    }

    fn push(&self, request: PushRefspecRequest) -> ReleaseFuture<'_, PushOutcome> {
        self.blocking(move |host| {
            git_engine::push_refspec_with_checkpoint(
                &host.path,
                &request,
                host.credentials.as_ref(),
                &|_| Ok(()),
                ENVIRONMENT,
            )
        })
    }

    fn run_command<'a>(
        &'a self,
        request: ReleaseCommandRequest,
        progress: &'a dyn FlowProgress,
    ) -> ReleaseFuture<'a, LocalCheckResult> {
        Box::pin(async move {
            if request.isolation != IsolationClass::MicroVm {
                return Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere });
            }
            let guest = self.guest.as_deref();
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
                None,
            )
            .await?;
            match outcome {
                RunLocalChecksOutcome::Started { run } => run
                    .checks
                    .into_iter()
                    .next()
                    .ok_or(Error::Release { reason: ReleaseRejection::CommandFailed }),
                RunLocalChecksOutcome::Refused { .. } => {
                    Err(Error::Release { reason: ReleaseRejection::CommandFailed })
                }
            }
        })
    }
}
