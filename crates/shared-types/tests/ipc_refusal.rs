use std::collections::HashSet;

use serde_json::json;
use shared_errors::{
    AgentRunError, AgentStreamRejection, AgentToolingRejection, ConflictAgentRefusal, ERROR_CODES,
    Error, InvalidRequestSite, MicroVmRefusal,
};
use shared_types::ipc_refusal::{
    IpcAgentRunRefusal, IpcAgentToolingRefusal, IpcConflictAgentRefusal, IpcRefusal, refusal,
};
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
fn failed_flow_agent_retains_typed_refusal_and_rejects_a_mismatched_code() {
    let error = Error::Flow {
        reason: shared_errors::FlowRejection::AgentRunFailed {
            run_id: "0123456789abcdef0123456789abcdef".to_owned(),
            failure: "author idle without result".to_owned(),
        },
    };
    let expected = IpcRefusal::FlowAgentRunFailed;
    assert_eq!(refusal(&error), Some(expected.clone()));
    assert!(expected.matches_code(error.code()));
    let typed = RpcTypedFailure::from_error(&error).expect("typed flow failure");
    let wire = serde_json::to_value(&typed).expect("flow failure wire");
    assert_eq!(wire["refusal"], json!({"kind": "flowAgentRunFailed"}));
    let decoded: RpcTypedFailure = serde_json::from_value(wire.clone()).expect("flow failure");
    assert_eq!(decoded.code().expect("flow error code"), error.code());
    assert_eq!(decoded.refusal(), Some(&expected));
    let mismatched_error = Error::AgentRun {
        reason: AgentRunError::RunFailed {
            run_id: "0123456789abcdef0123456789abcdef".to_owned(),
            failure: "author idle without result".to_owned(),
        },
    };
    let mut mismatch = wire;
    mismatch["code"] = json!(mismatched_error.code());
    mismatch["class"] = json!(mismatched_error.class().as_str());
    assert!(serde_json::from_value::<RpcTypedFailure>(mismatch).is_err());
}

#[test]
fn conflict_agent_blob_limit_refusal_exports_camel_case_sizes() {
    let reason = ConflictAgentRefusal::BlobTooLarge { input_bytes: 5, limit_bytes: 4 };
    let mapped = refusal(&Error::ConflictAgentRefused { reason })
        .expect("conflict agent refusal must be mapped");
    assert_eq!(
        mapped,
        IpcRefusal::ConflictAgent {
            reason: IpcConflictAgentRefusal::BlobTooLarge { input_bytes: 5, limit_bytes: 4 }
        }
    );
    let wire = json!({
        "kind": "conflictAgent",
        "reason": {"blobTooLarge": {"inputBytes": 5, "limitBytes": 4}}
    });
    assert_eq!(serde_json::to_value(&mapped).expect("refusal serializes"), wire);
    assert_eq!(serde_json::from_value::<IpcRefusal>(wire).expect("refusal deserializes"), mapped);
}

#[test]

fn conflict_agent_metadata_limit_refusal_exports_camel_case_sizes() {
    let reason = ConflictAgentRefusal::MetadataTooLarge { input_bytes: 5, limit_bytes: 4 };
    let mapped = refusal(&Error::ConflictAgentRefused { reason })
        .expect("conflict agent refusal must be mapped");
    assert_eq!(
        mapped,
        IpcRefusal::ConflictAgent {
            reason: IpcConflictAgentRefusal::MetadataTooLarge { input_bytes: 5, limit_bytes: 4 }
        }
    );
    let wire = json!({
        "kind": "conflictAgent",
        "reason": {"metadataTooLarge": {"inputBytes": 5, "limitBytes": 4}}
    });
    assert_eq!(serde_json::to_value(&mapped).expect("refusal serializes"), wire);
    assert_eq!(serde_json::from_value::<IpcRefusal>(wire).expect("refusal deserializes"), mapped);
}

#[test]
fn environment_refusals_keep_their_typed_codes() {
    let cases = [
        (
            AgentRunError::EnvironmentConfigurationInvalid,
            IpcAgentRunRefusal::EnvironmentConfigurationInvalid,
        ),
        (
            AgentRunError::EnvironmentConfigurationVersion,
            IpcAgentRunRefusal::EnvironmentConfigurationVersion,
        ),
        (
            AgentRunError::EnvironmentRepositoryUnavailable,
            IpcAgentRunRefusal::EnvironmentRepositoryUnavailable,
        ),
        (AgentRunError::EnvironmentSetupTimedOut, IpcAgentRunRefusal::EnvironmentSetupTimedOut),
        (
            AgentRunError::EnvironmentOverlayUnavailable,
            IpcAgentRunRefusal::EnvironmentOverlayUnavailable,
        ),
    ];
    for (reason, expected) in cases {
        let error = Error::AgentRun { reason };
        assert_eq!(
            refusal(&error),
            Some(IpcRefusal::AgentRun { reason: expected, micro_vm_refusal: None })
        );
        assert_eq!(error.code(), expected.code());
    }
}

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

#[test]
fn isolation_refusal_without_a_recorded_reason_stays_untagged() {
    let error = micro_vm_isolation_error(None);
    assert_eq!(
        refusal(&error),
        Some(IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::IsolationUnavailable,
            micro_vm_refusal: None,
        })
    );
    assert_eq!(
        error.to_string(),
        "agent run refused: required agent run isolation MicroVm is unavailable"
    );
    assert_eq!(
        serde_json::to_value(refusal(&error).expect("mapped isolation refusal"))
            .expect("encoded isolation refusal"),
        json!({ "kind": "agentRun", "reason": "isolationUnavailable" })
    );
    let legacy = json!({
        "code": "agent_run_isolation_unavailable",
        "class": "refused",
        "refusal": { "kind": "agentRun", "reason": "isolationUnavailable" }
    });
    let decoded: RpcTypedFailure = serde_json::from_value(legacy).expect("legacy typed failure");
    assert_eq!(
        decoded.refusal(),
        Some(&IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::IsolationUnavailable,
            micro_vm_refusal: None,
        })
    );
}

#[test]
fn unrelated_agent_run_refusal_rejects_a_micro_vm_reason() {
    let error = Error::AgentRun {
        reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::RunRequestMismatch },
    };
    let invalid = IpcRefusal::AgentRun {
        reason: IpcAgentRunRefusal::InvalidRequest,
        micro_vm_refusal: Some(MicroVmRefusal::MissingKvm),
    };
    assert!(!invalid.matches_code(error.code()));
    let typed = RpcTypedFailure::from_error(&error).expect("typed failure");
    let mut wire = serde_json::to_value(typed).expect("typed wire");
    wire["refusal"]["microVmRefusal"] = json!("missingKvm");
    assert!(serde_json::from_value::<RpcTypedFailure>(wire).is_err());
}

const TOOLING_CODE_PREFIX: &str = "agent_tooling_";
const TOOLING_KIND: &str = "agentTooling";

fn expected(reason: AgentToolingRejection) -> (IpcAgentToolingRefusal, &'static str, &'static str) {
    match reason {
        AgentToolingRejection::Denied => {
            (IpcAgentToolingRefusal::Denied, "agent_tooling_denied", "denied")
        }
        AgentToolingRejection::RetrievalWithDocumentEdge => (
            IpcAgentToolingRefusal::RetrievalWithDocumentEdge,
            "agent_tooling_retrieval_with_document_edge",
            "retrievalWithDocumentEdge",
        ),
        AgentToolingRejection::StaleGrant => {
            (IpcAgentToolingRefusal::StaleGrant, "agent_tooling_stale_grant", "staleGrant")
        }
        AgentToolingRejection::TimedOut => {
            (IpcAgentToolingRefusal::TimedOut, "agent_tooling_timed_out", "timedOut")
        }
        AgentToolingRejection::Cancelled => {
            (IpcAgentToolingRefusal::Cancelled, "agent_tooling_cancelled", "cancelled")
        }
        AgentToolingRejection::RejectedResult => (
            IpcAgentToolingRefusal::RejectedResult,
            "agent_tooling_rejected_result",
            "rejectedResult",
        ),
        AgentToolingRejection::PathRejected => {
            (IpcAgentToolingRefusal::PathRejected, "agent_tooling_path_rejected", "pathRejected")
        }
        AgentToolingRejection::OidRejected => {
            (IpcAgentToolingRefusal::OidRejected, "agent_tooling_oid_rejected", "oidRejected")
        }
        AgentToolingRejection::RangeRejected => {
            (IpcAgentToolingRefusal::RangeRejected, "agent_tooling_range_rejected", "rangeRejected")
        }
        AgentToolingRejection::ModelUnavailable => (
            IpcAgentToolingRefusal::ModelUnavailable,
            "agent_tooling_model_unavailable",
            "modelUnavailable",
        ),
        AgentToolingRejection::ModelRejected => {
            (IpcAgentToolingRefusal::ModelRejected, "agent_tooling_model_rejected", "modelRejected")
        }
        AgentToolingRejection::LimitExceeded => {
            (IpcAgentToolingRefusal::LimitExceeded, "agent_tooling_limit_exceeded", "limitExceeded")
        }
        AgentToolingRejection::ProtocolRejected => (
            IpcAgentToolingRefusal::ProtocolRejected,
            "agent_tooling_protocol_rejected",
            "protocolRejected",
        ),
        AgentToolingRejection::StreamRejected { .. } => (
            IpcAgentToolingRefusal::StreamRejected,
            "agent_tooling_stream_rejected",
            "streamRejected",
        ),
        AgentToolingRejection::ServerActivationRejected => (
            IpcAgentToolingRefusal::ServerActivationRejected,
            "agent_tooling_server_activation_rejected",
            "serverActivationRejected",
        ),
        AgentToolingRejection::ServerLaunchRejected => (
            IpcAgentToolingRefusal::ServerLaunchRejected,
            "agent_tooling_server_launch_rejected",
            "serverLaunchRejected",
        ),
    }
}

#[test]
fn agent_tooling_refusals_preserve_distinct_stable_codes_and_safe_wire_shape() {
    let reasons = [
        AgentToolingRejection::Denied,
        AgentToolingRejection::RetrievalWithDocumentEdge,
        AgentToolingRejection::StaleGrant,
        AgentToolingRejection::TimedOut,
        AgentToolingRejection::Cancelled,
        AgentToolingRejection::RejectedResult,
        AgentToolingRejection::PathRejected,
        AgentToolingRejection::OidRejected,
        AgentToolingRejection::RangeRejected,
        AgentToolingRejection::ModelUnavailable,
        AgentToolingRejection::ModelRejected,
        AgentToolingRejection::LimitExceeded,
        AgentToolingRejection::ProtocolRejected,
        AgentToolingRejection::StreamRejected { cause: AgentStreamRejection::RecordNotJson },
        AgentToolingRejection::ServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected,
    ];
    let match_driven_count =
        ERROR_CODES.iter().filter(|code| code.starts_with(TOOLING_CODE_PREFIX)).count();
    assert!(match_driven_count > 0);
    assert_eq!(reasons.len(), match_driven_count);

    let mut codes = HashSet::new();
    let mut seen_mappings: Vec<(IpcRefusal, &'static str)> = Vec::new();
    for reason in reasons {
        let (expected_reason, code, wire_reason) = expected(reason);
        let error = Error::AgentTooling { reason };
        let mapped = refusal(&error).expect("agent tooling refusal must be mapped");
        assert_eq!(IpcAgentToolingRefusal::from(&reason), expected_reason);
        assert_eq!(mapped, IpcRefusal::AgentTooling { reason: expected_reason });
        assert_eq!(error.code(), code);
        assert_eq!(expected_reason.code(), code);
        assert!(mapped.matches_code(code));
        for (prior, prior_code) in &seen_mappings {
            assert!(!mapped.matches_code(prior_code));
            assert!(!prior.matches_code(code));
        }
        assert!(codes.insert(code));

        let wire = serde_json::to_value(&mapped).expect("refusal serializes");
        assert_eq!(wire, json!({"kind": TOOLING_KIND, "reason": wire_reason}));
        assert_eq!(
            serde_json::from_value::<IpcRefusal>(wire).expect("refusal deserializes"),
            mapped
        );
        seen_mappings.push((mapped, code));
    }
    assert_eq!(codes.len(), match_driven_count);
}
