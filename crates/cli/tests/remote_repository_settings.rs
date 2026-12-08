#![cfg(unix)]

use crate::common;
use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::DaemonReadBinding;
use gitvane_cli::commands::repo::settings_key_names;
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const SECRET: [u8; 32] = [83; 32];
const GRANT_LABEL: &str = "settings fixture";
const PRIVATE_MODE: u32 = 0o700;
const MIN_REPOSITORY_KEYS: usize = 5;

pub(crate) struct Fixture {
    repository: common::Fixture,
    runtime: tempfile::TempDir,
    _host_data: tempfile::TempDir,
    host_store: Arc<store::SqlStore>,
    client_data: tempfile::TempDir,
    server: JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

pub(crate) async fn fixture() -> Fixture {
    let repository = common::repository();
    let runtime = tempfile::tempdir().expect("runtime");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), SECRET).expect("token");
    let host_data = tempfile::tempdir().expect("host data");
    let host_store = Arc::new(store::open_app_sql_store(host_data.path()).expect("host store"));
    let client_data = tempfile::tempdir().expect("client data");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository.path).expect("identity"),
            &repository.path,
            GrantSource::HostConfiguration,
        )
        .expect("grant");
    let admission = Arc::new(scope.admit(&repository.path).expect("admission"));
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let leases = Arc::new(LeaseService::new(4, Arc::new(SystemLeaseClock)).expect("leases"));
    let binding = DaemonReadBinding::with_repositories(
        scope,
        scheduler,
        ReadServices::default(),
        leases,
        std::env::temp_dir(),
        vec![(ProtocolText::try_from(GRANT_LABEL.to_owned()).expect("label"), admission)],
    )
    .expect("binding")
    .with_preview_mapping_storage(Ok(Arc::clone(&host_store)));
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(SECRET),
            RemoteIncarnationId::try_from("settings-fixture".to_owned()).expect("incarnation"),
            ProtocolText::try_from("fixture".to_owned()).expect("version"),
            TransportLimits::default(),
        )
        .expect("server"),
    );
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).expect("listener");
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    Fixture { repository, runtime, _host_data: host_data, host_store, client_data, server: serving }
}

pub(crate) async fn call(fixture: &Fixture, daemon: bool, args: &[&str]) -> Value {
    let mut selection = if daemon {
        vec![
            "--repo",
            fixture.repository.path.to_str().expect("repository path"),
            "--daemon",
            fixture.runtime.path().to_str().expect("runtime path"),
        ]
    } else {
        vec![
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            GRANT_LABEL,
        ]
    };
    selection.push("--json");
    selection.extend_from_slice(args);
    let selection: Vec<String> = selection.into_iter().map(str::to_owned).collect();
    let client_data: PathBuf = fixture.client_data.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .args(selection)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, client_data)
            .output()
            .expect("gv")
    })
    .await
    .expect("gv join");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("gv JSON")
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_and_remote_settings_round_trip_every_repository_key() {
    let fixture = fixture().await;
    let keys: Vec<String> =
        settings_key_names().filter(|key| key.starts_with("repository.")).collect();
    assert!(keys.len() >= MIN_REPOSITORY_KEYS, "repository key population: {}", keys.len());
    let common =
        git_engine::repository_metadata(fixture.repository.path.to_str().expect("repository path"))
            .expect("metadata");
    for daemon in [true, false] {
        for key in keys.iter().map(String::as_str) {
            let set = call(&fixture, daemon, &["repo", "settings", "set", key, "false"]).await;
            assert_eq!(set["status"], "success", "{key}: {set}");
            let get = call(&fixture, daemon, &["repo", "settings", "get", key]).await;
            assert_eq!(get["status"], "success", "{key}: {get}");
            assert_eq!(get["result"], false, "{key}: {get}");
            let show = call(&fixture, daemon, &["repo", "settings", "show"]).await;
            assert_eq!(show["status"], "success", "{show}");
            assert!(show["result"]["repository"].is_object(), "{show}");
            let stored =
                workspace_runtime::repository_settings::read(&fixture.host_store, common.common())
                    .expect("host repository settings");
            match key {
                "repository.structuralMergeEnabled" => assert!(!stored.structural_merge()),
                "repository.osSandboxAgentsEnabled" => assert!(!stored.os_sandbox_agents()),
                "repository.pullRequests.automaticSync" => {
                    assert_eq!(stored.pull_requests.automatic_sync, Some(false))
                }
                "repository.git.fetch.prune" => assert_eq!(stored.git.fetch.prune, Some(false)),
                "repository.git.fetch.tags" => assert_eq!(stored.git.fetch.tags, Some(false)),
                _ => panic!("repository key has no storage assertion: {key}"),
            }
            let set = call(&fixture, daemon, &["repo", "settings", "set", key, "true"]).await;
            assert_eq!(set["status"], "success", "{key}: {set}");
            let get = call(&fixture, daemon, &["repo", "settings", "get", key]).await;
            assert_eq!(get["result"], true, "{key}: {get}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_repository_settings_refuse_app_and_signing_keys() {
    let fixture = fixture().await;
    for daemon in [true, false] {
        for (key, scope) in [("app.appearance.theme", "application"), ("signing.key", "signing")] {
            for args in [
                vec!["repo", "settings", "get", key],
                vec!["repo", "settings", "set", key, "value"],
            ] {
                let reply = call(&fixture, daemon, &args).await;
                assert_eq!(reply["status"], "failure", "{reply}");
                assert_eq!(reply["code"], "validation", "{reply}");
                assert!(reply["message"].as_str().expect("message").contains(scope));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn top_level_settings_remain_local_only_with_daemon_and_remote() {
    let fixture = fixture().await;
    for daemon in [true, false] {
        let reply = call(&fixture, daemon, &["settings", "show"]).await;
        assert_eq!(reply["status"], "failure", "{reply}");
        assert_eq!(reply["code"], "validation", "{reply}");
        assert!(reply["message"].as_str().expect("message").contains("application"));
    }
}

#[test]
fn unreachable_remote_refuses_non_repository_settings_before_connecting() {
    let runtime = tempfile::tempdir().expect("remote runtime parent");
    let missing_runtime = runtime.path().join("missing-remote-runtime");
    assert!(!missing_runtime.exists());
    let cases: &[(&[&str], &str)] = &[
        (&["settings", "show"], "application settings are local-only"),
        (
            &["repo", "settings", "get", "app.appearance.theme"],
            "application settings are local-only",
        ),
        (
            &["repo", "settings", "set", "app.appearance.theme", "dark"],
            "application settings are local-only",
        ),
        (&["repo", "settings", "get", "signing.key"], "signing settings are local-only"),
        (
            &["repo", "settings", "set", "signing.key", "fixture-key"],
            "signing settings are local-only",
        ),
    ];
    for &(args, message) in cases {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(&missing_runtime)
            .args(["--grant", GRANT_LABEL, "--json"])
            .args(args)
            .output()
            .expect("gv");
        assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
        let reply: Value = serde_json::from_slice(&output.stdout).expect("gv JSON");
        assert_eq!(
            output.status.code(),
            Some(i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT)),
            "{reply}"
        );
        assert_eq!(reply["status"], "failure", "{reply}");
        assert_eq!(reply["code"], "validation", "{reply}");
        assert_eq!(reply["class"], "invalid_input", "{reply}");
        assert_eq!(reply["message"], format!("validation rejected input: {message}"), "{reply}");
    }
}
