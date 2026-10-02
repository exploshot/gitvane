#![cfg(unix)]

use std::fs;
use std::path::Path;

use git2::{IndexAddOption, Repository, Signature};
use shared_errors::WorkerProcessWaitError;
use shared_errors::{Error, WorkerError};
use shared_types::remote_workers::WorkerOutcome;
use shared_types::{LocalCheckDefinition, LocalCheckStatus, LocalCheckVerdict};
use workspace_runtime::local_checks::{
    WorktreeDirectoryIdentity, classify_wait, finish_check, run_local_check_suite,
};

const PR_ID: &str = "fixture-pr";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const MESSAGE: &str = "fixture";
const FILE_NAME: &str = "tracked.txt";
const FILE_CONTENT: &str = "unchanged\n";
const WORKING_CONTENT: &str = "active checkout change\n";
const ADVISORY_OPERATION: &str = "agent_lease_advisory";
const NONZERO_EXIT: u8 = 7;
const OUTPUT_BURST_COUNT: usize = 100;
const OUTPUT_BURST_PAUSE: &str = "0.02";
const OUTPUT_TAIL: &str = "diagnostic-tail-marker";

#[test]
fn pinned_worktree_identity_rejects_same_path_directory_replacement() {
    let parent = tempfile::tempdir().expect("worktree parent");
    let worktree = parent.path().join("check");
    let replacement = parent.path().join("original");
    fs::create_dir(&worktree).expect("original worktree");
    let identity = WorktreeDirectoryIdentity::capture(&worktree).expect("pin worktree");
    assert!(identity.matches(&worktree));
    fs::rename(&worktree, &replacement).expect("move original worktree");
    fs::create_dir(&worktree).expect("replacement worktree");
    assert!(!identity.matches(&worktree));
}

struct Fixture {
    directory: tempfile::TempDir,
    head_oid: String,
    index_before: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let repository = Repository::init(directory.path()).expect("fixture repository");
        fs::write(directory.path().join(FILE_NAME), FILE_CONTENT).expect("fixture file");
        let mut index = repository.index().expect("fixture index");
        index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage fixture");
        index.write().expect("write index");
        let tree_oid = index.write_tree().expect("write tree");
        let tree = repository.find_tree(tree_oid).expect("find tree");
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        let head_oid = repository
            .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[])
            .expect("commit fixture")
            .to_string();
        let index_before = fs::read(repository.path().join("index")).expect("read index");
        fs::write(directory.path().join(FILE_NAME), WORKING_CONTENT).expect("working change");
        Self { directory, head_oid, index_before }
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn definition(&self, name: &str, script: &str, timeout_secs: u64) -> LocalCheckDefinition {
        LocalCheckDefinition {
            name: name.to_owned(),
            program: "sh".to_owned(),
            args: vec!["-c".to_owned(), script.to_owned()],
            timeout_secs,
        }
    }

    fn assert_untouched_and_cleaned(&self) {
        assert_eq!(
            fs::read_to_string(self.path().join(FILE_NAME)).expect("read tracked file"),
            WORKING_CONTENT
        );
        let repository = Repository::open(self.path()).expect("reopen fixture");
        assert_eq!(
            fs::read(repository.path().join("index")).expect("read index"),
            self.index_before
        );
        let worktrees = repository.worktrees().expect("list worktrees");
        assert_eq!(worktrees.len(), 0, "temporary worktree population");
        let references = repository
            .references()
            .expect("list references")
            .map(|reference| {
                reference.expect("reference").name().expect("reference name").to_owned()
            })
            .collect::<Vec<_>>();
        assert!(!references.is_empty(), "source reference population");
        let temporary_references = references
            .iter()
            .filter(|name| {
                name.starts_with("refs/heads/gitvane/") || name.starts_with("refs/gitvane/")
            })
            .collect::<Vec<_>>();
        assert_eq!(temporary_references.len(), 0, "temporary reference population");
    }
}

#[tokio::test]
async fn passing_and_failing_checks_produce_green_and_red_verdicts() {
    let fixture = Fixture::new();
    let path = fixture.path().to_str().expect("fixture path");
    let green = run_local_check_suite(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("test", "cat >/dev/null; cat tracked.txt", 10)],
    )
    .await
    .expect("green run");
    assert_eq!(green.checks.len(), 1, "green check population");
    assert_eq!(green.verdict, LocalCheckVerdict::Green);
    assert_eq!(green.checks[0].status, LocalCheckStatus::Passed);
    assert_eq!(green.checks[0].output_excerpt, FILE_CONTENT);

    let red = run_local_check_suite(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("lint", "cat >/dev/null; printf fail >&2; exit 7", 10)],
    )
    .await
    .expect("red run");
    assert_eq!(red.checks.len(), 1, "red check population");
    assert_eq!(red.checks[0].status, LocalCheckStatus::Failed { exit_code: 7 });
    assert_eq!(red.verdict, LocalCheckVerdict::Red { failed: vec!["lint".to_owned()] });
    fixture.assert_untouched_and_cleaned();
}

#[tokio::test]
async fn output_is_drained_while_a_check_process_runs() {
    let fixture = Fixture::new();
    let path = fixture.path().to_str().expect("fixture path");
    let script = format!(
        "i=0; while [ \"$i\" -lt {OUTPUT_BURST_COUNT} ]; do printf x; sleep {OUTPUT_BURST_PAUSE}; i=$((i+1)); done; printf {OUTPUT_TAIL}"
    );
    let run = run_local_check_suite(
        path,
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("output", script.as_str(), 10)],
    )
    .await
    .expect("output run");
    assert_eq!(run.checks.len(), 1, "output check population");
    assert!(run.checks[0].output_excerpt.contains(OUTPUT_TAIL));
    assert!(run.checks[0].output_excerpt.len() <= shared_types::MAX_LOCAL_CHECK_OUTPUT_BYTES);
}

#[tokio::test]
async fn prunable_missing_worktree_does_not_block_checks_in_the_repository() {
    let fixture = Fixture::new();
    let stale_parent = tempfile::tempdir().expect("stale worktree parent");
    let stale_path = stale_parent.path().join("linked");
    let repository = Repository::open(fixture.path()).expect("open fixture");
    repository.worktree("stale", &stale_path, None).expect("create linked worktree");
    fs::remove_dir_all(&stale_path).expect("remove linked worktree directory");
    let worktrees = git_engine::list_worktrees(fixture.path().to_str().expect("fixture path"))
        .expect("list worktrees");
    assert!(!worktrees.is_empty(), "worktree population");
    assert!(worktrees.iter().any(|worktree| worktree.prunable));

    let run = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("test", "cat tracked.txt", 10)],
    )
    .await
    .expect("healthy repository check remains runnable");

    assert_eq!(run.checks.len(), 1, "check population");
    assert_eq!(run.verdict, LocalCheckVerdict::Green);
    assert_eq!(run.checks[0].status, LocalCheckStatus::Passed);
}

#[tokio::test]
async fn sleeping_check_times_out_and_cleans_its_worktree() {
    let fixture = Fixture::new();
    let run = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        vec![fixture.definition("slow", "sleep 3", 1)],
    )
    .await
    .expect("timeout run");
    assert_eq!(run.checks.len(), 1, "timeout check population");
    assert_eq!(run.checks[0].status, LocalCheckStatus::TimedOut);
    assert_eq!(run.verdict, LocalCheckVerdict::Red { failed: vec!["slow".to_owned()] });
    fixture.assert_untouched_and_cleaned();
}

#[test]
fn completed_check_keeps_exit_status_when_advisory_release_fails() {
    let release_error = |outcome| {
        let error = WorkerProcessWaitError {
            outcome: Some(outcome),
            error: WorkerError::Operation(Error::Repo {
                operation: ADVISORY_OPERATION,
                path: None,
                detail: "release failed".to_owned(),
            }),
        };
        classify_wait(Err(error))
    };
    assert_eq!(release_error(WorkerOutcome::Exited { code: 0 }), LocalCheckStatus::Passed);
    assert_eq!(
        release_error(WorkerOutcome::Exited { code: NONZERO_EXIT }),
        LocalCheckStatus::Failed { exit_code: i32::from(NONZERO_EXIT) }
    );
}

#[test]
fn recorded_zero_exit_does_not_pass_after_worker_failure() {
    let failures = [
        WorkerError::StoppingFailed {
            cause: Box::new(WorkerError::Cancelled),
            completion: Box::new(WorkerError::JoinFailed),
        },
        WorkerError::JoinFailed,
        WorkerError::ReleaseFailed {
            cause: Box::new(WorkerError::JoinFailed),
            release: Box::new(WorkerError::Cancelled),
        },
    ];
    let expected = failures.len();
    assert!(expected > 0);
    let actual = failures
        .into_iter()
        .map(|error| {
            classify_wait(Err(WorkerProcessWaitError {
                outcome: Some(WorkerOutcome::Exited { code: 0 }),
                error,
            }))
        })
        .filter(|status| matches!(status, LocalCheckStatus::LaunchFailed { .. }))
        .count();
    assert_eq!(actual, expected);
}

#[test]
fn check_and_cleanup_failures_are_both_preserved() {
    let check =
        Error::Repo { operation: "run_local_check", path: None, detail: "check marker".to_owned() };
    let cleanup = Error::Worktree {
        operation: "remove_local_check_worktree",
        detail: "cleanup marker".to_owned(),
    };
    let error = finish_check(Err(check), Err(cleanup)).expect_err("both failures");
    match error {
        Error::LocalCheckCleanupFailed { check, cleanup } => {
            assert!(check.to_string().contains("check marker"));
            assert!(cleanup.to_string().contains("cleanup marker"));
        }
        other => panic!("wrong error: {other}"),
    }
}

#[tokio::test]
async fn empty_definitions_are_not_run_and_do_not_create_a_worktree() {
    let fixture = Fixture::new();
    let run = run_local_check_suite(
        fixture.path().to_str().expect("fixture path"),
        PR_ID,
        &fixture.head_oid,
        Vec::new(),
    )
    .await
    .expect("empty run");
    assert_eq!(run.checks.len(), 0, "empty check population");
    assert_eq!(run.verdict, LocalCheckVerdict::NotRun);
    fixture.assert_untouched_and_cleaned();
}
