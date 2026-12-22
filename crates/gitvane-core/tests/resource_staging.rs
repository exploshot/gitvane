use std::sync::{Arc, Mutex};

use gitvane_core::resource_staging::{
    ResourceStagingEvent, ResourceStagingJob, ResourceStagingSink,
};
use providers_remote::StagedFiles;
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use tokio::runtime::Handle;
const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const HOST: &str = "staging.example.test";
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
