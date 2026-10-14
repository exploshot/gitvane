use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::JobPhase;
use shared_types::guest_artifact::{GuestArtifactPin, GuestLayerFetch, GuestLayerFetchFuture};
use shared_types::microvm::GuestArchitecture;
use std::fs;
use std::future::Future;
use std::sync::{Arc, Mutex, mpsc};
use std::task::Poll;
use std::time::Duration;
use store::guest_layer_cache::{
    BaseViewInstall, GuestLayerCache, GuestLayerStaging, InstalledGuestLayer,
};
use workspace_runtime::guest_layers::{
    current_base_view, fetch, fetch_with_pin_and_probe, host_architecture, pinned_artifact, remove,
    remove_with_lock_probe, schedule_fetch, schedule_remove, status, status_against_pin,
    status_with_progress,
};
use workspace_runtime::jobs::{GitScheduler, named_job};

const KERNEL_BYTES: &[u8] = b"kernel fixture";
const DISK_BYTES: &[u8] = b"base disk fixture";
const LAYER_BYTES: &[u8] = b"cli layer fixture";
const ASYNC_OPERATION_TIMEOUT: Duration = Duration::from_secs(5);
const RUNTIME_HEARTBEAT_LIMIT: Duration = Duration::from_millis(500);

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
            tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, self.release.notified())
                .await
                .expect("fetch release");
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

struct FixtureFetcher {
    manifest: Vec<u8>,
}

impl GuestLayerFetch<GuestLayerStaging> for FixtureFetcher {
    fn fetch<'a>(
        &'a self,
        _pin: &'a GuestArtifactPin,
        _name: &'a str,
        staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(async move {
            for (name, bytes) in [
                ("manifest.json", self.manifest.as_slice()),
                ("kernel", KERNEL_BYTES),
                ("rootfs.squashfs", DISK_BYTES),
            ] {
                fs::write(staging.path().join(name), bytes).expect("staged file");
            }
            Ok(self.manifest.len() as u64)
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn distinct_scheduled_removals_both_execute() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, _) = fixture_view(root.path(), architecture);
    assert!(cache.installed().expect("initial index").len() >= 2);
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let base = named_job("guest-layer-remove").expect("base job");
    let all = named_job("guest-layer-remove").expect("all job");
    let (base_result, all_result) = tokio::join!(
        schedule_remove(&scheduler, root.path().to_path_buf(), Some("base".to_owned()), base),
        schedule_remove(&scheduler, root.path().to_path_buf(), None, all),
    );
    let result = (base_result.expect("remove base"), all_result.expect("remove all"));
    assert!(matches!(result, (1, 1) | (0, 2)));
    assert!(cache.installed().expect("final index").is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn distinct_scheduled_fetches_both_execute() {
    let root = tempfile::tempdir().expect("root");
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let first_started = Arc::new(tokio::sync::Notify::new());
    let first_release = Arc::new(tokio::sync::Notify::new());
    let first_fetcher = Arc::new(PausingFetcher {
        started: Arc::clone(&first_started),
        release: Arc::clone(&first_release),
    });
    let first_scheduler = scheduler.clone();
    let first_root = root.path().to_path_buf();
    let first = tokio::spawn(async move {
        schedule_fetch(
            &first_scheduler,
            first_root,
            "base".to_owned(),
            named_job("guest-layer-fetch").expect("first job"),
            first_fetcher,
        )
        .await
    });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, first_started.notified())
        .await
        .expect("first fetch started");
    let second_started = Arc::new(tokio::sync::Notify::new());
    let second_release = Arc::new(tokio::sync::Notify::new());
    let second_fetcher = Arc::new(PausingFetcher {
        started: Arc::clone(&second_started),
        release: Arc::clone(&second_release),
    });
    let mut second = Box::pin(schedule_fetch(
        &scheduler,
        root.path().to_path_buf(),
        "codex".to_owned(),
        named_job("guest-layer-fetch").expect("second job"),
        second_fetcher,
    ));
    std::future::poll_fn(|cx| {
        assert!(second.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    first_release.notify_one();
    assert!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, first)
            .await
            .expect("first deadline")
            .expect("first join")
            .is_err()
    );
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, second_started.notified())
        .await
        .expect("second fetch started");
    second_release.notify_one();
    assert!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, second)
            .await
            .expect("second deadline")
            .is_err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_fetch_keeps_install_locked_until_removal() {
    let root = tempfile::tempdir().expect("root");
    let manifest = fixture_manifest(host_architecture().expect("architecture"));
    let pin = fixture_pin(&manifest);
    let fetcher = FixtureFetcher { manifest };
    let entered = Arc::new(tokio::sync::Notify::new());
    let (release, release_rx) = mpsc::channel();
    let install_entered = Arc::clone(&entered);
    let install_release = Mutex::new(release_rx);
    let probe = Arc::new(move || {
        install_entered.notify_one();
        install_release
            .lock()
            .expect("release receiver")
            .recv_timeout(ASYNC_OPERATION_TIMEOUT)
            .expect("install release");
    });
    let fetch_root = root.path().to_path_buf();
    let fetching = tokio::spawn(async move {
        fetch_with_pin_and_probe(&fetch_root, "base", &fetcher, None, &pin, Some(probe)).await
    });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, entered.notified())
        .await
        .expect("install entered deadline");
    fetching.abort();
    assert!(fetching.await.expect_err("fetch cancelled").is_cancelled());
    let lock_attempted = Arc::new(tokio::sync::Notify::new());
    let attempt_signal = Arc::clone(&lock_attempted);
    let removal_probe = Arc::new(move || attempt_signal.notify_one());
    let removal_root = root.path().to_path_buf();
    let removing = tokio::spawn(async move {
        remove_with_lock_probe(&removal_root, None, None, Some(removal_probe)).await
    });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, lock_attempted.notified())
        .await
        .expect("removal lock contention");
    assert!(!removing.is_finished());
    release.send(()).expect("release install");
    assert_eq!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, removing)
            .await
            .expect("removal deadline")
            .expect("removal worker")
            .expect("remove all"),
        1
    );
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    assert!(cache.installed().expect("final index").is_empty());
    assert!(!root.path().join("guest-image").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn removal_waits_off_runtime_for_a_fetch_and_reports_real_cache_units() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, LAYER_BYTES).expect("source");
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest(LAYER_BYTES),
                bytes: LAYER_BYTES.len() as u64,
            },
            &source,
        )
        .expect("install");
    assert!(cache.installed().expect("initial index").len() >= 1);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let fetcher = PausingFetcher { started: Arc::clone(&started), release: Arc::clone(&release) };
    let fetch_root = root.path().to_path_buf();
    let fetching = tokio::spawn(async move { fetch(&fetch_root, "base", &fetcher).await });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, started.notified()).await.expect("fetch started");
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let job = named_job("guest-layer-removal-progress").expect("job");
    let removal_root = root.path().to_path_buf();
    let removing_scheduler = scheduler.clone();
    let removing_job = job.clone();
    let lock_attempted = Arc::new(tokio::sync::Notify::new());
    let attempt_signal = Arc::clone(&lock_attempted);
    let probe = Arc::new(move || attempt_signal.notify_one());
    let removing = tokio::spawn(async move {
        removing_scheduler
            .run_background_async(removing_job, move |context| async move {
                remove_with_lock_probe(&removal_root, None, Some(context), Some(probe)).await
            })
            .await
    });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, lock_attempted.notified())
        .await
        .expect("operation lock attempt");
    let progress_while_blocked = scheduler.poll(&job).expect("running progress");
    let heartbeat = tokio::time::timeout(RUNTIME_HEARTBEAT_LIMIT, tokio::spawn(async {})).await;
    let blocked = !removing.is_finished();
    release.notify_one();
    assert!(matches!(progress_while_blocked.phase, JobPhase::Running));
    heartbeat.expect("runtime heartbeat deadline").expect("runtime heartbeat");
    assert!(blocked);
    assert_eq!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, removing)
            .await
            .expect("removal deadline")
            .expect("removal join")
            .expect("removal"),
        1
    );
    assert!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, fetching)
            .await
            .expect("fetch deadline")
            .expect("fetch join")
            .is_err()
    );
    let progress = scheduler.poll(&job).expect("job progress");
    assert_eq!((progress.completed_units, progress.total_units), (1, Some(1)));
    assert!(cache.installed().expect("index").is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn optional_fetch_marks_base_and_layer_fetching_for_every_status_caller() {
    let root = tempfile::tempdir().expect("root");
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let fetcher = PausingFetcher { started: Arc::clone(&started), release: Arc::clone(&release) };
    let fetch_root = root.path().to_path_buf();
    let fetching = tokio::spawn(async move { fetch(&fetch_root, "codex", &fetcher).await });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, started.notified()).await.expect("fetch started");

    let direct = status(root.path()).await.expect("direct status");
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let job = named_job("guest-layer-status-during-fetch").expect("job");
    let progress_root = root.path().to_path_buf();
    let through_job = scheduler
        .run_background_async(job, move |context| async move {
            status_with_progress(&progress_root, context).await
        })
        .await
        .expect("job status");
    assert!(direct.len() >= 3);
    assert_eq!(direct.len(), through_job.len());
    for statuses in [&direct, &through_job] {
        for name in ["base", "codex"] {
            assert!(statuses.iter().find(|entry| entry.name == name).expect("layer").fetching);
        }
        for name in ["claude-code", "rust-toolchain"] {
            assert!(!statuses.iter().find(|entry| entry.name == name).expect("layer").fetching);
        }
    }
    release.notify_one();
    assert!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, fetching)
            .await
            .expect("fetch deadline")
            .expect("fetch join")
            .is_err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn prune_reports_advancing_units_from_real_cache_objects() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    for (name, bytes) in [("codex", LAYER_BYTES), ("claude-code", &b"second orphan"[..])] {
        let source = root.path().join(name);
        fs::write(&source, bytes).expect("source");
        cache
            .install(
                InstalledGuestLayer {
                    name: name.to_owned(),
                    sha256: digest(bytes),
                    bytes: bytes.len() as u64,
                },
                &source,
            )
            .expect("install");
        assert_eq!(cache.remove(name).expect("unindex"), 1);
    }
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let job = named_job("guest-layer-prune-progress").expect("job");
    let worker_scheduler = scheduler.clone();
    let worker_job = job.clone();
    let worker_root = root.path().to_path_buf();
    let (reported_tx, reported_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let running = tokio::spawn(async move {
        worker_scheduler
            .run_background_async(worker_job, move |context| async move {
                tokio::task::spawn_blocking(move || {
                    let mut reported_tx = Some(reported_tx);
                    GuestLayerCache::new(&worker_root)?.prune_with_progress(|completed, total| {
                        context.report(completed, Some(total))?;
                        if completed == 1 {
                            reported_tx.take().expect("first report").send(()).expect("reported");
                            release_rx.recv_timeout(ASYNC_OPERATION_TIMEOUT).expect("release");
                        }
                        Ok(())
                    })
                })
                .await
                .expect("blocking worker")
            })
            .await
    });
    tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, reported_rx)
        .await
        .expect("first object deadline")
        .expect("first object reported");
    let progress = scheduler.poll(&job).expect("running progress");
    assert_eq!((progress.completed_units, progress.total_units), (1, Some(2)));
    release_tx.send(()).expect("release prune");
    assert_eq!(
        tokio::time::timeout(ASYNC_OPERATION_TIMEOUT, running)
            .await
            .expect("prune deadline")
            .expect("prune join")
            .expect("prune"),
        2
    );
    let complete = scheduler.poll(&job).expect("completed progress");
    assert_eq!((complete.completed_units, complete.total_units), (2, Some(2)));
}

struct FailingFetcher;

impl GuestLayerFetch<GuestLayerStaging> for FailingFetcher {
    fn fetch<'a>(
        &'a self,
        _pin: &'a GuestArtifactPin,
        _name: &'a str,
        staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(async move {
            fs::write(staging.path().join("manifest.json"), LAYER_BYTES).expect("staged download");
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

#[tokio::test]
async fn failed_fetch_removes_its_staged_bytes() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let pin = pinned_artifact(architecture, "base").expect("pin");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let staging = cache.staging(pin.oci_digest()).expect("staging");
    let staged = staging.path().to_path_buf();
    drop(staging);
    assert!(fetch(root.path(), "base", &FailingFetcher).await.is_err());
    assert!(!staged.exists());
}

#[tokio::test]
async fn published_pins_report_uninstalled_layers_in_empty_data_directory() {
    const ARCHITECTURES: [GuestArchitecture; 2] =
        [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    const ARTIFACTS: [&str; 4] = ["base", "codex", "claude-code", "rust-toolchain"];
    const EXPECTED_PINS: usize = ARCHITECTURES.len() * ARTIFACTS.len();
    assert_eq!(include_str!("../src/guest_image_pins.txt").lines().count(), EXPECTED_PINS);
    for architecture in ARCHITECTURES {
        for artifact in ARTIFACTS {
            let pin = pinned_artifact(architecture, artifact).expect("published pin");
            assert!(pin.manifest_bytes() > 0);
        }
    }
    let root = tempfile::tempdir().expect("root");
    let statuses = status(root.path()).await.expect("uninstalled status");
    assert_eq!(statuses.len(), ARTIFACTS.len());
    assert!(statuses.len() >= 3);
    assert!(statuses.iter().all(|entry| !entry.installed && !entry.corrupt));
    assert!(statuses.iter().all(|entry| entry.pinned_digest.len() == 64));
}

#[tokio::test]
async fn status_exposes_metadata_and_removal_for_installed_and_absent_layers() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (_cache, pin) = fixture_view(root.path(), architecture);
    let statuses = status_against_pin(root.path(), architecture, &pin).expect("status");
    assert!(statuses.len() >= 3);
    assert_eq!(statuses.len(), 4);
    let base = statuses.iter().find(|entry| entry.name == "base").expect("base");
    assert_eq!(base.shipped_bytes, Some((KERNEL_BYTES.len() + DISK_BYTES.len()) as u64));
    assert_eq!(base.installed_bytes, base.shipped_bytes);
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(codex.installed);
    assert_eq!(codex.version.as_deref(), Some("1"));
    assert_eq!(codex.shipped_bytes, Some(LAYER_BYTES.len() as u64));
    let claude = statuses.iter().find(|entry| entry.name == "claude-code").expect("claude");
    assert!(!claude.installed);
    assert_eq!(claude.shipped_bytes, Some(LAYER_BYTES.len() as u64));
    assert_eq!(remove(root.path(), Some("codex".to_owned()), None).await.expect("remove"), 1);
    let after = status_against_pin(root.path(), architecture, &pin).expect("after");
    assert!(after.len() >= 3);
    assert!(!after.iter().find(|entry| entry.name == "codex").expect("codex").installed);
    assert_eq!(remove(root.path(), None, None).await.expect("remove all"), 1);
    let empty = status_against_pin(root.path(), architecture, &pin).expect("empty");
    assert!(empty.len() >= 3);
    assert!(empty.iter().all(|entry| !entry.installed));
}

#[test]
fn status_reports_a_fetch_held_by_the_cache() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    let codex_pin = pinned_artifact(architecture, "codex").expect("pin");
    let staging = cache.staging(codex_pin.oci_digest()).expect("staging");
    let fetching = status_against_pin(root.path(), architecture, &pin).expect("fetching status");
    assert!(fetching.len() >= 3);
    assert!(fetching.iter().find(|entry| entry.name == "codex").expect("codex").fetching);
    drop(staging);
    let settled = status_against_pin(root.path(), architecture, &pin).expect("settled status");
    assert!(settled.len() >= 3);
    assert!(!settled.iter().find(|entry| entry.name == "codex").expect("codex").fetching);
}

#[test]
fn removing_base_does_not_trust_cached_optional_layer_as_pinned() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    assert_eq!(cache.remove("base").expect("remove base"), 1);
    let statuses = status_against_pin(root.path(), architecture, &pin).expect("status");
    assert!(statuses.len() >= 3);
    assert_eq!(statuses.len(), 4);
    let base = statuses.iter().find(|entry| entry.name == "base").expect("base");
    assert!(!base.installed);
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    let codex_pin = pinned_artifact(architecture, "codex").expect("codex pin");
    assert_eq!(codex.pinned_digest, codex_pin.oci_digest());
    assert!(!codex.installed);
    assert!(codex.corrupt);
    assert_eq!(codex.installed_bytes, Some(LAYER_BYTES.len() as u64));
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture_manifest(architecture: GuestArchitecture) -> Vec<u8> {
    let arch = match architecture {
        GuestArchitecture::Aarch64 => "aarch64-linux",
        GuestArchitecture::X86_64 => "x86_64-linux",
    };
    let layers: Vec<_> = [("codex", "/dev/vdc"), ("claude-code", "/dev/vdd"), ("rust-toolchain", "/dev/vde")]
        .into_iter().map(|(name, device)| serde_json::json!({
            "name": name, "version": "1", "sha256": digest(LAYER_BYTES),
            "uncompressedBytes": LAYER_BYTES.len(), "shippedBytes": LAYER_BYTES.len(),
            "mountPoint": format!("/run/gitvane/layers/{name}"), "device": device, "format": "squashfs"
        })).collect();
    serde_json::to_vec(&serde_json::json!({
        "arch": arch, "format": "squashfs", "kernelSha256": digest(KERNEL_BYTES),
        "kernelBytes": KERNEL_BYTES.len(),
        "rootfsSha256": digest(DISK_BYTES), "rootfsUncompressedBytes": DISK_BYTES.len(),
        "rootfsShippedBytes": DISK_BYTES.len(), "layers": layers
    }))
    .expect("manifest")
}

fn fixture_pin(manifest: &[u8]) -> GuestArtifactPin {
    GuestArtifactPin::new(
        &format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{}", digest(b"oci fixture")),
        &digest(manifest),
        manifest.len() as u64,
    )
    .expect("pin")
}

fn fixture_view(
    root: &std::path::Path,
    architecture: GuestArchitecture,
) -> (GuestLayerCache, GuestArtifactPin) {
    let cache = GuestLayerCache::new(root).expect("cache");
    let manifest = fixture_manifest(architecture);
    let pin = fixture_pin(&manifest);
    let staged = cache.staging(pin.oci_digest()).expect("staging").path().to_path_buf();
    for (name, bytes) in [
        ("manifest.json", manifest.as_slice()),
        ("kernel", KERNEL_BYTES),
        ("rootfs.squashfs", DISK_BYTES),
    ] {
        fs::write(staged.join(name), bytes).expect("staged file");
    }
    cache
        .install_base_view(BaseViewInstall {
            data_dir: root,
            staged: &staged,
            manifest_digest: &digest(&manifest),
            manifest_bytes: manifest.len() as u64,
            kernel_digest: &digest(KERNEL_BYTES),
            kernel_bytes: KERNEL_BYTES.len() as u64,
            disk_digest: &digest(DISK_BYTES),
            disk_bytes: DISK_BYTES.len() as u64,
        })
        .expect("view");
    let layer_source = root.join("layer-source");
    fs::write(&layer_source, LAYER_BYTES).expect("layer source");
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest(LAYER_BYTES),
                bytes: LAYER_BYTES.len() as u64,
            },
            &layer_source,
        )
        .expect("layer");
    (cache, pin)
}

#[tokio::test]
async fn status_reports_corrupt_indexed_layer() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    let bytes = b"cached layer";
    fs::write(&source, bytes).expect("source");
    let layer = InstalledGuestLayer {
        name: "codex".to_owned(),
        sha256: format!("{:x}", Sha256::digest(bytes)),
        bytes: bytes.len() as u64,
    };
    let object = cache.install(layer, &source).expect("install");
    fs::write(&object, vec![b'x'; bytes.len()]).expect("corrupt object");
    let statuses = status(root.path()).await.expect("status");
    assert_eq!(statuses.len(), 4);
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(!codex.installed);
    assert!(codex.corrupt);
}

#[test]
fn corrupt_kernel_requires_base_refetch() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    assert!(current_base_view(&cache, architecture, &pin).expect("current view").0.is_some());
    fs::write(root.path().join("guest-image/kernel"), b"corrupt kernel").expect("corrupt kernel");
    assert!(current_base_view(&cache, architecture, &pin).expect("refetch required").0.is_none());
}

#[test]
fn status_requires_current_usable_pinned_view() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    let current = status_against_pin(root.path(), architecture, &pin).expect("current status");
    assert_eq!(current.len(), 4);
    assert!(current.iter().find(|entry| entry.name == "base").expect("base").installed);
    assert!(current.iter().find(|entry| entry.name == "codex").expect("codex").installed);

    let stale_pin = fixture_pin(b"next pinned manifest");
    let outdated =
        status_against_pin(root.path(), architecture, &stale_pin).expect("outdated status");
    assert_eq!(outdated.len(), current.len());
    assert!(outdated.iter().all(|entry| !entry.installed));
    assert!(outdated.iter().find(|entry| entry.name == "base").expect("base").corrupt);
    assert!(outdated.iter().find(|entry| entry.name == "codex").expect("codex").corrupt);

    fs::write(root.path().join("guest-image/kernel"), b"corrupt kernel").expect("corrupt kernel");
    let corrupt = status_against_pin(root.path(), architecture, &pin).expect("corrupt status");
    assert_eq!(corrupt.len(), current.len());
    let base = corrupt.iter().find(|entry| entry.name == "base").expect("base");
    assert!(!base.installed);
    assert!(base.corrupt);
    assert!(corrupt.iter().all(|entry| !entry.installed));

    fs::write(root.path().join("guest-image/kernel"), KERNEL_BYTES).expect("restore kernel");
    let object = cache.object_path(&digest(LAYER_BYTES)).expect("layer object");
    fs::write(object, b"corrupt layer bytes").expect("corrupt object");
    let layer_corrupt = status_against_pin(root.path(), architecture, &pin).expect("layer status");
    assert_eq!(layer_corrupt.len(), current.len());
    let codex = layer_corrupt.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(!codex.installed);
    assert!(codex.corrupt);
    assert!(layer_corrupt.iter().find(|entry| entry.name == "base").expect("base").installed);
}
