use crate::agent_run_accounts::{account_usable, unattended_key_account};
use shared_types::automatic_review::{AutomaticReviewSettings, ReviewSkip};
use shared_types::{RepositoryAgentChoice, RepositoryIdentity};

use crate::agent_author::planned_run_commit;
use crate::agent_notes::{set_agent_notes_allowed, show_agent_notes_allowed};
use crate::automatic_review::{ReviewRun, automatic_review_settings, path_text};
use crate::local_checks::{LocalCheckGuest, repository_check_guest};
use crate::tool_permissions::{
    AgentToolSettings, ToolGroup, set_provider_web_allowed, set_tool_permission,
    show_provider_web_allowed, show_tool_permissions,
};

use super::*;

const AUTOMATIC_REVIEW_NAME: &str = "Review of #";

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
        if record.run.required_isolation != IsolationClass::Host
            || self.worktree_refusal(record).is_some()
        {
            return Ok(());
        }
        let commit = match record.run.worktree_path.as_deref() {
            Some(_) if record.resume_session_id.is_some() => return Ok(()),
            Some(worktree) => git_engine::resolve_head_commit(worktree)?,
            None => planned_run_commit(source, record.run.kind, &record.task_ref)?,
        };
        self.require_fork_confirmation(
            IsolationClass::Host,
            Path::new(&record.run.repository_id),
            source,
            commit.as_deref(),
        )
    }

    pub(crate) fn review_store(&self) -> &Arc<SqlStore> {
        &self.store
    }

    pub(crate) fn review_repository(&self, path: &Path) -> Result<PathBuf> {
        Ok(self.scope.admit(path)?.common().to_path_buf())
    }

    pub(crate) fn automatic_review_skip(
        &self,
        common: &Path,
        path: &Path,
        from_fork: bool,
        head_oid: Option<&str>,
        settings: &AutomaticReviewSettings,
    ) -> Result<Option<ReviewSkip>> {
        let isolation = match self.resolve_isolation_choice(common) {
            Err(Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } }) => {
                return Ok(Some(ReviewSkip::NoAgentChoice));
            }
            Err(Error::AgentRun { reason: AgentRunError::RunsNotAllowed { .. } }) => {
                return Ok(Some(ReviewSkip::AgentsNotAllowed));
            }
            other => other?,
        };
        let on_host = isolation == IsolationClass::Host;
        let foreign = match head_oid {
            _ if from_fork => true,
            Some(head) if on_host => {
                !is_commit_confirmed_or_own(self.store.as_ref(), common, path_text(path)?, head)?
            }
            _ => false,
        };
        if on_host && foreign {
            return Ok(Some(ReviewSkip::ForkNeedsIsolation));
        }
        let registry = self.store.load_configured_account_registry()?;
        let mut usable = registry.accounts().iter().filter(|account| {
            account.enabled
                && account_usable(account)
                && settings.account.as_ref().is_none_or(|pin| pin == &account.id)
        });
        let tool = match &settings.account {
            Some(_) => usable.next().map(|account| account.tool),
            None => {
                let tool = tool_for_cli(self.cli_for_run(RunKind::Reviewer, None)?);
                usable.any(|account| account.tool == tool).then_some(tool)
            }
        };
        let Some(tool) = tool else {
            return Ok(Some(ReviewSkip::NoAccount));
        };
        if tool == AccountToolKind::Antigravity
            && unattended_key_account(&registry, settings.account.as_ref()).is_none()
        {
            return Ok(Some(ReviewSkip::AntigravityNeedsPerson));
        }
        if on_host && tool != AccountToolKind::ClaudeCode {
            return Ok(Some(ReviewSkip::AgentNeedsIsolation));
        }
        match self.select_runner(isolation) {
            Ok(_) => Ok(None),
            Err(
                Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }
                | Error::MicroVmRefused { .. },
            ) => Ok(Some(ReviewSkip::IsolationUnavailable)),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn automatic_review_request(
        &self,
        run: ReviewRun<'_>,
    ) -> Result<std::result::Result<AgentRunRequest, ReviewSkip>> {
        let subject = run.subject;
        let common = self.review_repository(&subject.repository_path)?;
        let settings = automatic_review_settings(self.store.as_ref(), &common)?;
        let skip = self.automatic_review_skip(
            &common,
            &subject.repository_path,
            subject.from_fork,
            Some(&subject.head_oid),
            &settings,
        )?;
        if let Some(skip) = skip {
            return Ok(Err(skip));
        }
        let mut input = AgentRunInput::new(BoundedText::new(run.prompt)?, Vec::new())?;
        let pin = match settings.account {
            None if tool_for_cli(self.cli_for_run(RunKind::Reviewer, None)?)
                == AccountToolKind::Antigravity =>
            {
                let registry = self.store.load_configured_account_registry()?;
                match unattended_key_account(&registry, None) {
                    Some(account) => Some(account.id.clone()),
                    None => return Ok(Err(ReviewSkip::AntigravityNeedsPerson)),
                }
            }
            account => account,
        };
        if let Some(account) = pin {
            input = input.with_account_pin(account);
        }
        input = self.pin_run_cli(RunKind::Reviewer, input)?;
        if let Some(model) = settings.model {
            input = input.with_provider_model(model);
        }
        AgentRunRequest::new(
            run.run_id,
            path_text(&subject.repository_path)?.to_owned(),
            RunKind::Reviewer,
            run.task.task_ref(),
            self.resolve_isolation_choice(&common)?,
            input,
        )?
        .with_origin(Some(format!("{AUTOMATIC_REVIEW_NAME}{}", subject.number)), None, None)
        .map(Ok)
    }

    pub(crate) fn admit_flow_commits(&self, path: &str, target_branch: &str) -> Result<()> {
        if self.resolve_isolation_choice_for_path(path)? != IsolationClass::Host {
            return Ok(());
        }
        let head = git_engine::resolve_head_commit(path)?;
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

    pub async fn tool_settings(&self, path: &str) -> Result<AgentToolSettings> {
        let admission = self.scope.admit(Path::new(path))?;
        let common = admission.common();
        Ok(AgentToolSettings {
            permissions: show_tool_permissions(self.store.as_ref(), common).await?,
            notes_allowed: show_agent_notes_allowed(self.store.as_ref(), common)?,
            web_allowed: show_provider_web_allowed(self.store.as_ref(), common)?,
        })
    }

    pub fn set_agent_notes(&self, path: &str, allowed: bool) -> Result<()> {
        let admission = self.scope.admit(Path::new(path))?;
        set_agent_notes_allowed(self.store.as_ref(), admission.common(), allowed)
    }

    pub fn set_provider_web(&self, path: &str, allowed: bool) -> Result<()> {
        let admission = self.scope.admit(Path::new(path))?;
        set_provider_web_allowed(self.store.as_ref(), admission.common(), allowed)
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
