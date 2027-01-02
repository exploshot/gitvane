use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use git_fixtures::git;
use shared_errors::{Error, HistoryIndexRetry, Result};
use shared_types::HistoryIndexStatus;
use shared_types::provider::ProviderKind;
use shared_types::repository_insights::OwnershipGaps;
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::history_index::{HistoryIndexService, HistoryOwner};
use workspace_runtime::history_reveal::{RevealOutcome, open_index, reveal_window};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{
    ReadAuthority, ReadOperation, ReadResult, ReadServices, execute_admitted_read, execute_read,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};

const COMMITS: usize = 12;
const INDEX_SETTLE: Duration = Duration::from_secs(300);
const SETTLE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);
const ABSENT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const OWNER_A: &str = "session-aaaaaaaaaaaa:incarnation-aaaaaaaa:grant-aaaaaaaaaaaaa";
const OWNER_A_PREFIX: &str = "session-aaaaaaaaaaaa:incarnation-aaaaaaaa:grant-aaaaaaaaaaaaaa";
const OWNER_B: &str = "session-bbbbbbbbbbbb:incarnation-bbbbbbbb:grant-bbbbbbbbbbbbb";
const HEAD_FILE: &str = "HEAD";
const HOTSPOT_ANALYSIS_CHECKPOINT: usize = 1;

#[tokio::test]
async fn history_index_refuses_a_repository_that_no_longer_opens() {
    let fixture = Fixture::build();
    let admission = fixture.admission();
    let authority = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        admission,
        HistoryOwner::in_process(),
    )
    .unwrap();
    std::fs::remove_file(fixture.path.join(".git").join(HEAD_FILE)).unwrap();
    let result = fixture.history().start_admitted_history(
        fixture.path.to_str().unwrap().to_owned(),
        None,
        authority.clone(),
        false,
    );
    assert!(matches!(result, Err(Error::RepositoryPathUnavailable { .. })));
    std::fs::remove_dir_all(fixture.path.join(".git")).expect("remove Git metadata");
    let result = fixture
        .history()
        .current_ownership_gaps(
            fixture.path.to_str().expect("UTF-8 repository path"),
            &authority,
            0,
            Some(ProviderKind::GitHub),
            &|| Ok(()),
        )
        .expect("typed ownership result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
}

fn revision_shas(path: &Path) -> BTreeSet<String> {
    let output = git_fixtures::git_command(path).args(["rev-list", "HEAD"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let shas: BTreeSet<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(shas.len(), COMMITS, "the fixture must contain exactly {COMMITS} commits");
    shas
}

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    services: ReadServices,
    events: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn build() -> Self {
        Self::assemble(|path| {
            for index in 0..COMMITS {
                git(path, &["commit", "--allow-empty", "-m", &format!("commit {index}")]);
            }
        })
    }

    fn assemble(populate: impl FnOnce(&Path)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        git(&path, &["init", "-b", "main"]);
        git(&path, &["config", "user.name", "Indexed fixture"]);
        git(&path, &["config", "user.email", "indexed@example.test"]);
        populate(&path);
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&path).unwrap(),
                &path,
                GrantSource::UserDialog,
            )
            .unwrap();
        let scheduler = GitScheduler::new(Default::default()).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let db = Arc::new(store::open_in_memory().unwrap());
        let history = Arc::new(HistoryIndexService::new(
            db,
            Arc::clone(&scope),
            scheduler.clone(),
            tokio::runtime::Handle::current(),
            Arc::new(move |progress: workspace_runtime::history_index::IndexProgress| {
                sink.lock().unwrap().push(progress.snapshot);
                Ok(())
            }),
        ));
        let services = ReadServices {
            remote_credentials: None,
            graph_cache: None,
            graph_pages: None,
            history_index: Some(history),
            review_store: None,
            code_index: None,
            history_hits: None,
            lore_servers: None,
        };
        Self { _root: root, path, scope, scheduler, services, events }
    }

    async fn read(&self, operation: ReadOperation) -> Result<ReadResult> {
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.services.clone(),
            self.path.clone(),
            operation,
            None,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    }

    fn admission(&self) -> Arc<RepositoryAdmission> {
        Arc::new(self.scope.admit(&self.path).unwrap())
    }

    async fn owned_read(&self, owner: &str, operation: ReadOperation) -> Result<ReadResult> {
        execute_admitted_read(
            ReadAuthority::new(
                Arc::clone(&self.scope),
                self.admission(),
                HistoryOwner::new(owner.to_owned()).unwrap(),
            ),
            &self.scheduler,
            self.services.clone(),
            operation,
            None,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
            || Ok(()),
        )
        .await
    }

    fn history(&self) -> Arc<HistoryIndexService> {
        Arc::clone(self.services.history_index.as_ref().unwrap())
    }
}

#[tokio::test]
async fn indexed_status_keeps_refs_on_the_row_snapshot_after_an_external_commit() {
    let fixture = Fixture::build();
    let old = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert_eq!(old.refs.len(), 1);
    assert!(old.refs[0].is_head);
    let old_head = old.refs[0].target_sha.clone();
    let complete = local_completed(&fixture, &old.snapshot).await;
    assert_eq!(complete.indexed_count, COMMITS as u64);
    git(&fixture.path, &["commit", "--allow-empty", "-m", "external"]);
    let progress = fixture
        .read(ReadOperation::CommitIndexProgress { snapshot: old.snapshot.clone() })
        .await
        .unwrap()
        .into_commit_index_progress()
        .unwrap();
    assert_eq!(progress.refs.len(), 1);
    assert_eq!(progress.refs[0].target_sha, old_head);
    let new = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert_eq!(new.refs.len(), 1);
    assert_ne!(new.refs[0].target_sha, old_head);
    assert!(new.refs[0].is_head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_hotspots_discard_analysis_when_snapshot_changes_during_read() {
    let fixture = Fixture::build();
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("started index")
        .into_commit_index_status()
        .expect("index status");
    local_completed(&fixture, &started.snapshot).await;
    let admission = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        fixture.admission(),
        HistoryOwner::in_process(),
    )
    .expect("history admission");
    let history = fixture.history();
    let calls = AtomicUsize::new(0);
    let replaced = AtomicBool::new(false);
    let checkpoint = || {
        if calls.fetch_add(1, Ordering::AcqRel) == HOTSPOT_ANALYSIS_CHECKPOINT {
            git(&fixture.path, &["commit", "--allow-empty", "-m", "replacement"]);
            let replacement = history.start_admitted_history(
                fixture.path.to_str().expect("repository path").to_owned(),
                None,
                admission.clone(),
                false,
            )?;
            assert_ne!(replacement.snapshot, started.snapshot);
            replaced.store(true, Ordering::Release);
        }
        Ok(())
    };
    let result = history
        .file_hotspots(&admission, &started.snapshot, 0, &checkpoint)
        .expect("hotspot read state");
    assert!(replaced.load(Ordering::Acquire));
    assert_eq!(result, FileHotspots::SnapshotReplaced);
}

async fn local_completed(fixture: &Fixture, snapshot: &str) -> HistoryIndexStatus {
    let deadline = Instant::now() + INDEX_SETTLE;
    loop {
        let status = fixture
            .read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await
            .unwrap()
            .into_commit_index_progress()
            .unwrap();
        if status.is_complete {
            return status;
        }
        assert!(Instant::now() < deadline, "the index worker never completed");
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pin_change_relayouts_before_serving_any_chunk() {
    let fixture = Fixture::build();
    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .expect("start")
        .into_commit_index_status()
        .expect("status");
    let completed = local_completed(&fixture, &started.snapshot).await;
    assert_eq!(completed.indexed_count, COMMITS as u64);
    let initial = fixture
        .read(ReadOperation::CommitRange {
            snapshot: started.snapshot.clone(),
            start: 0,
            count: COMMITS as u32,
            pinned_sha: None,
        })
        .await
        .expect("unpinned range")
        .into_commit_range()
        .expect("range");
    assert_eq!(initial.nodes.len(), COMMITS);
    let output = git_fixtures::git_command(&fixture.path)
        .args(["rev-parse", "HEAD~5"])
        .output()
        .expect("pin query");
    assert!(output.status.success());
    let pin = String::from_utf8(output.stdout).expect("pin text").trim().to_owned();
    assert_eq!(pin.len(), 40);
    let operation = |start, count| ReadOperation::CommitRange {
        snapshot: started.snapshot.clone(),
        start,
        count,
        pinned_sha: Some(pin.clone()),
    };
    let requested = fixture
        .read(operation(0, 6))
        .await
        .expect("pending is a range result")
        .into_commit_range()
        .expect("pending range");
    assert!(requested.layout_pending || requested.layout.len() == 6);
    let deadline = Instant::now() + SETTLE;
    let first = loop {
        let range = fixture
            .read(operation(0, 6))
            .await
            .expect("pinned range")
            .into_commit_range()
            .expect("first pinned chunk");
        if range.layout.len() == 6 {
            break range;
        }
        assert!(range.layout_pending);
        assert!(Instant::now() < deadline, "pinned layout never completed");
        tokio::time::sleep(POLL).await;
    };
    let second = fixture
        .read(operation(6, 6))
        .await
        .expect("second pinned chunk")
        .into_commit_range()
        .expect("range");
    assert_eq!(first.layout.len() + second.layout.len(), COMMITS);
    let expected = engine_shared::layout_commits(&initial.nodes, Some(&pin));
    assert_eq!(expected.len(), COMMITS);
    assert_eq!(first.layout.into_iter().chain(second.layout).collect::<Vec<_>>(), expected);
}

async fn owned_completed(fixture: &Fixture, owner: &str, snapshot: &str) -> HistoryIndexStatus {
    let deadline = Instant::now() + SETTLE;
    loop {
        let status = fixture
            .owned_read(owner, ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
            .await
            .unwrap()
            .into_commit_index_progress()
            .unwrap();
        if status.is_complete {
            return status;
        }
        assert!(Instant::now() < deadline, "the owned index worker never completed");
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn indexed_operations_and_file_history_execute_against_a_real_repository() {
    let fixture = Fixture::build();
    let file = "inspected.txt";
    std::fs::write(fixture.path.join(file), "indexed\n").unwrap();
    git(&fixture.path, &["add", file]);
    git(&fixture.path, &["commit", "--amend", "--no-edit"]);
    let expected = revision_shas(&fixture.path);

    let started = fixture
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    assert!(!started.snapshot.is_empty(), "a real snapshot token must be captured");
    let snapshot = started.snapshot.clone();

    let complete = local_completed(&fixture, &snapshot).await;
    assert_eq!(complete.snapshot, snapshot);
    assert_eq!(complete.indexed_count, COMMITS as u64);
    assert_eq!(complete.total_count, Some(COMMITS as u64));

    let admission = workspace_runtime::history_index::HistoryAdmission::new(
        Arc::clone(&fixture.scope),
        fixture.admission(),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let order = fixture.history().completed_commit_order(&admission).unwrap().unwrap();
    assert_eq!(order.len(), complete.indexed_count as usize);
    let history = fixture
        .read(ReadOperation::FileHistory { path: file.to_owned(), revision: None })
        .await
        .unwrap()
        .into_file_history()
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].sha, order[0]);

    let range = fixture
        .read(ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 0,
            count: COMMITS as u32,
            pinned_sha: None,
        })
        .await
        .unwrap()
        .into_commit_range()
        .unwrap();
    assert_eq!(range.nodes.len(), COMMITS, "the whole indexed extent must be readable");
    assert_eq!(range.start, 0);
    assert_eq!(range.indexed_count, COMMITS as u64);
    assert!(range.is_complete);
    let observed: BTreeSet<String> = range.nodes.iter().map(|node| node.sha.clone()).collect();
    assert_eq!(observed.len(), COMMITS, "indexed rows must not repeat a commit");
    assert_eq!(observed, expected);

    let first = fixture
        .read(ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 0,
            count: 1,
            pinned_sha: None,
        })
        .await
        .unwrap()
        .into_commit_range()
        .unwrap();
    let second = fixture
        .read(ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 1,
            count: 1,
            pinned_sha: None,
        })
        .await
        .unwrap()
        .into_commit_range()
        .unwrap();
    assert_eq!(first.nodes.len(), 1);
    assert_eq!(second.nodes.len(), 1);
    assert_eq!(first.layout.len(), first.nodes.len());
    assert_eq!(second.layout.len(), second.nodes.len());
    assert_eq!(first.layout[0], range.layout[0]);
    assert_eq!(second.layout[0], range.layout[1]);
    assert_eq!(first.layout[0].edges.len(), 1);
    assert_eq!(first.layout[0].edges[0].parent_sha, second.nodes[0].sha);
    assert_eq!(first.layout[0].edges[0].parent_row, second.layout[0].row);
    assert_eq!(first.layout[0].edges[0].parent_lane, second.layout[0].lane);
    assert_eq!(second.layout[0].row, 1);

    let mut positions = Vec::new();
    for (ordinal, node) in range.nodes.iter().enumerate() {
        let position = fixture
            .read(ReadOperation::CommitPosition {
                snapshot: snapshot.clone(),
                sha: node.sha.clone(),
            })
            .await
            .unwrap()
            .into_commit_position()
            .unwrap();
        positions.push((position, Some(ordinal as u64)));
    }
    assert_eq!(positions.len(), COMMITS);
    assert!(
        positions.iter().all(|(actual, expected)| actual == expected),
        "each indexed ordinal must resolve its own commit: {positions:?}"
    );

    let absent = fixture
        .read(ReadOperation::CommitPosition {
            snapshot: snapshot.clone(),
            sha: ABSENT_SHA.to_owned(),
        })
        .await
        .unwrap()
        .into_commit_position()
        .unwrap();
    assert_eq!(absent, None);

    let events = fixture.events.lock().unwrap().clone();
    assert!(!events.is_empty(), "ingestion must publish real progress");
    assert!(events.iter().all(|token| *token == snapshot));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_session_owner_cannot_reach_another_owners_indexed_worker() {
    let fixture = Fixture::build();
    let started = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    let snapshot = started.snapshot.clone();
    assert!(!snapshot.is_empty());

    let owner_progress = fixture
        .owned_read(OWNER_A, ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() })
        .await
        .unwrap()
        .into_commit_index_progress()
        .unwrap();
    assert_eq!(owner_progress.snapshot, snapshot, "the owning session must keep reading its index");

    let borrowed = [
        ReadOperation::CommitIndexProgress { snapshot: snapshot.clone() },
        ReadOperation::CommitRange {
            snapshot: snapshot.clone(),
            start: 0,
            count: 1,
            pinned_sha: None,
        },
        ReadOperation::CommitPosition { snapshot: snapshot.clone(), sha: ABSENT_SHA.to_owned() },
    ];
    let mut foreign = Vec::new();
    for operation in borrowed {
        foreign.push(fixture.owned_read(OWNER_B, operation).await);
    }
    assert_eq!(foreign.len(), 3, "every borrowed-snapshot operation must be attempted");
    assert!(
        foreign.iter().all(Result::is_err),
        "a copied snapshot token must not read another owner's index"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_indexed_requests_are_refused_before_repository_admission() {
    let fixture = Fixture::build();
    let ungranted = tempfile::tempdir().unwrap();
    let ungranted_path = ungranted.path().canonicalize().unwrap();
    git(&ungranted_path, &["init", "-b", "main"]);

    let malformed = vec![
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 0,
            pinned_sha: None,
        },
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 5001,
            pinned_sha: None,
        },
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: u64::MAX,
            count: 1,
            pinned_sha: None,
        },
        ReadOperation::CommitIndexProgress { snapshot: String::new() },
        ReadOperation::CommitPosition {
            snapshot: "snapshot".to_owned(),
            sha: "not-a-sha".to_owned(),
        },
    ];
    let mut refusals = Vec::new();
    for operation in malformed {
        refusals.push(
            execute_read(
                Arc::clone(&fixture.scope),
                &fixture.scheduler,
                fixture.services.clone(),
                ungranted_path.clone(),
                operation,
                None,
                engine_git::GitEnvironmentPolicy::ScrubInherited,
            )
            .await,
        );
    }
    assert_eq!(refusals.len(), 5, "every malformed request must be attempted");
    assert!(
        refusals.iter().all(|outcome| matches!(outcome, Err(Error::Validation { .. }))),
        "wire validation must precede admission: {refusals:?}"
    );

    let admitted = execute_read(
        Arc::clone(&fixture.scope),
        &fixture.scheduler,
        fixture.services.clone(),
        ungranted_path,
        ReadOperation::CommitRange {
            snapshot: "snapshot".to_owned(),
            start: 0,
            count: 1,
            pinned_sha: None,
        },
        None,
        engine_git::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(
        matches!(admitted, Err(Error::RepositoryNotInSession { .. })),
        "a well formed request on an ungranted repository must reach the grant refusal"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_a_grant_does_not_stop_an_owner_with_a_prefix_collision() {
    let fixture = Fixture::build();
    let first = fixture
        .owned_read(
            OWNER_A,
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
        )
        .await
        .unwrap()
        .into_commit_index_status()
        .unwrap();
    owned_completed(&fixture, OWNER_A, &first.snapshot).await;
    let deadline = Instant::now() + SETTLE;
    let second = loop {
        match fixture
            .owned_read(
                OWNER_A_PREFIX,
                ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
            )
            .await
        {
            Ok(result) => break result.into_commit_index_status().unwrap(),
            Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy }) => {
                assert!(
                    Instant::now() < deadline,
                    "the first index worker never released capacity"
                );
                tokio::time::sleep(POLL).await;
            }
            Err(error) => panic!("unexpected index error: {error}"),
        }
    };
    owned_completed(&fixture, OWNER_A_PREFIX, &second.snapshot).await;

    let history = fixture.history();
    tokio::task::spawn_blocking(move || history.stop_owner_scope(OWNER_A)).await.unwrap().unwrap();

    let progress = fixture
        .owned_read(
            OWNER_A_PREFIX,
            ReadOperation::CommitIndexProgress { snapshot: second.snapshot },
        )
        .await;
    assert!(progress.is_ok(), "the prefix-colliding owner keeps its snapshot");
}

#[tokio::test]
async fn revealing_an_absent_commit_over_a_complete_index_is_revision_not_found() {
    let fixture = Fixture::build();
    let read = |operation| fixture.read(operation);
    let snapshot = open_index(&read, None).await.unwrap();
    local_completed(&fixture, &snapshot).await;
    let outcome = reveal_window(&read, &None, Some(&snapshot), ABSENT_SHA, None, None).await;
    assert!(matches!(outcome, Err(Error::RevisionNotFound { .. })));
}

#[tokio::test]
async fn revealing_an_indexed_commit_takes_one_read_of_one_window() {
    let fixture = Fixture::build();
    let reads = AtomicUsize::new(0);
    let read = |operation| {
        reads.fetch_add(1, Ordering::Relaxed);
        fixture.read(operation)
    };
    let snapshot = open_index(&read, None).await.unwrap();
    local_completed(&fixture, &snapshot).await;
    reads.store(0, Ordering::Relaxed);
    let head = revision_at(&fixture.path, "HEAD");
    let (sha, outcome) =
        reveal_window(&read, &None, Some(&snapshot), &head, None, None).await.unwrap();
    assert_eq!(sha, head);
    assert!(matches!(outcome, RevealOutcome::Window(range) if range.nodes.len() == COMMITS));
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}

fn revision_at(path: &Path, revision: &str) -> String {
    let output = git_fixtures::git_command(path).args(["rev-parse", revision]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn revealing_an_annotated_tag_object_id_finds_its_indexed_commit() {
    let fixture = Fixture::build();
    let read = |operation| fixture.read(operation);
    let snapshot = open_index(&read, None).await.unwrap();
    let completed = local_completed(&fixture, &snapshot).await;
    assert_eq!(completed.indexed_count, COMMITS as u64);
    git(&fixture.path, &["tag", "-a", "reveal-tag", "-m", "annotation"]);
    let tag = revision_at(&fixture.path, "reveal-tag");
    let commit = revision_at(&fixture.path, "HEAD");
    assert_ne!(tag, commit);
    let result = read(ReadOperation::RevealCommit { snapshot, revision: tag })
        .await
        .unwrap()
        .into_reveal_commit()
        .unwrap();
    assert_eq!(result.sha, commit);
    let nodes = result.range.expect("indexed window").nodes;
    assert!(!nodes.is_empty());
    assert!(nodes.iter().any(|node| node.sha == commit));
}
