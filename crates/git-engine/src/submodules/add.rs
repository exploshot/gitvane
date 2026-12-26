use std::cell::Cell;
use std::path::{Path, PathBuf};

use git2::build::{CheckoutBuilder, CloneLocal, RepoBuilder};
use git2::{
    Config, ConfigLevel, ErrorCode, FetchOptions, Index, IndexEntry, IndexTime, Oid, Remote,
    RemoteRedirect, Repository, Status,
};
use shared_errors::Error;
use shared_types::remote_clone::CloneUrl;
use shared_types::{SubmoduleAddRequest, is_relative_address};

use super::address::{pinned, typed_address};
use super::{
    Discovery, GIT_DIRECTORY, SUBMODULE_GITMODULES_FILE, SUBMODULE_MODULES_DIR, canonical_workdir,
    configured_entry, discover, link_git_directory, materialize_commit, normalized_path,
    require_no_agent_git_directory, require_parent_source_url, sync_pinned_url,
};
use crate::GitEnvironmentPolicy;
use crate::credentials::{CredentialSource, RemoteIntent};
use crate::git_environment::optional_config;
use crate::open_change::{IndexLock, OpenChange, require_not_ending};
use crate::remotes::{RemoteSession, SshContext, TransportCheckpointPhase};
use crate::repository::{git_err, open_repository, repository_directory_error};
use crate::scan_checkpoint::{SCAN_TIME_BUDGET, deadline_only};

const ADD_OPERATION: &str = "submodule_add";
const SET_URL_OPERATION: &str = "submodule_set_url";
const SCAN_OPERATION: &str = "submodule scan";
const PARENT_PREFIX: &str = "../";
const OPTION_PREFIX: char = '-';
const BACKSLASH: char = '\\';
const BRANCH_PREFIX: &str = "refs/heads/";
const WORKTREE_KEY: &str = "core.worktree";
const MODULES_DEPTH: usize = 2;
const STORE_CONFIG: &str = "config";
const FOLDER_REFUSED: &str = "this folder name cannot hold a submodule";
const FOLDER_LINKED: &str = "the way to the folder holds a symbolic link or a file";
const FOLDER_NESTED: &str = "the folder lies inside another repository";
const FOLDER_USED: &str = "the folder exists and is not empty";
const FOLDER_IGNORED: &str = "the folder is ignored; change the ignore rules first";
const FOLDER_TRACKED: &str = "the repository already tracks files at this folder";
const NAME_TAKEN: &str = "a submodule of this name already exists";
const STORE_TAKEN: &str =
    "a repository of this name is already stored under .git/modules; move it away first";
const DECLARATIONS_UNREADABLE: &str = ".gitmodules cannot be read; repair it first";
const BRANCH_REFUSED: &str = "this is not a branch name";
const SOURCE_EMPTY: &str = "the source repository has no commit";
const LEFT_BEHIND: &str = "and the unfinished submodule could not be removed";
const DECLARATIONS_UNSTAGED: &str =
    ".gitmodules has changes that are not staged; stage or undo them first";
const DECLARATIONS_EDITED: &str = ".gitmodules changed while it was being written; try again";
const DECLARATIONS_KEPT: &str = ".gitmodules was edited meanwhile and is left as it is";
const SCRATCH_DECLARATIONS: &str = "gitmodules.new";
const CONFIG_SECTION: &str = "submodule.";
const CONFIG_URL_SUFFIX: &str = ".url";
const IGNORE_CASE_KEY: &str = "core.ignorecase";
const ACTIVE: &str = "true";
const NTFS_TRAILING: [char; 2] = [' ', '.'];
const GIT_NAMES: [&str; 4] = [".git", "git~1", ".gitmodules", "gitmod~1"];
const HFS_IGNORED: [std::ops::RangeInclusive<char>; 4] = [
    '\u{200c}'..='\u{200f}',
    '\u{202a}'..='\u{202e}',
    '\u{206a}'..='\u{206f}',
    '\u{feff}'..='\u{feff}',
];

type Checkpoint<'a> = dyn Fn(TransportCheckpointPhase) -> Result<(), Error> + 'a;
type Progress<'a> = dyn Fn(u32, Option<u32>) -> Result<(), Error> + 'a;

struct Plan {
    url: CloneUrl,
    written: String,
    path: String,
    workdir: PathBuf,
    folder: PathBuf,
    git_directory: PathBuf,
    store: PathBuf,
    isolated: bool,
}

pub fn add_submodule(
    repo_path: &str,
    request: &SubmoduleAddRequest,
    credentials: &dyn CredentialSource,
    progress: &Progress<'_>,
    checkpoint: &Checkpoint<'_>,
) -> Result<(), Error> {
    checkpoint(TransportCheckpointPhase::FetchBeforeLocalBranchUpdate)?;
    let repository = open_repository(repo_path)?;
    let plan = plan_add(&repository, request)?;
    let before = Before::record(&plan)?;
    let mut written = Written::default();
    let _change = OpenChange::begin(ADD_OPERATION)?;
    let cloned = &mut written.cloned;
    let added = clone_into(&repository, &plan, request, credentials, progress, checkpoint, cloned)
        .and_then(|head| {
            checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
            require_not_ending(ADD_OPERATION)?;
            record(&repository, &plan, request.branch.as_deref(), head, &mut written)
        });
    let Err(failure) = added else {
        return Ok(());
    };
    let left = before.restore(&repository, &plan, &written);
    if left.is_empty() {
        return Err(failure);
    }
    Err(refused(&format!("{failure}; {LEFT_BEHIND}: {}", left.join("; "))))
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn looks_like_git_name(component: &str) -> bool {
    let visible: String = component
        .chars()
        .filter(|character| !HFS_IGNORED.iter().any(|ignored| ignored.contains(character)))
        .collect();
    let name = visible.trim_end_matches(NTFS_TRAILING);
    GIT_NAMES.iter().any(|taken| name.eq_ignore_ascii_case(taken))
}

fn folder_name(raw: &str) -> Result<String, Error> {
    let path = normalized_path(raw).ok_or_else(|| refused(FOLDER_REFUSED))?;
    let hostile = path.contains(BACKSLASH)
        || path.split('/').any(|component| {
            component.starts_with(OPTION_PREFIX) || looks_like_git_name(component)
        });
    if hostile {
        return Err(refused(FOLDER_REFUSED));
    }
    Ok(path)
}

fn plan_add(repository: &Repository, request: &SubmoduleAddRequest) -> Result<Plan, Error> {
    let resolved = String::from(typed_address(repository, &request.url)?);
    let url = CloneUrl::try_from(pinned(request.resolved_url.as_deref(), resolved)?)?;
    let written = if is_relative_address(&request.url) {
        request.url.clone()
    } else {
        url.as_str().to_owned()
    };
    let path = folder_name(&request.path)?;
    if let Some(branch) = &request.branch
        && (branch.starts_with(OPTION_PREFIX)
            || !git2::Reference::is_valid_name(&format!("{BRANCH_PREFIX}{branch}")))
    {
        return Err(refused(BRANCH_REFUSED));
    }
    let workdir = canonical_workdir(repository)?;
    require_free_folder(&workdir, &path)?;
    require_free_name(repository, &workdir, &path)?;
    require_staged_declarations(repository, &workdir)?;
    require_parent_source_url(repository, url.as_str())?;
    let isolated = require_no_agent_git_directory(repository, &workdir, &path)?;
    let folder = workdir.join(&path);
    let git_directory = repository
        .path()
        .canonicalize()
        .map_err(|error| repository_directory_error(repository.path(), error))?;
    let store = git_directory.join(SUBMODULE_MODULES_DIR).join(&path);
    Ok(Plan { url, written, path, workdir, folder, git_directory, store, isolated })
}

fn entry_at(path: &Path) -> Result<Option<std::fs::Metadata>, Error> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(repository_directory_error(path, error)),
    }
}

fn require_free_folder(workdir: &Path, path: &str) -> Result<(), Error> {
    let folder = workdir.join(path);
    let mut current = workdir.to_path_buf();
    for component in Path::new(path).components() {
        current.push(component);
        let Some(metadata) = entry_at(&current)? else {
            return Ok(());
        };
        if !metadata.is_dir() {
            return Err(refused(FOLDER_LINKED));
        }
        if current != folder && entry_at(&current.join(GIT_DIRECTORY))?.is_some() {
            return Err(refused(FOLDER_NESTED));
        }
    }
    let mut entries =
        std::fs::read_dir(&folder).map_err(|error| repository_directory_error(&folder, error))?;
    match entries.next() {
        None => Ok(()),
        Some(Ok(_)) => Err(refused(FOLDER_USED)),
        Some(Err(error)) => Err(repository_directory_error(&folder, error)),
    }
}

fn declarations<'repo>(
    repository: &'repo Repository,
    workdir: &Path,
) -> Result<Discovery<'repo>, Error> {
    let bounded = deadline_only(SCAN_TIME_BUDGET, SCAN_OPERATION);
    let discovery = discover(repository, workdir, &bounded)?;
    let unreadable = discovery.issues.iter().any(|issue| issue.path.is_none());
    if unreadable {
        return Err(refused(DECLARATIONS_UNREADABLE));
    }
    Ok(discovery)
}

fn folded(name: &[u8], ignore_case: bool) -> Vec<u8> {
    if ignore_case { name.to_ascii_lowercase() } else { name.to_vec() }
}

fn configured_in(repository: &Repository, path: &str, ignore_case: bool) -> Result<bool, Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let wanted = folded(path.as_bytes(), ignore_case);
    let config = repository.config().map_err(failed)?;
    let mut entries = config.entries(None).map_err(failed)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(failed)?;
        let name = entry.name().map_err(failed)?;
        let taken = name
            .strip_prefix(CONFIG_SECTION)
            .and_then(|rest| rest.strip_suffix(CONFIG_URL_SUFFIX))
            .is_some_and(|middle| folded(middle.as_bytes(), ignore_case) == wanted);
        if taken {
            return Ok(true);
        }
    }
    Ok(false)
}

fn require_free_name(repository: &Repository, workdir: &Path, path: &str) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    if repository.is_path_ignored(format!("{path}/")).map_err(failed)? {
        return Err(refused(FOLDER_IGNORED));
    }
    let config = repository.config().map_err(failed)?;
    let ignore_case =
        optional_config(config.get_bool(IGNORE_CASE_KEY), ADD_OPERATION)? == Some(true);
    let wanted = folded(path.as_bytes(), ignore_case);
    let same = |other: &str| folded(other.as_bytes(), ignore_case) == wanted;
    let discovery = declarations(repository, workdir)?;
    let declared = discovery
        .configured
        .iter()
        .any(|(declared, configured)| same(declared) || same(&configured.name));
    if declared || configured_in(repository, path, ignore_case)? {
        return Err(refused(NAME_TAKEN));
    }
    let index = repository.index().map_err(failed)?;
    let inside = [wanted.as_slice(), b"/"].concat();
    let tracked = index.iter().any(|entry| {
        let entry = folded(&entry.path, ignore_case);
        entry == wanted
            || entry.starts_with(&inside)
            || inside.starts_with(&[entry.as_slice(), b"/"].concat())
    });
    if tracked {
        return Err(refused(FOLDER_TRACKED));
    }
    let modules = repository.path().join(SUBMODULE_MODULES_DIR);
    if entry_at(&modules.join(path))?.is_some() {
        return Err(refused(STORE_TAKEN));
    }
    for parent in Path::new(path).ancestors().skip(1) {
        if !parent.as_os_str().is_empty()
            && entry_at(&modules.join(parent).join(STORE_CONFIG))?.is_some()
        {
            return Err(refused(STORE_TAKEN));
        }
    }
    Ok(())
}

fn require_staged_declarations(repository: &Repository, workdir: &Path) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let file = Path::new(SUBMODULE_GITMODULES_FILE);
    let on_disk = entry_at(&workdir.join(file))?.is_some();
    let staged = repository.index().map_err(failed)?.get_path(file, 0).is_some();
    if !on_disk && !staged {
        return Ok(());
    }
    let unstaged = Status::WT_NEW
        | Status::WT_MODIFIED
        | Status::WT_DELETED
        | Status::WT_TYPECHANGE
        | Status::WT_RENAMED
        | Status::CONFLICTED
        | Status::IGNORED;
    if repository.status_file(file).map_err(failed)?.intersects(unstaged) {
        return Err(refused(DECLARATIONS_UNSTAGED));
    }
    Ok(())
}

fn first_missing(root: &Path, target: &Path) -> Result<Option<PathBuf>, Error> {
    let mut missing = None;
    for path in target.ancestors().take_while(|path| *path != root) {
        if entry_at(path)?.is_some() {
            break;
        }
        missing = Some(path.to_path_buf());
    }
    Ok(missing)
}

struct Before {
    made_folder: Option<PathBuf>,
    made_store: Option<PathBuf>,
    declarations: Option<Vec<u8>>,
}

#[derive(Default)]
struct Written {
    cloned: bool,
    stored: bool,
    declarations: Option<Vec<u8>>,
    config: Vec<(String, Option<String>)>,
}

impl Before {
    fn record(plan: &Plan) -> Result<Self, Error> {
        Ok(Self {
            made_folder: first_missing(&plan.workdir, &plan.folder)?,
            made_store: first_missing(&plan.git_directory, &plan.store)?,
            declarations: read_declarations(&plan.workdir)?,
        })
    }

    fn restore(&self, repository: &Repository, plan: &Plan, written: &Written) -> Vec<String> {
        let mut outcomes = Vec::new();
        if written.cloned {
            outcomes.push(match self.made_folder {
                Some(_) => remove_tree(&plan.folder),
                None => empty_folder(&plan.folder),
            });
        }
        outcomes.push(remove_empty(&plan.folder, self.made_folder.as_deref()));
        if written.stored {
            outcomes.push(remove_tree(&plan.store));
        }
        outcomes.push(remove_empty(&plan.store, self.made_store.as_deref()));
        if let Some(ours) = &written.declarations {
            let earlier = self.declarations.as_deref();
            outcomes.push(restore_declarations(&plan.workdir, earlier, ours));
        }
        for (key, earlier) in &written.config {
            outcomes.push(restore_setting(repository, key, earlier.as_deref()));
        }
        outcomes.into_iter().filter_map(Result::err).map(|error| error.to_string()).collect()
    }
}

fn remove_empty(folder: &Path, top: Option<&Path>) -> Result<(), Error> {
    let Some(top) = top else {
        return Ok(());
    };
    for path in folder.ancestors().take_while(|path| path.starts_with(top)) {
        match std::fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => break,
            Err(error) => return Err(repository_directory_error(path, error)),
        }
    }
    Ok(())
}

fn local_config(repository: &Repository) -> Result<Config, git2::Error> {
    repository.config()?.open_level(ConfigLevel::Local)
}

fn restore_setting(repository: &Repository, key: &str, earlier: Option<&str>) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let mut local = local_config(repository).map_err(failed)?;
    match earlier {
        Some(value) => local.set_str(key, value).map_err(failed),
        None => match local.remove(key) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            Err(error) => Err(failed(error)),
        },
    }
}

fn read_declarations(workdir: &Path) -> Result<Option<Vec<u8>>, Error> {
    let file = workdir.join(SUBMODULE_GITMODULES_FILE);
    match std::fs::read(&file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(repository_directory_error(&file, error)),
    }
}

fn publish_declarations(
    workdir: &Path,
    scratch: &Path,
    earlier: Option<&[u8]>,
    settings: &[(String, &str)],
) -> Result<Vec<u8>, Error> {
    let file = workdir.join(SUBMODULE_GITMODULES_FILE);
    let edited = edited_declarations(scratch, earlier, settings);
    let removed = match std::fs::remove_file(scratch) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(repository_directory_error(scratch, error))
        }
        _ => Ok(()),
    };
    let bytes = edited?;
    removed?;
    let published = match earlier {
        Some(expected) => crate::atomic_write::publish_if_matches(&file, &bytes, expected),
        None => crate::atomic_write::publish(&file, &bytes, true).map(|()| true),
    };
    if !published.map_err(|error| repository_directory_error(&file, error))? {
        return Err(refused(DECLARATIONS_EDITED));
    }
    Ok(bytes)
}

fn edited_declarations(
    scratch: &Path,
    earlier: Option<&[u8]>,
    settings: &[(String, &str)],
) -> Result<Vec<u8>, Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let unwritten = |error| repository_directory_error(scratch, error);
    match earlier {
        Some(bytes) => std::fs::write(scratch, bytes),
        None => std::fs::write(scratch, []),
    }
    .map_err(unwritten)?;
    let mut declared = Config::open(scratch).map_err(failed)?;
    for (key, value) in settings {
        declared.set_str(key, value).map_err(failed)?;
    }
    std::fs::read(scratch).map_err(unwritten)
}

fn restore_declarations(workdir: &Path, earlier: Option<&[u8]>, ours: &[u8]) -> Result<(), Error> {
    let file = workdir.join(SUBMODULE_GITMODULES_FILE);
    let failed = |error| repository_directory_error(&file, error);
    let restored = match earlier {
        Some(bytes) => {
            crate::atomic_write::publish_if_matches(&file, bytes, ours).map_err(failed)?
        }
        None => {
            let unchanged = crate::atomic_write::holds(&file, ours).map_err(failed)?;
            if unchanged {
                std::fs::remove_file(&file).map_err(failed)?;
            }
            unchanged
        }
    };
    if !restored {
        return Err(refused(DECLARATIONS_KEPT));
    }
    Ok(())
}

fn remove_tree(path: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(repository_directory_error(path, error)),
    }
}

fn empty_folder(folder: &Path) -> Result<(), Error> {
    let failed = |error| repository_directory_error(folder, error);
    for entry in std::fs::read_dir(folder).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if entry.file_type().map_err(failed)?.is_dir() {
            remove_tree(&entry.path())?;
        } else {
            std::fs::remove_file(entry.path()).map_err(failed)?;
        }
    }
    Ok(())
}

fn clone_into(
    repository: &Repository,
    plan: &Plan,
    request: &SubmoduleAddRequest,
    credentials: &dyn CredentialSource,
    progress: &Progress<'_>,
    checkpoint: &Checkpoint<'_>,
    folder_filled: &mut bool,
) -> Result<Oid, Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let url = plan.url.as_str();
    let stopped: Cell<Option<Error>> = Cell::new(None);
    let proceed = |outcome: Result<(), Error>| match outcome {
        Ok(()) => true,
        Err(error) => {
            stopped.set(Some(error));
            false
        }
    };
    let alive = || {
        require_not_ending(ADD_OPERATION)?;
        checkpoint(TransportCheckpointPhase::BeforeDispatch)
    };
    let cancelled = || !proceed(alive());
    let context = SshContext {
        cancelled: Some(&cancelled),
        ..SshContext::new(repository, GitEnvironmentPolicy::ScrubInherited)
    };
    let session = RemoteSession::open(url, credentials, RemoteIntent::Fetch, context)?;
    let remote = Remote::create_detached(url).map_err(failed)?;
    let cloned = {
        let (mut callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Fetch)?;
        callbacks.transfer_progress(|transfer| {
            let received = u32::try_from(transfer.received_objects()).ok();
            let total = u32::try_from(transfer.total_objects()).ok();
            proceed(alive().and_then(|()| match received {
                Some(received) => progress(received, total),
                None => Ok(()),
            }))
        });
        callbacks.sideband_progress(|_| proceed(alive()));
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        let mut checkout = CheckoutBuilder::new();
        checkout.dry_run();
        let mut builder = RepoBuilder::new();
        builder.fetch_options(options).clone_local(CloneLocal::None).with_checkout(checkout);
        if let Some(branch) = &request.branch {
            builder.branch(branch);
        }
        let outcome = builder.clone(url, &plan.folder);
        *folder_filled = outcome.is_ok();
        outcome
    };
    if let Some(error) = stopped.take() {
        return Err(error);
    }
    let child = cloned.map_err(|error| match session.error(ADD_OPERATION, error) {
        Error::Authentication { host, username } if !session.credential_attempted() => {
            Error::MissingCredential { host, username }
        }
        error => error,
    })?;
    session.authenticated()?;
    let head = match child.head() {
        Ok(head) => head.peel_to_commit().map_err(failed)?,
        Err(error) if error.code() == ErrorCode::UnbornBranch => return Err(refused(SOURCE_EMPTY)),
        Err(error) => return Err(failed(error)),
    };
    materialize_commit(&child, &head, plan.isolated)?;
    Ok(head.id())
}

fn worktree_from_store(plan: &Plan) -> Result<String, Error> {
    if plan.git_directory == plan.workdir.join(GIT_DIRECTORY) {
        let depth = Path::new(&plan.path).components().count() + MODULES_DEPTH;
        return Ok(format!("{}{}", PARENT_PREFIX.repeat(depth), plan.path));
    }
    plan.folder
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: plan.folder.clone() })
}

fn record(
    repository: &Repository,
    plan: &Plan,
    branch: Option<&str>,
    head: Oid,
    written: &mut Written,
) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let worktree = worktree_from_store(plan)?;
    let (mut index, lock) = IndexLock::take(repository, ADD_OPERATION)?;
    require_free_name(repository, &plan.workdir, &plan.path)?;
    require_staged_declarations(repository, &plan.workdir)?;
    if let Some(parent) = plan.store.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| repository_directory_error(parent, error))?;
    }
    std::fs::rename(plan.folder.join(GIT_DIRECTORY), &plan.store)
        .map_err(|error| repository_directory_error(&plan.store, error))?;
    written.stored = true;
    link_git_directory(&plan.folder, &plan.store)?;
    Config::open(&plan.store.join(STORE_CONFIG))
        .and_then(|mut config| config.set_str(WORKTREE_KEY, &worktree))
        .map_err(failed)?;
    let name = &plan.path;
    let mut settings = vec![
        (format!("submodule.{name}.path"), name.as_str()),
        (format!("submodule.{name}.url"), plan.written.as_str()),
    ];
    if let Some(branch) = branch {
        settings.push((format!("submodule.{name}.branch"), branch));
    }
    let earlier = read_declarations(&plan.workdir)?;
    let scratch = plan.store.join(SCRATCH_DECLARATIONS);
    written.declarations =
        Some(publish_declarations(&plan.workdir, &scratch, earlier.as_deref(), &settings)?);
    let mut local = local_config(repository).map_err(failed)?;
    for (key, value) in [
        (format!("submodule.{name}.url"), plan.url.as_str()),
        (format!("submodule.{name}.active"), ACTIVE),
    ] {
        let earlier = match local.get_entry(&key) {
            Ok(entry) => Some(entry.value().map_err(failed)?.to_owned()),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(failed(error)),
        };
        local.set_str(&key, value).map_err(failed)?;
        written.config.push((key, earlier));
    }
    index.add_path(Path::new(SUBMODULE_GITMODULES_FILE)).map_err(failed)?;
    index.add(&gitlink(name, head)).map_err(failed)?;
    lock.commit().map_err(failed)
}

fn gitlink(path: &str, head: Oid) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: super::GITLINK_MODE as u32,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: head,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

pub(super) fn unstage_declaration(
    repository: &Repository,
    workdir: &Path,
    index: &mut Index,
    rewritten: &[u8],
) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let file = Path::new(SUBMODULE_GITMODULES_FILE);
    if index.get_path(file, 0).is_none() {
        return Ok(());
    }
    let committed = match repository.head() {
        Ok(head) => {
            head.peel_to_tree().map_err(failed)?.get_name(SUBMODULE_GITMODULES_FILE).is_some()
        }
        Err(error) if error.code() == ErrorCode::UnbornBranch => false,
        Err(error) => return Err(failed(error)),
    };
    if committed || !rewritten.trim_ascii().is_empty() {
        return index.add_path(file).map_err(failed);
    }
    let declarations = workdir.join(file);
    std::fs::remove_file(&declarations)
        .map_err(|error| repository_directory_error(&declarations, error))?;
    index.remove_path(file).map_err(failed)
}

pub fn set_submodule_url(
    repo_path: &str,
    path: &str,
    address: &str,
    pin: Option<&str>,
) -> Result<(), Error> {
    let failed = |error| git_err(SET_URL_OPERATION, error);
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let exact = normalized_path(path).ok_or_else(|| refused(FOLDER_REFUSED))?;
    let name = {
        let discovery = declarations(&repository, &workdir)?;
        configured_entry(&discovery, &exact)?.name.clone()
    };
    let url = pinned(pin, String::from(typed_address(&repository, address)?))?;
    let written = if is_relative_address(address) { address } else { &url };
    require_parent_source_url(&repository, &url)?;
    let _change = OpenChange::begin(SET_URL_OPERATION)?;
    let earlier = read_declarations(&workdir)?;
    let scratch = repository.path().join(SCRATCH_DECLARATIONS);
    let settings = [(format!("submodule.{name}.url"), written)];
    let ours = publish_declarations(&workdir, &scratch, earlier.as_deref(), &settings)?;
    let Err(failure) = sync_pinned_url(repo_path, &exact, Some(&url)) else {
        return Ok(());
    };
    match restore_declarations(&workdir, earlier.as_deref(), &ours) {
        Ok(()) => Err(failure),
        Err(left) => Err(refused(&format!("{failure}; {left}"))),
    }
}
