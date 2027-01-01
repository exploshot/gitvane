use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use futures_util::stream::{self, StreamExt};
use shared_errors::{
    CredentialStoreUnavailableReason, Error, ErrorClass, JobCancellationCause, Result,
    is_repository_unavailable_code,
};
use shared_types::endpoint::is_remote_endpoint;
use shared_types::recent_repositories::{RecentRepositoryAvailability, RecentRepositoryEntry};
use shared_types::{BranchRef, RefKind, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::grant_restoration::{EntryRestoration, GrantRestoration};
use crate::operational_repository::RepositoryGrantList;
use crate::reads::InProgressOperations;

pub const DASHBOARD_REFRESH_CONCURRENCY: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1);
pub const DASHBOARD_RETRY_ATTEMPTS: u32 = 3;
pub const DASHBOARD_RETRY_INITIAL: Duration = Duration::from_millis(1_000);
pub const DASHBOARD_RETRY_MULTIPLIER: u32 = 2;
pub const DASHBOARD_ROW_DEADLINE: Duration = Duration::from_secs(90);
const DASHBOARD_ROW_OPERATION: &str = "dashboard_row";

pub type DashboardFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub trait DashboardSource: Send + Sync + 'static {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>>;
    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList>;
    fn restoration(&self) -> GrantRestoration {
        GrantRestoration::default()
    }
    fn invalidate_reads(&self) -> Result<()>;
    fn invalidate_path(&self, _path: &str) -> Result<()> {
        self.invalidate_reads()
    }
    fn probe(&self, path: String) -> DashboardFuture<'_, bool>;
    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus>;
    fn branches(&self, path: String) -> DashboardFuture<'_, Vec<BranchRef>>;
    fn operations(&self, path: String) -> DashboardFuture<'_, InProgressOperations>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub attempts: u32,
    pub initial: Duration,
    pub multiplier: u32,
}

impl RetryPolicy {
    pub const STANDARD: Self = Self {
        attempts: DASHBOARD_RETRY_ATTEMPTS,
        initial: DASHBOARD_RETRY_INITIAL,
        multiplier: DASHBOARD_RETRY_MULTIPLIER,
    };

    pub fn delay(&self, retry: u32) -> Duration {
        let exponent = retry.min(self.attempts.saturating_sub(1));
        self.initial.saturating_mul(self.multiplier.saturating_pow(exponent))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DashboardPolicy {
    pub concurrency: NonZeroUsize,
    pub retry: RetryPolicy,
    pub row_deadline: Duration,
}

impl DashboardPolicy {
    pub const STANDARD: Self = Self {
        concurrency: DASHBOARD_REFRESH_CONCURRENCY,
        retry: RetryPolicy::STANDARD,
        row_deadline: DASHBOARD_ROW_DEADLINE,
    };
}

pub fn is_transient(error: &Error) -> bool {
    matches!(error.class(), ErrorClass::Busy)
        || matches!(
            error,
            Error::RepositoryIdentityChanged { .. }
                | Error::RepositoryMetadataChanged { .. }
                | Error::JobCancelled { cause: JobCancellationCause::SupersededByNewerRequest, .. }
                | Error::CredentialStoreUnavailable {
                    reason: CredentialStoreUnavailableReason::PromptPending
                }
        )
}

pub async fn retry_transient<T, F, Fut>(policy: RetryPolicy, mut operation: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut retry: u32 = 0;
    loop {
        match operation().await {
            Err(error) if is_transient(&error) && retry.saturating_add(1) < policy.attempts => {
                tokio::time::sleep(policy.delay(retry)).await;
                retry += 1;
            }
            result => return result,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailureKind {
    Gone,
    Transient,
    Unavailable,
    Other,
}

pub fn classify_read_failure(error: &Error) -> ReadFailureKind {
    if error.is_repository_unavailable() {
        ReadFailureKind::Gone
    } else if is_transient(error) {
        ReadFailureKind::Transient
    } else if is_repository_unavailable_code(error.code())
        || matches!(error.class(), ErrorClass::Unavailable)
    {
        ReadFailureKind::Unavailable
    } else {
        ReadFailureKind::Other
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardFailure {
    pub code: &'static str,
    pub detail: String,
}

impl From<&Error> for DashboardFailure {
    fn from(error: &Error) -> Self {
        Self { code: error.code(), detail: error.to_string() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessFailure {
    GrantsUnreadable,
    GrantList(DashboardFailure),
    Probe(DashboardFailure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnavailableReason {
    Missing,
    InvalidRepository,
    PermissionDenied,
    IdentityChanged,
    RemoteSessionExpired,
    RemoteHostUnreachable,
    AccessNeeded,
    RestoreFailed(DashboardFailure),
    RestoreTimedOut,
    AccessUnavailable(AccessFailure),
    StatusUnavailable(DashboardFailure),
    NotChecked,
}

pub fn saved_unavailable(
    availability: Option<RecentRepositoryAvailability>,
) -> Option<UnavailableReason> {
    match availability? {
        RecentRepositoryAvailability::Available => None,
        RecentRepositoryAvailability::Missing => Some(UnavailableReason::Missing),
        RecentRepositoryAvailability::InvalidRepository => {
            Some(UnavailableReason::InvalidRepository)
        }
        RecentRepositoryAvailability::PermissionDenied => Some(UnavailableReason::PermissionDenied),
        RecentRepositoryAvailability::IdentityChanged => Some(UnavailableReason::IdentityChanged),
        RecentRepositoryAvailability::RemoteSessionExpired => {
            Some(UnavailableReason::RemoteSessionExpired)
        }
        RecentRepositoryAvailability::RemoteHostUnreachable => {
            Some(UnavailableReason::RemoteHostUnreachable)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryAccess {
    Granted,
    NotGranted,
    Unavailable(AccessFailure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantIndex {
    Listed { active: HashSet<String>, unreadable: bool },
    Unavailable(DashboardFailure),
}

impl GrantIndex {
    pub fn from_result(result: &Result<RepositoryGrantList>) -> Self {
        match result {
            Ok(list) => Self::Listed {
                active: list
                    .grants
                    .iter()
                    .filter(|grant| grant.active)
                    .map(|grant| grant.canonical_path.clone())
                    .collect(),
                unreadable: list.unreadable_count > 0,
            },
            Err(error) => Self::Unavailable(error.into()),
        }
    }

    pub fn access(&self, path: &str) -> RepositoryAccess {
        match self {
            Self::Listed { active, .. } if active.contains(path) => RepositoryAccess::Granted,
            Self::Listed { unreadable: true, .. } => {
                RepositoryAccess::Unavailable(AccessFailure::GrantsUnreadable)
            }
            Self::Listed { unreadable: false, .. } => RepositoryAccess::NotGranted,
            Self::Unavailable(failure) => {
                RepositoryAccess::Unavailable(AccessFailure::GrantList(failure.clone()))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tracking {
    Upstream,
    NoUpstream,
    Unknown,
    Detached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySummary {
    pub head: Option<String>,
    pub detached: bool,
    pub unborn: bool,
    pub jujutsu: bool,
    pub changed: usize,
    pub conflicts: usize,
    pub dirty: usize,
    pub entries: usize,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub tracking: Tracking,
    pub operations: Option<InProgressOperations>,
}

fn is_tracked_change(status: WorkingTreeStatus) -> bool {
    !matches!(
        status,
        WorkingTreeStatus::Unmodified | WorkingTreeStatus::Ignored | WorkingTreeStatus::Untracked
    )
}

fn is_changed(entry: &StatusEntry) -> bool {
    is_tracked_change(entry.index_status)
        || is_tracked_change(entry.worktree_status)
        || matches!(entry.worktree_status, WorkingTreeStatus::Untracked)
}

pub fn summarize(
    status: &RepositoryStatus,
    branches: Option<&[BranchRef]>,
    operations: Option<InProgressOperations>,
) -> RepositorySummary {
    let conflicts: HashSet<&str> = status
        .entries
        .iter()
        .filter(|entry| entry.is_conflicted())
        .map(|entry| entry.path.as_str())
        .collect();
    let changed: HashSet<&str> = status
        .entries
        .iter()
        .filter(|entry| !conflicts.contains(entry.path.as_str()) && is_changed(entry))
        .map(|entry| entry.path.as_str())
        .collect();
    let head = branches.and_then(|branches| {
        branches.iter().find(|branch| {
            branch.is_head
                && matches!(branch.kind, RefKind::LocalBranch)
                && status.head.as_deref() == Some(branch.name.as_str())
        })
    });
    let upstream = head.filter(|branch| {
        !status.detached && branch.upstream.as_deref().is_some_and(|name| !name.is_empty())
    });
    let tracking = match (status.detached, head, upstream) {
        (true, _, _) => Tracking::Detached,
        (false, None, _) => Tracking::Unknown,
        (false, Some(_), Some(_)) => Tracking::Upstream,
        (false, Some(_), None) => Tracking::NoUpstream,
    };
    RepositorySummary {
        head: status.head.clone(),
        detached: status.detached,
        unborn: !status.detached && status.head_sha.is_none(),
        jujutsu: status.jujutsu,
        changed: changed.len(),
        conflicts: conflicts.len(),
        dirty: changed.len() + conflicts.len(),
        entries: status.entries.len(),
        ahead: upstream.map(|branch| branch.ahead),
        behind: upstream.map(|branch| branch.behind),
        tracking,
        operations,
    }
}

#[derive(Debug, Clone)]
pub enum BranchState {
    Loaded(Vec<BranchRef>),
    Failed(DashboardFailure),
}

#[derive(Debug, Clone)]
pub struct RepositoryReport {
    pub status: RepositoryStatus,
    pub branches: BranchState,
    pub summary: RepositorySummary,
    pub operations_failure: Option<DashboardFailure>,
    pub checked_at: SystemTime,
}

impl RepositoryReport {
    pub fn new(status: RepositoryStatus, branches: BranchState, checked_at: SystemTime) -> Self {
        let loaded = match &branches {
            BranchState::Loaded(loaded) => Some(loaded.as_slice()),
            BranchState::Failed(_) => None,
        };
        let summary = summarize(&status, loaded, None);
        Self { status, branches, summary, operations_failure: None, checked_at }
    }

    pub fn with_operations(
        mut self,
        operations: std::result::Result<InProgressOperations, DashboardFailure>,
    ) -> Self {
        match operations {
            Ok(progress) => self.summary.operations = Some(progress),
            Err(failure) => self.operations_failure = Some(failure),
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaleCause {
    Interrupted,
    Failed(DashboardFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowPhase {
    Loading,
    Ready,
    Stale,
    Unavailable,
    Remote,
}

#[derive(Debug, Clone)]
pub enum RowState {
    Loading { previous: Option<RepositoryReport> },
    Ready(RepositoryReport),
    Stale { report: RepositoryReport, cause: StaleCause },
    Unavailable(UnavailableReason),
    Remote { live: bool },
}

impl RowState {
    pub fn phase(&self) -> RowPhase {
        match self {
            Self::Loading { .. } => RowPhase::Loading,
            Self::Ready(_) => RowPhase::Ready,
            Self::Stale { .. } => RowPhase::Stale,
            Self::Unavailable(_) => RowPhase::Unavailable,
            Self::Remote { .. } => RowPhase::Remote,
        }
    }

    pub fn report(&self) -> Option<&RepositoryReport> {
        match self {
            Self::Loading { previous } => previous.as_ref(),
            Self::Ready(report) | Self::Stale { report, .. } => Some(report),
            Self::Unavailable(_) | Self::Remote { .. } => None,
        }
    }

    pub fn unavailable_reason(&self) -> Option<&UnavailableReason> {
        match self {
            Self::Unavailable(reason) => Some(reason),
            Self::Loading { .. } | Self::Ready(_) | Self::Stale { .. } | Self::Remote { .. } => {
                None
            }
        }
    }
}

pub fn remote_state(entry: &RecentRepositoryEntry) -> RowState {
    match (saved_unavailable(entry.availability), live_endpoint(entry)) {
        (Some(reason), _) => RowState::Unavailable(reason),
        (None, live) => RowState::Remote { live: live.is_some() },
    }
}

fn live_endpoint(entry: &RecentRepositoryEntry) -> Option<&str> {
    entry.remote.as_ref().and_then(|remote| remote.live_endpoint.as_deref())
}

#[derive(Debug, Clone)]
pub struct DashboardRow {
    pub entry: RecentRepositoryEntry,
    pub state: RowState,
}

impl DashboardRow {
    pub fn path(&self) -> &str {
        &self.entry.path
    }

    pub fn is_remote(&self) -> bool {
        self.entry.remote.is_some()
    }

    pub fn live_endpoint(&self) -> Option<&str> {
        live_endpoint(&self.entry)
    }

    pub fn open_target(&self) -> &str {
        match self.live_endpoint() {
            Some(endpoint) => endpoint,
            None => &self.entry.path,
        }
    }

    pub fn summary(&self) -> Option<&RepositorySummary> {
        self.state.report().map(|report| &report.summary)
    }

    pub fn is_missing(&self) -> bool {
        matches!(self.state.unavailable_reason(), Some(UnavailableReason::Missing))
    }

    pub fn needs_regrant(&self) -> bool {
        !self.is_remote()
            && matches!(&self.state, RowState::Unavailable(reason) if *reason != UnavailableReason::NotChecked)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFailureSource {
    Open,
    Attention,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowFailure {
    pub source: RowFailureSource,
    pub failure: DashboardFailure,
}

pub const READS_FAILURE_SOURCE: &str = "reads";

#[derive(Debug, Clone, Default)]
pub struct DashboardSnapshot {
    pub generation: u64,
    pub active: bool,
    pub refreshing: bool,
    pub rows: Vec<DashboardRow>,
    pub recent_failure: Option<DashboardFailure>,
    pub row_failures: BTreeMap<String, RowFailure>,
    pub watch_failures: BTreeMap<String, DashboardFailure>,
}

impl DashboardSnapshot {
    pub fn row(&self, path: &str) -> Option<&DashboardRow> {
        self.rows.iter().find(|row| row.entry.path == path)
    }

    pub fn row_failure(&self, path: &str) -> Option<&RowFailure> {
        self.row_failures.get(path)
    }

    pub fn valid(&self) -> bool {
        !self.rows.is_empty() && self.rows.iter().all(|row| matches!(row.state, RowState::Ready(_)))
    }

    pub fn unrecorded(&self, path: &str) -> Option<&DashboardRow> {
        self.row(path).filter(|row| row.entry.opened_at == UNRECORDED_OPENED_AT)
    }

    pub fn checking(&self) -> bool {
        self.refreshing || self.rows.iter().any(|row| matches!(row.state, RowState::Loading { .. }))
    }
}

pub fn distinct_entries(entries: Vec<RecentRepositoryEntry>) -> Vec<RecentRepositoryEntry> {
    let mut seen = HashSet::new();
    entries.into_iter().filter(|entry| seen.insert(entry.path.clone())).collect()
}

const UNRECORDED_OPENED_AT: i64 = 0;

fn with_open(
    mut entries: Vec<RecentRepositoryEntry>,
    open: &[String],
) -> Vec<RecentRepositoryEntry> {
    for path in open {
        if !is_remote_endpoint(path) && !entries.iter().any(|entry| &entry.path == path) {
            entries.push(RecentRepositoryEntry {
                path: path.clone(),
                opened_at: UNRECORDED_OPENED_AT,
                availability: None,
                remote: None,
            });
        }
    }
    entries
}

fn unread_state(previous: Option<RepositoryReport>) -> RowState {
    match previous {
        Some(report) => RowState::Stale { report, cause: StaleCause::Interrupted },
        None => RowState::Unavailable(UnavailableReason::NotChecked),
    }
}

fn settle_interrupted(state: &mut RowState) {
    let settled = match state {
        RowState::Loading { previous } => unread_state(previous.take()),
        RowState::Ready(_)
        | RowState::Stale { .. }
        | RowState::Unavailable(_)
        | RowState::Remote { .. } => return,
    };
    *state = settled;
}

fn initial_state(entry: &RecentRepositoryEntry, previous: Option<&RowState>) -> RowState {
    if entry.remote.is_some() {
        return remote_state(entry);
    }
    match previous {
        Some(state @ RowState::Unavailable(reason)) if *reason != UnavailableReason::NotChecked => {
            state.clone()
        }
        _ => RowState::Loading { previous: previous.and_then(RowState::report).cloned() },
    }
}

async fn vanished(
    source: &dyn DashboardSource,
    policy: RetryPolicy,
    path: &str,
    error: &Error,
) -> bool {
    match classify_read_failure(error) {
        ReadFailureKind::Gone => true,
        ReadFailureKind::Transient | ReadFailureKind::Unavailable | ReadFailureKind::Other => {
            matches!(
                retry_transient(policy, move || source.probe(path.to_owned())).await,
                Ok(false)
            )
        }
    }
}

async fn status_failure(
    source: &dyn DashboardSource,
    policy: RetryPolicy,
    path: &str,
    error: &Error,
    previous: Option<RepositoryReport>,
) -> RowState {
    if vanished(source, policy, path, error).await {
        return RowState::Unavailable(UnavailableReason::Missing);
    }
    failed_state(error, previous)
}

fn failed_state(error: &Error, previous: Option<RepositoryReport>) -> RowState {
    let failure = DashboardFailure::from(error);
    match (classify_read_failure(error), previous) {
        (ReadFailureKind::Unavailable, _) | (_, None) => {
            RowState::Unavailable(UnavailableReason::StatusUnavailable(failure))
        }
        (_, Some(report)) => RowState::Stale { report, cause: StaleCause::Failed(failure) },
    }
}

async fn read_repository(
    source: &dyn DashboardSource,
    policy: RetryPolicy,
    path: &str,
    previous: Option<RepositoryReport>,
) -> RowState {
    let (status, operations) = futures_util::future::join(
        retry_transient(policy, move || source.status(path.to_owned())),
        retry_transient(policy, move || source.operations(path.to_owned())),
    )
    .await;
    let status = match status {
        Ok(status) => status,
        Err(error) => return status_failure(source, policy, path, &error, previous).await,
    };
    let branches = match retry_transient(policy, move || source.branches(path.to_owned())).await {
        Ok(branches) => BranchState::Loaded(branches),
        Err(error) => {
            if vanished(source, policy, path, &error).await {
                return RowState::Unavailable(UnavailableReason::Missing);
            }
            BranchState::Failed((&error).into())
        }
    };
    RowState::Ready(
        RepositoryReport::new(status, branches, SystemTime::now())
            .with_operations(operations.map_err(|error| DashboardFailure::from(&error))),
    )
}

fn ungranted_state(
    restoration: &GrantRestoration,
    path: &str,
    previous: Option<RepositoryReport>,
) -> RowState {
    match restoration.status(path) {
        EntryRestoration::Pending => RowState::Loading { previous },
        EntryRestoration::Failed(failure) => {
            RowState::Unavailable(UnavailableReason::RestoreFailed(failure))
        }
        EntryRestoration::TimedOut => RowState::Unavailable(UnavailableReason::RestoreTimedOut),
        EntryRestoration::Settled => RowState::Unavailable(UnavailableReason::AccessNeeded),
    }
}

pub async fn evaluate_local(
    source: &dyn DashboardSource,
    policy: RetryPolicy,
    entry: &RecentRepositoryEntry,
    (grants, restoration): (&GrantIndex, &GrantRestoration),
    previous: Option<RepositoryReport>,
    shown: bool,
) -> RowState {
    let path = entry.path.as_str();
    match retry_transient(policy, move || source.probe(path.to_owned())).await {
        Ok(true) => {}
        Ok(false) => return RowState::Unavailable(UnavailableReason::Missing),
        Err(error) => {
            return RowState::Unavailable(UnavailableReason::AccessUnavailable(
                AccessFailure::Probe((&error).into()),
            ));
        }
    }
    if let Some(reason) = saved_unavailable(entry.availability) {
        return RowState::Unavailable(reason);
    }
    match grants.access(path) {
        RepositoryAccess::Granted if !shown => unread_state(previous),
        RepositoryAccess::Granted => read_repository(source, policy, path, previous).await,
        RepositoryAccess::NotGranted => ungranted_state(restoration, path, previous),
        RepositoryAccess::Unavailable(failure) => {
            RowState::Unavailable(UnavailableReason::AccessUnavailable(failure))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshRequest {
    Started,
    Coalesced,
    Inactive,
}

#[derive(Default)]
struct Control {
    active: bool,
    pending: bool,
    generation: u64,
    running: Option<JoinHandle<()>>,
}

struct ServiceInner {
    source: Arc<dyn DashboardSource>,
    policy: DashboardPolicy,
    shown: AtomicBool,
    snapshot: watch::Sender<DashboardSnapshot>,
    control: Mutex<Control>,
    next_stamp: AtomicU64,
    stamps: watch::Sender<BTreeMap<String, u64>>,
    grants: watch::Sender<Option<GrantIndex>>,
    open: watch::Sender<Vec<String>>,
}

impl ServiceInner {
    fn begin(&self, control: &mut Control) -> u64 {
        control.generation += 1;
        let generation = control.generation;
        let active = control.active;
        self.snapshot.send_modify(|snapshot| {
            snapshot.generation = generation;
            snapshot.active = active;
            snapshot.refreshing = true;
        });
        generation
    }

    fn publish(&self, generation: u64, update: impl FnOnce(&mut DashboardSnapshot)) -> bool {
        self.snapshot.send_if_modified(|snapshot| {
            if snapshot.generation != generation {
                return false;
            }
            update(snapshot);
            true
        })
    }

    fn stamp(&self) -> u64 {
        self.next_stamp.fetch_add(1, Ordering::Relaxed)
    }

    fn apply_row(&self, generation: u64, stamp: u64, path: &str, state: RowState) -> bool {
        self.publish(generation, |snapshot| {
            let fresh = self.stamps.send_if_modified(|stamps| {
                if stamps.get(path).is_some_and(|applied| *applied > stamp) {
                    return false;
                }
                stamps.insert(path.to_owned(), stamp);
                true
            });
            if !fresh {
                return;
            }
            if let Some(row) = snapshot.rows.iter_mut().find(|row| row.entry.path == path) {
                row.state = state;
            }
        })
    }

    async fn refresh_once(&self, generation: u64) {
        let source = self.source.as_ref();
        let retry = self.policy.retry;
        let grants =
            GrantIndex::from_result(&retry_transient(retry, move || source.grants()).await);
        self.grants.send_replace(Some(grants.clone()));
        let recent = match retry_transient(retry, move || source.recent()).await {
            Ok(entries) => with_open(distinct_entries(entries), &self.open.borrow()),
            Err(error) => {
                self.publish(generation, |snapshot| {
                    snapshot.recent_failure = Some((&error).into());
                    snapshot.rows.iter_mut().for_each(|row| settle_interrupted(&mut row.state));
                });
                return;
            }
        };
        let previous: HashMap<String, RowState> = self
            .snapshot
            .borrow()
            .rows
            .iter()
            .map(|row| (row.entry.path.clone(), row.state.clone()))
            .collect();
        let rows: Vec<DashboardRow> = recent
            .iter()
            .map(|entry| DashboardRow {
                entry: entry.clone(),
                state: initial_state(entry, previous.get(&entry.path)),
            })
            .collect();
        if !self.publish(generation, |snapshot| {
            snapshot.row_failures.retain(|path, _| recent.iter().any(|entry| &entry.path == path));
            self.stamps.send_modify(|stamps| {
                stamps.retain(|path, _| recent.iter().any(|entry| &entry.path == path));
            });
            snapshot.rows = rows;
            snapshot.recent_failure = None;
        }) {
            return;
        }
        let local: Vec<(RecentRepositoryEntry, Option<RepositoryReport>)> = recent
            .into_iter()
            .filter(|entry| entry.remote.is_none())
            .map(|entry| {
                let report = previous.get(&entry.path).and_then(RowState::report).cloned();
                (entry, report)
            })
            .collect();
        if local.is_empty() {
            return;
        }
        let restoration = source.restoration();
        let restoration = &restoration;
        let grants = &grants;
        let deadline = self.policy.row_deadline;
        let shown = self.shown.load(Ordering::Acquire);
        let mut evaluated = stream::iter(local)
            .map(move |(entry, report)| async move {
                let stamp = self.stamp();
                let state = match tokio::time::timeout(
                    deadline,
                    evaluate_local(
                        source,
                        retry,
                        &entry,
                        (grants, restoration),
                        report.clone(),
                        shown,
                    ),
                )
                .await
                {
                    Ok(state) => state,
                    Err(_) => failed_state(
                        &Error::OperationTimedOut {
                            operation: DASHBOARD_ROW_OPERATION,
                            budget: deadline,
                        },
                        report,
                    ),
                };
                (entry.path, stamp, state)
            })
            .buffer_unordered(self.policy.concurrency.get());
        while let Some((path, stamp, state)) = evaluated.next().await {
            if !self.apply_row(generation, stamp, &path, state) {
                return;
            }
        }
    }
}

async fn run_refreshes(inner: Arc<ServiceInner>, first: u64) {
    let mut generation = first;
    loop {
        inner.refresh_once(generation).await;
        let mut control = inner.control.lock().await;
        if control.generation != generation {
            return;
        }
        if control.pending && control.active {
            control.pending = false;
            generation = inner.begin(&mut control);
            continue;
        }
        inner.publish(generation, |snapshot| snapshot.refreshing = false);
        control.running = None;
        return;
    }
}

#[derive(Clone)]
pub struct DashboardService {
    inner: Arc<ServiceInner>,
}

impl DashboardService {
    pub fn new(source: Arc<dyn DashboardSource>, policy: DashboardPolicy) -> Self {
        let (snapshot, _) = watch::channel(DashboardSnapshot::default());
        Self {
            inner: Arc::new(ServiceInner {
                source,
                policy,
                shown: AtomicBool::new(true),
                snapshot,
                control: Mutex::new(Control::default()),
                next_stamp: AtomicU64::new(0),
                stamps: watch::channel(BTreeMap::new()).0,
                grants: watch::channel(None).0,
                open: watch::channel(Vec::new()).0,
            }),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<DashboardSnapshot> {
        self.inner.snapshot.subscribe()
    }

    pub fn snapshot(&self) -> DashboardSnapshot {
        self.inner.snapshot.borrow().clone()
    }

    pub fn set_open(&self, open: Vec<String>) -> bool {
        let stale = self.with_snapshot(|snapshot| {
            open.iter().any(|path| !is_remote_endpoint(path) && snapshot.row(path).is_none())
                || snapshot.rows.iter().any(|row| {
                    row.entry.opened_at == UNRECORDED_OPENED_AT && !open.contains(&row.entry.path)
                })
        });
        self.inner.open.send_replace(open);
        stale
    }

    pub fn set_shown(&self, shown: bool) {
        self.inner.shown.store(shown, Ordering::Release);
    }

    pub async fn activate(&self) -> RefreshRequest {
        self.inner.control.lock().await.active = true;
        self.refresh().await
    }

    pub async fn refresh(&self) -> RefreshRequest {
        let mut control = self.inner.control.lock().await;
        if !control.active {
            return RefreshRequest::Inactive;
        }
        if control.running.as_ref().is_some_and(|task| !task.is_finished()) {
            control.pending = true;
            return RefreshRequest::Coalesced;
        }
        let generation = self.inner.begin(&mut control);
        control.running = Some(tokio::spawn(run_refreshes(Arc::clone(&self.inner), generation)));
        RefreshRequest::Started
    }

    pub async fn restart(&self) -> RefreshRequest {
        {
            let mut control = self.inner.control.lock().await;
            control.pending = false;
            if let Some(task) = control.running.take() {
                task.abort();
            }
        }
        self.refresh().await
    }

    pub async fn refresh_row(&self, path: &str) -> bool {
        let source = self.inner.source.as_ref();
        let retry = self.inner.policy.retry;
        let (generation, entry, previous) = {
            let snapshot = self.inner.snapshot.borrow();
            if !snapshot.active {
                return false;
            }
            let Some(row) = snapshot.row(path).filter(|row| row.entry.remote.is_none()) else {
                return false;
            };
            (snapshot.generation, row.entry.clone(), row.state.report().cloned())
        };
        if let Err(error) = source.invalidate_path(path) {
            self.report_row_failure(path, RowFailureSource::Open, &error);
            self.set_watch_failure(path.to_owned(), DashboardFailure::from(&error));
            return false;
        }
        self.clear_watch_failure(path);
        let stamp = self.inner.stamp();
        let Some(grants) = self.inner.grants.borrow().clone() else {
            return false;
        };
        let restoration = source.restoration();
        let state =
            evaluate_local(source, retry, &entry, (&grants, &restoration), previous, true).await;
        self.inner.apply_row(generation, stamp, path, state)
    }

    pub fn invalidate_reads(&self) -> Result<()> {
        self.inner.source.invalidate_reads()
    }

    pub fn invalidate_path(&self, path: &str) -> Result<()> {
        self.inner.source.invalidate_path(path)
    }

    pub fn with_snapshot<R>(&self, read: impl FnOnce(&DashboardSnapshot) -> R) -> R {
        read(&self.inner.snapshot.borrow())
    }

    pub fn set_watch_failure(&self, source: String, failure: DashboardFailure) {
        self.inner.snapshot.send_if_modified(|snapshot| {
            snapshot.watch_failures.insert(source, failure.clone()).as_ref() != Some(&failure)
        });
    }

    pub fn clear_watch_failure(&self, source: &str) {
        self.inner
            .snapshot
            .send_if_modified(|snapshot| snapshot.watch_failures.remove(source).is_some());
    }

    pub fn report_row_failure(&self, path: &str, source: RowFailureSource, error: &Error) {
        let failure = RowFailure { source, failure: error.into() };
        self.inner.snapshot.send_modify(|snapshot| {
            snapshot.row_failures.insert(path.to_owned(), failure);
        });
    }

    pub fn remove_row(&self, path: &str) {
        self.inner.snapshot.send_modify(|snapshot| {
            snapshot.rows.retain(|row| row.entry.path != path);
            snapshot.row_failures.remove(path);
        });
        self.inner.stamps.send_modify(|stamps| {
            stamps.remove(path);
        });
    }

    pub fn clear_row_failure(&self, path: &str) -> bool {
        self.inner
            .snapshot
            .send_if_modified(|snapshot| snapshot.row_failures.remove(path).is_some())
    }

    pub async fn deactivate(&self) {
        let mut control = self.inner.control.lock().await;
        control.active = false;
        control.pending = false;
        control.generation += 1;
        if let Some(task) = control.running.take() {
            task.abort();
        }
        let generation = control.generation;
        self.inner.snapshot.send_modify(|snapshot| {
            snapshot.generation = generation;
            snapshot.active = false;
            snapshot.refreshing = false;
            snapshot.rows.iter_mut().for_each(|row| settle_interrupted(&mut row.state));
        });
    }
}
