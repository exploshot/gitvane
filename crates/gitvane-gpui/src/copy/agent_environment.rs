pub fn agent_pool_row_meta(tool: &str, cap: usize, enabled: bool) -> String {
    if enabled {
        super::agent_pool_enabled(tool, cap)
    } else {
        super::agent_pool_disabled(tool, cap)
    }
}

pub fn agent_env_approval(approved: bool) -> &'static str {
    if approved {
        super::AGENT_ENV_APPROVED.as_str()
    } else {
        super::AGENT_ENV_NOT_APPROVED.as_str()
    }
}
pub fn agent_env_approval_line(label: &str, value: &str) -> String {
    format!("{label}: {value}")
}
