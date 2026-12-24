use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{AgentRunError, Error};
use shared_types::RepositoryAgentChoice;
use shared_types::bisect::{BisectRequest, BisectVerdict};
use tokio::sync::watch;
use workspace_runtime::agent_runs::set_repository_choice;
use workspace_runtime::bisect_run::{
    self, BisectRunClassification, BisectRunStepResult, BisectRunStop,
};
use workspace_runtime::flow_execution::FlowProgress;
use workspace_runtime::local_checks::repository_check_guest;

const ENV: git_engine::GitEnvironmentPolicy = git_engine::GitEnvironmentPolicy::ScrubInherited;
const TRACKED_FILE: &str = "tracked";
const RUN_TIMEOUT_SECS: u64 = 10;

fn no_micro_vm() -> Result<Option<Arc<dyn agents::ContainedWorkerBackend>>, Error> {
    panic!("a host-only bisect run looked for a microVM");
}

fn host_guest(
    store: &Arc<store::SqlStore>,
    common: &std::path::Path,
) -> Arc<dyn workspace_runtime::local_checks::LocalCheckGuest> {
    set_repository_choice(store, common, RepositoryAgentChoice::OnThisComputer).expect("choice");
    repository_check_guest(store, common, no_micro_vm).expect("guest").expect("host guest")
}

#[tokio::test]
async fn the_exit_code_table_marks_or_stops_as_designed() {
    let scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let (_directory, repository) = git_fixtures::repository();
    let path = repository.workdir().expect("checkout").to_str().expect("utf8 path").to_owned();
    let common = repository.commondir().canonicalize().expect("common directory");
    let signature = git_fixtures::test_signature();
    let head = git_fixtures::commit_blob_tree(
        &repository,
        None,
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let guest = host_guest(&store, &common);

    let cases: &[(&str, BisectVerdict)] = &[
        ("exit 0", BisectVerdict::Good),
        ("exit 1", BisectVerdict::Bad),
        ("exit 124", BisectVerdict::Bad),
        ("exit 125", BisectVerdict::Skip),
    ];
    let mut checked = 0;
    for &(command, verdict) in cases {
        let outcome = bisect_run::step(
            guest.as_ref(),
            &path,
            &path,
            &head.to_string(),
            command,
            RUN_TIMEOUT_SECS,
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("step for {command:?} failed: {error}"));
        let BisectRunStepResult::Ran(ran) = outcome else {
            panic!("{command:?} must run, got {outcome:?}");
        };
        assert_eq!(ran.classification, BisectRunClassification::Mark(verdict), "{command}");
        checked += 1;
    }
    assert_eq!(checked, cases.len());

    for (command, exit_code) in [("exit 126", 126), ("exit 127", 127), ("exit 200", 200)] {
        let outcome = bisect_run::step(
            guest.as_ref(),
            &path,
            &path,
            &head.to_string(),
            command,
            RUN_TIMEOUT_SECS,
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("step for {command:?} failed: {error}"));
        let BisectRunStepResult::Ran(ran) = outcome else {
            panic!("{command:?} must stop cleanly, got {outcome:?}");
        };
        match (exit_code, ran.classification) {
            (
                126 | 127,
                BisectRunClassification::Stop(BisectRunStop::CommandNotRunnable {
                    exit_code: observed,
                }),
            ) => assert_eq!(observed, exit_code),
            (_, BisectRunClassification::Stop(BisectRunStop::ExitCode { exit_code: observed })) => {
                assert_eq!(observed, exit_code);
            }
            (_, other) => panic!("{command} classified as {other:?}"),
        }
    }

    let signalled = bisect_run::step(
        guest.as_ref(),
        &path,
        &path,
        &head.to_string(),
        "kill -9 $$",
        RUN_TIMEOUT_SECS,
        None,
    )
    .await
    .expect("signalled step");
    let BisectRunStepResult::Ran(ran) = signalled else {
        panic!("a signalled command must stop cleanly, got {signalled:?}");
    };
    assert_eq!(
        ran.classification,
        BisectRunClassification::Stop(BisectRunStop::Signal { signal: 9 })
    );

    let timed_out =
        bisect_run::step(guest.as_ref(), &path, &path, &head.to_string(), "sleep 5", 1, None)
            .await
            .expect("timed out step");
    let BisectRunStepResult::Ran(ran) = timed_out else {
        panic!("a slow command must stop cleanly, got {timed_out:?}");
    };
    assert_eq!(ran.classification, BisectRunClassification::Stop(BisectRunStop::TimedOut));
}

#[tokio::test]
async fn not_allowed_refuses_before_any_process_starts() {
    let scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let (_directory, repository) = git_fixtures::repository();
    let common = repository.commondir().canonicalize().expect("common directory");
    set_repository_choice(&store, &common, RepositoryAgentChoice::NotAllowed).expect("not allowed");

    let unreachable_guest = || -> Result<Option<Arc<dyn agents::ContainedWorkerBackend>>, Error> {
        panic!("a repository with no run method allowed started a backend lookup")
    };
    let error = repository_check_guest(&store, &common, unreachable_guest)
        .expect_err("not allowed refuses before any guest exists");
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::RunsNotAllowed { .. } }));
}

#[tokio::test]
async fn an_unconfirmed_foreign_commit_pauses_the_automatic_run() {
    let scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let (_directory, repository) = git_fixtures::repository();
    let path = repository.workdir().expect("checkout").to_str().expect("utf8 path").to_owned();
    let common = repository.commondir().canonicalize().expect("common directory");
    let signature = git_fixtures::test_signature();
    let published = git_fixtures::commit_blob_tree(
        &repository,
        None,
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let foreign = git_fixtures::commit_blob_tree(
        &repository,
        None,
        &[published],
        &[(TRACKED_FILE, "1")],
        "foreign",
        &signature,
    );
    repository.remote("origin", "https://example.invalid/repository.git").expect("remote");
    repository
        .reference("refs/remotes/origin/main", published, true, "fixture")
        .expect("own branch");
    repository.reference("refs/remotes/fork/main", foreign, true, "fixture").expect("fork branch");
    let guest = host_guest(&store, &common);

    let outcome = bisect_run::step(
        guest.as_ref(),
        &path,
        &path,
        &foreign.to_string(),
        "exit 0",
        RUN_TIMEOUT_SECS,
        None,
    )
    .await
    .expect("step pauses rather than fails");
    assert!(matches!(outcome, BisectRunStepResult::Paused), "{outcome:?}");
}

struct AlreadyCancelled {
    cancellation: watch::Receiver<bool>,
}

impl FlowProgress for AlreadyCancelled {
    fn cancelled<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let mut cancellation = self.cancellation.clone();
            loop {
                if *cancellation.borrow_and_update() {
                    return;
                }
                if cancellation.changed().await.is_err() {
                    return;
                }
            }
        })
    }

    fn persist<'a>(
        &'a self,
        _execution: &'a shared_types::flow::FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn cancel_and_a_time_limit_leave_the_bisect_unmarked() {
    let scratch = git_fixtures::init_repo("bisect-run-unmarked");
    let repo = &scratch.repo;
    let signature = git_fixtures::test_signature();
    let good =
        git_fixtures::commit_blob_tree(repo, None, &[], &[(TRACKED_FILE, "0")], "root", &signature);
    let bad = git_fixtures::commit_child_tree(
        repo,
        None,
        good,
        &[(TRACKED_FILE, "1")],
        "bad",
        &signature,
    );
    let repo_path = scratch.path();
    let request = BisectRequest {
        good: good.to_string(),
        bad: bad.to_string(),
        first_parent: false,
        paths: Vec::new(),
    };
    let state = git_engine::start_bisect(repo_path, &request, ENV).expect("start bisect");
    let current = state.current.clone().expect("first commit to test");
    let marks_before = state.marks.len();

    let store_scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(store_scratch.path()).expect("store"));
    let common = repo.commondir().canonicalize().expect("common directory");
    let guest = host_guest(&store, &common);

    let timed_out = bisect_run::step(
        guest.as_ref(),
        repo_path,
        &state.worktree_path,
        &current,
        "sleep 5",
        1,
        None,
    )
    .await
    .expect("timed out step");
    assert!(matches!(
        timed_out,
        BisectRunStepResult::Ran(ran)
            if ran.classification == BisectRunClassification::Stop(BisectRunStop::TimedOut)
    ));

    let (cancellation_tx, cancellation_rx) = watch::channel(false);
    cancellation_tx.send_replace(true);
    let progress = AlreadyCancelled { cancellation: cancellation_rx };
    let cancelled = bisect_run::step(
        guest.as_ref(),
        repo_path,
        &state.worktree_path,
        &current,
        "sleep 5",
        RUN_TIMEOUT_SECS,
        Some(&progress),
    )
    .await
    .expect("cancellation is confirmed, not a hard error");
    assert!(matches!(cancelled, BisectRunStepResult::Cancelled));

    let after = git_engine::read_bisect_states(repo_path, ENV, &|| Ok(())).expect("read state");
    let own = after
        .iter()
        .find(|candidate| candidate.worktree_path == state.worktree_path)
        .expect("own bisect is still open");
    assert_eq!(own.marks.len(), marks_before);
    assert_eq!(own.current.as_deref(), Some(current.as_str()));

    let options = git_engine::BisectStopOptions {
        force: true,
        confirm_without_backup: true,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    git_engine::stop_bisect(repo_path, &state.worktree_path, options, &mut staged, ENV)
        .expect("stop bisect");
    if let Some(staged) = staged {
        staged.delete().expect("delete worktree files");
    }
}
