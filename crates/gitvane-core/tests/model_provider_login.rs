use gitvane_core::model_providers::{
    ModelProviderLoginPhase, ModelProviderLoginStatus, allowed_login_url, automatic_login_url,
    cli_search_paths, login_environment, login_failure,
};
use gitvane_core::vm_sign_in::program_refusal;
use shared_errors::Error;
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
    let root = tempfile::tempdir().expect("profile root");
    let profile = &root.path().join("account-1");
    let browser_helper = std::env::current_exe().expect("helper");
    let browser_socket = profile.join("browser/socket");
    let discovered_paths = cli_search_paths().expect("CLI search paths");
    let mut expected_path = vec![Path::new("/bin").to_path_buf()];
    expected_path.extend(discovered_paths);
    let environment = login_environment(
        AccountToolKind::Codex,
        profile,
        Path::new("/bin/sh"),
        &browser_socket,
        &browser_helper,
    )
    .expect("login environment");
    let keys = environment.iter().map(|(key, _)| key.as_os_str()).collect::<Vec<_>>();
    assert_eq!(
        keys,
        ["PATH", "HOME", "XDG_CONFIG_HOME", "CODEX_HOME", "BROWSER", "GITVANE_BROWSER_SOCKET"]
    );
    for (key, value) in environment {
        if key == "PATH" {
            assert_eq!(std::env::split_paths(&value).collect::<Vec<_>>(), expected_path);
        } else if key == "BROWSER" {
            assert_eq!(value.as_os_str(), browser_helper.as_os_str());
        } else if key == "GITVANE_BROWSER_SOCKET" {
            assert_eq!(value.as_os_str(), browser_socket.as_os_str());
        } else {
            assert_eq!(value.as_os_str(), profile.as_os_str());
        }
    }
}

#[test]
fn a_claude_sign_in_keeps_the_persons_home_and_the_accounts_folder() {
    let root = tempfile::tempdir().expect("profile root");
    let profile = root.path().join("account-1");
    let environment = login_environment(
        AccountToolKind::ClaudeCode,
        &profile,
        Path::new("/bin/sh"),
        &root.path().join("socket"),
        &std::env::current_exe().expect("helper"),
    )
    .expect("login environment");
    let value = |name: &str| {
        environment.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
    };
    assert_eq!(value("HOME"), std::env::var_os("HOME"));
    assert_eq!(value("CLAUDE_CONFIG_DIR"), Some(profile.clone().into_os_string()));
    let path = value("PATH").expect("PATH");
    assert!(std::env::split_paths(&path).all(|directory| !directory.starts_with(root.path())));
}

#[test]
fn codex_accepts_only_the_exact_ipv4_loopback_callback() {
    let accepts = |target: &str| {
        let mut url = url::Url::parse("https://auth.openai.com/oauth/authorize").expect("url");
        url.query_pairs_mut().append_pair("redirect_uri", target);
        automatic_login_url(AccountToolKind::Codex, url.as_str())
    };
    assert!(accepts("http://127.0.0.1:1455/auth/callback"));
    for target in [
        "http://127.0.0.1:0/auth/callback",
        "http://127.0.0.1.example.org:1455/auth/callback",
        "http://127.0.0.1:1455/auth/callback?other=1",
        "http://127.0.0.1:1455/callback",
        "http://127.0.0.2:1455/auth/callback",
        "http://127.1:1455/auth/callback",
    ] {
        assert!(!accepts(target), "{target}");
    }
}

#[test]
fn codex_login_stamp_follows_the_file_without_opening_it() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account-1");
    std::fs::create_dir(&profile).expect("profile");
    let stamp = |profile: &Path| agents::codex_login_stamp(&root_path, profile);
    assert!(stamp(&profile).expect("absent").is_none());
    let file = profile.join("auth.json");
    std::fs::write(&file, b"first").expect("write");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("closed");
    let first = stamp(&profile).expect("stamp");
    assert!(first.is_some());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("open");
    std::fs::write(&file, b"second login").expect("rewrite");
    assert!(stamp(&profile).expect("stamp") != first);
    assert!(stamp(&root_path).is_err());
}

#[tokio::test]
async fn browser_socket_is_private_bounded_validated_and_removed() {
    use gitvane_core::model_providers::LoginBrowserHandoff;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use tokio::io::AsyncWriteExt;
    let profile = tempfile::tempdir().expect("profile");
    for (url, accepted) in [
        ("https://chatgpt.com/auth/login".to_owned(), true),
        ("https://evil.example/auth/login?secret=fixture".to_owned(), false),
        ("x".repeat(8193), false),
    ] {
        let browser = LoginBrowserHandoff::new(profile.path()).await.expect("socket");
        let socket = browser.socket_path();
        let directory = socket.parent().expect("directory").to_owned();
        assert_eq!(
            std::fs::metadata(&directory).expect("metadata").permissions().mode() & 0o777,
            0o700
        );
        let entries = std::fs::read_dir(&directory)
            .expect("entries")
            .collect::<Result<Vec<_>, _>>()
            .expect("entries");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].file_type().expect("type").is_socket());
        let mut sender = tokio::net::UnixStream::connect(&socket).await.expect("connect");
        let send = async {
            sender.write_all(url.as_bytes()).await.expect("write");
            sender.shutdown().await.expect("shutdown");
        };
        let (_, result) = tokio::join!(send, browser.take_url());
        assert_eq!(result.is_ok(), accepted);
        if accepted {
            assert_eq!(result.expect("URL"), url);
        } else {
            assert!(matches!(result, Err(Error::ModelProviderLoginFailed)));
        }
        assert!(!socket.exists());
        assert!(!directory.exists());
    }
}

#[test]
fn a_failed_sign_in_keeps_its_reason() {
    let status = ModelProviderLoginStatus {
        account_id: None,
        phase: ModelProviderLoginPhase::Failed,
        code: Some(Error::RepositoryLeaseStateUnavailable.code().to_owned()),
        terminal_command: None,
        terminal_fallback: false,
        sign_in_url: None,
        device_code: None,
        sign_in_step: None,
        plans: Vec::new(),
        page_url: None,
        page_failed: false,
        failure: Some(Error::RepositoryLeaseStateUnavailable),
    };
    assert!(matches!(login_failure(&status), Error::RepositoryLeaseStateUnavailable));
    let refused = program_refusal(
        AccountToolKind::Antigravity,
        "agy login ended with exit code 2",
        "\u{1b}[31mcannot open /dev/tty\u{1b}[0m at https://accounts.google.com/o?code=1 \
         accounts.google.com/device 4/shortCode someone@example.com\n",
        &["4/shortCode".to_owned()],
    );
    assert!(matches!(
        refused,
        Error::ModelProviderLoginRejected { detail }
            if detail == "agy login ended with exit code 2: cannot open /dev/tty at"
    ));
}
