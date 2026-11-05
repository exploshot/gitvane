use super::{Cli, DEADLINE, POLL, REPLY_FAILURE, Running, commands, gv_remote, setup, spawn};
use clap::Parser;
use git2::{Oid, Repository, RepositoryState, WorktreeAddOptions, build::CheckoutBuilder};
use serde_json::Value;
use shared_errors::ErrorClass;
use shared_types::{MergeRecoveryState, MergeRecoveryToken};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

const CONFLICT_FILE: &str = "conflict.txt";
const UNRELATED_FILE: &str = "unrelated.txt";
const UNTRACKED_FILE: &str = "notes.txt";
const BASE: &str = "base\n";
const OURS: &str = "lane\n";
const THEIRS: &str = "incoming\n";
const USER_EDIT: &str = "keep my local edits\n";
const USER_NOTE: &str = "keep my notes\n";
const INCOMING: &str = "incoming";
const INCOMING_REF: &str = "refs/heads/incoming";
const LANE: &str = "lane";
const LANE_REF: &str = "refs/heads/lane";
const GRANT: &str = "Fixture repository";
const FILE_MODE: i32 = 0o100644;
const CONFIG_VERSION: u32 = 1;
const MIN_PENDING_CONFLICTS: usize = 1;
const MIN_SNAPSHOT_BYTES: usize = 1;
const MIN_MERGE_PARENTS: usize = 2;
const MERGE_CONFLICT_CODE: &str = "merge_conflict";
const MERGE_CONFLICT_CLASS: &str = "conflict";

struct MergeFixture {
    root: tempfile::TempDir,
    path: PathBuf,
    ours: Oid,
    theirs: Oid,
}

impl MergeFixture {
    fn new() -> Self {
        let root = setup();
        let repository = Repository::open(root.path().join("repository")).unwrap();
        let initial = repository.head().unwrap().peel_to_commit().unwrap().id();
        let base = commit(&repository, "HEAD", initial, BASE, true);
        let ours = commit(&repository, "HEAD", base, OURS, false);
        let theirs = commit(&repository, INCOMING_REF, base, THEIRS, false);
        repository.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
        let path = root.path().canonicalize().unwrap().join(LANE);
        let target = repository.find_commit(ours).unwrap();
        let branch = repository.branch(LANE, &target, false).unwrap();
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repository.worktree(LANE, &path, Some(&options)).unwrap();
        let config = serde_json::json!({
            "version": CONFIG_VERSION,
            "repositories": [{"label": GRANT, "path": path}]
        });
        std::fs::write(root.path().join("config.json"), serde_json::to_vec(&config).unwrap())
            .unwrap();
        Self { root, path, ours, theirs }
    }

    async fn start_merge(&self) -> MergeRecoveryToken {
        let started = gv_remote(self.root.path(), &["merge", "start", INCOMING]).await;
        assert_eq!(started["status"], REPLY_FAILURE, "{started}");
        assert_eq!(started["code"], MERGE_CONFLICT_CODE, "{started}");
        assert_eq!(started["class"], MERGE_CONFLICT_CLASS, "{started}");
        let state = self.state().await;
        let MergeRecoveryState::Conflicted { session, pending_conflicts } = state else {
            panic!("conflicted merge recovery expected")
        };
        assert!(pending_conflicts.len() >= MIN_PENDING_CONFLICTS);
        assert_eq!(pending_conflicts, [CONFLICT_FILE]);
        assert_eq!(session.worktree_path, self.path.to_str().unwrap());
        assert_eq!(session.head_ref.as_deref(), Some(LANE_REF));
        assert_eq!(session.head_oid, self.ours.to_string());
        assert_eq!(session.merge_head_oid, self.theirs.to_string());
        session
    }

    async fn state(&self) -> MergeRecoveryState {
        let reply = gv_remote(self.root.path(), &["merge", "status"]).await;
        assert_eq!(reply["command"], "merge.status");
        assert_eq!(reply["result"]["operation"], "mergeRecovery");
        serde_json::from_value(reply["result"]["data"].clone()).unwrap()
    }

    fn repository(&self) -> Repository {
        Repository::open(&self.path).unwrap()
    }
}

fn commit(repository: &Repository, reference: &str, parent: Oid, body: &str, seed: bool) -> Oid {
    let parent = repository.find_commit(parent).unwrap();
    let parent_tree = parent.tree().unwrap();
    let mut tree = repository.treebuilder(Some(&parent_tree)).unwrap();
    tree.insert(CONFLICT_FILE, repository.blob(body.as_bytes()).unwrap(), FILE_MODE).unwrap();
    if seed {
        tree.insert(UNRELATED_FILE, repository.blob(BASE.as_bytes()).unwrap(), FILE_MODE).unwrap();
    }
    let tree = repository.find_tree(tree.write().unwrap()).unwrap();
    let signature = repository.signature().unwrap();
    repository.commit(Some(reference), &signature, &signature, body, &tree, &[&parent]).unwrap()
}

async fn start_daemon(root: &Path) -> Running {
    let mut daemon = spawn(root);
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    daemon
}

async fn stop_daemon(daemon: &mut Running) {
    let pid = rustix::process::Pid::from_raw(daemon.0.id() as i32).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    let status = tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(status.success());
}

async fn stale_failure(fixture: &MergeFixture, operation: &str, session: &str) {
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        fixture.root.path().to_str().unwrap(),
        "--grant",
        GRANT,
        "--json",
        "merge",
        operation,
        "--session-json",
        session,
    ])
    .unwrap();
    let failure = Box::pin(commands::run(cli.command, &cli.global)).await.unwrap_err();
    assert_eq!(failure.code(), "merge_recovery_refused");
    assert_eq!(failure.class(), ErrorClass::Refused);
    assert!(failure.message().contains("interrupted merge changed"));
}

fn session_json(session: &MergeRecoveryToken) -> String {
    serde_json::to_string(session).unwrap()
}

fn assert_outcome(reply: &Value, command: &str, operation: &str, state: &str) {
    assert_eq!(reply["command"], command);
    assert_eq!(reply["result"]["operation"], operation);
    assert_eq!(reply["result"]["data"]["status"], state);
}

#[tokio::test]
async fn conflicted_lane_merge_survives_daemon_restart_and_resumes_with_its_session() {
    let fixture = MergeFixture::new();
    let mut daemon = start_daemon(fixture.root.path()).await;
    let session = fixture.start_merge().await;
    stop_daemon(&mut daemon).await;
    daemon = start_daemon(fixture.root.path()).await;
    let restarted = fixture.state().await;
    assert_eq!(restarted.session(), Some(&session));
    let resolved =
        gv_remote(fixture.root.path(), &["conflicts", "resolve", CONFLICT_FILE, "--ours"]).await;
    assert_eq!(resolved["status"], "success");
    assert_eq!(fixture.state().await, MergeRecoveryState::Ready { session: session.clone() });
    let resumed = gv_remote(
        fixture.root.path(),
        &["merge", "resume", "--session-json", &session_json(&session)],
    )
    .await;
    assert_outcome(&resumed, "merge.continue", "continueMerge", "merged");
    let repository = fixture.repository();
    let merged = repository.head().unwrap().peel_to_commit().unwrap();
    assert!(merged.parent_count() >= MIN_MERGE_PARENTS);
    assert_eq!(merged.parent_count(), 2);
    assert_eq!(merged.parent_id(0).unwrap(), fixture.ours);
    assert_eq!(merged.parent_id(1).unwrap(), fixture.theirs);
    assert_eq!(repository.state(), RepositoryState::Clean);
    assert_eq!(fixture.state().await, MergeRecoveryState::Idle);
    stop_daemon(&mut daemon).await;
}

#[tokio::test]
async fn aborting_lane_merge_after_daemon_restart_preserves_unrelated_user_changes() {
    let fixture = MergeFixture::new();
    std::fs::write(fixture.path.join(UNRELATED_FILE), USER_EDIT).unwrap();
    let before_index = fixture.repository().index().unwrap().write_tree().unwrap();
    let mut daemon = start_daemon(fixture.root.path()).await;
    let session = fixture.start_merge().await;
    std::fs::write(fixture.path.join(UNTRACKED_FILE), USER_NOTE).unwrap();
    stop_daemon(&mut daemon).await;
    daemon = start_daemon(fixture.root.path()).await;
    assert_eq!(fixture.state().await.session(), Some(&session));
    let aborted = gv_remote(
        fixture.root.path(),
        &["merge", "abort", "--session-json", &session_json(&session)],
    )
    .await;
    assert_outcome(&aborted, "merge.abort", "abortMerge", "aborted");
    let repository = fixture.repository();
    assert_eq!(repository.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(repository.index().unwrap().write_tree().unwrap(), before_index);
    assert_eq!(std::fs::read_to_string(fixture.path.join(CONFLICT_FILE)).unwrap(), OURS);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNRELATED_FILE)).unwrap(), USER_EDIT);
    assert_eq!(std::fs::read_to_string(fixture.path.join(UNTRACKED_FILE)).unwrap(), USER_NOTE);
    assert_eq!(repository.state(), RepositoryState::Clean);
    assert_eq!(fixture.state().await, MergeRecoveryState::Idle);
    stop_daemon(&mut daemon).await;
}

#[tokio::test]
async fn stale_remote_session_cannot_resume_or_abort_a_replacement_lane_merge() {
    let fixture = MergeFixture::new();
    let mut daemon = start_daemon(fixture.root.path()).await;
    let previous = fixture.start_merge().await;
    let aborted = gv_remote(
        fixture.root.path(),
        &["merge", "abort", "--session-json", &session_json(&previous)],
    )
    .await;
    assert_outcome(&aborted, "merge.abort", "abortMerge", "aborted");
    let current = fixture.start_merge().await;
    assert_ne!(current, previous);
    assert_eq!(current.head_oid, previous.head_oid);
    assert_eq!(current.merge_head_oid, previous.merge_head_oid);
    let repository = fixture.repository();
    let index_before = std::fs::read(repository.path().join("index")).unwrap();
    let worktree_before = std::fs::read(fixture.path.join(CONFLICT_FILE)).unwrap();
    assert!(index_before.len() >= MIN_SNAPSHOT_BYTES);
    assert!(worktree_before.len() >= MIN_SNAPSHOT_BYTES);
    stale_failure(&fixture, "resume", &session_json(&previous)).await;
    stale_failure(&fixture, "abort", &session_json(&previous)).await;
    assert_eq!(std::fs::read(repository.path().join("index")).unwrap(), index_before);
    assert_eq!(std::fs::read(fixture.path.join(CONFLICT_FILE)).unwrap(), worktree_before);
    assert_eq!(repository.head().unwrap().target(), Some(fixture.ours));
    assert_eq!(repository.state(), RepositoryState::Merge);
    assert_eq!(fixture.state().await.session(), Some(&current));
    stop_daemon(&mut daemon).await;
}
