use std::collections::HashSet;

use serde_json::json;
use shared_errors::{
    AgentRunError, AgentToolingRejection, ConflictAgentRefusal, ERROR_CODES, Error,
};
use shared_types::ipc_refusal::{
    IpcAgentRunRefusal, IpcAgentToolingRefusal, IpcConflictAgentRefusal, IpcRefusal, refusal,
};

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
        assert_eq!(refusal(&error), Some(IpcRefusal::AgentRun { reason: expected }));
        assert_eq!(error.code(), expected.code());
    }
}

const TOOLING_CODE_PREFIX: &str = "agent_tooling_";
const TOOLING_KIND: &str = "agentTooling";

fn expected(reason: AgentToolingRejection) -> (IpcAgentToolingRefusal, &'static str, &'static str) {
    match reason {
        AgentToolingRejection::Denied => {
            (IpcAgentToolingRefusal::Denied, "agent_tooling_denied", "denied")
        }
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
        AgentToolingRejection::StreamRejected => (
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
        AgentToolingRejection::StaleGrant,
        AgentToolingRejection::TimedOut,
        AgentToolingRejection::Cancelled,
        AgentToolingRejection::RejectedResult,
        AgentToolingRejection::PathRejected,
        AgentToolingRejection::ModelUnavailable,
        AgentToolingRejection::ModelRejected,
        AgentToolingRejection::LimitExceeded,
        AgentToolingRejection::ProtocolRejected,
        AgentToolingRejection::StreamRejected,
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
