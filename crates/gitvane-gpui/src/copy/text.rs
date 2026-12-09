pub fn labelled(label: impl std::fmt::Display, value: impl std::fmt::Display) -> String {
    format!("{label}: {value}")
}

pub fn unavailable_account(connection_id: &str) -> String {
    format!("{connection_id} ({})", super::UNAVAILABLE_ACCOUNT)
}

pub fn model_cli_missing(name: &str) -> String {
    format!(
        "{name} {}{}{}",
        super::MODEL_CLI_MISSING,
        super::MODEL_SEPARATOR,
        super::MODEL_INSTALL_GUIDANCE
    )
}

pub fn model_disabled_running(running: usize) -> String {
    format!(
        "{}{}{}",
        super::EFFECT_DISABLED,
        super::MODEL_SEPARATOR,
        super::model_count(running, super::MODEL_RUNNING)
    )
}

pub fn settings_path_code(path: impl std::fmt::Display, code: &str) -> String {
    format!("{path}:{code}")
}

pub fn settings_invalid_detail(
    path: impl std::fmt::Display,
    line: Option<u32>,
    reason: &str,
) -> String {
    match line {
        Some(line) => format!("{path}:{line}: {reason}"),
        None => format!("{path}: {reason}"),
    }
}
