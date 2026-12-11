use gitvane_cli::commands::agent_tool::safe_error;
use gitvane_cli::reply::Failure;
use shared_errors::{AgentToolingRejection, Error};

const INTERNAL_OPERATION: &str = "agent tool";
const INTERNAL_DETAIL: &str = "internal failure";
const SAFE_ERROR_CODE: &str = "agent_tooling_stale_grant";
const DENIED_ERROR_CODE: &str = "agent_tooling_denied";

#[test]
fn cli_caller_preserves_safe_errors_and_denies_internal_errors() {
    let safe_input = Error::AgentTooling { reason: AgentToolingRejection::StaleGrant };
    let expected_safe_message = safe_input.to_string();
    let safe_failure: Failure = safe_error(safe_input);
    assert_eq!(safe_failure.code(), SAFE_ERROR_CODE);
    assert_eq!(safe_failure.message(), expected_safe_message);

    let internal_error =
        Error::Git { operation: INTERNAL_OPERATION, detail: INTERNAL_DETAIL.to_owned() };
    let denied_error = Error::AgentTooling { reason: AgentToolingRejection::Denied };
    let expected_denied_message = denied_error.to_string();
    let denied_failure = safe_error(internal_error);
    assert_eq!(denied_failure.code(), DENIED_ERROR_CODE);
    assert_eq!(denied_failure.message(), expected_denied_message);
}
