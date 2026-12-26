use providers::model_provider_status::{endpoint_allowed, terminal_login_command};
use shared_types::account_registry::AccountToolKind;
use std::path::Path;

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
        "/usr/bin/env -i PATH=\"$PATH\" HOME=\"$HOME\" USER=\"$USER\" LOGNAME=\"$LOGNAME\" CLAUDE_CONFIG_DIR='/tmp/model provider'\\''s profile' ANTHROPIC_CONFIG_DIR='/tmp/model provider'\\''s profile/anthropic' claude auth login"
    );
    assert_eq!(
        terminal_login_command(AccountToolKind::Codex, profile).expect("terminal command"),
        "/usr/bin/env -i PATH=\"$PATH\" HOME='/tmp/model provider'\\''s profile' XDG_CONFIG_HOME='/tmp/model provider'\\''s profile' CODEX_HOME='/tmp/model provider'\\''s profile' codex login"
    );
    assert!(terminal_login_command(AccountToolKind::ClaudeCode, Path::new("")).is_err());
}
