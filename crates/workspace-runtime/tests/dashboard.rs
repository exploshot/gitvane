use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
};
use shared_types::{BranchRef, RefKind, RepositoryStatus, StatusEntry, WorkingTreeStatus};
use tokio::sync::{Notify, Semaphore};
use workspace_runtime::dashboard::{
    DashboardFuture, DashboardPolicy, DashboardService, DashboardSnapshot, DashboardSource,
    RefreshRequest, RetryPolicy, RowPhase, RowState, StaleCause, Tracking, UnavailableReason,
    summarize,
};
use workspace_runtime::dashboard_reopen::{
    ConnectFuture, ConsentRequirement, RemoteReopen, RemoteReopener, ReopenOutcome,
};
use workspace_runtime::operational_repository::{RepositoryGrantList, RepositoryGrantView};

const ALPHA: &str = "/work/alpha";
const BETA: &str = "/work/beta";
const REMOTE: &str = "ssh://builder.test/srv/remote";
const MAIN: &str = "main";
const ORIGIN_MAIN: &str = "origin/main";

#[derive(Clone)]
enum Reply<T> {
    Ok(T),
    Failed,
}

struct Script {
    recent: Vec<RecentRepositoryEntry>,
    grants: Vec<String>,
    present: HashSet<String>,
    status: HashMap<String, VecDeque<Reply<RepositoryStatus>>>,
    branches: HashMap<String, Reply<Vec<BranchRef>>>,
    held: Option<String>,
}

struct Fake {
    script: Mutex<Script>,
    gate: Semaphore,
    entered: Notify,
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
        jujutsu: false,
        lore: false,
        stale: false,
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
        upstream_gone: None,
        ahead: 2,
        behind: 1,
        conflicted: false,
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
                grants: paths.clone(),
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
        tokio::time::sleep(Duration::from_millis(10)).await;
        match self.next_status(&path) {
            Some(Reply::Ok(status)) => Ok(status),
            None => Err(Error::RepositoryNotFound { path: path.into() }),
            Some(Reply::Failed) => Err(error_for(&path, "failed")),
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
            Ok(RepositoryGrantList {
                grants: grants
                    .into_iter()
                    .map(|path| RepositoryGrantView {
                        identity: format!("identity:{path}"),
                        canonical_path: path,
                        granted_at_unix_seconds: 1,
                        active: true,
                        identity_changed: false,
                    })
                    .collect(),
                unreadable_count: 0,
            })
        })
    }

    fn invalidate_reads(&self) -> shared_errors::Result<()> {
        Ok(())
    }

    fn probe(&self, path: String) -> DashboardFuture<'_, bool> {
        self.probes.lock().unwrap().push(path.clone());
        let present = self.script.lock().unwrap().present.contains(&path);
        Box::pin(async move { Ok(present) })
    }

    fn status(&self, path: String) -> DashboardFuture<'_, RepositoryStatus> {
        Box::pin(self.read_status(path))
    }

    fn operations(&self, _path: String) -> DashboardFuture<'_, engine_git::InProgressOperations> {
        Box::pin(async move { Ok(engine_git::InProgressOperations::default()) })
    }

    fn branches(&self, path: String) -> DashboardFuture<'_, Vec<BranchRef>> {
        let reply = self.script.lock().unwrap().branches.get(&path).cloned();
        Box::pin(async move {
            match reply {
                Some(Reply::Ok(branches)) => Ok(branches),
                None => Err(Error::RepositoryNotFound { path: path.into() }),
                Some(Reply::Failed) => Err(error_for(&path, "branches failed")),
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
        script.grants = vec![ALPHA.to_owned()];
    });
    let (_service, snapshot) = activated(&fake).await;
    assert_eq!(snapshot.rows.len(), 2);
    assert_eq!(reason(&snapshot, BETA), &UnavailableReason::Missing);
    assert!(snapshot.row(BETA).unwrap().needs_regrant());
    assert_eq!(snapshot.row(ALPHA).unwrap().state.phase(), RowPhase::Ready);
    assert_eq!(fake.status_count(BETA), 0);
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
}

#[tokio::test(start_paused = true)]
async fn status_that_never_returns_stops_the_checking_state_within_the_row_deadline() {
    let fake = Fake::new(vec![entry(ALPHA), entry(BETA)]);
    fake.edit(|script| script.held = Some(ALPHA.to_owned()));
    let deadline = Duration::from_millis(50);
    let service = DashboardService::new(
        Arc::clone(&fake) as Arc<dyn DashboardSource>,
        DashboardPolicy { row_deadline: deadline, ..DashboardPolicy::STANDARD },
    );
    assert_eq!(service.activate().await, RefreshRequest::Started);
    let snapshot = tokio::time::timeout(deadline * 4, settled(&service)).await.unwrap();
    assert!(!snapshot.checking());
    assert_eq!(snapshot.rows.len(), 2);
    assert_eq!(snapshot.row(BETA).unwrap().state.phase(), RowPhase::Ready);
    assert_ne!(snapshot.row(ALPHA).unwrap().state.phase(), RowPhase::Ready);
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

struct Reopener {
    connect: fn() -> RemoteConnectError,
    opens: AtomicUsize,
}

impl RemoteReopener for Reopener {
    fn connect(&self, _path: String) -> ConnectFuture<'_> {
        Box::pin(async move { Err((self.connect)()) })
    }

    fn open(&self, _endpoint: String) -> DashboardFuture<'_, ()> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test(start_paused = true)]
async fn reopen_asks_for_consent_instead_of_failing() {
    let cases: [(fn() -> RemoteConnectError, ConsentRequirement); 2] = [
        (|| RemoteConnectError::ConsentMissing, ConsentRequirement::Missing),
        (|| RemoteConnectError::ConsentArtifactUnapproved, ConsentRequirement::ArtifactUnapproved),
    ];
    for (connect, requirement) in cases {
        let reopener = Arc::new(Reopener { connect, opens: AtomicUsize::new(0) });
        let service = RemoteReopen::new(
            Arc::clone(&reopener) as Arc<dyn RemoteReopener>,
            RetryPolicy::STANDARD,
        );
        assert_eq!(service.reopen(REMOTE).await, ReopenOutcome::ConsentRequired(requirement));
        assert_eq!(reopener.opens.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn an_open_repository_that_left_the_recents_keeps_its_row() {
    let fake = Fake::new(vec![entry(ALPHA)]);
    let (service, first) = activated(&fake).await;
    assert_eq!(first.rows.len(), 1);

    assert!(service.set_open(vec![BETA.to_owned()]));
    assert_eq!(service.refresh().await, RefreshRequest::Started);
    let opened = settled(&service).await;
    assert_eq!(opened.rows.len(), 2);
    assert!(opened.row(BETA).is_some());

    assert!(service.set_open(Vec::new()));
    assert_eq!(service.refresh().await, RefreshRequest::Started);
    assert!(settled(&service).await.row(BETA).is_none());
}
