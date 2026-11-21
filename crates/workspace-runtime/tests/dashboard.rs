use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use shared_errors::{CredentialStoreUnavailableReason, Error, RemoteConnectError, Result};
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
};
use shared_types::{BranchRef, RefKind, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use tokio::sync::{Notify, Semaphore};
use workspace_runtime::dashboard::{
    AccessFailure, AttentionAction, AttentionKind, BranchState, DashboardFuture, DashboardPolicy,
    DashboardRow, DashboardService, DashboardSnapshot, DashboardSource, RefreshRequest,
    RepositoryReport, RetryPolicy, RowFailureSource, RowPhase, RowState, StaleCause, Tracking,
    UnavailableReason, attention_groups, is_transient, summarize,
};
use workspace_runtime::dashboard_reopen::{
    ConnectFuture, ConsentRequirement, RemoteReopen, RemoteReopener, ReopenOutcome,
};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const ALPHA: &str = "/work/alpha";
const BETA: &str = "/work/beta";
const GAMMA: &str = "/work/gamma";
const REMOTE: &str = "ssh://builder.test/srv/remote";
const MAIN: &str = "main";
const ORIGIN_MAIN: &str = "origin/main";

#[derive(Clone)]
enum Reply<T> {
    Ok(T),
    Gone,
    Transient,
    Failed,
    VanishThenFail,
}

#[derive(Clone)]
enum Grants {
    Listed { active: Vec<String>, unreadable: usize },
    Fails,
}

struct Script {
    recent: Vec<RecentRepositoryEntry>,
    grants: Grants,
    present: HashSet<String>,
    status: HashMap<String, VecDeque<Reply<RepositoryStatus>>>,
    branches: HashMap<String, Reply<Vec<BranchRef>>>,
    held: Option<String>,
}

struct Fake {
    script: Mutex<Script>,
    gate: Semaphore,
    entered: Notify,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
    probes: Mutex<Vec<String>>,
    status_calls: Mutex<Vec<String>>,
}

fn entry(path: &str) -> RecentRepositoryEntry {
    RecentRepositoryEntry { path: path.to_owned(), opened_at: 1, availability: None, remote: None }
}

fn remote_entry(availability: Option<RecentRepositoryAvailability>) -> RecentRepositoryEntry {
    RecentRepositoryEntry {
        path: REMOTE.to_owned(),
        opened_at: 1,
        availability,
        remote: Some(RecentRemoteRepository {
            host: "builder.test".to_owned(),
            port: None,
            remote_path: "/srv/remote".to_owned(),
            label: "remote".to_owned(),
            live_endpoint: None,
        }),
    }
}

fn file(path: &str, index: WorkingTreeStatus, worktree: WorkingTreeStatus) -> StatusEntry {
    StatusEntry {
        path: path.to_owned(),
        orig_path: None,
        index_status: index,
        worktree_status: worktree,
    }
}

fn status(entries: Vec<StatusEntry>) -> RepositoryStatus {
    RepositoryStatus {
        head: Some(MAIN.to_owned()),
        head_sha: Some("a".repeat(40)),
        detached: false,
        merge_state: None,
        entries,
    }
}

fn clean() -> RepositoryStatus {
    status(Vec::new())
}

fn dirty() -> RepositoryStatus {
    status(vec![file("src/lib.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified)])
}

fn branch(name: &str, kind: RefKind, is_head: bool, upstream: Option<&str>) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind,
        remote_name: None,
        target_sha: "a".repeat(40),
        is_head,
        upstream: upstream.map(str::to_owned),
        ahead: 2,
        behind: 1,
    }
}

fn head_branches() -> Vec<BranchRef> {
    vec![branch(MAIN, RefKind::LocalBranch, true, Some(ORIGIN_MAIN))]
}

fn error_for(path: &str, reply_kind: &str) -> Error {
    Error::Repo {
        operation: "fake",
        path: Some(PathBuf::from(path)),
        detail: reply_kind.to_owned(),
    }
}

impl Fake {
    fn new(recent: Vec<RecentRepositoryEntry>) -> Arc<Self> {
        let paths: Vec<String> = recent.iter().map(|entry| entry.path.clone()).collect();
        Arc::new(Self {
            script: Mutex::new(Script {
                recent,
                grants: Grants::Listed { active: paths.clone(), unreadable: 0 },
                present: paths.iter().cloned().collect(),
                status: paths
                    .iter()
                    .map(|path| (path.clone(), VecDeque::from([Reply::Ok(clean())])))
                    .collect(),
                branches: paths
                    .iter()
                    .map(|path| (path.clone(), Reply::Ok(head_branches())))
                    .collect(),
                held: None,
            }),
            gate: Semaphore::new(0),
            entered: Notify::new(),
            in_flight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            probes: Mutex::new(Vec::new()),
            status_calls: Mutex::new(Vec::new()),
        })
    }

    fn edit(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap());
    }

    fn statuses(&self, path: &str, replies: Vec<Reply<RepositoryStatus>>) {
        self.edit(|script| {
            script.status.insert(path.to_owned(), replies.into());
        });
    }

    fn status_count(&self, path: &str) -> usize {
        self.status_calls.lock().unwrap().iter().filter(|called| called.as_str() == path).count()
    }

    fn probe_count(&self, path: &str) -> usize {
        self.probes.lock().unwrap().iter().filter(|called| called.as_str() == path).count()
    }

    fn next_status(&self, path: &str) -> Option<Reply<RepositoryStatus>> {
        let mut script = self.script.lock().unwrap();
        let replies = script.status.get_mut(path)?;
        if replies.len() > 1 { replies.pop_front() } else { replies.front().cloned() }
    }

    async fn read_status(&self, path: String) -> Result<RepositoryStatus> {
        self.status_calls.lock().unwrap().push(path.clone());
        let held = self.script.lock().unwrap().held.as_deref() == Some(path.as_str());
        if held {
            self.entered.notify_one();
            self.gate.acquire().await.unwrap().forget();
        }
        let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(current, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        match self.next_status(&path) {
            Some(Reply::Ok(status)) => Ok(status),
            Some(Reply::Gone) | None => Err(Error::RepositoryNotFound { path: path.into() }),
            Some(Reply::Transient) => Err(Error::RepositoryIdentityChanged { path: path.into() }),
            Some(Reply::Failed) => Err(error_for(&path, "failed")),
            Some(Reply::VanishThenFail) => {
                self.script.lock().unwrap().present.remove(&path);
                Err(error_for(&path, "vanished"))
            }
        }
    }
}

impl DashboardSource for Fake {
    fn recent(&self) -> DashboardFuture<'_, Vec<RecentRepositoryEntry>> {
        let recent = self.script.lock().unwrap().recent.clone();
        Box::pin(async move { Ok(recent) })
    }

    fn grants(&self) -> DashboardFuture<'_, RepositoryGrantList> {
        let grants = self.script.lock().unwrap().grants.clone();
        Box::pin(async move {
            match grants {
                Grants::Listed { active, unreadable } => Ok(RepositoryGrantList {
                    grants: active
                        .into_iter()
                        .map(|path| RepositoryGrantView {
                            identity: format!("identity:{path}"),
                            canonical_path: path,
                            granted_at_unix_seconds: 1,
                            active: true,
                            identity_changed: false,
                        })
                        .collect(),
                    unreadable_count: unreadable,
                }),
                Grants::Fails => Err(error_for("grants", "grant list failed")),
            }
        })
    }

    fn invalidate_reads(&self) {}

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        self.probes.lock().unwrap().push(path.clone());
        let present = self.script.lock().unwrap().present.contains(&path);
        Box::pin(async move { Ok(present) })
    }

    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(self.read_status(path))
    }

    fn operations(&self, _path: String) -> DashboardFuture<'_, git_engine::InProgressOperations> {
        Box::pin(async move { Ok(git_engine::InProgressOperations::default()) })
    }

    fn branches(&self, path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        let reply = self.script.lock().unwrap().branches.get(&path).cloned();
        Box::pin(async move {
            match reply {
                Some(Reply::Ok(branches)) => Ok(branches),
                Some(Reply::Transient) => {
                    Err(Error::RepositoryIdentityChanged { path: path.into() })
                }
                Some(Reply::Gone) | None => Err(Error::RepositoryNotFound { path: path.into() }),
                Some(Reply::Failed) | Some(Reply::VanishThenFail) => {
                    Err(error_for(&path, "branches failed"))
                }
            }
        })
    }
}

fn service(fake: &Arc<Fake>) -> DashboardService {
    DashboardService::new(Arc::clone(fake) as Arc<dyn DashboardSource>, DashboardPolicy::STANDARD)
}

async fn settled(service: &DashboardService) -> DashboardSnapshot {
    let mut updates = service.subscribe();
    updates.wait_for(|snapshot| !snapshot.refreshing).await.unwrap().clone()
}

async fn activated(fake: &Arc<Fake>) -> (DashboardService, DashboardSnapshot) {
    let service = service(fake);
    assert_eq!(service.activate().await, RefreshRequest::Started);
    let snapshot = settled(&service).await;
    (service, snapshot)
}

fn reason<'a>(snapshot: &'a DashboardSnapshot, path: &str) -> &'a UnavailableReason {
    snapshot.row(path).unwrap().state.unavailable_reason().unwrap()
}

#[tokio::test(start_paused = true)]
async fn deleted_recent_path_is_flagged_missing_even_without_a_grant_and_stays_listed() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    fake.edit(|script| {
        script.present.remove(BETA);
        script.grants = Grants::Listed { active: vec![ALPHA.to_owned()], unreadable: 0 };
    });
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(snapshot.rows.len(), 2);
    assert_eq!(reason(&snapshot, BETA), &UnavailableReason::Missing);
    assert!(snapshot.row(BETA).unwrap().needs_regrant());
    assert_eq!(snapshot.row(ALPHA).unwrap().state.phase(), RowPhase::Ready);
    assert_eq!(fake.status_count(BETA), 0);
    assert_eq!(snapshot.status_issues().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn existing_path_without_a_grant_needs_access_and_is_not_read() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.edit(|script| script.grants = Grants::Listed { active: Vec::new(), unreadable: 0 });
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(reason(&snapshot, ALPHA), &UnavailableReason::AccessNeeded);
    assert!(snapshot.row(ALPHA).unwrap().needs_regrant());
    assert_eq!(fake.status_count(ALPHA), 0);
    assert!(!snapshot.valid());
}

#[tokio::test(start_paused = true)]
async fn unreadable_grant_record_is_access_unavailable_not_a_lost_grant() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.edit(|script| script.grants = Grants::Listed { active: Vec::new(), unreadable: 1 });
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(
        reason(&snapshot, ALPHA),
        &UnavailableReason::AccessUnavailable(AccessFailure::GrantsUnreadable)
    );
}

#[tokio::test(start_paused = true)]
async fn grant_list_failure_keeps_every_row_listed() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    fake.edit(|script| script.grants = Grants::Fails);
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(snapshot.rows.len(), 2);
    for path in [ALPHA, BETA] {
        assert!(matches!(
            reason(&snapshot, path),
            UnavailableReason::AccessUnavailable(AccessFailure::GrantList(_))
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn saved_identity_change_is_reported_before_reading() {
    let mut changed = entry(ALPHA);
    changed.availability = Some(RecentRepositoryAvailability::IdentityChanged);
    let fake = Fake::new(vec![changed]);
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(reason(&snapshot, ALPHA), &UnavailableReason::IdentityChanged);
    assert_eq!(fake.status_count(ALPHA), 0);
}

#[tokio::test(start_paused = true)]
async fn failed_refresh_after_success_is_stale_and_never_presented_as_clean() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.statuses(ALPHA, vec![Reply::Ok(dirty())]);
    let (service, first) = activated(&fake).await;
    assert_eq!(first.row(ALPHA).unwrap().state.phase(), RowPhase::Ready);
    fake.statuses(ALPHA, vec![Reply::Failed]);
    assert_eq!(service.refresh().await, RefreshRequest::Started);
    let second = settled(&service).await;
    let row = second.row(ALPHA).unwrap();
    assert!(matches!(&row.state, RowState::Stale { cause: StaleCause::Failed(_), .. }));
    assert_eq!(row.summary().unwrap().changed, 1);
    assert!(!second.valid());
    let groups = second.attention();
    assert_eq!(groups.len(), 1);
    assert!(groups[0].items.iter().all(|item| item.stale));
}

#[tokio::test(start_paused = true)]
async fn failed_first_read_has_no_summary_and_is_not_clean() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.statuses(ALPHA, vec![Reply::Failed]);
    let (_service, snapshot) = activated(&fake).await;
    assert!(matches!(reason(&snapshot, ALPHA), UnavailableReason::StatusUnavailable(_)));
    assert!(snapshot.row(ALPHA).unwrap().summary().is_none());
    assert!(!snapshot.valid());
}

#[tokio::test(start_paused = true)]
async fn repository_gone_during_status_read_is_missing() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.statuses(ALPHA, vec![Reply::Gone]);
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(reason(&snapshot, ALPHA), &UnavailableReason::Missing);
}

#[tokio::test(start_paused = true)]
async fn path_deleted_while_reading_is_missing_not_a_status_failure() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.statuses(ALPHA, vec![Reply::Ok(clean())]);
    let (service, _) = activated(&fake).await;
    fake.statuses(ALPHA, vec![Reply::VanishThenFail]);
    service.refresh().await;
    let snapshot = settled(&service).await;
    assert_eq!(reason(&snapshot, ALPHA), &UnavailableReason::Missing);
}

#[tokio::test(start_paused = true)]
async fn transient_status_failure_is_retried_to_success() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.statuses(ALPHA, vec![Reply::Transient, Reply::Ok(clean())]);
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(snapshot.row(ALPHA).unwrap().state.phase(), RowPhase::Ready);
    assert_eq!(fake.status_count(ALPHA), 2);
    assert!(snapshot.valid());
}

#[tokio::test(start_paused = true)]
async fn persistent_transient_failure_stops_after_the_policy_attempts() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.statuses(ALPHA, vec![Reply::Transient]);
    let (_service, snapshot) = activated(&fake).await;
    assert!(matches!(reason(&snapshot, ALPHA), UnavailableReason::StatusUnavailable(_)));
    assert_eq!(fake.status_count(ALPHA), usize::try_from(RetryPolicy::STANDARD.attempts).unwrap());
}

#[tokio::test(start_paused = true)]
async fn branch_failure_keeps_status_with_unknown_tracking() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.edit(|script| {
        script.branches.insert(ALPHA.to_owned(), Reply::Failed);
    });
    let (_service, snapshot) = activated(&fake).await;
    let report = snapshot.row(ALPHA).unwrap().state.report().unwrap();
    assert!(matches!(report.branches, BranchState::Failed(_)));
    assert_eq!(report.summary.tracking, Tracking::Unknown);
    assert_eq!(report.summary.ahead, None);
}

#[tokio::test(start_paused = true)]
async fn removed_repository_is_not_restored_by_an_interrupted_refresh() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    fake.edit(|script| script.held = Some(ALPHA.to_owned()));
    let service = service(&fake);
    assert_eq!(service.activate().await, RefreshRequest::Started);
    fake.entered.notified().await;
    fake.edit(|script| {
        script.recent.retain(|recent| recent.path != ALPHA);
        script.held = None;
    });
    assert_eq!(service.restart().await, RefreshRequest::Started);
    fake.gate.add_permits(1);
    let snapshot = settled(&service).await;
    assert_eq!(snapshot.rows.len(), 1);
    assert!(snapshot.row(ALPHA).is_none());
    assert_eq!(snapshot.row(BETA).unwrap().state.phase(), RowPhase::Ready);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(service.snapshot().row(ALPHA).is_none());
}

#[tokio::test(start_paused = true)]
async fn rows_absent_from_the_recent_list_are_pruned() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA), entry(GAMMA)]);
    let (service, first) = activated(&fake).await;
    assert_eq!(first.rows.len(), 3);
    fake.edit(|script| script.recent.retain(|recent| recent.path == ALPHA));
    service.refresh().await;
    let second = settled(&service).await;
    let paths: Vec<&str> = second.rows.iter().map(DashboardRow::path).collect();
    assert_eq!(paths, vec![ALPHA]);
}

#[tokio::test(start_paused = true)]
async fn duplicate_recent_paths_produce_one_row_and_one_read() {
    let fake = Fake::new(vec![entry(ALPHA), entry(ALPHA)]);
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(fake.status_count(ALPHA), 1);
}

#[tokio::test(start_paused = true)]
async fn concurrent_reads_never_exceed_the_policy_bound() {
    let paths: Vec<String> = (0..6).map(|index| format!("/work/repo-{index}")).collect();
    let fake = Fake::new(paths.iter().map(String::as_str).map(entry).collect());
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(snapshot.rows.len(), paths.len());
    assert!(snapshot.rows.iter().all(|row| row.state.phase() == RowPhase::Ready));
    assert_eq!(fake.status_calls.lock().unwrap().len(), paths.len());
    assert_eq!(fake.peak.load(Ordering::SeqCst), DashboardPolicy::STANDARD.concurrency.get());
}

#[tokio::test(start_paused = true)]
async fn deactivate_settles_loading_rows_and_rejects_refresh() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    let (service, _) = activated(&fake).await;
    fake.edit(|script| script.held = Some(ALPHA.to_owned()));
    service.refresh().await;
    fake.entered.notified().await;
    service.deactivate().await;
    let snapshot = service.snapshot();
    assert!(!snapshot.active);
    assert!(!snapshot.checking());
    assert!(matches!(
        snapshot.row(ALPHA).unwrap().state,
        RowState::Stale { cause: StaleCause::Interrupted, .. }
    ));
    assert_eq!(service.refresh().await, RefreshRequest::Inactive);
}

#[tokio::test(start_paused = true)]
async fn deactivate_before_a_first_read_marks_the_row_not_checked() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.edit(|script| script.held = Some(ALPHA.to_owned()));
    let service = service(&fake);
    service.activate().await;
    fake.entered.notified().await;
    service.deactivate().await;
    let snapshot = service.snapshot();
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(reason(&snapshot, ALPHA), &UnavailableReason::NotChecked);
}

#[tokio::test(start_paused = true)]
async fn refresh_during_a_running_refresh_is_coalesced_into_one_more_pass() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    fake.edit(|script| script.held = Some(ALPHA.to_owned()));
    let service = service(&fake);
    assert_eq!(service.activate().await, RefreshRequest::Started);
    fake.entered.notified().await;
    assert_eq!(service.refresh().await, RefreshRequest::Coalesced);
    assert_eq!(service.refresh().await, RefreshRequest::Coalesced);
    fake.gate.add_permits(2);
    let snapshot = settled(&service).await;
    assert_eq!(fake.status_count(ALPHA), 2);
    assert_eq!(snapshot.row(ALPHA).unwrap().state.phase(), RowPhase::Ready);
}

#[tokio::test(start_paused = true)]
async fn remote_rows_are_never_probed_or_regranted() {
    let fake = Fake::new(vec![remote_entry(None)]);
    let (_service, snapshot) = activated(&fake).await;
    let row = snapshot.row(REMOTE).unwrap();
    assert_eq!(row.state.phase(), RowPhase::Remote);
    assert!(!row.needs_regrant());
    assert_eq!(fake.probe_count(REMOTE), 0);

    let expired =
        Fake::new(vec![remote_entry(Some(RecentRepositoryAvailability::RemoteSessionExpired))]);
    let (_service, snapshot) = activated(&expired).await;
    assert_eq!(reason(&snapshot, REMOTE), &UnavailableReason::RemoteSessionExpired);
    assert_eq!(expired.probe_count(REMOTE), 0);
}

#[test]
fn summary_counts_each_changed_file_once() {
    let report = status(vec![
        file("a.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Unmodified),
        file("a.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Modified),
        file("b.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Untracked),
        file("c.rs", WorkingTreeStatus::Ignored, WorkingTreeStatus::Ignored),
        file("d.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Unmodified),
    ]);
    let summary = summarize(&report, Some(head_branches().as_slice()), Default::default());
    assert_eq!(summary.changed, 2);
    assert_eq!(summary.conflicts, 0);
    assert_eq!(summary.dirty, 2);
}

#[test]
fn conflicted_files_are_not_also_counted_as_changed() {
    let report = status(vec![
        file("x.rs", WorkingTreeStatus::Conflicted, WorkingTreeStatus::Conflicted),
        file("x.rs", WorkingTreeStatus::Modified, WorkingTreeStatus::Unmodified),
        file("y.rs", WorkingTreeStatus::Unmodified, WorkingTreeStatus::Conflicted),
    ]);
    let summary = summarize(&report, Some(head_branches().as_slice()), Default::default());
    assert_eq!(summary.conflicts, 2);
    assert_eq!(summary.changed, 0);
    assert_eq!(summary.dirty, 2);
}

#[test]
fn ahead_and_behind_come_only_from_the_local_head_branch_with_an_upstream() {
    let branches = vec![
        branch(MAIN, RefKind::RemoteBranch, true, Some(ORIGIN_MAIN)),
        branch(MAIN, RefKind::LocalBranch, true, Some(ORIGIN_MAIN)),
    ];
    let tracked = summarize(&clean(), Some(branches.as_slice()), Default::default());
    assert_eq!(tracked.tracking, Tracking::Upstream);
    assert_eq!((tracked.ahead, tracked.behind), (Some(2), Some(1)));

    let untracked = summarize(
        &clean(),
        Some([branch(MAIN, RefKind::LocalBranch, true, None)].as_slice()),
        Default::default(),
    );
    assert_eq!(untracked.tracking, Tracking::NoUpstream);
    assert_eq!(untracked.ahead, None);

    let remote_only = summarize(&clean(), Some(&branches[..1]), Default::default());
    assert_eq!(remote_only.tracking, Tracking::Unknown);

    let mut detached = clean();
    detached.detached = true;
    let detached = summarize(&detached, Some(branches.as_slice()), Default::default());
    assert_eq!(detached.tracking, Tracking::Detached);
    assert_eq!(detached.behind, None);
}

fn ready_row(path: &str, report: RepositoryStatus) -> DashboardRow {
    DashboardRow {
        entry: entry(path),
        state: RowState::Ready(RepositoryReport::new(
            report,
            BranchState::Loaded(head_branches()),
            Ok(git_engine::InProgressOperations::default()),
            SystemTime::UNIX_EPOCH,
        )),
    }
}

#[test]
fn attention_prioritises_conflicts_then_changes_then_detached_heads() {
    let mut detached = clean();
    detached.detached = true;
    let mut both = dirty();
    both.entries.push(file("z.rs", WorkingTreeStatus::Conflicted, WorkingTreeStatus::Conflicted));
    let loading = DashboardRow {
        entry: entry("/work/loading"),
        state: RowState::Loading {
            previous: Some(RepositoryReport::new(
                dirty(),
                BranchState::Loaded(head_branches()),
                Ok(git_engine::InProgressOperations::default()),
                SystemTime::UNIX_EPOCH,
            )),
        },
    };
    let rows = vec![
        ready_row("/work/detached", detached),
        ready_row("/work/clean", clean()),
        ready_row("/work/both", both),
        loading,
    ];
    let groups = attention_groups(&rows);
    let kinds: Vec<AttentionKind> = groups.iter().map(|group| group.kind).collect();
    assert_eq!(
        kinds,
        vec![AttentionKind::Conflicts, AttentionKind::Changes, AttentionKind::Branches]
    );
    let items: usize = groups.iter().map(|group| group.items.len()).sum();
    assert_eq!(items, 3);
    assert_eq!(groups[0].items[0].path, "/work/both");
    assert_eq!(groups[0].items[0].action, AttentionAction::ResolveConflicts { files: 1 });
    let pending = &groups[1].items[0];
    assert_eq!(pending.path, "/work/loading");
    assert!(pending.stale && pending.checking);
    assert_eq!(groups[2].items[0].action, AttentionAction::InspectDetachedHead);
    assert!(groups.iter().flat_map(|group| &group.items).all(|item| item.path != "/work/clean"));
}

#[test]
fn unavailable_rows_are_listed_for_attention_and_reopen() {
    let unavailable = [UnavailableReason::NotChecked, UnavailableReason::NotChecked];
    let mut rows: Vec<DashboardRow> = unavailable
        .iter()
        .enumerate()
        .map(|(index, reason)| DashboardRow {
            entry: entry(&format!("/work/gone{index}")),
            state: RowState::Unavailable(reason.clone()),
        })
        .collect();
    rows.push(ready_row("/work/clean", clean()));
    let groups = attention_groups(&rows);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].kind, AttentionKind::Unavailable);
    assert_eq!(groups[0].items.len(), unavailable.len());
    assert!(
        groups[0]
            .items
            .iter()
            .all(|item| matches!(item.action, AttentionAction::ReopenUnavailable(_)))
    );
    assert!(groups[0].items.iter().all(|item| !item.stale && !item.checking));
}

#[test]
fn retry_delay_doubles_and_is_capped_at_the_last_attempt() {
    let policy = RetryPolicy::STANDARD;
    let delays: Vec<Duration> = (0..5).map(|retry| policy.delay(retry)).collect();
    assert_eq!(
        delays,
        vec![
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
            Duration::from_secs(4),
            Duration::from_secs(4),
        ]
    );
}

#[test]
fn identity_metadata_and_pending_credential_prompts_are_transient() {
    let transient = [
        Error::RepositoryIdentityChanged { path: PathBuf::from(REMOTE) },
        Error::RepositoryMetadataChanged { role: "fake", path: PathBuf::from(REMOTE) },
        Error::CredentialStoreUnavailable {
            reason: CredentialStoreUnavailableReason::PromptPending,
        },
    ];
    assert_eq!(transient.len(), 3);
    assert!(transient.iter().all(is_transient));
    assert!(!is_transient(&Error::CredentialStoreUnavailable {
        reason: CredentialStoreUnavailableReason::Denied
    }));
    assert!(!is_transient(&error_for(REMOTE, "fake")));
}

enum Connect {
    Endpoint,
    ConsentMissing,
    ArtifactUnapproved,
    Cancelled,
}

struct Reopener {
    connect: Connect,
    open: Mutex<VecDeque<Reply<()>>>,
    hold: Option<Arc<Notify>>,
    opens: AtomicUsize,
}

const ENDPOINT: &str = "remote:endpoint-1";

impl Reopener {
    fn new(connect: Connect, open: Vec<Reply<()>>) -> Self {
        Self { connect, open: Mutex::new(open.into()), hold: None, opens: AtomicUsize::new(0) }
    }
}

impl RemoteReopener for Reopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        Box::pin(async move {
            if let Some(hold) = &self.hold {
                hold.notified().await;
            }
            match self.connect {
                Connect::Endpoint => Ok(ENDPOINT.to_owned()),
                Connect::ConsentMissing => Err(RemoteConnectError::ConsentMissing),
                Connect::ArtifactUnapproved => Err(RemoteConnectError::ConsentArtifactUnapproved),
                Connect::Cancelled => Err(RemoteConnectError::Cancelled),
            }
        })
    }

    fn open(&self, endpoint: String) -> DashboardFuture<'_, ()> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let reply = {
            let mut replies = self.open.lock().unwrap();
            if replies.len() > 1 { replies.pop_front() } else { replies.front().cloned() }
        };
        Box::pin(async move {
            match reply {
                Some(Reply::Ok(())) => Ok(()),
                Some(Reply::Transient) => {
                    Err(Error::RepositoryIdentityChanged { path: endpoint.into() })
                }
                _ => Err(error_for(&endpoint, "open failed")),
            }
        })
    }
}

fn reopen(reopener: Reopener) -> (Arc<Reopener>, RemoteReopen) {
    let reopener = Arc::new(reopener);
    let service =
        RemoteReopen::new(Arc::clone(&reopener) as Arc<dyn RemoteReopener>, RetryPolicy::STANDARD);
    (reopener, service)
}

#[tokio::test(start_paused = true)]
async fn reopen_retries_a_transient_open_and_returns_the_endpoint() {
    let (reopener, service) =
        reopen(Reopener::new(Connect::Endpoint, vec![Reply::Transient, Reply::Ok(())]));
    assert_eq!(
        service.reopen(REMOTE).await,
        ReopenOutcome::Reopened { endpoint: ENDPOINT.to_owned() }
    );
    assert_eq!(reopener.opens.load(Ordering::SeqCst), 2);
    assert!(!service.is_reopening(REMOTE).unwrap());
}

#[tokio::test(start_paused = true)]
async fn reopen_asks_for_consent_instead_of_failing() {
    let (_, missing) = reopen(Reopener::new(Connect::ConsentMissing, vec![Reply::Ok(())]));
    assert_eq!(
        missing.reopen(REMOTE).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::Missing)
    );
    let (reopener, unapproved) =
        reopen(Reopener::new(Connect::ArtifactUnapproved, vec![Reply::Ok(())]));
    assert_eq!(
        unapproved.reopen(REMOTE).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::ArtifactUnapproved)
    );
    assert_eq!(reopener.opens.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn cancelled_connect_and_exhausted_transient_open_are_abandoned_not_failed() {
    let (_, cancelled) = reopen(Reopener::new(Connect::Cancelled, vec![Reply::Ok(())]));
    assert!(matches!(cancelled.reopen(REMOTE).await, ReopenOutcome::Abandoned(_)));
    let (reopener, transient) = reopen(Reopener::new(Connect::Endpoint, vec![Reply::Transient]));
    assert!(matches!(transient.reopen(REMOTE).await, ReopenOutcome::Abandoned(_)));
    assert_eq!(
        reopener.opens.load(Ordering::SeqCst),
        usize::try_from(RetryPolicy::STANDARD.attempts).unwrap()
    );
    let (_, failed) = reopen(Reopener::new(Connect::Endpoint, vec![Reply::Failed]));
    assert!(matches!(failed.reopen(REMOTE).await, ReopenOutcome::Failed(_)));
}

#[tokio::test(start_paused = true)]
async fn a_second_reopen_of_the_same_path_is_refused_while_one_is_in_flight() {
    let hold = Arc::new(Notify::new());
    let mut held = Reopener::new(Connect::Endpoint, vec![Reply::Ok(())]);
    held.hold = Some(Arc::clone(&hold));
    let (_, service) = reopen(held);
    let service = Arc::new(service);
    let first = tokio::spawn({
        let service = Arc::clone(&service);
        async move { service.reopen(REMOTE).await }
    });
    tokio::task::yield_now().await;
    assert!(service.is_reopening(REMOTE).unwrap());
    assert_eq!(service.reopen(REMOTE).await, ReopenOutcome::AlreadyReopening);
    hold.notify_one();
    assert!(matches!(first.await.unwrap(), ReopenOutcome::Reopened { .. }));
    assert!(!service.is_reopening(REMOTE).unwrap());
}

#[tokio::test(start_paused = true)]
async fn an_aborted_reopen_releases_its_claim() {
    let hold = Arc::new(Notify::new());
    let mut held = Reopener::new(Connect::Endpoint, vec![Reply::Ok(())]);
    held.hold = Some(Arc::clone(&hold));
    let (_, service) = reopen(held);
    let service = Arc::new(service);
    let first = tokio::spawn({
        let service = Arc::clone(&service);
        async move { service.reopen(REMOTE).await }
    });
    tokio::task::yield_now().await;
    assert!(service.is_reopening(REMOTE).unwrap());
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert!(!service.is_reopening(REMOTE).unwrap());
}

#[tokio::test(start_paused = true)]
async fn row_failure_is_set_on_report_and_cleared_once() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    let (service, _snapshot) = activated(&fake).await;
    let error = Error::RepositoryNotFound { path: PathBuf::from(ALPHA) };
    service.report_row_failure(ALPHA, RowFailureSource::Attention, &error);
    let snapshot = service.snapshot();
    let failure = snapshot.row_failure(ALPHA).expect("row failure");
    assert_eq!(failure.source, RowFailureSource::Attention);
    assert_eq!(failure.failure.code, error.code());
    assert!(snapshot.row_failure(BETA).is_none());
    assert!(service.clear_row_failure(ALPHA));
    assert!(service.snapshot().row_failure(ALPHA).is_none());
    assert!(!service.clear_row_failure(ALPHA));
}

#[tokio::test(start_paused = true)]
async fn row_failures_survive_refresh_only_for_listed_rows() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    let (service, _snapshot) = activated(&fake).await;
    for path in [ALPHA, BETA] {
        let error = Error::RepositoryNotFound { path: PathBuf::from(path) };
        service.report_row_failure(path, RowFailureSource::Open, &error);
    }
    fake.edit(|script| script.recent.retain(|recent| recent.path == ALPHA));
    service.refresh().await;
    let snapshot = settled(&service).await;
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(
        snapshot.row_failure(ALPHA).map(|failure| failure.source),
        Some(RowFailureSource::Open)
    );
    assert!(snapshot.row_failure(BETA).is_none());
}
