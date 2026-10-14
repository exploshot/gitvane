use crate::common::{self, assert_failure, gv_in};
use clap::CommandFactory;
use gitvane_cli::Cli;
use gitvane_cli::reply::Failure;
use gitvane_cli::target::{Local, Target};
use serde_json::Value;
use shared_errors::Error;
use shared_types::{JobCancelRequest, JobCancellationReason, JobId, JobPhase};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use workspace_runtime::jobs::{GitOperationKind, MutationInterruption};
use workspace_runtime::repository_scope::{GrantSource, repository_identity_from_directory};

const QUERY_KEY: &str = "cli-job-integration";
const LOCAL_QUERY_KEY: &str = "cli-local-job-integration";
const REMOTE_QUERY_KEY: &str = "remote:cli-unknown-job";
const UNTRUSTED_DIRECTORY_MODE: u32 = 0o755;
const QUEUED_MUTATION_DEADLINE: Duration = Duration::from_secs(5);
const HELD_JOB_COUNT: usize = 1;
const STACK_SUBMISSION_COUNT: usize = 2;
const MINIMUM_LAYER_SUBCOMMAND_POPULATION: usize = 4;

async fn submit_stack_value(local: Arc<Local>, value: usize, calls: Arc<AtomicUsize>) -> usize {
    local
        .stack_mutation(MutationInterruption::Unsupported, move |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(value)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn separate_cli_stack_submissions_both_complete_after_queueing() {
    let fixture = common::repository();
    let path = fixture.path.clone();
    let local =
        Arc::new(Local::open(path.clone(), path.clone(), path, false, false, None).unwrap());
    let scheduler = local.scheduler().clone();
    let common = local.admission().unwrap().common().to_path_buf();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("cli-stack-queue-holder").unwrap()),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(QUEUED_MUTATION_DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(QUEUED_MUTATION_DEADLINE, started).await.unwrap().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let first = tokio::spawn(submit_stack_value(Arc::clone(&local), 1, Arc::clone(&calls)));
    tokio::time::timeout(QUEUED_MUTATION_DEADLINE, async {
        while scheduler.submitted_job_count() < HELD_JOB_COUNT + 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let second = tokio::spawn(submit_stack_value(local, 2, Arc::clone(&calls)));
    tokio::time::timeout(QUEUED_MUTATION_DEADLINE, async {
        while scheduler.submitted_job_count() < HELD_JOB_COUNT + STACK_SUBMISSION_COUNT {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert_eq!(first.await.unwrap(), 1);
    assert_eq!(second.await.unwrap(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), STACK_SUBMISSION_COUNT);
}

#[test]
fn local_job_control_refuses_a_registry_without_a_reachable_owner() {
    let fixture = common::repository();
    let missing = fixture.temp.path().join("missing-job-owner");
    let missing = missing.to_str().unwrap();
    for operation in ["progress", "cancel"] {
        let output =
            gv_in(&fixture.path, ["--daemon", missing, "job", operation, QUERY_KEY, "1", "--json"]);
        assert_eq!(output.status.code(), Some(9));
        assert!(output.stderr.is_empty());
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&json, "process_state_unavailable", "unavailable");
        assert!(json["message"].as_str().unwrap().contains("--daemon"));
    }
}

#[test]
fn layer_commands_route_through_requested_daemon() {
    let fixture = common::repository();
    let missing = fixture.temp.path().join("missing-layer-owner");
    let missing = missing.to_str().unwrap();
    let commands: [&[&str]; 5] = [
        &["layer", "status"],
        &["layer", "fetch", "base"],
        &["layer", "remove", "base"],
        &["layer", "remove", "--all"],
        &["layer", "prune"],
    ];
    let registered = Cli::command();
    let layer = registered.find_subcommand("layer").expect("layer command");
    assert!(layer.get_subcommands().count() >= MINIMUM_LAYER_SUBCOMMAND_POPULATION);
    assert_eq!(commands.len(), 5);
    for command in commands {
        let output = gv_in(
            &fixture.path,
            ["--daemon", missing].into_iter().chain(command.iter().copied()).chain(["--json"]),
        );
        assert_eq!(output.status.code(), Some(9));
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&json, "process_state_unavailable", "unavailable");
    }
}

#[tokio::test]
async fn local_job_progress_and_cancel_use_the_in_process_scheduler() {
    let fixture = common::repository();
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let common = local.admission().unwrap().common().to_path_buf();
    let scheduler = local.scheduler().clone();
    let job = JobId { query_key: LOCAL_QUERY_KEY.to_owned(), sequence: 1 };
    let running_job = job.clone();
    let (ready_sender, ready_receiver) = tokio::sync::oneshot::channel();
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    let running = tokio::spawn(async move {
        scheduler
            .run(GitOperationKind::Read, Some(common), Some(running_job), move |_| {
                ready_sender.send(()).unwrap();
                release_receiver.recv().unwrap();
                Ok(())
            })
            .await
    });
    ready_receiver.await.unwrap();
    let target = Target::Local(Box::new(local));
    let progress = target.job_progress(&job).await.unwrap();
    assert_eq!(progress.job, job);
    assert_eq!(progress.phase, JobPhase::Running);
    let cancelled = target
        .cancel_job(&JobCancelRequest {
            job: job.clone(),
            reason: JobCancellationReason::RequestedByUser,
        })
        .await
        .unwrap();
    assert_eq!(cancelled.job, job);
    release_sender.send(()).unwrap();
    assert!(running.await.unwrap().is_err());
    assert!(matches!(
        target.job_progress(&job).await.unwrap().phase,
        JobPhase::Cancelled { reason: JobCancellationReason::RequestedByUser, .. }
    ));
}

#[tokio::test]
async fn local_job_control_refuses_a_new_grant_at_the_same_repository_path() {
    let fixture = common::repository();
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path.clone(), false, false, None).unwrap();
    let scheduler = local.scheduler().clone();
    let common = local.admission().unwrap().common().to_path_buf();
    let job = JobId { query_key: LOCAL_QUERY_KEY.to_owned(), sequence: 1 };
    scheduler
        .run(GitOperationKind::Read, Some(common), Some(job.clone()), |_| Ok(()))
        .await
        .unwrap();
    let scope = local.scope();
    let identity = repository_identity_from_directory(&path).unwrap();
    assert!(scope.remove(&identity).unwrap().is_some());
    scope.grant_repository_identity(identity, &path, GrantSource::HostConfiguration).unwrap();
    let target = Target::Local(Box::new(local));
    assert!(matches!(
        target.job_progress(&job).await,
        Err(Failure::Local(Error::RepositoryNotInSession { .. }))
    ));
    assert!(matches!(
        target
            .cancel_job(&JobCancelRequest { job, reason: JobCancellationReason::RequestedByUser })
            .await,
        Err(Failure::Local(Error::RepositoryNotInSession { .. }))
    ));
}

#[test]
fn local_job_discovery_preserves_invalid_runtime_directory_error() {
    let fixture = common::repository();
    let runtime = fixture.temp.path().join("untrusted-job-runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(UNTRUSTED_DIRECTORY_MODE))
        .unwrap();
    let runtime = runtime.to_str().unwrap();
    let output = gv_in(
        &fixture.path,
        ["--daemon", runtime, "job", "progress", REMOTE_QUERY_KEY, "1", "--json"],
    );
    assert_eq!(output.status.code(), Some(2));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&json, "validation", "invalid_input");
}
