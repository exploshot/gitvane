#![cfg(unix)]

#[cfg(target_os = "linux")]
use agents::microvm::linux::SidecarOwnerPolicy;
#[cfg(target_os = "linux")]
use agents::microvm::session::McpHostChannel;
use agents::{
    AgentRunFuture, AgentRunner, LeaseService, RepositoryLeaseFence, RunContext, RunHandle,
    RunnerLiveness, RunnerStopReport, SystemLeaseClock,
};
#[cfg(target_os = "linux")]
use gitvane_core::agent_run_setup::{
    RunServiceIntegrations, RunServiceIsolationProbe, initialize_run_services,
    locate_installed_bundle,
};
#[cfg(target_os = "linux")]
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmRefusal};
#[cfg(target_os = "linux")]
use shared_errors::{GuestImageProbeFailure, MicroVmStage, Result};
use shared_types::AgentCli;
#[cfg(target_os = "linux")]
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunAttempt, RunKind,
};
#[cfg(target_os = "linux")]
use shared_types::agent_tooling::{AgentRole, ModelField, RunToolGrant};
#[cfg(target_os = "linux")]
use shared_types::guest_artifact::GuestArtifactPin;
#[cfg(target_os = "linux")]
use shared_types::repository_configuration::EffectiveConfiguration;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::future::Future;
#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::pin::Pin;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(target_os = "linux")]
use store::guest_layer_cache::{
    BaseViewInstall, GuestLayerCache, GuestLayerStaging, InstalledGuestLayer,
};
use tauri::Manager;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
#[cfg(target_os = "linux")]
use workspace_runtime::agent_run_microvm::{MicroVmBundle, configured_resource_limits};
#[cfg(target_os = "linux")]
use workspace_runtime::agent_runs::RunMcpHost;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
#[cfg(target_os = "linux")]
use workspace_runtime::guest_layers::{host_architecture, status_against_pin};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const AGENT_WORKERS: usize = 1;
const RUNNER_PROGRAM: &str = "/bin/true";
const AUTHOR_TITLE: &str = "Sandbox change";
#[cfg(target_os = "linux")]
const FIXTURE_KERNEL: &[u8] = b"fixture-kernel";
#[cfg(target_os = "linux")]
const FIXTURE_ROOTFS: &[u8] = b"fixture-rootfs";
#[cfg(target_os = "linux")]
const FIXTURE_GUEST_LAYER_STATUS_COUNT: usize = 5;
#[cfg(target_os = "linux")]
const FIXTURE_SIDECAR: &[u8] = b"#!/bin/sh\nexit 0\n";
#[cfg(target_os = "linux")]
const FIXTURE_REVISION: &str = "11707dc2f618dd54ca8739b309ec4fc024de578b";
#[cfg(target_os = "linux")]
const FIXTURE_CODEX_MODEL: &str = "gpt-5";
#[cfg(target_os = "linux")]
const FIXTURE_CLAUDE_MODEL: &str = "claude-sonnet-4";
#[cfg(target_os = "linux")]
const CODEX_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000002032";
#[cfg(target_os = "linux")]
const CLAUDE_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000002033";
#[cfg(target_os = "linux")]
const FIXTURE_ACCOUNT_TIMESTAMP: i64 = 1;
#[cfg(target_os = "linux")]
const INITIAL_DETECTION_COUNT: usize = 1;
#[cfg(target_os = "linux")]
const RACE_DETECTION_COUNT: usize = 3;
#[cfg(target_os = "linux")]
const REPLACEMENT_SIDECAR_VERSION: &str = "1.0.1";
#[cfg(target_os = "linux")]
const HOST_CLI_STATUS_CHILD: &str = "GITVANE_HOST_CLI_STATUS_CHILD";
#[cfg(target_os = "linux")]
const HOST_CLI_STATUS_TEST: &str = "settings_command_uses_guest_layers_despite_available_host_clis";
#[cfg(target_os = "linux")]
const FIXTURE_CODEX_ACCESS_TOKEN: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDAsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJmaXh0dXJlLWFjY291bnQifX0.c2ln";
#[cfg(target_os = "linux")]
const FIXTURE_CODEX_CREDENTIAL_FILE: &str = "auth.json";

#[cfg(target_os = "linux")]
fn fixture_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(target_os = "linux")]
fn stage_fixture_file(staging: &GuestLayerStaging, name: &str, bytes: &[u8]) {
    let (mut file, offset) = staging.open_partial(name, bytes.len() as u64).expect("partial");
    assert_eq!(offset, 0);
    file.write_all(bytes).expect("fixture bytes");
    file.sync_all().expect("fixture sync");
    drop(file);
    assert!(
        staging
            .complete_partial(name, &fixture_digest(bytes), bytes.len() as u64)
            .expect("complete fixture")
    );
}

#[cfg(target_os = "linux")]
fn fixture_manifest_bytes() -> Vec<u8> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    serde_json::to_vec(&serde_json::json!({
        "arch": arch,
        "nixpkgsRevision": FIXTURE_REVISION,
        "kernelSha256": fixture_digest(FIXTURE_KERNEL),
        "kernelBytes": FIXTURE_KERNEL.len(),
        "rootfsSha256": fixture_digest(FIXTURE_ROOTFS),
        "rootfsUncompressedBytes": FIXTURE_ROOTFS.len(),
        "rootfsShippedBytes": FIXTURE_ROOTFS.len(),
        "format": "squashfs",
        "layers": [
            {"name":"codex","version":"1","sha256":fixture_digest(FIXTURE_ROOTFS),"uncompressedBytes":FIXTURE_ROOTFS.len(),"shippedBytes":FIXTURE_ROOTFS.len(),"mountPoint":"/run/gitvane/layers/codex","device":"/dev/vdc","format":"squashfs"},
            {"name":"claude-code","version":"1","sha256":fixture_digest(FIXTURE_ROOTFS),"uncompressedBytes":FIXTURE_ROOTFS.len(),"shippedBytes":FIXTURE_ROOTFS.len(),"mountPoint":"/run/gitvane/layers/claude-code","device":"/dev/vdd","format":"squashfs"},
            {"name":"rust-toolchain","version":"1","sha256":fixture_digest(FIXTURE_ROOTFS),"uncompressedBytes":FIXTURE_ROOTFS.len(),"shippedBytes":FIXTURE_ROOTFS.len(),"mountPoint":"/run/gitvane/layers/rust-toolchain","device":"/dev/vde","format":"squashfs"}
        ]
    }))
    .expect("manifest")
}

#[cfg(target_os = "linux")]
fn install_bundle_fixture(resources: &Path, app_data: &Path, install_cli_layer: bool) -> String {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };
    let manifest = fixture_manifest_bytes();
    let digest = fixture_digest(&manifest);
    let cache = GuestLayerCache::new(app_data).expect("cache");
    let staging = cache.staging(&digest).expect("staging");
    stage_fixture_file(&staging, "kernel", FIXTURE_KERNEL);
    stage_fixture_file(&staging, "rootfs.squashfs", FIXTURE_ROOTFS);
    stage_fixture_file(&staging, "manifest.json", &manifest);
    cache
        .install_base_view(BaseViewInstall {
            data_dir: app_data,
            staged: staging.path(),
            manifest_digest: &digest,
            manifest_bytes: manifest.len() as u64,
            kernel_digest: &fixture_digest(FIXTURE_KERNEL),
            kernel_bytes: FIXTURE_KERNEL.len() as u64,
            disk_digest: &fixture_digest(FIXTURE_ROOTFS),
            disk_bytes: FIXTURE_ROOTFS.len() as u64,
        })
        .expect("installed base");
    drop(staging);
    cache.clear_staging(&digest).expect("clear staging");
    if install_cli_layer {
        let cli_layer = app_data.join("codex-layer.squashfs");
        fs::write(&cli_layer, FIXTURE_ROOTFS).expect("cli layer");
        cache
            .install(
                InstalledGuestLayer {
                    name: "codex".to_owned(),
                    sha256: fixture_digest(FIXTURE_ROOTFS),
                    bytes: FIXTURE_ROOTFS.len() as u64,
                    nixpkgs_revision: None,
                },
                &cli_layer,
            )
            .expect("installed cli layer");
    }
    let sidecars = resources.join("sidecars");
    fs::create_dir_all(&sidecars).expect("sidecars");
    for name in ["cloud-hypervisor", "virtiofsd"] {
        let executable = sidecars.join(name);
        if executable.exists() {
            assert_eq!(fs::read(&executable).expect("sidecar executable"), FIXTURE_SIDECAR);
        } else {
            fs::write(&executable, FIXTURE_SIDECAR).expect("sidecar executable");
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o555))
                .expect("sidecar permissions");
        }
    }
    let sidecar_manifest = serde_json::json!({
        "schemaVersion": 1,
        "arch": arch,
        "binaries": [
            {"name":"cloud-hypervisor","version":"1.0.0","byteLength":FIXTURE_SIDECAR.len(),"sha256":fixture_digest(FIXTURE_SIDECAR)},
            {"name":"virtiofsd","version":"1.0.0","byteLength":FIXTURE_SIDECAR.len(),"sha256":fixture_digest(FIXTURE_SIDECAR)}
        ]
    });
    fs::write(
        sidecars.join("manifest.json"),
        serde_json::to_vec(&sidecar_manifest).expect("sidecar manifest"),
    )
    .expect("sidecar manifest file");
    digest
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum FixtureBundle {
    Installed,
    BaseOnly,
    Missing,
    InstallLater,
    RunnerFailure,
    CorruptDuringRedetection,
}

#[cfg(target_os = "linux")]
enum FixtureResources {
    Present,
    Missing,
    Failure(Error),
}

#[cfg(target_os = "linux")]
struct FixtureIsolationProbe {
    digest: String,
    virtualization: Option<MicroVmRefusal>,
    bundle: FixtureBundle,
    detections: Arc<AtomicUsize>,
}

#[cfg(target_os = "linux")]
impl RunServiceIsolationProbe for FixtureIsolationProbe {
    fn virtualization_available(&self) -> Result<()> {
        match self.virtualization {
            Some(reason) => Err(Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason }),
            None => Ok(()),
        }
    }

    fn locate_bundle(&self, resources: &Path, app_data: &Path) -> Result<Option<MicroVmBundle>> {
        let detection = self.detections.fetch_add(1, Ordering::Relaxed);
        match self.bundle {
            FixtureBundle::Installed
            | FixtureBundle::BaseOnly
            | FixtureBundle::InstallLater
            | FixtureBundle::CorruptDuringRedetection => {
                if matches!(self.bundle, FixtureBundle::InstallLater)
                    && !app_data.join("guest-image/manifest.json").exists()
                {
                    return Ok(None);
                }
                let owner = fs::metadata(resources.join("sidecars/virtiofsd"))
                    .expect("sidecar metadata")
                    .uid();
                let located = MicroVmBundle::locate_with_trusted_sidecar_owner_for_test(
                    resources,
                    app_data,
                    configured_resource_limits()?,
                    &self.digest,
                    SidecarOwnerPolicy::trusted_fixture_owner(owner),
                );
                if matches!(self.bundle, FixtureBundle::CorruptDuringRedetection)
                    && detection == INITIAL_DETECTION_COUNT
                    && located.is_ok()
                {
                    let rootfs = app_data.join("guest-image/rootfs.squashfs");
                    let replacement = app_data.join("guest-image/corrupt-rootfs.squashfs");
                    fs::write(&replacement, FIXTURE_KERNEL).expect("corrupt replacement");
                    fs::set_permissions(
                        &replacement,
                        fs::metadata(&rootfs).expect("rootfs metadata").permissions(),
                    )
                    .expect("replacement permissions");
                    fs::rename(replacement, rootfs).expect("replace rootfs");
                }
                located.map(Some)
            }
            FixtureBundle::Missing => locate_installed_bundle(resources, app_data),
            FixtureBundle::RunnerFailure => {
                Err(Error::Ipc { detail: "fixture runner unavailable".to_owned() })
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct FixtureMcpHost;

#[cfg(target_os = "linux")]
impl RunMcpHost for FixtureMcpHost {
    fn register<'a>(
        &'a self,
        _grant: RunToolGrant,
        _role: AgentRole,
        _repository_identity: String,
        _effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn serve<'a>(
        &'a self,
        _channel: McpHostChannel,
        _grant: RunToolGrant,
        _effective: EffectiveConfiguration,
        _relay_exited: Arc<shared_types::agent_runtime::RelayExitSignal>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[cfg(target_os = "linux")]
struct InitializedFixture {
    _scratch: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    services: Arc<RunServices>,
    resources: PathBuf,
    app_data: PathBuf,
    scope: Arc<RepositoryScope>,
    detections: Arc<AtomicUsize>,
}

#[cfg(target_os = "linux")]
fn initialized_fixture(
    bundle: FixtureBundle,
    virtualization: Option<MicroVmRefusal>,
    install_accounts: bool,
) -> InitializedFixture {
    initialized_fixture_with_resource_resolution(
        bundle,
        virtualization,
        install_accounts,
        FixtureResources::Present,
        true,
    )
}

#[cfg(target_os = "linux")]
fn initialized_fixture_with_resource_resolution(
    bundle: FixtureBundle,
    virtualization: Option<MicroVmRefusal>,
    install_accounts: bool,
    resource_resolution: FixtureResources,
    install_model: bool,
) -> InitializedFixture {
    let scratch = tempfile::tempdir().expect("scratch");
    let resources = scratch.path().join("resources");
    let app_data = scratch.path().join("app-data");
    fs::create_dir_all(&resources).expect("resources");
    fs::create_dir_all(&app_data).expect("app data");
    let digest = if matches!(bundle, FixtureBundle::Missing) {
        String::new()
    } else if matches!(bundle, FixtureBundle::InstallLater) {
        fixture_digest(&fixture_manifest_bytes())
    } else {
        install_bundle_fixture(&resources, &app_data, !matches!(bundle, FixtureBundle::BaseOnly))
    };
    let store = Arc::new(store::open_app_sql_store(&app_data).expect("store"));
    if install_model {
        let mut settings = workspace_runtime::operational_settings::app_settings(store.as_ref())
            .expect("settings");
        settings.agents.codex_model =
            Some(ModelField::new(FIXTURE_CODEX_MODEL.to_owned()).expect("model"));
        workspace_runtime::operational_settings::save_app_settings(store.as_ref(), &settings)
            .expect("save settings");
    }
    if install_accounts {
        for (id, tool) in [
            (CODEX_ACCOUNT_ID, AccountToolKind::Codex),
            (CLAUDE_ACCOUNT_ID, AccountToolKind::ClaudeCode),
        ] {
            let profile = AccountProfile {
                id: AccountId::try_from(id.to_owned()).expect("account ID"),
                tool,
                label: id.to_owned(),
                credential: AccountCredentialReference::SubscriptionProfile,
                enabled: true,
                concurrency_cap: AGENT_WORKERS,
                created_at_unix_seconds: FIXTURE_ACCOUNT_TIMESTAMP,
                updated_at_unix_seconds: FIXTURE_ACCOUNT_TIMESTAMP,
            };
            let directory = gitvane_core::model_providers::model_provider_profile_root(&app_data)
                .join(profile.directory_name());
            fs::create_dir_all(&directory).expect("account directory");
            if tool == AccountToolKind::Codex {
                fs::write(
                    directory.join(FIXTURE_CODEX_CREDENTIAL_FILE),
                    serde_json::to_vec(&serde_json::json!({
                        "auth_mode": "chatgpt",
                        "tokens": {
                            "access_token": FIXTURE_CODEX_ACCESS_TOKEN,
                            "refresh_token": "fixture-refresh",
                            "account_id": "fixture-account"
                        }
                    }))
                    .expect("credential"),
                )
                .expect("codex credential");
            }
            let (_, revision) =
                store.load_configured_account_registry_revision().expect("registry");
            store
                .mutate_configured_account_registry(
                    revision,
                    store::AccountRegistryMutation::Add(profile),
                )
                .expect("account");
        }
    }
    let resource_dir = match resource_resolution {
        FixtureResources::Present => Ok(Some(resources.clone())),
        FixtureResources::Missing => Ok(None),
        FixtureResources::Failure(error) => Err(error),
    };
    let scope = Arc::new(RepositoryScope::default());
    let detections = Arc::new(AtomicUsize::new(0));
    let (services, _) = initialize_run_services(
        Arc::clone(&store),
        &app_data,
        resource_dir,
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("leases")),
        RunServiceIntegrations {
            mcp_host: Arc::new(FixtureMcpHost),
            bus: None,
            isolation_probe: Some(Arc::new(FixtureIsolationProbe {
                digest,
                virtualization,
                bundle,
                detections: Arc::clone(&detections),
            })),
        },
    )
    .expect("run services");
    InitializedFixture {
        _scratch: scratch,
        store,
        services,
        resources,
        app_data,
        scope,
        detections,
    }
}

#[cfg(target_os = "linux")]
async fn installed_resource_status(
    bundle: FixtureBundle,
    virtualization: Option<MicroVmRefusal>,
) -> shared_types::AgentSettingsStatus {
    let fixture = initialized_fixture(bundle, virtualization, false);
    let app = tauri::test::mock_app();
    assert!(app.manage(fixture.services));
    ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
        .await
        .expect("agent settings status")
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn installed_guest_image_after_startup_admits_a_run() {
    let fixture = initialized_fixture(FixtureBundle::InstallLater, None, true);
    fixture.services.reconcile().await.expect("reconcile");
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("missing image"),
        Some(MicroVmRefusal::MissingGuestImage)
    );
    install_bundle_fixture(&fixture.resources, &fixture.app_data, true);
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("installed image"),
        None
    );
    let repository_path = fixture._scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let repository_path = repository_path.canonicalize().expect("canonical repository");
    fixture
        .scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository_path).expect("repository identity"),
            &repository_path,
            GrantSource::UserDialog,
        )
        .expect("grant");
    let run_id = AgentRunId::generate().expect("run ID");
    let request = AgentRunRequest::new(
        run_id,
        repository_path.to_str().expect("repository path").to_owned(),
        RunKind::LocalTask,
        "NGG-2075".to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new("Run fixture task".to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("input"),
    )
    .expect("request");
    let submission = fixture.services.admit_queued_for_test(request).await.expect("admitted run");
    assert_eq!(submission.run_id, run_id);
    assert_ne!(submission.state, shared_types::agent_runtime::RunState::Failed);
    let admitted = fixture.store.get_agent_run(run_id).await.expect("admitted run");
    assert_eq!(admitted.run.required_isolation, IsolationClass::MicroVm);
    assert_eq!(admitted.run.run_id, submission.run_id);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn invalid_guest_image_after_startup_keeps_typed_refusal() {
    let fixture = initialized_fixture(FixtureBundle::InstallLater, None, true);
    install_bundle_fixture(&fixture.resources, &fixture.app_data, true);
    let invalid = fixture.app_data.join("guest-image/invalid-manifest.json");
    fs::write(&invalid, b"invalid manifest").expect("invalid manifest");
    fs::rename(invalid, fixture.app_data.join("guest-image/manifest.json"))
        .expect("replace manifest");
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("invalid image"),
        Some(MicroVmRefusal::InvalidGuestDigest)
    );
    assert!(matches!(
        fixture.services.select_runner(IsolationClass::MicroVm),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable {
                required,
                micro_vm_refusal: Some(MicroVmRefusal::InvalidGuestDigest),
            },
        }) if required == "MicroVm"
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn valid_guest_image_replacement_remains_available_and_restores_after_corruption() {
    let fixture = initialized_fixture(FixtureBundle::InstallLater, None, true);
    install_bundle_fixture(&fixture.resources, &fixture.app_data, true);
    let first = fixture.services.select_runner(IsolationClass::MicroVm).expect("first runner");
    let sidecar_owner =
        fs::metadata(fixture.resources.join("sidecars/virtiofsd")).expect("sidecar metadata").uid();
    let preview = MicroVmBundle::locate_with_trusted_sidecar_owner_for_test(
        &fixture.resources,
        &fixture.app_data,
        configured_resource_limits().expect("resource limits"),
        &fixture_digest(&fixture_manifest_bytes()),
        SidecarOwnerPolicy::trusted_fixture_owner(sidecar_owner),
    )
    .expect("preview bundle")
    .replaceable_preview_launcher();
    let manifest = fixture.app_data.join("guest-image/manifest.json");
    let manifest_bytes = fs::read(&manifest).expect("manifest");
    let rootfs = fixture.app_data.join("guest-image/rootfs.squashfs");
    let permissions = fs::metadata(&rootfs).expect("rootfs metadata").permissions();
    let replacement = fixture.app_data.join("guest-image/replacement-rootfs.squashfs");
    install_bundle_fixture(&fixture.resources, &fixture.app_data, true);
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("valid status"),
        None
    );
    let retained = fixture.services.select_runner(IsolationClass::MicroVm).expect("valid runner");
    assert!(!Arc::ptr_eq(&first, &retained));
    let sidecar_manifest = fixture.resources.join("sidecars/manifest.json");
    let mut sidecar: serde_json::Value =
        serde_json::from_slice(&fs::read(&sidecar_manifest).expect("sidecar manifest"))
            .expect("sidecar document");
    sidecar["binaries"][0]["version"] = serde_json::json!(REPLACEMENT_SIDECAR_VERSION);
    let next_sidecar_manifest = fixture.resources.join("sidecars/replacement-manifest.json");
    fs::write(&next_sidecar_manifest, serde_json::to_vec(&sidecar).expect("sidecar bytes"))
        .expect("replacement sidecar manifest");
    fs::set_permissions(
        &next_sidecar_manifest,
        fs::metadata(&sidecar_manifest).expect("sidecar metadata").permissions(),
    )
    .expect("sidecar permissions");
    fs::rename(next_sidecar_manifest, sidecar_manifest).expect("replace sidecar manifest");
    let sidecar_runner = fixture
        .services
        .select_runner(IsolationClass::MicroVm)
        .expect("replacement sidecar runner");
    assert!(!Arc::ptr_eq(&retained, &sidecar_runner));
    fs::write(&replacement, FIXTURE_KERNEL).expect("corrupt replacement");
    fs::set_permissions(&replacement, permissions).expect("replacement permissions");
    fs::rename(&replacement, &rootfs).expect("replace rootfs");
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("corrupt status"),
        Some(MicroVmRefusal::InvalidGuestDigest)
    );
    assert!(matches!(
        fixture.services.select_runner(IsolationClass::MicroVm),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable {
                required,
                micro_vm_refusal: Some(MicroVmRefusal::InvalidGuestDigest),
            },
        }) if required == "MicroVm"
    ));
    install_bundle_fixture(&fixture.resources, &fixture.app_data, true);
    assert_eq!(fs::read(&manifest).expect("unchanged manifest"), manifest_bytes);
    let second = fixture.services.select_runner(IsolationClass::MicroVm).expect("new runner");
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("restored status"),
        None
    );
    drop(preview);
}

#[cfg(target_os = "linux")]
#[test]
fn image_replaced_during_redetection_keeps_typed_refusal() {
    let fixture = initialized_fixture(FixtureBundle::CorruptDuringRedetection, None, true);
    assert_eq!(fixture.detections.load(Ordering::Relaxed), INITIAL_DETECTION_COUNT);
    let manifest = fixture.app_data.join("guest-image/manifest.json");
    let replacement = fixture.app_data.join("guest-image/replacement-manifest.json");
    fs::write(&replacement, fs::read(&manifest).expect("manifest")).expect("replacement manifest");
    fs::rename(replacement, manifest).expect("replace manifest");
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("image status"),
        Some(MicroVmRefusal::InvalidGuestDigest)
    );
    assert_eq!(fixture.detections.load(Ordering::Relaxed), RACE_DETECTION_COUNT);
    assert!(matches!(
        fixture.services.select_runner(IsolationClass::MicroVm),
        Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable {
                required,
                micro_vm_refusal: Some(MicroVmRefusal::InvalidGuestDigest),
            },
        }) if required == "MicroVm"
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn unchanged_guest_image_status_does_not_relocate_bundle() {
    let fixture = initialized_fixture(FixtureBundle::Installed, None, true);
    let initial = fixture.detections.load(Ordering::Relaxed);
    assert!(initial > 0);
    for _ in 0..2 {
        assert_eq!(
            fixture.services.micro_vm_refusal_for(RunKind::LocalTask, None).expect("status"),
            None
        );
    }
    assert_eq!(fixture.detections.load(Ordering::Relaxed), initial);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn queued_sandbox_run_keeps_its_runner_after_micro_vm_attachment() {
    let mut fixture = initialized_fixture(FixtureBundle::InstallLater, None, true);
    let services = Arc::try_unwrap(fixture.services).ok().expect("owned services");
    fixture.services = Arc::new(
        services.with_runner_for_test(Arc::new(IsolatedRunner(IsolationClass::OsSandbox))),
    );
    fixture.services.reconcile().await.expect("reconcile");
    let sandbox = fixture.services.select_runner(IsolationClass::OsSandbox).expect("sandbox");
    let repository_path = fixture._scratch.path().join("sandbox-repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let repository_path = repository_path.canonicalize().expect("canonical repository");
    fixture
        .scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository_path).expect("repository identity"),
            &repository_path,
            GrantSource::UserDialog,
        )
        .expect("grant");
    let metadata =
        git_engine::repository_metadata(repository_path.to_str().expect("repository path"))
            .expect("repository metadata");
    workspace_runtime::repository_settings::execute(
        fixture.store.as_ref(),
        metadata.common(),
        shared_types::repository_settings::RepositorySettingsOperation::SetOsSandboxAgentsEnabled(
            true,
        ),
    )
    .expect("sandbox opt in");
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        repository_path.to_str().expect("repository path").to_owned(),
        RunKind::Author,
        "NGG-2075".to_owned(),
        IsolationClass::OsSandbox,
        AgentRunInput::new(
            BoundedText::new("Run sandbox task".to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("input"),
    )
    .expect("request");
    let queued = fixture.services.admit_queued_for_test(request).await.expect("queued run");
    assert_eq!(queued.state, shared_types::agent_runtime::RunState::Queued);
    install_bundle_fixture(&fixture.resources, &fixture.app_data, true);
    fixture.services.select_runner(IsolationClass::MicroVm).expect("microVM");
    let retained = fixture.services.select_runner(IsolationClass::OsSandbox).expect("sandbox");
    assert!(Arc::ptr_eq(&sandbox, &retained));
    assert_eq!(
        fixture.store.get_agent_run(queued.run_id).await.expect("queued record").run.state,
        shared_types::agent_runtime::RunState::Queued
    );
}

struct IsolatedRunner(IsolationClass);

impl AgentRunner for IsolatedRunner {
    fn isolation(&self) -> IsolationClass {
        self.0
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let isolation = self.0;
        Box::pin(async move {
            assert_eq!(context.required_isolation, isolation);
            Err(Error::AgentRun {
                reason: AgentRunError::RunnerLost { run_id: context.run_id.to_hex() },
            })
        })
    }

    fn inspect(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        Box::pin(async { Ok(RunnerLiveness::Unknown) })
    }

    fn stop(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        Box::pin(async { Err(Error::AgentRun { reason: AgentRunError::Persistence }) })
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

#[tokio::test]
async fn author_command_resolves_os_sandbox_from_run_services() {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let repository_path = scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    let base = repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
        .expect("base commit");
    let repository_path = repository_path.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository_path).expect("repository identity"),
            &repository_path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("SQL store"));
    let metadata =
        git_engine::repository_metadata(repository_path.to_str().expect("repository path"))
            .expect("repository metadata");
    workspace_runtime::repository_settings::execute(
        store.as_ref(),
        metadata.common(),
        shared_types::repository_settings::RepositorySettingsOperation::SetOsSandboxAgentsEnabled(
            true,
        ),
    )
    .expect("enable OS sandbox");
    let mut launch = RunLaunchConfig::default();
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(RUNNER_PROGRAM),
            Vec::new(),
            Vec::new(),
        )
        .expect("launch profile");
    let leases = Arc::new(
        LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("lease service"),
    );
    let services = Arc::new(
        RunServices::new(
            scope,
            Arc::clone(&store),
            GitScheduler::new(Default::default()).expect("scheduler"),
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("run services")
        .with_runner_for_test(Arc::new(IsolatedRunner(IsolationClass::OsSandbox))),
    );
    services.reconcile().await.expect("startup reconciliation");
    let app = tauri::test::mock_app();
    assert!(app.manage(services));
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        repository_path.to_str().expect("repository path").to_owned(),
        RunKind::Author,
        format!("author:{base}:{AUTHOR_TITLE}"),
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new("Implement the fixture change".to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("run input"),
    )
    .expect("author request");
    let run_id = request.run_id;
    let _submitted =
        ngg::agent_run_commands::start_agent_run(request, app.state::<Arc<RunServices>>()).await;
    let stored = store.get_agent_run(run_id).await.expect("stored author run");
    assert_eq!(stored.run.required_isolation, IsolationClass::OsSandbox);
    let status =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("agent settings status");
    assert_eq!(status.effective_backend, Some(IsolationClass::OsSandbox));
}

#[tokio::test]
async fn agent_settings_status_reports_unavailable_run_isolation() {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("SQL store"));
    let services = Arc::new(
        RunServices::new(
            Arc::new(RepositoryScope::default()),
            store,
            GitScheduler::new(Default::default()).expect("scheduler"),
            Arc::new(
                LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock))
                    .expect("lease service"),
            ),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .expect("run services"),
    );
    let app = tauri::test::mock_app();
    assert!(app.manage(services));
    let status =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("agent settings status");
    assert_eq!(status.effective_backend, None);
    assert!(status.fallback_reason.is_some());
}

#[test]
fn local_task_launch_override_ipc_set_and_clear_updates_live_services() {
    let scratch = tempfile::tempdir().expect("scratch directory");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("SQL store"));
    let services = Arc::new(
        RunServices::new(
            Arc::new(RepositoryScope::default()),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).expect("scheduler"),
            Arc::new(
                LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock))
                    .expect("lease service"),
            ),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .expect("run services"),
    );
    services.attach_micro_vm_runner_for_test(Arc::new(IsolatedRunner(IsolationClass::MicroVm)));
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&services)));
    let profile = store::LocalTaskLaunchOverride {
        program: PathBuf::from(RUNNER_PROGRAM),
        arguments: Vec::new(),
        environment_allowlist: Vec::new(),
        guest_program: Some("codex".to_owned()),
        guest_arguments: vec!["--review".to_owned()],
        guest_environment_names: Vec::new(),
    };
    let profile_json = serde_json::to_string(&profile).expect("profile JSON");
    ngg::agent_run_commands::set_local_task_launch_override(
        Some(profile_json),
        app.state::<Arc<RunServices>>(),
    )
    .expect("set override");
    assert!(store::load_local_task_launch_override(&store).expect("saved override").is_some());
    assert_eq!(
        services
            .resolved_guest_run_launch(AgentCli::Codex)
            .expect("configured launch")
            .profile
            .arguments,
        vec!["--review"]
    );
    ngg::agent_run_commands::set_local_task_launch_override(None, app.state::<Arc<RunServices>>())
        .expect("clear override");
    assert!(store::load_local_task_launch_override(&store).expect("cleared override").is_none());
    assert!(
        services
            .resolved_guest_run_launch(AgentCli::Codex)
            .expect("default launch")
            .profile
            .arguments
            .is_empty()
    );
}

async fn agent_settings_status_with(
    launch: RunLaunchConfig,
    isolation: IsolationClass,
    refusal: Option<MicroVmRefusal>,
) -> shared_types::AgentSettingsStatus {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let mut services = RunServices::new(
        Arc::new(RepositoryScope::default()),
        store,
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("leases")),
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("services")
    .with_runner_for_test(Arc::new(IsolatedRunner(isolation)));
    services.set_micro_vm_refusal(refusal);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::new(services)));
    ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
        .await
        .expect("agent settings status")
}

fn configured_status_launch() -> RunLaunchConfig {
    let mut launch = RunLaunchConfig::default();
    launch
        .insert(
            workspace_runtime::agent_run_launch::LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(RUNNER_PROGRAM),
            Vec::new(),
            Vec::new(),
        )
        .expect("status launch profile");
    launch
}

#[tokio::test]
async fn agent_settings_reports_each_missing_micro_vm_precondition() {
    let cases = [
        MicroVmRefusal::RunnerUnavailable,
        MicroVmRefusal::GuestLayerUnavailable,
        MicroVmRefusal::MissingGuestImage,
        MicroVmRefusal::MissingKvm,
        MicroVmRefusal::MissingEntitlement,
    ];
    let population = cases.len();
    assert!(population > 0);
    for reason in cases {
        let status = agent_settings_status_with(
            configured_status_launch(),
            IsolationClass::OsSandbox,
            Some(reason),
        )
        .await;
        assert_eq!(status.effective_backend, Some(IsolationClass::OsSandbox));
        assert_eq!(status.fallback_reason, Some(reason));
    }
    let status =
        agent_settings_status_with(RunLaunchConfig::default(), IsolationClass::MicroVm, None).await;
    assert_eq!(status.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(status.fallback_reason, None);
    assert_eq!(status.codex_installed, None);
    assert_eq!(status.claude_code_installed, None);
}

#[tokio::test]
async fn agent_settings_refuses_guest_override_for_another_cli() {
    let mut launch = RunLaunchConfig::default();
    launch
        .insert(
            workspace_runtime::agent_run_launch::LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(RUNNER_PROGRAM),
            Vec::new(),
            Vec::new(),
        )
        .expect("host profile");
    launch
        .insert_guest(
            workspace_runtime::agent_run_launch::LOCAL_TASK_PROFILE.to_owned(),
            "claude".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("guest override");
    let status = agent_settings_status_with(launch, IsolationClass::MicroVm, None).await;
    assert_eq!(status.effective_backend, None);
    assert_eq!(status.fallback_reason, Some(MicroVmRefusal::InvalidGuestProtocol));
}

#[tokio::test]
async fn agent_settings_checks_local_task_cli_when_feature_cli_differs() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let mut settings =
        workspace_runtime::operational_settings::app_settings(store.as_ref()).expect("settings");
    settings.agents.feature_cli = AgentCli::Codex;
    settings.agents.reviewer_cli = AgentCli::ClaudeCode;
    workspace_runtime::operational_settings::save_app_settings(store.as_ref(), &settings)
        .expect("save settings");
    let mut launch = configured_status_launch();
    launch
        .insert_guest(LOCAL_TASK_PROFILE.to_owned(), "codex".to_owned(), Vec::new(), Vec::new())
        .expect("guest profile");
    let services = Arc::new(
        RunServices::new(
            Arc::new(RepositoryScope::default()),
            store,
            GitScheduler::new(Default::default()).expect("scheduler"),
            Arc::new(LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock)).expect("leases")),
            DEFAULT_RUN_CAPACITY,
            launch,
        )
        .expect("services")
        .with_runner_for_test(Arc::new(IsolatedRunner(IsolationClass::MicroVm))),
    );
    assert_eq!(
        services.isolation_status_for(RunKind::Author, None).expect("feature status"),
        (Some(IsolationClass::MicroVm), None)
    );
    assert_eq!(
        services.isolation_status_for(RunKind::LocalTask, None).expect("plan status"),
        (None, Some(MicroVmRefusal::InvalidGuestProtocol))
    );
    let app = tauri::test::mock_app();
    assert!(app.manage(services));
    let status =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("settings status");
    assert_eq!(status.effective_backend, None);
    assert_eq!(status.fallback_reason, Some(MicroVmRefusal::InvalidGuestProtocol));
}

#[tokio::test]
async fn agent_settings_keeps_backend_and_refusal_from_one_observation() {
    let launch = configured_status_launch();
    let status = agent_settings_status_with(
        launch,
        IsolationClass::MicroVm,
        Some(MicroVmRefusal::RunnerUnavailable),
    )
    .await;
    assert_eq!(status.effective_backend, None);
    assert_eq!(status.fallback_reason, Some(MicroVmRefusal::RunnerUnavailable));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn startup_reports_installed_micro_vm_and_each_missing_precondition() {
    let cases = [
        (FixtureBundle::Installed, None, None),
        (FixtureBundle::BaseOnly, None, None),
        (FixtureBundle::RunnerFailure, None, Some(MicroVmRefusal::RunnerUnavailable)),
        (FixtureBundle::Missing, None, Some(MicroVmRefusal::MissingGuestImage)),
        (
            FixtureBundle::Installed,
            Some(MicroVmRefusal::MissingKvm),
            Some(MicroVmRefusal::MissingKvm),
        ),
        (
            FixtureBundle::Installed,
            Some(MicroVmRefusal::MissingEntitlement),
            Some(MicroVmRefusal::MissingEntitlement),
        ),
    ];
    let population = cases.len();
    assert!(population > 0);
    for (bundle, virtualization, expected_reason) in cases {
        let status = installed_resource_status(bundle, virtualization).await;
        assert_eq!(status.fallback_reason, expected_reason);
        let expected_backend = expected_reason.is_none().then_some(IsolationClass::MicroVm);
        assert_eq!(status.effective_backend, expected_backend);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn installed_guest_cli_fixture_resolves_with_test_pin() {
    let fixture = initialized_fixture(FixtureBundle::Installed, None, false);
    let manifest =
        fs::read(fixture.app_data.join("guest-image/manifest.json")).expect("installed manifest");
    let reference =
        format!("ghcr.io/exploshot/gitvane-agent-guest@sha256:{}", fixture_digest(FIXTURE_ROOTFS));
    let pin = GuestArtifactPin::new(&reference, &fixture_digest(&manifest), manifest.len() as u64)
        .expect("fixture pin");
    let architecture = host_architecture().expect("host architecture");
    let guest_root = fixture.services.guest_layer_root().expect("guest root");
    assert_eq!(guest_root, fixture.app_data.as_path());
    let available =
        gitvane_core::model_providers::tool_availabilities_for_backend_with_guest_status(
            Some(IsolationClass::MicroVm),
            Some(guest_root),
            |root| async move {
                let statuses = status_against_pin(&root, architecture, &pin)?;
                assert_eq!(statuses.len(), FIXTURE_GUEST_LAYER_STATUS_COUNT);
                Ok(statuses)
            },
        )
        .await
        .expect("installed guest CLI status");
    assert_eq!(available, (Some(true), Some(false)));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn settings_command_uses_guest_layers_despite_available_host_clis() {
    if let Some(marker) = std::env::var_os(HOST_CLI_STATUS_CHILD) {
        assert_eq!(
            gitvane_core::model_providers::tool_availability_for_settings(AccountToolKind::Codex)
                .expect("host Codex availability"),
            Some(true)
        );
        assert_eq!(
            gitvane_core::model_providers::tool_availability_for_settings(
                AccountToolKind::ClaudeCode
            )
            .expect("host Claude availability"),
            Some(true)
        );
        let fixture = initialized_fixture(FixtureBundle::BaseOnly, None, false);
        let app = tauri::test::mock_app();
        assert!(app.manage(fixture.services));
        let status =
            ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
                .await
                .expect("settings command");
        assert_eq!(status.effective_backend, Some(IsolationClass::MicroVm));
        assert_eq!(status.fallback_reason, None);
        assert_eq!(status.codex_installed, Some(false));
        assert_eq!(status.claude_code_installed, Some(false));
        fs::write(PathBuf::from(marker), b"verified").expect("child completion marker");
        return;
    }

    let root = tempfile::tempdir().expect("host CLI fixture");
    let bin = root.path().join("bin");
    fs::create_dir(&bin).expect("host CLI directory");
    for name in ["codex", "claude"] {
        let executable = bin.join(name);
        fs::write(&executable, FIXTURE_SIDECAR).expect("host CLI executable");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("host CLI permissions");
    }
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").expect("parent PATH")));
    let path = std::env::join_paths(paths).expect("child PATH");
    let marker = root.path().join("child-completed");
    let test_name = match module_path!().split_once("::") {
        Some((_, module)) => format!("{module}::{HOST_CLI_STATUS_TEST}"),
        None => HOST_CLI_STATUS_TEST.to_owned(),
    };
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", test_name.as_str()])
        .env(HOST_CLI_STATUS_CHILD, &marker)
        .env("PATH", path)
        .output()
        .expect("child status test");
    assert!(
        output.status.success(),
        "child stdout: {}\nchild stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(marker.exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn startup_reports_micro_vm_without_model_or_host_cli() {
    let fixture = initialized_fixture_with_resource_resolution(
        FixtureBundle::Installed,
        None,
        false,
        FixtureResources::Present,
        false,
    );
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&fixture.services)));
    let mut settings =
        workspace_runtime::operational_settings::app_settings(fixture.store.as_ref())
            .expect("default settings");
    assert_eq!(settings.agents.codex_model, None);
    let fresh_profile =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("fresh profile status");
    assert_eq!(fresh_profile.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(fresh_profile.fallback_reason, None);
    assert_eq!(fresh_profile.codex_installed, Some(false));
    assert_eq!(fresh_profile.claude_code_installed, Some(false));
    assert!(matches!(
        fixture.services.effective_isolation_for(RunKind::Author, None),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::MissingModel,
        })
    ));

    settings.agents.codex_model =
        Some(ModelField::new(FIXTURE_CODEX_MODEL.to_owned()).expect("codex model"));
    workspace_runtime::operational_settings::save_app_settings(fixture.store.as_ref(), &settings)
        .expect("save codex settings");
    let selected_model =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("selected model status");
    assert_eq!(selected_model.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(selected_model.fallback_reason, None);
    assert_eq!(selected_model.codex_installed, Some(false));
    assert_eq!(selected_model.claude_code_installed, Some(false));

    settings.agents.feature_cli = AgentCli::ClaudeCode;
    settings.agents.claude_code_model =
        Some(ModelField::new(FIXTURE_CLAUDE_MODEL.to_owned()).expect("claude model"));
    workspace_runtime::operational_settings::save_app_settings(fixture.store.as_ref(), &settings)
        .expect("save claude settings");
    let uninstalled_layer =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("uninstalled layer status");
    assert_eq!(uninstalled_layer.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(uninstalled_layer.fallback_reason, None);
    assert_eq!(uninstalled_layer.codex_installed, Some(false));
    assert_eq!(uninstalled_layer.claude_code_installed, Some(false));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn startup_reports_missing_resources_and_preserves_read_failure() {
    let cases = [
        (
            FixtureResources::Failure(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestImageUnreadable(GuestImageProbeFailure::NotADirectory),
            }),
            MicroVmRefusal::GuestImageUnreadable(GuestImageProbeFailure::NotADirectory),
        ),
        (
            FixtureResources::Failure(Error::Ipc { detail: "resource lookup failed".to_owned() }),
            MicroVmRefusal::RunnerUnavailable,
        ),
        (FixtureResources::Missing, MicroVmRefusal::RunnerUnavailable),
    ];
    let population = cases.len();
    assert!(population > 0);
    for (resolution, reason) in cases {
        let fixture = initialized_fixture_with_resource_resolution(
            FixtureBundle::Installed,
            None,
            false,
            resolution,
            true,
        );
        let app = tauri::test::mock_app();
        assert!(app.manage(fixture.services));
        let status =
            ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
                .await
                .expect("agent settings status");
        assert_eq!(status.effective_backend, None);
        assert_eq!(status.fallback_reason, Some(reason));
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn reviewer_capability_reads_account_added_after_startup() {
    let fixture = initialized_fixture(FixtureBundle::Installed, None, false);
    assert_eq!(fixture.services.effective_isolation().expect("microVM"), IsolationClass::MicroVm);
    assert!(!fixture.services.local_reviewer_available().expect("initial capability"));
    let account = AccountProfile {
        id: AccountId::try_from(CODEX_ACCOUNT_ID.to_owned()).expect("account ID"),
        tool: AccountToolKind::Codex,
        label: CODEX_ACCOUNT_ID.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: AGENT_WORKERS,
        created_at_unix_seconds: FIXTURE_ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: FIXTURE_ACCOUNT_TIMESTAMP,
    };
    let (_, revision) =
        fixture.store.load_configured_account_registry_revision().expect("registry");
    fixture
        .store
        .mutate_configured_account_registry(revision, store::AccountRegistryMutation::Add(account))
        .expect("account");
    let profile_root = gitvane_core::model_providers::model_provider_profile_root(
        &fixture._scratch.path().join("app-data"),
    );
    let (registry, pool, _) =
        workspace_runtime::agent_run_accounts::initialize_model_pool(&fixture.store, &profile_root)
            .expect("current pool");
    assert_eq!(registry.accounts().len(), 1);
    assert!(pool.is_some());
    assert!(fixture.services.local_reviewer_available().expect("updated capability"));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn installed_micro_vm_uses_current_author_cli_after_settings_change() {
    let fixture = initialized_fixture(FixtureBundle::Installed, None, true);
    fixture.services.reconcile().await.expect("reconcile");
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&fixture.services)));
    let initial =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("initial status");
    assert_eq!(initial.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(
        fixture.services.conflict_model_family().expect("initial conflict model"),
        Some("codex".to_owned())
    );
    let mut settings =
        workspace_runtime::operational_settings::app_settings(fixture.store.as_ref())
            .expect("settings");
    settings.agents.feature_cli = AgentCli::ClaudeCode;
    settings.agents.conflict_cli = AgentCli::ClaudeCode;
    settings.agents.claude_code_model =
        Some(ModelField::new(FIXTURE_CLAUDE_MODEL.to_owned()).expect("claude model"));
    workspace_runtime::operational_settings::save_app_settings(fixture.store.as_ref(), &settings)
        .expect("save settings");
    let switched =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("switched status");
    assert_eq!(switched.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(switched.fallback_reason, None);
    assert_eq!(
        fixture.services.conflict_model_family().expect("switched conflict model"),
        Some("claude".to_owned())
    );
    settings.agents.feature_cli = AgentCli::Codex;
    workspace_runtime::operational_settings::save_app_settings(fixture.store.as_ref(), &settings)
        .expect("restore settings");
    let missing =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("restored settings status");
    assert_eq!(missing.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(missing.fallback_reason, None);
    assert_eq!(
        fixture.services.conflict_model_family().expect("independent conflict model"),
        Some("claude".to_owned())
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn author_isolation_uses_author_cli_when_reviewer_cli_differs() {
    let fixture = initialized_fixture(FixtureBundle::Installed, None, false);
    let app = tauri::test::mock_app();
    assert!(app.manage(Arc::clone(&fixture.services)));
    let mut settings =
        workspace_runtime::operational_settings::app_settings(fixture.store.as_ref())
            .expect("settings");
    settings.agents.reviewer_cli = AgentCli::ClaudeCode;
    workspace_runtime::operational_settings::save_app_settings(fixture.store.as_ref(), &settings)
        .expect("save settings");
    let author_only =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("author status");
    assert_eq!(author_only.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(author_only.fallback_reason, None);
    assert_eq!(
        fixture.services.effective_isolation_for(RunKind::Author, None).expect("author isolation"),
        IsolationClass::MicroVm
    );
    assert_eq!(
        fixture.services.micro_vm_refusal_for(RunKind::Reviewer, None).expect("reviewer refusal"),
        None
    );
    settings.agents.feature_cli = AgentCli::ClaudeCode;
    settings.agents.reviewer_cli = AgentCli::Codex;
    workspace_runtime::operational_settings::save_app_settings(fixture.store.as_ref(), &settings)
        .expect("save settings");
    let reviewer_only =
        ngg::agent_run_commands::get_agent_settings_status(app.state::<Arc<RunServices>>())
            .await
            .expect("author status");
    assert_eq!(reviewer_only.effective_backend, Some(IsolationClass::MicroVm));
    assert_eq!(reviewer_only.fallback_reason, None);
    assert_eq!(
        fixture
            .services
            .effective_isolation_for(RunKind::Reviewer, None)
            .expect("reviewer isolation"),
        IsolationClass::MicroVm
    );
    let input = AgentRunInput::new(
        BoundedText::new("Use installed CLI".to_owned()).expect("instructions"),
        Vec::new(),
    )
    .expect("input")
    .with_selected_cli(AgentCli::Codex);
    assert_eq!(
        fixture
            .services
            .effective_isolation_for(RunKind::Author, Some(&input))
            .expect("selected author CLI"),
        IsolationClass::MicroVm
    );
}
