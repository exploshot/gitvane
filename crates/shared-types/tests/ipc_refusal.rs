use shared_errors::{AgentRunError, Error, MicroVmRefusal};
use shared_types::ipc_refusal::{IpcAgentRunRefusal, IpcRefusal, refusal};
use shared_types::remote_protocol::RpcTypedFailure;

#[test]
fn failed_flow_runs_keep_their_code_and_typed_refusal() {
    let expected = IpcRefusal::FlowAgentRunFailed;
    let check = |failure: &str| {
        let error = Error::Flow {
            reason: shared_errors::FlowRejection::AgentRunFailed {
                run_id: "0123456789abcdef0123456789abcdef".to_owned(),
                failure: failure.to_owned(),
            },
        };
        assert_eq!(error.code(), "flow_agent_run_failed");
        assert_eq!(refusal(&error), Some(expected.clone()));
        assert!(expected.matches_code(error.code()));
        let typed = RpcTypedFailure::from_error(&error).expect("typed flow failure");
        let wire = serde_json::to_value(&typed).expect("flow failure wire");
        assert_eq!(wire["code"], error.code());
        let decoded: RpcTypedFailure = serde_json::from_value(wire).expect("decoded flow failure");
        assert_eq!(decoded.refusal(), Some(&expected));
    };
    check("idleWithoutResult");
    check("runnerExitCode: 1; failedStep=worktreeCleanup");
    assert!(!expected.matches_code("flow_execution_unavailable"));
    assert!(
        refusal(&Error::Flow { reason: shared_errors::FlowRejection::ExecutionUnavailable })
            .is_none()
    );
    assert!(
        !IpcRefusal::AgentRun { reason: IpcAgentRunRefusal::RunFailed, micro_vm_refusal: None }
            .matches_code("flow_agent_run_failed")
    );
}

#[test]

const MICRO_VM_ISOLATION: &str = "MicroVm";

fn micro_vm_isolation_error(reason: Option<MicroVmRefusal>) -> Error {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: MICRO_VM_ISOLATION.into(),
            micro_vm_refusal: reason,
        },
    }
}

#[test]
fn micro_vm_isolation_refusal_reason_crosses_ipc_and_daemon_protocol() {
    let reasons = [
        MicroVmRefusal::MissingGuestImage,
        MicroVmRefusal::InvalidGuestDigest,
        MicroVmRefusal::MissingKvm,
        MicroVmRefusal::MissingEntitlement,
    ];
    let mut carried = 0;
    for reason in reasons {
        let error = micro_vm_isolation_error(Some(reason));
        let expected = IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::IsolationUnavailable,
            micro_vm_refusal: Some(reason),
        };
        assert_eq!(refusal(&error), Some(expected.clone()));
        assert_eq!(
            serde_json::to_value(&expected).expect("encoded refusal")["microVmRefusal"],
            serde_json::to_value(reason).expect("encoded reason")
        );
        assert!(error.to_string().ends_with(&reason.to_string()));
        let typed = RpcTypedFailure::from_error(&error).expect("typed failure");
        let wire = serde_json::to_string(&typed).expect("typed wire");
        let decoded: RpcTypedFailure = serde_json::from_str(&wire).expect("decoded typed failure");
        assert_eq!(decoded.refusal(), Some(&expected));
        carried += 1;
    }
    assert!(carried > 0);
    assert_eq!(carried, reasons.len());
}
