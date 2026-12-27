use super::*;
use crate::repository_instructions::{self, InstructionsChange, RepositoryInstructions};

impl RunServices {
    pub fn repository_instructions(&self, path: &str) -> Result<RepositoryInstructions> {
        let admission = self.scope.admit(Path::new(path))?;
        repository_instructions::read(&self.store, admission.common(), admission.canonical())
    }

    pub fn change_repository_instructions(
        &self,
        path: &str,
        change: &InstructionsChange,
    ) -> Result<RepositoryInstructions> {
        let admission = self.scope.admit(Path::new(path))?;
        repository_instructions::apply(
            &self.store,
            admission.common(),
            admission.canonical(),
            change,
        )?;
        self.repository_instructions(path)
    }
}
