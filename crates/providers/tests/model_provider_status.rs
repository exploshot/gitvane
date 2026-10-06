use providers::model_provider_status::{
    endpoint_allowed, next_probe_result, subscription_authenticated, terminal_login_command,
};
use shared_errors::Error;
use shared_types::account_registry::AccountToolKind;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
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
        "env -i PATH=\"$PATH\" HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CLAUDE_CONFIG_DIR='/tmp/model provider'\\''s profile' claude auth login"
    );
    assert_eq!(
        terminal_login_command(AccountToolKind::Codex, profile).expect("terminal command"),
        "env -i PATH=\"$PATH\" HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CODEX_HOME='/tmp/model provider'\\''s profile' codex login"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn subscription_probe_uses_cli_exit_status_without_reading_profile_files() {
    let directory = tempfile::tempdir().expect("temporary profile");
    let program = directory.path().join("fake-codex");
    std::fs::write(
        &program,
        b"#!/bin/sh\n[ \"$CODEX_HOME\" = \"$HOME\" ] && [ \"$CODEX_HOME\" = \"$XDG_CONFIG_HOME\" ] && [ -d \"$CODEX_HOME\" ] && [ \"$1\" = login ] && [ \"$2\" = status ]\n",
    )
    .expect("fake executable");
    let mut permissions = std::fs::metadata(&program).expect("program metadata").permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&program, permissions).expect("program permissions");
    let ready = subscription_authenticated(AccountToolKind::Codex, directory.path(), &program)
        .await
        .expect("ready status");
    let signed_out = subscription_authenticated(
        AccountToolKind::Codex,
        directory.path(),
        Path::new("/usr/bin/false"),
    )
    .await
    .expect("signed out status");
    assert!(ready);
    assert!(!signed_out);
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
    assert_eq!(next_probe_result(&mut tasks, deadline).await.expect("completed"), Some((0, true)));
    assert_eq!(next_probe_result(&mut tasks, deadline).await.expect("timeout"), None);
}

#[tokio::test]
async fn failed_probe_task_returns_a_typed_error() {
    let mut tasks: JoinSet<(usize, shared_errors::Result<bool>)> = JoinSet::new();
    tasks.spawn(async { panic!("probe task failure") });
    let result = next_probe_result(&mut tasks, Instant::now() + PROBE_DEADLINE).await;
    assert!(matches!(result, Err(Error::Ipc { .. })));
}
