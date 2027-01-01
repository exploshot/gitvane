use crate::caller_config::{GLOBAL_FILE, HOME};
use crate::validation::canonical_input_path;
#[cfg(not(target_os = "macos"))]
use git2::RepositoryOpenFlags;
use git2::{Config, ErrorCode, Repository, Worktree};
use shared_errors::Error;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const OWNER_RECORD_BYTES: usize = 4096;
const REFUSED_PREFIX: &str = "repository path '";
const REFUSED_SUFFIX: &str = "' is not owned by current user";
const HEAD_ENTRY: &str = "HEAD";
const CONFIG_ENTRY: &str = "config";
const BARE_REPOSITORY_ENTRIES: [&str; 3] = [HEAD_ENTRY, "objects", "refs"];
const CORE_WORKTREE_KEY: &str = "core.worktree";
const SAFE_PREFIX_SUFFIX: &str = "/*";
const TRUST_OPERATION: &str = "trust_folder";
const SAFE_DIRECTORY_KEY: &str = "safe.directory";
const MATCHES_NO_VALUE: &str = "a^";
const UNTRUSTABLE_FOLDER: &str = "a folder whose name is not UTF-8 cannot be added to Git settings";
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
const CORE_SYMLINKS_KEY: &str = "core.symlinks";

pub(crate) enum FirstParentTreeError {
    Parent(git2::Error),
    Tree(git2::Error),
}

pub(crate) fn first_parent_tree<'repo>(
    commit: &git2::Commit<'repo>,
) -> std::result::Result<Option<git2::Tree<'repo>>, FirstParentTreeError> {
    if commit.parent_count() == 0 {
        return Ok(None);
    }
    let parent = commit.parent(0).map_err(FirstParentTreeError::Parent)?;
    parent.tree().map(Some).map_err(FirstParentTreeError::Tree)
}

#[derive(Debug, Clone, Copy)]
enum MetadataCause {
    #[cfg(unix)]
    WriteGuardCheckoutDirectoryIdentity,
    #[cfg(unix)]
    WriteGuardGitdirIdentity,
    #[cfg(unix)]
    WriteGuardCommonDirectoryIdentity,
    #[cfg(unix)]
    WriteGuardObjectsDirectoryIdentity,
    BindingWorkdirMetadataIdentity,
    BoundRepositoryCommonPath,
    BoundRepositoryCommonIdentity,
    BoundRepositoryGitdirIdentity,
    BoundBareCheckoutKind,
    BoundBareCheckoutGitdirPath,
    BoundBareCheckoutGitdirIdentity,
    BoundRepositoryWorkdirMissing,
    BoundCheckoutWorkdirPath,
    BoundCheckoutWorkdirIdentity,
    BoundCheckoutGitdirPath,
    BoundCheckoutGitdirIdentity,
    BoundWorkdirPathIdentity,
    BoundWorkdirInodeIdentity,
    #[cfg(unix)]
    PinnedDescriptorDirectoryType,
    #[cfg(not(unix))]
    DirectoryIdentityPlatform,
    OpenedRepositoryBindingPath,
    #[cfg(not(target_os = "macos"))]
    PinnedRepositoryGitdirIdentity,
    #[cfg(not(target_os = "macos"))]
    PinnedRepositoryCommonIdentity,
    #[cfg(target_os = "macos")]
    PinnedCommonDirectoryIdentity,
    #[cfg(target_os = "macos")]
    PinnedHeadSize,
    #[cfg(target_os = "macos")]
    PinnedConfigFileIdentity,
    #[cfg(unix)]
    PinnedInputWorkdirIdentity,
    #[cfg(unix)]
    SelectedGitdirIdentity,
    #[cfg(unix)]
    GitEntryType,
    #[cfg(unix)]
    LinkedGitdirIdentity,
    #[cfg(target_os = "macos")]
    PinnedDirectoryIdentity,
    AdmittedCheckoutDirectoryIdentity,
    AdmittedCheckoutSymlink,
    AdmittedCheckoutPathIdentity,
    #[cfg(unix)]
    SequencerDirectoryIdentity,
    #[cfg(unix)]
    SequencerRepositoryWorktreeIdentity,
    #[cfg(unix)]
    SequencerRepositoryGitdirPath,
    #[cfg(unix)]
    SequencerRepositoryCommonPath,
    #[cfg(unix)]
    SequencerDirectoryIdentityAfterOperation,
    #[cfg(not(unix))]
    SequencerPlatform,
    RegisteredWorktreePathIdentity,
    RegisteredWorktreeGitdirMetadataIdentity,
    RegisteredWorktreeCommonMetadataIdentity,
    RegisteredWorktreeWorktreeMetadataIdentity,
    RegisteredWorktreeCommonIdentity,
    #[cfg(unix)]
    RegisteredWorktreeDirectoryIdentityAfterOperation,
    WorktreeBindingGitdirMetadataIdentity,
    WorktreeBindingCommonMetadataIdentity,
    WorktreeBindingWorktreeMetadataIdentity,
    WorktreeBindingPath,
    WorktreeBindingDirectoryIdentity,
    SubprocessGitdirMetadataIdentity,
    SubprocessCommonMetadataIdentity,
    SubprocessWorktreeMetadataIdentity,
}

#[derive(Clone, Copy)]
enum MetadataMismatchContext {
    RegisteredWorktree,
    WorktreeBinding,
    Subprocess,
}

#[derive(Clone, Copy)]
enum MetadataMismatchRole {
    GitDirectory,
    CommonDirectory,
    Worktree,
}

#[derive(Clone, Copy)]
enum MetadataPathRole {
    GitDirectory,
    CommonDirectory,
    Worktree,
    #[cfg(unix)]
    ObjectsDirectory,
    #[cfg(unix)]
    GitDirectoryEntry,
    #[cfg(target_os = "macos")]
    HeadFile,
    #[cfg(target_os = "macos")]
    ConfigFile,
    #[cfg(target_os = "macos")]
    PinnedDirectory,
    #[cfg(unix)]
    PinnedDirectoryDescriptor,
    #[cfg(not(unix))]
    Directory,
}

impl MetadataPathRole {
    fn description(self) -> &'static str {
        match self {
            Self::GitDirectory => "Git directory",
            Self::CommonDirectory => "common directory",
            Self::Worktree => "worktree",
            #[cfg(unix)]
            Self::ObjectsDirectory => "objects directory",
            #[cfg(unix)]
            Self::GitDirectoryEntry => "Git directory entry",
            #[cfg(target_os = "macos")]
            Self::HeadFile => "HEAD file",
            #[cfg(target_os = "macos")]
            Self::ConfigFile => "config file",
            #[cfg(target_os = "macos")]
            Self::PinnedDirectory => "pinned directory",
            #[cfg(unix)]
            Self::PinnedDirectoryDescriptor => "pinned directory descriptor",
            #[cfg(not(unix))]
            Self::Directory => "directory",
        }
    }
}

impl MetadataCause {
    fn path_role(self) -> MetadataPathRole {
        match self {
            #[cfg(unix)]
            Self::WriteGuardObjectsDirectoryIdentity => MetadataPathRole::ObjectsDirectory,
            Self::BoundRepositoryGitdirIdentity
            | Self::BoundBareCheckoutGitdirPath
            | Self::BoundBareCheckoutGitdirIdentity
            | Self::BoundCheckoutGitdirPath
            | Self::BoundCheckoutGitdirIdentity
            | Self::RegisteredWorktreeGitdirMetadataIdentity
            | Self::WorktreeBindingGitdirMetadataIdentity
            | Self::SubprocessGitdirMetadataIdentity => MetadataPathRole::GitDirectory,
            #[cfg(unix)]
            Self::WriteGuardGitdirIdentity
            | Self::SelectedGitdirIdentity
            | Self::LinkedGitdirIdentity
            | Self::SequencerRepositoryGitdirPath => MetadataPathRole::GitDirectory,
            #[cfg(not(target_os = "macos"))]
            Self::PinnedRepositoryGitdirIdentity => MetadataPathRole::GitDirectory,
            Self::BoundRepositoryCommonPath
            | Self::BoundRepositoryCommonIdentity
            | Self::RegisteredWorktreeCommonMetadataIdentity
            | Self::RegisteredWorktreeCommonIdentity
            | Self::WorktreeBindingCommonMetadataIdentity
            | Self::SubprocessCommonMetadataIdentity => MetadataPathRole::CommonDirectory,
            #[cfg(unix)]
            Self::WriteGuardCommonDirectoryIdentity | Self::SequencerRepositoryCommonPath => {
                MetadataPathRole::CommonDirectory
            }
            #[cfg(target_os = "macos")]
            Self::PinnedCommonDirectoryIdentity => MetadataPathRole::CommonDirectory,
            #[cfg(not(target_os = "macos"))]
            Self::PinnedRepositoryCommonIdentity => MetadataPathRole::CommonDirectory,
            Self::BindingWorkdirMetadataIdentity
            | Self::BoundBareCheckoutKind
            | Self::BoundRepositoryWorkdirMissing
            | Self::BoundCheckoutWorkdirPath
            | Self::BoundCheckoutWorkdirIdentity
            | Self::BoundWorkdirPathIdentity
            | Self::BoundWorkdirInodeIdentity
            | Self::OpenedRepositoryBindingPath
            | Self::AdmittedCheckoutDirectoryIdentity
            | Self::AdmittedCheckoutSymlink
            | Self::AdmittedCheckoutPathIdentity
            | Self::RegisteredWorktreePathIdentity
            | Self::RegisteredWorktreeWorktreeMetadataIdentity
            | Self::WorktreeBindingWorktreeMetadataIdentity
            | Self::WorktreeBindingPath
            | Self::WorktreeBindingDirectoryIdentity
            | Self::SubprocessWorktreeMetadataIdentity => MetadataPathRole::Worktree,
            #[cfg(unix)]
            Self::WriteGuardCheckoutDirectoryIdentity
            | Self::PinnedInputWorkdirIdentity
            | Self::SequencerDirectoryIdentity
            | Self::SequencerRepositoryWorktreeIdentity
            | Self::SequencerDirectoryIdentityAfterOperation
            | Self::RegisteredWorktreeDirectoryIdentityAfterOperation => MetadataPathRole::Worktree,
            #[cfg(not(unix))]
            Self::SequencerPlatform => MetadataPathRole::Worktree,
            #[cfg(unix)]
            Self::PinnedDescriptorDirectoryType => MetadataPathRole::PinnedDirectoryDescriptor,
            #[cfg(not(unix))]
            Self::DirectoryIdentityPlatform => MetadataPathRole::Directory,
            #[cfg(target_os = "macos")]
            Self::PinnedHeadSize => MetadataPathRole::HeadFile,
            #[cfg(target_os = "macos")]
            Self::PinnedConfigFileIdentity => MetadataPathRole::ConfigFile,
            #[cfg(unix)]
            Self::GitEntryType => MetadataPathRole::GitDirectoryEntry,
            #[cfg(target_os = "macos")]
            Self::PinnedDirectoryIdentity => MetadataPathRole::PinnedDirectory,
        }
    }
}

fn metadata_changed(cause: MetadataCause, path: &Path) -> Error {
    Error::RepositoryMetadataChanged {
        role: cause.path_role().description(),
        path: path.to_path_buf(),
    }
}

fn metadata_mismatch_changed(
    context: MetadataMismatchContext,
    role: MetadataMismatchRole,
    path: &Path,
) -> Error {
    let cause = match (context, role) {
        (MetadataMismatchContext::RegisteredWorktree, MetadataMismatchRole::GitDirectory) => {
            MetadataCause::RegisteredWorktreeGitdirMetadataIdentity
        }
        (MetadataMismatchContext::RegisteredWorktree, MetadataMismatchRole::CommonDirectory) => {
            MetadataCause::RegisteredWorktreeCommonMetadataIdentity
        }
        (MetadataMismatchContext::RegisteredWorktree, MetadataMismatchRole::Worktree) => {
            MetadataCause::RegisteredWorktreeWorktreeMetadataIdentity
        }
        (MetadataMismatchContext::WorktreeBinding, MetadataMismatchRole::GitDirectory) => {
            MetadataCause::WorktreeBindingGitdirMetadataIdentity
        }
        (MetadataMismatchContext::WorktreeBinding, MetadataMismatchRole::CommonDirectory) => {
            MetadataCause::WorktreeBindingCommonMetadataIdentity
        }
        (MetadataMismatchContext::WorktreeBinding, MetadataMismatchRole::Worktree) => {
            MetadataCause::WorktreeBindingWorktreeMetadataIdentity
        }
        (MetadataMismatchContext::Subprocess, MetadataMismatchRole::GitDirectory) => {
            MetadataCause::SubprocessGitdirMetadataIdentity
        }
        (MetadataMismatchContext::Subprocess, MetadataMismatchRole::CommonDirectory) => {
            MetadataCause::SubprocessCommonMetadataIdentity
        }
        (MetadataMismatchContext::Subprocess, MetadataMismatchRole::Worktree) => {
            MetadataCause::SubprocessWorktreeMetadataIdentity
        }
    };
    metadata_changed(cause, path)
}

fn repository_metadata_mismatch(
    context: MetadataMismatchContext,
    actual: &RepositoryMetadata,
    expected: &RepositoryMetadata,
    workdir: Option<&Path>,
    expected_workdir: &Path,
) -> Result<(), Error> {
    if actual.gitdir != expected.gitdir || actual.gitdir_identity != expected.gitdir_identity {
        return Err(metadata_mismatch_changed(
            context,
            MetadataMismatchRole::GitDirectory,
            actual.gitdir(),
        ));
    }
    if actual.common != expected.common || actual.common_identity != expected.common_identity {
        return Err(metadata_mismatch_changed(
            context,
            MetadataMismatchRole::CommonDirectory,
            actual.common(),
        ));
    }
    if actual.workdir_identity != expected.workdir_identity {
        let checked_workdir = match workdir {
            Some(path) => path,
            None => expected_workdir,
        };
        return Err(metadata_mismatch_changed(
            context,
            MetadataMismatchRole::Worktree,
            checked_workdir,
        ));
    }
    Ok(())
}

const OPEN_OPERATION: &str = "open";
#[cfg(unix)]
const FD_DIRECTORY_PREFIX: &str = "/dev/fd";
const INDEX_FILE_NAME: &str = "index";
#[cfg(unix)]
const OBJECTS_DIRECTORY_NAME: &str = "objects";
const GIT_DIRECTORY_ENTRY: &str = ".git";
const GIT_DIRECTORY_POINTER_PREFIX: &str = "gitdir:";
const EXTERNAL_INDEX_UNSUPPORTED: &str = "conflict resolution does not support an external index";
#[cfg(unix)]
const PINNED_REPOSITORY_BINDING_REQUIRED: &str = "pinned repository requires a binding";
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

pub(crate) fn index_path(repo: &Repository) -> PathBuf {
    let selected = REPOSITORY_SELECTION
        .get()
        .filter(|selection| repo.workdir() == Some(selection.root.as_path()))
        .and_then(|selection| selection.index_file.clone());
    match selected {
        Some(selected) => selected,
        None => repo.path().join(INDEX_FILE_NAME),
    }
}

pub(crate) fn caller_selected_git_dir(repo: &Repository) -> bool {
    REPOSITORY_SELECTION.get().is_some_and(|selection| {
        selection.git_dir.is_some() && repo.workdir() == Some(selection.root.as_path())
    })
}

#[derive(Clone)]
pub(crate) struct RepositoryBinding {
    workdir: PathBuf,
    resolved_workdir: PathBuf,
    workdir_identity: RepositoryFileIdentity,
    metadata: RepositoryMetadata,
}

#[cfg(unix)]
pub(crate) struct LinkedWorktreeWriteGuard {
    workdir: PathBuf,
    workdir_pin: std::fs::File,
    gitdir: PathBuf,
    gitdir_pin: std::fs::File,
    common: PathBuf,
    common_pin: std::fs::File,
    objects: PathBuf,
    objects_pin: std::fs::File,
}

#[cfg(unix)]
impl LinkedWorktreeWriteGuard {
    pub(crate) fn new(repository: &Repository) -> Result<Self, Error> {
        let workdir = repository
            .workdir()
            .ok_or_else(|| Error::Validation { reason: WORKDIR_REQUIRED.to_owned() })?;
        let metadata = repository_directories(repository)?;
        let guard = Self {
            workdir: workdir.to_path_buf(),
            workdir_pin: pin_directory(workdir)?,
            gitdir: metadata.gitdir.clone(),
            gitdir_pin: pin_directory(&metadata.gitdir)?,
            common: metadata.common.clone(),
            common_pin: pin_directory(&metadata.common)?,
            objects: metadata.common.join(OBJECTS_DIRECTORY_NAME),
            objects_pin: pin_directory(&metadata.common.join(OBJECTS_DIRECTORY_NAME))?,
        };
        guard.verify()?;
        verify_worktree_binding(workdir, repository)?;
        Ok(guard)
    }

    pub(crate) fn verify(&self) -> Result<(), Error> {
        for (path, pin, cause) in [
            (&self.workdir, &self.workdir_pin, MetadataCause::WriteGuardCheckoutDirectoryIdentity),
            (&self.gitdir, &self.gitdir_pin, MetadataCause::WriteGuardGitdirIdentity),
            (&self.common, &self.common_pin, MetadataCause::WriteGuardCommonDirectoryIdentity),
            (&self.objects, &self.objects_pin, MetadataCause::WriteGuardObjectsDirectoryIdentity),
        ] {
            if directory_identity(path)? != file_identity(pin)? {
                return Err(metadata_changed(cause, path.as_path()));
            }
        }
        Ok(())
    }

    pub(crate) fn checkout_path(&self) -> Result<PathBuf, Error> {
        pinned_directory_path(&self.workdir_pin)
    }

    pub(crate) fn confirm_checkout_path(&self, path: &Path) -> Result<(), Error> {
        confirm_pinned_directory_path(&self.workdir_pin, path)
    }

    pub(crate) fn workdir_pin(&self) -> &std::fs::File {
        &self.workdir_pin
    }

    pub(crate) fn matches_workdir_pin(&self, pin: &std::fs::File) -> Result<bool, Error> {
        Ok(file_identity(&self.workdir_pin)? == file_identity(pin)?)
    }

    pub(crate) fn attach_index(&self, repository: &Repository) -> Result<(), Error> {
        self.verify()?;
        let selected = repository.index().map_err(|error| git_err(INDEX_OPERATION, error))?;
        let default_index = self.gitdir.join(INDEX_FILE_NAME);
        if selected.path() != Some(default_index.as_path()) {
            return Err(Error::Validation { reason: EXTERNAL_INDEX_UNSUPPORTED.to_owned() });
        }
        let path = pinned_directory_path(&self.gitdir_pin)?;
        let mut index = git2::Index::open(&path.join(INDEX_FILE_NAME))
            .map_err(|error| git_err(INDEX_OPERATION, error))?;
        repository.set_index(&mut index).map_err(|error| git_err(INDEX_OPERATION, error))?;
        confirm_pinned_directory_path(&self.gitdir_pin, &path)?;
        self.verify()
    }

    pub(crate) fn attach_object_database(&self, repository: &Repository) -> Result<(), Error> {
        self.verify()?;
        let path = pinned_directory_path(&self.objects_pin)?;
        let odb = git2::Odb::open_ext(&path, repository.object_format())
            .map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
        repository.set_odb(&odb).map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
        confirm_pinned_directory_path(&self.objects_pin, &path)?;
        self.verify()
    }
}

#[cfg(unix)]
fn pin_directory(path: &Path) -> Result<std::fs::File, Error> {
    let pin = std::fs::File::open(path).map_err(|error| repository_directory_error(path, error))?;
    file_identity(&pin)?;
    Ok(pin)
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
    workdir_identity: Option<RepositoryFileIdentity>,
    git_file: Option<AdmissionFile>,
    commondir_file: AdmissionFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AdmissionFile {
    Absent,
    NotAFile,
    Link(PathBuf),
    Bytes(Vec<u8>),
}

const MAX_ADMISSION_FILE_BYTES: u64 = 4096;
const COMMONDIR_FILE_NAME: &str = "commondir";
const WORKTREES_DIRECTORY_NAME: &str = "worktrees";
const WORKTREE_BACK_POINTER_FILE_NAME: &str = "gitdir";

pub fn linked_worktree_registration_intact(common: &Path, workdir: &Path) -> Result<bool, Error> {
    let AdmissionFile::Link(administrative) = workdir_git_file(workdir)? else {
        return Ok(false);
    };
    if administrative.parent() != Some(common.join(WORKTREES_DIRECTORY_NAME).as_path()) {
        return Ok(false);
    }
    let AdmissionFile::Bytes(bytes) =
        admission_file(&administrative.join(WORKTREE_BACK_POINTER_FILE_NAME))?
    else {
        return Ok(false);
    };
    let Ok(text) = std::str::from_utf8(&bytes) else { return Ok(false) };
    let pointer = workdir.join(GIT_DIRECTORY_ENTRY);
    Ok(matches!(
        (administrative.join(text.trim_end()).canonicalize(), pointer.canonicalize()),
        (Ok(recorded), Ok(actual)) if recorded == actual
    ))
}

impl RepositoryMetadata {
    pub fn unchanged_on_disk(&self, workdir: &Path) -> Result<bool, Error> {
        let workdir_unchanged = match self.workdir_identity {
            Some(identity) => {
                directory_identity(workdir)? == identity
                    && Some(workdir_git_file(workdir)?) == self.git_file
            }
            None => true,
        };
        Ok(workdir_unchanged
            && canonical_directory(&self.gitdir)? == self.gitdir
            && canonical_directory(&self.common)? == self.common
            && admission_file(&self.gitdir.join(COMMONDIR_FILE_NAME))? == self.commondir_file
            && directory_identity(&self.gitdir)? == self.gitdir_identity
            && directory_identity(&self.common)? == self.common_identity)
    }

    #[cfg(unix)]
    pub fn matches_gitdir_directory(&self, directory: &std::fs::File) -> Result<bool, Error> {
        let metadata = directory
            .metadata()
            .map_err(|error| repository_directory_error(&self.gitdir, error))?;
        Ok(metadata.dev() == self.gitdir_identity.device
            && metadata.ino() == self.gitdir_identity.inode)
    }

    #[cfg(unix)]
    pub fn matches_common_directory(&self, directory: &std::fs::File) -> Result<bool, Error> {
        let metadata = directory
            .metadata()
            .map_err(|error| repository_directory_error(&self.common, error))?;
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
    static READ_REPOSITORIES: RefCell<HashMap<PathBuf, Rc<Repository>>> = RefCell::new(HashMap::new());
    static READ_OPEN_TIME: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

struct RestoreBinding(Option<RepositoryBinding>);

impl Drop for RestoreBinding {
    fn drop(&mut self) {
        REPOSITORY_BINDING.with(|binding| {
            binding.replace(self.0.take());
        });
    }
}

pub fn with_child_repository_binding<T>(
    child_workdir: &str,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let _restore = RestoreBinding(REPOSITORY_BINDING.with(|binding| binding.replace(None)));
    let metadata = repository_metadata(child_workdir)?;
    with_repository_binding(Path::new(child_workdir), &metadata, operation)
}

pub fn with_repository_binding<T>(
    workdir: &Path,
    metadata: &RepositoryMetadata,
    operation: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let resolved_workdir =
        workdir.canonicalize().map_err(|error| repository_directory_error(workdir, error))?;
    let workdir_identity = directory_identity(workdir)?;
    if metadata.workdir_identity != Some(workdir_identity)
        && !(metadata.workdir_identity.is_none() && metadata.gitdir == resolved_workdir)
    {
        return Err(metadata_changed(MetadataCause::BindingWorkdirMetadataIdentity, workdir));
    }
    let current = RepositoryBinding {
        workdir: workdir.to_path_buf(),
        resolved_workdir,
        workdir_identity,
        metadata: metadata.clone(),
    };
    let restore = RestoreBinding(REPOSITORY_BINDING.with(|binding| binding.replace(Some(current))));
    let result = operation();
    drop(restore);
    result
}

fn validate_bound_repository(
    repository: &Repository,
    binding: &RepositoryBinding,
    requested_path: &Path,
) -> Result<(), Error> {
    validate_bound_workdir(binding)?;
    let metadata = repository_directories(repository)?;
    if metadata.common != binding.metadata.common {
        return Err(metadata_changed(MetadataCause::BoundRepositoryCommonPath, metadata.common()));
    }
    if metadata.common_identity != binding.metadata.common_identity {
        return Err(metadata_changed(
            MetadataCause::BoundRepositoryCommonIdentity,
            metadata.common(),
        ));
    }
    if metadata.gitdir == binding.metadata.gitdir
        && metadata.gitdir_identity != binding.metadata.gitdir_identity
    {
        return Err(metadata_changed(
            MetadataCause::BoundRepositoryGitdirIdentity,
            metadata.gitdir(),
        ));
    }
    let requested_checkout = requested_path
        .canonicalize()
        .map_err(|error| repository_directory_error(requested_path, error))?
        == binding.resolved_workdir;
    if requested_checkout && binding.metadata.workdir_identity.is_none() {
        if !repository.is_bare() || repository.workdir().is_some() {
            return Err(metadata_changed(MetadataCause::BoundBareCheckoutKind, requested_path));
        }
        if metadata.gitdir != binding.metadata.gitdir {
            return Err(metadata_changed(
                MetadataCause::BoundBareCheckoutGitdirPath,
                metadata.gitdir(),
            ));
        }
        if metadata.gitdir_identity != binding.metadata.gitdir_identity {
            return Err(metadata_changed(
                MetadataCause::BoundBareCheckoutGitdirIdentity,
                metadata.gitdir(),
            ));
        }
        return Ok(());
    }
    if requested_checkout || metadata.workdir_identity == Some(binding.workdir_identity) {
        let opened_workdir = repository
            .workdir()
            .ok_or_else(|| {
                metadata_changed(MetadataCause::BoundRepositoryWorkdirMissing, requested_path)
            })?
            .canonicalize()
            .map_err(|error| {
                repository_directory_error(binding.resolved_workdir.as_path(), error)
            })?;
        if opened_workdir != binding.resolved_workdir {
            return Err(metadata_changed(MetadataCause::BoundCheckoutWorkdirPath, &opened_workdir));
        }
        if metadata.workdir_identity != Some(binding.workdir_identity) {
            return Err(metadata_changed(
                MetadataCause::BoundCheckoutWorkdirIdentity,
                &opened_workdir,
            ));
        }
        if metadata.gitdir != binding.metadata.gitdir {
            return Err(metadata_changed(
                MetadataCause::BoundCheckoutGitdirPath,
                metadata.gitdir(),
            ));
        }
        if metadata.gitdir_identity != binding.metadata.gitdir_identity {
            return Err(metadata_changed(
                MetadataCause::BoundCheckoutGitdirIdentity,
                metadata.gitdir(),
            ));
        }
    }
    Ok(())
}

fn validate_repository_binding(repository: &Repository, path: &Path) -> Result<(), Error> {
    REPOSITORY_BINDING.with(|binding| -> Result<(), Error> {
        let binding = binding.borrow();
        if let Some(binding) = binding.as_ref() {
            validate_bound_repository(repository, binding, path)?;
        }
        Ok(())
    })
}

fn validate_bound_workdir(binding: &RepositoryBinding) -> Result<(), Error> {
    let resolved = binding
        .workdir
        .canonicalize()
        .map_err(|error| repository_directory_error(&binding.workdir, error))?;
    if resolved != binding.resolved_workdir {
        return Err(metadata_changed(MetadataCause::BoundWorkdirPathIdentity, &binding.workdir));
    }
    if directory_identity(&binding.workdir)? != binding.workdir_identity {
        return Err(metadata_changed(MetadataCause::BoundWorkdirInodeIdentity, &binding.workdir));
    }
    Ok(())
}

pub fn repository_metadata(repo_path: &str) -> Result<RepositoryMetadata, Error> {
    let repository = open_repository(repo_path)?;
    repository_metadata_result(repo_path, repository_directories(&repository))
}

#[cfg(unix)]
pub fn repository_metadata_with_common_pin(
    repo_path: &str,
) -> Result<(RepositoryMetadata, std::fs::File), Error> {
    let repository = open_repository(repo_path)?;
    repository_metadata_result(repo_path, repository_directories_with_common_pin(&repository))
}

fn repository_metadata_result<T>(repo_path: &str, result: Result<T, Error>) -> Result<T, Error> {
    result.map_err(|error| match error {
        Error::Validation { .. } => {
            Error::RepositoryPathUnavailable { path: PathBuf::from(repo_path) }
        }
        other => other,
    })
}

fn repository_directories(repository: &Repository) -> Result<RepositoryMetadata, Error> {
    #[cfg(unix)]
    return repository_directories_with_common_pin(repository).map(|(metadata, _)| metadata);
    #[cfg(not(unix))]
    {
        let gitdir = canonical_directory(repository.path())?;
        let common = canonical_directory(repository.commondir())?;
        Ok(RepositoryMetadata {
            gitdir_identity: directory_identity(&gitdir)?,
            common_identity: directory_identity(&common)?,
            workdir_identity: repository.workdir().map(directory_identity).transpose()?,
            git_file: repository.workdir().map(workdir_git_file).transpose()?,
            commondir_file: admission_file(&gitdir.join(COMMONDIR_FILE_NAME))?,
            gitdir,
            common,
        })
    }
}

#[cfg(unix)]
fn repository_directories_with_common_pin(
    repository: &Repository,
) -> Result<(RepositoryMetadata, std::fs::File), Error> {
    let gitdir = canonical_directory(repository.path())?;
    let common = canonical_directory(repository.commondir())?;
    let gitdir_file =
        std::fs::File::open(&gitdir).map_err(|error| repository_directory_error(&gitdir, error))?;
    let common_file =
        std::fs::File::open(&common).map_err(|error| repository_directory_error(&common, error))?;
    let metadata = RepositoryMetadata {
        gitdir_identity: file_identity(&gitdir_file)?,
        common_identity: file_identity(&common_file)?,
        workdir_identity: repository.workdir().map(directory_identity).transpose()?,
        git_file: repository.workdir().map(workdir_git_file).transpose()?,
        commondir_file: admission_file(&gitdir.join(COMMONDIR_FILE_NAME))?,
        gitdir,
        common,
    };
    Ok((metadata, common_file))
}

fn canonical_directory(path: &Path) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|error| repository_directory_error(path, error))
}

fn workdir_git_file(workdir: &Path) -> Result<AdmissionFile, Error> {
    match admission_file(&workdir.join(GIT_DIRECTORY_ENTRY))? {
        AdmissionFile::Bytes(bytes) => gitdir_link(workdir, bytes),
        other => Ok(other),
    }
}

fn gitdir_link(workdir: &Path, bytes: Vec<u8>) -> Result<AdmissionFile, Error> {
    let target = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| text.strip_prefix(GIT_DIRECTORY_POINTER_PREFIX));
    match target {
        Some(target) => canonical_directory(&workdir.join(target.trim())).map(AdmissionFile::Link),
        None => Ok(AdmissionFile::Bytes(bytes)),
    }
}

fn admission_file(entry: &Path) -> Result<AdmissionFile, Error> {
    use std::io::Read;
    let kind = match std::fs::symlink_metadata(entry) {
        Ok(kind) => kind,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AdmissionFile::Absent);
        }
        Err(error) => return Err(repository_directory_error(entry, error)),
    };
    if kind.is_symlink() {
        return std::fs::read_link(entry)
            .map(AdmissionFile::Link)
            .map_err(|error| repository_directory_error(entry, error));
    }
    if !kind.is_file() {
        return Ok(AdmissionFile::NotAFile);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(entry)
        .and_then(|file| file.take(MAX_ADMISSION_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| repository_directory_error(entry, error))?;
    if bytes.len() as u64 > MAX_ADMISSION_FILE_BYTES {
        return Err(Error::RepositoryPathUnavailable { path: entry.to_path_buf() });
    }
    Ok(AdmissionFile::Bytes(bytes))
}

#[cfg(unix)]
fn directory_identity(path: &Path) -> Result<RepositoryFileIdentity, Error> {
    let file =
        std::fs::File::open(path).map_err(|error| repository_directory_error(path, error))?;
    file_identity(&file)
}

pub(crate) fn repository_directory_error(path: &Path, error: std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            Error::RepositoryPathUnavailable { path: path.to_path_buf() }
        }
        std::io::ErrorKind::PermissionDenied => Error::PreviewSourceUnavailable {
            path: path.to_path_buf(),
            reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
        },
        _ => Error::Repo {
            operation: REPOSITORY_METADATA_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        },
    }
}

#[cfg(unix)]
fn file_identity(file: &std::fs::File) -> Result<RepositoryFileIdentity, Error> {
    let metadata = file.metadata().map_err(|error| Error::Repo {
        operation: REPOSITORY_METADATA_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    if !metadata.is_dir() {
        return Err(metadata_changed(
            MetadataCause::PinnedDescriptorDirectoryType,
            &pinned_descriptor_path(file),
        ));
    }
    Ok(RepositoryFileIdentity { device: metadata.dev(), inode: metadata.ino() })
}

#[cfg(unix)]
fn pinned_descriptor_path(file: &std::fs::File) -> PathBuf {
    Path::new(FD_DIRECTORY_PREFIX).join(file.as_raw_fd().to_string())
}

#[cfg(not(unix))]
fn directory_identity(_path: &Path) -> Result<RepositoryFileIdentity, Error> {
    Err(metadata_changed(MetadataCause::DirectoryIdentityPlatform, _path))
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
        let mut repository =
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
    let found = Repository::open_ext(start, flags, &ceilings);
    let stop = match &found {
        Ok(repository) => Some(match repository.workdir() {
            Some(root) => root,
            None => repository.path(),
        }),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(_) => return found.map_err(|error| discovery_git_error(start, error)),
    };
    if let Some(hidden) = discover_hidden(start, stop, &ceilings)? {
        return Ok(hidden);
    }
    found.map_err(|error| discovery_git_error(start, error))
}

fn discover_hidden(
    start: &Path,
    stop: Option<&Path>,
    ceilings: &[&OsStr],
) -> Result<Option<Repository>, Error> {
    let canonical =
        |path: &Path| path.canonicalize().map_err(|error| repository_directory_error(path, error));
    if !start.exists() {
        return Ok(None);
    }
    let stop = stop.map(canonical).transpose()?;
    let start = canonical(start)?;
    for folder in start.ancestors() {
        if stop.as_deref() == Some(folder)
            || folder != start && ceilings.contains(&folder.as_os_str())
        {
            break;
        }
        if let Some(git_directory) = engine_shared::hidden_git_directory(folder)? {
            return open_hidden(folder, &git_directory).map(Some);
        }
    }
    Ok(None)
}

fn hidden_repository(
    folder: &Path,
    error: git2::Error,
    explained: impl FnOnce(git2::Error) -> Error,
) -> Result<Repository, Error> {
    if error.code() == ErrorCode::NotFound
        && let Some(git_directory) = engine_shared::hidden_git_directory(folder)?
    {
        return open_hidden(folder, &git_directory);
    }
    Err(explained(error))
}

fn open_hidden(folder: &Path, git_directory: &Path) -> Result<Repository, Error> {
    let opened = Repository::open(git_directory).and_then(|mut repository| {
        repository.set_workdir(folder, false)?;
        Ok(repository)
    });
    let repository = opened.map_err(|error| match error.code() {
        ErrorCode::Owner => foreign_owner(folder, &error),
        _ => git_err(OPEN_OPERATION, error),
    })?;
    crate::own_head::detach_index(&repository)?;
    Ok(repository)
}

fn foreign_owner(start: &Path, error: &git2::Error) -> Error {
    let refused = error
        .message()
        .strip_prefix(REFUSED_PREFIX)
        .and_then(|message| message.strip_suffix(REFUSED_SUFFIX))
        .map(Path::new);
    let Some(refused) = refused else {
        return git_err(DISCOVER_OPERATION, git2::Error::from_str(error.message()));
    };
    let owner = match std::fs::symlink_metadata(refused) {
        Ok(metadata) => owner_name(metadata.uid()),
        Err(error) => return repository_directory_error(refused, error),
    };
    match trustable_folder(start, refused) {
        Ok(trust) => Error::RepositoryForeignOwner { path: refused.to_path_buf(), owner, trust },
        Err(error) => error,
    }
}

pub fn trustable_folder(start: &Path, refused: &Path) -> Result<Option<PathBuf>, Error> {
    let start = start.canonicalize().map_err(|error| repository_directory_error(start, error))?;
    for folder in start.ancestors() {
        let git_entry = folder.join(GIT_DIRECTORY_ENTRY);
        let allowed = |found: bool| {
            Ok((found && trusted_value(folder).is_some()).then(|| folder.to_path_buf()))
        };
        if git_entry.is_file() {
            return Ok(None);
        }
        if git_entry.join(HEAD_ENTRY).exists() {
            let failed = |error| git_err(TRUST_OPERATION, error);
            let config = git2::Config::open(&git_entry.join(CONFIG_ENTRY)).map_err(failed)?;
            return match config.get_entry(CORE_WORKTREE_KEY) {
                Ok(_) => Ok(None),
                Err(error) if error.code() == ErrorCode::NotFound => {
                    allowed(refused == folder || refused == git_entry)
                }
                Err(error) => Err(failed(error)),
            };
        }
        if folder.file_name() != Some(OsStr::new(GIT_DIRECTORY_ENTRY))
            && BARE_REPOSITORY_ENTRIES.iter().all(|entry| folder.join(entry).exists())
        {
            return allowed(refused == folder);
        }
    }
    Ok(None)
}

fn trusted_value(folder: &Path) -> Option<&str> {
    folder.to_str().filter(|value| {
        folder.is_absolute()
            && !value.ends_with(SAFE_PREFIX_SUFFIX)
            && !value.contains(['\n', '\r'])
    })
}

fn owner_name(uid: u32) -> String {
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer: [libc::c_char; OWNER_RECORD_BYTES] = [0; OWNER_RECORD_BYTES];
    let mut found = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(uid, record.as_mut_ptr(), buffer.as_mut_ptr(), buffer.len(), &mut found)
    };
    if status != 0 || found.is_null() {
        return format!("user id {uid}");
    }
    let name = unsafe { std::ffi::CStr::from_ptr((*found).pw_name) };
    name.to_string_lossy().into_owned()
}

fn global_config_file() -> Result<PathBuf, Error> {
    match Config::find_global() {
        Err(error) if error.code() == ErrorCode::NotFound => std::env::var_os(HOME)
            .map(|home| PathBuf::from(home).join(GLOBAL_FILE))
            .ok_or_else(|| git_err(TRUST_OPERATION, error)),
        result => result.map_err(|error| git_err(TRUST_OPERATION, error)),
    }
}

pub fn trust_folder(folder: &Path) -> Result<(), Error> {
    let value = trusted_value(folder)
        .ok_or_else(|| Error::Validation { reason: UNTRUSTABLE_FOLDER.to_owned() })?;
    let failed = |error| git_err(TRUST_OPERATION, error);
    let file = global_config_file()?;
    let mut global = git2::Config::open(&file).map_err(failed)?;
    let mut present = false;
    match global.multivar(SAFE_DIRECTORY_KEY, None) {
        Ok(entries) => entries
            .for_each(|entry| {
                present = entry.has_value()
                    && !entry.value_bytes().is_empty()
                    && (present || entry.value_bytes() == value.as_bytes());
            })
            .map_err(failed)?,
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(failed(error)),
    }
    if present {
        return Ok(());
    }
    global.set_multivar(SAFE_DIRECTORY_KEY, MATCHES_NO_VALUE, value).map_err(failed)
}

fn discovery_git_error(start: &Path, error: git2::Error) -> Error {
    if error.code() == ErrorCode::Owner {
        return foreign_owner(start, &error);
    }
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

const READ_REPOSITORY_CACHE_CAPACITY: usize = 32;
const READ_REPOSITORY_CACHE_UNAVAILABLE: &str = "read repository cache is unavailable";

pub(crate) fn with_read_repository<T>(
    repo_path: &str,
    operation: impl FnOnce(&Repository) -> Result<T, Error>,
) -> Result<T, Error> {
    let path = canonical_input_path(repo_path)?;
    with_admitted_worktree(Path::new(repo_path), OPEN_OPERATION, || {
        let bound = REPOSITORY_BINDING.with(|binding| binding.borrow().is_some());
        if !bound {
            let repository = open_repository_at(&path)?;
            return operation(&repository);
        }
        let cached = READ_REPOSITORIES.with(|repositories| {
            let repositories = repositories.try_borrow().map_err(|_| Error::Repo {
                operation: OPEN_OPERATION,
                path: Some(path.clone()),
                detail: READ_REPOSITORY_CACHE_UNAVAILABLE.to_owned(),
            })?;
            Ok::<_, Error>(repositories.get(&path).cloned())
        })?;
        let cached = match cached {
            Some(repository) => {
                let head_path = repository.path().join("HEAD");
                let validation = std::fs::metadata(&head_path)
                    .map_err(|error| Error::Repo {
                        operation: OPEN_OPERATION,
                        path: Some(head_path),
                        detail: error.to_string(),
                    })
                    .and_then(|_| {
                        REPOSITORY_BINDING.with(|binding| {
                            let binding = binding.borrow();
                            let binding = binding.as_ref().ok_or_else(|| Error::Validation {
                                reason: "read repository binding is missing".to_owned(),
                            })?;
                            validate_bound_repository(&repository, binding, &path)
                        })
                    });
                if validation.is_err() {
                    READ_REPOSITORIES.with(|repositories| {
                        let mut repositories =
                            repositories.try_borrow_mut().map_err(|_| Error::Repo {
                                operation: OPEN_OPERATION,
                                path: Some(path.clone()),
                                detail: READ_REPOSITORY_CACHE_UNAVAILABLE.to_owned(),
                            })?;
                        repositories.remove(&path);
                        Ok::<_, Error>(())
                    })?;
                    None
                } else {
                    Some(repository)
                }
            }
            None => None,
        };
        let repository = match cached {
            Some(repository) => repository,
            None => {
                let repository = Rc::new(open_repository_at(&path)?);
                if crate::own_head::is_borrowed(&repository) {
                    return operation(&repository);
                }
                READ_REPOSITORIES.with(|repositories| {
                    let mut repositories =
                        repositories.try_borrow_mut().map_err(|_| Error::Repo {
                            operation: OPEN_OPERATION,
                            path: Some(path.clone()),
                            detail: READ_REPOSITORY_CACHE_UNAVAILABLE.to_owned(),
                        })?;
                    if repositories.len() >= READ_REPOSITORY_CACHE_CAPACITY {
                        let expired =
                            repositories.keys().next().cloned().ok_or_else(|| Error::Repo {
                                operation: OPEN_OPERATION,
                                path: Some(path.clone()),
                                detail: READ_REPOSITORY_CACHE_UNAVAILABLE.to_owned(),
                            })?;
                        repositories.remove(&expired);
                    }
                    repositories.insert(path.clone(), Rc::clone(&repository));
                    Ok::<_, Error>(())
                })?;
                repository
            }
        };
        repository
            .odb()
            .map_err(|error| git_err(OPEN_OPERATION, error))?
            .refresh()
            .map_err(|error| git_err(OPEN_OPERATION, error))?;
        repository
            .index()
            .map_err(|error| git_err(INDEX_OPERATION, error))?
            .read(false)
            .map_err(|error| git_err(INDEX_OPERATION, error))?;
        operation(&repository)
    })
}

pub(crate) fn open_repository(repo_path: &str) -> Result<Repository, Error> {
    let path = canonical_input_path(repo_path)?;
    let repository =
        with_admitted_worktree(Path::new(repo_path), OPEN_OPERATION, || open_repository_at(&path))?;
    Ok(repository)
}

fn open_repository_at(path: &Path) -> Result<Repository, Error> {
    let started = Instant::now();
    let result = open_repository_at_inner(path);
    READ_OPEN_TIME.with(|time| time.set(time.get() + started.elapsed()));
    result
}

pub(crate) fn open_for_configuration(path: &Path) -> Result<Option<Repository>, Error> {
    let selected = REPOSITORY_SELECTION
        .get()
        .filter(|selection| selection.root.as_path() == path)
        .and_then(|selection| selection.git_dir.as_deref());
    let git_directory = match selected {
        Some(git_directory) => git_directory,
        None => path,
    };
    match Repository::open(git_directory) {
        Ok(repository) => Ok(Some(repository)),
        Err(error) if error.code() == ErrorCode::NotFound => {
            engine_shared::hidden_git_directory(git_directory)?
                .map(|hidden| open_hidden(git_directory, &hidden))
                .transpose()
        }
        Err(error) => Err(git_err(OPEN_OPERATION, error)),
    }
}

pub(crate) fn capture_repository_binding() -> Option<RepositoryBinding> {
    REPOSITORY_BINDING.with(|binding| binding.borrow().clone())
}

pub(crate) fn enter_repository_binding(captured: Option<RepositoryBinding>) {
    REPOSITORY_BINDING.with(|binding| {
        binding.replace(captured);
    });
}

pub(crate) fn add_read_open_time(elapsed: Duration) {
    READ_OPEN_TIME.with(|time| time.set(time.get() + elapsed));
}

pub fn take_read_open_time() -> Duration {
    READ_OPEN_TIME.with(Cell::take)
}

fn open_repository_at_inner(path: &Path) -> Result<Repository, Error> {
    REPOSITORY_BINDING.with(|binding| -> Result<(), Error> {
        if binding.borrow().as_ref().is_some_and(|bound| bound.resolved_workdir != path) {
            return Err(metadata_changed(MetadataCause::OpenedRepositoryBindingPath, path));
        }
        Ok(())
    })?;
    let selection = REPOSITORY_SELECTION.get().filter(|selection| selection.root.as_path() == path);
    let open_path = match selection.and_then(|selection| selection.git_dir.as_ref()) {
        Some(git_dir) => git_dir.as_path(),
        None => path,
    };
    let explained = |error| {
        let git_entry = match selection.and_then(|selection| selection.git_dir.as_ref()) {
            Some(git_dir) => git_dir.clone(),
            None => path.join(GIT_DIRECTORY_ENTRY),
        };
        repository_open_error(path, open_path, &git_entry, error)
    };
    let mut repository = Repository::open(open_path)
        .or_else(|error| hidden_repository(open_path, error, explained))?;
    if selection.is_some_and(|selection| selection.git_dir.is_some()) {
        repository.set_workdir(path, false).map_err(|error| git_err(SELECT_OPERATION, error))?;
    }
    validate_repository_binding(&repository, path)?;
    if let Some(index_file) = selection.and_then(|selection| selection.index_file.as_ref()) {
        let mut index = git2::Index::open(index_file).map_err(|error| Error::Repo {
            operation: INDEX_OPERATION,
            path: Some(index_file.to_path_buf()),
            detail: error.to_string(),
        })?;
        repository.set_index(&mut index).map_err(|error| git_err(INDEX_OPERATION, error))?;
    }
    if let Some(workdir) = repository.workdir() {
        let workdir =
            workdir.canonicalize().map_err(|error| repository_directory_error(workdir, error))?;
        if workdir.as_path() != path {
            return Err(Error::Validation {
                reason: "repository path must identify its working directory".to_string(),
            });
        }
    }
    Ok(repository)
}

fn repository_open_error(
    path: &Path,
    open_path: &Path,
    git_entry: &Path,
    error: git2::Error,
) -> Error {
    if error.code() == ErrorCode::Owner {
        return foreign_owner(path, &error);
    }
    if error.code() == ErrorCode::NotFound {
        match std::fs::metadata(git_entry) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Error::RepositoryNotFound { path: path.to_path_buf() };
            }
            Err(error) => return repository_directory_error(git_entry, error),
            Ok(metadata) if metadata.is_file() => {
                let contents = match std::fs::read_to_string(git_entry) {
                    Ok(contents) => contents,
                    Err(error) => return repository_directory_error(git_entry, error),
                };
                if let Some(target) = contents
                    .lines()
                    .next()
                    .and_then(|line| line.strip_prefix(GIT_DIRECTORY_POINTER_PREFIX))
                    .map(str::trim)
                    .filter(|target| !target.is_empty())
                {
                    let target = Path::new(target);
                    let target =
                        if target.is_absolute() { target.to_path_buf() } else { path.join(target) };
                    match std::fs::metadata(&target) {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Error::RepositoryNotFound { path: path.to_path_buf() };
                        }
                        Err(error) => return repository_directory_error(&target, error),
                        Ok(_) => {}
                    }
                }
            }
            Ok(_) => {}
        }
    }
    if error.code() == ErrorCode::NotFound {
        return path_unavailable(path);
    }
    if git_entry.is_file() {
        match std::fs::read_to_string(git_entry) {
            Ok(contents)
                if contents
                    .lines()
                    .next()
                    .and_then(|line| line.strip_prefix(GIT_DIRECTORY_POINTER_PREFIX))
                    .is_none() =>
            {
                return Error::RepositoryPathUnavailable { path: path.to_path_buf() };
            }
            Err(error) => return repository_directory_error(git_entry, error),
            Ok(_) => {}
        }
    }
    Error::Repo {
        operation: OPEN_OPERATION,
        path: Some(open_path.to_path_buf()),
        detail: error.message().to_string(),
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_pinned_repository(directory: &std::fs::File) -> Result<Repository, Error> {
    let expected = REPOSITORY_BINDING.with(|binding| {
        binding.borrow().as_ref().cloned().ok_or_else(|| Error::Validation {
            reason: PINNED_REPOSITORY_BINDING_REQUIRED.to_owned(),
        })
    })?;
    let gitdir = pinned_gitdir(directory, &expected)?;
    let path = pinned_file_path(&gitdir);
    let repository = Repository::open_ext(
        &path,
        RepositoryOpenFlags::NO_SEARCH | RepositoryOpenFlags::NO_DOTGIT,
        &[] as &[&OsStr],
    )
    .map_err(|_| path_unavailable(&expected.workdir))?;
    let actual = repository_directories(&repository)?;
    verify_pinned_repository_identity(&actual, &expected.metadata)?;
    Ok(repository)
}

#[cfg(not(target_os = "macos"))]
fn verify_pinned_repository_identity(
    actual: &RepositoryMetadata,
    expected: &RepositoryMetadata,
) -> Result<(), Error> {
    if actual.gitdir_identity != expected.gitdir_identity {
        return Err(metadata_changed(
            MetadataCause::PinnedRepositoryGitdirIdentity,
            actual.gitdir(),
        ));
    }
    if actual.common_identity != expected.common_identity {
        return Err(metadata_changed(
            MetadataCause::PinnedRepositoryCommonIdentity,
            actual.common(),
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn with_pinned_repository_config<T>(
    directory: &std::fs::File,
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
    let gitdir = pinned_gitdir(directory, &expected)?;
    let common = if expected.metadata.gitdir_identity == expected.metadata.common_identity {
        gitdir.try_clone().map_err(repository_metadata_io)?
    } else {
        let common = std::fs::File::open(expected.metadata.common())
            .map_err(|error| repository_directory_error(expected.metadata.common(), error))?;
        if file_identity(&common)? != expected.metadata.common_identity {
            return Err(metadata_changed(
                MetadataCause::PinnedCommonDirectoryIdentity,
                expected.metadata.common(),
            ));
        }
        common
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let config_file = std::fs::File::from(
        openat(&common, PINNED_CONFIG_FILE, flags, Mode::empty()).map_err(|error| {
            repository_directory_error(
                &expected.metadata.common().join(PINNED_CONFIG_FILE),
                error.into(),
            )
        })?,
    );
    let head_file = std::fs::File::from(
        openat(&gitdir, PINNED_HEAD_FILE, flags, Mode::empty()).map_err(|error| {
            repository_directory_error(
                &expected.metadata.gitdir().join(PINNED_HEAD_FILE),
                error.into(),
            )
        })?,
    );
    let mut head = String::new();
    head_file
        .take((MAX_PINNED_HEAD_BYTES + 1) as u64)
        .read_to_string(&mut head)
        .map_err(repository_metadata_io)?;
    if head.len() > MAX_PINNED_HEAD_BYTES {
        return Err(metadata_changed(
            MetadataCause::PinnedHeadSize,
            &expected.metadata.gitdir().join(PINNED_HEAD_FILE),
        ));
    }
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
    add_pinned_config_file_with_repository(
        &mut config,
        &repository,
        &config_file,
        &expected.metadata.common().join(PINNED_CONFIG_FILE),
        ConfigLevel::Local,
    )?;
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
        add_pinned_config_file_with_repository(
            &mut config,
            &repository,
            file,
            &expected.metadata.gitdir().join(PINNED_WORKTREE_CONFIG_FILE),
            ConfigLevel::Worktree,
        )?;
    }
    let snapshot =
        config.snapshot().map_err(|error| git_err(REPOSITORY_METADATA_OPERATION, error))?;
    operation(&snapshot)
}

#[cfg(target_os = "macos")]
fn add_pinned_config_file_with_repository(
    config: &mut git2::Config,
    repository: &Repository,
    file: &std::fs::File,
    expected_path: &Path,
    level: git2::ConfigLevel,
) -> Result<(), Error> {
    let path = pinned_config_file_path(file, expected_path)?;
    config
        .add_file_with_repo(&path, level, true, repository)
        .map_err(|error| config_file_unreadable(&path, error))?;
    confirm_pinned_config_file_path(file, &path)
}

#[cfg(target_os = "macos")]
fn config_file_unreadable(path: &Path, error: git2::Error) -> Error {
    if matches!(error.code(), ErrorCode::Locked | ErrorCode::NotFound) {
        return Error::GitConfigurationUnreadable { path: path.to_path_buf() };
    }
    git_err(REPOSITORY_METADATA_OPERATION, error)
}

#[cfg(target_os = "macos")]
fn pinned_config_file_path(file: &std::fs::File, expected_path: &Path) -> Result<PathBuf, Error> {
    use std::os::unix::ffi::OsStrExt;

    let resolved = rustix::fs::getpath(file)
        .map_err(|error| repository_directory_error(expected_path, error.into()))?;
    let path = PathBuf::from(OsStr::from_bytes(resolved.to_bytes()));
    confirm_pinned_config_file_path(file, &path)?;
    Ok(path)
}

#[cfg(target_os = "macos")]
fn confirm_pinned_config_file_path(file: &std::fs::File, path: &Path) -> Result<(), Error> {
    let pinned = file.metadata().map_err(repository_metadata_io)?;
    let current =
        std::fs::symlink_metadata(path).map_err(|error| repository_directory_error(path, error))?;
    if !pinned.is_file()
        || !current.is_file()
        || pinned.dev() != current.dev()
        || pinned.ino() != current.ino()
    {
        return Err(metadata_changed(MetadataCause::PinnedConfigFileIdentity, path));
    }
    Ok(())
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
            .map_err(|error| config_file_unreadable(&path, error)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(REPOSITORY_METADATA_OPERATION, error)),
    }
}

#[cfg(unix)]
fn pinned_gitdir(
    directory: &std::fs::File,
    binding: &RepositoryBinding,
) -> Result<std::fs::File, Error> {
    use rustix::fs::{Mode, OFlags, openat};

    let metadata = &binding.metadata;
    let identity = file_identity(directory)?;
    if identity == metadata.gitdir_identity {
        return directory.try_clone().map_err(repository_metadata_io);
    }
    if metadata.workdir_identity != Some(identity) {
        return Err(metadata_changed(
            MetadataCause::PinnedInputWorkdirIdentity,
            &pinned_descriptor_path(directory),
        ));
    }
    let selected = REPOSITORY_SELECTION.get().is_some_and(|selection| {
        selection.root == binding.resolved_workdir
            && selection.git_dir.as_deref() == Some(metadata.gitdir())
    });
    let hidden = engine_shared::hidden_git_directory(&binding.resolved_workdir)?;
    if selected || hidden.as_deref() == Some(metadata.gitdir()) {
        let gitdir = std::fs::File::open(metadata.gitdir())
            .map_err(|error| repository_directory_error(metadata.gitdir(), error))?;
        if file_identity(&gitdir)? != metadata.gitdir_identity {
            return Err(metadata_changed(MetadataCause::SelectedGitdirIdentity, metadata.gitdir()));
        }
        return Ok(gitdir);
    }
    let entry = std::fs::File::from(
        openat(
            directory,
            GIT_DIRECTORY_ENTRY,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| {
            repository_directory_error(
                &binding.resolved_workdir.join(GIT_DIRECTORY_ENTRY),
                error.into(),
            )
        })?,
    );
    let entry_metadata = entry.metadata().map_err(repository_metadata_io)?;
    let gitdir = if entry_metadata.is_dir() {
        entry
    } else if entry_metadata.is_file() {
        std::fs::File::open(metadata.gitdir())
            .map_err(|error| repository_directory_error(metadata.gitdir(), error))?
    } else {
        return Err(metadata_changed(
            MetadataCause::GitEntryType,
            &binding.resolved_workdir.join(GIT_DIRECTORY_ENTRY),
        ));
    };
    if file_identity(&gitdir)? != metadata.gitdir_identity {
        return Err(metadata_changed(MetadataCause::LinkedGitdirIdentity, metadata.gitdir()));
    }
    Ok(gitdir)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn pinned_directory_path(pin: &std::fs::File) -> Result<PathBuf, Error> {
    Ok(Path::new(FD_DIRECTORY_PREFIX).join(pin.as_raw_fd().to_string()))
}

#[cfg(target_os = "macos")]
pub fn pinned_directory_path(pin: &std::fs::File) -> Result<PathBuf, Error> {
    use std::os::unix::ffi::OsStrExt;

    let resolved = rustix::fs::getpath(pin).map_err(repository_metadata_io)?;
    let path = PathBuf::from(OsStr::from_bytes(resolved.to_bytes()));
    confirm_pinned_directory_path(pin, &path)?;
    Ok(path)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn confirm_pinned_directory_path(_pin: &std::fs::File, _path: &Path) -> Result<(), Error> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn confirm_pinned_directory_path(pin: &std::fs::File, path: &Path) -> Result<(), Error> {
    if directory_identity(path)? != file_identity(pin)? {
        return Err(metadata_changed(MetadataCause::PinnedDirectoryIdentity, path));
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn pinned_file_path(file: &std::fs::File) -> PathBuf {
    Path::new(FD_DIRECTORY_PREFIX).join(file.as_raw_fd().to_string())
}

#[cfg(unix)]
fn repository_metadata_io(error: impl std::fmt::Display) -> Error {
    Error::Repo { operation: REPOSITORY_METADATA_OPERATION, path: None, detail: error.to_string() }
}

pub(crate) fn open_repository_directory(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    let explained = |error: git2::Error| {
        if error.code() == ErrorCode::Owner {
            foreign_owner(path, &error)
        } else if error.code() == ErrorCode::NotFound {
            Error::RepositoryPathUnavailable { path: path.to_path_buf() }
        } else {
            git_err(operation, error)
        }
    };
    let repository =
        Repository::open(path).or_else(|error| hidden_repository(path, error, explained))?;
    validate_repository_binding(&repository, path)?;
    Ok(repository)
}

pub(crate) fn saved_git_directory_is_repository(path: &Path) -> bool {
    Repository::open_ext(
        path,
        git2::RepositoryOpenFlags::NO_SEARCH | git2::RepositoryOpenFlags::NO_DOTGIT,
        &[] as &[&OsStr],
    )
    .is_ok()
}

#[cfg(unix)]
pub(crate) fn open_worktree_admin_repository(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    let repository = Repository::open_bare(path).map_err(|error| git_err(operation, error))?;
    validate_repository_binding(&repository, path)?;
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
    _operation: &'static str,
) -> Result<Repository, Error> {
    let repository = open_repository_path(path)?;
    verify_worktree_binding(path, &repository)?;
    Ok(repository)
}

pub(crate) fn open_admitted_linked_worktree(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    with_admitted_worktree(path, operation, || open_repository_worktree(path, operation))
}

#[cfg(unix)]
pub(crate) fn open_admitted_linked_worktree_for_write(
    path: &Path,
    operation: &'static str,
) -> Result<(Repository, LinkedWorktreeWriteGuard), Error> {
    with_admitted_worktree(path, operation, || {
        let repository = open_repository_worktree(path, operation)?;
        let guard = LinkedWorktreeWriteGuard::new(&repository)?;
        verify_worktree_binding(path, &repository)?;
        Ok((repository, guard))
    })
}

pub(crate) fn with_admitted_worktree<T>(
    path: &Path,
    operation: &'static str,
    action: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let outer = REPOSITORY_BINDING.with(|binding| binding.borrow().clone());
    let Some(outer) = outer else {
        return action();
    };
    let requested = path.canonicalize().map_err(|error| repository_directory_error(path, error))?;
    #[cfg(unix)]
    let requested_identity = directory_identity(&requested)?;
    if requested == outer.resolved_workdir {
        let path_metadata =
            path.symlink_metadata().map_err(|error| repository_directory_error(path, error))?;
        if path_metadata.file_type().is_symlink() {
            return Err(metadata_changed(MetadataCause::AdmittedCheckoutSymlink, path));
        }
        if directory_identity(&requested)? != outer.workdir_identity {
            return Err(metadata_changed(MetadataCause::AdmittedCheckoutDirectoryIdentity, path));
        }
        return action();
    }
    if path == outer.workdir.as_path() {
        return Err(metadata_changed(MetadataCause::AdmittedCheckoutPathIdentity, path));
    }
    if crate::is_retained_rebase_sequencer_path(&outer.metadata.gitdir, &requested) {
        #[cfg(unix)]
        {
            let flags = rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC;
            let directory = std::fs::File::from(
                rustix::fs::open(&requested, flags, rustix::fs::Mode::empty())
                    .map_err(|error| repository_directory_error(&requested, error.into()))?,
            );
            crate::verify_retained_rebase_sequencer_directory(&directory)?;
            if !crate::verify_retained_rebase_sequencer_identity(
                &outer.metadata.gitdir,
                &requested,
                &directory,
            )? {
                return Err(metadata_changed(
                    MetadataCause::SequencerDirectoryIdentity,
                    &requested,
                ));
            }
            let repository = crate::rebase::open_sequencer_repository(&requested, operation)?;
            let metadata = repository_directories(&repository)?;
            verify_sequencer_repository_metadata(
                &metadata,
                repository.workdir(),
                &requested,
                requested_identity,
            )?;
            let result = with_repository_binding(&requested, &metadata, action);
            if directory_identity(&requested)? != requested_identity
                || !crate::verify_retained_rebase_sequencer_identity(
                    &outer.metadata.gitdir,
                    &requested,
                    &directory,
                )?
            {
                return Err(metadata_changed(
                    MetadataCause::SequencerDirectoryIdentityAfterOperation,
                    &requested,
                ));
            }
            return result;
        }
        #[cfg(not(unix))]
        return Err(metadata_changed(MetadataCause::SequencerPlatform, &requested));
    }
    let parent = open_repository_directory(&outer.metadata.common, operation)?;
    let registered_metadata = if parent
        .workdir()
        .is_some_and(|workdir| workdir == path && workdir == requested.as_path())
    {
        Some(repository_directories(&parent)?)
    } else {
        let names = parent.worktrees().map_err(|error| git_err(operation, error))?;
        let mut metadata = None;
        for name in names.iter() {
            let name = name.map_err(|error| git_err(operation, error))?;
            let worktree = parent.find_worktree(name).map_err(|error| git_err(operation, error))?;
            let registered = match worktree.path().canonicalize() {
                Ok(path) => path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(Error::Repo {
                        operation,
                        path: Some(worktree.path().to_path_buf()),
                        detail: error.to_string(),
                    });
                }
            };
            if path == registered && registered == requested {
                let repository = Repository::open_from_worktree(&worktree)
                    .map_err(|_| path_unavailable(worktree.path()))?;
                metadata = Some(repository_directories(&repository)?);
                break;
            }
        }
        metadata
    };
    let Some(registered_metadata) = registered_metadata else {
        return Err(metadata_changed(MetadataCause::RegisteredWorktreePathIdentity, path));
    };
    let repository = open_repository_path(&requested)?;
    let metadata = repository_directories(&repository)?;
    repository_metadata_mismatch(
        MetadataMismatchContext::RegisteredWorktree,
        &metadata,
        &registered_metadata,
        repository.workdir(),
        &requested,
    )?;
    if metadata.common_identity != outer.metadata.common_identity
        || metadata.common != outer.metadata.common
    {
        return Err(metadata_changed(
            MetadataCause::RegisteredWorktreeCommonIdentity,
            metadata.common(),
        ));
    }
    with_repository_binding(&requested, &metadata, || {
        let result = action()?;
        #[cfg(unix)]
        if directory_identity(&requested)? != requested_identity {
            return Err(metadata_changed(
                MetadataCause::RegisteredWorktreeDirectoryIdentityAfterOperation,
                &requested,
            ));
        }
        Ok(result)
    })
}

#[cfg(unix)]
fn verify_sequencer_repository_metadata(
    metadata: &RepositoryMetadata,
    workdir: Option<&Path>,
    requested: &Path,
    requested_identity: RepositoryFileIdentity,
) -> Result<(), Error> {
    if metadata.workdir_identity != Some(requested_identity) {
        let checked_worktree = match workdir {
            Some(path) => path,
            None => requested,
        };
        return Err(metadata_changed(
            MetadataCause::SequencerRepositoryWorktreeIdentity,
            checked_worktree,
        ));
    }
    if metadata.gitdir != requested.join(GIT_DIRECTORY_ENTRY) {
        return Err(metadata_changed(
            MetadataCause::SequencerRepositoryGitdirPath,
            metadata.gitdir(),
        ));
    }
    if metadata.common != metadata.gitdir {
        return Err(metadata_changed(
            MetadataCause::SequencerRepositoryCommonPath,
            metadata.common(),
        ));
    }
    Ok(())
}

pub(crate) fn open_repository_from_worktree(
    worktree: &Worktree,
    operation: &'static str,
) -> Result<Repository, Error> {
    with_admitted_worktree(worktree.path(), operation, || {
        let repository = Repository::open_from_worktree(worktree)
            .map_err(|_| path_unavailable(worktree.path()))?;
        verify_worktree_binding(worktree.path(), &repository)?;
        Ok(repository)
    })
}

fn verify_worktree_binding(path: &Path, repository: &Repository) -> Result<(), Error> {
    REPOSITORY_BINDING.with(|binding| -> Result<(), Error> {
        let binding = binding.borrow();
        if let Some(binding) = binding.as_ref() {
            let requested =
                path.canonicalize().map_err(|error| repository_directory_error(path, error))?;
            if requested != binding.resolved_workdir {
                return Err(metadata_changed(MetadataCause::WorktreeBindingPath, path));
            }
            if directory_identity(path)? != binding.workdir_identity {
                return Err(metadata_changed(
                    MetadataCause::WorktreeBindingDirectoryIdentity,
                    path,
                ));
            }
            repository_metadata_mismatch(
                MetadataMismatchContext::WorktreeBinding,
                &repository_directories(repository)?,
                &binding.metadata,
                repository.workdir(),
                path,
            )?;
            validate_bound_repository(repository, binding, path)?;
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
    let bound = REPOSITORY_BINDING.with(|binding| -> Result<_, Error> {
        let binding = binding.borrow();
        match binding.as_ref() {
            Some(binding) => {
                validate_bound_workdir(binding)?;
                let workdir = repository
                    .workdir()
                    .map(|workdir| {
                        workdir
                            .canonicalize()
                            .map_err(|error| repository_directory_error(workdir, error))
                    })
                    .transpose()?;
                if workdir.as_deref() == Some(binding.resolved_workdir.as_path()) {
                    Ok(Some((binding.metadata.clone(), binding.workdir.clone())))
                } else {
                    Ok(None)
                }
            }
            None => Ok(None),
        }
    })?;
    match bound {
        Some((metadata, workdir)) => {
            repository_metadata_mismatch(
                MetadataMismatchContext::Subprocess,
                &repository_directories(repository)?,
                &metadata,
                repository.workdir(),
                &workdir,
            )?;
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
    if let Some(refusal) = crate::promisor::refused_object(&err) {
        return refusal;
    }
    let detail = err.message().to_string();
    match err.code() {
        git2::ErrorCode::Locked => Error::GitContention { operation, detail },
        git2::ErrorCode::BareRepo => {
            Error::Validation { reason: shared_errors::BARE_REPOSITORY_SENTENCE.to_owned() }
        }
        _ => Error::Git { operation, detail },
    }
}

pub(crate) fn core_symlinks_enabled(
    repository: &Repository,
    config_operation: &'static str,
    lookup_operation: &'static str,
) -> Result<bool, Error> {
    let config = repository.config().map_err(|error| git_err(config_operation, error))?;
    enabled_by_default(&config, CORE_SYMLINKS_KEY, lookup_operation)
}

pub(crate) fn enabled_by_default(
    config: &Config,
    key: &str,
    lookup_operation: &'static str,
) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(enabled) => Ok(enabled),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(lookup_operation, error)),
    }
}

pub(crate) fn open_repository_path(path: &Path) -> Result<Repository, Error> {
    Repository::open(path)
        .or_else(|error| hidden_repository(path, error, |_| path_unavailable(path)))
}

fn path_unavailable(path: &Path) -> Error {
    match crate::repository_unavailable::repository_unavailable_reason(path) {
        shared_types::RepositoryUnavailableReason::PermissionDenied => {
            Error::PreviewSourceUnavailable {
                path: path.to_path_buf(),
                reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
            }
        }
        _ => Error::RepositoryPathUnavailable { path: path.to_path_buf() },
    }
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

pub fn repository_identity(repo_path: &str) -> Result<std::path::PathBuf, Error> {
    const OPERATION: &str = "repository_identity";
    let repository = open_repository(repo_path)?;
    let directory = repository
        .path()
        .canonicalize()
        .map_err(|error| repository_directory_error(repository.path(), error))?;
    if !repository.is_worktree() {
        return Ok(directory);
    }
    let common_path = directory.join("commondir");
    let common = std::fs::read_to_string(&common_path)
        .map_err(|error| repository_directory_error(&common_path, error))?;
    let common = common.trim_end_matches(['\r', '\n']);
    if common.is_empty() {
        return Err(Error::Validation { reason: "worktree common directory is empty".to_string() });
    }
    let common_path = directory.join(common);
    let common = common_path
        .canonicalize()
        .map_err(|error| repository_directory_error(&common_path, error))?;
    open_repository_directory(&common, OPERATION)?;
    Ok(common)
}

#[cfg(test)]
#[path = "../tests/unit/repository.rs"]
mod tests;
