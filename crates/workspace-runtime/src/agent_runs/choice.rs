use shared_types::RepositoryAgentChoice;

use super::*;

const FORK_COMMIT_INVALID: &str = "the fork commit id is not a resolved full commit id";

impl RunServices {
    pub fn resolve_isolation_choice(&self, common: &Path) -> Result<IsolationClass> {
        resolve_repository_choice(self.store.as_ref(), common)
    }

    pub fn resolve_isolation_choice_for_path(&self, path: &str) -> Result<IsolationClass> {
        let admission = self.scope.admit(Path::new(path))?;
        self.resolve_isolation_choice(admission.common())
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
        if git_engine::is_full_oid_hex(head_commit) {
            let repository_id = repository_id(common)?;
            let identity = repository_identity_from_directory(common)?;
            let confirmed = store::has_confirmed_fork_run(
                self.store.as_ref(),
                &repository_id,
                &identity,
                head_commit,
            )?;
            if confirmed || git_engine::commit_on_remote_tracking_branch(status_path, head_commit)?
            {
                return Ok(());
            }
        }
        Err(run_error(AgentRunError::ForkConfirmationRequired {
            repository_id: repository_id(common)?,
            head_commit: head_commit.to_owned(),
        }))
    }

    pub fn require_fork_confirmation_for_path(
        &self,
        required: IsolationClass,
        status_path: &str,
    ) -> Result<()> {
        if required != IsolationClass::Host {
            return Ok(());
        }
        let admission = self.scope.admit(Path::new(status_path))?;
        let head_commit = git_engine::get_repository_status(status_path)?.head_sha;
        self.require_fork_confirmation(
            required,
            admission.common(),
            status_path,
            head_commit.as_deref(),
        )
    }

    pub fn repository_choice(&self, path: &str) -> Result<Option<RepositoryAgentChoice>> {
        let admission = self.scope.admit(Path::new(path))?;
        let common = admission.common();
        let identity = repository_identity_from_directory(common)?;
        store::get_repository_agent_choice(self.store.as_ref(), &repository_id(common)?, &identity)
    }

    pub fn set_repository_choice(&self, path: &str, choice: RepositoryAgentChoice) -> Result<()> {
        let admission = self.scope.admit(Path::new(path))?;
        let common = admission.common();
        let identity = repository_identity_from_directory(common)?;
        store::set_repository_agent_choice(
            self.store.as_ref(),
            &repository_id(common)?,
            &identity,
            choice,
            now_ms()?,
        )
    }

    pub fn confirm_fork_run(&self, path: &str, head_commit: &str) -> Result<()> {
        if !git_engine::is_full_oid_hex(head_commit) {
            return Err(Error::Validation { reason: FORK_COMMIT_INVALID.to_owned() });
        }
        let admission = self.scope.admit(Path::new(path))?;
        let common = admission.common();
        let identity = repository_identity_from_directory(common)?;
        store::confirm_fork_run(
            self.store.as_ref(),
            &repository_id(common)?,
            &identity,
            head_commit,
            now_ms()?,
        )
    }
}

pub fn resolve_repository_choice(store: &SqlStore, common: &Path) -> Result<IsolationClass> {
    let identity = repository_identity_from_directory(common)?;
    let repository_id = repository_id(common)?;
    if let Some(choice) = store::get_repository_agent_choice(store, &repository_id, &identity)? {
        return match choice {
            RepositoryAgentChoice::NotAllowed => {
                Err(run_error(AgentRunError::RunsNotAllowed { repository_id }))
            }
            RepositoryAgentChoice::OnThisComputer => Ok(IsolationClass::Host),
            RepositoryAgentChoice::InMicroVm => Ok(IsolationClass::MicroVm),
        };
    }
    if store.repository_has_microvm_agent_run(&repository_id)? {
        store::set_repository_agent_choice(
            store,
            &repository_id,
            &identity,
            RepositoryAgentChoice::InMicroVm,
            now_ms()?,
        )?;
        return Ok(IsolationClass::MicroVm);
    }
    Err(run_error(AgentRunError::ChoiceRequired { repository_id }))
}
