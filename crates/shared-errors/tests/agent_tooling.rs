use shared_errors::{
    AgentStreamEnding, AgentStreamField, AgentStreamRecord, AgentStreamRejection,
    AgentStreamTransition, AgentToolingRejection, CLI_EVENT_DIGEST_BYTES, CliEventDigest, Error,
};

const EXPECTED_TOOLING_REJECTIONS: usize = 22;
const SENSITIVE_VALUES: [&str; 3] = ["token=secret", "cli-event-secret", "mcp-payload-secret"];

#[test]
fn agent_tooling_errors_expose_no_token_cli_event_or_mcp_payload() {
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
        AgentToolingRejection::ModelRejected,
        AgentToolingRejection::ModelUnavailable,
        AgentToolingRejection::LimitExceeded,
        AgentToolingRejection::ProtocolRejected,
        AgentToolingRejection::StreamRejected { cause: AgentStreamRejection::RecordNotJson },
        AgentToolingRejection::ServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected,
        AgentToolingRejection::CallNotWaiting,
        AgentToolingRejection::HostProfileRequired,
        AgentToolingRejection::HostKeyCredentialInvalid,
        AgentToolingRejection::HostKeyProgramUnsupported,
        AgentToolingRejection::HostKeyConfigurationRejected,
        AgentToolingRejection::KeyAccountAnswerRequired,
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

const EXPECTED_STREAM_CAUSES: usize = 12;
const DIGEST_BYTE: u8 = 0xab;
fn stream_causes() -> Vec<(AgentStreamRejection, &'static str)> {
    vec![
        (AgentStreamRejection::RecordSize, "record size limit"),
        (AgentStreamRejection::RecordNotJson, "not JSON"),
        (AgentStreamRejection::StreamLimit, "record or byte limit"),
        (
            AgentStreamRejection::Field {
                record: AgentStreamRecord::ThreadStarted,
                field: AgentStreamField::ThreadId,
            },
            "thread.started record field thread_id is missing or invalid",
        ),
        (
            AgentStreamRejection::OutOfRange {
                record: AgentStreamRecord::TurnCompleted,
                field: AgentStreamField::InputTokens,
            },
            "turn.completed record field input_tokens is out of range",
        ),
        (
            AgentStreamRejection::Transition {
                record: AgentStreamRecord::TurnStarted,
                transition: AgentStreamTransition::AfterTerminal,
            },
            "turn.started record arrived after the terminal record",
        ),
        (
            AgentStreamRejection::EventCount { record: AgentStreamRecord::TurnStarted },
            "turn.started record does not map to exactly one event",
        ),
        (
            AgentStreamRejection::Ending { ending: AgentStreamEnding::WithoutTerminal },
            "stream ended without a terminal record",
        ),
        (AgentStreamRejection::SessionMissing, "no session"),
        (AgentStreamRejection::BuiltInTool, "one of its own tools"),
        (AgentStreamRejection::ResumeWithoutLimit, "no account limit is pending"),
        (
            AgentStreamRejection::UnknownEvent {
                sha256: CliEventDigest::new([DIGEST_BYTE; CLI_EVENT_DIGEST_BYTES]),
            },
            "unknown event sha256:abab",
        ),
    ]
}

#[test]
fn stream_rejection_causes_expose_no_cli_event_payload() {
    let causes = stream_causes();
    assert_eq!(causes.len(), EXPECTED_STREAM_CAUSES);
    for (cause, _) in causes {
        let rendered =
            Error::AgentTooling { reason: AgentToolingRejection::StreamRejected { cause } }
                .to_string();
        for secret in SENSITIVE_VALUES {
            assert!(!rendered.contains(secret));
        }
    }
}
