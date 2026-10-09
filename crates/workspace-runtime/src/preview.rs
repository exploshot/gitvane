use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::microvm::preview::PreviewVmOwnership;
pub use agents::microvm::preview::{
    PreviewGuest, PreviewGuestLauncher, PreviewGuestStop, PreviewLaunchRequest,
    UnavailablePreviewLauncher,
};
use shared_errors::{Error, MicroVmSessionId, Result};
use shared_types::RepositoryIdentity;
pub use shared_types::preview::PreviewGuestLimits;
use shared_types::preview::{
    PreviewFailure, PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization,
    PreviewPhase, PreviewProposal, PreviewProposalLayer, PreviewSession, PreviewSessionOutcome,
    PreviewSettings, PreviewStartAuthorization, PreviewStartOutcome, PreviewStopReason,
    PreviewUnavailable, StartPreviewRequest, preview_revision_is_current, resolve_preview_proposal,
};
use shared_types::repository_configuration::ResolutionContext;
use store::{LocalDirectoryPath, RecordId, SqlStore};

const INVALID_REQUEST: &str = "invalid preview request";
const PREVIEW_STATE_POISONED: &str = "preview state is unavailable";
const PREVIEW_PROJECT_ROOT_UNAVAILABLE: &str = "preview project root is unavailable";
pub const PREVIEW_LOG_CAPACITY_BYTES: usize = 1024 * 1024;
pub const PREVIEW_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PREVIEW_MONITOR_INTERVAL: Duration = Duration::from_secs(1);

pub trait PreviewClock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemPreviewClock;

impl PreviewClock for SystemPreviewClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct PreviewLogs {
    bytes: VecDeque<u8>,
    dropped: u64,
}

impl PreviewLogs {
    fn new() -> Self {
        Self { bytes: VecDeque::new(), dropped: 0 }
    }

    fn trim_to(&mut self, capacity: usize) -> Result<()> {
        while self.bytes.len() > capacity {
            self.bytes.pop_front().ok_or_else(state_error)?;
            self.dropped = self.dropped.checked_add(1).ok_or_else(state_error)?;
        }
        Ok(())
    }

    fn push(&mut self, chunk: &[u8], capacity: usize) -> Result<()> {
        for byte in chunk {
            if capacity == 0 {
                self.dropped = self.dropped.checked_add(1).ok_or_else(state_error)?;
                continue;
            }
            if self.bytes.len() == capacity {
                self.trim_to(capacity - 1)?;
            }
            self.bytes.push_back(*byte);
        }
        Ok(())
    }
}

fn invalid() -> Error {
    Error::Validation { reason: INVALID_REQUEST.to_owned() }
}

fn state_error() -> Error {
    Error::Ipc { detail: PREVIEW_STATE_POISONED.to_owned() }
}

pub fn preview_start_error_requires_confirmation(
    before: &PreviewSessionOutcome,
    after: &PreviewSessionOutcome,
) -> bool {
    match (before, after) {
        (PreviewSessionOutcome::Absent, PreviewSessionOutcome::Absent) => false,
        (PreviewSessionOutcome::Session(before), PreviewSessionOutcome::Session(after)) => {
            after.generation != before.generation
        }
        _ => true,
    }
}

pub fn prepare_preview_workspace(
    authorization: &PreviewStartAuthorization,
    repository_path: &str,
    proposal: &PreviewProposal,
) -> Result<git_engine::PreviewSnapshot> {
    prepare_preview_workspace_recorded(authorization, repository_path, proposal, |_| Ok(()))
}

pub fn prepare_preview_workspace_recorded(
    authorization: &PreviewStartAuthorization,
    repository_path: &str,
    proposal: &PreviewProposal,
    record: impl FnOnce(&Path) -> Result<()>,
) -> Result<git_engine::PreviewSnapshot> {
    proposal.validate().map_err(|_| invalid())?;
    let workspace = git_engine::materialize_preview_revision_with_record(
        repository_path,
        &authorization.identity().revision,
        record,
    )?;
    let root = if proposal.project_root == "." {
        match std::fs::symlink_metadata(workspace.path()) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
            Ok(_) | Err(_) => {
                Err(Error::Validation { reason: PREVIEW_PROJECT_ROOT_UNAVAILABLE.to_owned() })
            }
        }
    } else {
        shared_types::repository_configuration::open_repository_directory(
            workspace.path(),
            &proposal.project_root,
        )
        .map(|_| ())
        .map_err(|_| Error::Validation { reason: PREVIEW_PROJECT_ROOT_UNAVAILABLE.to_owned() })
    };
    if let Err(primary) = root {
        return match workspace.remove() {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(Error::LocalCheckCleanupFailed {
                check: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
        };
    }
    Ok(workspace)
}

#[derive(Clone)]
pub struct PreviewService {
    store: Arc<SqlStore>,
    live: Arc<Mutex<BTreeMap<PreviewIdentity, PreviewWorkspace>>>,
    recovery:
        std::result::Result<BTreeMap<PreviewIdentity, PreviewUnavailable>, PreviewUnavailable>,
    launcher: Arc<dyn PreviewGuestLauncher>,
    clock: Arc<dyn PreviewClock>,
    logs: Arc<Mutex<BTreeMap<PreviewIdentity, PreviewLogs>>>,
}

enum PreviewWorkspace {
    Preparing {
        cancelled: bool,
    },
    Starting {
        cancelled: bool,
    },
    Live {
        snapshot: git_engine::PreviewSnapshot,
        guest: Arc<dyn PreviewGuest>,
        guest_running: bool,
        last_activity: Instant,
    },
}

impl PreviewService {
    fn reconcile_vm_record(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        unproven_vm_may_be_running: bool,
    ) -> Result<bool> {
        let records = self.store.list_preview_recovery_vms()?;
        let mut found = false;
        for vm in
            records.into_iter().filter(|vm| &vm.identity == identity && vm.generation == generation)
        {
            found = true;
            if unproven_vm_may_be_running && vm.process_identity.is_none() {
                return Err(state_error());
            }
            let owner = PreviewVmOwnership {
                session_id: MicroVmSessionId::try_from(vm.session_id)?,
                share_path: PathBuf::from(vm.share_path),
                scratch_path: PathBuf::from(vm.scratch_path),
                process_identity: vm.process_identity,
                launched: true,
            };
            agents::microvm::preview::recover_preview_vm(&owner)?;
            self.store.clear_preview_vm(vm.identity, vm.generation)?;
        }
        Ok(found)
    }

    fn recover(
        store: &SqlStore,
    ) -> std::result::Result<BTreeMap<PreviewIdentity, PreviewUnavailable>, PreviewUnavailable>
    {
        let vms = store.list_preview_recovery_vms().map_err(|_| PreviewUnavailable::Storage)?;
        let mut unavailable = BTreeMap::new();
        for vm in vms {
            let recovery = MicroVmSessionId::try_from(vm.session_id)
                .map_err(|_| PreviewUnavailable::Workspace)
                .and_then(|session_id| {
                    agents::microvm::preview::recover_preview_vm(&PreviewVmOwnership {
                        session_id,
                        share_path: PathBuf::from(vm.share_path),
                        scratch_path: PathBuf::from(vm.scratch_path),
                        process_identity: vm.process_identity,
                        launched: true,
                    })
                    .map_err(|_| PreviewUnavailable::Workspace)
                })
                .and_then(|()| {
                    store
                        .clear_preview_vm(vm.identity.clone(), vm.generation)
                        .map_err(|_| PreviewUnavailable::Storage)
                });
            if let Err(reason) = recovery {
                unavailable.insert(vm.identity, reason);
            }
        }
        let workspaces =
            store.list_preview_recovery_workspaces().map_err(|_| PreviewUnavailable::Storage)?;
        for workspace in workspaces {
            let recovery = git_engine::recover_local_check_worktree(
                Path::new(&workspace.common_path),
                &workspace.name,
                Path::new(&workspace.path),
            )
            .map_err(|_| PreviewUnavailable::Workspace)
            .and_then(|()| {
                store
                    .complete_preview_recovery(workspace.identity.clone(), workspace.generation)
                    .map_err(|_| PreviewUnavailable::Storage)
            });
            if let Err(reason) = recovery {
                unavailable.entry(workspace.identity).or_insert(reason);
            }
        }
        let snapshots =
            store.list_preview_recovery_snapshots().map_err(|_| PreviewUnavailable::Storage)?;
        for snapshot in snapshots {
            let recovery = git_engine::recover_preview_snapshot(Path::new(&snapshot.path))
                .map_err(|_| PreviewUnavailable::Workspace)
                .and_then(|()| {
                    store
                        .complete_preview_snapshot_recovery(
                            snapshot.identity.clone(),
                            snapshot.generation,
                        )
                        .map_err(|_| PreviewUnavailable::Storage)
                });
            if let Err(reason) = recovery {
                unavailable.entry(snapshot.identity).or_insert(reason);
            }
        }
        store.recover_preview_sessions().map_err(|_| PreviewUnavailable::Storage)?;
        Ok(unavailable)
    }

    fn register_preparing(
        live: &mut BTreeMap<PreviewIdentity, PreviewWorkspace>,
        session: &PreviewSession,
    ) -> Result<()> {
        if live.contains_key(&session.identity) {
            return Err(invalid());
        }
        live.insert(session.identity.clone(), PreviewWorkspace::Preparing { cancelled: false });
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn register_preparing_for_test(&self, session: &PreviewSession) -> Result<()> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        Self::register_preparing(&mut live, session)
    }

    #[cfg(feature = "test-support")]
    pub fn finish_preparing_for_test(
        &self,
        session: PreviewSession,
        workspace: git_engine::PreviewSnapshot,
    ) -> Result<()> {
        self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)
    }

    #[cfg(feature = "test-support")]
    pub fn fail_preparing_for_test(
        &self,
        session: &PreviewSession,
        cleanup_error: bool,
    ) -> Result<()> {
        self.fail_preparation(session, cleanup_error)
    }

    fn fail_preparation(&self, session: &PreviewSession, cleanup_error: bool) -> Result<()> {
        let recovery_failed = match self.store.list_preview_recovery_snapshots() {
            Ok(snapshots) => snapshots
                .into_iter()
                .find(|snapshot| {
                    snapshot.identity == session.identity
                        && snapshot.generation == session.generation
                })
                .is_some_and(|snapshot| {
                    git_engine::recover_preview_snapshot(Path::new(&snapshot.path))
                        .and_then(|()| {
                            self.store
                                .clear_preview_snapshot(snapshot.identity, snapshot.generation)
                        })
                        .is_err()
                }),
            Err(_) => true,
        };
        let cleanup_error = cleanup_error || recovery_failed;
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Preparing { cancelled } => cancelled,
            PreviewWorkspace::Starting { .. } | PreviewWorkspace::Live { .. } => {
                return Err(state_error());
            }
        };
        if cancelled && !cleanup_error {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Stopped,
                None,
                Some(PreviewStopReason::Cancelled),
                false,
            )?;
        } else {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Failed,
                Some(PreviewFailure::Workspace),
                None,
                cleanup_error,
            )?;
        }
        Ok(())
    }

    fn discard_preparation(
        &self,
        session: PreviewSession,
        workspace: git_engine::PreviewSnapshot,
        reason: PreviewStopReason,
    ) -> Result<()> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Preparing { cancelled } => cancelled,
            PreviewWorkspace::Starting { .. } | PreviewWorkspace::Live { .. } => {
                return Err(state_error());
            }
        };
        let reason = if cancelled { PreviewStopReason::Cancelled } else { reason };
        let transition = if cancelled {
            Ok(())
        } else {
            self.store
                .advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Stopping,
                    None,
                    Some(reason),
                    false,
                )
                .map(|_| ())
        };
        let cleanup = workspace.remove();
        transition?;
        match cleanup {
            Ok(()) => {
                self.store.clear_preview_snapshot(session.identity.clone(), session.generation)?;
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    PreviewPhase::Stopped,
                    None,
                    Some(reason),
                    false,
                )?;
            }
            Err(_) => {
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    PreviewPhase::Failed,
                    Some(PreviewFailure::Cleanup),
                    Some(PreviewStopReason::CleanupFailed),
                    true,
                )?;
            }
        }
        Ok(())
    }

    pub fn new(store: Arc<SqlStore>) -> Self {
        Self::with_launcher_and_clock(
            store,
            Arc::new(UnavailablePreviewLauncher),
            Arc::new(SystemPreviewClock),
        )
    }

    pub fn with_launcher_and_clock(
        store: Arc<SqlStore>,
        launcher: Arc<dyn PreviewGuestLauncher>,
        clock: Arc<dyn PreviewClock>,
    ) -> Self {
        let recovery = Self::recover(&store);
        Self {
            store,
            live: Arc::new(Mutex::new(BTreeMap::new())),
            recovery,
            launcher,
            clock,
            logs: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn save_proposals(
        &self,
        identity: PreviewIdentity,
        layers: Vec<PreviewProposalLayer>,
        context: ResolutionContext,
    ) -> Result<()> {
        identity.validate().map_err(|_| invalid())?;
        let proposal = resolve_preview_proposal(&layers, &context)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        self.store.put_preview_layers(identity, layers, proposal)
    }

    pub fn authorize(
        &self,
        identity: PreviewIdentity,
        authorization: PreviewLocalAuthorization,
    ) -> Result<()> {
        self.store.set_preview_authorization(identity, authorization)
    }

    pub fn revoke_authorization(&self, identity: PreviewIdentity) -> Result<()> {
        self.store.revoke_preview_authorization(identity)
    }

    pub fn settings(&self, identity: PreviewIdentity) -> Result<Option<PreviewSettings>> {
        self.store.get_preview_settings(identity)
    }

    pub async fn resolve_identity(
        &self,
        common: &Path,
        pull_request_id: &str,
        revision: &str,
    ) -> PreviewIdentityOutcome {
        let repository_identity = match RepositoryIdentity::from_directory(common) {
            Ok(identity) => identity,
            Err(_) => return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository),
        };
        let Some(common_path) = common.to_str() else {
            return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository);
        };
        let Ok(common_path) = LocalDirectoryPath::parse(common_path) else {
            return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository);
        };
        let repository = match self.store.find_repository_by_canonical_git_dir(common_path).await {
            Ok(Some(repository)) => repository,
            Ok(None) => return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository),
            Err(_) => return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Storage),
        };
        let link = match self
            .store
            .find_repository_provider_link_by_local_repository(repository.id)
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository),
            Err(_) => return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Storage),
        };
        let Ok(id) = RecordId::parse(pull_request_id) else {
            return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::PullRequest);
        };
        let pull_request = match self.store.find_pull_request(id).await {
            Ok(Some(pull_request)) => pull_request,
            Ok(None) => {
                return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::PullRequest);
            }
            Err(_) => return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Storage),
        };
        if pull_request.provider_repository_id != link.provider_repository_id {
            return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::PullRequest);
        }
        if !preview_revision_is_current(
            revision,
            pull_request.head_oid.as_str(),
            pull_request.base_oid.as_ref().map(|oid| oid.as_str()),
        ) {
            return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Revision);
        }
        let identity = PreviewIdentity {
            repository_identity: repository_identity.as_str().to_owned(),
            provider_repository_id: link.provider_repository_id.as_str().to_owned(),
            pull_request_id: pull_request.id.as_str().to_owned(),
            revision: revision.to_owned(),
        };
        if identity.validate().is_err() {
            return PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Revision);
        }
        PreviewIdentityOutcome::Identity(identity)
    }

    pub fn session(&self, identity: PreviewIdentity) -> Result<PreviewSessionOutcome> {
        self.poll_session(identity, true)
    }

    pub fn bootstrap_url(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
    ) -> Result<Option<String>> {
        let PreviewSessionOutcome::Session(session) = self.session(identity.clone())? else {
            return Ok(None);
        };
        if session.generation != generation
            || !matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
        {
            return Ok(None);
        }
        let live = self.live.lock().map_err(|_| state_error())?;
        match live.get(identity) {
            Some(PreviewWorkspace::Live { guest, .. }) => guest.bootstrap_url(),
            _ => Ok(None),
        }
    }

    pub fn probe_route(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        route: &str,
    ) -> Result<Option<u16>> {
        let PreviewSessionOutcome::Session(session) = self.session(identity.clone())? else {
            return Ok(None);
        };
        if session.generation != generation
            || !matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
        {
            return Ok(None);
        }
        let live = self.live.lock().map_err(|_| state_error())?;
        match live.get(identity) {
            Some(PreviewWorkspace::Live { guest, .. }) => guest.probe_route(route).map(Some),
            _ => Ok(None),
        }
    }

    fn poll_session(
        &self,
        identity: PreviewIdentity,
        activity: bool,
    ) -> Result<PreviewSessionOutcome> {
        let unavailable = match &self.recovery {
            Ok(unavailable) => unavailable,
            Err(reason) => return Ok(PreviewSessionOutcome::Unavailable(*reason)),
        };
        if let Some(reason) = unavailable.get(&identity) {
            return Ok(PreviewSessionOutcome::Unavailable(*reason));
        }
        let mut session = match self.store.get_preview_session(identity.clone()) {
            Ok(Some(session)) => session,
            Ok(None) => {
                let live = match self.live.lock() {
                    Ok(live) => live,
                    Err(_) => {
                        return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
                    }
                };
                return Ok(if live.contains_key(&identity) {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session)
                } else {
                    PreviewSessionOutcome::Absent
                });
            }
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let mut live = match self.live.lock() {
            Ok(live) => live,
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let mut terminal = None;
        if let Some(PreviewWorkspace::Live { guest, guest_running, last_activity, .. }) =
            live.get_mut(&identity)
        {
            let chunks = guest.logs();
            let exit = if *guest_running { guest.wait() } else { Ok(None) };
            if let Ok(chunks) = &chunks {
                let mut logs = match self.logs.lock() {
                    Ok(logs) => logs,
                    Err(_) => {
                        return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
                    }
                };
                if logs.is_empty() {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
                }
                let capacity = PREVIEW_LOG_CAPACITY_BYTES / logs.len();
                let Some(buffer) = logs.get_mut(&identity) else {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
                };
                for chunk in chunks {
                    if buffer.push(chunk, capacity).is_err() {
                        return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
                    }
                }
            }
            if chunks.is_err() || exit.is_err() || matches!(exit, Ok(Some(()))) {
                terminal = Some((PreviewStopReason::Completed, Some(PreviewFailure::Guest)));
            } else if *guest_running
                && self.clock.now().saturating_duration_since(*last_activity)
                    >= PREVIEW_IDLE_TIMEOUT
            {
                terminal = Some((PreviewStopReason::Completed, None));
            } else if activity {
                *last_activity = self.clock.now();
            }
        }
        drop(live);
        if let Some((reason, failure)) = terminal {
            if self.stop_live(identity.clone(), session.generation, reason, failure).is_err() {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
            }
            session = match self.store.get_preview_session(identity.clone()) {
                Ok(Some(session)) => session,
                Ok(None) => {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
                }
                Err(_) => {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
                }
            };
        }
        let logs = match self.logs.lock() {
            Ok(logs) => logs,
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        if let Some(logs) = logs.get(&identity) {
            session.logs = logs.bytes.iter().copied().collect();
            session.dropped_log_bytes = logs.dropped;
        }
        drop(logs);
        let live = match self.live.lock() {
            Ok(live) => live,
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        if let Some(PreviewWorkspace::Live { guest, guest_running, .. }) = live.get(&identity) {
            session.guest_running = Some(*guest_running);
            session.snapshot_residue = session.cleanup_error.then_some(true);
            if matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready) {
                session.endpoint = guest.endpoint();
            }
        } else if !session.cleanup_error {
            session.guest_running = Some(false);
            session.snapshot_residue = Some(false);
        } else {
            let pending = match self.store.list_preview_recovery_snapshots() {
                Ok(pending) => pending,
                Err(_) => {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage));
                }
            };
            session.snapshot_residue = pending
                .iter()
                .any(|snapshot| {
                    snapshot.identity == identity && snapshot.generation == session.generation
                })
                .then_some(true);
        }
        Ok(PreviewSessionOutcome::Session(session))
    }

    async fn check_source(
        &self,
        request: &StartPreviewRequest,
    ) -> std::result::Result<ResolutionContext, PreviewUnavailable> {
        let common = match git_engine::repository_identity(&request.repository_path) {
            Ok(common) => common,
            Err(_) => return Err(PreviewUnavailable::Repository),
        };
        let (worktree_path, branch_name) =
            git_engine::preview_source_context(&request.repository_path)
                .map_err(|_| PreviewUnavailable::Repository)?;
        let worktree_identity = RepositoryIdentity::from_directory(&worktree_path)
            .map_err(|_| PreviewUnavailable::Repository)?;
        let actual = match RepositoryIdentity::from_directory(&common) {
            Ok(identity) => identity,
            Err(_) => return Err(PreviewUnavailable::Repository),
        };
        if actual.as_str() != request.identity.repository_identity {
            return Err(PreviewUnavailable::Repository);
        }
        let Some(common_text) = common.to_str() else {
            return Err(PreviewUnavailable::Repository);
        };
        let local_path = match LocalDirectoryPath::parse(common_text) {
            Ok(path) => path,
            Err(_) => return Err(PreviewUnavailable::Repository),
        };
        let local_repository =
            match self.store.find_repository_by_canonical_git_dir(local_path).await {
                Ok(Some(repository)) => repository,
                Ok(None) => return Err(PreviewUnavailable::Repository),
                Err(_) => return Err(PreviewUnavailable::Storage),
            };
        let link = match self
            .store
            .find_repository_provider_link_by_local_repository(local_repository.id)
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => return Err(PreviewUnavailable::Repository),
            Err(_) => return Err(PreviewUnavailable::Storage),
        };
        if link.provider_repository_id.as_str() != request.identity.provider_repository_id {
            return Err(PreviewUnavailable::Repository);
        }
        let pull_request_id = match RecordId::parse(&request.identity.pull_request_id) {
            Ok(id) => id,
            Err(_) => return Err(PreviewUnavailable::PullRequest),
        };
        let pull_request = match self.store.find_pull_request(pull_request_id).await {
            Ok(Some(pull_request)) => pull_request,
            Ok(None) => return Err(PreviewUnavailable::PullRequest),
            Err(_) => return Err(PreviewUnavailable::Storage),
        };
        if pull_request.provider_repository_id != link.provider_repository_id {
            return Err(PreviewUnavailable::PullRequest);
        }
        if !preview_revision_is_current(
            &request.identity.revision,
            pull_request.head_oid.as_str(),
            pull_request.base_oid.as_ref().map(|oid| oid.as_str()),
        ) {
            return Err(PreviewUnavailable::Revision);
        }
        Ok(ResolutionContext {
            branch_name,
            worktree_identity: Some(worktree_identity.as_str().to_owned()),
        })
    }

    pub async fn start(&self, request: StartPreviewRequest) -> Result<PreviewStartOutcome> {
        let identity = request.identity.clone();
        let before = self.session(identity.clone());
        let result = self.start_inner(request).await;
        if result.is_ok() {
            return result;
        }
        let after = self.session(identity);
        match (before, after) {
            (Ok(before), Ok(after))
                if !preview_start_error_requires_confirmation(&before, &after) =>
            {
                result
            }
            _ => Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session)),
        }
    }

    async fn start_inner(&self, request: StartPreviewRequest) -> Result<PreviewStartOutcome> {
        request.validate().map_err(|_| invalid())?;
        let unavailable = match &self.recovery {
            Ok(unavailable) => unavailable,
            Err(reason) => return Ok(PreviewStartOutcome::Unavailable(*reason)),
        };
        if let Some(reason) = unavailable.get(&request.identity) {
            return Ok(PreviewStartOutcome::Unavailable(*reason));
        }
        let authorization = PreviewStartAuthorization::reviewer_action(request.identity.clone())
            .map_err(|_| invalid())?;
        let context = match self.check_source(&request).await {
            Ok(context) => context,
            Err(reason) => return Ok(PreviewStartOutcome::Unavailable(reason)),
        };
        let settings = match self.store.get_preview_settings(request.identity.clone()) {
            Ok(Some(settings)) => settings,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let layers = match self.store.get_preview_layers(request.identity.clone()) {
            Ok(Some(layers)) => layers,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let proposal = match resolve_preview_proposal(&layers, &context) {
            Ok(Some(proposal)) => proposal,
            Ok(None) | Err(_) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
        };
        if !settings
            .local_authorization
            .as_ref()
            .is_some_and(|authorization| authorization.validate(&proposal).is_ok())
        {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization));
        }
        if agents::microvm::task_protocol::supported_preview_command(&proposal.install).is_err()
            || agents::microvm::task_protocol::supported_preview_command(&proposal.start).is_err()
        {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Guest));
        }
        let session = {
            let mut live = self.live.lock().map_err(|_| state_error())?;
            if live.contains_key(&request.identity) {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
            }
            let session = match self
                .store
                .begin_preview_session_for_pull_request(request.identity.clone())
            {
                Ok(Some(session)) => session,
                Ok(None) => {
                    return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision));
                }
                Err(Error::Validation { .. }) => {
                    return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
                }
                Err(_) => return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage)),
            };
            Self::register_preparing(&mut live, &session)?;
            let mut logs = self.logs.lock().map_err(|_| state_error())?;
            logs.retain(|identity, _| live.contains_key(identity));
            logs.insert(session.identity.clone(), PreviewLogs::new());
            let capacity = PREVIEW_LOG_CAPACITY_BYTES / logs.len();
            for buffer in logs.values_mut() {
                buffer.trim_to(capacity)?;
            }
            session
        };
        let repository_path = request.repository_path;
        let store = Arc::clone(&self.store);
        let snapshot_identity = session.identity.clone();
        let snapshot_generation = session.generation;
        let launch_proposal = proposal.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            let mut record_failed = false;
            let result = prepare_preview_workspace_recorded(
                &authorization,
                &repository_path,
                &proposal,
                |path| {
                    let path = path.to_str().ok_or_else(invalid)?;
                    store
                        .record_preview_snapshot(
                            snapshot_identity,
                            snapshot_generation,
                            path.to_owned(),
                        )
                        .inspect_err(|_| {
                            record_failed = true;
                        })
                },
            );
            (result, record_failed)
        })
        .await;
        let workspace = match prepared {
            Ok((Ok(workspace), _)) => workspace,
            Ok((Err(error), record_failed)) => {
                let cleanup_error = matches!(error, Error::LocalCheckCleanupFailed { .. });
                self.fail_preparation(&session, cleanup_error)?;
                let unavailable = if record_failed {
                    PreviewUnavailable::Storage
                } else {
                    PreviewUnavailable::Workspace
                };
                return Ok(PreviewStartOutcome::Unavailable(unavailable));
            }
            Err(_) => {
                self.fail_preparation(&session, true)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
        };
        let pull_request_id = RecordId::parse(&session.identity.pull_request_id)?;
        let latest = self.store.find_pull_request(pull_request_id).await;
        match latest {
            Ok(Some(pull_request))
                if preview_revision_is_current(
                    &session.identity.revision,
                    pull_request.head_oid.as_str(),
                    pull_request.base_oid.as_ref().map(|oid| oid.as_str()),
                ) && pull_request.provider_repository_id.as_str()
                    == session.identity.provider_repository_id => {}
            Ok(_) => {
                self.discard_preparation(session, workspace, PreviewStopReason::Superseded)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision));
            }
            Err(_) => {
                self.discard_preparation(session, workspace, PreviewStopReason::Disconnected)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Storage));
            }
        }
        let cancelled = {
            let mut live = self.live.lock().map_err(|_| state_error())?;
            let cancelled = matches!(
                live.get(&session.identity),
                Some(PreviewWorkspace::Preparing { cancelled: true })
            );
            if !cancelled {
                self.store.advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Starting,
                    None,
                    None,
                    false,
                )?;
                live.insert(
                    session.identity.clone(),
                    PreviewWorkspace::Starting { cancelled: false },
                );
            }
            cancelled
        };
        if cancelled {
            self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)?;
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
        }
        let directory = workspace.path().join(&launch_proposal.project_root);
        let launcher = Arc::clone(&self.launcher);
        let store = Arc::clone(&self.store);
        let launch_identity = session.identity.clone();
        let launch_generation = session.generation;
        let launched = tokio::task::spawn_blocking(move || {
            let record_failed = Cell::new(false);
            let held = File::open(&directory).map_err(|_| Error::Validation {
                reason: PREVIEW_PROJECT_ROOT_UNAVAILABLE.to_owned(),
            })?;
            let result = launcher.launch(
                PreviewLaunchRequest {
                    snapshot: held,
                    snapshot_path: &directory,
                    image: &launch_proposal.image,
                    toolchain: &launch_proposal.toolchain,
                    install: &launch_proposal.install,
                    start: &launch_proposal.start,
                    readiness: &launch_proposal.readiness,
                    limits: PreviewGuestLimits::default(),
                },
                &|ownership| {
                    let recorded = if ownership.launched {
                        store.record_preview_vm_process(
                            launch_identity.clone(),
                            launch_generation,
                            ownership.session_id.to_string(),
                            ownership.process_identity,
                        )
                    } else {
                        let share_path = ownership.share_path.to_str().ok_or_else(invalid)?;
                        let scratch_path = ownership.scratch_path.to_str().ok_or_else(invalid)?;
                        store.record_preview_vm(
                            launch_identity.clone(),
                            launch_generation,
                            ownership.session_id.to_string(),
                            share_path.to_owned(),
                            scratch_path.to_owned(),
                        )
                    };
                    recorded.inspect_err(|_| record_failed.set(true))
                },
            );
            Ok((result, record_failed.get()))
        })
        .await;
        let (launch_result, record_failed) = match launched {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => (Err(error), false),
            Err(_) => (Err(state_error()), false),
        };
        let launch_residue = matches!(&launch_result, Err(Error::MicroVmTeardown { .. }));
        let readiness_failed = matches!(
            &launch_result,
            Err(Error::MicroVmRefused {
                reason: shared_errors::MicroVmRefusal::PreviewNotReady,
                ..
            })
        );
        let guest = match launch_result {
            Ok(guest) => guest,
            Err(_) => {
                let mut live = self.live.lock().map_err(|_| state_error())?;
                let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
                    PreviewWorkspace::Starting { cancelled } => cancelled,
                    _ => return Err(state_error()),
                };
                drop(live);
                let vm_cleanup_failed = match self.reconcile_vm_record(
                    &session.identity,
                    session.generation,
                    launch_residue,
                ) {
                    Ok(found) => launch_residue && !found,
                    Err(_) => true,
                };
                let cleanup_failed = vm_cleanup_failed || workspace.remove().is_err();
                if !cleanup_failed {
                    self.store
                        .clear_preview_snapshot(session.identity.clone(), session.generation)?;
                }
                let phase = if cancelled && !cleanup_failed {
                    PreviewPhase::Stopped
                } else {
                    PreviewPhase::Failed
                };
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    phase,
                    if phase == PreviewPhase::Failed {
                        Some(if cleanup_failed {
                            PreviewFailure::Cleanup
                        } else {
                            if readiness_failed {
                                PreviewFailure::Readiness
                            } else {
                                PreviewFailure::Start
                            }
                        })
                    } else {
                        None
                    },
                    cancelled.then_some(PreviewStopReason::Cancelled),
                    cleanup_failed,
                )?;
                return Ok(PreviewStartOutcome::Unavailable(if record_failed {
                    PreviewUnavailable::Storage
                } else {
                    PreviewUnavailable::Guest
                }));
            }
        };
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Starting { cancelled } => cancelled,
            _ => return Err(state_error()),
        };
        let endpoint = guest.endpoint();
        let guest_exited = !matches!(guest.wait(), Ok(None));
        let missing_endpoint = endpoint.is_none();
        live.insert(
            session.identity.clone(),
            PreviewWorkspace::Live {
                snapshot: workspace,
                guest,
                guest_running: true,
                last_activity: self.clock.now(),
            },
        );
        if !cancelled && !guest_exited && !missing_endpoint {
            let monitor_identity = session.identity.clone();
            let mut running = self.store.advance_preview_session(
                session.identity,
                session.generation,
                PreviewPhase::Running,
                None,
                None,
                false,
            )?;
            running.endpoint = endpoint;
            let monitor_generation = running.generation;
            let monitor = self.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(PREVIEW_MONITOR_INTERVAL).await;
                    let active = matches!(
                        monitor.poll_session(monitor_identity.clone(), false),
                        Ok(PreviewSessionOutcome::Session(ref current))
                            if current.generation == monitor_generation
                                && current.phase == PreviewPhase::Running
                    );
                    if !active {
                        break;
                    }
                }
            });
            return Ok(PreviewStartOutcome::Session(running));
        }
        drop(live);
        self.stop_live(
            session.identity,
            session.generation,
            PreviewStopReason::Cancelled,
            if missing_endpoint {
                Some(PreviewFailure::Readiness)
            } else {
                guest_exited.then_some(PreviewFailure::Guest)
            },
        )?;
        Ok(PreviewStartOutcome::Unavailable(if missing_endpoint || guest_exited {
            PreviewUnavailable::Guest
        } else {
            PreviewUnavailable::Session
        }))
    }

    fn stop_live(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        reason: PreviewStopReason,
        failure: Option<PreviewFailure>,
    ) -> Result<PreviewSessionOutcome> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        if !matches!(live.get(&identity), Some(PreviewWorkspace::Live { .. })) {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
        }
        let current = self.store.get_preview_session(identity.clone())?.ok_or_else(state_error)?;
        if current.phase != PreviewPhase::Stopping {
            self.store.advance_preview_session(
                identity.clone(),
                generation,
                PreviewPhase::Stopping,
                None,
                Some(reason),
                false,
            )?;
        }
        let entry = live.remove(&identity).ok_or_else(state_error)?;
        let (snapshot, guest) = match entry {
            PreviewWorkspace::Live { snapshot, guest, .. } => (snapshot, guest),
            _ => return Err(state_error()),
        };
        let first_log_failed = self.drain_guest_logs(&identity, &guest);
        let stopped = guest.stop();
        let final_log_failed = self.drain_guest_logs(&identity, &guest);
        let log_failed = first_log_failed || final_log_failed;
        if let PreviewGuestStop::Residue { guest_running } = stopped {
            live.insert(
                identity.clone(),
                PreviewWorkspace::Live {
                    snapshot,
                    guest,
                    guest_running,
                    last_activity: self.clock.now(),
                },
            );
            let mut failed = self.store.advance_preview_session(
                identity.clone(),
                generation,
                PreviewPhase::Failed,
                Some(PreviewFailure::Cleanup),
                Some(PreviewStopReason::CleanupFailed),
                true,
            )?;
            failed.guest_running = Some(guest_running);
            failed.snapshot_residue = Some(true);
            self.attach_logs(&identity, &mut failed)?;
            return Ok(PreviewSessionOutcome::Session(failed));
        }
        drop(live);
        let cleanup_failed = snapshot.remove().is_err();
        self.store.clear_preview_vm(identity.clone(), generation)?;
        if !cleanup_failed {
            self.store.clear_preview_snapshot(identity.clone(), generation)?;
        }
        let mut settled = self.store.advance_preview_session(
            identity.clone(),
            generation,
            if cleanup_failed || log_failed || failure.is_some() {
                PreviewPhase::Failed
            } else {
                PreviewPhase::Stopped
            },
            if cleanup_failed {
                Some(PreviewFailure::Cleanup)
            } else if log_failed {
                Some(PreviewFailure::Guest)
            } else {
                failure
            },
            Some(if cleanup_failed { PreviewStopReason::CleanupFailed } else { reason }),
            cleanup_failed,
        )?;
        settled.guest_running = Some(false);
        settled.snapshot_residue = Some(cleanup_failed);
        self.attach_logs(&identity, &mut settled)?;
        Ok(PreviewSessionOutcome::Session(settled))
    }

    fn drain_guest_logs(&self, identity: &PreviewIdentity, guest: &Arc<dyn PreviewGuest>) -> bool {
        match guest.logs() {
            Ok(chunks) => match self.logs.lock() {
                Ok(mut logs) if !logs.is_empty() => {
                    let capacity = PREVIEW_LOG_CAPACITY_BYTES / logs.len();
                    match logs.get_mut(identity) {
                        Some(buffer) => {
                            chunks.iter().any(|chunk| buffer.push(chunk, capacity).is_err())
                        }
                        None => true,
                    }
                }
                Ok(_) => true,
                Err(_) => true,
            },
            Err(_) => true,
        }
    }

    fn attach_logs(&self, identity: &PreviewIdentity, session: &mut PreviewSession) -> Result<()> {
        if let Some(logs) = self.logs.lock().map_err(|_| state_error())?.get(identity) {
            session.logs = logs.bytes.iter().copied().collect();
            session.dropped_log_bytes = logs.dropped;
        }
        Ok(())
    }

    pub fn stop(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<PreviewSessionOutcome> {
        let mut live = match self.live.lock() {
            Ok(live) => live,
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        let current = match self.store.get_preview_session(identity.clone()) {
            Ok(Some(current)) => current,
            Ok(None) => {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
            Err(_) => return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Storage)),
        };
        if current.generation != generation {
            return Err(invalid());
        }
        let Some(entry) = live.get_mut(&identity) else {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
        };
        match entry {
            PreviewWorkspace::Preparing { cancelled }
            | PreviewWorkspace::Starting { cancelled } => {
                if *cancelled {
                    return Ok(PreviewSessionOutcome::Session(current));
                }
                let stopping = self.store.advance_preview_session(
                    identity,
                    generation,
                    PreviewPhase::Stopping,
                    None,
                    Some(PreviewStopReason::Cancelled),
                    false,
                )?;
                *cancelled = true;
                Ok(PreviewSessionOutcome::Session(stopping))
            }
            PreviewWorkspace::Live { .. } => {
                drop(live);
                self.stop_live(identity, generation, PreviewStopReason::Cancelled, None)
            }
        }
    }
}
