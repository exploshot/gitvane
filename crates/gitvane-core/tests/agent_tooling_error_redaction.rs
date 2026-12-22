use gitvane_core::agent_tooling::redact_agent_tooling_error;
use shared_errors::{AgentToolingRejection, Error};

#[test]
fn redacts_other_errors_to_denied() {
    let redacted = redact_agent_tooling_error(Error::Git {
        operation: "agent tool",
        detail: "internal failure".to_owned(),
    });

    assert!(matches!(&redacted, Error::AgentTooling { reason: AgentToolingRejection::Denied }));
    assert_eq!(redacted.to_string(), "agent tooling refused: agent tool call was denied");
}
