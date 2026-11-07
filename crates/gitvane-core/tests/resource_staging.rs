use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::resource_staging::{
    ResourceStagingEvent, ResourceStagingJob, ResourceStagingSink,
};
use providers_remote::StagedFiles;
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_consent::ResourceBundleStatus;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const HOST: &str = "staging.example.test";
const WAITING_LIMIT: Duration = Duration::from_millis(50);
const TOTAL_FILES: u32 = 3;

type RecordedEvents = Arc<Mutex<Vec<ResourceStagingEvent>>>;

fn discarding_sink() -> ResourceStagingSink {
    Arc::new(|_| {})
}

fn recording_sink() -> (ResourceStagingSink, RecordedEvents) {
    let recorded = RecordedEvents::default();
    let writer = Arc::clone(&recorded);
    let sink: ResourceStagingSink = Arc::new(move |event| writer.lock().unwrap().push(event));
    (sink, recorded)
}

#[tokio::test(start_paused = true)]
async fn a_run_started_during_staging_waits_then_sees_the_staged_status() {
    let (release, released) = oneshot::channel::<()>();
    let job = ResourceStagingJob::spawn(
        &Handle::current(),
        HOST.to_owned(),
        discarding_sink(),
        |_| async move {
            released.await.map_err(|_| RemoteConnectError::SupervisorStopped)?;
            Ok(ResourceBundleStatus::Available)
        },
    );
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
    let job = ResourceStagingJob::spawn(
        &Handle::current(),
        HOST.to_owned(),
        discarding_sink(),
        |_| async {
            Err(RemoteConnectError::Timeout {
                phase: RemoteConnectPhase::Capability,
                budget: TIMEOUT_BUDGET,
            })
        },
    );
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
        let job = ResourceStagingJob::spawn(
            &Handle::current(),
            HOST.to_owned(),
            discarding_sink(),
            |_| async move { Ok(status) },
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

#[tokio::test(start_paused = true)]
async fn progress_ends_at_staged_equal_to_total_followed_by_exactly_one_terminal_event() {
    let (sink, recorded) = recording_sink();
    let job = ResourceStagingJob::spawn(
        &Handle::current(),
        HOST.to_owned(),
        sink,
        |observer| async move {
            for staged in 0..=TOTAL_FILES {
                observer(StagedFiles { staged, total: TOTAL_FILES });
            }
            Ok(ResourceBundleStatus::Available)
        },
    );
    job.wait().await.unwrap();

    let events = recorded.lock().unwrap().clone();
    let mut expected: Vec<ResourceStagingEvent> = (0..=TOTAL_FILES)
        .map(|staged| ResourceStagingEvent::Progress(StagedFiles { staged, total: TOTAL_FILES }))
        .collect();
    expected.push(ResourceStagingEvent::Completed(ResourceBundleStatus::Available));
    assert_eq!(events, expected);
    let terminal =
        events.iter().filter(|event| !matches!(event, ResourceStagingEvent::Progress(_))).count();
    assert_eq!(terminal, 1);
}

#[tokio::test(start_paused = true)]
async fn a_failing_stage_emits_one_failed_terminal_event_with_host_and_phase() {
    let (sink, recorded) = recording_sink();
    let job = ResourceStagingJob::spawn(
        &Handle::current(),
        HOST.to_owned(),
        sink,
        |observer| async move {
            observer(StagedFiles { staged: 1, total: TOTAL_FILES });
            Err(RemoteConnectError::Timeout {
                phase: RemoteConnectPhase::Upload,
                budget: TIMEOUT_BUDGET,
            })
        },
    );
    job.wait().await.unwrap_err();

    let events = recorded.lock().unwrap().clone();
    assert_eq!(
        events,
        vec![
            ResourceStagingEvent::Progress(StagedFiles { staged: 1, total: TOTAL_FILES }),
            ResourceStagingEvent::Failed {
                host: HOST.to_owned(),
                phase: RemoteConnectPhase::Upload,
            },
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_stage_emits_one_cancelled_terminal_event_and_never_failed() {
    let (sink, recorded) = recording_sink();
    let job = ResourceStagingJob::spawn(
        &Handle::current(),
        HOST.to_owned(),
        sink,
        |observer| async move {
            observer(StagedFiles { staged: 1, total: TOTAL_FILES });
            Err(RemoteConnectError::Cancelled)
        },
    );
    job.wait().await.unwrap_err();

    let events = recorded.lock().unwrap().clone();
    assert_eq!(
        events,
        vec![
            ResourceStagingEvent::Progress(StagedFiles { staged: 1, total: TOTAL_FILES }),
            ResourceStagingEvent::Cancelled,
        ]
    );
    assert!(!events.iter().any(|event| matches!(event, ResourceStagingEvent::Failed { .. })));
}
