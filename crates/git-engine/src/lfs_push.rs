use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git2::{Config, DiffOptions, ErrorCode, Object, ObjectType, Oid, Repository, Tree};
use shared_errors::{Error, LfsDownloadRefusal, PushRejection};
use shared_types::{LfsAllowance, PushWarning};

use crate::GitEnvironmentPolicy;
use crate::command_failure::printable;
use crate::git_environment::optional_config;
use crate::lfs_fetch::{local_source, repository_root, tracked_config, with_source};
use crate::lfs_pointer::{LfsObject, committed_pointer, store_object_file, verified_object_file};
use crate::lfs_server::{LfsDestination, LfsServer, PushAddress, push_address};
use crate::remotes::rewritten_configured_url;
use crate::repository::git_err;

const OPERATION: &str = "lfs_push";
const ALLOW_INCOMPLETE: &str = "lfs.allowincompletepush";
const SKIP_VARIABLE: &str = "GIT_LFS_SKIP_PUSH";
const TRACKING_PREFIX: &str = "refs/remotes/";
const MAX_PUSHED_OBJECTS: usize = 100_000;
const MAX_NAMED_FILES: usize = 20;
const SHORT_OID_CHARS: usize = 12;
const MAX_LOCK_TEXT_CHARS: usize = 200;
const NOT_UTF8: &str = "the repository path is not valid UTF-8";
const TOO_MANY: &str = "the push holds more Git LFS files than one push can check";
const UPLOAD_NOT_ACCEPTED: &str =
    "the server did not accept the Git LFS upload; it may not support Git LFS";
const NEXT_TRANSFER: &str = "GitVane cannot upload with the configured Git LFS transfer; push with \
    a pre-push hook that calls git lfs, or remove lfs.standalonetransferagent and lfs.sshtransfer";
const NEXT_SIGN_IN: &str = "the Git LFS server asks for Negotiate or NTLM sign-in, which GitVane \
    does not support; push with a pre-push hook that calls git lfs, or use an SSH remote";
const HOOK_LEFT_CONTENT: &str =
    "the pre-push hook ran, but the server still lacks Git LFS content of these commits";
const LOCKS_UNSUPPORTED: &str =
    "lfs.locksverify is set, but the server does not support Git LFS locking";

pub(crate) struct LfsPush<'a> {
    pub(crate) remote_name: Option<&'a str>,
    pub(crate) url: &'a str,
    pub(crate) destination_ref: &'a str,
    pub(crate) tip: Oid,
    pub(crate) advertised: Option<Oid>,
    pub(crate) allowed: &'a [LfsAllowance],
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

pub(crate) struct Unsent {
    reason: Error,
    query: Option<(Arc<LfsServer>, Vec<LfsObject>)>,
}

impl Unsent {
    fn unasked(reason: Error) -> Self {
        Self { reason, query: None }
    }

    pub(crate) fn refusal(self, push: &LfsPush<'_>) -> Error {
        let next = match &self.reason {
            Error::LfsDownload { reason: LfsDownloadRefusal::TransferUnsupported, .. } => {
                Some(NEXT_TRANSFER)
            }
            Error::LfsDownload { reason: LfsDownloadRefusal::SignInUnsupported, .. } => {
                Some(NEXT_SIGN_IN)
            }
            _ => None,
        };
        match next {
            Some(next) => rejected(push, vec![next.to_owned()]),
            None => self.reason,
        }
    }

    pub(crate) fn checked_after_hook(
        self,
        push: &LfsPush<'_>,
        checkpoint: Checkpoint<'_>,
    ) -> Result<(), Error> {
        let Some((server, objects)) = self.query else { return Ok(()) };
        let is_cancelled = || checkpoint().is_err();
        let asked = with_source(&is_cancelled, |source, stopped| {
            source.missing(&server, &objects, stopped)
        });
        checkpoint()?;
        match asked {
            Ok(missing) if !missing.is_empty() => {
                Err(rejected(push, vec![HOOK_LEFT_CONTENT.to_owned()]))
            }
            Ok(_) => Ok(()),
            Err(error) => {
                tracing::warn!(%error, "the Git LFS server was not asked after the pre-push hook");
                Ok(())
            }
        }
    }
}

pub(crate) fn upload_or_refuse(
    repo: &Repository,
    push: &LfsPush<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<Option<PushWarning>, Error> {
    match upload_before_push(repo, push, checkpoint)? {
        (Some(unsent), _) => Err(unsent.refusal(push)),
        (None, unchecked) => Ok(unchecked),
    }
}

pub(crate) fn upload_before_push(
    repo: &Repository,
    push: &LfsPush<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<(Option<Unsent>, Option<PushWarning>), Error> {
    let skips = std::env::var(SKIP_VARIABLE)
        .is_ok_and(|value| Config::parse_bool(value).is_ok_and(|skips| skips));
    if skips {
        return Ok((None, None));
    }
    let found = pushed_pointers(repo, push, checkpoint)?;
    if found.pushed.is_empty() {
        return Ok((None, None));
    }
    let config = repo.config().map_err(failed)?;
    let tracked = tracked_config(repo, &[])?;
    let configs = (&config, tracked.as_ref());
    let (absent, unchecked) = match local_destination(repo, push, configs)? {
        Some(destination) => (copied_to(repo, &destination, &found.pushed, checkpoint)?, None),
        None => match sent_to_server(repo, push, configs, &found, checkpoint)? {
            Sent::Done(absent, unchecked) => (absent, unchecked),
            Sent::Not(unsent) => return Ok((Some(unsent), None)),
        },
    };
    if absent.is_empty() || allows_incomplete(&config, tracked.as_ref())? {
        return Ok((None, unchecked));
    }
    Err(missing_content(push, &found.pushed, &absent))
}

fn pushed_pointers<'repo>(
    repo: &'repo Repository,
    push: &LfsPush<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<Found<'repo>, Error> {
    let mut found =
        Found { repo, seen: HashMap::new(), pushed: BTreeMap::new(), paths: BTreeSet::new() };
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
    Ok(found)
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
    seen: HashMap<Oid, bool>,
    pushed: BTreeMap<String, Pushed>,
    paths: BTreeSet<PathBuf>,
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
        match self.seen.get(&id) {
            Some(true) => return self.named(path),
            Some(false) => return Ok(()),
            None => {}
        }
        let odb = self.repo.odb().map_err(failed)?;
        let pointer = committed_pointer(&odb, id)?;
        self.seen.insert(id, pointer.is_some());
        let Some(pointer) = pointer else { return Ok(()) };
        let object = LfsObject::named_by(&pointer);
        let key = object.oid().to_owned();
        self.pushed.insert(key, Pushed { object, path: path.to_path_buf(), commit });
        self.named(path)
    }

    fn named(&mut self, path: &Path) -> Result<(), Error> {
        self.paths.insert(path.to_path_buf());
        if self.pushed.len() > MAX_PUSHED_OBJECTS || self.paths.len() > MAX_PUSHED_OBJECTS {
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
    let url = match push_address(config, tracked, push.remote_name)? {
        PushAddress::User(url) => {
            let path = repository_path(repo)?;
            rewritten_configured_url(path, push.environment, &url)?
        }
        PushAddress::Repository => return Ok(None),
        PushAddress::Remote => push.url.to_owned(),
    };
    local_source(repo, &url)
}

fn repository_path(repo: &Repository) -> Result<&str, Error> {
    repository_root(repo).to_str().ok_or_else(|| invalid(NOT_UTF8))
}

fn copied_to(
    repo: &Repository,
    destination: &Repository,
    pushed: &BTreeMap<String, Pushed>,
    checkpoint: Checkpoint<'_>,
) -> Result<Vec<String>, Error> {
    let mut absent = Vec::new();
    for (oid, Pushed { object, .. }) in pushed {
        match verified_object_file(repo, object, checkpoint)? {
            Some(file) => store_object_file(destination, object, &file, checkpoint)?,
            None if verified_object_file(destination, object, checkpoint)?.is_some() => {}
            None => absent.push(oid.clone()),
        }
    }
    Ok(absent)
}

enum Sent {
    Done(Vec<String>, Option<PushWarning>),
    Not(Unsent),
}

fn cannot_upload(error: &Error) -> bool {
    matches!(
        error,
        Error::LfsDownload {
            reason: LfsDownloadRefusal::TransferUnsupported | LfsDownloadRefusal::SignInUnsupported,
            ..
        }
    )
}

fn sent_to_server(
    repo: &Repository,
    push: &LfsPush<'_>,
    configs: (&Config, Option<&Config>),
    found: &Found<'_>,
    checkpoint: Checkpoint<'_>,
) -> Result<Sent, Error> {
    let destination = LfsDestination { remote_name: push.remote_name, push_url: Some(push.url) };
    let resolved = LfsServer::resolve_for_upload(
        repo,
        repository_path(repo)?,
        configs,
        &destination,
        push.allowed,
        push.environment,
    );
    let server = match resolved {
        Ok(server) => server,
        Err(error) if cannot_upload(&error) => return Ok(Sent::Not(Unsent::unasked(error))),
        Err(error) => return Err(explained(push, error)),
    };
    if server.standalone_agent().is_some() {
        let reason = LfsDownloadRefusal::TransferUnsupported;
        let error = Error::LfsDownload { host: None, reason };
        return Ok(Sent::Not(Unsent::unasked(error)));
    }
    let objects: Vec<_> = found.pushed.values().map(|pushed| pushed.object.clone()).collect();
    match uploaded(push, &server, &objects, &found.paths, checkpoint) {
        Ok((absent, unchecked)) => Ok(Sent::Done(absent, unchecked)),
        Err(error) if cannot_upload(&error) => {
            Ok(Sent::Not(Unsent { reason: error, query: Some((server, objects)) }))
        }
        Err(error) => Err(explained(push, error)),
    }
}

fn uploaded(
    push: &LfsPush<'_>,
    server: &Arc<LfsServer>,
    objects: &[LfsObject],
    paths: &BTreeSet<PathBuf>,
    checkpoint: Checkpoint<'_>,
) -> Result<(Vec<String>, Option<PushWarning>), Error> {
    let unchecked = refuse_locked(push, server, paths, checkpoint)?;
    let is_cancelled = || checkpoint().is_err();
    let sent =
        with_source(&is_cancelled, |source, stopped| source.upload(server, objects, stopped));
    checkpoint()?;
    let mut absent = Vec::new();
    for (object, error) in sent? {
        match error {
            Error::LfsDownload { reason: LfsDownloadRefusal::NotOnServer, .. } => {
                absent.push(object.oid().to_owned());
            }
            error => return Err(error),
        }
    }
    Ok((absent, unchecked))
}

fn refuse_locked(
    push: &LfsPush<'_>,
    server: &Arc<LfsServer>,
    paths: &BTreeSet<PathBuf>,
    checkpoint: Checkpoint<'_>,
) -> Result<Option<PushWarning>, Error> {
    let required = server.verifies_locks();
    if required == Some(false) {
        return Ok(None);
    }
    let is_cancelled = || checkpoint().is_err();
    let asked = with_source(&is_cancelled, |source, stopped| {
        source.foreign_locks(server, push.destination_ref, stopped)
    });
    checkpoint()?;
    let locks = match asked {
        Ok(Some(locks)) => locks,
        Ok(None) if required.is_none() => return Ok(None),
        Ok(None) => return Err(rejected(push, vec![LOCKS_UNSUPPORTED.to_owned()])),
        Err(error) if required.is_none() && is_server_answer(&error) => {
            tracing::warn!(%error, "the Git LFS locks were not checked before the push");
            return Ok(Some(locks_unchecked(&error)));
        }
        Err(error) => return Err(error),
    };
    let held = locks.iter().filter(|lock| paths.contains(Path::new(&lock.path)));
    let reasons: Vec<_> = held
        .take(MAX_NAMED_FILES)
        .map(|lock| {
            let (path, owner) = (one_line(&lock.path), one_line(&lock.owner));
            format!("{path} is locked by {owner}")
        })
        .collect();
    if reasons.is_empty() { Ok(None) } else { Err(rejected(push, reasons)) }
}

fn locks_unchecked(error: &Error) -> PushWarning {
    match error {
        Error::LfsDownload { host, reason } => {
            PushWarning::LocksUnchecked { host: host.clone(), reason: reason.to_string() }
        }
        error => PushWarning::LocksUnchecked { host: None, reason: error.to_string() },
    }
}

fn is_server_answer(error: &Error) -> bool {
    matches!(
        error,
        Error::LfsDownload {
            reason: LfsDownloadRefusal::TimedOut
                | LfsDownloadRefusal::Unreachable
                | LfsDownloadRefusal::SignInRefused
                | LfsDownloadRefusal::AccessRefused
                | LfsDownloadRefusal::RateLimited
                | LfsDownloadRefusal::StorageRefused
                | LfsDownloadRefusal::AnswerInvalid,
            ..
        }
    )
}

fn one_line(text: &str) -> String {
    let printed = printable(text);
    let words: Vec<_> = printed.split_whitespace().collect();
    words.join(" ").chars().take(MAX_LOCK_TEXT_CHARS).collect()
}

fn explained(push: &LfsPush<'_>, error: Error) -> Error {
    match error {
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageRefused, .. } => {
            rejected(push, vec![UPLOAD_NOT_ACCEPTED.to_owned()])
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
