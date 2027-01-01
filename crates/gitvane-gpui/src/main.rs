use std::cell::RefCell;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gitvane_core::app_install::{
    BundleTools, MacTools, Starting, Startup, confirm_update, install_place, recover_update,
    set_aside_folder, start_failed, store_holders, store_opened,
};
use gitvane_core::app_instance::{claim, listen};
use gitvane_core::app_update::RELEASE_TAG;
use gitvane_core::lfs_checkout::{
    LfsReports, install_lfs_checkout, left_pointer_lines, split_questions,
};
use gitvane_core::notifications::NightBuildTally;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::atoms::IconAssets;
use gitvane_gpui::automatic_reviews::follow_automatic_reviews;
use gitvane_gpui::copy::UPDATE_INSTALL_FAILED;
use gitvane_gpui::copy::{
    CACHE_ENGINE_UNAVAILABLE, COMPANION_RESUME_FAILED, DESCRIPTOR_LIMIT_RAISE_FAILED,
    ISSUE_CACHE_RECONCILE_FAILED, LEFT_RUNS_NOT_CHECKED, LEGACY_STATE_DISCARDED,
    LEGACY_STATE_NOTICE_FAILED, LFS_FILES_LEFT_AS_POINTERS, MODEL_SIGN_INS_NOT_REMOVED,
    MODEL_SIGN_INS_REMOVED, RUN_HOST_FAILED, WINDOW_BOUNDS_RESTORE_FAILED,
};
use gitvane_gpui::copy::{REMOTE_RESOURCES_UNAVAILABLE, SHORTCUTS_BINDINGS_REJECTED, WINDOW_TITLE};
use gitvane_gpui::due_builds::follow_due_builds;
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock, tracing_sink};
use gitvane_gpui::jobs::follow_lfs_checkouts;
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::{
    MessageCentre, MessageSeverity, deliver_from_task, follow_companion_actions, push_note,
    push_severity,
};
use gitvane_gpui::molecules::requested_decorations;
use gitvane_gpui::organisms::CheckoutQuestion;
use gitvane_gpui::pull_requests::PullRequestRuntime;
use gitvane_gpui::quit::{self, CacheSettler, QuitGate};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::dashboard_startup::open_dashboard_session;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime, RuntimeFuture};
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry, capture_component_bindings};
use gitvane_gpui::theme::{self, TRAFFIC_LIGHT_X_PX, TRAFFIC_LIGHT_Y_PX};
use gitvane_gpui::views::{
    AlreadyRunning, DataFolderNotice, RecoveryOffer, UpdateRecovery, report_install_outcome,
};
use gitvane_gpui::views::{AppShell, DashboardView, PullRequestPanel};
use gitvane_gpui::window_session::{WindowBoundsSaver, launch_placement, restore_rect};
use gpui::{
    App, AppContext, AsyncApp, Render, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};
use gpui_platform::application;
use providers::git_config_credentials::GitConfigCredentials;
use providers::transport::SpendCaller;
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::{APP_IDENTIFIER, open_app_sql_store};
use workspace_runtime::agent_bus::{BUS_RETENTION_SWEEP_INTERVAL, BusReconcileReport, BusService};
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::data_folder::data_folder_fault;
use workspace_runtime::descriptor_limit::raise_descriptor_limit;
use workspace_runtime::interrupt::Signals;
use workspace_runtime::lfs_files::listen_for_remote_left_files;
use workspace_runtime::operational_settings::app_settings;

const EXIT_STARTUP_FAILURE: i32 = 1;
const STAGE_LOGGING: &str = "logging initialisation failed";
const STAGE_NETWORK: &str = "Git network timeout configuration failed";
const STAGE_RUNTIME: &str = "tokio runtime failed";
const STAGE_DATA_DIR: &str = "application data directory unavailable";
const STAGE_STORE: &str = "application store failed";
const STAGE_LFS: &str = "Git LFS downloads failed to start";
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

fn fail_on_data(data_dir: &Path, stage: &str, error: Error) {
    let Some(fault) = data_folder_fault(data_dir, &error) else { fail(stage, error) };
    eprintln!("{WINDOW_TITLE}: {stage}: {error}");
    let folder = data_dir.to_path_buf();
    let view = move || DataFolderNotice::new(folder, fault);
    notice_window(Some(theme::DATA_FOLDER_NOTICE_SIZE_PX), |_| false, view);
}

fn started_bundle() -> Result<Option<(PathBuf, &'static str)>> {
    let Some(tag) = RELEASE_TAG else {
        return Ok(None);
    };
    let executable =
        std::env::current_exe().map_err(|error| Error::Validation { reason: error.to_string() })?;
    Ok(install_place(&executable).ok().map(|app| (app, tag)))
}

fn update_startup(
    data_dir: &Path,
    step: impl FnOnce(&Starting<'_>) -> Result<Startup>,
) -> Result<Startup> {
    match started_bundle()? {
        Some((app, tag)) => step(&Starting {
            tools: &MacTools,
            data: data_dir,
            app: &app,
            tag,
            process: std::process::id(),
        }),
        None => Ok(Startup::Continue),
    }
}

fn store_failed(data_dir: PathBuf, error: Error) {
    match update_startup(&data_dir, |start| start_failed(start, &error)) {
        Ok(Startup::Blocked { copied }) => {
            let offer = blocked_offer(&data_dir, copied);
            return offer_update_recovery(data_dir, offer);
        }
        Ok(Startup::Busy) => match store_holders(&MacTools, &data_dir, std::process::id()) {
            Ok(holders) => {
                return offer_update_recovery(data_dir, RecoveryOffer::Busy(holders));
            }
            Err(lost) => tracing::error!(%lost, "the holders of the store are unknown"),
        },
        Ok(Startup::Restored(app)) => {
            if let Err(lost) = MacTools.launch(&app) {
                tracing::error!(%lost, "the previous version could not be started");
            }
            fail(STAGE_STORE, error)
        }
        Ok(Startup::Continue | Startup::AlreadyStarting) => {
            if matches!(error, Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) {
                return notice_window(Some(theme::NOTICE_SIZE_PX), |_| false, || AlreadyRunning);
            }
        }
        Err(lost) => tracing::error!(%lost, "the previous version could not be restored"),
    }
    fail_on_data(&data_dir, STAGE_STORE, error)
}

fn blocked_offer(data_dir: &Path, copied: Option<SystemTime>) -> RecoveryOffer {
    let Some(copied) = copied else {
        return RecoveryOffer::Blocked(None);
    };
    match set_aside_folder(data_dir) {
        Ok(set_aside) => RecoveryOffer::Blocked(Some((copied, set_aside))),
        Err(error) => fail(STAGE_WINDOW, error),
    }
}

fn offer_update_recovery(data_dir: PathBuf, offer: RecoveryOffer) {
    let (app, tag) = match started_bundle() {
        Ok(Some(bundle)) => bundle,
        Ok(None) => return,
        Err(error) => fail(STAGE_WINDOW, error),
    };
    let view = move || UpdateRecovery::new(data_dir, app, tag, offer);
    notice_window(None, UpdateRecovery::is_working, view);
}

fn notice_window<V: Render>(
    extent: Option<(f32, f32)>,
    holds: fn(&V) -> bool,
    view: impl FnOnce() -> V + 'static,
) {
    application().with_assets(IconAssets).run(move |cx: &mut App| {
        gpui_component::init(cx);
        theme::apply(&Default::default(), cx);
        let window_bounds =
            extent.map(|(width, height)| WindowBounds::centered(size(px(width), px(height)), cx));
        let options = WindowOptions { window_bounds, ..Default::default() };
        let opened = cx.open_window(options, |window, cx| {
            let view = cx.new(|_| view());
            let shown = view.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                if shown.upgrade().is_some_and(|view| holds(view.read(cx))) {
                    return false;
                }
                cx.quit();
                true
            });
            view
        });
        match opened {
            Ok(_window) => cx.activate(true),
            Err(error) => fail(STAGE_WINDOW, error),
        }
    });
}

fn main() {
    gpui::set_child_command_filter(shared_types::child_environment::clean);
    workspace_runtime::agent_run_launch::run_host_relay_helper();
    gitvane_core::model_providers::model_login_browser_helper();
    if let Err(error) = unsafe { git_engine::network_timeouts::configure_network_timeouts() } {
        fail(STAGE_NETWORK, error);
    }
    if let Err(error) = git_engine::configure_promisor_credentials(Arc::new(GitConfigCredentials)) {
        fail(STAGE_NETWORK, error);
    }
    let clock = StartupClock::start();
    if let Err(error) = gitvane_core::feedback_log::initialize() {
        match app_data_dir() {
            Ok(folder) => return fail_on_data(&folder, STAGE_LOGGING, error),
            Err(lost) => fail(STAGE_DATA_DIR, lost),
        }
    }
    let (descriptor_limit_previous, descriptor_failure) = match raise_descriptor_limit() {
        Ok(limit) => {
            tracing::debug!(previous = ?limit.previous, "file descriptor limit prepared");
            (limit.previous, None)
        }
        Err(error) => (None, Some(error)),
    };
    let tokio_runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => fail(STAGE_RUNTIME, error),
    };
    let entered = tokio_runtime.enter();
    match Signals::listen() {
        Ok(signals) => drop(tokio_runtime.spawn(signals.exit_when_received())),
        Err(error) => fail(STAGE_RUNTIME, error),
    }
    let data_dir = match app_data_dir() {
        Ok(directory) => directory,
        Err(error) => fail(STAGE_DATA_DIR, error),
    };
    let update_failure = match update_startup(&data_dir, recover_update) {
        Ok(Startup::Continue | Startup::Busy) => None,
        Ok(Startup::Restored(app)) => match MacTools.launch(&app) {
            Ok(()) => return,
            Err(error) => fail(STAGE_WINDOW, error),
        },
        Ok(Startup::AlreadyStarting) => {
            return offer_update_recovery(data_dir, RecoveryOffer::Starting);
        }
        Ok(Startup::Blocked { copied }) => {
            let offer = blocked_offer(&data_dir, copied);
            return offer_update_recovery(data_dir, offer);
        }
        Err(error) => Some(error),
    };
    let update_data_dir = data_dir.clone();
    let store = match claim(&data_dir, || open_app_sql_store(&data_dir)) {
        Ok(Some(store)) => Arc::new(store),
        Ok(None) => return,
        Err(error) => return store_failed(data_dir, error),
    };
    let second_starts = listen(&data_dir);
    let opened_update =
        update_startup(&data_dir, |start| store_opened(start).map(|()| Startup::Continue));
    let update_failure = update_failure.or(opened_update.err());
    let (left_pointers, mut left_pointer_inbox) = tokio::sync::mpsc::unbounded_channel();
    let lfs_accounts = Arc::clone(&store);
    let (lfs_questions, lfs_question_inbox) = tokio::sync::mpsc::unbounded_channel();
    let (lfs_transfers, lfs_transfer_inbox) = tokio::sync::mpsc::unbounded_channel();
    let name_left_files = move |lines: Vec<String>| {
        if let Err(lost) = left_pointers.send(lines) {
            tracing::warn!(files = ?lost.0, "Git LFS files stayed pointers");
        }
    };
    let (remote_lfs_files, remote_lfs_inbox) = tokio::sync::mpsc::unbounded_channel();
    let installed = install_lfs_checkout(
        Box::new(move || Ok(Arc::clone(&lfs_accounts))),
        false,
        LfsReports {
            started: Box::new(move |transfer| {
                if lfs_transfers.send(transfer).is_err() {
                    tracing::debug!("the window closed before a Git LFS download");
                }
            }),
            left: Box::new(move |repository, files| {
                let (questions, others) = split_questions(files);
                for question in questions {
                    let repository = repository.to_path_buf();
                    if lfs_questions.send(CheckoutQuestion { repository, question }).is_err() {
                        tracing::warn!("the window closed before a Git LFS question");
                    }
                }
                if !others.is_empty() {
                    name_left_files(left_pointer_lines(&others));
                }
            }),
        },
    )
    .and_then(|()| {
        listen_for_remote_left_files(Box::new(move |endpoint, files| {
            if remote_lfs_files.send((endpoint, files)).is_err() {
                tracing::debug!("the window closed before a host named its Git LFS files");
            }
        }))
    });
    if let Err(error) = installed {
        fail(STAGE_LFS, error);
    }
    let cache = match store::open_gui_cache_store(&data_dir) {
        Ok(cache) => Arc::new(cache),
        Err(error) => return fail_on_data(&data_dir, STAGE_CACHE, error),
    };
    if let Err(error) = store.attach_issue_cache(Arc::clone(&cache)) {
        return fail_on_data(&data_dir, STAGE_CACHE, error);
    }
    let reconcile_failure = store.reconcile_issue_cache().err();
    let settings = match app_settings(&store) {
        Ok(settings) => settings,
        Err(error) => return fail_on_data(&data_dir, STAGE_SETTINGS, error),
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
    let (session, cache_failure) = match open_dashboard_session(
        Arc::clone(&store),
        startup_profile(),
        remote.reopener(),
        remote.sessions_provider(),
        Arc::clone(&cache),
        &data_dir,
    ) {
        Ok((session, failure)) => (Arc::new(session), failure),
        Err(error) => return fail_on_data(&data_dir, STAGE_SESSION, error),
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
        return fail_on_data(&data_dir, STAGE_BUS, error);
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
    let settler = CacheSettler::new(data_dir.clone(), Arc::clone(&cache));
    let settings_store = Arc::clone(&store);
    let repository_runtime = RepositoryRuntime::new(handle.clone(), Arc::clone(&session))
        .with_bus(bus)
        .with_remote(Arc::clone(&remote))
        .with_issues(Arc::clone(&store))
        .with_providers(Arc::clone(&environment), Arc::clone(&cache), data_dir.clone())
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
    .map(ManagedBackend::with_gitvane_account)
    {
        Ok(backend) => backend,
        Err(error) => fail(STAGE_PROVIDERS, error),
    };
    let image_providers = Arc::clone(environment.provider());
    let image_issues = match repository_runtime.issue_intake() {
        Ok(issues) => issues,
        Err(error) => fail(STAGE_PROVIDERS, error),
    };
    let pull_requests = Arc::new(
        PullRequestRuntime::new(handle.clone(), environment)
            .with_repositories(repository_runtime.clone()),
    );
    let managed_backend = match pull_requests.companion() {
        Ok(companion) => managed_backend.with_companion(companion),
        Err(error) => fail(STAGE_PROVIDERS, error),
    };
    if let Err(error) = managed_backend.carry_presence(pull_requests.team_documents().room()) {
        tracing::warn!(%error, "live presence stays on direct links");
    }
    let scheduler = session.scheduler();
    let runtime = DashboardRuntime::from_session(handle.clone(), session);
    runtime.activate();
    let lifecycle = runtime.clone();
    #[cfg(feature = "qa-bridge")]
    let qa_data_dir = data_dir.clone();
    let gate = Rc::new(QuitGate::default());
    let lifecycle_gate = Rc::clone(&gate);
    let terminal_sessions: Rc<RefCell<Vec<gitvane_terminal::Session>>> =
        Rc::new(RefCell::new(Vec::new()));
    application().with_assets(IconAssets).run(move |cx: &mut App| {
        let fallback_remote = Arc::clone(&remote);
        let fallback_gate = Rc::clone(&gate);
        let fallback_settler = settler.clone();
        let (fallback_handle, fallback_scheduler) = (handle.clone(), scheduler.clone());
        let fallback_previews = repository_runtime.clone();
        let account_watch = managed_backend.clone();
        let fallback_terminal_sessions = Rc::clone(&terminal_sessions);
        cx.on_app_quit(move |_| {
            let previews =
                (!fallback_gate.settled()).then(|| quit::stop_repository_runs(&fallback_previews));
            if let Some(previews) = previews {
                if let Err(error) = fallback_handle.block_on(previews) {
                    tracing::warn!(%error);
                }
                let mutations = fallback_scheduler.shutdown_and_drain();
                let bounded = quit::bounded(quit::QUIT_DRAIN_BUDGET, mutations);
                if let Err(error) = fallback_handle.block_on(bounded) {
                    tracing::warn!(%error, "running changes did not finish before the quit");
                }
            }
            let closing_sessions = fallback_terminal_sessions.borrow().clone();
            if !closing_sessions.is_empty() {
                let closing = quit::bounded(quit::QUIT_DRAIN_BUDGET, async {
                    quit::close_terminal_sessions(closing_sessions).await;
                    Ok(())
                });
                if let Err(error) = fallback_handle.block_on(closing) {
                    tracing::warn!(%error, "terminal sessions did not close before the quit");
                }
            }
            quit::exit_if_still_running_after(quit::LAST_RESORT_EXIT_BUDGET);
            git_engine::finish_open_changes();
            quit::exit_if_still_running_after(quit::EXIT_BUDGET);
            let stop_watch = account_watch.gitvane_stop_watch();
            let shutdown = (!fallback_gate.drained()).then(|| {
                (fallback_remote.shutdown(), tokio::spawn(fallback_settler.clone().seal()))
            });
            async move {
                if let Err(error) = stop_watch.await {
                    tracing::warn!(%error);
                }
                if let Some((shutdown, settled)) = shutdown {
                    if let Err(error) = shutdown.await {
                        tracing::warn!(%error, "remote session shutdown did not complete");
                    }
                    if let Err(error) = settled.await {
                        tracing::warn!(%error);
                    }
                }
            }
        })
        .detach();
        gpui_component::init(cx);
        cx.set_app_identity(APP_IDENTIFIER, WINDOW_TITLE);
        let messages = cx.new(|_| MessageCentre::new());
        gitvane_gpui::description_images::install(
            image_providers,
            image_issues,
            handle.clone(),
            messages.clone(),
            cx,
        );
        #[cfg(target_os = "linux")]
        gitvane_gpui::runtime::web_view::install(cx);
        capture_component_bindings(cx);
        gitvane_gpui::language::apply(settings.general.language);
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
            window_min_size: Some(size(
                px(theme::WINDOW_MIN_WIDTH_PX),
                px(theme::WINDOW_MIN_HEIGHT_PX),
            )),
            app_owns_titlebar_drag: true,
            window_decorations: requested_decorations(),
            app_id: Some(APP_IDENTIFIER.into()),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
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
            let pointer_messages = messages.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Some(lines) = left_pointer_inbox.recv().await {
                    pointer_messages.update(cx, |messages, cx| {
                        messages.push_lines(
                            MessageSeverity::Warning,
                            LFS_FILES_LEFT_AS_POINTERS,
                            &lines,
                            cx,
                        )
                    });
                }
            })
            .detach();
            let companion = managed_backend.resume_companion();
            let companion_messages = messages.clone();
            if let Some(actions) = managed_backend.companion_actions() {
                follow_companion_actions(messages.clone(), actions, cx);
            }
            cx.spawn(async move |cx: &mut AsyncApp| {
                if let Err(error) = companion.await {
                    let detail = Some(error.to_string());
                    deliver_from_task(&companion_messages, COMPANION_RESUME_FAILED, detail, cx);
                }
            })
            .detach();
            let old_copies = managed_backend.delete_old_sign_in_copies();
            let old_copy_messages = messages.clone();
            cx.spawn(async move |cx: &mut AsyncApp| match old_copies.await {
                Ok(accounts) if accounts.is_empty() => {}
                Ok(accounts) => old_copy_messages.update(cx, |messages, cx| {
                    messages.push_lines(
                        MessageSeverity::Warning,
                        MODEL_SIGN_INS_REMOVED,
                        &accounts,
                        cx,
                    )
                }),
                Err(error) => {
                    let detail = Some(error.to_string());
                    deliver_from_task(&old_copy_messages, MODEL_SIGN_INS_NOT_REMOVED, detail, cx)
                }
            })
            .detach();
            let left_behind = repository_runtime.take_over_left_behind_runs();
            let left_behind_messages = messages.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                if let Err(error) = left_behind.await {
                    let detail = Some(error.to_string());
                    deliver_from_task(&left_behind_messages, LEFT_RUNS_NOT_CHECKED, detail, cx);
                }
            })
            .detach();
            let hosting = repository_runtime.start_run_host(data_dir.clone());
            let host_messages = messages.clone();
            cx.spawn(async move |cx: &mut AsyncApp| match hosting.await {
                Ok(Some(host)) => cx.update(|cx| {
                    let mut host = Some(host);
                    cx.on_app_quit(move |_| {
                        drop(host.take());
                        async {}
                    })
                    .detach()
                }),
                Ok(None) => {}
                Err(error) => {
                    let detail = Some(error.to_string());
                    deliver_from_task(&host_messages, RUN_HOST_FAILED, detail, cx)
                }
            })
            .detach();
            WindowBoundsSaver::new(window_store, messages.clone(), restore).attach(window, cx);
            if let Err(error) = restored_window {
                let detail = Some(error.to_string());
                push_note(&messages, WINDOW_BOUNDS_RESTORE_FAILED, detail, cx);
            }
            report_install_outcome(&data_dir, &messages, cx);
            if let Some(error) = update_failure {
                let detail = Some(error.to_string());
                push_note(&messages, UPDATE_INSTALL_FAILED, detail, cx);
            }
            match store::take_legacy_state_notice(&data_dir) {
                Ok(Some(notice)) => push_severity(
                    &messages,
                    MessageSeverity::Warning,
                    LEGACY_STATE_DISCARDED,
                    Some(texts::errors::shown_reason(notice.summary())),
                    None,
                    cx,
                ),
                Ok(None) => {}
                Err(error) => {
                    push_note(&messages, LEGACY_STATE_NOTICE_FAILED, Some(error.to_string()), cx)
                }
            }
            if let Some(failure) = remote.resource_dir_failure() {
                let detail = failure.to_owned();
                push_note(&messages, REMOTE_RESOURCES_UNAVAILABLE, Some(detail), cx);
            }
            if let Some(failure) = cache_failure {
                push_note(&messages, CACHE_ENGINE_UNAVAILABLE, Some(failure.to_string()), cx);
            }
            if let Some(failure) = reconcile_failure {
                push_note(&messages, ISSUE_CACHE_RECONCILE_FAILED, Some(failure.to_string()), cx);
            }
            if let Some(failure) = descriptor_failure {
                push_note(&messages, DESCRIPTOR_LIMIT_RAISE_FAILED, Some(failure.to_string()), cx);
            }
            for failure in binding_failures {
                push_note(&messages, SHORTCUTS_BINDINGS_REJECTED, Some(failure.to_string()), cx);
            }
            let probe = FirstFrameProbe::new(clock, tracing_sink());
            let panel = cx.new(|cx| PullRequestPanel::new(pull_requests, messages.clone(), cx));
            let (quit_remote, quit_runtime) = (Arc::clone(&remote), runtime.clone());
            let reviewing = repository_runtime.clone();
            let (due_builds, quit_previews) =
                (repository_runtime.clone(), repository_runtime.clone());
            let quit_gate = Rc::clone(&gate);
            let second_start_gate = Rc::clone(&gate);
            let quit_terminal_sessions = Rc::clone(&terminal_sessions);
            let dashboard = cx.new(|cx| {
                DashboardView::new(runtime, messages.clone(), probe, cx)
                    .with_pull_requests(panel, cx)
                    .with_remote(remote)
            });
            let jobs = dashboard.read(cx).jobs().clone();
            follow_lfs_checkouts(lfs_transfer_inbox, jobs.clone(), messages.clone(), cx);
            let night_builds = cx.new(|_| NightBuildTally::default());
            follow_due_builds(due_builds, jobs.clone(), messages.clone(), night_builds.clone(), cx);
            follow_automatic_reviews(reviewing, jobs.clone(), messages.clone(), &data_dir, cx);
            settler.clone().compact_when_idle(
                handle.clone(),
                scheduler.clone(),
                jobs.clone(),
                messages.clone(),
                cx,
            );
            let drain = move || {
                let previews = quit::stop_repository_runs(&quit_previews);
                let sessions = quit_terminal_sessions.borrow().clone();
                let drained = quit::drain(
                    &quit_remote,
                    &quit_runtime,
                    scheduler.clone(),
                    settler.clone(),
                    quit::QUIT_DRAIN_BUDGET,
                    sessions,
                );
                Box::pin(async move {
                    previews.await?;
                    drained.await
                }) as RuntimeFuture<()>
            };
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
                Err(failure) => {
                    push_note(&messages, SHORTCUTS_BINDINGS_REJECTED, Some(failure.to_string()), cx)
                }
            }
            cx.new(|cx| {
                let mut shell = AppShell::with_registry(dashboard, messages, registry, cx)
                    .with_notifications(night_builds, &data_dir)
                    .with_repository(repository_runtime, cx)
                    .with_settings(settings_store, managed_backend.clone(), cx)
                    .with_terminal_descriptor_limit(descriptor_limit_previous)
                    .with_terminal_sessions_tracker(Rc::clone(&terminal_sessions))
                    .with_terminal_ask_before_multiline_paste(
                        settings.general.ask_before_multiline_paste,
                    );
                shell.restore_tabs(cx);
                shell.follow_second_starts(second_starts, second_start_gate, window, cx);
                shell.watch_profile_writer(cx);
                shell.watch_updates(cx);
                shell.follow_lfs_questions(lfs_question_inbox, cx);
                shell.follow_remote_lfs_files(remote_lfs_inbox, cx);
                shell
            })
        });
        match opened {
            Ok(_window) => {
                if let Some(tag) = RELEASE_TAG
                    && let Err(error) = confirm_update(&update_data_dir, tag)
                {
                    tracing::error!(%error, "the update record could not be cleared");
                }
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
    drop(entered);
    tokio_runtime.shutdown_timeout(quit::RUNTIME_SHUTDOWN_BUDGET);
}
