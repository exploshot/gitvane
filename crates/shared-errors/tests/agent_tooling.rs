use shared_errors::{AgentToolingRejection, ERROR_CODES, Error, ErrorClass};

const EXPECTED_TOOLING_REJECTIONS: usize = 13;
const SENSITIVE_VALUES: [&str; 3] = ["token=secret", "cli-event-secret", "mcp-payload-secret"];

fn expected(reason: AgentToolingRejection) -> (&'static str, ErrorClass) {
    match reason {
        AgentToolingRejection::Denied => ("agent_tooling_denied", ErrorClass::Refused),
        AgentToolingRejection::StaleGrant => ("agent_tooling_stale_grant", ErrorClass::Conflict),
        AgentToolingRejection::TimedOut => ("agent_tooling_timed_out", ErrorClass::Refused),
        AgentToolingRejection::Cancelled => ("agent_tooling_cancelled", ErrorClass::Refused),
        AgentToolingRejection::RejectedResult => {
            ("agent_tooling_rejected_result", ErrorClass::Refused)
        }
        AgentToolingRejection::PathRejected => {
            ("agent_tooling_path_rejected", ErrorClass::InvalidInput)
        }
        AgentToolingRejection::ModelRejected => {
            ("agent_tooling_model_rejected", ErrorClass::InvalidInput)
        }
        AgentToolingRejection::ModelUnavailable => {
            ("agent_tooling_model_unavailable", ErrorClass::Refused)
        }
        AgentToolingRejection::LimitExceeded => {
            ("agent_tooling_limit_exceeded", ErrorClass::Refused)
        }
        AgentToolingRejection::ProtocolRejected => {
            ("agent_tooling_protocol_rejected", ErrorClass::Refused)
        }
        AgentToolingRejection::StreamRejected => {
            ("agent_tooling_stream_rejected", ErrorClass::Refused)
        }
        AgentToolingRejection::ServerActivationRejected => {
            ("agent_tooling_server_activation_rejected", ErrorClass::Refused)
        }
        AgentToolingRejection::ServerLaunchRejected => {
            ("agent_tooling_server_launch_rejected", ErrorClass::Refused)
        }
    }
}

#[test]
fn every_agent_tooling_rejection_has_a_distinct_code_and_class() {
    let reasons = [
        AgentToolingRejection::Denied,
        AgentToolingRejection::StaleGrant,
        AgentToolingRejection::TimedOut,
        AgentToolingRejection::Cancelled,
        AgentToolingRejection::RejectedResult,
        AgentToolingRejection::PathRejected,
        AgentToolingRejection::ModelRejected,
        AgentToolingRejection::ModelUnavailable,
        AgentToolingRejection::LimitExceeded,
        AgentToolingRejection::ProtocolRejected,
        AgentToolingRejection::StreamRejected,
        AgentToolingRejection::ServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected,
    ];
    let mapped_count = ERROR_CODES.iter().filter(|code| code.starts_with("agent_tooling_")).count();
    assert!(mapped_count > 0);
    assert_eq!(reasons.len(), EXPECTED_TOOLING_REJECTIONS);
    assert_eq!(reasons.len(), mapped_count);
    let mut codes = std::collections::HashSet::new();
    for reason in reasons {
        let (code, class) = expected(reason);
        let error = Error::AgentTooling { reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert!(codes.insert(code));
    }
    assert_eq!(codes.len(), mapped_count);
}

#[test]
fn agent_tooling_errors_expose_no_token_cli_event_or_mcp_payload() {
    let reasons = [
        AgentToolingRejection::Denied,
        AgentToolingRejection::StaleGrant,
        AgentToolingRejection::TimedOut,
        AgentToolingRejection::Cancelled,
        AgentToolingRejection::RejectedResult,
        AgentToolingRejection::PathRejected,
        AgentToolingRejection::ModelRejected,
        AgentToolingRejection::ModelUnavailable,
        AgentToolingRejection::LimitExceeded,
        AgentToolingRejection::ProtocolRejected,
        AgentToolingRejection::StreamRejected,
        AgentToolingRejection::ServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected,
    ];
    assert_eq!(reasons.len(), EXPECTED_TOOLING_REJECTIONS);
    assert!(!SENSITIVE_VALUES.is_empty());
    for reason in reasons {
        let rendered = Error::AgentTooling { reason }.to_string();
        assert!(!rendered.is_empty());
        for secret in SENSITIVE_VALUES {
            assert!(!rendered.contains(secret));
        }
    }
}
