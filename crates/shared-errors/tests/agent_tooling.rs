use shared_errors::{
    AgentStreamEnding, AgentStreamField, AgentStreamRecord, AgentStreamRejection,
    AgentStreamTransition, AgentToolingRejection, CLI_EVENT_DIGEST_BYTES, CliEventDigest,
    ERROR_CODES, Error, ErrorClass,
};

const EXPECTED_TOOLING_REJECTIONS: usize = 16;
const SENSITIVE_VALUES: [&str; 3] = ["token=secret", "cli-event-secret", "mcp-payload-secret"];

fn expected(reason: AgentToolingRejection) -> (&'static str, ErrorClass) {
    match reason {
        AgentToolingRejection::Denied => ("agent_tooling_denied", ErrorClass::Refused),
        AgentToolingRejection::RetrievalWithDocumentEdge => {
            ("agent_tooling_retrieval_with_document_edge", ErrorClass::Refused)
        }
        AgentToolingRejection::StaleGrant => ("agent_tooling_stale_grant", ErrorClass::Conflict),
        AgentToolingRejection::TimedOut => ("agent_tooling_timed_out", ErrorClass::Refused),
        AgentToolingRejection::Cancelled => ("agent_tooling_cancelled", ErrorClass::Refused),
        AgentToolingRejection::RejectedResult => {
            ("agent_tooling_rejected_result", ErrorClass::Refused)
        }
        AgentToolingRejection::PathRejected => {
            ("agent_tooling_path_rejected", ErrorClass::InvalidInput)
        }
        AgentToolingRejection::OidRejected => {
            ("agent_tooling_oid_rejected", ErrorClass::InvalidInput)
        }
        AgentToolingRejection::RangeRejected => {
            ("agent_tooling_range_rejected", ErrorClass::InvalidInput)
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
        AgentToolingRejection::StreamRejected { .. } => {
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

const EXPECTED_STREAM_CAUSES: usize = 11;
const STREAM_REJECTED_CODE: &str = "agent_tooling_stream_rejected";
const DIGEST_BYTE: u8 = 0xab;
const DIGEST_HEX_PAIR: &str = "ab";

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
fn every_stream_rejection_cause_names_its_site_under_one_stable_code() {
    let causes = stream_causes();
    assert_eq!(causes.len(), EXPECTED_STREAM_CAUSES);
    let mut rendered_causes = std::collections::HashSet::new();
    for (cause, site) in causes {
        let error = Error::AgentTooling { reason: AgentToolingRejection::StreamRejected { cause } };
        assert_eq!(error.code(), STREAM_REJECTED_CODE);
        assert_eq!(error.class(), ErrorClass::Refused);
        let rendered = error.to_string();
        assert!(rendered.contains(site), "{rendered} does not name {site}");
        assert!(rendered_causes.insert(rendered));
    }
    assert_eq!(rendered_causes.len(), EXPECTED_STREAM_CAUSES);
}

#[test]
fn every_stream_record_kind_round_trips_its_wire_name() {
    assert_eq!(AgentStreamRecord::ALL.len(), 13);
    let mut names = std::collections::HashSet::new();
    for record in AgentStreamRecord::ALL {
        assert!(names.insert(record.as_str()));
        if record != AgentStreamRecord::Unclassified {
            assert_eq!(AgentStreamRecord::classify(record.as_str()), record);
        }
    }
    assert_eq!(AgentStreamRecord::classify("future.record"), AgentStreamRecord::Unclassified);
}

#[test]
fn every_stream_transition_and_ending_renders_distinctly() {
    let transitions = [
        AgentStreamTransition::BeforeStart,
        AgentStreamTransition::RepeatedStart,
        AgentStreamTransition::SessionMismatch,
        AgentStreamTransition::AfterTerminal,
        AgentStreamTransition::AfterRejection,
        AgentStreamTransition::WhileWaitingForAccount,
    ]
    .map(|transition| transition.to_string());
    let endings = [
        AgentStreamEnding::NotStarted,
        AgentStreamEnding::WithoutTerminal,
        AgentStreamEnding::AfterRejection,
        AgentStreamEnding::Unsuccessful,
        AgentStreamEnding::Successful,
        AgentStreamEnding::WithoutCompletedTurn,
        AgentStreamEnding::WithoutReply,
    ]
    .map(|ending| ending.to_string());
    assert_eq!(transitions.len(), 6);
    assert_eq!(endings.len(), 7);
    let distinct = |items: &[String]| items.iter().collect::<std::collections::HashSet<_>>().len();
    assert_eq!(distinct(&transitions), transitions.len());
    assert_eq!(distinct(&endings), endings.len());
}

#[test]
fn cli_event_digest_renders_lowercase_hex_only() {
    let rendered = CliEventDigest::new([DIGEST_BYTE; CLI_EVENT_DIGEST_BYTES]).to_string();
    assert_eq!(rendered.len(), CLI_EVENT_DIGEST_BYTES * 2);
    assert_eq!(rendered, DIGEST_HEX_PAIR.repeat(CLI_EVENT_DIGEST_BYTES));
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
