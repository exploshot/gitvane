use ngg::error::{IpcError, IpcErrorCode};
use serde_json::json;
use shared_types::agent_history::PoolHistoryRetentionSettings;

const TERMINAL_RUN_AGE_MS: i64 = 60_000;
const MAX_TERMINAL_RUNS: u32 = 5;
const CAPACITY_SAMPLE_LIMIT: u32 = 2;
const EXTRA_WHITESPACE_BYTES: usize = 1_024;

fn valid_settings() -> PoolHistoryRetentionSettings {
    PoolHistoryRetentionSettings {
        terminal_run_age_ms: TERMINAL_RUN_AGE_MS,
        max_terminal_runs: MAX_TERMINAL_RUNS,
        binding_age_ms: None,
        max_bindings: None,
        capacity_sample_limit: CAPACITY_SAMPLE_LIMIT,
    }
}

#[test]
fn retention_input_accepts_typed_settings_and_rejects_string_payload() {
    let valid = json!({
        "terminalRunAgeMs": TERMINAL_RUN_AGE_MS,
        "maxTerminalRuns": MAX_TERMINAL_RUNS,
        "bindingAgeMs": null,
        "maxBindings": null,
        "capacitySampleLimit": CAPACITY_SAMPLE_LIMIT,
    });
    let parsed: PoolHistoryRetentionSettings =
        serde_json::from_value(valid.clone()).expect("typed IPC setting");
    assert_eq!(
        store::validate_pool_history_retention(parsed).expect("valid setting"),
        valid_settings()
    );
    assert!(
        serde_json::from_value::<PoolHistoryRetentionSettings>(json!(valid.to_string())).is_err()
    );
}

#[test]
fn retention_input_rejects_out_of_range_settings() {
    let invalid = PoolHistoryRetentionSettings { max_bindings: Some(0), ..valid_settings() };
    let error = store::validate_pool_history_retention(invalid).expect_err("invalid setting");
    assert_eq!(IpcError::from(error).code, IpcErrorCode::AgentHistoryInvalidRetentionSettings);
}

#[test]
fn retention_input_uses_field_bounds_instead_of_json_length() {
    let payload = format!("{}{}", json!(valid_settings()), " ".repeat(EXTRA_WHITESPACE_BYTES));
    let parsed: PoolHistoryRetentionSettings =
        serde_json::from_str(&payload).expect("whitespace does not change the typed value");
    assert_eq!(
        store::validate_pool_history_retention(parsed).expect("valid setting"),
        valid_settings()
    );
}
