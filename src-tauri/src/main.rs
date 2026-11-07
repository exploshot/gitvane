#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(feature = "mcp-bridge", not(debug_assertions)))]
compile_error!("The mcp-bridge feature is restricted to debug builds.");
#[cfg(all(feature = "wdio-webdriver", not(debug_assertions)))]
compile_error!("The wdio-webdriver feature is restricted to debug builds.");

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers_remote::TransportLimits;
#[cfg(not(debug_assertions))]
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_protocol::ProtocolText;
use tauri::{Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[cfg(all(feature = "mcp-bridge", debug_assertions))]
mod mcp {
    const ENABLED_ENV: &str = "GITVANE_MCP_ENABLED";
    const TOKEN_ENV: &str = "GITVANE_MCP_TOKEN";
    const TOKEN_HEX_LENGTH: usize = 64;
    const BIND_ADDRESS: &str = "127.0.0.1";
    const BASE_PORT: u16 = 19323;

    pub(super) fn configure(
        builder: tauri::Builder<tauri::Wry>,
        global_tauri: bool,
    ) -> shared_errors::Result<tauri::Builder<tauri::Wry>> {
        match std::env::var(ENABLED_ENV) {
            Err(std::env::VarError::NotPresent) => return Ok(builder),
            Ok(value) if value == "1" => {}
            _ => {
                return Err(shared_errors::Error::Validation {
                    reason: format!("{ENABLED_ENV} must be 1 when set"),
                });
            }
        }
        if !global_tauri {
            return Err(shared_errors::Error::Validation {
                reason: "MCP requires the explicit tauri.mcp.conf.json development overlay".into(),
            });
        }
        let token = std::env::var(TOKEN_ENV).map_err(|_| shared_errors::Error::Validation {
            reason: format!("{TOKEN_ENV} must contain a 64-character hexadecimal token"),
        })?;
        if token.len() != TOKEN_HEX_LENGTH || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(shared_errors::Error::Validation {
                reason: format!("{TOKEN_ENV} must contain a 64-character hexadecimal token"),
            });
        }
        Ok(builder.plugin(
            tauri_plugin_mcp_bridge::Builder::new()
                .bind_address(BIND_ADDRESS)
                .base_port(BASE_PORT)
                .build(),
        ))
    }
}

const NORMAL_EXIT_CODE: i32 = 0;
const FATAL_EXIT_CODE: i32 = 1;
const E2E_PROFILE_ENV: &str = "GITVANE_E2E_PROFILE";
const E2E_PROFILE_ENABLED: &str = "1";
const E2E_MCP_QA_PROFILE: bool = cfg!(feature = "mcp-bridge");
const E2E_PROFILE_SCRIPT: &str = ";window.__GITVANE_E2E_PROFILE__ = true;";
const RELEASE_PROFILE_SCRIPT: &str = ";window.__GITVANE_E2E_PROFILE__ = false;";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_OPEN_COMMAND: &str = "open_preview_webrtc_fixture";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_CLOSE_COMMAND: &str = "close_preview_webrtc_fixture";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_DRIVER_COMMAND: &str = "open_preview_wdio_driver";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_SESSION_ID_ENV: &str = "GITVANE_E2E_PREVIEW_SESSION_ID";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_ENDPOINT_ENV: &str = "GITVANE_E2E_PREVIEW_ENDPOINT";
const SQL_STORE_ALREADY_MANAGED: &str = "sql store state is already managed";
const OVERLAP_DEBOUNCE: Duration = Duration::from_millis(250);
const OVERLAP_STATE_UNAVAILABLE: &str = "overlap watch state is unavailable";
const COMMIT_GRAPH_STORE_ALREADY_MANAGED: &str = "commit graph store state is already managed";
const REPOSITORY_SCOPE_SEED_PREFIX: &str = "repository scope seeded";
const STACK_RECOVERY_SCAN_PREFIX: &str = "stack operation recovery scan";
const REMOTE_CONNECTION_SERVICE_ALREADY_MANAGED: &str =
    "remote connection service state is already managed";
const REMOTE_WINDOW_REGISTRY_ALREADY_MANAGED: &str =
    "remote window registry state is already managed";
const DEPLOYMENT_CONSENT_SERVICE_ALREADY_MANAGED: &str =
    "remote deployment consent service state is already managed";
const LOCAL_CLONE_REGISTRY_ALREADY_MANAGED: &str = "local clone registry state is already managed";
const PR_INBOX_GATE_ALREADY_MANAGED: &str = "pull request inbox gate state is already managed";
const AGENT_RUN_SERVICES_ALREADY_MANAGED: &str = "agent run services are already managed";
const AGENT_RUN_RECONCILIATION_PREFIX: &str = "agent run reconciliation";
// see NGG-269
#[cfg(debug_assertions)]
const DAEMON_ARTIFACT_DEV_ROOT_UNRESOLVED: &str = "the dev daemon artifact root has no parent";
#[cfg(debug_assertions)]
const DAEMON_ARTIFACT_DEV_SUBDIR: &str = "dist/daemon-bundles";
const DAEMON_ARTIFACT_CATALOG_PREFIX: &str = "daemon artifact catalog";
const DAEMON_ARTIFACT_BASE_UNAVAILABLE: &str = "unavailable";
const REMOTE_RESOURCE_DIR_UNAVAILABLE: &str = "remote resource directory unavailable";
#[cfg(all(not(debug_assertions), target_os = "linux"))]
const DAEMON_ARTIFACT_PACKAGED_TARGETS: &[DaemonArtifactTarget] =
    &[DaemonArtifactTarget::X86_64UnknownLinuxMusl, DaemonArtifactTarget::Aarch64UnknownLinuxMusl];
#[cfg(all(not(debug_assertions), target_os = "macos"))]
const DAEMON_ARTIFACT_PACKAGED_TARGETS: &[DaemonArtifactTarget] =
    &[DaemonArtifactTarget::Aarch64AppleDarwin];
#[cfg(all(not(debug_assertions), not(any(target_os = "linux", target_os = "macos"))))]
const DAEMON_ARTIFACT_PACKAGED_TARGETS: &[DaemonArtifactTarget] = &[];
#[cfg(not(debug_assertions))]
const DAEMON_ARTIFACT_RESOURCE_SUBDIR: &str = "daemon-bundles";
const REMOTE_WINDOW_RELEASE_FAILED: &str = "remote connection window cleanup failed";
const REMOTE_CONNECTION_SHUTDOWN_FAILED: &str = "remote connection shutdown failed";
const REMOTE_CONNECTION_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(35);
const ADVISORY_SCHEDULER_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);
const BUS_RETENTION_ALREADY_MANAGED: &str = "agent bus retention task is already managed";
const BUS_RECONCILER_ALREADY_MANAGED: &str = "agent bus reconciler task is already managed";
const BUS_RECONCILE_EVENT_UNAVAILABLE: &str = "agent bus reconcile failure could not reach the UI";
const AGENT_HISTORY_RETENTION_ALREADY_MANAGED: &str =
    "agent history retention task is already managed";
const ADVISORY_SCHEDULER_ALREADY_MANAGED: &str = "advisory scheduler is already managed";
const ADVISORY_SCHEDULER_STATUS_ALREADY_MANAGED: &str =
    "advisory scheduler status is already managed";
const HISTORY_INDEX_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);
const HISTORY_INDEX_ALREADY_MANAGED: &str = "history index service is already managed";
const GIT_SHUTDOWN_DRAIN_DEADLINE: Duration = Duration::from_secs(35);
const SHUTDOWN_DRAIN_TIMEOUT_TITLE: &str = "GitVane shutdown is taking longer than expected";
const SHUTDOWN_DRAIN_TIMEOUT_MESSAGE: &str = concat!(
    "Git or history-index work is still running. Force quit and risk losing its results? ",
    "Choose No to keep waiting."
);
const GIT_SHUTDOWN_RETRY_TITLE: &str = "GitVane — Git shutdown failed; retry closing";
const REPOSITORY_WATCH_WINDOW_CLEANUP_FAILED: &str = "repository watcher window cleanup failed";
const MAX_IN_FLIGHT_OAUTH_CALLBACKS: usize = 16;
const OAUTH_CALLBACK_CAPACITY_EXHAUSTED: &str = "provider sign-in callback capacity exhausted";
const OAUTH_CALLBACK_TOO_LARGE: &str = "provider sign-in callback is too large";

fn admit_oauth_callback(
    raw: &str,
    capacity: &Arc<Semaphore>,
) -> shared_errors::Result<OwnedSemaphorePermit> {
    if raw.len() > providers::oauth::code::MAX_CALLBACK_BYTES {
        return Err(shared_errors::Error::Validation {
            reason: OAUTH_CALLBACK_TOO_LARGE.to_owned(),
        });
    }
    Arc::clone(capacity).try_acquire_owned().map_err(|_| shared_errors::Error::Validation {
        reason: OAUTH_CALLBACK_CAPACITY_EXHAUSTED.to_owned(),
    })
}

fn release_remote_window(app: tauri::AppHandle, label: String) {
    let service = app.try_state::<ngg::remote_connections::service::RemoteConnectionService>();
    let registry = app.try_state::<ngg::remote_connections::RemoteWindowRegistry>();
    if let (Some(service), Some(registry)) = (service, registry) {
        match registry.inner().take_for_release(&label) {
            Ok(Some(registered)) => {
                let service = service.inner().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = service.close_window(&registered).await {
                        eprintln!("{REMOTE_WINDOW_RELEASE_FAILED}: {error}");
                    }
                });
            }
            Ok(None) => {}
            Err(error) => eprintln!("{REMOTE_WINDOW_RELEASE_FAILED}: {error}"),
        }
    }
}

fn manage_once<T: Send + Sync + 'static>(
    app: &tauri::App,
    value: T,
    already: &'static str,
) -> shared_errors::Result<()> {
    if !app.manage(value) {
        return Err(shared_errors::Error::Ipc { detail: already.to_owned() });
    }
    Ok(())
}

struct AdvisorySchedulerTask {
    handle: tauri::async_runtime::JoinHandle<()>,
    stop: tokio::sync::watch::Sender<bool>,
}

async fn stop_advisory_scheduler(mut task: AdvisorySchedulerTask) {
    if let Err(error) = task.stop.send(true) {
        eprintln!("advisory scheduler cancellation failed: {error}");
    }
    match tokio::time::timeout(ADVISORY_SCHEDULER_SHUTDOWN_DEADLINE, &mut task.handle).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("advisory scheduler failed: {error}"),
        Err(error) => {
            eprintln!("advisory scheduler shutdown timed out: {error}");
            task.handle.abort();
        }
    }
}

fn register_oauth_deep_link(
    app: &mut tauri::App,
    registry: Arc<providers::oauth::attempt::SignInRegistry>,
) -> Result<(), Box<dyn std::error::Error>> {
    use tauri_plugin_deep_link::DeepLinkExt;
    let directory = workspace_runtime::app_data::app_data_dir()?;
    #[cfg(any(windows, target_os = "linux"))]
    app.deep_link().register_all()?;
    let capacity = Arc::new(Semaphore::new(MAX_IN_FLIGHT_OAUTH_CALLBACKS));
    app.deep_link().on_open_url(move |event| {
        for url in event.urls() {
            let permit = match admit_oauth_callback(url.as_str(), &capacity) {
                Ok(permit) => permit,
                Err(error) => {
                    eprintln!("provider sign-in callback rejected: {error}");
                    continue;
                }
            };
            let registry = Arc::clone(&registry);
            let directory = directory.clone();
            let raw = url.to_string();
            tauri::async_runtime::spawn(async move {
                let _permit = permit;
                if let Err(error) =
                    ngg::oauth_commands::deliver_oauth_callback(&registry, &directory, &raw).await
                {
                    eprintln!("provider sign-in callback rejected: {error}");
                }
            });
        }
    });
    Ok(())
}

#[cfg(test)]
#[path = "../tests/private/oauth_deep_link.rs"]
mod oauth_deep_link_tests;

fn seed_scope_and_recover_stacks(sql_store: &Arc<store::SqlStore>) -> shared_errors::Result<()> {
    let seed = ngg::ipc::seed_repository_scope(sql_store.as_ref())?;
    eprintln!(
        "{REPOSITORY_SCOPE_SEED_PREFIX}: restored={} rekeyed={} unavailable={} \
     mismatched={} unreadable={}",
        seed.restored, seed.rekeyed, seed.unavailable, seed.mismatched, seed.unreadable
    );
    let sql_store = Arc::clone(sql_store);
    tauri::async_runtime::spawn(async move {
        match ngg::ipc::recover_stack_operations(sql_store.as_ref()).await {
            Ok(seed) => eprintln!(
                "{STACK_RECOVERY_SCAN_PREFIX}: scanned={} unavailable={} \
                 failed={} recoverable_repositories={} recoverable_operations={}",
                seed.repositories_scanned,
                seed.repositories_unavailable,
                seed.repositories_failed,
                seed.repositories_with_recoverable,
                seed.recoverable_operations
            ),
            Err(error) => {
                eprintln!("{STACK_RECOVERY_SCAN_PREFIX} failed: {error}")
            }
        }
    });
    Ok(())
}

fn register_remote_transport(
    app: &tauri::App,
    sql_store: Arc<store::SqlStore>,
) -> Result<(), Box<dyn std::error::Error>> {
    let resource_dir = match gitvane_core::agent_run_setup::resolve_gui_resource_directory(
        app.path().resource_dir(),
        gitvane_core::agent_run_setup::discover_daemon_resource_directory,
    ) {
        Ok(directory) => Some(directory),
        Err(error) => {
            eprintln!("{REMOTE_RESOURCE_DIR_UNAVAILABLE}: {error}");
            None
        }
    };
    #[cfg(debug_assertions)]
    let daemon_artifact_base = Some(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .ok_or(shared_errors::Error::Validation {
                reason: DAEMON_ARTIFACT_DEV_ROOT_UNRESOLVED.to_string(),
            })?
            .join(DAEMON_ARTIFACT_DEV_SUBDIR),
    );
    #[cfg(not(debug_assertions))]
    let daemon_artifact_base =
        resource_dir.as_ref().map(|dir| dir.join(DAEMON_ARTIFACT_RESOURCE_SUBDIR));
    #[cfg(debug_assertions)]
    let daemon_artifact_targets = &providers_remote::DAEMON_ARTIFACT_TARGETS;
    #[cfg(not(debug_assertions))]
    let daemon_artifact_targets = DAEMON_ARTIFACT_PACKAGED_TARGETS;
    let daemon_catalog = match daemon_artifact_base.as_deref() {
        Some(base) => providers_remote::load_daemon_artifact_catalog_for_targets(
            base,
            env!("CARGO_PKG_VERSION"),
            daemon_artifact_targets,
        ),
        None => providers_remote::DaemonArtifactCatalog::default(),
    };
    let providers_remote::DaemonArtifactCatalog {
        artifacts: daemon_artifacts,
        rejected: rejected_daemon_artifacts,
    } = daemon_catalog;
    let daemon_artifact_base_label = match daemon_artifact_base.as_deref() {
        Some(base) => base.display().to_string(),
        None => DAEMON_ARTIFACT_BASE_UNAVAILABLE.to_owned(),
    };
    eprintln!(
        "{DAEMON_ARTIFACT_CATALOG_PREFIX}: available={} base={}",
        daemon_artifacts.len(),
        daemon_artifact_base_label
    );
    let deployment_consent = Arc::new(
        ngg::remote_consent::DeploymentConsentService::new(
            sql_store,
            daemon_artifacts.clone(),
            resource_dir.clone(),
            store::DurableGrantee::Gui,
        )
        .with_rejected_artifacts(rejected_daemon_artifacts.clone()),
    );
    manage_once(app, Arc::clone(&deployment_consent), DEPLOYMENT_CONSENT_SERVICE_ALREADY_MANAGED)?;
    // see NGG-273
    let remote_config = ngg::remote_connections::service::RemoteTransportConfig {
        known_hosts: providers_remote::user_known_hosts()?,
        artifacts: daemon_artifacts,
        rejected_artifacts: rejected_daemon_artifacts,
        resource_dir,
        client_version: ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned())?,
        limits: TransportLimits::default(),
        consent: deployment_consent,
    };
    let remote_service = ngg::remote_connections::service::RemoteConnectionService::new(
        tauri::async_runtime::handle().inner().clone(),
        Arc::new(ngg::remote_connections::RemoteConnections::default()),
        remote_config,
    );
    manage_once(app, remote_service, REMOTE_CONNECTION_SERVICE_ALREADY_MANAGED)?;
    manage_once(
        app,
        ngg::remote_connections::RemoteWindowRegistry::default(),
        REMOTE_WINDOW_REGISTRY_ALREADY_MANAGED,
    )?;
    Ok(())
}

fn register_services(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    ngg::ipc::dispatch::initialize_credential_warnings(app.handle().clone())?;
    let desktop_workers = ngg::desktop_workers::initialize()?;
    app.manage(Arc::clone(&desktop_workers));
    let app_data_dir = workspace_runtime::app_data::app_data_dir()?;
    ngg::ipc::dispatch::initialize_scheduler(&app_data_dir)?;
    app.manage(Arc::new(ngg::review_repository::ReviewRepositoryService::new(
        app_data_dir.clone(),
    )));
    let review_precompute =
        Arc::new(workspace_runtime::review_precompute::ReviewPrecomputeQueue::default());
    app.manage(Arc::clone(&review_precompute));
    let pages = git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default())?;
    app.manage(std::sync::Arc::new(std::sync::Mutex::new(pages)));
    let provider_environment =
        gitvane_core::provider_environment::ProviderEnvironment::open(&app_data_dir)?;
    let sql_store = Arc::clone(provider_environment.store());
    if let Err(error) = tauri::async_runtime::block_on(
        workspace_runtime::flow_service::reconcile_running(sql_store.as_ref()),
    ) {
        eprintln!("flow execution recovery unavailable: {error}");
    }
    #[cfg(unix)]
    {
        let progress_path = workspace_runtime::review_progress::socket_path(&app_data_dir);
        let progress_queue = Arc::clone(&review_precompute);
        tauri::async_runtime::spawn(async move {
            if let Err(error) =
                workspace_runtime::review_progress::serve(progress_path, progress_queue).await
            {
                eprintln!("{error}");
            }
        });
    }
    let bus_service = workspace_runtime::agent_bus::BusService::new(sql_store.bus()?);
    tauri::async_runtime::block_on(bus_service.register_gui_human())?;
    app.manage(bus_service.clone());
    let event_app = app.handle().clone();
    let overlap_store = Arc::clone(&sql_store);
    let overlap_epochs = Arc::new(workspace_runtime::overlap_watch::OverlapWatchEpochs::default());
    let overlap_generations = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    app.manage(Arc::new(ngg::repository_watch::RepositoryWatchService::new(move |event| {
        let repo_path = event.repo_path.clone();
        let epoch = overlap_epochs
            .advance_event(&event, || ngg::stack_commands::cancel_worktree_overlaps(&repo_path))?;
        event_app
            .emit(ngg::repository_watch::REPOSITORY_INVALIDATED_EVENT, &event)
            .map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })?;
        let Some(epoch) = epoch else {
            return Ok(());
        };
        let task_app = event_app.clone();
        let task_store = Arc::clone(&overlap_store);
        let task_epochs = Arc::clone(&overlap_epochs);
        let task_generations = Arc::clone(&overlap_generations);
        tauri::async_runtime::spawn(async move {
            let result: Result<(), shared_errors::Error> = async {
                if !task_epochs.begin_replacement(&repo_path, epoch, OVERLAP_DEBOUNCE).await? {
                    return Ok(());
                }
                let report =
                    ngg::stack_commands::evaluate_worktree_overlaps(repo_path.clone(), task_store)
                        .await
                        .map_err(ngg::error::IpcError::into_shared_error)?;
                task_epochs.publish_if_latest(&repo_path, epoch, || {
                    let mut generations = task_generations.lock().map_err(|_| {
                        shared_errors::Error::Ipc { detail: OVERLAP_STATE_UNAVAILABLE.to_owned() }
                    })?;
                    if generations.get(&repo_path) == Some(&report.generation) {
                        return Ok(());
                    }
                    generations.insert(repo_path.clone(), report.generation.clone());
                    let change = workspace_runtime::agent_bus::OverlapGenerationChanged {
                        repo_path: repo_path.clone(),
                        generation: report.generation,
                    };
                    task_app
                        .state::<workspace_runtime::agent_bus::BusService>()
                        .publish_overlap(change.clone());
                    task_app
                        .emit(
                            workspace_runtime::agent_bus::OVERLAP_GENERATION_CHANGED_EVENT,
                            change,
                        )
                        .map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
                })?;
                Ok(())
            }
            .await;
            if let Err(error) = result
                && !matches!(&error, shared_errors::Error::JobCancelled { .. })
            {
                eprintln!("overlap watch evaluation failed: {error}");
            }
        });
        Ok(())
    })));
    let corpus_event_app = app.handle().clone();
    ngg::dependency_insights_commands::implementation::initialize(
        app_data_dir.clone(),
        Arc::clone(&sql_store),
        Arc::new(move |snapshot| {
            let emitted = if snapshot.error.is_none() {
                corpus_event_app.emit(
                    ngg::dependency_insights_commands::implementation::ADVISORY_CORPUS_STATUS_EVENT,
                    snapshot,
                )
            } else {
                corpus_event_app.emit(
                    ngg::dependency_insights_commands::implementation::ADVISORY_CORPUS_ERROR_EVENT,
                    snapshot,
                )
            };
            if let Err(error) = emitted {
                eprintln!("advisory corpus event failed: {error}");
            }
        }),
    )?;
    let advisory_status = Arc::new(
        ngg::dependency_insights_commands::implementation::AdvisorySchedulerStatus::from_store(
            &sql_store,
        ),
    );
    manage_once(app, Arc::clone(&advisory_status), ADVISORY_SCHEDULER_STATUS_ALREADY_MANAGED)?;
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let advisory_scheduler = tauri::async_runtime::spawn(
        ngg::dependency_insights_commands::implementation::run_advisory_corpus_scheduler(
            stopped,
            advisory_status,
        ),
    );
    manage_once(
        app,
        std::sync::Mutex::new(Some(AdvisorySchedulerTask { handle: advisory_scheduler, stop })),
        ADVISORY_SCHEDULER_ALREADY_MANAGED,
    )?;
    let store_handle = Arc::new(store::open_gui_cache_store(&app_data_dir, sql_store.as_ref())?);
    let tracker_service =
        Arc::new(ngg::issue_tracker_commands::TrackerService::new(Arc::clone(&sql_store)));
    app.manage(Arc::new(ngg::issue_tracker_commands::LiveJiraCommandBackend::new(Arc::clone(
        &tracker_service,
    ))) as Arc<dyn ngg::issue_tracker_commands::JiraCommandBackend>);
    app.manage(tracker_service);
    let providers = Arc::new(ngg::provider_commands::ProviderService::from_shared(Arc::clone(
        provider_environment.provider(),
    )));
    let registry =
        ngg::oauth_commands::sign_in_registry(Arc::clone(&providers), app.handle().clone())?;
    app.manage(providers);
    app.manage(Arc::clone(&registry));
    register_oauth_deep_link(app, registry)?;
    seed_scope_and_recover_stacks(&sql_store)?;
    #[cfg(not(target_os = "linux"))]
    let agent_resource_dir = gitvane_core::agent_run_setup::resolve_gui_resource_directory(
        app.path().resource_dir(),
        gitvane_core::agent_run_setup::discover_daemon_resource_directory,
    )
    .map(Some);
    #[cfg(target_os = "linux")]
    let agent_resource_dir =
        gitvane_core::agent_run_setup::discover_packaged_gui_resource_directory();
    let available_resource_dir = match &agent_resource_dir {
        Ok(directory) => directory.clone(),
        Err(error) => {
            eprintln!("agent run isolation unavailable: {error}");
            None
        }
    };
    let preview_service = workspace_runtime::preview::PreviewService::from_resources(
        Arc::clone(&sql_store),
        &app_data_dir,
        available_resource_dir.as_deref(),
    )
    .with_repository_scope(ngg::ipc::dispatch::repository_scope_handle());
    #[cfg(feature = "wdio-webdriver")]
    let mut preview_service = preview_service;
    #[cfg(feature = "wdio-webdriver")]
    match (std::env::var(E2E_PREVIEW_SESSION_ID_ENV), std::env::var(E2E_PREVIEW_ENDPOINT_ENV)) {
        (Ok(session_id), Ok(endpoint)) => {
            match serde_json::from_str::<ngg::preview_commands::PreviewSessionKey>(&session_id) {
                Ok(key) => {
                    if let Err(error) = preview_service.configure_wdio_fixture(
                        key.identity,
                        key.generation,
                        endpoint,
                    ) {
                        eprintln!("WDIO preview fixture is unavailable: {error}");
                    }
                }
                Err(error) => eprintln!("WDIO preview fixture is unavailable: {error}"),
            }
        }
        (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => {}
        _ => eprintln!("WDIO preview fixture is unavailable"),
    }
    app.manage(Arc::new(preview_service));
    app.manage(ngg::preview_commands::PreviewWebviews::default());
    let tooling_service = ngg::agent_tooling_commands::initialize(Arc::clone(&sql_store));
    let mcp_host = Arc::new(ngg::agent_tooling_commands::initialize_mcp_host(
        tooling_service.as_ref(),
        Arc::clone(&sql_store),
        bus_service.clone(),
    )?);
    sql_store.load_pool_history_retention()?;
    let (run_services, _) = ngg::agent_run_commands::initialize(
        Arc::clone(&sql_store),
        &app_data_dir,
        agent_resource_dir,
        mcp_host,
        bus_service.clone(),
    )?;
    let history_index = Arc::new(ngg::history_index::HistoryIndexService::new(
        Arc::clone(&store_handle),
        app.handle().clone(),
    )?);
    let host = gitvane_core::conflict_host::start(
        tauri::async_runtime::handle().inner(),
        &app_data_dir,
        available_resource_dir,
        gitvane_core::conflict_host::HostServices {
            store: Arc::clone(&sql_store),
            services: Arc::clone(&run_services),
            scope: ngg::ipc::dispatch::repository_scope_handle(),
            leases: desktop_workers.leases(),
            history: history_index.runtime_service(),
        },
    )?;
    app.manage(host);
    let reconciliation = Arc::clone(&run_services);
    let bus_reconciliation = bus_service.clone();
    let bus_reconciler = bus_service.clone();
    let (bus_stop, bus_stopped) = tokio::sync::watch::channel(false);
    let (reconciler_stop, reconciler_stopped) = tokio::sync::watch::channel(false);
    let history_service = workspace_runtime::agent_history::AgentHistoryService::new(
        Arc::clone(&sql_store),
        app_data_dir.clone(),
    );
    let (history_stop, history_stopped) = tokio::sync::watch::channel(false);
    let history_retention = tauri::async_runtime::spawn(async move {
        if let Err(error) = history_service
            .run_retention_sweeps(
                workspace_runtime::agent_history::AGENT_HISTORY_RETENTION_INTERVAL,
                history_stopped,
            )
            .await
        {
            eprintln!("agent history retention sweep unavailable: {error}");
        }
    });
    manage_once(
        app,
        ngg::retention_task::AgentHistoryRetentionTask(std::sync::Mutex::new(Some(
            ngg::retention_task::RetentionTask::new(
                history_retention,
                history_stop,
                ngg::agent_run_commands::AGENT_HISTORY_RETENTION_TASK_LABEL,
            ),
        ))),
        AGENT_HISTORY_RETENTION_ALREADY_MANAGED,
    )?;
    let bus_retention = tauri::async_runtime::spawn(async move {
        if let Err(error) = bus_service
            .run_retention_sweeps(
                workspace_runtime::agent_bus::BUS_RETENTION_SWEEP_INTERVAL,
                bus_stopped,
            )
            .await
        {
            eprintln!("agent bus retention sweep unavailable: {error}");
        }
    });
    manage_once(
        app,
        ngg::retention_task::AgentBusRetentionTask(std::sync::Mutex::new(Some(
            ngg::retention_task::RetentionTask::new(
                bus_retention,
                bus_stop,
                ngg::agent_bus_commands::BUS_RETENTION_TASK_LABEL,
            ),
        ))),
        BUS_RETENTION_ALREADY_MANAGED,
    )?;
    let reconcile_app = app.handle().clone();
    let bus_reconcile_report: workspace_runtime::agent_bus::BusReconcileReport =
        Arc::new(move |error: &shared_errors::Error| {
            if let Err(emit_error) = reconcile_app.emit(
                workspace_runtime::agent_bus::AGENT_BUS_RECONCILE_FAILED_EVENT,
                error.to_string(),
            ) {
                eprintln!("{BUS_RECONCILE_EVENT_UNAVAILABLE}: {error}: {emit_error}");
            }
        });
    let bus_reconciler_task = tauri::async_runtime::spawn(async move {
        if let Err(error) = bus_reconciler
            .run_cross_process_reconciler(reconciler_stopped, &bus_reconcile_report)
            .await
        {
            bus_reconcile_report(&error);
        }
    });
    manage_once(
        app,
        ngg::retention_task::AgentBusReconcilerTask(std::sync::Mutex::new(Some(
            ngg::retention_task::RetentionTask::new(
                bus_reconciler_task,
                reconciler_stop,
                ngg::agent_bus_commands::BUS_RECONCILER_TASK_LABEL,
            ),
        ))),
        BUS_RECONCILER_ALREADY_MANAGED,
    )?;
    tauri::async_runtime::spawn(async move {
        if let Err(error) = bus_reconciliation.reconcile_startup().await {
            eprintln!("agent bus lease reconciliation unavailable: {error}");
        }
        match reconciliation.reconcile().await {
            Ok(report) => eprintln!(
                "{AGENT_RUN_RECONCILIATION_PREFIX}: examined={} blocked={} settled={}",
                report.examined, report.blocked, report.settled
            ),
            Err(error) => eprintln!("{AGENT_RUN_RECONCILIATION_PREFIX} unavailable: {error}"),
        }
    });
    manage_once(app, run_services, AGENT_RUN_SERVICES_ALREADY_MANAGED)?;
    app.manage(tooling_service);
    let graph_cache = ngg::graph_cache::GraphCacheService::new(Arc::clone(&store_handle))?;
    app.manage(Arc::new(graph_cache));
    manage_once(app, history_index, HISTORY_INDEX_ALREADY_MANAGED)?;
    register_remote_transport(app, Arc::clone(&sql_store))?;
    manage_once(app, store_handle, COMMIT_GRAPH_STORE_ALREADY_MANAGED)?;
    manage_once(app, sql_store, SQL_STORE_ALREADY_MANAGED)?;
    manage_once(
        app,
        Arc::new(ngg::local_clone::LocalCloneRegistry::new()),
        LOCAL_CLONE_REGISTRY_ALREADY_MANAGED,
    )?;
    manage_once(app, Arc::clone(provider_environment.inbox_gate()), PR_INBOX_GATE_ALREADY_MANAGED)?;
    Ok(())
}

fn handle_run_event(
    app: &tauri::AppHandle,
    event: tauri::RunEvent,
    exiting: &Arc<AtomicBool>,
    drained: &Arc<AtomicBool>,
    force_exit_requested: &Arc<AtomicBool>,
) {
    match event {
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            if force_exit_requested.swap(false, Ordering::AcqRel) {
                return;
            }
            if drained.load(Ordering::Acquire) {
                return;
            }
            api.prevent_exit();
            if exiting.swap(true, Ordering::AcqRel) {
                return;
            }
            for window in app.webview_windows().values() {
                if let Err(error) = window.set_title("GitVane — Finishing Git operations…") {
                    eprintln!("cannot display Git shutdown status: {error}");
                }
            }
            let app = app.clone();
            let drained = Arc::clone(drained);
            let exiting = Arc::clone(exiting);
            let force_exit_requested = Arc::clone(force_exit_requested);
            tauri::async_runtime::spawn(async move {
                let precompute = Arc::clone(
                    app.state::<Arc<workspace_runtime::review_precompute::ReviewPrecomputeQueue>>()
                        .inner(),
                );
                match tokio::time::timeout(
                    REMOTE_CONNECTION_SHUTDOWN_DEADLINE,
                    precompute.shutdown_and_drain(),
                )
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => eprintln!("review precompute shutdown failed: {error}"),
                    Err(error) => eprintln!("review precompute shutdown timed out: {error}"),
                }
                if let Err(error) = ngg::ipc::dispatch::shutdown_jobs() {
                    eprintln!("Git job cancellation failed: {}", error.message);
                }
                let history =
                    Arc::clone(app.state::<Arc<ngg::history_index::HistoryIndexService>>().inner());
                let mut history_shutdown =
                    tauri::async_runtime::spawn_blocking(move || history.shutdown());
                let history_shutdown_timed_out = match ngg::shutdown::bounded_history_shutdown(
                    &mut history_shutdown,
                    HISTORY_INDEX_SHUTDOWN_DEADLINE,
                )
                .await
                {
                    Ok(Ok(Ok(()))) => false,
                    Ok(Ok(Err(error))) => {
                        eprintln!("history index shutdown failed: {error}");
                        false
                    }
                    Ok(Err(error)) => {
                        eprintln!("history index shutdown worker failed: {error}");
                        false
                    }
                    Err(ngg::shutdown::DrainError::Timeout) => {
                        eprintln!("history index shutdown timed out");
                        true
                    }
                };
                let drain_result = ngg::shutdown::bounded_drain(
                    ngg::ipc::dispatch::shutdown_jobs_and_drain(),
                    GIT_SHUTDOWN_DRAIN_DEADLINE,
                )
                .await;
                let drain_result = match (history_shutdown_timed_out, drain_result) {
                    (true, Err(ngg::shutdown::DrainError::Operation(error))) => {
                        eprintln!("Git job shutdown failed: {}", error.message);
                        Err(ngg::shutdown::DrainError::Timeout)
                    }
                    (_, result) => result,
                };
                match drain_result {
                    Ok(()) if !history_shutdown_timed_out => {
                        let cache = Arc::clone(
                            app.state::<Arc<ngg::graph_cache::GraphCacheService>>().inner(),
                        );
                        match tauri::async_runtime::spawn_blocking(move || cache.shutdown()).await {
                            Ok(Ok(())) => {}
                            Ok(Err(error)) => eprintln!("graph cache shutdown failed: {error}"),
                            Err(error) => eprintln!("graph cache shutdown worker failed: {error}"),
                        }
                        drained.store(true, Ordering::Release);
                        match code {
                            Some(code) => app.exit(code),
                            None => app.exit(NORMAL_EXIT_CODE),
                        }
                    }
                    Err(ngg::shutdown::DrainError::Operation(error)) => {
                        eprintln!("Git job shutdown failed: {}", error.message);
                        exiting.store(false, Ordering::Release);
                        for window in app.webview_windows().values() {
                            if let Err(title_error) = window.set_title(GIT_SHUTDOWN_RETRY_TITLE) {
                                eprintln!("cannot display Git shutdown failure: {title_error}");
                            }
                        }
                    }
                    Err(ngg::shutdown::DrainError::Timeout) | Ok(()) => {
                        if history_shutdown_timed_out {
                            eprintln!("history index shutdown timed out before the Git job drain");
                        } else {
                            eprintln!("Git job shutdown timed out");
                        }
                        let dialog_app = app.clone();
                        let dialog_exiting = Arc::clone(&exiting);
                        let dialog_drained = Arc::clone(&drained);
                        let dialog_force_exit_requested = Arc::clone(&force_exit_requested);
                        let dialog_history_shutdown =
                            history_shutdown_timed_out.then_some(history_shutdown);
                        let force_exit_code = match code {
                            Some(code) => code,
                            None => NORMAL_EXIT_CODE,
                        };
                        app.dialog()
                            .message(SHUTDOWN_DRAIN_TIMEOUT_MESSAGE)
                            .title(SHUTDOWN_DRAIN_TIMEOUT_TITLE)
                            .kind(MessageDialogKind::Warning)
                            .buttons(MessageDialogButtons::YesNo)
                            .show(move |force_quit| {
                                if force_quit {
                                    dialog_force_exit_requested.store(true, Ordering::Release);
                                    dialog_app.exit(force_exit_code);
                                } else {
                                    let drain_app = dialog_app.clone();
                                    let drain_exiting = Arc::clone(&dialog_exiting);
                                    let drain_drained = Arc::clone(&dialog_drained);
                                    tauri::async_runtime::spawn(async move {
                                        if let Some(history_shutdown) = dialog_history_shutdown {
                                            match history_shutdown.await {
                                                Ok(Ok(())) => {}
                                                Ok(Err(error)) => {
                                                    eprintln!(
                                                        "history index shutdown failed: {error}"
                                                    );
                                                }
                                                Err(error) => {
                                                    eprintln!(
                                                        "history index shutdown worker failed: {error}"
                                                    );
                                                }
                                            }
                                        }
                                        match ngg::ipc::dispatch::shutdown_jobs_and_drain().await {
                                            Ok(()) => {
                                                let cache = Arc::clone(
                                                    drain_app
                                                        .state::<Arc<ngg::graph_cache::GraphCacheService>>()
                                                        .inner(),
                                                );
                                                match tauri::async_runtime::spawn_blocking(move || {
                                                    cache.shutdown()
                                                })
                                                .await
                                                {
                                                    Ok(Ok(())) => {}
                                                    Ok(Err(error)) => eprintln!(
                                                        "graph cache shutdown failed: {error}"
                                                    ),
                                                    Err(error) => eprintln!(
                                                        "graph cache shutdown worker failed: {error}"
                                                    ),
                                                }
                                                drain_drained.store(true, Ordering::Release);
                                                drain_app.exit(force_exit_code);
                                            }
                                            Err(error) => {
                                                eprintln!("Git job shutdown failed: {}", error.message);
                                                drain_exiting.store(false, Ordering::Release);
                                                for window in drain_app.webview_windows().values() {
                                                    if let Err(title_error) = window
                                                        .set_title(GIT_SHUTDOWN_RETRY_TITLE)
                                                    {
                                                        eprintln!(
                                                            "cannot display Git shutdown failure: {title_error}"
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    });
                                }
                            });
                    }
                }
            });
        }
        tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } => {
            if let Some(service) =
                app.try_state::<Arc<ngg::repository_watch::RepositoryWatchService>>()
                && let Err(error) = service.release_window(&label)
            {
                eprintln!("{REPOSITORY_WATCH_WINDOW_CLEANUP_FAILED}: {error}");
            }
            release_remote_window(app.clone(), label);
        }
        tauri::RunEvent::Exit => {
            if let Some(task) = app.try_state::<ngg::retention_task::AgentHistoryRetentionTask>() {
                match task.0.lock() {
                    Ok(mut handle) => {
                        if let Some(handle) = handle.take() {
                            tauri::async_runtime::block_on(handle.stop());
                        }
                    }
                    Err(error) => eprintln!("agent history retention shutdown failed: {error}"),
                }
            }
            if let Some(task) = app.try_state::<ngg::retention_task::AgentBusRetentionTask>() {
                match task.0.lock() {
                    Ok(mut handle) => {
                        if let Some(handle) = handle.take() {
                            tauri::async_runtime::block_on(handle.stop());
                        }
                    }
                    Err(error) => eprintln!("agent bus retention shutdown failed: {error}"),
                }
            }
            if let Some(task) = app.try_state::<ngg::retention_task::AgentBusReconcilerTask>() {
                match task.0.lock() {
                    Ok(mut handle) => {
                        if let Some(handle) = handle.take() {
                            tauri::async_runtime::block_on(handle.stop());
                        }
                    }
                    Err(error) => eprintln!("agent bus reconciler shutdown failed: {error}"),
                }
            }
            if let Some(scheduler) =
                app.try_state::<std::sync::Mutex<Option<AdvisorySchedulerTask>>>()
            {
                match scheduler.lock() {
                    Ok(mut handle) => {
                        if let Some(handle) = handle.take() {
                            tauri::async_runtime::block_on(stop_advisory_scheduler(handle));
                        }
                    }
                    Err(error) => eprintln!("advisory scheduler shutdown failed: {error}"),
                }
            }
            if let Err(error) =
                app.state::<Arc<ngg::repository_watch::RepositoryWatchService>>().shutdown()
            {
                eprintln!("repository watcher shutdown failed: {error}");
            }
            if let Some(service) =
                app.try_state::<ngg::remote_connections::service::RemoteConnectionService>()
            {
                let service = service.inner().clone();
                let result = tauri::async_runtime::block_on(async {
                    tokio::time::timeout(REMOTE_CONNECTION_SHUTDOWN_DEADLINE, service.shutdown())
                        .await
                        .map_err(|_| shared_errors::RemoteConnectError::Timeout {
                            phase: shared_errors::RemoteConnectPhase::Shutdown,
                            budget: REMOTE_CONNECTION_SHUTDOWN_DEADLINE,
                        })?
                });
                if let Err(error) = result {
                    eprintln!("{REMOTE_CONNECTION_SHUTDOWN_FAILED}: {error}");
                }
            }
            if let Some(registry) = app.try_state::<Arc<ngg::local_clone::LocalCloneRegistry>>()
                && let Err(error) = registry.cancel_all_and_join()
            {
                eprintln!("local clone shutdown failed: {error}");
            }
        }
        _ => {}
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(gitvane_core::agent_run_setup::PACKAGED_LINUX_PROBE_ARGUMENT))
    {
        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                eprintln!("packaged Linux probe: {error}");
                std::process::exit(FATAL_EXIT_CODE);
            }
        };
        match gitvane_core::agent_run_setup::run_packaged_linux_probe(&executable) {
            Ok(report) => {
                println!("app: {}", report.app_profile);
                println!("vm: {}", report.vm_profile);
                println!("virtiofsd: {}", report.virtio_profile);
                println!("guest exit: {:?}", report.exit);
                return;
            }
            Err(error) => {
                eprintln!("packaged Linux probe: {error}");
                std::process::exit(FATAL_EXIT_CODE);
            }
        }
    }
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(git_engine::structural_helper::HELPER_ARGUMENT))
    {
        std::process::exit(git_engine::structural_helper::run_helper_stdio());
    }
    if let Err(error) = unsafe { ngg::ipc::dispatch::managed_review::initialize_git_network() } {
        eprintln!("fatal: {error}");
        std::process::exit(1);
    }
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            eprintln!("fatal: cannot locate running executable: {error}");
            std::process::exit(1);
        }
    };
    if let Err(error) = workspace_runtime::structural_helper::configure_for_desktop(executable) {
        eprintln!("fatal: {error}");
        std::process::exit(1);
    }
    #[cfg(target_os = "linux")]
    if let Err(error) = ngg::linux_display::initialize() {
        eprintln!("fatal: {error}");
        std::process::exit(1);
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("fatal: failed to start tokio runtime: {err}");
            std::process::exit(1);
        }
    };

    if let Err(error) = gitvane_core::feedback_log::initialize() {
        eprintln!("fatal: {error}");
        std::process::exit(FATAL_EXIT_CODE);
    }
    tracing::info!("GitVane desktop starting");
    let specta_builder = ngg::specta_builder();

    let context = tauri::generate_context!();
    let profile_script = if E2E_MCP_QA_PROFILE
        || std::env::var(E2E_PROFILE_ENV).is_ok_and(|value| value == E2E_PROFILE_ENABLED)
    {
        E2E_PROFILE_SCRIPT
    } else {
        RELEASE_PROFILE_SCRIPT
    };
    let handler = specta_builder.invoke_handler();
    #[cfg(all(feature = "wdio-webdriver", debug_assertions))]
    let handler = {
        let fixture_handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
            ngg::preview_commands::open_preview_wdio_driver,
            ngg::preview_commands::open_preview_webrtc_fixture,
            ngg::preview_commands::close_preview_webrtc_fixture,
        ];
        move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
            if matches!(
                invoke.message.command(),
                E2E_PREVIEW_DRIVER_COMMAND | E2E_PREVIEW_OPEN_COMMAND | E2E_PREVIEW_CLOSE_COMMAND
            ) {
                fixture_handler(invoke)
            } else {
                handler(invoke)
            }
        }
    };
    let builder = tauri::Builder::default()
        .append_invoke_initialization_script(profile_script)
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            for window in app.webview_windows().values() {
                if let Err(error) = window.set_focus() {
                    eprintln!("cannot focus the existing window: {error}");
                }
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .invoke_handler(handler)
        .on_page_load(|webview, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                let label = webview.window().label().to_owned();
                if let Some(service) = webview
                    .app_handle()
                    .try_state::<Arc<ngg::repository_watch::RepositoryWatchService>>()
                    && let Err(error) = service.release_window(&label)
                {
                    eprintln!("repository watcher reload cleanup failed: {error}");
                }
                let app_handle = webview.app_handle().clone();
                release_remote_window(app_handle, label);
            }
        })
        .manage(runtime)
        .manage(std::sync::Arc::new(providers::git_config_credentials::GitConfigCredentials)
            as std::sync::Arc<dyn git_engine::RepositoryCredentials>)
        .setup(move |app| {
            specta_builder.mount_events(app);
            let notice_app = app.handle().clone();
            if workspace_runtime::repository_leases::set_reinitialization_notice(Arc::new(
                move |backup| {
                    if let Err(error) = notice_app.emit(
                        workspace_runtime::repository_leases::LEASE_REINITIALIZED_EVENT,
                        backup.display().to_string(),
                    ) {
                        eprintln!("repository lease recovery notice failed: {error}");
                    }
                },
            ))
            .is_err()
            {
                eprintln!("fatal: repository lease recovery notice is already registered");
                std::process::exit(FATAL_EXIT_CODE);
            }
            if let Err(error) = register_services(app) {
                eprintln!("fatal: GitVane services could not start: {error}");
                std::process::exit(FATAL_EXIT_CODE);
            }
            Ok(())
        });

    #[cfg(all(feature = "wdio-webdriver", debug_assertions))]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());

    #[cfg(all(feature = "mcp-bridge", debug_assertions))]
    let builder = match mcp::configure(builder, context.config().app.with_global_tauri) {
        Ok(builder) => builder,
        Err(err) => {
            eprintln!("fatal: MCP development configuration rejected: {err}");
            std::process::exit(1);
        }
    };

    let app = match builder.build(context) {
        Ok(app) => app,
        Err(err) => {
            eprintln!("fatal: tauri application failed to start: {err}");
            std::process::exit(1);
        }
    };
    let exiting = Arc::new(AtomicBool::new(false));
    let drained = Arc::new(AtomicBool::new(false));
    let force_exit_requested = Arc::new(AtomicBool::new(false));
    app.run(move |app, event| {
        handle_run_event(app, event, &exiting, &drained, &force_exit_requested)
    });
}
