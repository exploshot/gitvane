use ngg::agent_run_commands::PoolHistoryRetentionInput;
use ngg::error::{IpcError, IpcErrorCode};
use serde_json::json;
use shared_types::agent_history::PoolHistoryRetentionSettings;

const TERMINAL_RUN_AGE_MS: i64 = 60_000;
const MAX_TERMINAL_RUNS: u32 = 5;
const CAPACITY_SAMPLE_LIMIT: u32 = 2;
const OVERSIZE_RETENTION_INPUT_BYTES: usize = 1_024;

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
        serde_json::from_value(valid).expect("structured IPC input");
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

    let malformed: PoolHistoryRetentionInput = serde_json::from_value(json!({
        "terminalRunAgeMs": "invalid",
        "maxTerminalRuns": MAX_TERMINAL_RUNS,
        "bindingAgeMs": null,
        "maxBindings": null,
        "capacitySampleLimit": CAPACITY_SAMPLE_LIMIT,
    }))
    .expect("malformed shape reaches typed handler");
    let error = malformed.into_settings().expect_err("invalid setting");
    assert_eq!(IpcError::from(error).code, IpcErrorCode::AgentHistoryInvalidRetentionSettings);

    let oversized: PoolHistoryRetentionInput = serde_json::from_value(json!({
        "unknown": "x".repeat(OVERSIZE_RETENTION_INPUT_BYTES),
    }))
    .expect("oversized shape reaches typed handler");
    let error = oversized.into_settings().expect_err("oversized setting");
    assert_eq!(IpcError::from(error).code, IpcErrorCode::AgentHistoryInvalidRetentionSettings);
}
