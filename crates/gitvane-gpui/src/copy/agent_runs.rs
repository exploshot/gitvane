use super::{COMMON_AGENTS, COMMON_NOT_ALLOWED};

use crate::model::RunAccount;
use crate::symbols::DOT_SEPARATOR;
use workspace_runtime::tool_permissions::{ToolGroup, ToolPermission};

const GROUPED_FROM: u64 = 1_000;
const MILLION: u64 = 1_000_000;

pub fn agent_runs_tokens(tokens: u64) -> String {
    if tokens < GROUPED_FROM {
        return super::agent_runs_token_count(tokens);
    }
    super::agent_runs_tokens_grouped(super::group_thousands(tokens))
}

pub fn agent_runs_tokens_short(tokens: u64) -> String {
    if tokens < MILLION {
        return agent_runs_tokens(tokens);
    }
    super::agent_runs_tokens_millions(super::decimal(tokens as f64 / MILLION as f64, 1))
}

pub fn agent_runs_cost_usd(micros: u64) -> String {
    const MICROS_PER_DOLLAR: u64 = 1_000_000;
    const MICROS_PER_CENT: u64 = 10_000;
    let dollars = micros / MICROS_PER_DOLLAR;
    let cents = (micros % MICROS_PER_DOLLAR) / MICROS_PER_CENT;
    let separator = super::FORMAT_DECIMAL_SEPARATOR.as_str();
    format!("${dollars}{separator}{cents:02}")
}

pub fn agent_run_event(title: &str, state: &str) -> String {
    format!("{title}: {}", state.to_lowercase())
}

pub fn agent_runs_short_title(kind: &str, short_id: &str) -> String {
    format!("{kind} {short_id}")
}

fn agent_mark_hint(line: String, day: Option<&str>) -> String {
    match day {
        Some(day) => format!("{line}, {day}\n{}", super::AGENT_MARK_OPEN),
        None => format!("{line}\n{}", super::AGENT_MARK_OPEN),
    }
}

pub fn agent_mark_written(program: &str, run: &str, day: Option<&str>) -> String {
    agent_mark_hint(super::agent_mark_written_line(program, run), day)
}

pub fn agent_mark_changed(run: &str, day: Option<&str>) -> String {
    agent_mark_hint(
        format!("{}\n{}", super::AGENT_MARK_CHANGED_LINE, super::agent_mark_run_line(run)),
        day,
    )
}

pub fn agent_runs_failure_with_detail(label: &str, detail: &str) -> String {
    format!("{label}: {detail}")
}

pub fn agent_vendor_name(vendor: &str) -> &str {
    match vendor {
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "google" => "Google",
        named => named,
    }
}

pub const AGENT_RUN_FACT_REPOSITORY: &str = "Repository";
pub const AGENT_RUN_FACT_WORKTREE: &str = "Worktree";
pub const AGENT_RUN_FACT_FLOW: &str = "Flow";

pub fn agent_runs_lease_holder(owner: &str, task: &str) -> String {
    format!("{owner}{DOT_SEPARATOR}{task}")
}

pub fn agent_runs_worktree_fact(path: &str, availability: &str) -> String {
    format!("{path}{DOT_SEPARATOR}{availability}")
}

pub fn account_run_limits<'a>(accounts: impl Iterator<Item = &'a RunAccount>) -> String {
    let lines: Vec<String> = accounts
        .filter_map(|account| {
            let limit = super::model_run_limit(account.limit?);
            Some(format!("{}: {limit}.", account.name))
        })
        .collect();
    lines.join(" ")
}

pub fn agent_access_repository(name: &str) -> String {
    format!("Repository: {name}")
}

pub const AGENT_TOOLS_ABOUT: &[::texts::Text] = &[
    super::AGENT_TOOLS_ABOUT_0,
    super::AGENT_TOOLS_ABOUT_1,
    super::AGENT_TOOLS_ABOUT_2,
    super::AGENT_TOOLS_ABOUT_3,
];

pub fn agent_notes_choice(allowed: bool) -> &'static str {
    match allowed {
        true => super::COMMON_ON.as_str(),
        false => super::COMMON_OFF.as_str(),
    }
}

pub fn agent_tool_group(group: ToolGroup) -> &'static str {
    match group {
        ToolGroup::Read => super::AGENT_TOOL_GROUP_READ.as_str(),
        ToolGroup::Worktree => super::AGENT_TOOL_GROUP_WORKTREE.as_str(),
        ToolGroup::Reviews => "Reviews",
        ToolGroup::Tickets => "Tickets",
        ToolGroup::Delivery => super::AGENT_TOOL_GROUP_DELIVERY.as_str(),
    }
}

pub fn agent_tool_permission(permission: ToolPermission) -> &'static str {
    match permission {
        ToolPermission::Allowed => super::COMMON_ALLOWED.as_str(),
        ToolPermission::AskMe => super::AGENT_PERMISSION_ASK.as_str(),
        ToolPermission::NotAllowed => COMMON_NOT_ALLOWED.as_str(),
    }
}

pub fn agents_tab(needs_you: usize) -> String {
    match needs_you {
        0 => COMMON_AGENTS.to_owned(),
        count => format!("{COMMON_AGENTS} ({count})"),
    }
}
pub const AGENT_RUN_USER_LAYER_ABOUT: &[::texts::Text] = &[super::AGENT_RUN_USER_LAYER_ABOUT_0];

pub fn agent_runs_publish_uncommitted(files: &[String]) -> String {
    super::agent_runs_uncommitted_files(agent_runs_named_files(files))
}

pub fn agent_runs_publish_ignored(files: &[String]) -> String {
    super::agent_runs_ignored_files(agent_runs_named_files(files))
}

fn agent_runs_named_files(files: &[String]) -> String {
    let named: Vec<&str> = files.iter().take(AGENT_RUNS_NAMED_FILES).map(String::as_str).collect();
    let more = files.len().saturating_sub(named.len());
    let named = named.join(", ");
    if more == 0 { named } else { super::agent_runs_files_and_more(named, more) }
}
const AGENT_RUNS_NAMED_FILES: usize = 5;

pub fn agent_runs_earlier_changes(run: &str) -> String {
    super::agent_runs_earlier_kept(run)
}

pub fn agent_runs_partial_steps(count: usize) -> String {
    super::agent_runs_first_steps(count)
}

pub fn agent_runs_partial_artifacts(count: usize) -> String {
    super::agent_runs_first_artifacts(count)
}

pub fn agent_runs_dropped_lines(count: usize) -> String {
    super::agent_runs_lines_dropped(count)
}

pub fn agent_runs_log_file(name: &str, size_bytes: u64) -> String {
    format!("{name}{DOT_SEPARATOR}{size_bytes} B")
}

pub fn agent_runs_artifact_meta(size_bytes: u64, age: &str) -> String {
    format!("{size_bytes} B{DOT_SEPARATOR}{age}")
}

pub fn agent_runs_egress_denial(host: &str, port: Option<u16>, reason: &str, count: u64) -> String {
    match port {
        Some(port) => {
            format!("{host}:{port}{DOT_SEPARATOR}{reason}{DOT_SEPARATOR}{count}x")
        }
        None => format!("{host}{DOT_SEPARATOR}{reason}{DOT_SEPARATOR}{count}x"),
    }
}

pub fn agent_runs_egress_allowed(host: &str, status: Option<u16>, elapsed_ms: u64) -> String {
    let taken = format!("{elapsed_ms} ms");
    match status {
        Some(status) => format!("{host}{DOT_SEPARATOR}{status}{DOT_SEPARATOR}{taken}"),
        None => format!("{host}{DOT_SEPARATOR}{taken}"),
    }
}

pub fn agent_runs_egress_overflow(count: u64) -> String {
    super::common_more_not_shown(count)
}
