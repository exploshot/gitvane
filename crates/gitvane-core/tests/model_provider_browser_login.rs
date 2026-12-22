use gitvane_core::model_providers::{
    ModelProviderLoginPhase as Phase, begin_login, cancel_login, poll_login,
};
use shared_types::account_registry::AccountToolKind;
use std::{io::Write, os::unix::fs::PermissionsExt, path::Path, sync::Arc};
use tokio::time::{Duration, sleep, timeout};

#[test]
fn browser_helper() {
    let Some(argument) = std::env::var_os("GITVANE_TEST_BROWSER_URL") else { return };
    let argument = argument.to_str().expect("browser URL");
    let socket = std::env::var_os("GITVANE_BROWSER_SOCKET").expect("socket");
    let mut stream = std::os::unix::net::UnixStream::connect(socket).expect("connect");
    if argument.ends_with("?refused") {
        stream.write_all(b"https://evil.example/login").expect("refused host");
    } else if argument.ends_with("?invalid") || argument.ends_with("?output-invalid") {
        stream.write_all(&[0xff]).expect("invalid UTF-8");
    } else if argument.ends_with("?stalled") {
        std::thread::sleep(Duration::from_secs(5));
    } else {
        stream.write_all(argument.as_bytes()).expect("URL");
    }
}

#[test]
fn login_case() {
    let Some(root) = std::env::var_os("GITVANE_TEST_LOGIN_ROOT") else { return };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(exercise_run_login(Path::new(&root)));
}

#[test]
fn browser_login() {
    for case in ["manual", "refused", "invalid", "stalled", "output", "output-invalid"] {
        if case.starts_with("output") && !cfg!(target_os = "linux") {
            continue;
        }
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("fixture");
        let root = root.path().canonicalize().expect("root");
        let bin = root.join("bin");
        std::fs::create_dir(&bin).expect("bin");
        let helper = bin.join("browser-helper");
        let test_executable = std::env::current_exe().expect("test executable");
        executable(
            &helper,
            &format!(
                "#!/bin/sh\nGITVANE_TEST_BROWSER_URL=\"$1\" exec '{}' --exact browser_helper --nocapture\n",
                test_executable.display()
            ),
        );
        let url = format!("https://claude.com/login?{case}");
        let script = if case.starts_with("output") {
            format!(
                "#!/bin/sh\n\"$BROWSER\" '{url}'\nwhile [ -S \"$GITVANE_BROWSER_SOCKET\" ]; do sleep 0.01; done\necho 'https://claude.com/cai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A32123%2Fcallback'\nwhile [ ! -f '{}' ]; do sleep 0.1; done\n",
                root.join("opened").display()
            )
        } else {
            format!("#!/bin/sh\n\"$BROWSER\" '{url}'\nexec sleep 1800\n")
        };
        let script =
            script.replacen("#!/bin/sh\n", "#!/bin/sh\n[ -n \"$BROWSER\" ] || exit 0\n", 1);
        executable(&bin.join(if case.starts_with("output") { "claude" } else { "codex" }), &script);
        executable(
            &bin.join("xdg-open"),
            &format!("#!/bin/sh\nprintf opened > '{}'\n", root.join("opened").display()),
        );
        let path = std::env::join_paths(
            std::iter::once(bin)
                .chain(std::env::split_paths(&std::env::var_os("PATH").expect("PATH"))),
        )
        .expect("path");
        let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "login_case", "--nocapture"])
            .env_remove("GITVANE_BROWSER_SOCKET")
            .env_remove("GITVANE_TEST_BROWSER_URL")
            .env("GITVANE_TEST_LOGIN_ROOT", &root)
            .env("XDG_RUNTIME_DIR", &root)
            .env("PATH", path)
            .output()
            .expect("fixture process");
        assert!(output.status.success(), "{case}: {}", String::from_utf8_lossy(&output.stderr));
    }
}

fn executable(path: &Path, script: &str) {
    std::fs::write(path, script).expect("script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("permissions");
}

async fn exercise_run_login(root: &Path) {
    let output_case = root.join("bin/claude").exists();
    let tool = if output_case { AccountToolKind::ClaudeCode } else { AccountToolKind::Codex };
    let store = Arc::new(store::open_app_sql_store(root).expect("store"));
    let profiles = root.join("profiles");
    let id = begin_login(store, &profiles, tool, None, &root.join("bin/browser-helper"))
        .await
        .expect("begin")
        .account_id
        .expect("id");
    let completed = timeout(Duration::from_secs(12), async {
        loop {
            let status = poll_login(&id).expect("poll");
            if output_case && status.phase == Phase::SignedIn {
                assert_eq!(
                    std::fs::read(root.join("opened")).expect("output URL opened"),
                    b"opened"
                );
                break;
            }
            assert_eq!(status.phase, Phase::Running, "{:?}", status.code);
            if !output_case && status.terminal_fallback {
                std::fs::write(
                    profiles.join(format!("account-{id}/auth.json")),
                    br#"{"tokens":{"access_token":"fixture"}}"#,
                )
                .expect("terminal credentials");
                loop {
                    let status = poll_login(&id).expect("completion");
                    if status.phase != Phase::Running {
                        assert_eq!(status.phase, Phase::SignedIn);
                        break;
                    }
                    sleep(Duration::from_millis(20)).await;
                }
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if completed.is_err() {
        cancel_login(&id).expect("cancel timed out fixture");
    }
    completed.expect("run_login completes after browser handoff");
}
