use gitvane_core::live_jobs::LiveJobController;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::guest_artifact::{GuestArtifactPin, GuestLayerFetch, GuestLayerFetchFuture};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use store::guest_layer_cache::{GuestLayerCache, GuestLayerStaging, InstalledGuestLayer};
use workspace_runtime::guest_layers;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::repository_scope::RepositoryScope;

const FETCH_START_TIMEOUT: Duration = Duration::from_secs(5);
const OPERATION_TIMEOUT: Duration = Duration::from_secs(5);
const RUNTIME_HEARTBEAT_LIMIT: Duration = Duration::from_millis(500);
const BASE_LAYER: &str = "base";
const OPTIONAL_LAYER: &str = "codex";
const LARGE_VERIFICATION_BYTES: u64 = 256 * 1024 * 1024;
const HASH_CHUNK_BYTES: usize = 64 * 1024;

struct PausingFetcher {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl GuestLayerFetch<GuestLayerStaging> for PausingFetcher {
    fn fetch<'a>(
        &'a self,
        _pin: &'a GuestArtifactPin,
        _name: &'a str,
        _staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(async move {
            self.started.notify_one();
            self.release.notified().await;
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

async fn assert_daemon_operation_keeps_runtime_responsive(operation: LiveOperation) {
    let expects_prune = matches!(operation, LiveOperation::LayerPrune);
    let root = tempfile::tempdir().expect("root");
    let lock_attempted = Arc::new(tokio::sync::Notify::new());
    let attempt_signal = Arc::clone(&lock_attempted);
    let controller = Arc::new(LiveJobController::with_operation_lock_probe(
        Arc::new(RepositoryScope::default()),
        root.path().to_path_buf(),
        Arc::new(move || attempt_signal.notify_one()),
    ));
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let fetcher = PausingFetcher { started: Arc::clone(&started), release: Arc::clone(&release) };
    let fetch_root = root.path().to_path_buf();
    let fetching =
        tokio::spawn(async move { guest_layers::fetch(&fetch_root, BASE_LAYER, &fetcher).await });
    tokio::time::timeout(FETCH_START_TIMEOUT, started.notified()).await.expect("fetch started");

    let running = tokio::spawn(async move { controller.execute(operation).await });
    tokio::time::timeout(OPERATION_TIMEOUT, lock_attempted.notified())
        .await
        .expect("operation lock attempt");
    let heartbeat = tokio::time::timeout(RUNTIME_HEARTBEAT_LIMIT, tokio::spawn(async {})).await;
    let blocked = !running.is_finished();
    release.notify_one();
    heartbeat.expect("runtime heartbeat deadline").expect("runtime heartbeat");
    assert!(blocked);
    let outcome = tokio::time::timeout(OPERATION_TIMEOUT, running)
        .await
        .expect("daemon operation deadline")
        .expect("daemon operation join")
        .expect("daemon operation");
    if expects_prune {
        assert!(matches!(outcome, LiveResult::LayerPruned(0)));
    } else {
        assert!(matches!(outcome, LiveResult::LayerRemoved(0)));
    }
    assert!(
        tokio::time::timeout(OPERATION_TIMEOUT, fetching)
            .await
            .expect("fetch deadline")
            .expect("fetch join")
            .is_err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn daemon_guest_layer_mutations_wait_off_the_runtime_worker() {
    let root = tempfile::tempdir().expect("root");
    let database = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let profile = serde_json::from_value(serde_json::json!({
        "account": {
            "connectionId": "github|https://ghe.corp:443/api/v3|1", "kind": "gitHub",
            "deployment": "cloud", "accountId": "1", "login": "enterprise-user",
            "apiOrigin": "https://ghe.corp:443/api/v3", "webOrigin": "https://ghe.corp:443"
        },
        "tokenKind": "personalAccess", "proxy": null, "trustedRootPem": null
    }))
    .expect("enterprise profile");
    store::put_provider_profile(&database, &profile).expect("store enterprise profile");
    let digest = format!("{:x}", Sha256::digest(b"fixture"));
    let pin = GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{digest}"),
        &digest,
        1,
    )
    .expect("pin");
    let staging =
        GuestLayerCache::new(root.path()).expect("cache").staging(&digest).expect("staging");
    assert!(matches!(
        gitvane_core::guest_layers::fetcher(database)
            .expect("fetcher")
            .fetch(&pin, OPTIONAL_LAYER, &staging)
            .await,
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(
                shared_errors::GuestFetchFailure::GitHubPackageAccessRequired
            ),
            ..
        })
    ));
    assert_daemon_operation_keeps_runtime_responsive(LiveOperation::LayerRemove {
        name: Some(OPTIONAL_LAYER.to_owned()),
    })
    .await;
    assert_daemon_operation_keeps_runtime_responsive(LiveOperation::LayerRemove { name: None })
        .await;
    assert_daemon_operation_keeps_runtime_responsive(LiveOperation::LayerPrune).await;
}

#[tokio::test(flavor = "current_thread")]
async fn large_layer_status_verification_keeps_concurrent_daemon_request_responsive() {
    let root = tempfile::tempdir().expect("root");
    let source = root.path().join("large-layer");
    std::fs::File::create(&source)
        .expect("source")
        .set_len(LARGE_VERIFICATION_BYTES)
        .expect("source length");
    let mut hasher = Sha256::new();
    let chunk = [0_u8; HASH_CHUNK_BYTES];
    for _ in 0..LARGE_VERIFICATION_BYTES / HASH_CHUNK_BYTES as u64 {
        hasher.update(chunk);
    }
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    cache
        .install(
            InstalledGuestLayer {
                name: OPTIONAL_LAYER.to_owned(),
                sha256: format!("{:x}", hasher.finalize()),
                bytes: LARGE_VERIFICATION_BYTES,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("install");
    let verification_started = Arc::new(tokio::sync::Notify::new());
    let started_signal = Arc::clone(&verification_started);
    let (release_verification, verification_release) = mpsc::channel();
    let verification_release = Mutex::new(verification_release);
    let paused = AtomicBool::new(false);
    let probe = Arc::new(move || {
        if !paused.swap(true, Ordering::AcqRel) {
            started_signal.notify_one();
            verification_release
                .lock()
                .expect("verification release lock")
                .recv()
                .expect("verification release");
        }
    });
    let controller = Arc::new(LiveJobController::with_verification_probe(
        Arc::new(RepositoryScope::default()),
        root.path().to_path_buf(),
        probe,
    ));
    let status_controller = Arc::clone(&controller);
    let status =
        tokio::spawn(async move { status_controller.execute(LiveOperation::LayerStatus).await });
    tokio::time::timeout(OPERATION_TIMEOUT, verification_started.notified())
        .await
        .expect("verification started");
    let prune_controller = Arc::clone(&controller);
    let prune =
        tokio::spawn(async move { prune_controller.execute(LiveOperation::LayerPrune).await });
    let concurrent =
        tokio::spawn(async move { controller.execute(LiveOperation::UserLayerStatus).await });
    let result = tokio::time::timeout(OPERATION_TIMEOUT, concurrent)
        .await
        .expect("concurrent daemon deadline")
        .expect("concurrent daemon join")
        .expect("concurrent daemon result");
    assert!(matches!(result, LiveResult::UserLayerStatus(ref layers) if layers.is_empty()));
    assert!(!status.is_finished());
    assert!(!prune.is_finished());
    release_verification.send(()).expect("release verification");
    let result = tokio::time::timeout(OPERATION_TIMEOUT, status)
        .await
        .expect("status deadline")
        .expect("status join")
        .expect("status result");
    assert!(matches!(result, LiveResult::LayerStatus(ref layers) if layers.len() >= 3));
    let pruned = tokio::time::timeout(OPERATION_TIMEOUT, prune)
        .await
        .expect("prune deadline")
        .expect("prune join")
        .expect("prune result");
    assert!(matches!(pruned, LiveResult::LayerPruned(_)));
}
