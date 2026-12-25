use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::{materialize_from, require_unfiltered_checkout};
use crate::credentials::{RemoteIntent, RepositoryCredentials};
use crate::remotes::{RemoteSession, SshContext, fetch_url, filesystem_remote_path};
use crate::repository::git_err;
use git2::build::{CheckoutBuilder, CloneLocal, RepoBuilder};
use git2::{ErrorCode, FetchOptions, Remote, RemoteRedirect, Repository};
use rustix::fs::{
    AtFlags, Dir, Mode, OFlags, fchmod, fstat, mkdirat, open, openat, statat, unlinkat,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use rustix::fs::{RenameFlags, renameat_with};
use rustix::io::Errno;
use rustix::process::geteuid;
use shared_errors::{CheckoutFilterRefusal, Error, RemoteCloneRefusal, Result, TransportCause};
use shared_types::remote_clone::{
    CloneCheckoutFailure, CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination,
    CloneFailure, CloneProgressUpdate, CloneStage, CloneUrl,
};
use shared_types::remote_protocol::{MAX_DETAIL_CHARACTERS, ProtocolText};
use shared_types::text_safety::is_bidi_control;

const SHALLOW_TRANSFER_DEPTH: i32 = 1;
const SHALLOW_FILE: &str = "shallow";
const NO_COMMIT: [ErrorCode; 3] = [ErrorCode::Peel, ErrorCode::InvalidSpec, ErrorCode::NotFound];
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(250);
const MAX_REMOVAL_DEPTH: usize = 64;
const STARTING_UNITS: u32 = 0;
const STAGING_RANDOM_BYTES: usize = 16;
const STAGING_CREATE_ATTEMPTS: usize = 16;
const STAGING_PREFIX: &str = ".gitvane-clone-";

const CLONE_OPERATION: &str = "remote_clone";
const CLEANUP_OPERATION: &str = "remote_clone_cleanup";
const REMOVAL_DEPTH_DETAIL: &str = "the partial clone destination is nested beyond the sweep limit";

const CURRENT_DIRECTORY: &[u8] = b".";
const PARENT_DIRECTORY: &[u8] = b"..";
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const STAGING_MODE: Mode = Mode::RWXU;
const STAGING_INVALID_DETAIL: &str = "the private clone staging directory is invalid";
const STAGING_EXHAUSTED_DETAIL: &str = "private clone staging directory creation exhausted";

const DETAIL_SEPARATOR: &str = " ";
const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const USERINFO_SEPARATOR: char = '@';
const REDACTED_USERINFO: &str = "***";

fn refusal(reason: RemoteCloneRefusal) -> Error {
    Error::RemoteClone { reason }
}

fn invalid_destination() -> Error {
    refusal(RemoteCloneRefusal::InvalidDestination)
}

fn spawn_refusal(detail: impl Into<String>) -> Error {
    Error::Git { operation: CLONE_OPERATION, detail: detail.into() }
}

fn cleanup_refusal(detail: impl Into<String>) -> Error {
    Error::Git { operation: CLEANUP_OPERATION, detail: detail.into() }
}

fn cleanup_errno(error: Errno) -> Error {
    cleanup_refusal(error.to_string())
}

#[derive(Debug, Clone, Default)]
pub struct CloneCancelHandle(Arc<AtomicBool>);

impl CloneCancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

pub struct CloneProcess {
    url: CloneUrl,
    destination: CloneDestination,
    credential_mode: CloneCredentialMode,
    depth_mode: CloneDepthMode,
    credentials: Arc<dyn RepositoryCredentials>,
    cancel: CloneCancelHandle,
}

impl CloneProcess {
    pub fn new(
        url: CloneUrl,
        destination: CloneDestination,
        credential_mode: CloneCredentialMode,
        depth_mode: CloneDepthMode,
        credentials: Arc<dyn RepositoryCredentials>,
    ) -> Self {
        let cancel = CloneCancelHandle::new();
        Self { url, destination, credential_mode, depth_mode, credentials, cancel }
    }

    pub fn cancel_handle(&self) -> CloneCancelHandle {
        self.cancel.clone()
    }

    pub fn run(self, mut on_progress: impl FnMut(CloneProgressUpdate)) -> Result<CloneCompletion> {
        self.run_inner(&mut on_progress, |_, _| Ok(()))
    }

    pub fn run_with_parent_guard<G>(
        self,
        mut on_progress: impl FnMut(CloneProgressUpdate),
        guard: impl FnOnce(&CloneDestination, &OwnedFd) -> Result<G>,
    ) -> Result<CloneCompletion> {
        self.run_inner(&mut on_progress, guard)
    }

    fn run_inner<G>(
        self,
        on_progress: &mut impl FnMut(CloneProgressUpdate),
        guard: impl FnOnce(&CloneDestination, &OwnedFd) -> Result<G>,
    ) -> Result<CloneCompletion> {
        supported_credential_mode(self.credential_mode)?;
        let parent = open_destination_parent(&self.destination)?;
        let segment = destination_segment(&self.destination)?;
        let parent_guard = guard(&self.destination, &parent)?;
        match statat(&parent, &segment, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => {}
            Ok(_) => return Err(invalid_destination()),
            Err(error) => return Err(spawn_refusal(error.to_string())),
        }
        let (staging_name, staging) = create_staging_directory(&parent)?;
        drop(parent_guard);
        on_progress(CloneProgressUpdate {
            stage: CloneStage::Starting,
            completed_units: STARTING_UNITS,
            total_units: None,
        });
        let transferred = self.transfer(&parent, &staging_name, &staging, on_progress);
        let (repository, head_oid) = match transferred {
            Ok(transferred) => transferred,
            Err(error) => {
                let removed = remove_staging_directory(&parent, &staging_name, &staging);
                if self.cancel.is_cancelled() {
                    return removed.map(|()| CloneCompletion::Cancelled);
                }
                let failure = transfer_failure(&error);
                let mut detail = failure_reason(error);
                if let Err(fault) = removed {
                    push_detail(&mut detail, &fault.to_string());
                }
                return Ok(CloneCompletion::Failed { failure, detail: failure_detail(&detail) });
            }
        };
        let checked_out = match &head_oid {
            Some(_) => self.check_out(&repository, on_progress),
            None => Ok(()),
        };
        drop(repository);
        let checkout_failure = match checked_out {
            Ok(()) => None,
            Err(_) if self.cancel.is_cancelled() => {
                return remove_staging_directory(&parent, &staging_name, &staging)
                    .map(|()| CloneCompletion::Cancelled);
            }
            Err(error) => {
                Some(CloneCheckoutFailure { detail: failure_detail(&failure_reason(error)) })
            }
        };
        if let Err(error) = promote_staging(&parent, &staging_name, &segment) {
            remove_staging_directory(&parent, &staging_name, &staging)?;
            return Err(match error {
                Errno::EXIST => invalid_destination(),
                error => spawn_refusal(error.to_string()),
            });
        }
        Ok(CloneCompletion::Succeeded { head_oid, destination: self.destination, checkout_failure })
    }

    fn transfer(
        &self,
        parent: &OwnedFd,
        staging_name: &CStr,
        staging: &OwnedFd,
        on_progress: &mut impl FnMut(CloneProgressUpdate),
    ) -> Result<(Repository, Option<String>)> {
        let failed = |error| git_err(CLONE_OPERATION, error);
        let name = staging_name.to_string_lossy();
        let path = Path::new(self.destination.parent()).join(&*name);
        let remote = Remote::create_detached(self.url.as_str()).map_err(failed)?;
        let local = filesystem_remote_path(fetch_url(&remote)?)?;
        let shallow = self.depth_mode == CloneDepthMode::Shallow;
        let repository = self.download(&remote, &path, shallow && local.is_none(), on_progress)?;
        if let Some(source) = local {
            if shallow {
                cut_history(&repository)?;
            } else {
                keep_history_boundary(&source, &repository)?;
            }
        }
        let named =
            openat(parent, staging_name, DIRECTORY_FLAGS, Mode::empty()).map_err(cleanup_errno)?;
        ensure_same_directory(&named, staging)?;
        let head_oid = match repository.head() {
            Ok(head) => Some(head.peel_to_commit().map_err(failed)?.id().to_string()),
            Err(error) if error.code() == ErrorCode::UnbornBranch => None,
            Err(error) => return Err(failed(error)),
        };
        Ok((repository, head_oid))
    }

    fn download(
        &self,
        remote: &Remote<'_>,
        path: &Path,
        shallow: bool,
        on_progress: &mut impl FnMut(CloneProgressUpdate),
    ) -> Result<Repository> {
        let source = self.credentials.for_repository(path, Arc::clone(&self.cancel.0));
        let cancelled = || self.cancel.is_cancelled();
        let context = SshContext {
            cancelled: Some(&cancelled),
            ..SshContext::detached(GitEnvironmentPolicy::ScrubInherited)
        };
        let session =
            RemoteSession::open(fetch_url(remote)?, source.as_ref(), RemoteIntent::Fetch, context)?;
        let (mut callbacks, proxy) = session.connection_options(remote, RemoteIntent::Fetch)?;
        let mut gate = ProgressGate::default();
        callbacks.transfer_progress(move |progress| {
            let update = transfer_update(&progress);
            if gate.admits(&update) {
                on_progress(update);
            }
            !self.cancel.is_cancelled()
        });
        callbacks.sideband_progress(|_| !self.cancel.is_cancelled());
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        if shallow {
            options.depth(SHALLOW_TRANSFER_DEPTH);
        }
        let mut checkout = CheckoutBuilder::new();
        checkout.dry_run();
        let repository = RepoBuilder::new()
            .fetch_options(options)
            .clone_local(CloneLocal::None)
            .with_checkout(checkout)
            .clone(self.url.as_str(), path)
            .map_err(|error| session.error(CLONE_OPERATION, error))?;
        session.authenticated()?;
        Ok(repository)
    }

    fn check_out(
        &self,
        repository: &Repository,
        on_progress: &mut impl FnMut(CloneProgressUpdate),
    ) -> Result<()> {
        let failed = |error| git_err(CLONE_OPERATION, error);
        let mut gate = ProgressGate::default();
        let mut checkout = CheckoutBuilder::new();
        checkout.force().cancellable_progress(|_, completed, total| {
            if total > 0 {
                let update = progress_update(CloneStage::CheckingOut, completed, total);
                if gate.admits(&update) {
                    on_progress(update);
                }
            }
            !self.cancel.is_cancelled()
        });
        match require_unfiltered_checkout(repository, None, None, &checkout) {
            Err(Error::CheckoutFilterUnavailable {
                reason: CheckoutFilterRefusal::Libgit2Checkout,
                ..
            }) => {
                let head = repository.head().map_err(failed)?;
                let tree = head.peel_to_tree().map_err(failed)?;
                return materialize_from(
                    repository,
                    None,
                    &tree,
                    GitEnvironmentPolicy::ScrubInherited,
                );
            }
            admitted => admitted?,
        }
        .checkout_head(Some(&mut checkout))
        .map_err(failed)
    }
}

fn cut_history(repository: &Repository) -> Result<()> {
    let failed = |error| git_err(CLONE_OPERATION, error);
    let mut tips = BTreeSet::new();
    for reference in repository.references().map_err(failed)? {
        match reference.map_err(failed)?.peel_to_commit() {
            Ok(commit) if commit.parent_count() > 0 => {
                tips.insert(format!("{}\n", commit.id()));
            }
            Ok(_) => {}
            Err(error) if NO_COMMIT.contains(&error.code()) => {}
            Err(error) => return Err(failed(error)),
        }
    }
    if tips.is_empty() {
        return Ok(());
    }
    std::fs::write(repository.commondir().join(SHALLOW_FILE), tips.into_iter().collect::<String>())
        .map_err(|error| spawn_refusal(error.to_string()))
}

fn keep_history_boundary(source: &Path, repository: &Repository) -> Result<()> {
    let source = Repository::open(source).map_err(|error| git_err(CLONE_OPERATION, error))?;
    if source.is_shallow() {
        std::fs::copy(
            source.commondir().join(SHALLOW_FILE),
            repository.commondir().join(SHALLOW_FILE),
        )
        .map_err(|error| spawn_refusal(error.to_string()))?;
    }
    Ok(())
}

fn transfer_update(progress: &git2::Progress<'_>) -> CloneProgressUpdate {
    let receiving = progress.received_objects() < progress.total_objects();
    let (stage, completed, total) = if receiving {
        (CloneStage::Receiving, progress.received_objects(), progress.total_objects())
    } else {
        (CloneStage::Resolving, progress.indexed_deltas(), progress.total_deltas())
    };
    progress_update(stage, completed, total)
}

fn progress_update(stage: CloneStage, completed: usize, total: usize) -> CloneProgressUpdate {
    CloneProgressUpdate {
        stage,
        completed_units: completed.min(u32::MAX as usize) as u32,
        total_units: u32::try_from(total).ok(),
    }
}

#[derive(Default)]
struct ProgressGate(Option<(CloneStage, Instant)>);

impl ProgressGate {
    fn admits(&mut self, update: &CloneProgressUpdate) -> bool {
        let admitted = self.0.is_none_or(|(stage, emitted)| {
            stage != update.stage
                || update.total_units == Some(update.completed_units)
                || emitted.elapsed() >= PROGRESS_EMIT_INTERVAL
        });
        if admitted {
            self.0 = Some((update.stage, Instant::now()));
        }
        admitted
    }
}

fn transfer_failure(error: &Error) -> CloneFailure {
    match error {
        Error::Authentication { .. }
        | Error::MissingCredential { .. }
        | Error::CredentialHelper { .. } => CloneFailure::AuthenticationRejected,
        Error::Transport {
            cause:
                TransportCause::Dns
                | TransportCause::Unreachable
                | TransportCause::ConnectionRefused
                | TransportCause::TimedOut,
            ..
        } => CloneFailure::HostUnreachable,
        _ => CloneFailure::GitFailed,
    }
}

fn failure_reason(error: Error) -> String {
    match error {
        Error::Git { detail, .. } => detail,
        error => error.to_string(),
    }
}

fn supported_credential_mode(mode: CloneCredentialMode) -> Result<()> {
    match mode {
        CloneCredentialMode::HostCredentials => Ok(()),
    }
}

fn open_destination_parent(destination: &CloneDestination) -> Result<OwnedFd> {
    open(destination.parent(), DIRECTORY_FLAGS, Mode::empty()).map_err(|_| invalid_destination())
}

fn destination_segment(destination: &CloneDestination) -> Result<CString> {
    CString::new(destination.final_segment()).map_err(|_| invalid_destination())
}

fn create_staging_directory(parent: &OwnedFd) -> Result<(CString, OwnedFd)> {
    for _ in 0..STAGING_CREATE_ATTEMPTS {
        let mut random = [0_u8; STAGING_RANDOM_BYTES];
        getrandom::fill(&mut random).map_err(|error| spawn_refusal(error.to_string()))?;
        let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let name = CString::new(format!("{STAGING_PREFIX}{suffix}"))
            .map_err(|_| cleanup_refusal(STAGING_INVALID_DETAIL))?;
        match mkdirat(parent, &name, STAGING_MODE) {
            Ok(()) => {
                let directory = match openat(parent, &name, DIRECTORY_FLAGS, Mode::empty()) {
                    Ok(directory) => directory,
                    Err(error) => return Err(cleanup_errno(error)),
                };
                let stat = fstat(&directory).map_err(cleanup_errno)?;
                if stat.st_uid != geteuid().as_raw() {
                    return Err(cleanup_refusal(STAGING_INVALID_DETAIL));
                }
                let validated = (|| {
                    fchmod(&directory, STAGING_MODE).map_err(cleanup_errno)?;
                    let stat = fstat(&directory).map_err(cleanup_errno)?;
                    if stat.st_mode & libc::S_IRWXU != libc::S_IRWXU
                        || stat.st_mode & libc::S_IRWXG != 0
                        || stat.st_mode & libc::S_IRWXO != 0
                        || !directory_children(&directory)?.is_empty()
                    {
                        return Err(cleanup_refusal(STAGING_INVALID_DETAIL));
                    }
                    Ok(())
                })();
                if let Err(error) = validated {
                    remove_staging_directory(parent, &name, &directory)?;
                    return Err(error);
                }
                return Ok((name, directory));
            }
            Err(Errno::EXIST) => {}
            Err(error) => return Err(cleanup_errno(error)),
        }
    }
    Err(cleanup_refusal(STAGING_EXHAUSTED_DETAIL))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn promote_staging(parent: &OwnedFd, staging: &CStr, destination: &CStr) -> rustix::io::Result<()> {
    renameat_with(parent, staging, parent, destination, RenameFlags::NOREPLACE)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn promote_staging(
    _parent: &OwnedFd,
    _staging: &CStr,
    _destination: &CStr,
) -> rustix::io::Result<()> {
    Err(Errno::NOSYS)
}

fn remove_staging_directory(parent: &OwnedFd, name: &CStr, staging: &OwnedFd) -> Result<()> {
    remove_directory_contents(staging, MAX_REMOVAL_DEPTH)?;
    let named = openat(parent, name, DIRECTORY_FLAGS, Mode::empty()).map_err(cleanup_errno)?;
    ensure_same_directory(&named, staging)?;
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(cleanup_errno)
}

fn ensure_same_directory(named: &OwnedFd, owned: &OwnedFd) -> Result<()> {
    let named_stat = fstat(named).map_err(cleanup_errno)?;
    let owned_stat = fstat(owned).map_err(cleanup_errno)?;
    if named_stat.st_dev != owned_stat.st_dev || named_stat.st_ino != owned_stat.st_ino {
        return Err(cleanup_refusal(STAGING_INVALID_DETAIL));
    }
    Ok(())
}

fn remove_directory_tree(parent: &OwnedFd, name: &CStr, depth: usize) -> Result<()> {
    let directory = match openat(parent, name, DIRECTORY_FLAGS, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(cleanup_errno(error)),
    };
    remove_directory_contents(&directory, depth)?;
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(cleanup_errno)
}

fn remove_directory_contents(directory: &OwnedFd, depth: usize) -> Result<()> {
    let Some(remaining) = depth.checked_sub(1) else {
        return Err(cleanup_refusal(REMOVAL_DEPTH_DETAIL));
    };
    for child in directory_children(directory)? {
        match unlinkat(directory, child.as_c_str(), AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(Errno::ISDIR) | Err(Errno::PERM) => {
                remove_directory_tree(directory, child.as_c_str(), remaining)?;
            }
            Err(error) => return Err(cleanup_errno(error)),
        }
    }
    Ok(())
}

fn directory_children(directory: &OwnedFd) -> Result<Vec<CString>> {
    let listing = Dir::read_from(directory).map_err(cleanup_errno)?;
    let mut children = Vec::new();
    for entry in listing {
        let entry = entry.map_err(cleanup_errno)?;
        let name = entry.file_name();
        let raw = name.to_bytes();
        if raw == CURRENT_DIRECTORY || raw == PARENT_DIRECTORY {
            continue;
        }
        children.push(name.to_owned());
    }
    Ok(children)
}

fn push_detail(detail: &mut String, addition: &str) {
    detail.push_str(DETAIL_SEPARATOR);
    detail.push_str(addition);
}

fn failure_detail(excerpt: &str) -> Option<ProtocolText> {
    let words: Vec<String> = excerpt.split_whitespace().map(redact_userinfo).collect();
    let joined = words.join(DETAIL_SEPARATOR);
    let bounded: String = joined
        .chars()
        .filter(|character| !character.is_control() && !is_bidi_control(*character))
        .take(MAX_DETAIL_CHARACTERS)
        .collect();
    ProtocolText::try_from(bounded).ok()
}

fn redact_userinfo(word: &str) -> String {
    let Some((scheme, rest)) = word.split_once(SCHEME_SEPARATOR) else {
        return word.to_owned();
    };
    let (authority, path) = match rest.find(PATH_SEPARATOR) {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    match authority.rsplit_once(USERINFO_SEPARATOR) {
        Some((_, host)) => {
            format!("{scheme}{SCHEME_SEPARATOR}{REDACTED_USERINFO}{USERINFO_SEPARATOR}{host}{path}")
        }
        None => word.to_owned(),
    }
}
