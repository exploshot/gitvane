#![cfg(unix)]

use crate::common;
use crate::subprojects::{remote_repository, submodule_repository};
use daemon_binding::DaemonReadBinding;
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const SECRET: [u8; 32] = [91; 32];
const FIXTURE_LABEL: &str = "Fixture";
const SMOKE_LABEL: &str = "Smoke";
const PRIVATE_MODE: u32 = 0o700;
const VALIDATION_CODE: &str = "validation";

fn gv(runtime: &Path, label: &str, arguments: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime)
        .args(["--grant", label, "--json"])
        .args(arguments)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

fn serve(fixture: &common::Fixture) -> (tempfile::TempDir, JoinHandle<()>) {
    let runtime_base = fixture.temp.path().join("runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_MODE)).unwrap();
    let runtime = tempfile::Builder::new().prefix("gv-").tempdir_in(runtime_base).unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_MODE))
        .unwrap();
    std::fs::write(runtime.path().join("token"), SECRET).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).unwrap(),
            &fixture.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&fixture.path).unwrap());
    let leases = Arc::new(
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .unwrap(),
    );
    let binding = DaemonReadBinding::with_repositories(
        scope,
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        leases,
        fixture.temp.path().to_path_buf(),
        vec![(ProtocolText::try_from(FIXTURE_LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap();
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(SECRET),
            RemoteIncarnationId::try_from("remote-open-fixture".to_owned()).unwrap(),
            ProtocolText::try_from("fixture".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    (runtime, serving)
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_open_registers_a_grant_that_later_commands_target() {
    let fixture = common::repository();
    let extra = fixture.temp.path().canonicalize().unwrap().join("smoke");
    let extra_repository = git2::Repository::init(&extra).unwrap();
    let tree = extra_repository
        .find_tree(extra_repository.index().unwrap().write_tree().unwrap())
        .unwrap();
    let signature = crate::common::signature();
    extra_repository.commit(Some("HEAD"), &signature, &signature, "smoke", &tree, &[]).unwrap();
    drop(tree);
    let (runtime, serving) = serve(&fixture);
    let runtime_path = runtime.path().to_path_buf();
    let extra_path = extra.to_str().unwrap().to_owned();
    let replies = tokio::task::spawn_blocking(move || {
        let opened = gv(&runtime_path, SMOKE_LABEL, &["repo", "open", &extra_path]);
        let status = gv(&runtime_path, SMOKE_LABEL, &["status"]);
        let repeated = gv(&runtime_path, SMOKE_LABEL, &["repo", "open", &extra_path]);
        let conflicting = gv(&runtime_path, FIXTURE_LABEL, &["repo", "open", &extra_path]);
        (opened, status, repeated, conflicting)
    })
    .await
    .unwrap();
    let (opened, status, repeated, conflicting) = replies;
    assert_eq!(opened["status"], "success");
    assert_eq!(opened["command"], "repo.open");
    assert_eq!(opened["result"]["label"], SMOKE_LABEL);
    assert_eq!(opened["result"]["repositoryPath"], extra.to_str().unwrap());
    assert_eq!(opened["result"]["created"], true);
    assert_eq!(status["status"], "success");
    assert_eq!(repeated["result"]["created"], false);
    assert_eq!(conflicting["status"], "failure");
    assert_eq!(conflicting["code"], VALIDATION_CODE);
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_submodule_update_by_path_skips_update_none() {
    let remote = remote_repository();
    let parent = submodule_repository(&remote);
    parent.repo.config().unwrap().set_str("submodule.vendor/lib.update", "none").unwrap();
    let (runtime, serving) = serve(&parent);
    let runtime_path = runtime.path().to_path_buf();
    let skipped = tokio::task::spawn_blocking(move || {
        gv(&runtime_path, FIXTURE_LABEL, &["submodule", "update", "vendor/lib"])
    })
    .await
    .unwrap();
    assert_eq!(skipped["status"], "success", "{skipped}");
    assert_eq!(skipped["result"]["data"]["outcome"], "skipped", "{skipped}");
    serving.abort();
}
