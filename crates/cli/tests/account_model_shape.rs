use clap::Parser;
use gitvane_cli::commands::account::{AccountCommand, ModelAccountCommand, ModelToolArg};
use gitvane_cli::{Cli, Command};

#[test]
fn model_account_verbs_parse() {
    let connect =
        Cli::try_parse_from(["gv", "account", "model", "connect", "claude"]).expect("connect");
    assert!(matches!(
        connect.command,
        Command::Account {
            command: AccountCommand::Model {
                command: ModelAccountCommand::Connect { tool: ModelToolArg::Claude }
            }
        }
    ));
    let connect_codex =
        Cli::try_parse_from(["gv", "account", "model", "connect", "codex"]).expect("codex");
    assert!(matches!(
        connect_codex.command,
        Command::Account {
            command: AccountCommand::Model {
                command: ModelAccountCommand::Connect { tool: ModelToolArg::Codex }
            }
        }
    ));
    for verb in ["login", "remove"] {
        let parsed = Cli::try_parse_from(["gv", "account", "model", verb, "account-id"]);
        assert!(parsed.is_ok(), "{verb}");
    }
    for verb in ["enable", "disable"] {
        assert!(Cli::try_parse_from(["gv", "account", "model", verb, "account-id"]).is_ok());
    }
    assert!(
        Cli::try_parse_from(["gv", "account", "model", "rename", "account-id", "Personal"]).is_ok()
    );
    assert!(
        Cli::try_parse_from(["gv", "account", "model", "concurrency", "account-id", "2"]).is_ok()
    );
    assert!(Cli::try_parse_from(["gv", "account", "model", "reorder", "first", "second"]).is_ok());
    let list = Cli::try_parse_from(["gv", "account", "model", "list"]).expect("list");
    assert!(matches!(
        list.command,
        Command::Account { command: AccountCommand::Model { command: ModelAccountCommand::List } }
    ));
    assert!(
        Cli::try_parse_from([
            "gv",
            "account",
            "model",
            "api-key",
            "codex",
            "Work",
            "keychain:work"
        ])
        .is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "gv",
            "account",
            "model",
            "local",
            "claude",
            "Local",
            "https://localhost:11434"
        ])
        .is_ok()
    );
}

#[test]
fn gitvane_account_verbs_parse() {
    for verb in ["connect", "status", "disconnect"] {
        let parsed = Cli::try_parse_from(["gv", "account", "gitvane", verb]).expect(verb);
        assert!(matches!(
            parsed.command,
            Command::Account { command: AccountCommand::Gitvane { .. } }
        ));
    }
}

#[tokio::test]
async fn model_browser_helper_delivers_once_without_startup_or_secret_output() {
    use gitvane_core::model_providers::LoginBrowserHandoff;
    use std::process::Stdio;
    use tokio::process::Command;
    use tokio::time::{Duration, timeout};
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("root");
    let browser = LoginBrowserHandoff::new(root.path()).await.expect("socket");
    assert_eq!(std::fs::read_dir(root.path()).expect("population").count(), 1);
    let url = "https://chatgpt.com/auth/login?secret=fixture";
    let mut helper = Command::new(env!("CARGO_BIN_EXE_gv"));
    helper.env_clear().env("GITVANE_BROWSER_SOCKET", browser.socket_path()).arg(url);
    helper.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let (received, output) = timeout(Duration::from_secs(10), async {
        tokio::join!(browser.take_url(), helper.output())
    })
    .await
    .expect("helper deadline");
    assert_eq!(received.expect("URL"), url);
    let output = output.expect("helper");
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    assert_eq!(std::fs::read_dir(root.path()).expect("entries").count(), 0);
    let output = timeout(
        Duration::from_secs(10),
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .env_clear()
            .env("GITVANE_BROWSER_SOCKET", root.path().join("absent.sock"))
            .arg(url)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .expect("helper deadline")
    .expect("helper");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn leaked_browser_socket_environment_preserves_normal_cli_dispatch() {
    for arguments in
        [vec!["--help"], vec!["--version"], vec!["--help", "https://chatgpt.com/auth/login"]]
    {
        let ordinary = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .env_remove("GITVANE_BROWSER_SOCKET")
            .args(&arguments)
            .output()
            .expect("ordinary CLI");
        assert!(!ordinary.stdout.is_empty() || !ordinary.stderr.is_empty());
        let leaked = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .env("GITVANE_BROWSER_SOCKET", "/nonexistent-gitvane-browser-socket")
            .args(&arguments)
            .output()
            .expect("leaked environment CLI");
        assert_eq!(leaked.status.code(), ordinary.status.code());
        assert_eq!(leaked.stdout, ordinary.stdout);
        assert_eq!(leaked.stderr, ordinary.stderr);
    }
}

#[test]
fn leaked_browser_socket_environment_rejects_disallowed_urls_silently() {
    for url in [
        "https://evil.example/login",
        "https://chatgpt.com:8443/auth/login",
        "https://user@chatgpt.com/auth/login",
        "http://chatgpt.com/auth/login",
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .env_clear()
            .env("GITVANE_BROWSER_SOCKET", "/nonexistent-gitvane-browser-socket")
            .arg(url)
            .output()
            .expect("refused URL helper");
        assert_eq!(output.status.code(), Some(1), "{url}");
        assert!(output.stdout.is_empty(), "{url}");
        assert!(output.stderr.is_empty(), "{url}");
    }
}
