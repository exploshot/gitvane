use super::*;
use agents::microvm::overlay::{HOST_FAILURE_DIAGNOSTIC_NAME, MAX_HOST_FAILURE_DIAGNOSTIC_BYTES};
use agents::microvm::session::{failed_guest_exit, worktree_scan_join_error};
use shared_errors::{HostFailureCause, HostFailureSource, HostOperation, HostPredicate};

const SCAN_PANIC_MESSAGE: &str = "injected worktree scan panic";

#[test]
fn protocol_version_skew_survives_terminal_and_run_failure_serialization()
-> std::result::Result<(), serde_json::Error> {
    let reason = MicroVmRefusal::GuestProtocolVersionSkew {
        expected: PROTOCOL_VERSION,
        observed: PROTOCOL_VERSION + 1,
    };
    let error = Error::MicroVmRefused { stage: MicroVmStage::Stream, reason };
    let cause = HostFailureCause::from_error(&error, MicroVmStage::Handshake);
    let exit = failed_guest_exit(&error, MicroVmStage::Handshake);
    assert_eq!(exit, GuestExit::HostRejected { cause: Box::new(cause.clone()) });
    let failure = RunnerExitEvidence::MicroVm(exit).run_failure();
    assert_eq!(
        failure,
        shared_types::agent_runtime::RunFailure::RunnerHostRejected { cause: Box::new(cause) }
    );
    let value = serde_json::to_value(&failure)?;
    let version =
        &value["runnerHostRejected"]["cause"]["source"]["refused"]["guestProtocolVersionSkew"];
    assert_eq!(version["expected"], PROTOCOL_VERSION);
    assert_eq!(version["observed"], PROTOCOL_VERSION + 1);
    assert_eq!(serde_json::from_value::<shared_types::agent_runtime::RunFailure>(value)?, failure);
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedHostFailure {
    session_id: MicroVmSessionId,
    run_id: AgentRunId,
    timestamp_ms: u128,
    first_failure: HostFailureCause,
    cleanup_failures: Vec<HostFailureCause>,
    cleanup_truncated: bool,
}

fn host_cause(exit: GuestExit) -> HostFailureCause {
    match exit {
        GuestExit::HostRejected { cause } => *cause,
        outcome => panic!("expected preserved host rejection, received {outcome:?}"),
    }
}

fn assert_scan_join(cause: &HostFailureCause, source: HostFailureSource) {
    assert_eq!(cause.operation, HostOperation::ScanJoin);
    assert_eq!(cause.phase, MicroVmStage::ShareRevalidation);
    assert_eq!(cause.predicate, HostPredicate::TaskCompleted);
    assert_eq!(cause.source, source);
}

fn diagnostic_path(fixture: &Fixture) -> PathBuf {
    ScratchLayer::planned_path(&fixture.scratch_root, &fixture.spec.description().session_id)
        .with_file_name(HOST_FAILURE_DIAGNOSTIC_NAME)
}

async fn terminal_cause(events: &mut mpsc::Receiver<SessionEvent>) -> HostFailureCause {
    let event = tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, events.recv())
        .await
        .expect("terminal deadline")
        .expect("terminal event");
    match event {
        SessionEvent::Exited { outcome, .. } => host_cause(outcome),
        event => panic!("expected terminal event, received {event:?}"),
    }
}

#[tokio::test]
async fn panicked_runtime_scan_retains_join_cause_and_bounded_diagnostic_after_stop() {
    let fixture = Fixture::new(None);
    let path = diagnostic_path(&fixture);
    let description = fixture.spec.description().clone();
    let started_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("timestamp")
        .as_millis();
    let services = fixture.services.with_worktree_revalidator_for_test(Arc::new(|_| {
        panic!("{SCAN_PANIC_MESSAGE}");
    }));
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let cause = terminal_cause(&mut events).await;
    assert_scan_join(&cause, HostFailureSource::TaskPanicked);
    let before_stop = fs::read(&path).expect("first host rejection diagnostic");
    assert!(!before_stop.is_empty());
    assert!(before_stop.len() <= MAX_HOST_FAILURE_DIAGNOSTIC_BYTES);
    let diagnostic: RecordedHostFailure =
        serde_json::from_slice(&before_stop).expect("structured host rejection");
    assert_eq!(diagnostic.session_id, description.session_id);
    assert_eq!(diagnostic.run_id, description.run_id);
    assert!(diagnostic.timestamp_ms >= started_at);
    assert!(
        diagnostic.timestamp_ms
            <= std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("current timestamp")
                .as_millis()
    );
    assert_eq!(diagnostic.first_failure, cause);
    assert_eq!(diagnostic.cleanup_failures, Vec::<HostFailureCause>::new());
    assert!(!diagnostic.cleanup_truncated);
    session.stop(STOP_GRACE).await.expect("stop");
    assert_eq!(fs::read(path).expect("diagnostic survives teardown"), before_stop);
}

#[tokio::test]
async fn cancelled_scan_join_retains_runtime_phase_and_cancellation_source() {
    let task = tokio::spawn(std::future::pending::<()>());
    task.abort();
    let error = task.await.expect_err("cancelled scan task");
    assert!(error.is_cancelled());
    let error = worktree_scan_join_error(Some(error));
    let cause = host_cause(failed_guest_exit(&error, MicroVmStage::Mount));
    assert_scan_join(&cause, HostFailureSource::TaskCancelled);
}

#[test]
fn missing_scan_join_retains_runtime_phase_and_missing_source() {
    let error = worktree_scan_join_error(None);
    let cause = host_cause(failed_guest_exit(&error, MicroVmStage::Mount));
    assert_scan_join(&cause, HostFailureSource::TaskMissing);
}

fn egress_with_stop_failure() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDnsTimedOut }
        .with_cleanup(Error::MicroVmRefused {
            stage: MicroVmStage::Stop,
            reason: MicroVmRefusal::GuestStreamClosed,
        })
}

fn assert_egress_failure(cause: &HostFailureCause) {
    assert_eq!(cause.operation, HostOperation::Egress);
    assert_eq!(cause.phase, MicroVmStage::Egress);
    assert_eq!(cause.predicate, HostPredicate::OperationSucceeded);
    assert_eq!(cause.source, HostFailureSource::Refused(MicroVmRefusal::EgressDnsTimedOut));
}

#[test]
fn egress_refusal_conversion_keeps_first_cause_before_stop_cleanup() {
    let error = egress_with_stop_failure();
    let cause = host_cause(failed_guest_exit(&error, MicroVmStage::Mount));
    assert_egress_failure(&cause);
    assert!(matches!(
        error.cleanup(),
        Some(Error::MicroVmRefused {
            stage: MicroVmStage::Stop,
            reason: MicroVmRefusal::GuestStreamClosed,
        })
    ));
}

#[tokio::test]
async fn runtime_diagnostic_keeps_first_failure_separate_from_cleanup() {
    const EXPECTED_CLEANUP_FAILURES: usize = 2;
    let fixture = Fixture::new(None);
    let path = diagnostic_path(&fixture);
    let services = fixture.services.with_worktree_revalidator_for_test(Arc::new(|_| {
        Err(egress_with_stop_failure().with_cleanup(Error::MicroVmRefused {
            stage: MicroVmStage::Stop,
            reason: MicroVmRefusal::UnsafeWorktree,
        }))
    }));
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let cause = terminal_cause(&mut events).await;
    assert_egress_failure(&cause);
    let before_stop = fs::read(&path).expect("first failure diagnostic");
    let diagnostic: RecordedHostFailure =
        serde_json::from_slice(&before_stop).expect("separate diagnostic causes");
    assert_eq!(diagnostic.first_failure, cause);
    assert_eq!(diagnostic.cleanup_failures.len(), EXPECTED_CLEANUP_FAILURES);
    let cleanup = diagnostic.cleanup_failures.first().expect("cleanup failure");
    assert_eq!(cleanup.phase, MicroVmStage::Stop);
    assert_eq!(cleanup.source, HostFailureSource::Refused(MicroVmRefusal::GuestStreamClosed));
    let last_cleanup = diagnostic.cleanup_failures.last().expect("nested cleanup failure");
    assert_eq!(last_cleanup.source, HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree));
    assert!(!diagnostic.cleanup_truncated);
    session.stop(STOP_GRACE).await.expect("stop");
    assert_eq!(fs::read(path).expect("first failure remains"), before_stop);
}
