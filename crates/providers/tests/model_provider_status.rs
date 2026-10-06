use providers::model_provider_status::{
    endpoint_allowed, next_probe_result, terminal_login_command,
};
use shared_errors::Error;
use shared_types::account_registry::AccountToolKind;
use std::path::Path;
use std::time::Duration;
use tokio::task::JoinSet;
use tokio::time::Instant;

const PROBE_DEADLINE: Duration = Duration::from_millis(500);
const SLOW_PROBE: Duration = Duration::from_secs(5);

#[test]
fn endpoint_probe_only_accepts_https_loopback_authorities() {
    let cases: Vec<(&str, bool)> = include_str!("fixtures/model_provider_endpoints.tsv")
        .lines()
        .map(|line| {
            let (url, expected) = line.split_once('\t').expect("fixture columns");
            (url, expected.parse().expect("fixture bool"))
        })
        .collect();
    assert!(!cases.is_empty());
    for (url, expected) in cases {
        assert_eq!(endpoint_allowed(url), expected, "{url}");
    }
}

#[test]
fn terminal_login_commands_use_the_selected_profile() {
    let profile = Path::new("/tmp/model provider's profile");
    assert_eq!(
        terminal_login_command(AccountToolKind::ClaudeCode, profile).expect("terminal command"),
        "/usr/bin/env -i PATH=\"$PATH\" HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CLAUDE_CONFIG_DIR='/tmp/model provider'\\''s profile' claude auth login"
    );
    assert_eq!(
        terminal_login_command(AccountToolKind::Codex, profile).expect("terminal command"),
        "/usr/bin/env -i PATH=\"$PATH\" HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CODEX_HOME='/tmp/model provider'\\''s profile' codex login"
    );
}

#[test]
fn terminal_login_command_uses_vendor_name_for_terminal_path() {
    let command = terminal_login_command(AccountToolKind::Codex, Path::new("/tmp/profile"))
        .expect("terminal command");
    assert!(command.ends_with(" codex login"));
}

#[tokio::test]
async fn completed_probe_is_available_before_a_later_probe_times_out() {
    let mut tasks = JoinSet::new();
    tasks.spawn(async { (0, Ok(true)) });
    tasks.spawn(async {
        tokio::time::sleep(SLOW_PROBE).await;
        (1, Ok(true))
    });
    let deadline = Instant::now() + PROBE_DEADLINE;
    assert!(matches!(
        next_probe_result(&mut tasks, deadline).await.expect("completed"),
        Some((0, Ok(true)))
    ));
    assert!(next_probe_result(&mut tasks, deadline).await.expect("timeout").is_none());
}

#[tokio::test]
async fn failed_account_probe_keeps_its_index_and_error() {
    let mut tasks: JoinSet<(usize, shared_errors::Result<bool>)> = JoinSet::new();
    tasks.spawn(async {
        (4, Err(Error::AgentRun { reason: shared_errors::AgentRunError::Persistence }))
    });
    let result = next_probe_result(&mut tasks, Instant::now() + PROBE_DEADLINE)
        .await
        .expect("snapshot continues");
    assert!(matches!(result, Some((4, Err(Error::AgentRun { .. })))));
}
