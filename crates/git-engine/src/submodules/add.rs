use std::cell::Cell;
use std::path::{Path, PathBuf};

use git2::build::{CheckoutBuilder, CloneLocal, RepoBuilder};
use git2::{
    Config, ConfigLevel, ErrorCode, FetchOptions, Index, IndexEntry, IndexTime, Oid, Remote,
    RemoteRedirect, Repository,
};
use shared_errors::Error;
use shared_types::SubmoduleAddRequest;
use shared_types::remote_clone::CloneUrl;

use super::{
    Discovery, GIT_DIRECTORY, SUBMODULE_GITMODULES_FILE, SUBMODULE_MODULES_DIR, canonical_workdir,
    configured_entry, discover, link_git_directory, materialize_commit, normalized_path,
    remove_submodule_config_entries, require_no_agent_git_directory, require_parent_source_url,
    sync_submodule_url,
};
use crate::GitEnvironmentPolicy;
use crate::credentials::{CredentialSource, RemoteIntent};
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

type Checkpoint<'a> = dyn Fn(TransportCheckpointPhase) -> Result<(), Error> + 'a;
type Progress<'a> = dyn Fn(u32, Option<u32>) -> Result<(), Error> + 'a;

struct Plan {
    url: CloneUrl,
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
    let undo = Undo::record(&plan)?;
    let _change = crate::open_change::OpenChange::begin(ADD_OPERATION)?;
    let added = clone_into(&repository, &plan, request, credentials, progress, checkpoint)
        .and_then(|head| {
            checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
            record(&repository, &plan, request.branch.as_deref(), head)
        });
    let Err(failure) = added else {
        return Ok(());
    };
    match undo.restore(&repository, &plan) {
        Ok(()) => Err(failure),
        Err(left) => Err(refused(&format!("{failure}; {LEFT_BEHIND}: {left}"))),
    }
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn folder_name(raw: &str) -> Result<String, Error> {
    let path = normalized_path(raw).ok_or_else(|| refused(FOLDER_REFUSED))?;
    let hostile = path.contains(BACKSLASH)
        || path.split('/').any(|component| component.starts_with(OPTION_PREFIX));
    if hostile {
        return Err(refused(FOLDER_REFUSED));
    }
    Ok(path)
}

fn plan_add(repository: &Repository, request: &SubmoduleAddRequest) -> Result<Plan, Error> {
    let url = CloneUrl::try_from(request.url.clone())?;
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
    require_parent_source_url(repository, url.as_str())?;
    let isolated = require_no_agent_git_directory(repository, &workdir, &path)?;
    let folder = workdir.join(&path);
    let git_directory = repository
        .path()
        .canonicalize()
        .map_err(|error| repository_directory_error(repository.path(), error))?;
    let store = git_directory.join(SUBMODULE_MODULES_DIR).join(&path);
    Ok(Plan { url, path, workdir, folder, git_directory, store, isolated })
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

fn require_free_name(repository: &Repository, workdir: &Path, path: &str) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    if repository.is_path_ignored(format!("{path}/")).map_err(failed)? {
        return Err(refused(FOLDER_IGNORED));
    }
    let discovery = declarations(repository, workdir)?;
    let declared = discovery.configured.contains_key(path)
        || discovery.configured.values().any(|configured| configured.name == path);
    let key = format!("submodule.{path}.url");
    let configured = match repository.config().map_err(failed)?.get_string(&key) {
        Ok(_) => true,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => return Err(failed(error)),
    };
    if declared || configured {
        return Err(refused(NAME_TAKEN));
    }
    let index = repository.index().map_err(failed)?;
    let inside = format!("{path}/");
    let tracked = index.iter().any(|entry| {
        entry.path == path.as_bytes()
            || entry.path.starts_with(inside.as_bytes())
            || inside.as_bytes().starts_with(&[entry.path.as_slice(), b"/"].concat())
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

struct Undo {
    made_folder: Option<PathBuf>,
    made_store: Option<PathBuf>,
    declarations: Option<Vec<u8>>,
}

impl Undo {
    fn record(plan: &Plan) -> Result<Self, Error> {
        Ok(Self {
            made_folder: first_missing(&plan.workdir, &plan.folder)?,
            made_store: first_missing(&plan.git_directory, &plan.store)?,
            declarations: read_declarations(&plan.workdir)?,
        })
    }

    fn restore(&self, repository: &Repository, plan: &Plan) -> Result<(), Error> {
        match &self.made_folder {
            Some(made) => remove_tree(made)?,
            None => empty_folder(&plan.folder)?,
        }
        if let Some(made) = &self.made_store {
            remove_tree(made)?;
        }
        restore_declarations(&plan.workdir, self.declarations.as_deref())?;
        remove_submodule_config_entries(repository, &plan.path)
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

fn restore_declarations(workdir: &Path, earlier: Option<&[u8]>) -> Result<(), Error> {
    let file = workdir.join(SUBMODULE_GITMODULES_FILE);
    match earlier {
        Some(bytes) => super::write_gitmodules_rewrite(&file, bytes),
        None => match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(repository_directory_error(&file, error)),
        },
    }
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
    let alive = || checkpoint(TransportCheckpointPhase::BeforeDispatch);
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
        builder.clone(url, &plan.folder)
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
) -> Result<(), Error> {
    let failed = |error| git_err(ADD_OPERATION, error);
    let worktree = worktree_from_store(plan)?;
    if let Some(parent) = plan.store.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| repository_directory_error(parent, error))?;
    }
    std::fs::rename(plan.folder.join(GIT_DIRECTORY), &plan.store)
        .map_err(|error| repository_directory_error(&plan.store, error))?;
    link_git_directory(&plan.folder, &plan.store)?;
    Config::open(&plan.store.join(STORE_CONFIG))
        .and_then(|mut config| config.set_str(WORKTREE_KEY, &worktree))
        .map_err(failed)?;
    let name = &plan.path;
    let url = plan.url.as_str();
    let mut declared =
        Config::open(&plan.workdir.join(SUBMODULE_GITMODULES_FILE)).map_err(failed)?;
    declared.set_str(&format!("submodule.{name}.path"), name).map_err(failed)?;
    declared.set_str(&format!("submodule.{name}.url"), url).map_err(failed)?;
    if let Some(branch) = branch {
        declared.set_str(&format!("submodule.{name}.branch"), branch).map_err(failed)?;
    }
    let mut local = repository
        .config()
        .and_then(|config| config.open_level(ConfigLevel::Local))
        .map_err(failed)?;
    local.set_str(&format!("submodule.{name}.url"), url).map_err(failed)?;
    local.set_bool(&format!("submodule.{name}.active"), true).map_err(failed)?;
    let mut index = repository.index().map_err(failed)?;
    index.add_path(Path::new(SUBMODULE_GITMODULES_FILE)).map_err(failed)?;
    index.add(&gitlink(name, head)).map_err(failed)?;
    index.write().map_err(failed)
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
    restore_declarations(workdir, None)?;
    index.remove_path(file).map_err(failed)
}

pub fn set_submodule_url(repo_path: &str, path: &str, url: &str) -> Result<(), Error> {
    let failed = |error| git_err(SET_URL_OPERATION, error);
    let url = CloneUrl::try_from(url.to_owned())?;
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let exact = folder_name(path)?;
    let name = {
        let discovery = declarations(&repository, &workdir)?;
        configured_entry(&discovery, &exact)?.name.clone()
    };
    require_parent_source_url(&repository, url.as_str())?;
    let earlier = read_declarations(&workdir)?;
    let changed = Config::open(&workdir.join(SUBMODULE_GITMODULES_FILE))
        .and_then(|mut config| config.set_str(&format!("submodule.{name}.url"), url.as_str()))
        .map_err(failed)
        .and_then(|()| sync_submodule_url(repo_path, &exact));
    let Err(failure) = changed else {
        return Ok(());
    };
    match restore_declarations(&workdir, earlier.as_deref()) {
        Ok(()) => Err(failure),
        Err(left) => Err(refused(&format!("{failure}; {left}"))),
    }
}
