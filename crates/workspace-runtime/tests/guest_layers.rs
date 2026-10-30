use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage};
use shared_types::JobPhase;
use shared_types::guest_artifact::{GuestArtifactPin, GuestLayerFetch, GuestLayerFetchFuture};
use shared_types::microvm::GuestArchitecture;
use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::task::Poll;
use std::time::Duration;
use store::guest_layer_cache::{
    BaseViewInstall, GuestLayerCache, GuestLayerStaging, InstalledGuestLayer,
};
use workspace_runtime::guest_layers::{
    current_base_view, fetch, fetch_with_pin_and_probe, host_architecture,
    layer_name_for_digest_against_pin, pinned_artifact, remove, remove_with_lock_probe,
    schedule_fetch, schedule_remove, status, status_against_pin, status_with_progress,
};
use workspace_runtime::jobs::{GitScheduler, named_job};
use workspace_runtime::user_layers;

#[path = "../src/guest_pin_records.rs"]
mod guest_pin_records;

const KERNEL_BYTES: &[u8] = b"kernel fixture";
const DISK_BYTES: &[u8] = b"base disk fixture";
const REPLACEMENT_DISK_BYTES: &[u8] = b"replacement base disk fixture";
const LAYER_BYTES: &[u8] = b"cli layer fixture";
const USER_LAYER_BYTES: &[u8] = b"user layer fixture";
const REBUILT_USER_LAYER_BYTES: &[u8] = b"rebuilt user layer fixture";
const TEST_REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_REVISION: &str = "abcdef0123456789abcdef0123456789abcdef01";
const LEGACY_ACTIVE_FILE: &str = "guest-layers/active-user-v1";
const INSTALLED_INDEX: &str = "guest-layers/installed-v2.json";
const BASE_VIEW_LOCK: &str = "guest-layers/.guest-base-view.lock";
const STATUS_LOCK_OBSERVATION: Duration = Duration::from_millis(100);
const STATUS_ARTIFACTS: [&str; 5] =
    ["base", "codex", "claude-code", "rust-toolchain", "nix-builder"];
const COMMITTED_PIN_COUNT: usize = 10;

#[tokio::test]
async fn replacing_an_active_name_keeps_its_attached_digest_until_activation() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let old_source = root.path().join("old-source");
    let new_source = root.path().join("new-source");
    fs::write(&old_source, USER_LAYER_BYTES).expect("old source");
    fs::write(&new_source, REBUILT_USER_LAYER_BYTES).expect("new source");
    let name = "user:tools";
    let old_digest = digest(USER_LAYER_BYTES);
    let new_digest = digest(REBUILT_USER_LAYER_BYTES);
    cache
        .install(
            InstalledGuestLayer {
                name: name.to_owned(),
                sha256: old_digest.clone(),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &old_source,
        )
        .expect("old install");
    cache.activate_user("tools").expect("old activation");
    cache
        .install(
            InstalledGuestLayer {
                name: name.to_owned(),
                sha256: new_digest.clone(),
                bytes: REBUILT_USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &new_source,
        )
        .expect("replacement install");
    assert!(cache.activate_user("missing").is_err());
    assert_eq!(cache.installed_user().expect("installed").len(), 1);
    assert_eq!(cache.prune().expect("prune"), 0);
    let active =
        user_layers::verified_disk(root.path(), TEST_REVISION).expect("disk").expect("active");
    assert_eq!(active.sha256, digest_bytes(USER_LAYER_BYTES));
    assert_eq!(active.bytes, USER_LAYER_BYTES.len() as u64);
    assert!(matches!(
        cache.remove_user("tools"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. })
    ));
    let pending = user_layers::status(root.path()).await.expect("pending status");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].sha256.as_deref(), Some(old_digest.as_str()));
    cache.activate_user("tools").expect("new activation");
    let updated = user_layers::verified_disk(root.path(), TEST_REVISION)
        .expect("updated disk")
        .expect("active");
    assert_eq!(updated.sha256, digest_bytes(REBUILT_USER_LAYER_BYTES));
    assert_eq!(updated.bytes, REBUILT_USER_LAYER_BYTES.len() as u64);
}

#[test]
fn install_and_activation_bind_each_build_to_its_own_digest() {
    let root = tempfile::tempdir().expect("root");
    let first = root.path().join("first-source");
    let second = root.path().join("second-source");
    fs::write(&first, USER_LAYER_BYTES).expect("first source");
    fs::write(&second, REBUILT_USER_LAYER_BYTES).expect("second source");
    let cases = [(&first, USER_LAYER_BYTES), (&second, REBUILT_USER_LAYER_BYTES)];
    assert_eq!(fs::read_dir(root.path()).expect("sources").count(), cases.len());
    for (source, bytes) in cases {
        let cache = GuestLayerCache::new(root.path()).expect("cache");
        let expected = digest(bytes);
        let installed = cache
            .install_and_activate_user(
                "tools",
                InstalledGuestLayer {
                    name: "user:tools".to_owned(),
                    sha256: expected.clone(),
                    bytes: bytes.len() as u64,
                    nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                },
                source,
            )
            .expect("install and activate");
        let installed_bytes = fs::read(installed).expect("installed object");
        assert_eq!(installed_bytes.as_slice(), bytes);
        let active = cache.active_user_layer().expect("active").expect("selection");
        assert_eq!(active.sha256, expected);
    }
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let before = cache.active_user_layer().expect("active").expect("selection");
    assert!(
        cache
            .install_and_activate_user(
                "tools",
                InstalledGuestLayer {
                    name: "user:tools".to_owned(),
                    sha256: digest(USER_LAYER_BYTES),
                    bytes: USER_LAYER_BYTES.len() as u64,
                    nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                },
                &root.path().join("missing-source"),
            )
            .is_err()
    );
    assert_eq!(cache.active_user_layer().expect("active"), Some(before));
    let barrier = Arc::new(Barrier::new(cases.len()));
    let root_path = root.path();
    let outcomes = std::thread::scope(|scope| {
        let handles = cases
            .iter()
            .map(|(source, bytes)| {
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    let cache = GuestLayerCache::new(root_path).expect("thread cache");
                    let expected = digest(bytes);
                    barrier.wait();
                    let path = cache
                        .install_and_activate_user(
                            "tools",
                            InstalledGuestLayer {
                                name: "user:tools".to_owned(),
                                sha256: expected.clone(),
                                bytes: bytes.len() as u64,
                                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                            },
                            source,
                        )
                        .expect("concurrent install");
                    (expected, fs::read(path).expect("concurrent object"))
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(handles.len(), cases.len());
        handles.into_iter().map(|handle| handle.join().expect("build thread")).collect::<Vec<_>>()
    });
    assert_eq!(outcomes.len(), cases.len());
    for (expected, bytes) in &outcomes {
        assert_eq!(digest(bytes), expected.as_str());
    }
    let final_digest = cache.active_user_layer().expect("active").expect("selection").sha256;
    assert!(outcomes.iter().any(|(digest, _)| digest == &final_digest));
}

#[test]
fn rebuilding_migrates_a_legacy_active_name_without_inventing_its_revision() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let old_source = root.path().join("old-source");
    let new_source = root.path().join("new-source");
    fs::write(&old_source, USER_LAYER_BYTES).expect("old source");
    fs::write(&new_source, REBUILT_USER_LAYER_BYTES).expect("new source");
    cache
        .install(
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &old_source,
        )
        .expect("old install");
    fs::write(
        root.path().join("guest-layers/installed-v1.json"),
        serde_json::json!({"version": 1, "layers": [{
            "name": "user:tools", "sha256": digest(USER_LAYER_BYTES),
            "bytes": USER_LAYER_BYTES.len()
        }]})
        .to_string(),
    )
    .expect("legacy index");
    fs::remove_file(root.path().join(INSTALLED_INDEX)).expect("remove new index");
    fs::write(root.path().join(LEGACY_ACTIVE_FILE), b"tools").expect("legacy selection");
    cache
        .install(
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(REBUILT_USER_LAYER_BYTES),
                bytes: REBUILT_USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &new_source,
        )
        .expect("replacement install");
    assert!(root.path().join(INSTALLED_INDEX).exists());
    let active = cache.active_user_layer().expect("active").expect("selection");
    assert_eq!(active.sha256, digest(USER_LAYER_BYTES));
    assert_eq!(active.nixpkgs_revision, None);
    assert!(matches!(
        user_layers::verified_disk(root.path(), TEST_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UserLayerBaseIncompatible,
        })
    ));
}

#[test]
fn user_layer_revision_is_persisted_and_mismatched_base_is_refused() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    cache
        .install_and_activate_user(
            "tools",
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &source,
        )
        .expect("install");
    let reopened = GuestLayerCache::new(root.path()).expect("reopen");
    let active = reopened.active_user_layer().expect("active").expect("selection");
    assert_eq!(active.nixpkgs_revision.as_deref(), Some(TEST_REVISION));
    assert!(matches!(
        user_layers::verified_disk(root.path(), OTHER_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::UserLayerBaseIncompatible,
        })
    ));
    assert!(user_layers::verified_disk(root.path(), TEST_REVISION).expect("compatible").is_some());
}

#[test]
fn removal_commits_selection_and_installed_layers_in_one_index() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    cache
        .install_and_activate_user(
            "tools",
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &source,
        )
        .expect("install");
    let stale_pin = root.path().join("guest-layers/active-user-v2");
    fs::write(
        &stale_pin,
        serde_json::json!({
            "version": 1, "name": "tools", "sha256": digest(USER_LAYER_BYTES),
            "bytes": USER_LAYER_BYTES.len()
        })
        .to_string(),
    )
    .expect("stale pin");
    assert_eq!(cache.installed_user().expect("installed before removal").len(), 1);
    assert!(cache.active_user_layer().expect("active before removal").is_some());
    cache.remove_user("tools").expect("remove");
    assert!(stale_pin.exists());
    let index: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(INSTALLED_INDEX)).expect("index"))
            .expect("json");
    assert_eq!(index["version"], 2);
    assert_eq!(index["layers"].as_array().expect("layers").len(), 0);
    assert!(index["active_user"].is_null());
    let reopened = GuestLayerCache::new(root.path()).expect("reopen");
    assert!(reopened.active_user_layer().expect("active").is_none());
}

#[tokio::test]
async fn user_layer_activation_and_removal_are_global_and_digest_pinned() {
    let root = tempfile::tempdir().expect("root");
    assert!(user_layers::status(root.path()).await.expect("empty").is_empty());
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("user-source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    cache
        .install(
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest(USER_LAYER_BYTES),
                bytes: USER_LAYER_BYTES.len() as u64,
                nixpkgs_revision: Some(TEST_REVISION.to_owned()),
            },
            &source,
        )
        .expect("install");
    let initial = user_layers::status(root.path()).await.expect("status");
    assert_eq!(initial.len(), 1);
    assert!(initial[0].installed && !initial[0].active && initial[0].unverified);
    let active = user_layers::activate(root.path(), "tools").await.expect("activate");
    assert!(active.active && active.installed && active.unverified);
    let disk =
        user_layers::verified_disk(root.path(), TEST_REVISION).expect("disk").expect("active disk");
    assert_eq!(disk.name, "user");
    assert_eq!(disk.bytes, USER_LAYER_BYTES.len() as u64);
    fs::set_permissions(&disk.path, fs::Permissions::from_mode(0o600)).expect("writable layer");
    fs::write(&disk.path, b"tampered").expect("tamper");
    drop(disk);
    let corrupt = user_layers::status(root.path()).await.expect("corrupt status");
    assert_eq!(corrupt.len(), 1);
    assert!(corrupt[0].corrupt && !corrupt[0].installed && corrupt[0].active);
    assert!(matches!(
        user_layers::verified_disk(root.path(), TEST_REVISION),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    assert!(matches!(
        user_layers::activate(root.path(), "tools").await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    user_layers::remove(root.path(), "tools").await.expect("remove");
    assert!(user_layers::status(root.path()).await.expect("removed").is_empty());
    assert!(user_layers::verified_disk(root.path(), TEST_REVISION).expect("inactive").is_none());
}

#[tokio::test]
async fn missing_user_layer_actions_are_typed_unavailable() {
    let root = tempfile::tempdir().expect("root");
    assert!(matches!(
        user_layers::activate(root.path(), "missing").await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    assert!(matches!(
        user_layers::remove(root.path(), "missing").await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
}

#[tokio::test]
async fn named_user_layers_share_one_active_slot() {
    const NAMES: [&str; 2] = ["first", "second"];
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, USER_LAYER_BYTES).expect("source");
    for name in NAMES {
        cache
            .install(
                InstalledGuestLayer {
                    name: format!("user:{name}"),
                    sha256: digest(USER_LAYER_BYTES),
                    bytes: USER_LAYER_BYTES.len() as u64,
                    nixpkgs_revision: Some(TEST_REVISION.to_owned()),
                },
                &source,
            )
            .expect("install");
    }
    let installed = cache.installed_user().expect("installed");
    assert_eq!(installed.len(), NAMES.len());
    user_layers::activate(root.path(), NAMES[0]).await.expect("first");
    user_layers::activate(root.path(), NAMES[1]).await.expect("second");
    let statuses = user_layers::status(root.path()).await.expect("status");
    assert_eq!(statuses.len(), installed.len());
    assert_eq!(statuses.iter().filter(|status| status.active).count(), 1);
    assert_eq!(statuses.iter().find(|status| status.active).expect("active").name, NAMES[1]);
    user_layers::remove(root.path(), NAMES[0]).await.expect("remove inactive");
    let remaining = user_layers::status(root.path()).await.expect("remaining");
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].active);
    assert_eq!(remaining[0].name, NAMES[1]);
}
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
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("install");
    assert!(!cache.installed().expect("initial index").is_empty());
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
                    nixpkgs_revision: None,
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
    let pin_count = include_str!("../src/guest_image_pins.txt").lines().count();
    assert_eq!(pin_count, COMMITTED_PIN_COUNT);
    assert_eq!(pin_count, ARCHITECTURES.len() * STATUS_ARTIFACTS.len());
    let embedded = workspace_runtime::guest_layers::embedded_guest_pins();
    assert_eq!(embedded.lines().count(), pin_count);
    if option_env!("GITVANE_DEV_GUEST_REPOSITORY").is_none() {
        assert_eq!(embedded, include_str!("../src/guest_image_pins.txt"));
    }
    for architecture in ARCHITECTURES {
        for artifact in STATUS_ARTIFACTS {
            let pin = pinned_artifact(architecture, artifact).expect("published pin");
            assert!(pin.manifest_bytes() > 0);
        }
    }
    let root = tempfile::tempdir().expect("root");
    let statuses = status(root.path()).await.expect("uninstalled status");
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
    assert!(statuses.len() >= 3);
    assert_eq!(
        statuses.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        STATUS_ARTIFACTS.to_vec()
    );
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
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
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
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
    let base = statuses.iter().find(|entry| entry.name == "base").expect("base");
    assert!(!base.installed);
    let codex = statuses.iter().find(|entry| entry.name == "codex").expect("codex");
    let codex_pin = pinned_artifact(architecture, "codex").expect("codex pin");
    assert_eq!(codex.pinned_digest, codex_pin.oci_digest());
    assert!(!codex.installed);
    assert!(codex.corrupt);
    assert_eq!(codex.installed_bytes, Some(LAYER_BYTES.len() as u64));
}

#[test]
fn published_builder_pins_are_available_on_both_architectures() {
    const ARCHITECTURES: [GuestArchitecture; 2] =
        [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    assert_eq!(include_str!("../src/guest_image_pins.txt").lines().count(), COMMITTED_PIN_COUNT);
    let committed = include_str!("../src/guest_image_pins.txt");
    let committed_builders: Vec<_> =
        committed.lines().filter(|line| line.contains("/nix-builder=")).collect();
    assert_eq!(committed_builders.len(), ARCHITECTURES.len());
    for architecture in ARCHITECTURES {
        let name = match architecture {
            GuestArchitecture::X86_64 => "x86_64-linux",
            GuestArchitecture::Aarch64 => "aarch64-linux",
        };
        assert!(committed_builders.iter().any(|line| line.starts_with(&format!("{name}/"))));
    }
    let embedded = workspace_runtime::guest_layers::embedded_guest_pins();
    assert_eq!(embedded.lines().count(), ARCHITECTURES.len() * STATUS_ARTIFACTS.len());
    for architecture in ARCHITECTURES {
        let pin = pinned_artifact(architecture, "nix-builder").expect("builder pin");
        assert_eq!(pin.oci_digest().len(), 64);
        assert!(pin.manifest_bytes() > 0);
    }
}

#[test]
fn pin_parser_rejects_missing_architecture() {
    let committed = include_str!("../src/guest_image_pins.txt");
    assert_eq!(committed.lines().count(), COMMITTED_PIN_COUNT);
    let full = guest_pin_records::parse(committed, Some(guest_pin_records::RELEASE_REPOSITORY))
        .expect("committed pins");
    assert_eq!(full.repository, guest_pin_records::RELEASE_REPOSITORY);
    assert_eq!(full.records.len(), COMMITTED_PIN_COUNT);
    for record in full.records {
        assert!(guest_pin_records::ARCHITECTURES.contains(&record.architecture));
        assert!(guest_pin_records::ARTIFACTS.contains(&record.artifact));
        assert!(record.reference.starts_with(guest_pin_records::RELEASE_REPOSITORY));
        assert_eq!(record.manifest_digest.len(), 64);
        assert!(record.manifest_bytes > 0);
    }
    for architecture in ["x86_64-linux", "aarch64-linux"] {
        let partial = committed
            .lines()
            .filter(|line| line.starts_with(&format!("{architecture}/")))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(partial.lines().count(), STATUS_ARTIFACTS.len());
        assert!(guest_pin_records::parse(&partial, None).is_err());
    }
}

#[test]
fn dev_pin_parser_accepts_one_complete_architecture() {
    let fixture = include_str!("fixtures/dev_guest_image_pins.txt");
    let architectures = ["x86_64-linux", "aarch64-linux"];
    assert_eq!(fixture.lines().count(), architectures.len() * STATUS_ARTIFACTS.len());
    for architecture in architectures {
        let single = fixture
            .lines()
            .filter(|line| line.starts_with(&format!("{architecture}/")))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(single.lines().count(), STATUS_ARTIFACTS.len());
        let parsed = guest_pin_records::parse(&single, None).expect("single-architecture dev pins");
        assert_eq!(parsed.records.len(), STATUS_ARTIFACTS.len());
        assert!(parsed.records.iter().all(|record| record.architecture == architecture));
        let incomplete = single.lines().skip(1).collect::<Vec<_>>().join("\n");
        assert!(guest_pin_records::parse(&incomplete, None).is_err());
    }
    assert!(guest_pin_records::parse("", None).is_err());
}

#[cfg(not(debug_assertions))]
#[test]
fn release_build_embeds_only_committed_guest_pins() {
    let committed = include_str!("../src/guest_image_pins.txt");
    assert_eq!(committed.lines().count(), COMMITTED_PIN_COUNT);
    assert!(option_env!("GITVANE_DEV_GUEST_REPOSITORY").is_none());
    assert_eq!(workspace_runtime::guest_layers::embedded_guest_pins(), committed);
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "requires GITVANE_DEV_GUEST_IMAGE_PINS in the release test build"]
fn release_build_ignores_invalid_dev_override() {
    assert!(
        std::env::var_os("GITVANE_DEV_GUEST_IMAGE_PINS")
            .is_some_and(|path| !std::path::Path::new(&path).exists())
    );
    assert!(option_env!("GITVANE_DEV_GUEST_REPOSITORY").is_none());
    assert_eq!(
        workspace_runtime::guest_layers::embedded_guest_pins(),
        include_str!("../src/guest_image_pins.txt")
    );
}

#[cfg(debug_assertions)]
struct DevPinFetcher {
    seen: AtomicBool,
}

#[cfg(debug_assertions)]
impl GuestLayerFetch<GuestLayerStaging> for DevPinFetcher {
    fn fetch<'a>(
        &'a self,
        pin: &'a GuestArtifactPin,
        name: &'a str,
        _staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        assert_eq!(name, "base");
        assert!(pin.is_dev());
        assert_eq!(pin.registry_origin(), "https://dev.invalid");
        assert_eq!(pin.repository_path(), "gitvane-agent-guest");
        self.seen.store(true, Ordering::SeqCst);
        Box::pin(async {
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }
}

#[cfg(debug_assertions)]
#[tokio::test]
#[ignore = "requires GITVANE_DEV_GUEST_IMAGE_PINS in the debug test build"]
async fn debug_override_embeds_and_fetches_dev_pins() {
    let expected = include_str!("fixtures/dev_guest_image_pins.txt");
    assert_eq!(expected.lines().count(), COMMITTED_PIN_COUNT);
    assert_eq!(workspace_runtime::guest_layers::embedded_guest_pins(), expected);
    assert_eq!(
        option_env!("GITVANE_DEV_GUEST_REPOSITORY"),
        Some("dev.invalid/gitvane-agent-guest")
    );
    let architectures = [GuestArchitecture::X86_64, GuestArchitecture::Aarch64];
    assert_eq!(architectures.len() * STATUS_ARTIFACTS.len(), expected.lines().count());
    for architecture in architectures {
        for artifact in STATUS_ARTIFACTS {
            assert!(pinned_artifact(architecture, artifact).expect("dev pin").is_dev());
        }
    }
    let root = tempfile::tempdir().expect("root");
    let fetcher = DevPinFetcher { seen: AtomicBool::new(false) };
    assert!(matches!(
        fetch(root.path(), "base", &fetcher).await,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerUnavailable, .. })
    ));
    assert!(fetcher.seen.load(Ordering::SeqCst));
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn digest_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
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
                nixpkgs_revision: None,
            },
            &layer_source,
        )
        .expect("layer");
    (cache, pin)
}

#[test]
fn declared_layer_digest_resolves_only_from_verified_base_manifest() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (_cache, pin) = fixture_view(root.path(), architecture);
    let known = format!("sha256:{}", digest(LAYER_BYTES));
    assert_eq!(
        layer_name_for_digest_against_pin(root.path(), architecture, &pin, &known)
            .expect("declared layer"),
        "codex"
    );
    let unknown = format!("sha256:{}", digest(b"not a guest layer"));
    assert!(matches!(
        layer_name_for_digest_against_pin(root.path(), architecture, &pin, &unknown),
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })
    ));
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
        nixpkgs_revision: None,
    };
    let object = cache.install(layer, &source).expect("install");
    fs::set_permissions(&object, fs::Permissions::from_mode(0o600)).expect("writable object");
    fs::write(&object, vec![b'x'; bytes.len()]).expect("corrupt object");
    let statuses = status(root.path()).await.expect("status");
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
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
    assert_eq!(current.len(), STATUS_ARTIFACTS.len());
    assert_eq!(
        current.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        STATUS_ARTIFACTS.to_vec()
    );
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
    fs::set_permissions(&object, fs::Permissions::from_mode(0o600)).expect("writable object");
    fs::write(&object, b"corrupt layer bytes").expect("corrupt object");
    let layer_corrupt = status_against_pin(root.path(), architecture, &pin).expect("layer status");
    assert_eq!(layer_corrupt.len(), current.len());
    let codex = layer_corrupt.iter().find(|entry| entry.name == "codex").expect("codex");
    assert!(!codex.installed);
    assert!(codex.corrupt);
    assert!(layer_corrupt.iter().find(|entry| entry.name == "base").expect("base").installed);
}

#[test]
fn status_waits_for_base_view_and_index_to_agree() {
    let root = tempfile::tempdir().expect("root");
    let architecture = host_architecture().expect("architecture");
    let (cache, pin) = fixture_view(root.path(), architecture);
    let base_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.path().join(BASE_VIEW_LOCK))
        .expect("base view lock");
    rustix::fs::flock(&base_lock, rustix::fs::FlockOperation::LockExclusive)
        .expect("exclusive base view");

    let replacement = root.path().join("replacement-base");
    fs::write(&replacement, REPLACEMENT_DISK_BYTES).expect("replacement disk");
    cache
        .install(
            InstalledGuestLayer {
                name: "base".to_owned(),
                sha256: digest(REPLACEMENT_DISK_BYTES),
                bytes: REPLACEMENT_DISK_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &replacement,
        )
        .expect("replacement index");

    let (started_tx, started_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let reader_root = root.path().to_path_buf();
    let reader = std::thread::spawn(move || {
        started_tx.send(()).expect("reader start");
        result_tx
            .send(status_against_pin(&reader_root, architecture, &pin))
            .expect("reader result");
    });
    started_rx.recv_timeout(ASYNC_OPERATION_TIMEOUT).expect("reader started");
    assert!(matches!(
        result_rx.recv_timeout(STATUS_LOCK_OBSERVATION),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));

    let original = root.path().join("original-base");
    fs::write(&original, DISK_BYTES).expect("original disk");
    cache
        .install(
            InstalledGuestLayer {
                name: "base".to_owned(),
                sha256: digest(DISK_BYTES),
                bytes: DISK_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &original,
        )
        .expect("original index");
    rustix::fs::flock(&base_lock, rustix::fs::FlockOperation::Unlock).expect("release base view");
    let statuses =
        result_rx.recv_timeout(ASYNC_OPERATION_TIMEOUT).expect("status deadline").expect("status");
    reader.join().expect("status reader");
    assert_eq!(statuses.len(), STATUS_ARTIFACTS.len());
    assert!(statuses.iter().find(|entry| entry.name == "base").expect("base").installed);
    assert!(statuses.iter().find(|entry| entry.name == "codex").expect("codex").installed);
}
