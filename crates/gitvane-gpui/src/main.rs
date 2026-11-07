use std::fmt::Display;
use std::sync::Arc;

use gitvane_gpui::copy::WINDOW_TITLE;
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, tracing_sink};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::DashboardRuntime;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_platform::application;
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const WINDOW_WIDTH_PX: f32 = 1280.0;
const WINDOW_HEIGHT_PX: f32 = 800.0;
const EXIT_STARTUP_FAILURE: i32 = 1;
const STAGE_LOGGING: &str = "logging initialisation failed";
const STAGE_RUNTIME: &str = "tokio runtime failed";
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
    let session = match DashboardSession::open_in_app_data(
        startup_profile(),
        Arc::new(UnsupportedRemoteReopener),
    ) {
        Ok(session) => Arc::new(session),
        Err(error) => fail(STAGE_SESSION, error),
    };
    let runtime = DashboardRuntime::from_session(tokio_runtime.handle().clone(), session);
    runtime.activate();
    let lifecycle = runtime.clone();
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(WINDOW_TITLE.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let opened = cx.open_window(options, |_, cx| {
            let messages = cx.new(|_| MessageCentre::new());
            let probe = FirstFrameProbe::new(clock, tracing_sink());
            let dashboard = cx.new(|cx| DashboardView::new(runtime, messages.clone(), probe, cx));
            cx.new(|_| AppShell::new(dashboard, messages))
        });
        match opened {
            Ok(_) => cx.activate(true),
            Err(error) => fail(STAGE_WINDOW, error),
        }
    });
    if let Err(error) = tokio_runtime.block_on(lifecycle.deactivate()) {
        tracing::warn!(%error, "dashboard deactivation did not complete");
    }
}
