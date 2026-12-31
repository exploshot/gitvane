use super::{
    MODEL_ANTIGRAVITY_ADDRESS, MODEL_ANTIGRAVITY_MACHINE, MODEL_ANTIGRAVITY_NAME,
    MODEL_ANTIGRAVITY_PREPARING, MODEL_ANTIGRAVITY_STARTING, MODEL_CLAUDE_NAME, MODEL_CODEX_NAME,
    MODEL_COOLING, MODEL_NOT_SIGNED_IN,
};

use crate::symbols::DOT_SEPARATOR;
use gitvane_core::vm_sign_in::SignInStep;
use shared_types::account_registry::{AccountProfile, AccountToolKind, RunSpendingLimit};

pub fn antigravity_step(step: Option<SignInStep>) -> ::texts::Text {
    match step {
        None => MODEL_ANTIGRAVITY_STARTING,
        Some(SignInStep::GuestImage) => MODEL_ANTIGRAVITY_PREPARING,
        Some(SignInStep::VirtualMachine) => MODEL_ANTIGRAVITY_MACHINE,
        Some(SignInStep::Address) => MODEL_ANTIGRAVITY_ADDRESS,
    }
}

pub fn sign_in_title(tool: AccountToolKind) -> String {
    super::model_sign_in_title(tool_name(tool))
}

pub fn sign_in_sentence(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => super::MODEL_SIGN_IN_CLAUDE.as_str(),
        AccountToolKind::Codex => super::MODEL_SIGN_IN_CODEX.as_str(),
        AccountToolKind::Antigravity => super::MODEL_SIGN_IN_ANTIGRAVITY.as_str(),
    }
}

pub fn sign_in_code_field(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => super::MODEL_CODE_ANTHROPIC.as_str(),
        AccountToolKind::Codex => super::MODEL_CODE_OPENAI.as_str(),
        AccountToolKind::Antigravity => super::MODEL_CODE_GOOGLE.as_str(),
    }
}

pub fn sign_in_done(tool: AccountToolKind) -> String {
    super::model_connected(tool_name(tool))
}

pub fn sign_in_plan(number: usize, name: &str) -> String {
    if name.is_empty() { super::model_plan_number(number) } else { name.to_owned() }
}

pub fn sign_in_minutes_left(minutes: u64) -> String {
    match minutes {
        0 => super::MODEL_CODE_EXPIRED.to_owned(),
        _ => super::model_code_minutes_left(minutes),
    }
}

pub fn model_vm_sign_ins(count: usize) -> String {
    match count {
        0 => MODEL_NOT_SIGNED_IN.to_owned(),
        count => super::model_sign_in_count(count),
    }
}

pub fn tool_name(tool: AccountToolKind) -> ::texts::Text {
    match tool {
        AccountToolKind::ClaudeCode => MODEL_CLAUDE_NAME,
        AccountToolKind::Codex => MODEL_CODEX_NAME,
        AccountToolKind::Antigravity => MODEL_ANTIGRAVITY_NAME,
    }
}

pub fn run_account_name(account: &AccountProfile, unavailable: Option<&'static str>) -> String {
    let tool = tool_name(account.tool);
    let mut parts = vec![account.label.as_str()];
    parts.extend((account.label != tool).then_some(tool.as_str()));
    parts.extend(account.paid_by_key().then_some(super::RUN_ACCOUNT_PAID_BY_KEY.as_str()));
    parts.extend(unavailable);
    parts.join(DOT_SEPARATOR)
}

pub fn model_run_limit(limit: RunSpendingLimit) -> String {
    super::model_run_limit_line(limit)
}

pub fn model_cooling(time: &str, estimated: bool) -> String {
    if estimated { format!("{MODEL_COOLING} ~{time}") } else { format!("{MODEL_COOLING} {time}") }
}

pub fn model_capacity(free: usize) -> String {
    match free {
        0 => super::MODEL_NO_FREE_SLOT.to_owned(),
        free => super::model_free_slots(free),
    }
}

pub fn model_count(count: usize, noun: &str) -> String {
    format!("{count} {noun}")
}
