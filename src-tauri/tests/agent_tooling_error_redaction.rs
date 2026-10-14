use ngg::agent_tooling_commands::safe_error;
use ngg::error::IpcErrorCode;
use shared_errors::{AgentToolingRejection, Error};

const INTERNAL_OPERATION: &str = "agent tool";
const INTERNAL_DETAIL: &str = "internal failure";
const SAFE_ERROR_CODE: IpcErrorCode = IpcErrorCode::AgentToolingStaleGrant;
const DENIED_ERROR_CODE: IpcErrorCode = IpcErrorCode::AgentToolingDenied;

#[test]
fn tauri_caller_preserves_safe_errors_and_denies_internal_errors() {
    let safe_input = Error::AgentTooling { reason: AgentToolingRejection::StaleGrant };
    let expected_safe_message = safe_input.to_string();
    let safe_ipc_error = safe_error(safe_input);
    assert_eq!(safe_ipc_error.code, SAFE_ERROR_CODE);
    assert_eq!(safe_ipc_error.message, expected_safe_message);

    let internal_error =
        Error::Git { operation: INTERNAL_OPERATION, detail: INTERNAL_DETAIL.to_owned() };
    let denied_error = Error::AgentTooling { reason: AgentToolingRejection::Denied };
    let expected_denied_message = denied_error.to_string();
    let denied_ipc_error = safe_error(internal_error);
    assert_eq!(denied_ipc_error.code, DENIED_ERROR_CODE);
    assert_eq!(denied_ipc_error.message, expected_denied_message);
}
