use shared_types::RepositoryAgentChoice;

use super::*;

impl RunServices {
    pub(crate) fn resolve_isolation_choice(&self, common: &Path) -> Result<IsolationClass> {
        resolve_repository_choice(self.store.as_ref(), common)
    }

    pub(crate) fn resolve_isolation_choice_for_path(&self, path: &str) -> Result<IsolationClass> {
        let admission = self.scope.admit(Path::new(path))?;
        self.resolve_isolation_choice(admission.common())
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
