use std::path::PathBuf;
use std::sync::Arc;

use jj_lib::git_backend::GitBackend;
use jj_lib::gitignore::GitIgnoreFile;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::RepoPath;
use shared_errors::{Error, JujutsuRefusal};

use crate::JujutsuRepository;
use crate::read::{refused, unreadable};

const EXCLUDES_FILE: &str = "core.excludesFile";
const REPOSITORY_EXCLUDES: &str = "info/exclude";
const CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const HOME: &str = "HOME";
const DEFAULT_CONFIG_DIRECTORY: &str = ".config";
const DEFAULT_EXCLUDES: &str = "git/ignore";

impl JujutsuRepository {
    pub(crate) fn ignores(&self) -> Result<Arc<GitIgnoreFile>, Error> {
        let none = GitIgnoreFile::empty();
        let Some(backend) = self.repo.store().backend_impl::<GitBackend>() else {
            return Ok(none);
        };
        let configured = backend
            .git_repo()
            .config_snapshot()
            .trusted_path(EXCLUDES_FILE)
            .map_err(|error| refused(JujutsuRefusal::Unreadable, error.to_string()))?;
        let personal = match configured.or_else(default_excludes) {
            Some(path) => none.chain_with_file(RepoPath::root(), path).map_err(unreadable)?,
            None => none,
        };
        personal
            .chain_with_file(RepoPath::root(), backend.git_repo_path().join(REPOSITORY_EXCLUDES))
            .map_err(unreadable)
    }
}

fn default_excludes() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let directory =
        set(CONFIG_HOME).or_else(|| set(HOME).map(|home| home.join(DEFAULT_CONFIG_DIRECTORY)))?;
    Some(directory.join(DEFAULT_EXCLUDES))
}
