use crate::common;
use crate::common::assert_failure;
use crate::common::gv_in;
use gitvane_cli::reply::Failure;
use gitvane_cli::target::Local;
use gitvane_cli::target::Target;
use serde_json::Value;
use shared_errors::Error;
use shared_types::JobCancelRequest;
use shared_types::JobCancellationReason;
use shared_types::JobId;
use shared_types::JobPhase;

use workspace_runtime::jobs::GitOperationKind;
use workspace_runtime::repository_scope::GrantSource;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const QUERY_KEY: &str = "cli-job-integration";
const LOCAL_QUERY_KEY: &str = "cli-local-job-integration";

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
