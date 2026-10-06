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
    let claude = Path::new("/opt/vendor/claude");
    let codex = Path::new("/opt/vendor/codex");
    assert_eq!(
        terminal_login_command(AccountToolKind::ClaudeCode, profile, claude)
            .expect("terminal command"),
        "/usr/bin/env -i PATH='/usr/bin:/bin' HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CLAUDE_CONFIG_DIR='/tmp/model provider'\\''s profile' '/opt/vendor/claude' auth login"
    );
    assert_eq!(
        terminal_login_command(AccountToolKind::Codex, profile, codex).expect("terminal command"),
        "/usr/bin/env -i PATH='/usr/bin:/bin' HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CODEX_HOME='/tmp/model provider'\\''s profile' '/opt/vendor/codex' login"
    );
}

#[test]
fn terminal_login_command_rejects_non_absolute_executable() {
    assert!(
        terminal_login_command(
            AccountToolKind::Codex,
            Path::new("/tmp/profile"),
            Path::new("codex"),
        )
        .is_err()
    );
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
    assert_eq!(
        next_probe_result(&mut tasks, deadline).await.expect("completed"),
        Some((0, Ok(true)))
    );
    assert_eq!(next_probe_result(&mut tasks, deadline).await.expect("timeout"), None);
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
