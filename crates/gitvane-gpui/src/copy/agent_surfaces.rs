use crate::symbols::DOT_SEPARATOR;
use shared_types::agent_runtime::IsolationClass;

pub const AGENT_PAGE_USAGE_ABOUT: &[::texts::Text] =
    &[super::AGENT_PAGE_USAGE_ABOUT_0, super::AGENT_PAGE_USAGE_ABOUT_1];

pub fn agent_usage_summary(
    runs: u64,
    tokens: Option<u64>,
    cost: Option<String>,
    failed: u64,
) -> String {
    let runs = Some(super::agent_usage_run_count(runs));
    let failed = (failed > 0).then(|| super::common_failed_2(failed));
    [runs, tokens.map(super::agent_runs_tokens_short), cost, failed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(DOT_SEPARATOR)
}

pub fn agent_run_address(host: &str, port: u16) -> String {
    format!("{host}:{port}")
}

pub fn agent_run_runs_in(isolation: IsolationClass) -> &'static str {
    match isolation {
        IsolationClass::MicroVm => super::COMMON_VIRTUAL_MACHINE.as_str(),
        IsolationClass::Host => super::COMMON_THIS_COMPUTER.as_str(),
    }
}

pub fn agent_run_queued_line(kind: &str) -> String {
    format!("{kind}{DOT_SEPARATOR}{}", super::AGENT_RUN_QUEUED_WORD)
}
