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
    let browser_helper = std::env::current_exe().expect("helper");
    let browser_socket = profile.join("browser/socket");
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
            &browser_socket,
            &browser_helper,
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
                std::ffi::OsStr::new("GITVANE_BROWSER_SOCKET"),
            ]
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
fn terminal_login_survives_the_original_process() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    const CHILD: &str = "GITVANE_TEST_LOGIN_FIXTURE";
    if let Some(bin) = std::env::var_os(CHILD) {
        assert_eq!(
            gitvane_core::model_providers::resolve_cli_in(
                "codex",
                &cli_search_paths_without_shell()
            ),
            Some(Path::new(&bin).join("codex"))
        );
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(exercise_terminal_login());
        return;
    }
    let bin = tempfile::tempdir().expect("fake CLI directory");
    let cli = bin.path().join("codex");
    std::fs::write(&cli, "#!/bin/sh\necho https://example.invalid/manual\nexec sleep 1800\n")
        .expect("fake CLI");
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("permissions");
    let paths = std::env::var_os("PATH").expect("path");
    let path = std::env::join_paths(
        std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&paths)),
    )
    .expect("fixture path");
    let result = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "terminal_login_survives_the_original_process"])
        .env(CHILD, bin.path())
        .env("PATH", path)
        .status()
        .expect("fixture");
    assert!(result.success());
}

async fn exercise_terminal_login() {
    use gitvane_core::model_providers::{
        ModelProviderLoginPhase as Phase, begin_login, cancel_login, poll_login,
    };
    use std::sync::Arc;
    use tokio::time::{Duration, sleep, timeout};
    let root = tempfile::tempdir().expect("store root");
    let root_path = root.path().canonicalize().expect("canonical store root");
    let store = Arc::new(store::open_app_sql_store(&root_path).expect("store"));
    let profiles = root_path.join("profiles");
    for expected in [Phase::SignedIn, Phase::Cancelled, Phase::Failed] {
        let status = begin_login(
            Arc::clone(&store),
            &profiles,
            AccountToolKind::Codex,
            None,
            &std::env::current_exe().expect("helper"),
        )
        .await
        .expect("begin");
        let id = status.account_id.expect("account");
        timeout(Duration::from_secs(10), async {
            loop {
                let current = poll_login(&id).expect("poll");
                assert_eq!(current.phase, Phase::Running);
                if current.terminal_fallback {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("terminal fallback");
        let file = profiles.join(format!("account-{id}")).join("auth.json");
        let bytes = br#"{"tokens":{"access_token":"fixture"}}"#;
        std::fs::write(&file, bytes).expect("terminal writes credentials");
        if expected == Phase::Cancelled {
            cancel_login(&id).expect("cancel");
        }
        if expected == Phase::Failed {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(901)).await;
            tokio::time::resume();
        }
        let phase = timeout(Duration::from_secs(10), async {
            loop {
                let current = poll_login(&id).expect("poll");
                if current.phase != Phase::Running {
                    break current.phase;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("completion");
        assert_eq!(phase, expected);
        assert_eq!(std::fs::read(file).expect("preserved credentials"), bytes);
        let (registry, _) = store.load_configured_account_registry_revision().expect("accounts");
        assert!(registry.accounts().iter().any(|a| a.id.as_str() == id));
    }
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

#[test]
fn codex_login_stamp_rejects_unreadable_tokens_and_foreign_profiles() {
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account-1");
    std::fs::create_dir(&profile).expect("profile");
    let stamp = |profile: &Path| agents::codex_login_stamp(&root_path, profile);
    assert!(stamp(&profile).expect("absent").is_none());
    std::fs::write(profile.join("auth.json"), br#"{"tokens":{"access_token":7}}"#).expect("write");
    assert!(stamp(&profile).is_err());
    std::fs::write(profile.join("auth.json"), b"{").expect("write");
    assert!(stamp(&profile).is_err());
    std::fs::write(profile.join("auth.json"), br#"{"tokens":{"access_token":"t"}}"#)
        .expect("write");
    assert!(stamp(&profile).expect("stamp").is_some());
    assert!(stamp(&root_path).is_err());
}

#[test]
fn codex_login_stamp_reports_a_partial_write_as_not_yet_complete() {
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account-1");
    std::fs::create_dir(&profile).expect("profile");
    for partial in [&b""[..], b"{", br#"{"tokens":{"access_to"#] {
        std::fs::write(profile.join("auth.json"), partial).expect("write");
        assert!(matches!(
            agents::codex_login_stamp(&root_path, &profile),
            Err(Error::ModelProviderLoginCredentialPending)
        ));
    }
    std::fs::write(profile.join("auth.json"), br#"{"tokens":{"access_token":7}}"#).expect("write");
    assert!(!matches!(
        agents::codex_login_stamp(&root_path, &profile),
        Err(Error::ModelProviderLoginCredentialPending)
    ));
}

#[tokio::test]
async fn browser_socket_is_private_bounded_validated_and_removed() {
    use gitvane_core::model_providers::LoginBrowserHandoff;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use tokio::io::AsyncWriteExt;
    let profile = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("profile");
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

#[tokio::test(start_paused = true)]
async fn browser_socket_stalled_message_has_a_deadline_and_cancellation_cleans_up() {
    use gitvane_core::model_providers::LoginBrowserHandoff;
    let profile = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("profile");
    let browser = LoginBrowserHandoff::new(profile.path()).await.expect("socket");
    let socket = browser.socket_path();
    let _sender = tokio::net::UnixStream::connect(&socket).await.expect("connect");
    assert!(browser.take_url().await.is_err());
    assert!(!socket.exists());
    let browser = LoginBrowserHandoff::new(profile.path()).await.expect("socket");
    let socket = browser.socket_path();
    let task = tokio::spawn(async move { browser.take_url().await });
    tokio::task::yield_now().await;
    task.abort();
    assert!(task.await.expect_err("cancelled").is_cancelled());
    assert!(!socket.exists());
}

#[test]
fn unusable_browser_helpers_leave_vendor_output_login_available() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("root");
    for name in ["white space", "colon:path", "percent%spath", "unicode\u{2003}space", "missing"] {
        let helper = root.path().join(name);
        if name != "missing" {
            std::fs::write(&helper, "#!/bin/sh\nexit 0\n").expect("helper");
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))
                .expect("permissions");
        }
        let environment = login_environment(
            AccountToolKind::Codex,
            root.path(),
            Path::new("/bin/sh"),
            &root.path().join("socket"),
            &helper,
        )
        .expect("output reading remains available");
        assert_eq!(environment.len(), 4);
        assert!(
            environment.iter().all(|(key, _)| key != "BROWSER" && key != "GITVANE_BROWSER_SOCKET")
        );
    }
}

#[tokio::test]
async fn oversized_browser_socket_path_has_a_typed_error_and_cleans_up() {
    use gitvane_core::model_providers::{
        LoginBrowserHandoff, ModelProviderLoginStatus, login_failure,
    };
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("root");
    let long = root.path().join("x".repeat(104));
    std::fs::create_dir(&long).expect("long root");
    assert!(matches!(
        LoginBrowserHandoff::new(&long).await,
        Err(Error::ModelProviderLoginSocketPathTooLong)
    ));
    assert_eq!(std::fs::read_dir(root.path()).expect("population").count(), 1);
    assert_eq!(std::fs::read_dir(&long).expect("cleanup").count(), 0);
    let status = ModelProviderLoginStatus {
        account_id: None,
        phase: gitvane_core::model_providers::ModelProviderLoginPhase::Failed,
        code: Some(Error::ModelProviderLoginSocketPathTooLong.code().to_owned()),
        terminal_command: None,
        terminal_fallback: false,
    };
    assert!(matches!(login_failure(&status), Error::ModelProviderLoginSocketPathTooLong));
}

#[test]
fn browser_handoff_construction_can_be_deferred_until_runtime_entry() {
    use gitvane_core::model_providers::LoginBrowserHandoff;
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("root");
    let construction = LoginBrowserHandoff::new(root.path());
    let browser = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(construction)
        .expect("socket");
    assert!(browser.socket_path().exists());
}
