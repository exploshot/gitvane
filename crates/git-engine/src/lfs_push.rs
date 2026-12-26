use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git2::{Config, DiffOptions, ErrorCode, Object, ObjectType, Oid, Repository, Tree};
use shared_errors::{Error, LfsDownloadRefusal, PushRejection};

use crate::GitEnvironmentPolicy;
use crate::command_failure::printable;
use crate::git_environment::optional_config;
use crate::lfs_fetch::{FailedObjects, repository_root, tracked_config, with_source};
use crate::lfs_pointer::{LfsObject, committed_pointer, store_object, stored_object};
use crate::lfs_server::{LfsDestination, LfsServer, names_push_address};
use crate::remotes::filesystem_remote_path;
use crate::repository::git_err;

const OPERATION: &str = "lfs_push";
const ALLOW_INCOMPLETE: &str = "lfs.allowincompletepush";
const SKIP_VARIABLE: &str = "GIT_LFS_SKIP_PUSH";
const TRACKING_PREFIX: &str = "refs/remotes/";
const MAX_PUSHED_OBJECTS: usize = 100_000;
const MAX_NAMED_FILES: usize = 20;
const SHORT_OID_CHARS: usize = 12;
const NOT_UTF8: &str = "the repository path is not valid UTF-8";
const TOO_MANY: &str = "the push holds more Git LFS files than one push can check";
const NO_LFS_SERVER: &str =
    "the server did not accept the Git LFS upload request; it may not support Git LFS";

pub(crate) struct LfsPush<'a> {
    pub(crate) remote_name: Option<&'a str>,
    pub(crate) url: &'a str,
    pub(crate) destination_ref: &'a str,
    pub(crate) tip: Oid,
    pub(crate) advertised: Option<Oid>,
    pub(crate) environment: GitEnvironmentPolicy,
}

struct Pushed {
    object: LfsObject,
    path: PathBuf,
    commit: Option<Oid>,
}

type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

pub(crate) fn upload_before_push(
    repo: &Repository,
    push: &LfsPush<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<(), Error> {
    let skips = std::env::var(SKIP_VARIABLE)
        .is_ok_and(|value| Config::parse_bool(value).is_ok_and(|skips| skips));
    if skips {
        return Ok(());
    }
    let pushed = pushed_pointers(repo, push, checkpoint)?;
    if pushed.is_empty() {
        return Ok(());
    }
    let config = repo.config().map_err(failed)?;
    let tracked = tracked_config(repo, &[])?;
    let absent = match local_destination(repo, push, (&config, tracked.as_ref()))? {
        Some(destination) => copied_to(repo, &destination, &pushed, checkpoint)?,
        None => sent_to_server(repo, push, (&config, tracked.as_ref()), &pushed, checkpoint)?,
    };
    if absent.is_empty() || allows_incomplete(&config, tracked.as_ref())? {
        return Ok(());
    }
    Err(missing_content(push, &pushed, &absent))
}

fn pushed_pointers(
    repo: &Repository,
    push: &LfsPush<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<BTreeMap<String, Pushed>, Error> {
    let mut found = Found { repo, seen: HashSet::new(), pushed: BTreeMap::new() };
    let tip = peeled_tag(repo, push.tip)?;
    match tip.kind() {
        Some(ObjectType::Commit) => {
            let mut walk = repo.revwalk().map_err(failed)?;
            walk.push(tip.id()).map_err(failed)?;
            for known in known_commits(repo, push)? {
                walk.hide(known).map_err(failed)?;
            }
            for id in walk {
                checkpoint()?;
                found.commit(id.map_err(failed)?)?;
            }
        }
        Some(ObjectType::Tree) => {
            let tree = tip.peel_to_tree().map_err(failed)?;
            found.difference(None, &tree, None)?;
        }
        _ => found.blob(tip.id(), Path::new(push.destination_ref), None)?,
    }
    Ok(found.pushed)
}

fn peeled_tag(repo: &Repository, id: Oid) -> Result<Object<'_>, Error> {
    let mut object = repo.find_object(id, None).map_err(failed)?;
    while let Some(tag) = object.as_tag() {
        object = tag.target().map_err(failed)?;
    }
    Ok(object)
}

fn known_commits(repo: &Repository, push: &LfsPush<'_>) -> Result<Vec<Oid>, Error> {
    let mut known = Vec::new();
    if let Some(advertised) = push.advertised {
        match repo.find_object(advertised, None).and_then(|object| object.peel_to_commit()) {
            Ok(commit) => known.push(commit.id()),
            Err(error) if is_unknown(&error) => {}
            Err(error) => return Err(failed(error)),
        }
    }
    let Some(name) = push.remote_name else { return Ok(known) };
    let glob = format!("{TRACKING_PREFIX}{name}/*");
    for reference in repo.references_glob(&glob).map_err(failed)? {
        match reference.map_err(failed)?.peel_to_commit() {
            Ok(commit) => known.push(commit.id()),
            Err(error) if is_unknown(&error) => {}
            Err(error) => return Err(failed(error)),
        }
    }
    Ok(known)
}

fn is_unknown(error: &git2::Error) -> bool {
    matches!(error.code(), ErrorCode::NotFound | ErrorCode::InvalidSpec | ErrorCode::Peel)
}

struct Found<'repo> {
    repo: &'repo Repository,
    seen: HashSet<Oid>,
    pushed: BTreeMap<String, Pushed>,
}

impl Found<'_> {
    fn commit(&mut self, id: Oid) -> Result<(), Error> {
        let commit = self.repo.find_commit(id).map_err(failed)?;
        let before = match commit.parent_count() {
            0 => None,
            _ => Some(commit.parent(0).and_then(|parent| parent.tree()).map_err(failed)?),
        };
        let after = commit.tree().map_err(failed)?;
        self.difference(before.as_ref(), &after, Some(id))
    }

    fn difference(
        &mut self,
        before: Option<&Tree<'_>>,
        after: &Tree<'_>,
        commit: Option<Oid>,
    ) -> Result<(), Error> {
        let mut options = DiffOptions::new();
        options.include_typechange(true);
        let diff =
            self.repo.diff_tree_to_tree(before, Some(after), Some(&mut options)).map_err(failed)?;
        for delta in diff.deltas() {
            let file = delta.new_file();
            let path = match file.path() {
                Some(path) => path,
                None => Path::new(""),
            };
            self.blob(file.id(), path, commit)?;
        }
        Ok(())
    }

    fn blob(&mut self, id: Oid, path: &Path, commit: Option<Oid>) -> Result<(), Error> {
        if !self.seen.insert(id) {
            return Ok(());
        }
        let odb = self.repo.odb().map_err(failed)?;
        let Some(pointer) = committed_pointer(&odb, id)? else { return Ok(()) };
        let object = LfsObject::named_by(&pointer);
        let key = object.oid().to_owned();
        self.pushed.insert(key, Pushed { object, path: path.to_path_buf(), commit });
        if self.pushed.len() > MAX_PUSHED_OBJECTS {
            return Err(invalid(TOO_MANY));
        }
        Ok(())
    }
}

fn local_destination(
    repo: &Repository,
    push: &LfsPush<'_>,
    (config, tracked): (&Config, Option<&Config>),
) -> Result<Option<Repository>, Error> {
    if names_push_address(config, tracked, push.remote_name)? {
        return Ok(None);
    }
    match filesystem_remote_path(push.url, repo.workdir())? {
        Some(path) => Repository::open(path).map(Some).map_err(failed),
        None => Ok(None),
    }
}

fn copied_to(
    repo: &Repository,
    destination: &Repository,
    pushed: &BTreeMap<String, Pushed>,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<String>, Error> {
    let mut absent = Vec::new();
    for (oid, Pushed { object, .. }) in pushed {
        checkpoint()?;
        match stored_object(repo, object)? {
            Some(content) => store_object(destination, object, &content)?,
            None if stored_object(destination, object)?.is_some() => {}
            None => absent.push(oid.clone()),
        }
    }
    Ok(absent)
}

fn sent_to_server(
    repo: &Repository,
    push: &LfsPush<'_>,
    (config, tracked): (&Config, Option<&Config>),
    pushed: &BTreeMap<String, Pushed>,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<String>, Error> {
    let path = repository_root(repo).to_str().ok_or_else(|| invalid(NOT_UTF8))?;
    let destination = LfsDestination { remote_name: push.remote_name, push_url: Some(push.url) };
    let server =
        LfsServer::resolve_for_upload(repo, path, config, tracked, &destination, push.environment)?;
    if server.standalone_agent().is_some() {
        return Err(Error::LfsDownload {
            host: None,
            reason: LfsDownloadRefusal::TransferUnsupported,
        });
    }
    let objects: Vec<_> = pushed.values().map(|pushed| pushed.object.clone()).collect();
    let sent = upload(&server, &objects, checkpoint);
    checkpoint()?;
    let mut absent = Vec::new();
    for (object, error) in sent.map_err(|error| explained(push, error))? {
        match error {
            Error::LfsDownload { reason: LfsDownloadRefusal::NotOnServer, .. } => {
                absent.push(object.oid().to_owned());
            }
            error => return Err(error),
        }
    }
    Ok(absent)
}

fn upload(
    server: &Arc<LfsServer>,
    objects: &[LfsObject],
    checkpoint: Checkpoint<'_>,
) -> Result<FailedObjects, Error> {
    let is_cancelled = || checkpoint().is_err();
    with_source(&is_cancelled, |source, stopped| source.upload(server, objects, stopped))
}

fn explained(push: &LfsPush<'_>, error: Error) -> Error {
    match error {
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageRefused, .. } => {
            rejected(push, vec![NO_LFS_SERVER.to_owned()])
        }
        error => error,
    }
}

fn allows_incomplete(config: &Config, tracked: Option<&Config>) -> Result<bool, Error> {
    if let Some(allowed) = optional_config(config.get_bool(ALLOW_INCOMPLETE), OPERATION)? {
        return Ok(allowed);
    }
    let Some(tracked) = tracked else { return Ok(false) };
    Ok(optional_config(tracked.get_bool(ALLOW_INCOMPLETE), OPERATION)? == Some(true))
}

fn missing_content(
    push: &LfsPush<'_>,
    pushed: &BTreeMap<String, Pushed>,
    absent: &[String],
) -> Error {
    let lines = absent.iter().filter_map(|oid| pushed.get(oid)).take(MAX_NAMED_FILES);
    let lines = lines.map(|Pushed { path, commit, .. }| {
        let path = printable(&path.to_string_lossy());
        let place = match commit {
            Some(commit) => {
                let commit = commit.to_string();
                format!("{path} in commit {}", &commit[..SHORT_OID_CHARS])
            }
            None => path.to_string(),
        };
        format!("{place}: the Git LFS content is neither on this computer nor on the server")
    });
    rejected(push, lines.collect())
}

fn rejected(push: &LfsPush<'_>, reasons: Vec<String>) -> Error {
    let remote_name = match push.remote_name {
        Some(name) => name,
        None => push.destination_ref,
    };
    let rejections = reasons
        .into_iter()
        .map(|reason| PushRejection { ref_name: push.destination_ref.to_owned(), reason })
        .collect();
    Error::PushRejected { remote_name: remote_name.to_owned(), rejections }
}
