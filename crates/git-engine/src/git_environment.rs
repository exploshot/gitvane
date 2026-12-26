use git2::{Config, ErrorCode, Repository};
use shared_errors::Error;
use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const NO_PROMPTS: [(&str, &str); 3] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS", "")];
const LOCAL_CONFIG_FILE: &str = "config";
const WORKTREE_CONFIG_FILE: &str = "config.worktree";

const REPOSITORY_LOCATION_VARIABLES: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GRAFT_FILE",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_SHALLOW_FILE",
];
pub(crate) const HOOKS_PATH_CONFIG: &str = "core.hooksPath";
const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const GIT_INDEX_FILE_ENV: &str = "GIT_INDEX_FILE";
const GIT_PREFIX_ENV: &str = "GIT_PREFIX";
const GIT_IMPLICIT_WORK_TREE_ENV: &str = "GIT_IMPLICIT_WORK_TREE";
const INDEX_FILE: &str = "index";
const GIT_DIRECTORY: &str = ".git";
const CURRENT_DIRECTORY: &str = ".";
const WORKTREE_CONFIG: &str = "core.worktree";
const LOCATION_OPERATION: &str = "select_program_location";
const FETCH_CONFIG_OPERATION: &str = "read_fetch_config";
const COMMIT_IDENTITY_VARIABLES: [&str; 7] = [
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
    "EMAIL",
];
const COMMAND_CONFIG_VARIABLES: [&str; 5] = [
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitEnvironmentPolicy {
    ScrubInherited,
    HonourCaller,
}

pub(crate) fn select_repository_location(
    command: &mut Command,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    let workdir = repository.workdir().ok_or_else(|| Error::Validation {
        reason: "Git subprocess requires a repository worktree".to_owned(),
    })?;
    let git_dir = crate::repository::subprocess_git_directory(repository)?;
    command.env(GIT_DIR_ENV, git_dir).env(GIT_WORK_TREE_ENV, workdir);
    crate::repository::apply_subprocess_repository_selection(command);
    Ok(())
}

pub(crate) const GIT_REFLOG_ACTION_ENV: &str = "GIT_REFLOG_ACTION";

pub(crate) fn scrub_repository_location_for_exec(
    command: &mut Command,
    environment: GitEnvironmentPolicy,
) {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    command.env_remove(GIT_REFLOG_ACTION_ENV);
}

// see NGG-4248
pub(crate) fn select_program_location(
    command: &mut Command,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
    force_index_file: bool,
) -> Result<(), Error> {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    command.env(GIT_PREFIX_ENV, "");
    let git_dir = crate::repository::subprocess_git_directory(repository)?;
    let Some(workdir) = repository.workdir() else {
        command.env(GIT_DIR_ENV, CURRENT_DIRECTORY).env(GIT_IMPLICIT_WORK_TREE_ENV, "0");
        return Ok(());
    };
    let selected = crate::repository::caller_selected_git_dir(repository);
    let own_git_dir =
        !selected && workdir.join(GIT_DIRECTORY).canonicalize().is_ok_and(|found| found == git_dir);
    if !own_git_dir {
        command.env(GIT_DIR_ENV, &git_dir);
    } else if configures_worktree(repository)? {
        command.env(GIT_DIR_ENV, GIT_DIRECTORY);
    }
    if selected && std::env::var_os(GIT_WORK_TREE_ENV).is_some() {
        command.env(GIT_WORK_TREE_ENV, CURRENT_DIRECTORY);
    }
    let index = crate::repository::index_path(repository);
    if index != repository.path().join(INDEX_FILE) {
        command.env(GIT_INDEX_FILE_ENV, index);
    } else if force_index_file {
        let directory = if own_git_dir { Path::new(GIT_DIRECTORY) } else { git_dir.as_path() };
        command.env(GIT_INDEX_FILE_ENV, directory.join(INDEX_FILE));
    }
    Ok(())
}

fn configures_worktree(repository: &Repository) -> Result<bool, Error> {
    let config = repository
        .config()
        .map_err(|error| crate::repository::git_err(LOCATION_OPERATION, error))?;
    let worktree = config.get_entry(WORKTREE_CONFIG).map(drop);
    Ok(optional_config(worktree, LOCATION_OPERATION)?.is_some())
}

pub(crate) fn config_values(config: &git2::Config, key: &str) -> Result<Vec<String>, Error> {
    let Some(mut entries) = optional_config(config.multivar(key, None), FETCH_CONFIG_OPERATION)?
    else {
        return Ok(Vec::new());
    };
    let mut values = Vec::new();
    while let Some(entry) = entries.next() {
        let entry =
            entry.map_err(|error| crate::repository::git_err(FETCH_CONFIG_OPERATION, error))?;
        let value = if entry.has_value() {
            entry
                .value()
                .map_err(|error| crate::repository::git_err(FETCH_CONFIG_OPERATION, error))?
        } else {
            ""
        };
        values.push(value.to_owned());
    }
    Ok(values)
}

pub(crate) fn optional_config<T>(
    value: Result<T, git2::Error>,
    operation: &'static str,
) -> Result<Option<T>, Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(crate::repository::git_err(operation, error)),
    }
}

pub(crate) fn readable_repo_config(
    repo: &Repository,
    operation: &'static str,
) -> Result<Config, Error> {
    ensure_config_readable(&repo.commondir().join(LOCAL_CONFIG_FILE))?;
    ensure_discovered_config_readable(Config::find_global, operation)?;
    ensure_discovered_config_readable(Config::find_xdg, operation)?;
    ensure_discovered_config_readable(Config::find_system, operation)?;
    ensure_config_readable(&repo.path().join(WORKTREE_CONFIG_FILE))?;
    repo.config().map_err(|error| crate::repository::git_err(operation, error))
}

fn ensure_discovered_config_readable(
    find: fn() -> Result<std::path::PathBuf, git2::Error>,
    operation: &'static str,
) -> Result<(), Error> {
    match find() {
        Ok(path) => ensure_config_readable(&path),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(crate::repository::git_err(operation, error)),
    }
}

fn ensure_config_readable(path: &Path) -> Result<(), Error> {
    match std::fs::File::open(path) {
        Ok(_) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(_) => Err(Error::GitConfigurationUnreadable { path: path.to_path_buf() }),
    }
}

use crate::programs::PROCESS_LIMIT;

thread_local! {
    static PROCESS_CANCEL: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

thread_local! {
    static PROCESS_STOP: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

pub(crate) struct RestoreProcessStop(Option<Arc<AtomicBool>>);

impl RestoreProcessStop {
    pub(crate) fn stop(&self) -> Option<Arc<AtomicBool>> {
        self.0.clone()
    }
}

pub(crate) fn hold_process_stop() -> RestoreProcessStop {
    RestoreProcessStop(PROCESS_STOP.take())
}

impl Drop for RestoreProcessStop {
    fn drop(&mut self) {
        PROCESS_STOP.set(self.0.take());
    }
}

pub fn with_process_stop<T>(stop: Option<Arc<AtomicBool>>, run: impl FnOnce() -> T) -> T {
    let _restore = RestoreProcessStop(PROCESS_STOP.replace(stop));
    run()
}

pub(crate) fn process_stop() -> Option<Arc<AtomicBool>> {
    PROCESS_STOP.with_borrow(Clone::clone)
}

struct RestoreProcessLimit(Option<Duration>);

impl Drop for RestoreProcessLimit {
    fn drop(&mut self) {
        PROCESS_LIMIT.set(self.0);
    }
}

pub fn with_process_limit<T>(limit: Option<Duration>, run: impl FnOnce() -> T) -> T {
    let _restore = RestoreProcessLimit(PROCESS_LIMIT.replace(limit));
    run()
}

struct RestoreProcessCancel(Option<Arc<AtomicBool>>);

impl Drop for RestoreProcessCancel {
    fn drop(&mut self) {
        PROCESS_CANCEL.set(self.0.take());
    }
}

pub(crate) fn with_unattended_processes<T>(
    limit: Duration,
    cancelled: &Arc<AtomicBool>,
    run: impl FnOnce() -> T,
) -> T {
    let _restore = RestoreProcessCancel(PROCESS_CANCEL.replace(Some(Arc::clone(cancelled))));
    with_process_limit(Some(limit), run)
}

pub(crate) fn process_cancelled() -> bool {
    PROCESS_CANCEL.with_borrow(|flag| {
        flag.as_ref().is_some_and(|cancelled| cancelled.load(Ordering::Acquire))
    })
}

pub(crate) fn silence_unattended_prompts(command: &mut Command) {
    if PROCESS_CANCEL.with_borrow(Option::is_some) {
        command.envs(NO_PROMPTS);
    }
}

pub fn remove_repository_location(command: &mut Command) {
    remove_variables(command, &REPOSITORY_LOCATION_VARIABLES);
}

pub(crate) fn inherited_config_variables(
    environment: GitEnvironmentPolicy,
) -> impl Iterator<Item = &'static str> {
    let scrubbed = environment == GitEnvironmentPolicy::ScrubInherited;
    COMMAND_CONFIG_VARIABLES.into_iter().chain(COMMIT_IDENTITY_VARIABLES).filter(move |_| scrubbed)
}

fn apply_environment_policy(command: &mut Command, environment: GitEnvironmentPolicy) {
    match environment {
        GitEnvironmentPolicy::ScrubInherited => {
            remove_variables(command, &COMMAND_CONFIG_VARIABLES);
            remove_variables(command, &COMMIT_IDENTITY_VARIABLES);
        }
        GitEnvironmentPolicy::HonourCaller => {}
    }
}

fn remove_variables(command: &mut Command, names: &[&str]) {
    for name in names {
        command.env_remove(name);
    }
}
