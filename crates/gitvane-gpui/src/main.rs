use std::fmt::Display;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::atoms::IconAssets;
use gitvane_gpui::copy::{
    DESCRIPTOR_LIMIT_RAISE_FAILED, DEVICE_IDENTITY_UNAVAILABLE, LEGACY_STATE_DISCARDED,
    LEGACY_STATE_NOTICE_FAILED, WINDOW_BOUNDS_RESTORE_FAILED,
};
use gitvane_gpui::copy::{
    REMOTE_KNOWN_HOSTS_UNAVAILABLE, REMOTE_RESOURCES_UNAVAILABLE, SHORTCUTS_BINDINGS_REJECTED,
    WINDOW_TITLE,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, tracing_sink};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::{MessageCentre, MessageSeverity, deliver_from_task};
use gitvane_gpui::molecules::requested_decorations;
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::quit::{self, QuitGate};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry, capture_component_bindings};
use gitvane_gpui::theme::{self, TRAFFIC_LIGHT_X_PX, TRAFFIC_LIGHT_Y_PX};
use gitvane_gpui::views::{AppShell, DashboardView, PullRequestPanel};
use gitvane_gpui::window_session::{WindowBoundsSaver, launch_placement, restore_rect};
use gpui::{App, AppContext, AsyncApp, TitlebarOptions, WindowOptions, point, px};
use gpui_platform::application;
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::open_app_sql_store;
use workspace_runtime::agent_bus::{BUS_RETENTION_SWEEP_INTERVAL, BusReconcileReport, BusService};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::descriptor_limit::raise_descriptor_limit;
use workspace_runtime::operational_settings::app_settings;

const EXIT_STARTUP_FAILURE: i32 = 1;
const APP_ID: &str = "dev.gitvane.app";
const STAGE_LOGGING: &str = "logging initialisation failed";
const STAGE_RUNTIME: &str = "tokio runtime failed";
const STAGE_DATA_DIR: &str = "application data directory unavailable";
const STAGE_STORE: &str = "application store failed";
const STAGE_CACHE: &str = "cache database failed";
const STAGE_BUS: &str = "agent message bus failed";
const STAGE_REMOTE: &str = "remote runtime failed";
const STAGE_PROVIDERS: &str = "provider environment failed";
const STAGE_SETTINGS: &str = "application settings failed";
const STAGE_SESSION: &str = "dashboard session failed";
const BUS_RETENTION_SWEEP_FAILED: &str = "Agent message retention sweep failed";
const STAGE_WINDOW: &str = "window creation failed";

fn startup_profile() -> RecentRepositoryProfile {
    if cfg!(debug_assertions) {
        RecentRepositoryProfile::Development
    } else {
        RecentRepositoryProfile::Release
    }
}

fn fail(stage: &str, error: impl Display) -> ! {
    eprintln!("{WINDOW_TITLE}: {stage}: {error}");
    std::process::exit(EXIT_STARTUP_FAILURE)
}

fn main() {
    let clock = StartupClock::start();
    if let Err(error) = gitvane_core::feedback_log::initialize() {
        fail(STAGE_LOGGING, error);
    }
    let descriptor_failure = raise_descriptor_limit().err();
    let tokio_runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => fail(STAGE_RUNTIME, error),
    };
    let _entered = tokio_runtime.enter();
    let data_dir = match app_data_dir() {
        Ok(directory) => directory,
        Err(error) => fail(STAGE_DATA_DIR, error),
    };
    let store = match open_app_sql_store(&data_dir) {
        Ok(store) => Arc::new(store),
        Err(error) => fail(STAGE_STORE, error),
    };
    let cache = match store::open_gui_cache_store(&data_dir) {
        Ok(cache) => Arc::new(cache),
        Err(error) => fail(STAGE_CACHE, error),
    };
    let settings = match app_settings(&store) {
        Ok(settings) => settings,
        Err(error) => fail(STAGE_SETTINGS, error),
    };
    let restored_window = store::get_window_bounds(&store);
    let window_store = Arc::clone(&store);
    let mut binding_failures = Vec::new();
    let registry = match ShortcutRegistry::with_overrides(Platform::current(), &settings.keyboard) {
        Ok(registry) => registry,
        Err(error) => {
            binding_failures.push(error);
            ShortcutRegistry::defaults(Platform::current())
        }
    };
    let handle = tokio_runtime.handle().clone();
    let remote = match RemoteRuntime::build(handle.clone(), Arc::clone(&store)) {
        Ok(remote) => Arc::new(remote),
        Err(error) => fail(STAGE_REMOTE, error),
    };
    let session = match DashboardSession::open_with_cache(
        Arc::clone(&store),
        startup_profile(),
        remote.reopener(),
        remote.sessions_provider(),
        Arc::clone(&cache),
    ) {
        Ok(session) => Arc::new(session),
        Err(error) => fail(STAGE_SESSION, error),
    };
    let environment =
        match ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh) {
            Ok(environment) => Arc::new(environment),
            Err(error) => fail(STAGE_PROVIDERS, error),
        };
    let bus = match store.bus().map(BusService::new) {
        Ok(bus) => bus,
        Err(error) => fail(STAGE_BUS, error),
    };
    if let Err(error) = tokio_runtime.block_on(bus.register_gui_human()) {
        fail(STAGE_BUS, error);
    }
    let (retention_stop, retention_stopped) = tokio::sync::watch::channel(false);
    let sweeping = bus.clone();
    let (sweep_failures, mut sweep_failure_inbox) = tokio::sync::mpsc::unbounded_channel();
    let sweep_report: BusReconcileReport = Arc::new(move |error: &Error| {
        if let Err(lost) = sweep_failures.send(error.to_string()) {
            tracing::warn!(%lost, "bus retention sweep failure could not be reported");
        }
    });
    handle.spawn(async move {
        let _retention_stop = retention_stop;
        if let Err(error) = sweeping
            .run_retention_sweeps(BUS_RETENTION_SWEEP_INTERVAL, retention_stopped, &sweep_report)
            .await
        {
            sweep_report(&error);
        }
    });
    let (identity_report, identity_inbox) = tokio::sync::oneshot::channel::<Option<String>>();
    let identity_store = Arc::clone(&store);
    handle.spawn_blocking(move || {
        let vault = gitvane_core::team_document_endpoint::local_key_vault();
        let failure = workspace_runtime::team_identity::device_identity(&identity_store, &vault)
            .err()
            .map(|error| error.to_string());
        if identity_report.send(failure).is_err() {
            tracing::warn!("device identity result could not be reported");
        }
    });
    let settings_store = Arc::clone(&store);
    let repository_runtime = RepositoryRuntime::new(handle.clone(), Arc::clone(&session))
        .with_bus(bus)
        .with_remote(Arc::clone(&remote))
        .with_issues(Arc::clone(&store))
        .with_providers(Arc::clone(&environment), Arc::clone(&cache))
        .with_dependency_insights(Arc::clone(&store), data_dir.clone())
        .with_preview(Arc::clone(&store), data_dir.clone());
    let managed_backend = match ManagedBackend::new(
        handle.clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data_dir.clone(),
    )
    .with_engine(repository_runtime.clone())
    .with_cache(cache)
    .with_sign_in()
    {
        Ok(backend) => backend,
        Err(error) => fail(STAGE_PROVIDERS, error),
    };
    let image_providers = Arc::clone(environment.provider());
    let pull_requests = Arc::new(
        PullRequestRuntime::new(handle.clone(), environment)
            .with_repositories(repository_runtime.clone()),
    );
    let runtime = DashboardRuntime::from_session(handle.clone(), session);
    runtime.activate();
    let lifecycle = runtime.clone();
    #[cfg(feature = "qa-bridge")]
    let qa_data_dir = data_dir.clone();
    let gate = Rc::new(QuitGate::default());
    let lifecycle_gate = Rc::clone(&gate);
    application().with_assets(IconAssets).run(move |cx: &mut App| {
        // see NGG-2056
        let fallback_remote = Arc::clone(&remote);
        let fallback_gate = Rc::clone(&gate);
        cx.on_app_quit(move |_| {
            let shutdown = (!fallback_gate.drained()).then(|| fallback_remote.shutdown());
            async move {
                if let Some(shutdown) = shutdown
                    && let Err(error) = shutdown.await
                {
                    tracing::warn!(%error, "remote session shutdown did not complete");
                }
            }
        })
        .detach();
        gpui_component::init(cx);
        gitvane_gpui::description_images::install(image_providers, handle.clone(), cx);
        capture_component_bindings(cx);
        theme::apply(&settings.appearance, cx);
        if let Err(error) = registry.bind(cx) {
            binding_failures.push(error);
        }
        let (window_bounds, display_id) =
            launch_placement(restored_window.as_ref().ok().and_then(Option::as_ref), cx).unzip();
        let restore = window_bounds.map(restore_rect);
        let options = WindowOptions {
            window_bounds,
            display_id: display_id.flatten(),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(TRAFFIC_LIGHT_X_PX), px(TRAFFIC_LIGHT_Y_PX))),
            }),
            app_owns_titlebar_drag: true,
            window_decorations: requested_decorations(),
            app_id: Some(APP_ID.into()),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            let messages = cx.new(|_| MessageCentre::new());
            let sweep_messages = messages.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Some(detail) = sweep_failure_inbox.recv().await {
                    deliver_from_task(
                        &sweep_messages,
                        BUS_RETENTION_SWEEP_FAILED,
                        Some(detail),
                        cx,
                    );
                }
            })
            .detach();
            WindowBoundsSaver::new(window_store, messages.clone(), restore).attach(window, cx);
            let identity_messages = messages.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let failure = match identity_inbox.await {
                    Ok(failure) => failure,
                    Err(lost) => Some(lost.to_string()),
                };
                if let Some(detail) = failure {
                    deliver_from_task(
                        &identity_messages,
                        DEVICE_IDENTITY_UNAVAILABLE,
                        Some(detail),
                        cx,
                    );
                }
            })
            .detach();
            if let Err(error) = restored_window {
                let detail = Some(error.to_string());
                messages.update(cx, |messages, cx| {
                    messages.push(WINDOW_BOUNDS_RESTORE_FAILED, detail, cx)
                });
            }
            match store::take_legacy_state_notice(&data_dir) {
                Ok(Some(notice)) => messages.update(cx, |messages, cx| {
                    messages.push_severity(
                        MessageSeverity::Warning,
                        LEGACY_STATE_DISCARDED,
                        Some(notice.summary()),
                        None,
                        cx,
                    )
                }),
                Ok(None) => {}
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push(LEGACY_STATE_NOTICE_FAILED, Some(error.to_string()), cx)
                }),
            }
            if let Some(failure) = remote.resource_dir_failure() {
                let detail = failure.to_owned();
                messages.update(cx, |messages, cx| {
                    messages.push(REMOTE_RESOURCES_UNAVAILABLE, Some(detail), cx)
                });
            }
            if let Some(failure) = remote.known_hosts_failure() {
                let detail = failure.to_owned();
                messages.update(cx, |messages, cx| {
                    messages.push(REMOTE_KNOWN_HOSTS_UNAVAILABLE, Some(detail), cx)
                });
            }
            if let Some(failure) = descriptor_failure {
                messages.update(cx, |messages, cx| {
                    messages.push(DESCRIPTOR_LIMIT_RAISE_FAILED, Some(failure.to_string()), cx)
                });
            }
            for failure in binding_failures {
                messages.update(cx, |messages, cx| {
                    messages.push(SHORTCUTS_BINDINGS_REJECTED, Some(failure.to_string()), cx)
                });
            }
            let probe = FirstFrameProbe::new(clock, tracing_sink());
            let panel = cx.new(|cx| PullRequestPanel::new(pull_requests, messages.clone(), cx));
            let (quit_remote, quit_runtime) = (Arc::clone(&remote), runtime.clone());
            let quit_gate = Rc::clone(&gate);
            let dashboard = cx.new(|cx| {
                DashboardView::new(runtime, messages.clone(), probe, cx)
                    .with_pull_requests(panel, cx)
                    .with_remote(remote)
            });
            let jobs = dashboard.read(cx).jobs().clone();
            let drain = move || quit::drain(&quit_remote, &quit_runtime, quit::QUIT_DRAIN_BUDGET);
            let installed = quit::install(
                quit::quit_keystroke(),
                drain,
                App::quit,
                jobs,
                messages.clone(),
                quit_gate,
                cx,
            );
            match installed {
                Ok(()) => quit::route_window_close_through_drain(window, cx),
                Err(failure) => messages.update(cx, |messages, cx| {
                    messages.push(SHORTCUTS_BINDINGS_REJECTED, Some(failure.to_string()), cx)
                }),
            }
            cx.new(|cx| {
                let mut shell = AppShell::with_registry(dashboard, messages, registry, cx)
                    .with_repository(repository_runtime, cx)
                    .with_settings(settings_store, managed_backend.clone(), cx);
                shell.restore_tabs(cx);
                shell.watch_profile_writer(cx);
                shell
            })
        });
        match opened {
            Ok(_window) => {
                #[cfg(feature = "qa-bridge")]
                if let Err(error) = gitvane_gpui::qa_bridge::start(_window, &qa_data_dir, cx) {
                    if let Err(lost) = _window.update(cx, |shell, _, cx| shell.qa_report(error, cx))
                    {
                        tracing::warn!(%lost, "qa bridge failure could not be reported");
                    }
                }
                cx.activate(true)
            }
            Err(error) => fail(STAGE_WINDOW, error),
        }
    });
    if !lifecycle_gate.drained()
        && let Err(error) = tokio_runtime.block_on(lifecycle.deactivate())
    {
        tracing::warn!(%error, "dashboard deactivation did not complete");
    }
}
