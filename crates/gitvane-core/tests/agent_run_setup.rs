use agents::microvm::session::McpHostChannel;
use agents::{
    AccountPool, AgentLaunchRequest, LaneLaunch, LeaseService, ModelAccount, PoolPackage,
    SystemAccountPoolClock, SystemLeaseClock, read_selected_cli_credential,
};
#[cfg(target_os = "linux")]
use gitvane_core::agent_run_setup::packaged_gui_resource_directory;
#[cfg(target_os = "macos")]
use gitvane_core::agent_run_setup::resolve_gui_resource_directory;
use gitvane_core::agent_run_setup::{
    RunServiceIntegrations, RunServiceIsolationProbe, guest_image_installed,
    initialize_run_services, locate_installed_bundle, locate_installed_worker_backend,
    packaged_cli_resource_directory, selected_cli_profile_for_account, submit_agent_run,
};
use gitvane_core::model_providers::model_provider_profile_root;
use providers::transport::{
    HttpResponse, HttpTransport, ReqwestTransport, ResponseFuture, TransportConfig,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{
    AgentRunError, AgentToolingRejection, ConflictAgentRefusal, Error, GuestImageProbeFailure,
    MicroVmRefusal, MicroVmStage, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
};
use shared_types::agent_tooling::{AgentRole, ModelField, RunToolGrant};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use store::{AccountRegistryMutation, open_app_sql_store};
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::configured_pool;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const RUN_ID_BYTES: [u8; 16] = [7; 16];
const TASK_REF: &str = "NGG-1536";
const INSTRUCTIONS: &str = "Review the change";
const FIRST_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001536";
const SECOND_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000001537";
const MODEL_FAMILY: &str = "codex";
const ACCOUNT_CONCURRENCY: usize = 1;
const ACCOUNT_TIMESTAMP: i64 = 1;
const VALID_ACCESS_TOKEN: &str = "e30.eyJleHAiOjQxMDI0NDQ4MDAsImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJmaXh0dXJlLWFjY291bnQifX0.c2ln";
const EXPIRED_ACCESS_TOKEN: &str = "e30.eyJleHAiOjk0NjY4NDgwMCwiaHR0cHM6Ly9hcGkub3BlbmFpLmNvbS9hdXRoIjp7ImNoYXRncHRfYWNjb3VudF9pZCI6ImZpeHR1cmUtYWNjb3VudCJ9fQ.c2ln";

struct SelectionRefreshTransport {
    status: StatusCode,
    requests: Mutex<Vec<Request>>,
}

impl HttpTransport for SelectionRefreshTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        self.requests.lock().expect("requests").push(request);
        let status = self.status;
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                headers: HeaderMap::new(),
                body: serde_json::to_vec(&serde_json::json!({
                    "access_token": VALID_ACCESS_TOKEN,
                    "refresh_token": "rotated-refresh"
                }))
                .expect("response"),
            })
        })
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn debug_gui_resources_use_explicit_discovery_after_bundle_lookup_fails() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir(&resources).expect("resource directory");
    let bundled = directory.path().join("bundled");
    assert_eq!(
        resolve_gui_resource_directory(Ok::<_, &str>(bundled.clone()), || {
            panic!("discovery must not run after a successful bundle lookup")
        })
        .expect("bundled resources"),
        bundled
    );
    assert_eq!(
        resolve_gui_resource_directory(Err::<PathBuf, _>("unknown path"), || {
            Ok(Some(resources.clone()))
        })
        .expect("debug resources"),
        resources
    );
    assert!(matches!(
        resolve_gui_resource_directory(Err::<PathBuf, _>("unknown path"), || Ok(None)),
        Err(Error::Ipc { detail }) if detail == "unknown path"
    ));
    assert!(matches!(
        resolve_gui_resource_directory(Err::<PathBuf, _>("unknown path"), || {
            Ok(Some(PathBuf::from("relative/resources")))
        }),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        resolve_gui_resource_directory(Err::<PathBuf, _>("unknown path"), || {
            Ok(Some(directory.path().join("missing")))
        }),
        Err(Error::Validation { .. })
    ));
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
#[test]
fn release_gui_resources_never_discover_debug_directory() {
    assert!(matches!(
        resolve_gui_resource_directory(Err::<PathBuf, _>("unknown path"), || {
            panic!("release must not discover debug resources")
        }),
        Err(Error::Ipc { detail }) if detail == "unknown path"
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn cli_resources_follow_only_the_adjacent_macos_bundle() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let contents = directory.path().join("GitVane.app/Contents");
    let executable = contents.join("MacOS/gv");
    let resources = contents.join("Resources");
    std::fs::create_dir_all(&resources).expect("resources directory");
    assert_eq!(
        packaged_cli_resource_directory(&executable).expect("resource discovery"),
        Some(resources.clone())
    );
    std::fs::remove_dir(&resources).expect("remove resources");
    let home = directory.path().join("home");
    let installed = home.join("Applications/GitVane.app/Contents/Resources");
    std::fs::create_dir_all(&installed).expect("installed resources");
    assert_eq!(packaged_cli_resource_directory(&executable).expect("resource discovery"), None);
    assert!(installed.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn cli_resources_follow_only_the_adjacent_linux_bundle() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("usr/bin/gv");
    let resources = directory.path().join("usr/lib/GitVane");
    std::fs::create_dir_all(executable.parent().expect("bin directory")).expect("bin directory");
    std::fs::create_dir_all(&resources).expect("resources directory");
    assert_eq!(
        packaged_cli_resource_directory(&executable).expect("resource discovery"),
        Some(executable.parent().expect("bin directory").join("../lib/GitVane"))
    );
    let appdir = directory.path().join("appdir");
    let app_resources = appdir.join("usr/lib/GitVane");
    std::fs::create_dir_all(&app_resources).expect("appimage resources");
    std::fs::remove_dir(&resources).expect("remove resources");
    assert_eq!(packaged_cli_resource_directory(&executable).expect("resource discovery"), None);
    assert!(app_resources.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn standalone_cli_ignores_running_gui_appimage_resources() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("standalone/gv");
    let resources = directory.path().join("mounted-appimage/usr/lib/GitVane");
    std::fs::create_dir_all(&resources).expect("resources directory");
    assert_eq!(packaged_cli_resource_directory(&executable).expect("resource discovery"), None);
}

#[cfg(target_os = "linux")]
#[test]
fn cli_and_gui_resources_do_not_fall_back_to_another_linux_installation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let executable = directory.path().join("relocated/usr/bin/ngg");
    let other_resources = directory.path().join("other/usr/lib/GitVane");
    std::fs::create_dir_all(executable.parent().expect("relocated bin directory"))
        .expect("relocated bin directory");
    std::fs::create_dir_all(&other_resources).expect("other resources");
    let missing_resources = directory.path().join("relocated/usr/lib/GitVane");
    assert_eq!(packaged_cli_resource_directory(&executable).expect("CLI resources missing"), None);
    assert!(other_resources.exists());
    assert_eq!(packaged_gui_resource_directory(&executable).expect("GUI resources missing"), None);
    assert_eq!(
        packaged_gui_resource_directory(std::path::Path::new("ngg"))
            .expect("GUI executable unavailable"),
        None
    );
    std::fs::create_dir_all(&missing_resources).expect("current resources");
    assert_eq!(
        packaged_gui_resource_directory(&executable).expect("GUI resources present"),
        Some(executable.parent().expect("relocated bin directory").join("../lib/GitVane"))
    );
    assert_eq!(
        packaged_cli_resource_directory(&executable).expect("CLI resources present"),
        packaged_gui_resource_directory(&executable).expect("GUI resources present")
    );
}

#[test]
fn absent_guest_image_selects_no_bundle() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(&resources).expect("resource directory");
    assert!(!guest_image_installed(directory.path()).expect("absent guest image"));
    assert!(!guest_image_installed(&directory.path().join("missing")).expect("missing resources"));
    assert!(matches!(locate_installed_bundle(&resources, directory.path()), Ok(None)));
    assert!(matches!(locate_installed_worker_backend(&resources, directory.path()), Ok(None)));
}

#[test]
fn installed_invalid_guest_bundle_reports_typed_refusal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(directory.path().join("guest-image")).expect("guest directory");
    std::fs::write(directory.path().join("guest-image/manifest.json"), b"fixture")
        .expect("guest manifest");
    assert!(guest_image_installed(directory.path()).expect("installed guest image"));
    assert!(matches!(
        locate_installed_bundle(&resources, directory.path()),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, .. })
    ));
}

#[cfg(unix)]
#[test]
fn dangling_guest_manifest_reports_typed_refusal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(directory.path().join("guest-image")).expect("guest directory");
    std::os::unix::fs::symlink(
        directory.path().join("absent-manifest.json"),
        directory.path().join("guest-image/manifest.json"),
    )
    .expect("dangling manifest");
    assert!(guest_image_installed(directory.path()).expect("installed guest image"));
    assert!(matches!(
        locate_installed_bundle(&resources, directory.path()),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, .. })
    ));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn unreadable_guest_image_probe_reports_typed_refusal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    #[cfg(target_os = "linux")]
    let executable = directory.path().join("bin/gv");
    #[cfg(target_os = "macos")]
    let executable = directory.path().join("GitVane.app/Contents/MacOS/gv");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(executable.parent().expect("bin directory")).expect("bin directory");
    std::fs::create_dir_all(&resources).expect("resource directory");
    std::fs::write(directory.path().join("guest-image"), b"not a directory").expect("guest file");
    assert!(artifact_refused(&guest_image_installed(directory.path())));
    assert!(artifact_refused(&locate_installed_bundle(&resources, directory.path())));
    #[cfg(target_os = "linux")]
    let adjacent = directory.path().join("lib/GitVane");
    #[cfg(target_os = "macos")]
    let adjacent = directory.path().join("GitVane.app/Contents/Resources");
    std::fs::create_dir_all(adjacent.parent().expect("adjacent parent"))
        .expect("adjacent parent directory");
    std::fs::write(&adjacent, b"not a directory").expect("adjacent resources file");
    #[cfg(target_os = "linux")]
    assert!(artifact_refused(&packaged_gui_resource_directory(&executable)));
    assert!(artifact_refused(&packaged_cli_resource_directory(&executable)));
}

fn artifact_refused<T>(result: &Result<T>) -> bool {
    matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestImageUnreadable(GuestImageProbeFailure::NotADirectory),
        })
    )
}

fn profile(id: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::Codex,
        label: id.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: ACCOUNT_CONCURRENCY,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    }
}

#[tokio::test]
async fn selected_cli_profile_refreshes_expired_token_and_refuses_failed_refresh() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let selected = profile(SECOND_ACCOUNT_ID);
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(selected.clone()),
        )
        .expect("selected account");
    let (registry, _) = store.load_configured_account_registry_revision().expect("registry");
    let selected_path =
        model_provider_profile_root(directory.path()).join(selected.directory_name());
    std::fs::create_dir_all(&selected_path).expect("selected directory");
    let credential = serde_json::to_vec(&serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": EXPIRED_ACCESS_TOKEN,
            "refresh_token": "old-refresh",
            "account_id": "fixture-account"
        },
        "last_refresh": "2026-10-12T00:00:00Z"
    }))
    .expect("credential");
    let path = selected_path.join("auth.json");
    std::fs::write(&path, &credential).expect("expired credential");
    let success = Arc::new(SelectionRefreshTransport {
        status: StatusCode::OK,
        requests: Mutex::new(Vec::new()),
    });
    let network: Arc<dyn HttpTransport> = success.clone();
    assert!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &network)
            .await
            .is_ok()
    );
    let stored: serde_json::Value = serde_json::from_slice(
        &read_selected_cli_credential(
            AccountToolKind::Codex,
            &model_provider_profile_root(directory.path()),
            &selected_path,
        )
        .expect("stored credential"),
    )
    .expect("stored json");
    assert_eq!(stored["tokens"]["access_token"], VALID_ACCESS_TOKEN);
    assert_eq!(stored["tokens"]["refresh_token"], "rotated-refresh");
    assert_eq!(success.requests.lock().expect("requests").len(), 1);

    assert_ne!(std::fs::read(&path).expect("base credential"), credential);
    std::fs::write(&path, &credential).expect("restore expired credential");
    let failed = Arc::new(SelectionRefreshTransport {
        status: StatusCode::UNAUTHORIZED,
        requests: Mutex::new(Vec::new()),
    });
    let network: Arc<dyn HttpTransport> = failed.clone();
    let outcome =
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &network).await;
    assert!(matches!(
        outcome,
        Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
    ));
    assert_eq!(std::fs::read(&path).expect("stored credential"), credential);
    assert_eq!(failed.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn selected_cli_profile_reads_configured_root_only_for_the_leased_account() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(TransportConfig::default()).expect("transport"));
    let credential = serde_json::to_vec(&serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": { "access_token": VALID_ACCESS_TOKEN, "refresh_token": "fixture-refresh" },
        "last_refresh": "2026-10-28T00:00:00Z"
    }))
    .expect("credential");
    let store = open_app_sql_store(directory.path()).expect("sql store");
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty registry");
    let selected = profile(SECOND_ACCOUNT_ID);
    let unavailable = profile(FIRST_ACCOUNT_ID);
    let selected_path =
        model_provider_profile_root(directory.path()).join(selected.directory_name());
    std::fs::create_dir_all(&selected_path).expect("selected directory");
    std::fs::write(selected_path.join("auth.json"), &credential).expect("selected credential");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(unavailable.clone()),
        )
        .expect("first account");
    let (_, revision) = store.load_configured_account_registry_revision().expect("first revision");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(selected.clone()),
        )
        .expect("selected account");
    let (registry, _) = store.load_configured_account_registry_revision().expect("registry");
    assert!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await
            .is_ok()
    );
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &unavailable.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    std::fs::remove_file(selected_path.join("auth.json")).expect("remove credential");
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    let misplaced_path = directory.path().join(selected.directory_name());
    std::fs::create_dir(&misplaced_path).expect("misplaced directory");
    std::fs::write(misplaced_path.join("auth.json"), b"{\"misplaced\":true}")
        .expect("misplaced credential");
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
    std::fs::write(selected_path.join("auth.json"), &credential).expect("restore credential");
    let (_, revision) = store.load_configured_account_registry_revision().expect("revision");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::SetEnabled { account: selected.id.clone(), enabled: false },
        )
        .expect("disable selected account");
    let (registry, _) = store.load_configured_account_registry_revision().expect("disabled");
    assert!(matches!(
        selected_cli_profile_for_account(&registry, directory.path(), &selected.id, &transport)
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
}

#[test]
fn desktop_pool_initialization_retries_with_latest_registry_revision() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let (_, initial_revision) =
        store.load_configured_account_registry_revision().expect("empty registry");
    store
        .mutate_configured_account_registry(
            initial_revision,
            AccountRegistryMutation::Add(profile(FIRST_ACCOUNT_ID)),
        )
        .expect("first account");
    let mut attempts = 0;
    let (registry, pool) = configured_pool(&store, |registry, revision| {
        attempts += 1;
        if attempts == 1 {
            store.mutate_configured_account_registry(
                revision.clone(),
                AccountRegistryMutation::Add(profile(SECOND_ACCOUNT_ID)),
            )?;
        }
        let accounts = registry
            .accounts()
            .iter()
            .map(|profile| ModelAccount {
                id: profile.id.clone(),
                credential_id: profile.id.clone(),
                tool: profile.tool,
                enabled: profile.enabled,
                concurrency_cap: profile.concurrency_cap,
                model_families: vec![MODEL_FAMILY.to_owned()],
            })
            .collect();
        AccountPool::new_durable_at_revision(
            registry,
            accounts,
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&store),
            revision,
        )
    })
    .expect("latest pool");
    assert_eq!(attempts, 2);
    assert_eq!(registry.accounts().len(), 2);
    let pool = pool.expect("configured pool");
    let statuses = pool.snapshot().expect("pool snapshot");
    assert_eq!(statuses.len(), registry.accounts().len());
    assert!(statuses.iter().any(|status| status.id.as_str() == SECOND_ACCOUNT_ID));
}

#[test]
fn subscription_dispatch_uses_model_provider_profile_root() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let account = profile(FIRST_ACCOUNT_ID);
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty registry");
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(account.clone()))
        .expect("configured account");
    let profile_root = model_provider_profile_root(directory.path());
    let profile_directory = profile_root.join(account.directory_name());
    std::fs::create_dir_all(&profile_directory).expect("profile directory");
    let (services, runner) = initialize_run_services(
        Arc::clone(&store),
        directory.path(),
        Ok(None),
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(
            LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("leases"),
        ),
        RunServiceIntegrations {
            mcp_host: Arc::new(TestMcpHost),
            bus: None,
            isolation_probe: None,
        },
    )
    .expect("run services");
    assert!(runner.is_none());
    let dispatcher = services.lane_dispatcher_for_test().expect("lane dispatcher");
    let model = ModelField::new(MODEL_FAMILY.to_owned()).expect("model");
    let input = AgentRunInput::new(
        BoundedText::new(INSTRUCTIONS.to_owned()).expect("instructions"),
        Vec::new(),
    )
    .expect("run input");
    let request =
        AgentLaunchRequest::new(input, vec![model.clone()], Vec::new()).expect("launch request");
    let package = PoolPackage::new(
        AgentRunId::from_bytes(RUN_ID_BYTES),
        MODEL_FAMILY.to_owned(),
        Some(account.id),
        false,
    )
    .expect("pool package");
    let mut dispatch = dispatcher
        .dispatch(&package, &model, &request)
        .expect("subscription dispatch")
        .expect("account lease");
    let LaneLaunch::Subscription(command) = &dispatch.launch else {
        panic!("subscription launch");
    };
    assert_eq!(command.environment[0].1, profile_directory.to_string_lossy());
    dispatch.lease.release().expect("release account lease");
    std::fs::remove_dir(&profile_directory).expect("remove profile directory");
    std::fs::create_dir(directory.path().join(profile_directory.file_name().expect("name")))
        .expect("misplaced profile directory");
    assert!(matches!(
        dispatcher.dispatch(&package, &model, &request),
        Err(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
    ));
}

struct TestMcpHost;

struct TestIsolationProbe {
    search_paths: Vec<PathBuf>,
}

struct AvailableIsolationProbe;

impl RunServiceIsolationProbe for AvailableIsolationProbe {
    fn virtualization_available(&self) -> Result<()> {
        Ok(())
    }

    fn locate_bundle(
        &self,
        resource_dir: &std::path::Path,
        app_data_dir: &std::path::Path,
    ) -> Result<Option<MicroVmBundle>> {
        locate_installed_bundle(resource_dir, app_data_dir)
    }

    fn launch_search_paths(&self) -> Option<Vec<PathBuf>> {
        Some(Vec::new())
    }
}

impl RunServiceIsolationProbe for TestIsolationProbe {
    fn virtualization_available(&self) -> Result<()> {
        agents::microvm::session::native_virtualization_available()
    }

    fn locate_bundle(
        &self,
        resource_dir: &std::path::Path,
        app_data_dir: &std::path::Path,
    ) -> Result<Option<MicroVmBundle>> {
        locate_installed_bundle(resource_dir, app_data_dir)
    }

    fn launch_search_paths(&self) -> Option<Vec<PathBuf>> {
        Some(self.search_paths.clone())
    }
}

#[test]
fn desktop_setup_requires_restart_after_image_installation() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let resources = directory.path().join("resources");
    std::fs::create_dir(&resources).expect("resource directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("leases"),
    );
    let (services, runner) = initialize_run_services(
        Arc::clone(&store),
        directory.path(),
        Ok(Some(resources.clone())),
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default()).expect("scheduler"),
        leases,
        RunServiceIntegrations {
            mcp_host: Arc::new(TestMcpHost),
            bus: None,
            isolation_probe: Some(Arc::new(AvailableIsolationProbe)),
        },
    )
    .expect("run services");
    assert!(runner.is_none());
    assert_eq!(
        services.micro_vm_refusal_for(RunKind::Reviewer, None).expect("missing image"),
        Some(MicroVmRefusal::MissingGuestImage)
    );
    std::fs::create_dir_all(directory.path().join("guest-image")).expect("guest directory");
    std::fs::write(directory.path().join("guest-image/manifest.json"), b"invalid manifest")
        .expect("guest manifest");
    assert_eq!(
        services.micro_vm_refusal_for(RunKind::Reviewer, None).expect("status before restart"),
        Some(MicroVmRefusal::MissingGuestImage)
    );
    let (restarted, runner) = initialize_run_services(
        store,
        directory.path(),
        Ok(Some(resources)),
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(
            LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("leases"),
        ),
        RunServiceIntegrations {
            mcp_host: Arc::new(TestMcpHost),
            bus: None,
            isolation_probe: Some(Arc::new(AvailableIsolationProbe)),
        },
    )
    .expect("restarted run services");
    assert!(runner.is_none());
    let refusal = restarted
        .micro_vm_refusal_for(RunKind::Reviewer, None)
        .expect("status after restart")
        .expect("invalid guest image refusal");
    assert_ne!(refusal, MicroVmRefusal::MissingGuestImage);
}

struct VirtualizationRefusedProbe(MicroVmRefusal);

impl RunServiceIsolationProbe for VirtualizationRefusedProbe {
    fn virtualization_available(&self) -> Result<()> {
        Err(Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason: self.0 })
    }

    fn locate_bundle(
        &self,
        resource_dir: &std::path::Path,
        app_data_dir: &std::path::Path,
    ) -> Result<Option<MicroVmBundle>> {
        locate_installed_bundle(resource_dir, app_data_dir)
    }

    fn launch_search_paths(&self) -> Option<Vec<PathBuf>> {
        Some(Vec::new())
    }
}

fn refusing_run_services(
    directory: &std::path::Path,
    probe: Arc<dyn RunServiceIsolationProbe>,
) -> Arc<RunServices> {
    let resources = directory.join("resources");
    std::fs::create_dir_all(&resources).expect("resource directory");
    let (services, runner) = initialize_run_services(
        Arc::new(open_app_sql_store(directory).expect("sql store")),
        directory,
        Ok(Some(resources)),
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(
            LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("leases"),
        ),
        RunServiceIntegrations {
            mcp_host: Arc::new(TestMcpHost),
            bus: None,
            isolation_probe: Some(probe),
        },
    )
    .expect("run services");
    assert!(runner.is_none());
    services
}

fn assert_micro_vm_refusal_surfaces(services: &RunServices, expected: MicroVmRefusal) {
    assert_eq!(services.recorded_micro_vm_refusal(), Some(expected));
    let refused = services.select_runner(IsolationClass::MicroVm).err().expect("isolation refusal");
    assert!(matches!(
        &refused,
        Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { micro_vm_refusal: Some(reason), .. },
        } if *reason == expected
    ));
    assert!(refused.to_string().ends_with(&expected.to_string()));
    assert_eq!(refused.code(), "agent_run_isolation_unavailable");
}

#[test]
fn missing_guest_image_refusal_carries_its_reason() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let services = refusing_run_services(directory.path(), Arc::new(AvailableIsolationProbe));
    assert_micro_vm_refusal_surfaces(&services, MicroVmRefusal::MissingGuestImage);
}

#[test]
fn stale_guest_image_refusal_carries_its_reason() {
    let directory = tempfile::tempdir().expect("temporary directory");
    std::fs::create_dir_all(directory.path().join("guest-image")).expect("guest directory");
    std::fs::write(directory.path().join("guest-image/manifest.json"), b"stale manifest")
        .expect("guest manifest");
    let Err(Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason: expected }) =
        locate_installed_bundle(&directory.path().join("resources"), directory.path())
    else {
        panic!("stale guest image refusal");
    };
    assert_ne!(expected, MicroVmRefusal::MissingGuestImage);
    let services = refusing_run_services(directory.path(), Arc::new(AvailableIsolationProbe));
    assert_micro_vm_refusal_surfaces(&services, expected);
}

#[test]
fn virtualization_unavailable_refusal_carries_its_reason() {
    let reasons = [MicroVmRefusal::MissingKvm, MicroVmRefusal::MissingEntitlement];
    let mut surfaced = 0;
    for reason in reasons {
        let directory = tempfile::tempdir().expect("temporary directory");
        let services =
            refusing_run_services(directory.path(), Arc::new(VirtualizationRefusedProbe(reason)));
        assert_micro_vm_refusal_surfaces(&services, reason);
        surfaced += 1;
    }
    assert_eq!(surfaced, reasons.len());
}

impl RunMcpHost for TestMcpHost {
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
        _relay_exited: Arc<std::sync::atomic::AtomicBool>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn desktop_setup_wires_empty_account_lanes_and_refuses_without_vm() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let bus = BusService::new(store.bus().expect("bus store"));
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("leases"),
    );
    let missing_resources = directory.path().join("missing-resources");
    let (services, runner) = initialize_run_services(
        Arc::clone(&store),
        directory.path(),
        Ok(Some(missing_resources)),
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        RunServiceIntegrations {
            mcp_host: Arc::new(TestMcpHost),
            bus: Some(bus),
            isolation_probe: None,
        },
    )
    .expect("run services");
    assert!(runner.is_none());
    let profile_root = model_provider_profile_root(directory.path());
    assert_eq!(services.lane_profile_root_for_test(), Some(profile_root.as_path()));
    assert!(!services.conflict_available().expect("conflict availability"));
    let run_id = AgentRunId::from_bytes(RUN_ID_BYTES);
    let request = AgentRunRequest::new(
        run_id,
        directory.path().to_str().expect("repository path").to_owned(),
        RunKind::Conflict,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(
            BoundedText::new(INSTRUCTIONS.to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("run input"),
    )
    .expect("request");
    assert!(matches!(
        submit_agent_run(services.as_ref(), request).await,
        Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::InvalidBundle })
    ));
    assert!(matches!(
        store.get_agent_run(run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } })
    ));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn unusable_packaged_resources_do_not_advertise_bare_cli_as_worker() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let binaries = directory.path().join("bin");
    std::fs::create_dir(&binaries).expect("CLI directory");
    let codex = binaries.join("codex");
    std::fs::write(&codex, b"#!/bin/sh\nexit 0\n").expect("CLI executable");
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o555))
        .expect("CLI permissions");
    let resources = directory.path().join("resources");
    std::fs::create_dir_all(&resources).expect("resource directory");
    std::fs::write(resources.join("guest-image"), b"not a directory").expect("guest file");
    #[cfg(target_os = "linux")]
    let executable = directory.path().join("bin/gv");
    #[cfg(target_os = "macos")]
    let executable = directory.path().join("GitVane.app/Contents/MacOS/gv");
    #[cfg(target_os = "linux")]
    let adjacent = directory.path().join("lib/GitVane");
    #[cfg(target_os = "macos")]
    let adjacent = directory.path().join("GitVane.app/Contents/Resources");
    std::fs::create_dir_all(executable.parent().expect("executable directory"))
        .expect("executable directory");
    std::fs::create_dir_all(&adjacent).expect("adjacent resources");
    std::fs::write(adjacent.join("guest-image"), b"not a directory").expect("adjacent guest file");
    let discoveries = [packaged_cli_resource_directory(&executable), Ok(Some(resources.clone()))];
    assert_eq!(
        discoveries[0]
            .as_ref()
            .expect("packaged resources")
            .as_ref()
            .expect("adjacent resources")
            .canonicalize()
            .expect("canonical packaged resources"),
        adjacent.canonicalize().expect("canonical adjacent resources")
    );
    assert_eq!(discoveries[1].as_ref().expect("override"), &Some(resources.clone()));
    let mut outcomes = Vec::new();
    for discovery in discoveries {
        let data = tempfile::tempdir().expect("data directory");
        let store = Arc::new(open_app_sql_store(data.path()).expect("sql store"));
        let bus = BusService::new(store.bus().expect("bus store"));
        let leases = Arc::new(
            LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("leases"),
        );
        let (services, runner) = initialize_run_services(
            store,
            data.path(),
            discovery,
            Arc::new(RepositoryScope::default()),
            GitScheduler::new(Default::default()).unwrap(),
            leases,
            RunServiceIntegrations {
                mcp_host: Arc::new(TestMcpHost),
                bus: Some(bus),
                isolation_probe: Some(Arc::new(TestIsolationProbe {
                    search_paths: vec![binaries.clone()],
                })),
            },
        )
        .expect("run services survive an unreadable guest image");
        let effective = match services.effective_isolation() {
            Ok(backend) => Some(backend),
            Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => None,
            Err(Error::MicroVmRefused {
                reason: shared_errors::MicroVmRefusal::MissingLaunchProfile,
                ..
            }) => None,
            Err(error) => panic!("unexpected isolation error: {error}"),
        };
        outcomes.push((
            runner.is_none(),
            services.conflict_available().expect("conflict availability"),
            effective,
        ));
    }
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0], outcomes[1]);
    assert_eq!(outcomes[0], (true, false, None));
}
