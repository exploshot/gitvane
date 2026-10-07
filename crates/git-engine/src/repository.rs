use crate::validation::canonical_input_path;
#[cfg(not(target_os = "macos"))]
use git2::RepositoryOpenFlags;
use git2::{ErrorCode, Repository, Worktree};
use shared_errors::Error;
use std::cell::RefCell;
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const DISCOVER_OPERATION: &str = "discover";
const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const GIT_INDEX_FILE_ENV: &str = "GIT_INDEX_FILE";
const GIT_CEILING_DIRECTORIES_ENV: &str = "GIT_CEILING_DIRECTORIES";
const GIT_DISCOVERY_ACROSS_FILESYSTEM_ENV: &str = "GIT_DISCOVERY_ACROSS_FILESYSTEM";
const INVALID_DISCOVERY_ENV: &str = "GIT_DISCOVERY_ACROSS_FILESYSTEM must contain UTF-8";
const ENABLED_ENV_VALUES: [&str; 4] = ["1", "true", "yes", "on"];
const WORKDIR_REQUIRED: &str = "repository must have a working directory";
const SELECTION_CONFLICT: &str = "repository selection changed during this operation";
const SELECT_OPERATION: &str = "select_repository";
const INDEX_OPERATION: &str = "open_index";
const STATUS_CONFIG_OPERATION: &str = "read_status_relative_paths";
const STATUS_RELATIVE_PATHS: &str = "status.relativePaths";
const REPOSITORY_METADATA_OPERATION: &str = "repository_metadata";
const REPOSITORY_METADATA_CHANGED: &str = "repository metadata changed during the Git operation";
#[cfg(unix)]
const PINNED_DIRECTORY_PATH: &str = "/dev/fd";
#[cfg(unix)]
const PINNED_REPOSITORY_BINDING_REQUIRED: &str = "pinned repository requires a binding";
#[cfg(unix)]
const PINNED_GIT_ENTRY: &str = ".git";
#[cfg(target_os = "macos")]
const PINNED_CONFIG_FILE: &str = "config";
#[cfg(target_os = "macos")]
const PINNED_HEAD_FILE: &str = "HEAD";
#[cfg(target_os = "macos")]
const MAX_PINNED_HEAD_BYTES: usize = 4096;
#[cfg(target_os = "macos")]
const PINNED_WORKTREE_CONFIG_FILE: &str = "config.worktree";
#[cfg(target_os = "macos")]
const WORKTREE_CONFIG_KEY: &str = "extensions.worktreeconfig";

#[derive(PartialEq, Eq)]
struct RepositorySelection {
    root: PathBuf,
    git_dir: Option<PathBuf>,
    index_file: Option<PathBuf>,
}

static REPOSITORY_SELECTION: OnceLock<RepositorySelection> = OnceLock::new();

#[derive(Clone)]
struct RepositoryBinding {
    workdir: PathBuf,
    metadata: RepositoryMetadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RepositoryFileIdentity {
    device: u64,
    inode: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryMetadata {
    gitdir: PathBuf,
    common: PathBuf,
    gitdir_identity: RepositoryFileIdentity,
    common_identity: RepositoryFileIdentity,
}

impl RepositoryMetadata {
    #[cfg(unix)]
    pub fn matches_common_directory(&self, directory: &std::fs::File) -> Result<bool, Error> {
        let metadata = directory.metadata().map_err(|error| Error::Repo {
            operation: REPOSITORY_METADATA_OPERATION,
            path: Some(self.common.clone()),
            detail: error.to_string(),
        })?;
        Ok(metadata.dev() == self.common_identity.device
            && metadata.ino() == self.common_identity.inode)
    }
    pub fn gitdir(&self) -> &Path {
        &self.gitdir
    }

    pub fn common(&self) -> &Path {
        &self.common
    }
}

thread_local! {
    static REPOSITORY_BINDING: RefCell<Option<RepositoryBinding>> = const { RefCell::new(None) };
}

pub fn with_repository_binding<T>(
    workdir: &Path,
    metadata: &RepositoryMetadata,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    struct Restore(Option<RepositoryBinding>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REPOSITORY_BINDING.with(|binding| {
                binding.replace(self.0.take());
            });
        }
    }
    let current = RepositoryBinding { workdir: workdir.to_path_buf(), metadata: metadata.clone() };
    let restore = Restore(REPOSITORY_BINDING.with(|binding| binding.replace(Some(current))));
    let result = operation();
    drop(restore);
    result
}

pub fn repository_metadata(repo_path: &str) -> Result<RepositoryMetadata, Error> {
    let repository = open_repository(repo_path)?;
    repository_directories(&repository)
}

#[cfg(unix)]
pub fn repository_metadata_with_common_pin(
    repo_path: &str,
) -> Result<(RepositoryMetadata, std::fs::File), Error> {
    let repository = open_repository(repo_path)?;
    repository_directories_with_common_pin(&repository)
}

fn repository_directories(repository: &Repository) -> Result<RepositoryMetadata, Error> {
    #[cfg(unix)]
    return repository_directories_with_common_pin(repository).map(|(metadata, _)| metadata);
    #[cfg(not(unix))]
    {
        let gitdir = repository.path().canonicalize().map_err(|error| Error::Repo {
            operation: REPOSITORY_METADATA_OPERATION,
            path: Some(repository.path().to_path_buf()),
            detail: error.to_string(),
        })?;
        let common = repository.commondir().canonicalize().map_err(|error| Error::Repo {
            operation: REPOSITORY_METADATA_OPERATION,
            path: Some(repository.commondir().to_path_buf()),
            detail: error.to_string(),
        })?;
        Ok(RepositoryMetadata {
            gitdir_identity: directory_identity(&gitdir)?,
            common_identity: directory_identity(&common)?,
            gitdir,
            common,
        })
    }
}

#[cfg(unix)]
fn repository_directories_with_common_pin(
    repository: &Repository,
) -> Result<(RepositoryMetadata, std::fs::File), Error> {
    let directory = |path: &Path| {
        path.canonicalize().map_err(|error| Error::Repo {
            operation: REPOSITORY_METADATA_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })
    };
    let gitdir = directory(repository.path())?;
    let common = directory(repository.commondir())?;
    let gitdir_file = std::fs::File::open(&gitdir).map_err(|error| Error::Repo {
        operation: REPOSITORY_METADATA_OPERATION,
        path: Some(gitdir.clone()),
        detail: error.to_string(),
    })?;
    let common_file = std::fs::File::open(&common).map_err(|error| Error::Repo {
        operation: REPOSITORY_METADATA_OPERATION,
        path: Some(common.clone()),
        detail: error.to_string(),
    })?;
    let metadata = RepositoryMetadata {
        gitdir_identity: file_identity(&gitdir_file)?,
        common_identity: file_identity(&common_file)?,
        gitdir,
        common,
    };
    Ok((metadata, common_file))
}

#[cfg(unix)]
fn directory_identity(path: &Path) -> Result<RepositoryFileIdentity, Error> {
    let file = std::fs::File::open(path).map_err(|error| Error::Repo {
        operation: REPOSITORY_METADATA_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    file_identity(&file)
}

#[cfg(unix)]
fn file_identity(file: &std::fs::File) -> Result<RepositoryFileIdentity, Error> {
    let metadata = file.metadata().map_err(|error| Error::Repo {
        operation: REPOSITORY_METADATA_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    if !metadata.is_dir() {
        return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
    }
    Ok(RepositoryFileIdentity { device: metadata.dev(), inode: metadata.ino() })
}

#[cfg(not(unix))]
fn directory_identity(_path: &Path) -> Result<RepositoryFileIdentity, Error> {
    Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() })
}

pub fn discover_repository_root(
    start: &Path,
    honor_repository_environment: bool,
) -> Result<PathBuf, Error> {
    let repository = discover_repository(start, honor_repository_environment)?;
    let root = match repository.workdir() {
        Some(workdir) => workdir,
        None if repository.is_bare() => repository.path(),
        None => return Err(Error::Validation { reason: WORKDIR_REQUIRED.to_owned() }),
    };
    root.canonicalize().map_err(|error| Error::Repo {
        operation: DISCOVER_OPERATION,
        path: Some(root.to_path_buf()),
        detail: error.to_string(),
    })
}

fn discover_repository(
    start: &Path,
    honor_repository_environment: bool,
) -> Result<Repository, Error> {
    if honor_repository_environment && std::env::var_os(GIT_DIR_ENV).is_some() {
        let repository =
            Repository::open_from_env().map_err(|error| discovery_git_error(start, error))?;
        if std::env::var_os(GIT_WORK_TREE_ENV).is_none() && !repository.is_bare() {
            repository
                .set_workdir(start, false)
                .map_err(|error| discovery_git_error(start, error))?;
        }
        return Ok(repository);
    }
    let ceilings = match std::env::var_os(GIT_CEILING_DIRECTORIES_ENV) {
        Some(paths) => std::env::split_paths(&paths).collect::<Vec<_>>(),
        None => Vec::new(),
    };
    let ceilings = ceilings.iter().map(|path| path.as_os_str()).collect::<Vec<&OsStr>>();
    let flags = match std::env::var_os(GIT_DISCOVERY_ACROSS_FILESYSTEM_ENV) {
        Some(value) => {
            let value = value
                .into_string()
                .map_err(|_| Error::Validation { reason: INVALID_DISCOVERY_ENV.to_owned() })?;
            if across_filesystem_enabled(&value) {
                git2::RepositoryOpenFlags::CROSS_FS
            } else {
                git2::RepositoryOpenFlags::empty()
            }
        }
        None => git2::RepositoryOpenFlags::empty(),
    };
    Repository::open_ext(start, flags, ceilings).map_err(|error| discovery_git_error(start, error))
}

fn discovery_git_error(start: &Path, error: git2::Error) -> Error {
    if error.code() == ErrorCode::NotFound {
        Error::RepositoryNotFound { path: start.to_path_buf() }
    } else {
        Error::Repo {
            operation: DISCOVER_OPERATION,
            path: Some(start.to_path_buf()),
            detail: error.message().to_string(),
        }
    }
}

fn across_filesystem_enabled(value: &str) -> bool {
    ENABLED_ENV_VALUES.iter().any(|enabled| value.eq_ignore_ascii_case(enabled))
}

pub fn configure_repository_selection(
    root: &Path,
    honor_repository_environment: bool,
) -> Result<(), Error> {
    let environment_git_dir = std::env::var_os(GIT_DIR_ENV).is_some();
    let git_dir = if honor_repository_environment && environment_git_dir {
        let repository =
            Repository::open_from_env().map_err(|error| git_err(SELECT_OPERATION, error))?;
        Some(repository.path().canonicalize().map_err(|error| Error::Repo {
            operation: SELECT_OPERATION,
            path: Some(repository.path().to_path_buf()),
            detail: error.to_string(),
        })?)
    } else {
        None
    };
    let environment_index_file = if environment_git_dir && git_dir.is_none() {
        None
    } else {
        std::env::var_os(GIT_INDEX_FILE_ENV)
    };
    let index_file = match environment_index_file {
        Some(path) => {
            let path = PathBuf::from(path);
            if path.is_absolute() {
                Some(path)
            } else {
                let current = std::env::current_dir().map_err(|error| Error::Repo {
                    operation: SELECT_OPERATION,
                    path: None,
                    detail: error.to_string(),
                })?;
                Some(current.join(path))
            }
        }
        None => None,
    };
    if git_dir.is_none() && index_file.is_none() {
        return Ok(());
    }
    let selection = RepositorySelection { root: root.to_path_buf(), git_dir, index_file };
    match REPOSITORY_SELECTION.set(selection) {
        Ok(()) => Ok(()),
        Err(selection) if REPOSITORY_SELECTION.get() == Some(&selection) => Ok(()),
        Err(_) => Err(Error::Validation { reason: SELECTION_CONFLICT.to_owned() }),
    }
}

pub(crate) fn open_repository(repo_path: &str) -> Result<Repository, Error> {
    let path = canonical_input_path(repo_path)?;
    let selection = REPOSITORY_SELECTION.get().filter(|selection| selection.root == path);
    let open_path = match selection.and_then(|selection| selection.git_dir.as_ref()) {
        Some(git_dir) => git_dir,
        None => &path,
    };
    let repository = Repository::open(open_path).map_err(|err| Error::Repo {
        operation: "open",
        path: Some(open_path.to_path_buf()),
        detail: err.message().to_string(),
    })?;
    REPOSITORY_BINDING.with(|binding| -> Result<(), Error> {
        let binding = binding.borrow();
        if let Some(binding) = binding.as_ref().filter(|binding| binding.workdir == path) {
            let metadata = repository_directories(&repository)?;
            if metadata != binding.metadata {
                return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
            }
        }
        Ok(())
    })?;
    if selection.is_some_and(|selection| selection.git_dir.is_some()) {
        repository.set_workdir(&path, false).map_err(|error| git_err(SELECT_OPERATION, error))?;
    }
    if let Some(index_file) = selection.and_then(|selection| selection.index_file.as_ref()) {
        let mut index = git2::Index::open(index_file).map_err(|error| Error::Repo {
            operation: INDEX_OPERATION,
            path: Some(index_file.to_path_buf()),
            detail: error.to_string(),
        })?;
        repository.set_index(&mut index).map_err(|error| git_err(INDEX_OPERATION, error))?;
    }
    if let Some(workdir) = repository.workdir() {
        let workdir = workdir.canonicalize().map_err(|err| Error::Validation {
            reason: format!("repository root cannot be canonicalized: {err}"),
        })?;
        if workdir != path {
            return Err(Error::Validation {
                reason: "repository path must identify its working directory".to_string(),
            });
        }
    }
    Ok(repository)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_pinned_repository(directory: &std::fs::File) -> Result<Repository, Error> {
    let expected = REPOSITORY_BINDING.with(|binding| {
        binding.borrow().as_ref().cloned().ok_or_else(|| Error::Validation {
            reason: PINNED_REPOSITORY_BINDING_REQUIRED.to_owned(),
        })
    })?;
    let gitdir = pinned_gitdir(directory, &expected.metadata)?;
    let path = pinned_file_path(&gitdir);
    let repository = Repository::open_ext(
        &path,
        RepositoryOpenFlags::NO_SEARCH | RepositoryOpenFlags::NO_DOTGIT,
        &[] as &[&OsStr],
    )
    .map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
    let actual = repository_directories(&repository)?;
    if actual.gitdir_identity != expected.metadata.gitdir_identity
        || actual.common_identity != expected.metadata.common_identity
    {
        return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
    }
    Ok(repository)
}

#[cfg(target_os = "macos")]
pub(crate) fn with_pinned_repository_config<T>(
    directory: &std::fs::File,
    operation: impl FnOnce(&git2::Config) -> Result<T, Error>,
) -> Result<T, Error> {
    pinned_repository_config_after_pin(directory, || Ok(()), operation)
}

#[cfg(target_os = "macos")]
fn pinned_repository_config_after_pin<T>(
    directory: &std::fs::File,
    after_pin: impl FnOnce() -> Result<(), Error>,
    operation: impl FnOnce(&git2::Config) -> Result<T, Error>,
) -> Result<T, Error> {
    use git2::ConfigLevel;
    use rustix::fs::{Mode, OFlags, openat};
    use std::io::Read;

    let expected = REPOSITORY_BINDING.with(|binding| {
        binding.borrow().as_ref().cloned().ok_or_else(|| Error::Validation {
            reason: PINNED_REPOSITORY_BINDING_REQUIRED.to_owned(),
        })
    })?;
    let gitdir = pinned_gitdir(directory, &expected.metadata)?;
    let common = if expected.metadata.gitdir_identity == expected.metadata.common_identity {
        gitdir.try_clone().map_err(repository_metadata_io)?
    } else {
        let common =
            std::fs::File::open(expected.metadata.common()).map_err(repository_metadata_io)?;
        if file_identity(&common)? != expected.metadata.common_identity {
            return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
        }
        common
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let config_file = std::fs::File::from(
        openat(&common, PINNED_CONFIG_FILE, flags, Mode::empty())
            .map_err(repository_metadata_io)?,
    );
    let head_file = std::fs::File::from(
        openat(&gitdir, PINNED_HEAD_FILE, flags, Mode::empty()).map_err(repository_metadata_io)?,
    );
    let mut head = String::new();
    head_file
        .take((MAX_PINNED_HEAD_BYTES + 1) as u64)
        .read_to_string(&mut head)
        .map_err(repository_metadata_io)?;
    if head.len() > MAX_PINNED_HEAD_BYTES {
        return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
    }
    after_pin()?;
    let repository = Repository::config_context(expected.metadata.gitdir(), &head)
        .map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
    let mut config =
        git2::Config::new().map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
    add_config_file_with_repository(
        &mut config,
        &repository,
        git2::Config::find_global(),
        ConfigLevel::Global,
    )?;
    add_config_file_with_repository(
        &mut config,
        &repository,
        git2::Config::find_xdg(),
        ConfigLevel::XDG,
    )?;
    add_config_file_with_repository(
        &mut config,
        &repository,
        git2::Config::find_system(),
        ConfigLevel::System,
    )?;
    config
        .add_file_with_repo(&pinned_file_path(&config_file), ConfigLevel::Local, true, &repository)
        .map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
    let worktree_config = match config.get_bool(WORKTREE_CONFIG_KEY) {
        Ok(true) => match openat(&gitdir, PINNED_WORKTREE_CONFIG_FILE, flags, Mode::empty()) {
            Ok(file) => Some(std::fs::File::from(file)),
            Err(rustix::io::Errno::NOENT) => None,
            Err(error) => return Err(repository_metadata_io(error)),
        },
        Ok(false) => None,
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(REPOSITORY_METADATA_OPERATION, error)),
    };
    if let Some(file) = worktree_config.as_ref() {
        config
            .add_file_with_repo(&pinned_file_path(file), ConfigLevel::Worktree, true, &repository)
            .map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
    }
    operation(&config)
}

#[cfg(target_os = "macos")]
fn add_config_file_with_repository(
    config: &mut git2::Config,
    repository: &Repository,
    path: Result<PathBuf, git2::Error>,
    level: git2::ConfigLevel,
) -> Result<(), Error> {
    match path {
        Ok(path) => config
            .add_file_with_repo(&path, level, true, repository)
            .map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(REPOSITORY_METADATA_OPERATION, error)),
    }
}

#[cfg(unix)]
fn pinned_gitdir(
    directory: &std::fs::File,
    metadata: &RepositoryMetadata,
) -> Result<std::fs::File, Error> {
    use rustix::fs::{Mode, OFlags, openat};

    if file_identity(directory)? == metadata.gitdir_identity {
        return directory.try_clone().map_err(repository_metadata_io);
    }
    let entry = std::fs::File::from(
        openat(
            directory,
            PINNED_GIT_ENTRY,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(repository_metadata_io)?,
    );
    let entry_metadata = entry.metadata().map_err(repository_metadata_io)?;
    let gitdir = if entry_metadata.is_dir() {
        entry
    } else if entry_metadata.is_file() {
        std::fs::File::open(metadata.gitdir()).map_err(repository_metadata_io)?
    } else {
        return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
    };
    if file_identity(&gitdir)? != metadata.gitdir_identity {
        return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
    }
    Ok(gitdir)
}

#[cfg(unix)]
fn pinned_file_path(file: &std::fs::File) -> PathBuf {
    Path::new(PINNED_DIRECTORY_PATH).join(file.as_raw_fd().to_string())
}

#[cfg(unix)]
fn repository_metadata_io(error: impl std::fmt::Display) -> Error {
    Error::Repo { operation: REPOSITORY_METADATA_OPERATION, path: None, detail: error.to_string() }
}

pub(crate) fn open_repository_directory(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    let repository = Repository::open(path).map_err(|error| git_err(operation, error))?;
    REPOSITORY_BINDING.with(|binding| -> Result<(), Error> {
        let binding = binding.borrow();
        if let Some(binding) = binding.as_ref()
            && (path == binding.metadata.gitdir || path == binding.metadata.common)
        {
            let actual = directory_identity(path)?;
            let expected = if path == binding.metadata.gitdir {
                binding.metadata.gitdir_identity
            } else {
                binding.metadata.common_identity
            };
            if actual != expected {
                return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
            }
        }
        Ok(())
    })?;
    Ok(repository)
}

pub(crate) fn open_captured_repository(
    repository_id: &str,
    operation: &'static str,
) -> Result<Repository, Error> {
    open_repository_directory(Path::new(repository_id), operation)
}

pub(crate) fn open_repository_worktree(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    let repository = Repository::open(path).map_err(|error| git_err(operation, error))?;
    verify_worktree_binding(path, &repository)?;
    Ok(repository)
}

pub(crate) fn open_repository_from_worktree(
    worktree: &Worktree,
    operation: &'static str,
) -> Result<Repository, Error> {
    let repository =
        Repository::open_from_worktree(worktree).map_err(|error| git_err(operation, error))?;
    verify_worktree_binding(worktree.path(), &repository)?;
    Ok(repository)
}

fn verify_worktree_binding(path: &Path, repository: &Repository) -> Result<(), Error> {
    REPOSITORY_BINDING.with(|binding| -> Result<(), Error> {
        let binding = binding.borrow();
        if let Some(binding) = binding.as_ref() {
            let requested = path.canonicalize().map_err(|error| Error::Repo {
                operation: REPOSITORY_METADATA_OPERATION,
                path: Some(path.to_path_buf()),
                detail: error.to_string(),
            })?;
            if requested == binding.workdir
                && repository_directories(repository)? != binding.metadata
            {
                return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
            }
        }
        Ok(())
    })
}

pub fn status_relative_paths(repo_path: &str) -> Result<bool, Error> {
    let repository = open_repository(repo_path)?;
    let config = repository.config().map_err(|error| git_err(STATUS_CONFIG_OPERATION, error))?;
    match config.get_bool(STATUS_RELATIVE_PATHS) {
        Ok(enabled) => Ok(enabled),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(STATUS_CONFIG_OPERATION, error)),
    }
}

pub(crate) fn apply_subprocess_repository_selection(command: &mut Command) {
    if let Some(selection) = REPOSITORY_SELECTION.get()
        && let Some(index_file) = &selection.index_file
    {
        command.env(GIT_INDEX_FILE_ENV, index_file);
    }
}

pub(crate) fn subprocess_git_directory(repository: &Repository) -> Result<PathBuf, Error> {
    let bound = REPOSITORY_BINDING.with(|binding| {
        let binding = binding.borrow();
        binding.as_ref().and_then(|binding| {
            repository
                .workdir()
                .filter(|workdir| *workdir == binding.workdir.as_path())
                .map(|_| binding.metadata.clone())
        })
    });
    match bound {
        Some(metadata) => {
            if repository_directories(repository)? != metadata {
                return Err(Error::Validation { reason: REPOSITORY_METADATA_CHANGED.to_owned() });
            }
            Ok(metadata.gitdir)
        }
        None => repository.path().canonicalize().map_err(|error| Error::Repo {
            operation: REPOSITORY_METADATA_OPERATION,
            path: Some(repository.path().to_path_buf()),
            detail: error.to_string(),
        }),
    }
}

pub(crate) fn git_err(operation: &'static str, err: git2::Error) -> Error {
    Error::Git { operation, detail: err.message().to_string() }
}

pub(crate) fn observed_ref_target(
    repository: &Repository,
    name: &str,
    operation: &'static str,
) -> Result<Option<String>, Error> {
    match repository.find_reference(name) {
        Ok(reference) => Ok(reference.target().map(|oid| oid.to_string())),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(operation, error)),
    }
}

#[cfg(test)]
#[path = "../tests/unit/repository.rs"]
mod tests;

pub fn repository_identity(repo_path: &str) -> Result<std::path::PathBuf, Error> {
    const OPERATION: &str = "repository_identity";
    let repository = open_repository(repo_path)?;
    let directory = repository.path().canonicalize().map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(repository.path().to_path_buf()),
        detail: error.to_string(),
    })?;
    if !repository.is_worktree() {
        return Ok(directory);
    }
    let common =
        std::fs::read_to_string(directory.join("commondir")).map_err(|error| Error::Repo {
            operation: OPERATION,
            path: Some(directory.clone()),
            detail: error.to_string(),
        })?;
    let common = common.trim_end_matches(['\r', '\n']);
    if common.is_empty() {
        return Err(Error::Validation { reason: "worktree common directory is empty".to_string() });
    }
    let common = directory.join(common).canonicalize().map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(directory),
        detail: error.to_string(),
    })?;
    open_repository_directory(&common, OPERATION)?;
    Ok(common)
}

pub fn worktree_metadata_directory(repo_path: &str) -> Result<PathBuf, Error> {
    const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
    let metadata = repository_metadata(repo_path)?;
    let directory = metadata.gitdir();
    let common = metadata.common();
    let linked = directory != common;
    if linked && directory.parent() != Some(common.join(WORKTREE_ADMIN_DIRECTORY).as_path()) {
        return Err(Error::Validation {
            reason: "worktree metadata directory is outside the common worktrees directory"
                .to_owned(),
        });
    }
    Ok(directory.to_path_buf())
}
