#![cfg(unix)]

use daemon_binding::{RepositoryOperation, RepositoryResult};
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneJobUpdate,
    CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RpcResponse,
};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::net::UnixStream;
use workspace_runtime::live_control::{LiveOperation, LiveResult, MAX_LIVE_EVENTS};
use workspace_runtime::repository_registry::LabelPolicy;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const TOKEN: [u8; 32] = [71; 32];
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(20);
const CLONE_STALL: &str = "#!/bin/sh\nexec sleep 30\n";
const DAEMON_READY: &str = "GitVane daemon ready";
type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Fixture {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    runtime: PathBuf,
    source: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = root.join("runtime");
        fs::create_dir(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let source = root.join("source");
        init_repository(&source);
        let config =
            serde_json::json!({"version":1,"repositories":[{"label":"Fixture","path":source}]});
        fs::write(runtime.join("config.json"), serde_json::to_vec(&config).unwrap()).unwrap();
        fs::write(runtime.join("token"), TOKEN).unwrap();
        for name in ["config.json", "token"] {
            fs::set_permissions(runtime.join(name), fs::Permissions::from_mode(0o600)).unwrap();
        }
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("git"), CLONE_STALL).unwrap();
        fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o700)).unwrap();
        Self { _temporary: temporary, root, runtime, source }
    }

    async fn spawn(&self) -> Running {
        let inherited = std::env::var_os("PATH").unwrap();
        let mut paths = vec![self.root.join("bin")];
        paths.extend(std::env::split_paths(&inherited));
        let mut daemon = Running(
            Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"))
                .arg(&self.runtime)
                .env("HOME", &self.root)
                .env("GITVANE_DATA_DIR", self.root.join("app-data"))
                .env("PATH", std::env::join_paths(paths).unwrap())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = daemon.0.stdout.take().unwrap();
        let ready = tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            BufReader::new(stdout).read_line(&mut line).unwrap();
            line
        });
        assert_eq!(
            tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
            DAEMON_READY
        );
        daemon
    }

    async fn client(&self) -> Client {
        let stream = UnixStream::connect(self.runtime.join("gitvane.sock")).await.unwrap();
        Client::connect_private_stream(
            stream,
            &AuthSecret::from_bytes(TOKEN),
            ClientHello {
                protocol_version: REMOTE_PROTOCOL_VERSION,
                client_nonce: HandshakeNonce::try_from(
                    "live-control-test-nonce-1234567".to_owned(),
                )
                .unwrap(),
                client_version: ProtocolText::try_from("live-control-test".to_owned()).unwrap(),
            },
            TransportLimits::default(),
        )
        .await
        .unwrap()
    }
}

fn canonical_text(path: &Path) -> String {
    fs::canonicalize(path).unwrap().to_str().unwrap().to_owned()
}

fn init_repository(path: &Path) {
    let repository = git2::Repository::init(path).unwrap();
    let tree = repository.find_tree(repository.index().unwrap().write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "Fixture", &tree, &[]).unwrap();
}

async fn request(client: &Client, operation: LiveOperation) -> LiveResult {
    let response = client
        .request(client.host_grant().clone(), RepositoryOperation::LiveControl(operation))
        .await
        .unwrap();
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::LiveControl(result) => result,
            other => panic!("unexpected result: {other:?}"),
        },
        other => panic!("unexpected response: {other:?}"),
    }
}

#[tokio::test]
async fn guest_layer_controls_use_daemon_data_directory() {
    let fixture = Fixture::new();
    let _daemon = fixture.spawn().await;
    let client = fixture.client().await;
    let statuses = request(&client, LiveOperation::LayerStatus).await;
    let LiveResult::LayerStatus(statuses) = statuses else {
        panic!("layer status was not returned");
    };
    // see NGG-1793
    assert_eq!(statuses.len(), 5);
    assert!(statuses.iter().all(|status| !status.installed));
    let removed = request(&client, LiveOperation::LayerRemove { name: None }).await;
    assert!(matches!(removed, LiveResult::LayerRemoved(0)));
    let pruned = request(&client, LiveOperation::LayerPrune).await;
    assert!(matches!(pruned, LiveResult::LayerPruned(0)));
    let fetched = client
        .request(
            client.host_grant().clone(),
            RepositoryOperation::LiveControl(LiveOperation::LayerFetch {
                name: Some("base".to_owned()),
            }),
        )
        .await
        .unwrap();
    assert!(matches!(fetched, RpcResponse::Failure(_)));
    client.shutdown().await.unwrap();
}

fn clone_request(source: &Path, destination: &Path) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(format!("file://{}", source.display())).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}

#[tokio::test]
async fn local_clone_id_is_returned_at_start_and_another_session_cancels_the_live_job() {
    let fixture = Fixture::new();
    let _daemon = fixture.spawn().await;
    let first = fixture.client().await;
    let destination = fixture.root.join("destination");
    let started = request(
        &first,
        LiveOperation::StartLocal {
            request: clone_request(&fixture.source, &destination),
            data_dir: fixture.root.join("app-data"),
        },
    )
    .await;
    let LiveResult::CloneStarted(start) = started else {
        panic!("start was not returned");
    };
    assert!(!start.job_id.as_str().is_empty());
    first.shutdown().await.unwrap();
    let second = fixture.client().await;
    let cancelled =
        request(&second, LiveOperation::CancelClone { job_id: start.job_id.clone() }).await;
    let LiveResult::CloneCancelled(outcome) = cancelled else {
        panic!("cancel was not returned");
    };
    assert!(outcome.accepted);
    let completed = tokio::time::timeout(DEADLINE, async {
        loop {
            let progress = request(
                &second,
                LiveOperation::CloneProgress { job_id: start.job_id.clone(), cursor: 0 },
            )
            .await;
            let LiveResult::CloneProgress(page) = progress else {
                panic!("progress was not returned");
            };
            if page.complete {
                break page;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(
        completed
            .updates
            .iter()
            .any(|update| matches!(update, CloneJobUpdate::Finished(CloneCompletion::Cancelled)))
    );
    second.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_clone_rejects_recorded_checkout_when_client_names_an_empty_store() {
    let fixture = Fixture::new();
    let checkout = fixture.root.join("recorded-checkout");
    git2::Repository::init(&checkout).unwrap();
    let database = store::open_app_sql_store(&fixture.root.join("app-data")).unwrap();
    let identity = repository_identity_from_directory(&checkout).unwrap();
    store::record_authorized_repository(
        &database,
        store::DurableGrantee::Gui,
        identity.as_str(),
        checkout.to_str().unwrap(),
    )
    .unwrap();
    drop(database);
    let _daemon = fixture.spawn().await;
    let client = fixture.client().await;
    let destination = checkout.join("nested-clone");
    let response = client
        .request(
            client.host_grant().clone(),
            RepositoryOperation::LiveControl(LiveOperation::StartLocal {
                request: clone_request(&fixture.source, &destination),
                data_dir: fixture.root.join("empty-client-store"),
            }),
        )
        .await
        .unwrap();
    assert!(matches!(response, RpcResponse::Failure(_)));
    assert!(!destination.exists());
    assert!(!fixture.root.join("empty-client-store").exists());
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn expired_clone_cursor_returns_retained_updates_and_terminal_outcome() {
    const EXTRA_UPDATES: usize = 6;
    const BURST_UPDATES: usize = MAX_LIVE_EVENTS + EXTRA_UPDATES;
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("bin/git"),
        format!(
            "#!/bin/sh\ni=1\nwhile [ \"$i\" -le {BURST_UPDATES} ]; do\n  printf 'remote: Counting objects: %s (%s/{BURST_UPDATES}), done\\r' \"$i\" \"$i\" >&2\n  i=$((i+1))\ndone\nexit 1\n"
        ),
    )
    .unwrap();
    let _daemon = fixture.spawn().await;
    let client = fixture.client().await;
    let destination = fixture.root.join("burst-destination");
    let started = request(
        &client,
        LiveOperation::StartLocal {
            request: clone_request(&fixture.source, &destination),
            data_dir: fixture.root.join("ignored-client-store"),
        },
    )
    .await;
    let LiveResult::CloneStarted(start) = started else {
        panic!("start was not returned");
    };
    let page = tokio::time::timeout(DEADLINE, async {
        loop {
            let result = request(
                &client,
                LiveOperation::CloneProgress { job_id: start.job_id.clone(), cursor: 0 },
            )
            .await;
            let LiveResult::CloneProgress(page) = result else {
                panic!("progress was not returned");
            };
            if page.complete {
                break page;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(page.cursor > MAX_LIVE_EVENTS as u64);
    assert_eq!(page.updates.len(), MAX_LIVE_EVENTS);
    assert!(page.updates.last().is_some_and(CloneJobUpdate::is_terminal));
    let resumed = request(
        &client,
        LiveOperation::CloneProgress { job_id: start.job_id, cursor: page.cursor },
    )
    .await;
    let LiveResult::CloneProgress(resumed) = resumed else {
        panic!("resumed progress was not returned");
    };
    assert_eq!(resumed.cursor, page.cursor);
    assert!(resumed.updates.is_empty());
    assert!(resumed.complete);
    client.shutdown().await.unwrap();
}

fn registration(label: &str, path: &str) -> LiveOperation {
    LiveOperation::RegisterRepository {
        label: ProtocolText::try_from(label.to_owned()).unwrap(),
        label_policy: LabelPolicy::Disambiguate,
        repository_path: path.to_owned(),
    }
}

async fn assert_refused(client: &Client, operation: LiveOperation) {
    let response = client
        .request(client.host_grant().clone(), RepositoryOperation::LiveControl(operation))
        .await
        .unwrap();
    assert!(matches!(response, RpcResponse::Failure(_)));
}

#[tokio::test]
async fn registered_repository_is_granted_to_later_sessions_without_a_restart() {
    let fixture = Fixture::new();
    let extra = fixture.root.join("extra");
    init_repository(&extra);
    let extra_path = extra.to_str().unwrap();
    let _daemon = fixture.spawn().await;
    let client = fixture.client().await;
    assert_eq!(client.repository_grants().repositories.len(), 1);
    let LiveResult::RepositoryRegistered(registered) =
        request(&client, registration("Smoke", extra_path)).await
    else {
        panic!("registration was not returned");
    };
    assert!(registered.created);
    assert_eq!(registered.label.as_str(), "Smoke");
    assert_eq!(registered.repository_path, extra_path);
    let LiveResult::RepositoryRegistered(repeated) =
        request(&client, registration("Smoke", extra_path)).await
    else {
        panic!("repeat registration was not returned");
    };
    assert!(!repeated.created);
    client.shutdown().await.unwrap();
    let later = fixture.client().await;
    let granted: Vec<_> = later
        .repository_grants()
        .repositories
        .iter()
        .map(|grant| (grant.label.as_str().to_owned(), grant.repository_path.clone()))
        .collect();
    assert_eq!(granted.len(), 2);
    assert!(granted.contains(&("Smoke".to_owned(), extra_path.to_owned())));
    later.shutdown().await.unwrap();
}

#[tokio::test]
async fn registration_refuses_conflicts_relative_paths_and_non_repositories() {
    let fixture = Fixture::new();
    let extra = fixture.root.join("extra");
    init_repository(&extra);
    let plain = fixture.root.join("plain");
    fs::create_dir(&plain).unwrap();
    let source = fixture.source.to_str().unwrap().to_owned();
    let traversal = format!("{}/../extra", fixture.source.display());
    let _daemon = fixture.spawn().await;
    let client = fixture.client().await;
    let refusals = [
        LiveOperation::RegisterRepository {
            label: ProtocolText::try_from("Another".to_owned()).unwrap(),
            label_policy: LabelPolicy::Exact,
            repository_path: source.clone(),
        },
        registration("Relative", "extra"),
        registration("Traversal", &traversal),
        registration("Plain", plain.to_str().unwrap()),
        registration("Missing", fixture.root.join("missing").to_str().unwrap()),
    ];
    for operation in refusals {
        assert_refused(&client, operation).await;
    }
    assert!(matches!(
        request(&client, registration("Fixture", &source)).await,
        LiveResult::RepositoryRegistered(registered) if !registered.created
    ));
    client.shutdown().await.unwrap();
    let later = fixture.client().await;
    assert_eq!(later.repository_grants().repositories.len(), 1);
    later.shutdown().await.unwrap();
}

#[tokio::test]
async fn repositories_requesting_one_label_are_registered_under_distinct_labels() {
    let fixture = Fixture::new();
    let first = fixture.root.join("first").join("same");
    let second = fixture.root.join("second").join("same");
    init_repository(&first);
    init_repository(&second);
    let _daemon = fixture.spawn().await;
    let client = fixture.client().await;
    let mut labels = Vec::new();
    for path in [&first, &second] {
        let LiveResult::RepositoryRegistered(registered) =
            request(&client, registration("same", path.to_str().unwrap())).await
        else {
            panic!("registration was not returned");
        };
        assert!(registered.created);
        labels.push(registered.label.as_str().to_owned());
    }
    assert_eq!(labels, ["same", "same-2"]);
    let LiveResult::RepositoryRegistered(repeated) =
        request(&client, registration("same", second.to_str().unwrap())).await
    else {
        panic!("repeated registration was not returned");
    };
    assert!(!repeated.created);
    assert_eq!(repeated.label.as_str(), "same-2");
    let third = fixture.root.join("third").join("same");
    init_repository(&third);
    assert_refused(
        &client,
        LiveOperation::RegisterRepository {
            label: ProtocolText::try_from("same".to_owned()).unwrap(),
            label_policy: LabelPolicy::Exact,
            repository_path: third.to_str().unwrap().to_owned(),
        },
    )
    .await;
    client.shutdown().await.unwrap();
    let later = fixture.client().await;
    let granted: Vec<_> = later
        .repository_grants()
        .repositories
        .iter()
        .map(|entry| (entry.label.as_str().to_owned(), entry.repository_path.clone()))
        .collect();
    assert_eq!(granted.len(), 3);
    assert!(granted.contains(&("same".to_owned(), canonical_text(&first))));
    assert!(granted.contains(&("same-2".to_owned(), canonical_text(&second))));
    later.shutdown().await.unwrap();
}
