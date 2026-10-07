mod common;

use common::{assert_failure, gv_in};
use gitvane_cli::commands::job::{JobCommand, run};
use gitvane_cli::reply::Reply;
use gitvane_cli::target::{Local, Target};
use serde_json::Value;
use shared_types::{JobCancellationReason, JobId, JobPhase};
use workspace_runtime::jobs::GitScheduler;

const QUERY_KEY: &str = "cli-job-integration";
const SEQUENCE: u32 = 1;

fn reply(output: &gitvane_cli::Output) -> Value {
    serde_json::to_value(Reply::from_output(output)).unwrap()
}

fn local_target(repository: &std::path::Path) -> Target {
    let path = repository.to_path_buf();
    Target::Local(Local::open(path.clone(), path.clone(), path, false, false, None).unwrap())
}

async fn running_job(
    scheduler: GitScheduler,
    job: JobId,
) -> tokio::task::JoinHandle<shared_errors::Result<()>> {
    let (started, ready) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn(async move {
        scheduler
            .run_read_async(job, move |_| async move {
                let _ = started.send(());
                std::future::pending::<shared_errors::Result<()>>().await
            })
            .await
    });
    ready.await.unwrap();
    handle
}

#[tokio::test]
async fn job_progress_reads_running_and_cancelled_local_registry_with_envelopes() {
    let fixture = common::repository();
    let target = local_target(&fixture.path);
    let job = JobId { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE };
    let handle = running_job(target.local().unwrap().scheduler().clone(), job.clone()).await;

    let running =
        run(JobCommand::Progress { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE }, &target)
            .await
            .unwrap();
    assert_eq!(running.text, "Running 0\n");
    let json = reply(&running);
    assert_eq!(json["status"], "success");
    assert_eq!(json["command"], "job.progress");
    assert_eq!(json["result"]["job"]["queryKey"], QUERY_KEY);
    assert_eq!(json["result"]["phase"]["kind"], "running");

    let cancel =
        run(JobCommand::Cancel { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE }, &target)
            .await
            .unwrap();
    assert_eq!(cancel.text, "Running 0\n");
    assert_eq!(reply(&cancel)["command"], "job.cancel");
    assert!(handle.await.unwrap().is_err());
    let cancelled =
        run(JobCommand::Progress { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE }, &target)
            .await
            .unwrap();
    let json = reply(&cancelled);
    assert!(matches!(
        target.local().unwrap().scheduler().poll(&job).unwrap().phase,
        JobPhase::Cancelled { reason: JobCancellationReason::RequestedByUser, .. }
    ));
    assert_eq!(json["result"]["phase"]["kind"], "cancelled");
    assert_eq!(json["result"]["phase"]["reason"], "requestedByUser");
    target.close().await.unwrap();
}

#[tokio::test]
async fn job_progress_and_cancel_refuse_unknown_local_jobs() {
    let fixture = common::repository();
    let target = local_target(&fixture.path);
    for command in [
        JobCommand::Progress { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE },
        JobCommand::Cancel { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE },
    ] {
        let failure = run(command, &target).await.unwrap_err();
        let json = serde_json::to_value(Reply::failure(&failure)).unwrap();
        assert_failure(&json, "job_not_found", "not_found");
    }
    target.close().await.unwrap();

    for operation in ["progress", "cancel"] {
        let output = gv_in(&fixture.path, ["job", operation, QUERY_KEY, "1", "--json"]);
        assert_eq!(output.status.code(), Some(3));
        assert!(output.stderr.is_empty());
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&json, "job_not_found", "not_found");
        let human = gv_in(&fixture.path, ["job", operation, QUERY_KEY, "1"]);
        assert_eq!(human.status.code(), Some(3));
        assert!(human.stdout.is_empty());
        assert!(String::from_utf8(human.stderr).unwrap().contains("job"));
    }
}
