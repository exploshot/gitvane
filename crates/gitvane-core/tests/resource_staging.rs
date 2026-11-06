use std::time::Duration;

use gitvane_core::resource_staging::{ResourceStagingJob, StagedResources};
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_consent::ResourceBundleStatus;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

const HOST: &str = "staging.example.test";
const DIRECTORY: &str = "/home/fixture/.gitvane/bin/0123";
const WAITING_LIMIT: Duration = Duration::from_millis(50);

fn available() -> StagedResources {
    StagedResources {
        status: ResourceBundleStatus::Available,
        directory: Some(DIRECTORY.to_owned()),
    }
}

#[tokio::test(start_paused = true)]
async fn a_run_started_during_staging_waits_then_sees_the_staged_directory() {
    let (release, released) = oneshot::channel::<()>();
    let job = ResourceStagingJob::spawn(&Handle::current(), HOST.to_owned(), async move {
        released.await.map_err(|_| RemoteConnectError::SupervisorStopped)?;
        Ok(available())
    });
    assert!(job.staged().is_none());
    assert!(job.reusable());
    assert_eq!(job.host(), HOST);

    let waiting = job.clone();
    let run = tokio::spawn(async move { waiting.wait().await });
    tokio::time::sleep(WAITING_LIMIT).await;
    assert!(!run.is_finished(), "the run did not wait for staging");

    release.send(()).unwrap();
    let staged = run.await.unwrap().unwrap();
    assert_eq!(staged.directory.as_deref(), Some(DIRECTORY));
    assert_eq!(job.staged(), Some(available()));
    assert_eq!(job.wait().await.unwrap(), available());
}

#[tokio::test(start_paused = true)]
async fn staging_failure_fails_the_run_with_host_and_phase() {
    let job = ResourceStagingJob::spawn(&Handle::current(), HOST.to_owned(), async {
        Err(RemoteConnectError::Timeout { phase: RemoteConnectPhase::Capability })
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
        let job = ResourceStagingJob::spawn(&Handle::current(), HOST.to_owned(), async move {
            Ok(StagedResources::unstaged(status))
        });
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
