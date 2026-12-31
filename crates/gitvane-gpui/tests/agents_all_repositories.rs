use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::element_ids::{AGENT_USAGE_MORE_ID, RAIL_AGENTS_ID, agent_run_row_id};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{AgentRunsModel, RunControl};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext, px};
use providers::transport::SpendCaller;
use shared_types::AgentRunId;
use shared_types::durable::AppearanceSettings;
use workspace_runtime::agent_runs::{AgentRunOverview, AgentRunRepository};

use crate::repository_mount::{self, REPOSITORY_DIRECTORY, STATE_DIRECTORY};
use crate::review_thread_column::bus_seed;
use crate::support;

const GONE_REPOSITORY: &str = "gone/.git";
const DOUBLED_FONT_PX: u8 = 26;
const TITLE_REPEATS: usize = 12;

#[test]
fn long_titles_keep_every_run_row_at_one_height_without_an_open_repository() {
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
    let seed = bus_seed::BusSeed::open(&data).expect("seed");
    let runs = [(); 2].map(|()| {
        let run = AgentRunId::generate().expect("run");
        let mut record = bus_seed::StoredAgentRun::running(&run.to_hex(), "owner", 1, None);
        record.repository_id =
            directory.path().join(GONE_REPOSITORY).to_str().expect("path").to_owned();
        record.display_name = Some("a long run title ".repeat(TITLE_REPEATS));
        record.lease_id = None;
        record.lease_fence = None;
        record.owner_instance_id = None;
        seed.put_run(&record).expect("run");
        run
    });
    cx.update(|cx| {
        let appearance = AppearanceSettings { font_size_px: DOUBLED_FONT_PX, ..Default::default() };
        theme::apply(&appearance, cx);
    });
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

    crate::repository_mount::wait_until(window, "the runs are not listed", |window| {
        runs.iter().all(|run| support::bounds(window, agent_run_row_id(run).to_string()).is_some())
    });
    let mut rows: Vec<_> = runs
        .iter()
        .filter_map(|run| support::bounds(window, agent_run_row_id(run).to_string()))
        .collect();
    assert_eq!(rows.len(), runs.len());
    rows.sort_by(|left, right| f32::from(left.origin.y).total_cmp(&f32::from(right.origin.y)));
    let height = px(theme::sized(theme::AGENT_RUN_ROW_HEIGHT_PX));
    assert!(rows.iter().all(|row| row.size.height == height), "{rows:?}");
    assert_eq!(rows[1].origin.y - rows[0].origin.y, height);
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

#[test]
fn a_repository_not_opened_in_this_session_is_listed_without_a_message() {
    let mut single = TestAppContext::single();
    let cx = &mut single;
    cx.executor().allow_parking();
    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let directory = tempfile::tempdir().expect("directory");
    let root = directory.path().canonicalize().expect("root");
    let repositories = [REPOSITORY_DIRECTORY, "unopened"]
        .map(|name| repository_mount::init_repository_named(&root, name));
    for repository in &repositories {
        let files = [("file.txt".to_owned(), "content\n".to_owned())];
        repository_mount::commit_files(repository, &files, "initial");
    }
    let data = root.join(STATE_DIRECTORY);
    drop(store::open_app_sql_store(&data).expect("store"));
    let seed = bus_seed::BusSeed::open(&data).expect("seed");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock");
    let now_ms = i64::try_from(now.as_millis()).expect("milliseconds");
    let runs = repositories.map(|repository| {
        let run = AgentRunId::generate().expect("run");
        let mut record = bus_seed::StoredAgentRun::running(&run.to_hex(), "owner", 1, None);
        record.repository_id = repository.join(".git").to_str().expect("path").to_owned();
        record.source_worktree_path = Some(repository.to_str().expect("path").to_owned());
        record.state = "completed".to_owned();
        record.disposition = "none".to_owned();
        record.created_at_ms = now_ms;
        record.updated_at_ms = now_ms;
        record.ended_at_ms = Some(now_ms);
        record.lease_id = None;
        record.lease_fence = None;
        record.owner_instance_id = None;
        seed.put_run(&record).expect("run");
        run
    });
    drop(seed);

    let (_shell, window, messages, _) = repository_mount::mount_with_engine(cx, &tokio, &root);
    support::install_shortcuts(window);

    crate::click_support::click(window, RAIL_AGENTS_ID.to_owned());
    repository_mount::wait_until(window, "the numbers of the opened repository", |window| {
        support::bounds(window, AGENT_USAGE_MORE_ID.to_owned()).is_some()
    });
    let [_, unopened] = runs;
    crate::click_support::click(window, agent_run_row_id(&unopened).to_string());

    let reported = repository_mount::polled(window, |window| {
        messages.read_with(window, |messages, _| !messages.entries().is_empty())
    });
    let shown: Vec<_> = messages.read_with(window, |messages, _| {
        let entries = messages.entries().iter();
        entries.map(|entry| (entry.summary.clone(), entry.detail.clone())).collect()
    });
    assert!(!reported, "{shown:?}");
}
