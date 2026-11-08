use std::fmt::Display;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::atoms::IconAssets;
use gitvane_gpui::copy::{REMOTE_RESOURCES_UNAVAILABLE, SHORTCUTS_BINDINGS_REJECTED, WINDOW_TITLE};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, tracing_sink};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::quit::{self, QuitGate};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::DashboardRuntime;
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gitvane_gpui::theme::{TRAFFIC_LIGHT_X_PX, TRAFFIC_LIGHT_Y_PX};
use gitvane_gpui::views::{AppShell, DashboardView, PullRequestPanel};
use gpui::{
    App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use gpui_platform::application;
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::open_app_sql_store;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::operational_settings::app_settings;

const WINDOW_WIDTH_PX: f32 = 1280.0;
const WINDOW_HEIGHT_PX: f32 = 800.0;
const EXIT_STARTUP_FAILURE: i32 = 1;
const STAGE_LOGGING: &str = "logging initialisation failed";
const STAGE_RUNTIME: &str = "tokio runtime failed";
const STAGE_DATA_DIR: &str = "application data directory unavailable";
const STAGE_STORE: &str = "application store failed";
const STAGE_REMOTE: &str = "remote runtime failed";
const STAGE_PROVIDERS: &str = "provider environment failed";
const STAGE_SETTINGS: &str = "application settings failed";
const STAGE_SESSION: &str = "dashboard session failed";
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
    let settings = match app_settings(&store) {
        Ok(settings) => settings,
        Err(error) => fail(STAGE_SETTINGS, error),
    };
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
    let session = match DashboardSession::open_with_sessions(
        Arc::clone(&store),
        startup_profile(),
        remote.reopener(),
        remote.sessions_provider(),
    ) {
        Ok(session) => Arc::new(session),
        Err(error) => fail(STAGE_SESSION, error),
    };
    let environment = match ProviderEnvironment::from_store(store) {
        Ok(environment) => Arc::new(environment),
        Err(error) => fail(STAGE_PROVIDERS, error),
    };
    let pull_requests = Arc::new(PullRequestRuntime::new(handle.clone(), environment));
    let runtime = DashboardRuntime::from_session(handle, session);
    runtime.activate();
    let lifecycle = runtime.clone();
    let gate = Rc::new(QuitGate::default());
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
        if let Err(error) = registry.bind(cx) {
            binding_failures.push(error);
        }
        let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(TRAFFIC_LIGHT_X_PX), px(TRAFFIC_LIGHT_Y_PX))),
            }),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            quit::route_window_close_through_drain(window, cx);
            let messages = cx.new(|_| MessageCentre::new());
            if let Some(failure) = remote.resource_dir_failure() {
                let detail = failure.to_owned();
                messages.update(cx, |messages, cx| {
                    messages.push(REMOTE_RESOURCES_UNAVAILABLE, Some(detail), cx)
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
                    .with_pull_requests(panel)
                    .with_remote(remote)
            });
            let jobs = dashboard.read(cx).jobs().clone();
            if let Err(failure) =
                quit::install(quit_remote, quit_runtime, jobs, messages.clone(), quit_gate, cx)
            {
                messages.update(cx, |messages, cx| {
                    messages.push(SHORTCUTS_BINDINGS_REJECTED, Some(failure.to_string()), cx)
                });
            }
            cx.new(|cx| {
                let shell = AppShell::with_registry(dashboard, messages, registry, cx);
                shell.watch_profile_writer(cx);
                shell
            })
        });
        match opened {
            Ok(_) => cx.activate(true),
            Err(error) => fail(STAGE_WINDOW, error),
        }
    });
    if !gate.drained()
        && let Err(error) = tokio_runtime.block_on(lifecycle.deactivate())
    {
        tracing::warn!(%error, "dashboard deactivation did not complete");
    }
}
