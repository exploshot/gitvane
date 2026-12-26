use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;
use store::engine::Engine;

#[derive(Clone)]
pub enum ExplainAnswers {
    Open(Arc<Engine>),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgottenAnswers {
    All,
    Repository(String),
}

fn belongs_to(repository_id: &str, folder: &Path, identity: Option<&Path>) -> Result<bool> {
    let repository = Path::new(repository_id);
    match identity {
        Some(identity) => Ok(identity == repository),
        None if repository.starts_with(folder) => Ok(true),
        None => git_engine::registers_linked_worktree(repository, folder),
    }
}

impl ExplainAnswers {
    fn forget_where(&self, forget: impl Fn(&str) -> Result<bool>) -> Result<()> {
        let forgotten = match self {
            Self::Open(engine) => store::forget_explain_answers(engine, forget),
            Self::File(app_data_dir) => store::forget_saved_explain_answers(app_data_dir, forget),
        };
        forgotten.map_err(|error| Error::ExplainAnswersKept { detail: error.to_string() })
    }

    pub fn forget(&self, forgotten: &ForgottenAnswers) -> Result<()> {
        match forgotten {
            ForgottenAnswers::All => self.forget_where(|_| Ok(true)),
            ForgottenAnswers::Repository(directory) if is_remote_endpoint(directory) => Ok(()),
            ForgottenAnswers::Repository(directory) => {
                let identity = git_engine::repository_identity(directory).ok();
                let folder = Path::new(directory);
                self.forget_where(|id| belongs_to(id, folder, identity.as_deref()))
            }
        }
    }
}
