use shared_errors::AutomaticFetchQuestion;
use shared_types::text_safety::escape_control;

pub fn automatic_fetch_paused(
    repository: &str,
    remote: &str,
    reason: Option<&str>,
    hand_fetch_helps: bool,
) -> String {
    let reason = reason.map(|reason| format!(": {reason}")).into_iter().collect::<String>();
    let next_step = if hand_fetch_helps {
        super::MESSAGES_FETCH_BY_HAND
    } else {
        super::MESSAGES_CHECK_HOST_KEY
    };
    super::messages_fetch_paused(repository, remote, reason, next_step)
}

const PASSWORD_MANAGER_MARKER: &str = "1password";

pub fn automatic_fetch_question_detail(question: &AutomaticFetchQuestion) -> String {
    let mut lines = vec![escape_control(&question.address)];
    if let Some(agent) = &question.agent {
        lines.push(if agent.to_ascii_lowercase().contains(PASSWORD_MANAGER_MARKER) {
            super::MESSAGES_1PASSWORD_ASKS.to_owned()
        } else {
            super::messages_agent_asks(escape_control(agent))
        });
    }
    if let Some(command) = &question.command {
        lines.push(super::messages_remote_command(escape_control(command)));
    }
    if let Some(route) = &question.route {
        lines.push(super::messages_ssh_route(escape_control(route)));
    }
    lines.join("\n")
}

pub fn repository_source(source: &str, label: &str) -> String {
    format!("{source} · {label}")
}
