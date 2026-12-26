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
    let root = tempfile::tempdir().expect("profile root");
    let profile = root.path().join("model provider's profile");
    let quoted = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let stand_in = quoted(&root.path().join(".keychain-stand-in"));
    let home = quoted(&profile);
    for (tool, key, program) in [
        (AccountToolKind::ClaudeCode, "CLAUDE_CONFIG_DIR", "claude auth login"),
        (AccountToolKind::Codex, "CODEX_HOME", "codex login"),
    ] {
        assert_eq!(
            terminal_login_command(tool, &profile).expect("terminal command"),
            format!(
                "/usr/bin/env -i PATH={stand_in}:\"$PATH\" HOME={home} XDG_CONFIG_HOME={home} {key}={home} {program}"
            )
        );
    }
}
