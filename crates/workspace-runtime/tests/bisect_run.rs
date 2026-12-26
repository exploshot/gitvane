use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use shared_errors::{AgentRunError, Error};
use shared_types::RepositoryAgentChoice;
use shared_types::bisect::{BisectPhase, BisectRequest, BisectVerdict};
use tokio::sync::watch;
use workspace_runtime::agent_runs::set_repository_choice;
use workspace_runtime::bisect_run::{
    self, BisectRunCancellation, BisectRunClassification, BisectRunEnd, BisectRunOutcome,
    BisectRunProgress, BisectRunSetup, BisectRunStepResult, BisectRunStop,
};
use workspace_runtime::flow_execution::FlowProgress;
use workspace_runtime::local_checks::repository_check_guest;

#[derive(Default)]
struct RecordingProgress {
    started: AtomicUsize,
    finished: AtomicUsize,
}

impl BisectRunProgress for RecordingProgress {
    fn step_started(&self, _commit_oid: &str, _steps_left: Option<u32>) -> Result<(), Error> {
        self.started.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn step_finished(&self, _outcome: &BisectRunOutcome) -> Result<(), Error> {
        self.finished.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

const ENV: git_engine::GitEnvironmentPolicy = git_engine::GitEnvironmentPolicy::ScrubInherited;
const TRACKED_FILE: &str = "tracked";
const RUN_TIMEOUT_SECS: u64 = 10;

#[tokio::test]
async fn an_ending_app_stops_the_test_command_and_waits_for_it() {
    let scratch = git_fixtures::init_repo("bisect-run-ending");
    let repo = &scratch.repo;
    let signature = git_fixtures::test_signature();
    let good = git_fixtures::commit_blob_tree(
        repo,
        Some("HEAD"),
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let bad = git_fixtures::commit_child_tree(
        repo,
        Some("HEAD"),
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
    let store_scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(store_scratch.path()).expect("store"));
    let common = repo.commondir().canonicalize().expect("common directory");
    let guest = host_guest(&store, &common);
    let started = store_scratch.path().join("started");
    let survived = store_scratch.path().join("survived");
    let command =
        format!("(sleep 3; touch '{}') & touch '{}'; wait", survived.display(), started.display());
    let (ending, watching) = watch::channel(false);
    let (_cancel, cancellation) = BisectRunCancellation::channel_until(watching);

    let step = bisect_run::step(
        guest.as_ref(),
        repo_path,
        &state.worktree_path,
        &current,
        &command,
        RUN_TIMEOUT_SECS,
        Some(cancellation),
    );
    let quit = async {
        while !started.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        ending.send_replace(true);
        ending.closed().await;
    };
    let (outcome, ()) = tokio::join!(step, quit);

    assert!(matches!(outcome.expect("confirmed stop"), BisectRunStepResult::Cancelled));
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    assert!(!survived.exists(), "a child of the test command outlived the app");
    stop_bisect(repo_path, &state.worktree_path);
}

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

fn stop_bisect(repo_path: &str, worktree_path: &str) {
    let options = git_engine::BisectStopOptions {
        force: true,
        confirm_without_backup: true,
        confirmed_unsaved_paths: None,
    };
    let mut staged = None;
    git_engine::stop_bisect(repo_path, worktree_path, options, &mut staged, ENV)
        .expect("stop bisect");
    if let Some(staged) = staged {
        staged.delete().expect("delete worktree files");
    }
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
        Some("HEAD"),
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let middle = git_fixtures::commit_child_tree(
        &repository,
        Some("HEAD"),
        head,
        &[(TRACKED_FILE, "1")],
        "middle",
        &signature,
    );
    let bad = git_fixtures::commit_child_tree(
        &repository,
        Some("HEAD"),
        middle,
        &[(TRACKED_FILE, "2")],
        "bad",
        &signature,
    );
    let state = git_engine::start_bisect(
        &path,
        &BisectRequest {
            good: head.to_string(),
            bad: bad.to_string(),
            first_parent: false,
            paths: Vec::new(),
        },
        ENV,
    )
    .expect("owned bisect");
    let worktree = state.worktree_path;
    let head = state.current.expect("commit under test");
    let guest = host_guest(&store, &common);

    let cases: &[(&str, BisectVerdict)] = &[
        ("exit 0", BisectVerdict::Good),
        ("printf 'first\\nsecond\\n'; exit 1", BisectVerdict::Bad),
        ("exit 124", BisectVerdict::Bad),
        ("exit 125", BisectVerdict::Skip),
    ];
    for &(command, verdict) in cases {
        let outcome = bisect_run::step(
            guest.as_ref(),
            &path,
            &worktree,
            &head,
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
        let printed = if command.starts_with("printf") { "first\nsecond" } else { "" };
        assert_eq!(ran.output_excerpt, printed, "{command}");
    }

    for (command, exit_code) in [("exit 126", 126), ("exit 127", 127), ("exit 200", 200)] {
        let outcome = bisect_run::step(
            guest.as_ref(),
            &path,
            &worktree,
            &head,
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
        &worktree,
        &head,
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

    let timed_out = bisect_run::step(guest.as_ref(), &path, &worktree, &head, "sleep 5", 1, None)
        .await
        .expect("timed out step");
    let BisectRunStepResult::Ran(ran) = timed_out else {
        panic!("a slow command must stop cleanly, got {timed_out:?}");
    };
    assert_eq!(ran.classification, BisectRunClassification::Stop(BisectRunStop::TimedOut));
    stop_bisect(&path, &worktree);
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
        .map(drop)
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
    let bad = git_fixtures::commit_child_tree(
        &repository,
        None,
        foreign,
        &[(TRACKED_FILE, "2")],
        "bad",
        &signature,
    );
    repository.reference("refs/remotes/fork/main", bad, true, "fork branch").expect("fork tip");
    repository.set_head_detached(bad).expect("main checkout head");
    let state = git_engine::start_bisect(
        &path,
        &BisectRequest {
            good: published.to_string(),
            bad: bad.to_string(),
            first_parent: false,
            paths: Vec::new(),
        },
        ENV,
    )
    .expect("owned bisect");
    assert_eq!(state.current.as_deref(), Some(foreign.to_string().as_str()));
    let guest = host_guest(&store, &common);

    let outcome = bisect_run::step(
        guest.as_ref(),
        &path,
        &state.worktree_path,
        &foreign.to_string(),
        "exit 0",
        RUN_TIMEOUT_SECS,
        None,
    )
    .await
    .expect("step pauses rather than fails");
    assert!(matches!(outcome, BisectRunStepResult::Paused), "{outcome:?}");
    stop_bisect(&path, &state.worktree_path);
}

struct AlreadyCancelled {
    cancellation: watch::Receiver<bool>,
}

impl FlowProgress for AlreadyCancelled {
    fn cancel_requested(&self) -> bool {
        *self.cancellation.borrow()
    }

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
async fn cancel_and_a_time_limit_return_their_outcomes() {
    let scratch = git_fixtures::init_repo("bisect-run-unmarked");
    let repo = &scratch.repo;
    let signature = git_fixtures::test_signature();
    let good = git_fixtures::commit_blob_tree(
        repo,
        Some("HEAD"),
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let bad = git_fixtures::commit_child_tree(
        repo,
        Some("HEAD"),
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
    let progress = Arc::new(AlreadyCancelled { cancellation: cancellation_rx });
    let cancelled = bisect_run::step(
        guest.as_ref(),
        repo_path,
        &state.worktree_path,
        &current,
        "sleep 5",
        RUN_TIMEOUT_SECS,
        Some(progress),
    )
    .await
    .expect("cancellation is confirmed, not a hard error");
    assert!(matches!(cancelled, BisectRunStepResult::Cancelled));

    stop_bisect(repo_path, &state.worktree_path);
}

#[tokio::test]
async fn automatic_run_finishes_and_reports_progress_once_per_step() {
    let scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let (_directory, repository) = git_fixtures::repository();
    let path = repository.workdir().expect("checkout").to_str().expect("utf8 path").to_owned();
    let common = repository.commondir().canonicalize().expect("common directory");
    let signature = git_fixtures::test_signature();
    let good = git_fixtures::commit_blob_tree(
        &repository,
        Some("HEAD"),
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let middle = git_fixtures::commit_child_tree(
        &repository,
        Some("HEAD"),
        good,
        &[(TRACKED_FILE, "1")],
        "middle",
        &signature,
    );
    let bad = git_fixtures::commit_child_tree(
        &repository,
        Some("HEAD"),
        middle,
        &[(TRACKED_FILE, "2")],
        "bad",
        &signature,
    );
    let state = git_engine::start_bisect(
        &path,
        &BisectRequest {
            good: good.to_string(),
            bad: bad.to_string(),
            first_parent: false,
            paths: Vec::new(),
        },
        ENV,
    )
    .expect("owned bisect");
    let guest = host_guest(&store, &common);
    let (_cancel, cancellation) = BisectRunCancellation::channel();
    let setup = BisectRunSetup {
        guest: guest.as_ref(),
        repository_path: &path,
        command: "exit 1",
        timeout_secs: RUN_TIMEOUT_SECS,
        cancellation: cancellation as Arc<dyn FlowProgress>,
    };
    let progress = RecordingProgress::default();
    let repo_path = path.clone();
    let end = bisect_run::run(&setup, state, &progress, move |worktree_path, expected, verdict| {
        let repo_path = repo_path.clone();
        async move { git_engine::step_bisect(&repo_path, &worktree_path, &expected, verdict, ENV) }
    })
    .await
    .expect("the automatic run completes");
    let BisectRunEnd::Finished(final_state) = end else {
        panic!("expected the run to finish, got {end:?}");
    };
    assert!(
        matches!(&final_state.phase, BisectPhase::Found { commit } if *commit == middle.to_string())
    );
    assert_eq!(progress.started.load(Ordering::SeqCst), 1);
    assert_eq!(progress.finished.load(Ordering::SeqCst), 1);
    stop_bisect(&path, &final_state.worktree_path);
}

#[tokio::test]
async fn a_pre_cancelled_automatic_run_marks_nothing() {
    let scratch = tempfile::tempdir().expect("store scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let (_directory, repository) = git_fixtures::repository();
    let path = repository.workdir().expect("checkout").to_str().expect("utf8 path").to_owned();
    let common = repository.commondir().canonicalize().expect("common directory");
    let signature = git_fixtures::test_signature();
    let good = git_fixtures::commit_blob_tree(
        &repository,
        Some("HEAD"),
        &[],
        &[(TRACKED_FILE, "0")],
        "root",
        &signature,
    );
    let middle = git_fixtures::commit_child_tree(
        &repository,
        Some("HEAD"),
        good,
        &[(TRACKED_FILE, "1")],
        "middle",
        &signature,
    );
    let bad = git_fixtures::commit_child_tree(
        &repository,
        Some("HEAD"),
        middle,
        &[(TRACKED_FILE, "2")],
        "bad",
        &signature,
    );
    let state = git_engine::start_bisect(
        &path,
        &BisectRequest {
            good: good.to_string(),
            bad: bad.to_string(),
            first_parent: false,
            paths: Vec::new(),
        },
        ENV,
    )
    .expect("owned bisect");
    let worktree_path = state.worktree_path.clone();
    let guest = host_guest(&store, &common);
    let (cancel, cancellation) = BisectRunCancellation::channel();
    cancel.send_replace(true);
    let setup = BisectRunSetup {
        guest: guest.as_ref(),
        repository_path: &path,
        command: "exit 1",
        timeout_secs: RUN_TIMEOUT_SECS,
        cancellation: cancellation as Arc<dyn FlowProgress>,
    };
    let progress = RecordingProgress::default();
    let end = bisect_run::run::<_, _, Error>(&setup, state, &progress, |_, _, _| async move {
        panic!("a cancelled run must never mark a commit")
    })
    .await
    .expect("a pre-cancelled run resolves cleanly");
    assert!(matches!(end, BisectRunEnd::Cancelled(_)), "{end:?}");
    assert_eq!(progress.started.load(Ordering::SeqCst), 0);
    stop_bisect(&path, &worktree_path);
}

#[tokio::test]
async fn automatic_run_pauses_for_an_unconfirmed_foreign_commit() {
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
    let bad = git_fixtures::commit_child_tree(
        &repository,
        None,
        foreign,
        &[(TRACKED_FILE, "2")],
        "bad",
        &signature,
    );
    repository.reference("refs/remotes/fork/main", bad, true, "fork branch").expect("fork tip");
    repository.set_head_detached(bad).expect("main checkout head");
    let state = git_engine::start_bisect(
        &path,
        &BisectRequest {
            good: published.to_string(),
            bad: bad.to_string(),
            first_parent: false,
            paths: Vec::new(),
        },
        ENV,
    )
    .expect("owned bisect");
    assert_eq!(state.current.as_deref(), Some(foreign.to_string().as_str()));
    let worktree_path = state.worktree_path.clone();
    let guest = host_guest(&store, &common);
    let (_cancel, cancellation) = BisectRunCancellation::channel();
    let setup = BisectRunSetup {
        guest: guest.as_ref(),
        repository_path: &path,
        command: "exit 0",
        timeout_secs: RUN_TIMEOUT_SECS,
        cancellation: cancellation as Arc<dyn FlowProgress>,
    };
    let progress = RecordingProgress::default();
    let end = bisect_run::run::<_, _, Error>(&setup, state, &progress, |_, _, _| async move {
        panic!("a paused run must never mark a commit")
    })
    .await
    .expect("a pause resolves cleanly");
    let BisectRunEnd::Paused { state, commit_oid } = end else {
        panic!("expected a pause, got {end:?}");
    };
    assert_eq!(commit_oid, bad.to_string());
    assert_ne!(state.current.as_deref(), Some(commit_oid.as_str()));
    assert_eq!(progress.started.load(Ordering::SeqCst), 0);
    workspace_runtime::agent_runs::confirm_fork_commit(&store, &common, &commit_oid)
        .expect("confirm the refused bad commit");
    let end = bisect_run::run::<_, _, Error>(&setup, state, &progress, |_, _, _| async move {
        panic!("the current foreign commit must also be confirmed before a mark")
    })
    .await
    .expect("the run reaches the next admission");
    let BisectRunEnd::Paused { state, commit_oid } = end else {
        panic!("expected a pause on the current commit, got {end:?}");
    };
    assert_eq!(commit_oid, foreign.to_string());
    assert_eq!(state.current.as_deref(), Some(commit_oid.as_str()));
    stop_bisect(&path, &worktree_path);
}
