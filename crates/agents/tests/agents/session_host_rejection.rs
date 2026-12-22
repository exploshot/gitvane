use super::*;
use agents::microvm::session::failed_guest_exit;
use shared_errors::{HostFailureCause, HostFailureSource, HostOperation, HostPredicate};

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

fn host_cause(exit: GuestExit) -> HostFailureCause {
    match exit {
        GuestExit::HostRejected { cause } => *cause,
        outcome => panic!("expected preserved host rejection, received {outcome:?}"),
    }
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
