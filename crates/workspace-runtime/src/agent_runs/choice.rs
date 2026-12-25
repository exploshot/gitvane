use shared_types::{RepositoryAgentChoice, RepositoryIdentity};

use crate::agent_author::planned_run_commit;
use crate::local_checks::{LocalCheckGuest, repository_check_guest};
use crate::tool_permissions::{
    ToolGroup, ToolPermissions, set_tool_permission, show_tool_permissions,
};

use super::*;

impl RunServices {
    pub fn resolve_isolation_choice(&self, common: &Path) -> Result<IsolationClass> {
        resolve_repository_choice(self.store.as_ref(), common)
    }

    pub fn resolve_isolation_choice_for_path(&self, path: &str) -> Result<IsolationClass> {
        let admission = self.scope.admit(Path::new(path))?;
        self.resolve_isolation_choice(admission.common())
    }

    pub fn check_guest(
        &self,
        path: &str,
        micro_vm: impl FnOnce() -> Result<Option<Arc<dyn agents::ContainedWorkerBackend>>>,
    ) -> Result<Option<Arc<dyn LocalCheckGuest>>> {
        let admission = self.scope.admit(Path::new(path))?;
        repository_check_guest(&self.store, admission.common(), micro_vm)
    }

    pub fn require_fork_confirmation(
        &self,
        required: IsolationClass,
        common: &Path,
        status_path: &str,
        head_commit: Option<&str>,
    ) -> Result<()> {
        if required != IsolationClass::Host {
            return Ok(());
        }
        let Some(head_commit) = head_commit else {
            return Ok(());
        };
        require_fork_confirmation(self.store.as_ref(), common, status_path, head_commit)
    }

    pub(super) fn require_fork_confirmation_for_path(
        &self,
        path: &str,
        head_commit: Option<&str>,
    ) -> Result<()> {
        let admission = self.scope.admit(Path::new(path))?;
        self.require_fork_confirmation(IsolationClass::Host, admission.common(), path, head_commit)
    }

    pub(super) fn admit_queued_commit(&self, record: &AgentRunRecord, source: &str) -> Result<()> {
        if record.run.required_isolation != IsolationClass::Host || self.worktree_changed(record) {
            return Ok(());
        }
        let commit = match record.run.worktree_path.as_deref() {
            Some(_) if record.resume_session_id.is_some() => return Ok(()),
            Some(worktree) => git_engine::get_repository_status(worktree)?.head_sha,
            None => planned_run_commit(source, record.run.kind, &record.task_ref)?,
        };
        self.require_fork_confirmation(
            IsolationClass::Host,
            Path::new(&record.run.repository_id),
            source,
            commit.as_deref(),
        )
    }

    pub(crate) fn admit_flow_commits(&self, path: &str, target_branch: &str) -> Result<()> {
        if self.resolve_isolation_choice_for_path(path)? != IsolationClass::Host {
            return Ok(());
        }
        let head = git_engine::get_repository_status(path)?.head_sha;
        self.require_fork_confirmation_for_path(path, head.as_deref())?;
        let target = git_engine::resolve_revision(path, target_branch)?;
        self.require_fork_confirmation_for_path(path, Some(&target))
    }

    pub fn repository_choice(&self, path: &str) -> Result<Option<RepositoryAgentChoice>> {
        show_repository_choice(self.store.as_ref(), self.scope.admit(Path::new(path))?.common())
    }

    pub fn set_repository_choice(&self, path: &str, choice: RepositoryAgentChoice) -> Result<()> {
        set_repository_choice(
            self.store.as_ref(),
            self.scope.admit(Path::new(path))?.common(),
            choice,
        )
    }

    pub async fn tool_permissions(&self, path: &str) -> Result<ToolPermissions> {
        let admission = self.scope.admit(Path::new(path))?;
        show_tool_permissions(self.store.as_ref(), admission.common()).await
    }

    pub fn set_tool_permission(
        &self,
        path: &str,
        group: ToolGroup,
        permission: ToolPermission,
    ) -> Result<()> {
        let admission = self.scope.admit(Path::new(path))?;
        set_tool_permission(self.store.as_ref(), admission.common(), group, permission)
    }

    pub fn confirm_fork_run(&self, path: &str, head_commit: &str) -> Result<()> {
        confirm_fork_commit(
            self.store.as_ref(),
            self.scope.admit(Path::new(path))?.common(),
            head_commit,
        )
    }
}

pub fn is_queued_waiting_for_choice(
    state: RunState,
    repository_choice: Option<RepositoryAgentChoice>,
) -> bool {
    state == RunState::Queued && repository_choice.is_none()
}

pub fn resolve_repository_choice(store: &SqlStore, common: &Path) -> Result<IsolationClass> {
    let identity = repository_identity_from_directory(common)?;
    let repository_id = repository_id(common)?;
    if let Some(isolation) = stored_isolation(store, &repository_id, &identity)? {
        return Ok(isolation);
    }
    if store.repository_has_microvm_agent_run(&repository_id)? {
        store::set_first_repository_agent_choice(
            store,
            &repository_id,
            &identity,
            RepositoryAgentChoice::InMicroVm,
            now_ms()?,
        )?;
    }
    stored_isolation(store, &repository_id, &identity)?
        .ok_or_else(|| run_error(AgentRunError::ChoiceRequired { repository_id }))
}

fn stored_isolation(
    store: &SqlStore,
    repository_id: &str,
    identity: &RepositoryIdentity,
) -> Result<Option<IsolationClass>> {
    match store::get_repository_agent_choice(store, repository_id, identity)? {
        None => Ok(None),
        Some(RepositoryAgentChoice::NotAllowed) => Err(run_error(AgentRunError::RunsNotAllowed {
            repository_id: repository_id.to_owned(),
        })),
        Some(RepositoryAgentChoice::OnThisComputer) => Ok(Some(IsolationClass::Host)),
        Some(RepositoryAgentChoice::InMicroVm) => Ok(Some(IsolationClass::MicroVm)),
    }
}

pub fn is_commit_confirmed_or_own(
    store: &SqlStore,
    common: &Path,
    status_path: &str,
    head_commit: &str,
) -> Result<bool> {
    if !git_engine::is_full_oid_hex(head_commit) {
        return Ok(false);
    }
    let repository_id = repository_id(common)?;
    let identity = repository_identity_from_directory(common)?;
    Ok(store::has_confirmed_fork_run(store, &repository_id, &identity, head_commit)?
        || git_engine::is_own_commit(status_path, head_commit)?)
}

pub fn require_fork_confirmation(
    store: &SqlStore,
    common: &Path,
    status_path: &str,
    head_commit: &str,
) -> Result<()> {
    if is_commit_confirmed_or_own(store, common, status_path, head_commit)? {
        return Ok(());
    }
    Err(run_error(AgentRunError::ForkConfirmationRequired {
        repository_id: repository_id(common)?,
        head_commit: head_commit.to_owned(),
    }))
}

pub(crate) fn admit_agent_commit(
    store: &SqlStore,
    run: &AgentRun,
    artifact: &AuthorArtifact,
) -> Result<()> {
    match artifact {
        AuthorArtifact::New { head_oid, .. } | AuthorArtifact::Revision { head_oid, .. }
            if run.required_isolation == IsolationClass::Host =>
        {
            confirm_fork_commit(store, Path::new(&run.repository_id), head_oid)
        }
        _ => Ok(()),
    }
}

const FORK_COMMIT_NOT_FULL_OID: &str = "fork commit id must be a full hexadecimal object id";

pub fn show_repository_choice(
    store: &SqlStore,
    common: &Path,
) -> Result<Option<RepositoryAgentChoice>> {
    let identity = repository_identity_from_directory(common)?;
    let repository_id = repository_id(common)?;
    store::get_repository_agent_choice(store, &repository_id, &identity)
}

pub fn set_repository_choice(
    store: &SqlStore,
    common: &Path,
    choice: RepositoryAgentChoice,
) -> Result<()> {
    let identity = repository_identity_from_directory(common)?;
    let repository_id = repository_id(common)?;
    store::set_repository_agent_choice(store, &repository_id, &identity, choice, now_ms()?)
}

pub fn confirm_fork_commit(store: &SqlStore, common: &Path, head_commit: &str) -> Result<()> {
    if !git_engine::is_full_oid_hex(head_commit) {
        return Err(Error::Validation { reason: FORK_COMMIT_NOT_FULL_OID.to_owned() });
    }
    let identity = repository_identity_from_directory(common)?;
    let repository_id = repository_id(common)?;
    store::confirm_fork_run(store, &repository_id, &identity, head_commit, now_ms()?)
}
