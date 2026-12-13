use gitvane_core::model_providers::{
    LoginOutput, allowed_login_url, automatic_login_url, classify_login_output, cli_search_paths,
    cli_search_paths_without_shell, login_environment, login_path_from_discovery,
};
use shared_errors::{Error, GuestImageProbeFailure, MicroVmRefusal, MicroVmStage};
use shared_types::account_registry::AccountToolKind;
use std::path::Path;

#[test]
fn sign_in_url_allowlist_rejects_other_origins_and_credentials() {
    assert!(allowed_login_url("https://claude.ai/oauth/authorize"));
    assert!(allowed_login_url("https://claude.com/cai/oauth/authorize"));
    assert!(allowed_login_url("https://console.anthropic.com/login"));
    assert!(allowed_login_url("https://platform.claude.com/oauth/code/callback"));
    assert!(allowed_login_url("https://auth.openai.com/authorize"));
    assert!(allowed_login_url("https://chatgpt.com/auth/login"));
    assert!(!allowed_login_url("http://claude.com/login"));
    assert!(!allowed_login_url("https://claude.com.evil.example/login"));
    assert!(!allowed_login_url("https://user@claude.com/login"));
    assert!(!allowed_login_url("https://claude.com:444/login"));
    assert!(!allowed_login_url("javascript:alert(1)"));
}

#[test]
fn claude_printed_manual_url_is_recognized_but_not_opened() {
    let url = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback";
    let output = format!("If the browser didn't open, visit: {url}\nPaste code here if prompted >");
    assert_eq!(classify_login_output(AccountToolKind::ClaudeCode, &output), LoginOutput::Untrusted);
    assert!(!automatic_login_url(AccountToolKind::ClaudeCode, url));
}

#[test]
fn claude_browser_handoff_requires_exact_local_callback() {
    let valid = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A32123%2Fcallback";
    assert!(automatic_login_url(AccountToolKind::ClaudeCode, valid));
    assert!(!automatic_login_url(
        AccountToolKind::ClaudeCode,
        "https://claude.com.evil.example/cai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A32123%2Fcallback"
    ));
    assert!(!automatic_login_url(
        AccountToolKind::ClaudeCode,
        "https://claude.com/other?redirect_uri=http%3A%2F%2Flocalhost%3A32123%2Fcallback"
    ));
    assert!(!automatic_login_url(
        AccountToolKind::ClaudeCode,
        "https://claude.com/cai/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A32123%2Fcallback"
    ));
    assert!(!automatic_login_url(
        AccountToolKind::ClaudeCode,
        "https://claude.com/cai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A32123%2Fevil"
    ));
    assert!(!automatic_login_url(
        AccountToolKind::ClaudeCode,
        "https://claude.com/cai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A32123%2Fcallback&redirect_uri=http%3A%2F%2Flocalhost%3A32124%2Fcallback"
    ));
}

#[test]
fn codex_browser_url_stays_on_openai_hosts() {
    assert!(automatic_login_url(
        AccountToolKind::Codex,
        "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback"
    ));
    assert!(automatic_login_url(AccountToolKind::Codex, "https://chatgpt.com/auth/login"));
    assert!(!automatic_login_url(AccountToolKind::Codex, "https://claude.com/cai/oauth/authorize"));
    assert!(!automatic_login_url(
        AccountToolKind::Codex,
        "https://auth.openai.com/oauth/authorize?redirect_uri=https%3A%2F%2Fevil.example%2Fcallback"
    ));
    assert!(!automatic_login_url(
        AccountToolKind::Codex,
        "https://auth.openai.com/other?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback"
    ));
    assert!(!automatic_login_url(
        AccountToolKind::Codex,
        "https://auth.openai.com.evil.example/oauth/authorize"
    ));
}

#[test]
fn login_environment_contains_only_path_profile_and_browser_handoff_values() {
    let profile = Path::new("/tmp/model-provider-profiles/account-1");
    let browser_script = profile.join("browser/open-browser");
    let browser_url_file = profile.join("browser/browser-url");
    let discovered_paths = cli_search_paths().expect("CLI search paths");
    let mut expected_path = vec![Path::new("/bin").to_path_buf()];
    expected_path.extend(discovered_paths);
    for (tool, config_key) in
        [(AccountToolKind::ClaudeCode, "CLAUDE_CONFIG_DIR"), (AccountToolKind::Codex, "CODEX_HOME")]
    {
        let environment = login_environment(
            tool,
            profile,
            Path::new("/bin/sh"),
            &browser_script,
            &browser_url_file,
        )
        .expect("login environment");
        assert_eq!(environment.len(), 6);
        let keys = environment.iter().map(|(key, _)| key.as_os_str()).collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec![
                std::ffi::OsStr::new("PATH"),
                std::ffi::OsStr::new("HOME"),
                std::ffi::OsStr::new("XDG_CONFIG_HOME"),
                std::ffi::OsStr::new(config_key),
                std::ffi::OsStr::new("BROWSER"),
                std::ffi::OsStr::new("GITVANE_BROWSER_URL_FILE"),
            ]
        );
        for (key, value) in environment {
            if key == "PATH" {
                assert_eq!(std::env::split_paths(&value).collect::<Vec<_>>(), expected_path);
            } else if key == "BROWSER" {
                assert_eq!(value.as_os_str(), browser_script.as_os_str());
            } else if key == "GITVANE_BROWSER_URL_FILE" {
                assert_eq!(value.as_os_str(), browser_url_file.as_os_str());
            } else {
                assert_eq!(value.as_os_str(), profile.as_os_str());
            }
        }
    }
}

#[test]
fn resolved_login_program_survives_shell_discovery_failure() {
    let mut expected_path = vec![Path::new("/bin").to_path_buf()];
    expected_path.extend(cli_search_paths_without_shell());
    for failure in [GuestImageProbeFailure::TimedOut, GuestImageProbeFailure::InvalidInput] {
        let path = login_path_from_discovery(
            Path::new("/bin/sh"),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::LaunchPathDiscoveryFailed(failure),
            }),
        )
        .expect("resolved login program");
        assert_eq!(std::env::split_paths(&path).collect::<Vec<_>>(), expected_path);
    }
    assert!(matches!(
        login_path_from_discovery(Path::new("/bin/sh"), Err(Error::ModelProviderLoginFailed)),
        Err(Error::ModelProviderLoginFailed)
    ));
}

#[test]
fn codex_loopback_login_server_line_does_not_force_terminal_fallback() {
    let url = "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback";
    let output = format!("Starting local login server on http://localhost:1455.\nOpen {url}\n");
    assert_eq!(
        classify_login_output(AccountToolKind::Codex, &output),
        LoginOutput::Open(url.to_owned())
    );
    assert_eq!(
        classify_login_output(
            AccountToolKind::Codex,
            "Starting local login server on http://localhost:1455.\n"
        ),
        LoginOutput::Pending
    );
    assert_eq!(
        classify_login_output(AccountToolKind::Codex, "visit https://evil.example/x"),
        LoginOutput::Untrusted
    );
}
