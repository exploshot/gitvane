#![cfg(unix)]

use crate::common;
use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::DaemonReadBinding;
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
const MIN_REPOSITORY_KEYS: usize = 4;

pub(crate) struct Fixture {
    pub(crate) repository: common::Fixture,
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
        host_data.path().to_path_buf(),
        vec![(ProtocolText::try_from(GRANT_LABEL.to_owned()).expect("label"), admission)],
    )
    .expect("binding")
    .with_transport_credentials(Arc::new(
        providers::git_config_credentials::GitConfigCredentialSource::unattended(
            repository.path.clone(),
            Default::default(),
        ),
    ))
    .with_preview_mapping_opener({
        let host_store = Arc::clone(&host_store);
        move || Ok(Arc::clone(&host_store))
    });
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

#[tokio::test(flavor = "multi_thread")]
async fn remote_push_carries_only_the_callers_lfs_skip_boolean_per_request() {
    const LFS_ENV: &str = "GIT_LFS_SKIP_PUSH";
    const CLIENT_ONLY_ENV: &str = "GITVANE_LFS_CLIENT_ONLY";
    const CLIENT_ONLY_VALUE: &str = "client-value-must-not-reach-hook";
    const HOOK: &str = "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n%s\\n' \"$GIT_LFS_SKIP_PUSH\" \"$GITVANE_LFS_CLIENT_ONLY\" > hook-environment\n";
    let fixture = fixture().await;
    let repository = &fixture.repository;
    let bare_path = repository.temp.path().join("lfs-remote.git");
    let bare = git2::Repository::init_bare(&bare_path).unwrap();
    repository.repo.remote("origin", bare_path.to_str().unwrap()).unwrap();
    let hook = repository.repo.path().join("hooks/pre-push");
    std::fs::write(&hook, HOOK).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(PRIVATE_MODE)).unwrap();
    let old: shared_types::PushRefspecRequest = serde_json::from_value(serde_json::json!({
        "remoteName": "origin", "sourceBranch": "main", "destinationBranch": "main",
        "expectedRemoteOid": null
    }))
    .unwrap();
    assert!(!old.skip_lfs_push);
    let host_only_value = std::env::var(CLIENT_ONLY_ENV).unwrap_or_default();
    assert_ne!(host_only_value, CLIENT_ONLY_VALUE);
    let branch = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let inherited = std::env::var(LFS_ENV).unwrap_or_default();
    for (value, expected) in [
        (Some("On"), "1"),
        (Some("off"), inherited.as_str()),
        (Some("1"), "1"),
        (None, inherited.as_str()),
    ] {
        let runtime = fixture.runtime.path().to_path_buf();
        let data = fixture.client_data.path().to_path_buf();
        let branch = branch.clone();
        let output = tokio::task::spawn_blocking(move || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
            command
                .arg("--remote")
                .arg(runtime)
                .args(["--grant", GRANT_LABEL, "--json", "push", "origin", &branch])
                .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
                .env(CLIENT_ONLY_ENV, CLIENT_ONLY_VALUE);
            match value {
                Some(value) => command.env(LFS_ENV, value),
                None => command.env_remove(LFS_ENV),
            };
            command.output().unwrap()
        })
        .await
        .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{value:?}: {reply}");
        assert_eq!(reply["status"], "success", "{value:?}: {reply}");
        assert_eq!(
            std::fs::read_to_string(repository.path.join("hook-environment")).unwrap(),
            format!("{expected}\n{host_only_value}\n"),
            "{value:?}"
        );
    }
    assert_eq!(bare.refname_to_id(&format!("refs/heads/{branch}")).unwrap(), repository.head);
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
        common::cli_settings_keys().filter(|key| key.starts_with("repository.")).collect();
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
        for (key, scope) in [
            ("app.appearance.theme", "application"),
            ("signing.key", "signing"),
            ("agents.runs", "agent run choice"),
            ("agents.tools.read", "tool permissions"),
        ] {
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
