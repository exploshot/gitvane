use std::time::Duration;

use gitvane_core::resource_staging::ResourceStagingJob;
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_consent::ResourceBundleStatus;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const HOST: &str = "staging.example.test";
const WAITING_LIMIT: Duration = Duration::from_millis(50);

#[tokio::test(start_paused = true)]
async fn a_run_started_during_staging_waits_then_sees_the_staged_status() {
    let (release, released) = oneshot::channel::<()>();
    let job = ResourceStagingJob::spawn(&Handle::current(), HOST.to_owned(), async move {
        released.await.map_err(|_| RemoteConnectError::SupervisorStopped)?;
        Ok(ResourceBundleStatus::Available)
    });
    assert!(job.staged().is_none());
    assert!(job.reusable());
    assert_eq!(job.host(), HOST);

    let waiting = job.clone();
    let run = tokio::spawn(async move { waiting.wait().await });
    tokio::time::sleep(WAITING_LIMIT).await;
    assert!(!run.is_finished(), "the run did not wait for staging");

    release.send(()).unwrap();
    assert_eq!(run.await.unwrap().unwrap(), ResourceBundleStatus::Available);
    assert_eq!(job.staged(), Some(ResourceBundleStatus::Available));
    assert_eq!(job.wait().await.unwrap(), ResourceBundleStatus::Available);
}

#[tokio::test(start_paused = true)]
async fn staging_failure_fails_the_run_with_host_and_phase() {
    let job = ResourceStagingJob::spawn(&Handle::current(), HOST.to_owned(), async {
        Err(RemoteConnectError::Timeout {
            phase: RemoteConnectPhase::Capability,
            budget: TIMEOUT_BUDGET,
        })
    });
    let error = job.wait().await.unwrap_err();
    match &error {
        RemoteConnectError::ResourceStagingFailed { host, phase, .. } => {
            assert_eq!(host, HOST);
            assert_eq!(*phase, RemoteConnectPhase::Capability);
        }
        other => panic!("unexpected error {other:?}"),
    }
    assert!(error.to_string().contains(HOST));
    assert!(job.staged().is_none());
    assert!(!job.reusable());
}

#[tokio::test(start_paused = true)]
async fn only_available_or_running_jobs_are_reusable() {
    let mut reusable = Vec::new();
    for status in [
        ResourceBundleStatus::Available,
        ResourceBundleStatus::Missing,
        ResourceBundleStatus::FailedVerification,
    ] {
        let job =
            ResourceStagingJob::spawn(
                &Handle::current(),
                HOST.to_owned(),
                async move { Ok(status) },
            );
        job.wait().await.unwrap();
        reusable.push((status, job.reusable()));
    }
    assert_eq!(reusable.len(), 3);
    assert_eq!(
        reusable,
        vec![
            (ResourceBundleStatus::Available, true),
            (ResourceBundleStatus::Missing, false),
            (ResourceBundleStatus::FailedVerification, false),
        ]
    );
}
