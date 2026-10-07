use ngg::agent_run_commands::PoolHistoryRetentionInput;
use ngg::error::{IpcError, IpcErrorCode};
use serde_json::json;
use shared_types::agent_history::PoolHistoryRetentionSettings;

const TERMINAL_RUN_AGE_MS: i64 = 60_000;
const MAX_TERMINAL_RUNS: u32 = 5;
const CAPACITY_SAMPLE_LIMIT: u32 = 2;
const OVERSIZE_RETENTION_INPUT_BYTES: usize = 1_024;
const RETENTION_INPUT_MAX_BYTES: usize = 512;

#[test]
fn retention_input_accepts_settings_and_reports_typed_invalid_payload() {
    let valid = json!({
        "terminalRunAgeMs": TERMINAL_RUN_AGE_MS,
        "maxTerminalRuns": MAX_TERMINAL_RUNS,
        "bindingAgeMs": null,
        "maxBindings": null,
        "capacitySampleLimit": CAPACITY_SAMPLE_LIMIT,
    });
    let input: PoolHistoryRetentionInput =
        serde_json::from_value(json!(valid.to_string())).expect("serialized IPC input");
    assert!(serde_json::from_value::<PoolHistoryRetentionInput>(valid).is_err());
    assert_eq!(
        input.into_settings().expect("typed setting"),
        PoolHistoryRetentionSettings {
            terminal_run_age_ms: TERMINAL_RUN_AGE_MS,
            max_terminal_runs: MAX_TERMINAL_RUNS,
            binding_age_ms: None,
            max_bindings: None,
            capacity_sample_limit: CAPACITY_SAMPLE_LIMIT,
        }
    );

    let malformed = json!({
        "terminalRunAgeMs": "invalid",
        "maxTerminalRuns": MAX_TERMINAL_RUNS,
        "bindingAgeMs": null,
        "maxBindings": null,
        "capacitySampleLimit": CAPACITY_SAMPLE_LIMIT,
    });
    let malformed: PoolHistoryRetentionInput = serde_json::from_value(json!(malformed.to_string()))
        .expect("malformed settings reach typed handler");
    let error = malformed.into_settings().expect_err("invalid setting");
    assert_eq!(IpcError::from(error).code, IpcErrorCode::AgentHistoryInvalidRetentionSettings);
}

#[test]
fn retention_input_rejects_oversized_valid_json() {
    let valid = json!({
        "terminalRunAgeMs": TERMINAL_RUN_AGE_MS,
        "maxTerminalRuns": MAX_TERMINAL_RUNS,
        "bindingAgeMs": null,
        "maxBindings": null,
        "capacitySampleLimit": CAPACITY_SAMPLE_LIMIT,
    });
    let payload = format!("{}{}", valid, " ".repeat(OVERSIZE_RETENTION_INPUT_BYTES));
    assert!(payload.len() > RETENTION_INPUT_MAX_BYTES);
    assert!(serde_json::from_str::<PoolHistoryRetentionSettings>(&payload).is_ok());
    let input: PoolHistoryRetentionInput =
        serde_json::from_value(json!(payload)).expect("raw text reaches typed handler");
    let error = input.into_settings().expect_err("oversized valid input");
    assert_eq!(IpcError::from(error).code, IpcErrorCode::AgentHistoryInvalidRetentionSettings);
}
