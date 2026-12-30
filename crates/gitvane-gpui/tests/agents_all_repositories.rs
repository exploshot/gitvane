use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::element_ids::{RAIL_AGENTS_ID, agent_run_row_id};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{AgentRunsModel, RunControl};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext};
use providers::transport::SpendCaller;
use shared_types::AgentRunId;
use workspace_runtime::agent_runs::{AgentRunOverview, AgentRunRepository};

use crate::review_thread_column::bus_seed;
use crate::support;

const GONE_REPOSITORY: &str = "gone/.git";

#[test]
fn the_agents_page_shows_runs_without_an_open_repository() {
    let mut single = TestAppContext::single();
    let cx = &mut single;
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    support::install_shortcuts(cx);
    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let directory = tempfile::tempdir().expect("directory");
    let data = directory.path().join("data");
    let store = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = support::open_session(&tokio, store.clone());
    let run = AgentRunId::generate().expect("run");
    let seed = bus_seed::BusSeed::open(&data).expect("seed");
    let mut record = bus_seed::StoredAgentRun::running(&run.to_hex(), "owner", 1, None);
    record.repository_id =
        directory.path().join(GONE_REPOSITORY).to_str().expect("path").to_owned();
    record.lease_id = None;
    record.lease_fence = None;
    record.owner_instance_id = None;
    seed.put_run(&record).expect("run");
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session.clone());
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    let environment = ProviderEnvironment::from_store(store.clone(), SpendCaller::ManualRefresh)
        .expect("environment");
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        store.clone(),
        environment.provider().clone(),
        data,
    )
    .with_engine(runtime.clone());
    let messages = cx.new(|_| MessageCentre::new());
    let dashboard = cx.new(|cx| {
        DashboardView::new(
            dashboard_runtime,
            messages.clone(),
            FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {})),
            cx,
        )
    });
    let (shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(dashboard, messages, cx)
            .with_repository(runtime, cx)
            .with_settings(store, backend, cx)
    });
    assert!(shell.read_with(window, |shell, _| shell.repository_view().is_none()));

    support::redraw(window);
    crate::click_support::click(window, RAIL_AGENTS_ID.to_owned());

    crate::repository_mount::wait_until(window, "the run is not listed", |window| {
        support::bounds(window, agent_run_row_id(&run).to_string()).is_some()
    });
}

#[test]
fn a_run_takes_its_repository_folder_not_the_open_one() {
    let directory = tempfile::tempdir().expect("directory");
    let data = directory.path().join("data");
    let store = store::open_app_sql_store(&data).expect("store");
    let tokio = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
    let seed = bus_seed::BusSeed::open(&data).expect("seed");
    let [own, foreign] = ["own", "foreign"].map(|name| {
        let run = AgentRunId::generate().expect("run");
        let mut record = bus_seed::StoredAgentRun::running(&run.to_hex(), "owner", 1, None);
        record.repository_id = format!("/{name}/.git");
        seed.put_run(&record).expect("run");
        run
    });
    let runs = tokio
        .block_on(store.list_all_agent_runs(None, store::AGENT_RUN_PAGE_LIMIT))
        .expect("runs")
        .into_parts()
        .0;
    assert_eq!(runs.len(), 2);
    let repository = |name: &str, folder: Option<&str>| AgentRunRepository {
        id: format!("/{name}/.git"),
        folder: folder.map(Into::into),
        choice: None,
    };
    let mut model = AgentRunsModel::default();
    model.apply_overview(AgentRunOverview {
        runs,
        repositories: vec![repository("own", Some("/own")), repository("foreign", None)],
        home: Some("/own/.git".to_owned()),
    });

    assert_eq!(model.folder_of(own), Some("/own".into()));
    assert_eq!(model.folder_of(foreign), None);
    let gone = model.runs().iter().find(|run| run.run_id == foreign).expect("foreign run");
    assert_eq!(model.controls_of(gone), vec![RunControl::Cancel]);
}
