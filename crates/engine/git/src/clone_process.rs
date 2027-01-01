use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::{materialize_from, require_unfiltered_checkout};
use crate::clone_source::CloneSource;
use crate::credentials::{RemoteIntent, RepositoryCredentials};
use crate::external_filter::{FilterUse, with_filters};
use crate::git_environment::{HOOKS_PATH_CONFIG, optional_config, with_unattended_processes};
use crate::programs::hooks::HookEnvironment;
use crate::remote_guard::FirstSeen;
use crate::remotes::{RemoteSession, SshContext, fetch_url};
use crate::repository::git_err;
use crate::worktrees::POST_CHECKOUT_HOOK;
use git2::build::{CheckoutBuilder, CloneLocal, RepoBuilder};
use git2::{
    ErrorCode, FetchOptions, Oid, Remote, RemoteRedirect, Repository, RepositoryInitOptions,
};
use rustix::fs::{
    AtFlags, Dir, Mode, OFlags, fchmod, fstat, mkdirat, open, openat, statat, unlinkat,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use rustix::fs::{RenameFlags, renameat_with};
use rustix::io::Errno;
use rustix::process::geteuid;
use shared_errors::{
    CheckoutFilterRefusal, Error, RemoteCloneRefusal, Result, SSH_HOST_KEY_OPERATION,
    TransportCause,
};
use shared_types::remote_clone::{
    CloneCheckoutFailure, CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination,
    CloneFailure, CloneProgressUpdate, CloneStage, CloneUrl,
};
use shared_types::remote_protocol::{MAX_DETAIL_CHARACTERS, ProtocolText};
use shared_types::text_safety::is_bidi_control;

const SHALLOW_TRANSFER_DEPTH: i32 = 1;
const SHALLOW_FILE: &str = "shallow";
const NO_COMMIT: [ErrorCode; 3] = [ErrorCode::Peel, ErrorCode::InvalidSpec, ErrorCode::NotFound];
const CHECKOUT_PROGRAM_LIMIT: Duration = Duration::from_secs(30 * 60);
const UNREACHABLE_HOOK: [ErrorKind; 3] =
    [ErrorKind::NotFound, ErrorKind::NotADirectory, ErrorKind::PermissionDenied];
const GIT_DIRECTORY: &str = ".git";
const SOURCE_NOT_COPIED: &str = "the objects of the source were not copied";
const CLONE_CANCELLED: &str = "the clone was cancelled";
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
            _ if self.cancel.is_cancelled() => {
                return remove_staging_directory(&parent, &staging_name, &staging)
                    .map(|()| CloneCompletion::Cancelled);
            }
            Ok(()) => None,
            Err(error) => Some(checkout_failure_of(error)),
        };
        if let Err(error) = promote_staging(&parent, &staging_name, &segment) {
            remove_staging_directory(&parent, &staging_name, &staging)?;
            return Err(match error {
                Errno::EXIST => invalid_destination(),
                error => spawn_refusal(error.to_string()),
            });
        }
        let checkout_failure = match (checkout_failure, &head_oid) {
            (None, Some(head)) => self.run_post_checkout_hook(head).err().map(checkout_failure_of),
            (failure, _) => failure,
        };
        if self.cancel.is_cancelled() {
            return remove_staging_directory(&parent, &segment, &staging)
                .map(|()| CloneCompletion::Cancelled);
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
        let reporter =
            RefCell::new(Reporter { gate: ProgressGate::default(), on_progress, clone: self });
        let typed = self.url.as_str();
        let named = Remote::create_detached(typed).map_err(failed)?;
        let address = fetch_url(&named)?;
        let source = CloneSource::resolve(
            address,
            Path::new(self.destination.parent()),
            &mut |completed, total| reporter.borrow_mut().receiving(completed, total),
        )?;
        let url = match &source {
            Some(source) => source.fetch_url(),
            None => typed.to_owned(),
        };
        let remote = Remote::create_detached(url.as_str()).map_err(failed)?;
        let repository = self.download(&remote, &url, &path, source.as_ref(), &reporter)?;
        if let Some(source) = &source {
            if self.depth_mode == CloneDepthMode::Shallow {
                cut_history(&repository)?;
            } else {
                keep_history_boundary(source.repository(), &repository)?;
            }
            source.name_remote(&repository, (address != typed).then_some(typed))?;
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

    fn download<F: FnMut(CloneProgressUpdate)>(
        &self,
        remote: &Remote<'_>,
        url: &str,
        path: &Path,
        local: Option<&CloneSource>,
        reporter: &RefCell<Reporter<'_, F>>,
    ) -> Result<Repository> {
        let shallow = self.depth_mode == CloneDepthMode::Shallow;
        let source = self.credentials.for_repository(path, Arc::clone(&self.cancel.0));
        let cancelled = || self.cancel.is_cancelled();
        let context = SshContext {
            cancelled: Some(&cancelled),
            ..SshContext::detached(GitEnvironmentPolicy::ScrubInherited)
        };
        let session =
            RemoteSession::open(fetch_url(remote)?, source.as_ref(), RemoteIntent::Fetch, context)?;
        let (mut callbacks, proxy) = session.connection_options(remote, RemoteIntent::Fetch)?;
        callbacks
            .transfer_progress(|progress| reporter.borrow_mut().report(transfer_update(&progress)));
        callbacks.sideband_progress(|_| !self.cancel.is_cancelled());
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        if shallow && local.is_none() {
            options.depth(SHALLOW_TRANSFER_DEPTH);
        }
        let mut checkout = CheckoutBuilder::new();
        checkout.dry_run();
        let copy_failure = FirstSeen::<Error>::default();
        let repository = RepoBuilder::new()
            .fetch_options(options)
            .clone_local(CloneLocal::None)
            .with_checkout(checkout)
            .repository_create(|path| {
                let clone = Repository::init_opts(path, &RepositoryInitOptions::new())?;
                if let Some(local) = local {
                    copy_source_objects(local, &clone, shallow, reporter).map_err(|error| {
                        copy_failure.record(error);
                        git2::Error::from_str(SOURCE_NOT_COPIED)
                    })?;
                }
                Ok(clone)
            })
            .clone(url, path)
            .map_err(|error| match copy_failure.take() {
                Some(failure) => failure,
                None => session.error(CLONE_OPERATION, error),
            })?;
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
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let checkpoint = || {
            if self.cancel.is_cancelled() { Err(spawn_refusal(CLONE_CANCELLED)) } else { Ok(()) }
        };
        let is_written =
            with_filters(repository, environment, FilterUse::Checkout, &checkpoint, || {
                match require_unfiltered_checkout(repository, None, None, &checkout) {
                    Err(Error::CheckoutFilterUnavailable {
                        reason: CheckoutFilterRefusal::Libgit2Checkout,
                        ..
                    }) => return Ok(false),
                    admitted => admitted?,
                }
                .checkout_head(Some(&mut checkout))
                .map_err(failed)?;
                Ok(true)
            })?;
        if is_written {
            return Ok(());
        }
        let head = repository.head().map_err(failed)?;
        let tree = head.peel_to_tree().map_err(failed)?;
        with_unattended_processes(CHECKOUT_PROGRAM_LIMIT, &self.cancel.0, || {
            materialize_from(repository, None, &tree, environment, &[], &BTreeSet::new())
        })
    }

    fn run_post_checkout_hook(&self, head: &str) -> Result<()> {
        let failed = |error| git_err(CLONE_OPERATION, error);
        let path = Path::new(self.destination.as_str());
        let git_directory = path.join(GIT_DIRECTORY);
        let repository = open_local_repository(&git_directory)?;
        let none = crate::validation::repository_zero_oid(&repository).map_err(failed)?;
        if !hook_is_outside_the_clone(&repository, path)? {
            return Ok(());
        }
        let head = Oid::from_str(head).map_err(failed)?;
        let _location =
            HookEnvironment::add([("GIT_DIR", repository.path().as_os_str().to_owned())]);
        with_unattended_processes(CHECKOUT_PROGRAM_LIMIT, &self.cancel.0, || {
            crate::worktrees::run_post_checkout_hook(
                path,
                &git_directory,
                none,
                head,
                GitEnvironmentPolicy::ScrubInherited,
            )
        })
    }
}

fn hook_is_outside_the_clone(repository: &Repository, clone: &Path) -> Result<bool> {
    let config =
        crate::caller_config::load(Some(repository), GitEnvironmentPolicy::ScrubInherited)?;
    let Some(hooks) = optional_config(config.get_path(HOOKS_PATH_CONFIG), CLONE_OPERATION)? else {
        return Ok(true);
    };
    if !hooks.is_absolute() {
        return Ok(false);
    }
    let resolved = |path: &Path| match path.canonicalize() {
        Ok(path) => Ok(Some(path)),
        Err(error) if UNREACHABLE_HOOK.contains(&error.kind()) => Ok(None),
        Err(error) => Err(spawn_refusal(error.to_string())),
    };
    let Some(clone) = resolved(clone)? else { return Ok(false) };
    let hook = hooks.join(POST_CHECKOUT_HOOK);
    for path in hook.ancestors() {
        match resolved(path)? {
            Some(path) if !path.starts_with(&clone) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

struct Reporter<'a, F> {
    gate: ProgressGate,
    on_progress: &'a mut F,
    clone: &'a CloneProcess,
}

impl<F: FnMut(CloneProgressUpdate)> Reporter<'_, F> {
    fn report(&mut self, update: CloneProgressUpdate) -> bool {
        if self.gate.admits(&update) {
            (self.on_progress)(update);
        }
        !self.clone.cancel.is_cancelled()
    }

    fn receiving(&mut self, completed: usize, total: usize) -> bool {
        self.report(progress_update(CloneStage::Receiving, completed, total))
    }
}

fn copy_source_objects<F: FnMut(CloneProgressUpdate)>(
    source: &CloneSource,
    clone: &Repository,
    only_tips: bool,
    reporter: &RefCell<Reporter<'_, F>>,
) -> Result<()> {
    let mut copied = None;
    source.copy_objects(clone, only_tips, &mut |completed, total| {
        copied = Some(total);
        reporter.borrow_mut().receiving(completed, total)
    })?;
    match copied {
        Some(total)
            if !reporter.borrow_mut().report(progress_update(
                CloneStage::Resolving,
                total,
                total,
            )) =>
        {
            Err(spawn_refusal(CLONE_CANCELLED))
        }
        _ => Ok(()),
    }
}

fn checkout_failure_of(error: Error) -> CloneCheckoutFailure {
    CloneCheckoutFailure { detail: failure_detail(&failure_reason(error)) }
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

pub(crate) fn open_local_repository(path: &Path) -> Result<Repository> {
    Repository::open(path).map_err(|error| git_err(CLONE_OPERATION, error))
}

fn keep_history_boundary(source: &Path, repository: &Repository) -> Result<()> {
    let source = open_local_repository(source)?;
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
            stage.rank() < update.stage.rank()
                || (stage == update.stage
                    && (update.total_units == Some(update.completed_units)
                        || emitted.elapsed() >= PROGRESS_EMIT_INTERVAL))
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
        | Error::SshKeyRejected { .. }
        | Error::MissingCredential { .. }
        | Error::CredentialHelper { .. }
        | Error::AccountRefused { .. } => CloneFailure::AuthenticationRejected,
        Error::Git { operation, .. } if *operation == SSH_HOST_KEY_OPERATION => {
            CloneFailure::HostKeyUntrusted
        }
        Error::Transport { host, cause, .. }
            if shared_errors::local_network_may_block(host, *cause) =>
        {
            CloneFailure::LocalNetworkUnreachable
        }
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
        Error::Git { detail, .. } | Error::Worktree { detail, .. } => detail,
        error => error.to_string(),
    }
}

fn supported_credential_mode(mode: CloneCredentialMode) -> Result<()> {
    match mode {
        CloneCredentialMode::HostCredentials => Ok(()),
    }
}

fn open_destination_parent(destination: &CloneDestination) -> Result<OwnedFd> {
    open(destination.parent(), DIRECTORY_FLAGS, Mode::empty()).map_err(|errno| match errno {
        Errno::NOENT => Error::CloneFolderMissing { folder: destination.parent().to_owned() },
        _ => invalid_destination(),
    })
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
