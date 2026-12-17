use providers::transport::SpendCaller;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::sleep;
use std::time::{Duration, SystemTime};

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::stack_panel::{
    adopt_candidate, create_stack_from_plan, read_stack_panel, save_stack_plan,
};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    REPOSITORY_SUBVIEW_ID, REPOSITORY_UNAVAILABLE_SELECTOR, STACK_APPLY_ID, STACK_CENTRE_SELECTOR,
    STACK_CONFIRM_ID, STACK_EMPTY_SELECTOR, STACK_FORM_SELECTOR, STACK_INSPECTOR_SELECTOR,
    STACK_MENU_ID, STACK_PANEL_SELECTOR, STACK_PREVIEW_ID, STACK_PROVENANCE_SELECTOR,
    STACK_RAIL_SELECTOR, STACK_REFRESH_ID, STACK_RENAME_ID, STACK_RESTACK_SUBTREE_ID,
    STACK_SUBTITLE_SELECTOR, STACK_TABLE_SELECTOR, STACK_TIMELINE_SELECTOR, STACK_TITLE_SELECTOR,
    STACK_UNAVAILABLE_SELECTOR, STACK_UPDATED_SELECTOR, STACK_WALK_NEXT_ID,
    STACK_WALK_POSITION_SELECTOR, stack_inspector_field_id, stack_lane_toggle_id, stack_mode_id,
    stack_restore_id, stack_row_id, stack_table_cell_id, stack_table_row_id,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::times::epoch_seconds;
use gitvane_gpui::model::{RepositorySubview, StackBody, StackMode, StackSections};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Bounds, Entity, Pixels, TestAppContext, VisualTestContext, px, size};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::{Builder, Runtime};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod click_support;
mod support;

const NULL_DEVICE: &str = "/dev/null";
const READY_POLLS: usize = 200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const WINDOW_WIDTH_PX: f32 = 1920.0;
const WINDOW_HEIGHT_PX: f32 = 1080.0;
const CHAIN: [&str; 3] = ["feat-a", "feat-b", "feat-c"];
const SIDE_BRANCH: &str = "side";
const SIDE_STACK_NAME: &str = "Side work";
const TRUNK: &str = "main";
const CHAIN_BRANCHES: usize = 3;
const STACKS: usize = 2;
const MODE_TABS: usize = 3;
const TABLE_COLUMNS: [&str; 6] = ["number", "lane", "layer", "pull-request", "ci", "sync"];
const INSPECTOR_SLUGS: [&str; 5] = ["state", "parent", "fork-point", "tip", "children"];
const TOLERANCE_PX: f32 = 1.0;

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn commit(directory: &Path, file: &str) {
    std::fs::write(directory.join(file), format!("{file}\n")).expect("file");
    git(directory, &["add", file]);
    git(directory, &["commit", "--quiet", "-m", file]);
}

fn fixture_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("directory");
    git(root.path(), &["init", "--quiet", "--initial-branch", TRUNK, "repository"]);
    let repository = root.path().join("repository");
    git(&repository, &["config", "user.name", "Ada"]);
    git(&repository, &["config", "user.email", "ada@example.com"]);
    commit(&repository, "base.txt");
    for branch in CHAIN {
        git(&repository, &["switch", "--quiet", "-c", branch]);
        commit(&repository, &format!("{branch}.txt"));
    }
    git(&repository, &["switch", "--quiet", TRUNK]);
    git(&repository, &["switch", "--quiet", "-c", SIDE_BRANCH]);
    commit(&repository, "side.txt");
    git(&repository, &["switch", "--quiet", TRUNK]);
    root
}

fn fixture() -> (tempfile::TempDir, Runtime) {
    (fixture_root(), Runtime::new().expect("tokio runtime"))
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    dashboard: Entity<DashboardView>,
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        support::bounds(self.cx, selector.to_owned())
    }

    fn present(&mut self, selector: &str) -> bool {
        self.bounds(selector).is_some()
    }

    fn click(&mut self, selector: &str) {
        click_support::click(self.cx, selector.to_owned());
        self.redraw();
    }

    fn repository(&mut self) -> Entity<gitvane_gpui::views::RepositoryView> {
        self.shell
            .read_with(&*self.cx, |shell, _| shell.repository_view().cloned())
            .expect("repository view")
    }

    fn show(&mut self, subview: RepositorySubview) {
        let view = self.repository();
        view.update(&mut *self.cx, |view, cx| view.show_subview(subview, cx));
        self.redraw();
    }

    fn body(&mut self) -> StackBody {
        let now = epoch_seconds(SystemTime::now());
        self.repository().read_with(&*self.cx, |view, _| view.stack_model().body(now, &[]))
    }

    fn sections(&mut self) -> StackSections {
        match self.body() {
            StackBody::Sections(sections) => *sections,
            other => panic!("expected sections, got {other:?}"),
        }
    }

    fn form_subject(&mut self) -> Option<String> {
        self.repository().read_with(&*self.cx, |view, _| view.stack_model().form_subject())
    }

    fn jobs_started(&mut self) -> u64 {
        self.dashboard
            .read_with(&*self.cx, |dashboard, cx| dashboard.jobs().read(cx).started_count())
    }

    fn settle(&mut self, mut done: impl FnMut(&mut Self) -> bool) -> bool {
        for _ in 0..READY_POLLS {
            if done(self) {
                return true;
            }
            sleep(READY_POLL_INTERVAL);
            self.redraw();
        }
        done(self)
    }

    fn open_stacks(&mut self) -> StackSections {
        self.show(RepositorySubview::Stacks);
        let loaded = self.settle(|mounted| matches!(mounted.body(), StackBody::Sections(_)));
        assert!(loaded, "stacks never loaded");
        self.redraw();
        self.sections()
    }

    fn select_chain(&mut self) -> StackSections {
        let sections = self.open_stacks();
        assert_eq!(sections.stacks.len(), STACKS);
        let chain = sections
            .stacks
            .iter()
            .position(|card| card.detail == copy::stack_layers_on(CHAIN_BRANCHES, TRUNK))
            .expect("unnamed chain stack");
        if !sections.stacks[chain].selected {
            self.click(&stack_row_id(chain));
            let selected = self.settle(|mounted| {
                matches!(mounted.body(), StackBody::Sections(sections)
                    if sections.stacks.get(chain).is_some_and(|card| card.selected))
            });
            assert!(selected, "chain stack never selected");
            self.redraw();
        }
        self.sections()
    }

    fn resize(&mut self) {
        self.cx.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
        self.redraw();
    }
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime, root: &tempfile::TempDir) -> Mounted<'a> {
    let data = root.path().join("state");
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    Arc::clone(&database),
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let canonical =
        tokio.block_on(session.open_repository(root.path().join("repository"))).expect("path");
    seed_stacks(tokio, &session, &canonical);
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session));
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&database),
        Arc::clone(
            ProviderEnvironment::from_store(Arc::clone(&database), SpendCaller::ManualRefresh)
                .expect("env")
                .provider(),
        ),
        data,
    );
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx)
            .with_repository(runtime, cx)
            .with_settings(database, backend, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut mounted = Mounted { shell, dashboard, cx: window_cx };
    let ready = mounted.settle(|mounted| {
        mounted.shell.read_with(&*mounted.cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        })
    });
    assert!(ready, "repository never became ready");
    mounted.resize();
    mounted
}

fn seed_stacks(tokio: &Runtime, session: &DashboardSession, canonical: &Path) {
    tokio.block_on(async {
        let listing = read_stack_panel(session, canonical.to_path_buf(), None)
            .await
            .expect("listing")
            .listing;
        let chain = listing
            .candidates
            .iter()
            .find(|candidate| candidate.stack.nodes.len() == CHAIN_BRANCHES)
            .expect("three-branch candidate");
        let adopted = adopt_candidate(
            session,
            canonical.to_path_buf(),
            chain.stack.id.as_str().to_owned(),
            None,
        )
        .await
        .expect("adopt");
        assert_eq!(adopted.nodes.len(), CHAIN_BRANCHES);
        save_stack_plan(
            session,
            canonical.to_path_buf(),
            store::StackPlanDraft {
                display_name: SIDE_STACK_NAME.to_owned(),
                layers: vec![store::StackPlanLayer {
                    id: 1,
                    branch_name: SIDE_BRANCH.to_owned(),
                    title: SIDE_BRANCH.to_owned(),
                    source: store::StackPlanLayerSource::Existing {
                        branch: SIDE_BRANCH.to_owned(),
                    },
                }],
            },
        )
        .await
        .expect("save plan");
        create_stack_from_plan(session, canonical.to_path_buf()).await.expect("create");
    });
    commit(canonical, "trunk-moved.txt");
}

fn within(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    let slack = px(TOLERANCE_PX);
    inner.left() + slack >= outer.left()
        && inner.right() <= outer.right() + slack
        && inner.top() + slack >= outer.top()
        && inner.bottom() <= outer.bottom() + slack
}

#[test]
fn the_stacks_subview_fills_its_container_at_full_hd_in_three_columns() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.open_stacks();
    let container = mounted.bounds(REPOSITORY_SUBVIEW_ID).expect("subview container");
    let panel = mounted.bounds(STACK_PANEL_SELECTOR).expect("panel");
    let tolerance = px(TOLERANCE_PX);
    assert!((panel.size.width - container.size.width).abs() <= tolerance);
    assert!((panel.size.height - container.size.height).abs() <= tolerance);
    let rail = mounted.bounds(STACK_RAIL_SELECTOR).expect("rail");
    let centre = mounted.bounds(STACK_CENTRE_SELECTOR).expect("centre");
    let side = mounted.bounds(STACK_TIMELINE_SELECTOR).expect("side");
    assert!(rail.right() <= centre.left() && centre.right() <= side.left());
    assert!(within(rail, panel) && within(centre, panel) && within(side, panel));
    assert_eq!(rail.size.width, px(theme::PANE_NAV_DEFAULT_PX));
    assert!(side.size.width > px(0.0));
    assert!(centre.size.width > rail.size.width);
}

#[test]
fn an_unnamed_stack_opens_rename_with_the_unnamed_label_as_its_subject() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.select_chain();
    assert_eq!(sections.stacks.len(), STACKS);
    mounted.click(STACK_MENU_ID);
    mounted.click(STACK_RENAME_ID);
    assert!(mounted.present(STACK_FORM_SELECTOR));
    let card = sections.stacks.iter().find(|card| card.selected).expect("selected card");
    assert_eq!(mounted.form_subject().as_deref(), Some(card.name.as_str()));
}

#[test]
fn selecting_another_stack_closes_the_rename_form() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.select_chain();
    assert_eq!(sections.stacks.len(), STACKS);
    mounted.click(STACK_MENU_ID);
    mounted.click(STACK_RENAME_ID);
    assert!(mounted.present(STACK_FORM_SELECTOR));
    let other = sections.stacks.iter().position(|card| !card.selected).expect("another stack");
    mounted.click(&stack_row_id(other));
    let closed = mounted.settle(|mounted| !mounted.present(STACK_FORM_SELECTOR));
    assert!(closed, "the rename form stayed open for the previous stack");
    assert_eq!(mounted.form_subject(), None);
}

#[test]
fn loading_stacks_shows_no_inline_notice_and_runs_as_a_background_job() {
    let root = fixture_root();
    let tokio = Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("tokio");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let (release, held) = mpsc::channel::<()>();
    tokio.spawn(async move { held.recv() });
    let started = mounted.jobs_started();
    mounted.show(RepositorySubview::Stacks);
    assert_eq!(mounted.body(), StackBody::Idle);
    for selector in [
        STACK_EMPTY_SELECTOR,
        STACK_UNAVAILABLE_SELECTOR,
        STACK_RAIL_SELECTOR,
        STACK_TABLE_SELECTOR,
    ] {
        assert!(!mounted.present(selector), "{selector} rendered while loading");
    }
    assert!(mounted.present(STACK_PANEL_SELECTOR));
    assert!(mounted.jobs_started() > started, "no background job tracked the stack load");
    drop(release);
    let loaded = mounted.settle(|mounted| matches!(mounted.body(), StackBody::Sections(_)));
    assert!(loaded, "stacks never loaded after the hold was released");
}

#[test]
fn a_missing_repository_renders_the_typed_unavailable_state_only() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.open_stacks();
    mounted.show(RepositorySubview::History);
    std::fs::rename(root.path().join("repository"), root.path().join("moved-away"))
        .expect("rename");
    mounted.show(RepositorySubview::Stacks);
    let shown = mounted.settle(|mounted| mounted.present(REPOSITORY_UNAVAILABLE_SELECTOR));
    assert!(shown, "unavailable state never rendered");
    assert!(!mounted.present(STACK_EMPTY_SELECTOR));
    assert!(!mounted.present(STACK_UNAVAILABLE_SELECTOR));
    assert!(!mounted.present(STACK_RAIL_SELECTOR));
}

#[test]
fn the_title_block_shows_name_provenance_modes_and_update_time() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.select_chain();
    let title = sections.title.expect("title block");
    let card = sections.stacks.iter().find(|card| card.selected).expect("selected card");
    assert_eq!(title.name, card.name);
    for selector in [
        STACK_TITLE_SELECTOR,
        STACK_PROVENANCE_SELECTOR,
        STACK_SUBTITLE_SELECTOR,
        STACK_UPDATED_SELECTOR,
    ] {
        assert!(mounted.present(selector), "{selector}");
    }
    for index in 0..MODE_TABS {
        assert!(mounted.present(&stack_mode_id(index)), "mode tab {index}");
    }
    let tree = StackMode::ALL.iter().position(|mode| *mode == StackMode::Tree).expect("tree");
    mounted.click(&stack_mode_id(tree));
    assert!(!mounted.present(STACK_TABLE_SELECTOR));
    mounted.click(&stack_mode_id(0));
    assert!(mounted.present(STACK_TABLE_SELECTOR));
}

#[test]
fn the_branch_table_lists_every_branch_with_all_columns() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.select_chain();
    assert_eq!(sections.table.len(), CHAIN_BRANCHES);
    assert!(mounted.present(STACK_TABLE_SELECTOR));
    for index in 0..CHAIN_BRANCHES {
        assert!(mounted.present(&stack_table_row_id(index)), "row {index}");
        for column in TABLE_COLUMNS {
            let cell = stack_table_cell_id(index, column);
            assert!(mounted.present(&cell), "row {index} column {column}");
        }
    }
    let branches: Vec<_> = sections.table.iter().map(|row| row.branch.as_str()).collect();
    assert_eq!(branches, CHAIN);
}

#[test]
fn the_inspector_describes_the_focused_branch_and_walks_the_chain() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.select_chain();
    let inspector = sections.inspector.expect("inspector");
    assert!(inspector.fields.len() >= INSPECTOR_SLUGS.len());
    assert!(mounted.present(STACK_INSPECTOR_SELECTOR));
    for slug in INSPECTOR_SLUGS {
        assert!(mounted.present(&stack_inspector_field_id(slug)), "{slug}");
    }
    assert!(mounted.present(STACK_RESTACK_SUBTREE_ID));
    assert!(mounted.present(STACK_WALK_POSITION_SELECTOR));
    let first = inspector.branch.clone();
    mounted.click(STACK_WALK_NEXT_ID);
    let walked = mounted.sections().inspector.expect("inspector after walk");
    assert_ne!(walked.branch, first);
}

#[test]
fn the_rail_rows_show_each_stack_with_its_layer_count() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.open_stacks();
    assert_eq!(sections.stacks.len(), STACKS);
    for (index, card) in sections.stacks.iter().enumerate() {
        assert!(mounted.present(&stack_row_id(index)), "row {index}");
        assert!(!card.name.is_empty() && !card.detail.is_empty(), "row {index}");
    }
    let details: Vec<_> = sections.stacks.iter().map(|card| card.detail.as_str()).collect();
    assert!(details.contains(&copy::stack_layers_on(CHAIN_BRANCHES, TRUNK).as_str()));
}

#[test]
fn applying_a_restack_lands_an_undo_entry_in_the_timeline() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let before = mounted.select_chain();
    assert!(before.restore_points.is_empty());
    assert!(mounted.present(STACK_TIMELINE_SELECTOR));
    mounted.click(STACK_MENU_ID);
    mounted.click(STACK_PREVIEW_ID);
    let previewed = mounted.settle(|mounted| mounted.present(STACK_APPLY_ID));
    assert!(previewed, "preview never arrived");
    mounted.click(STACK_APPLY_ID);
    mounted.click(STACK_CONFIRM_ID);
    let restorable = mounted.settle(|mounted| {
        matches!(mounted.body(), StackBody::Sections(sections) if !sections.restore_points.is_empty())
    });
    assert!(restorable, "no restore point after the restack");
    mounted.redraw();
    let sections = mounted.sections();
    assert!(mounted.present(&stack_restore_id(0)));
    assert!(
        sections.restore_points[0]
            .actions
            .iter()
            .any(|(_, label)| *label == copy::STACK_ACTION_RESTORE)
    );
}

#[test]
fn folding_a_lane_hides_its_descendants_until_it_is_unfolded() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sections = mounted.select_chain();
    assert!(sections.table[0].fold.as_ref().is_some_and(|fold| !fold.collapsed));
    mounted.click(&stack_lane_toggle_id(0));
    let folded = mounted.sections();
    assert_eq!(folded.table.len(), 1);
    assert!(folded.table[0].fold.as_ref().is_some_and(|fold| fold.collapsed));
    mounted.click(&stack_lane_toggle_id(0));
    assert_eq!(mounted.sections().table.len(), CHAIN_BRANCHES);
}

#[test]
fn refresh_reloads_the_panel_without_dropping_the_selection() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let before = mounted.select_chain();
    let selected = before.stacks.iter().position(|card| card.selected).expect("selected");
    let started = mounted.jobs_started();
    mounted.click(STACK_REFRESH_ID);
    let reloaded = mounted.settle(|mounted| {
        mounted.jobs_started() > started
            && matches!(mounted.body(), StackBody::Sections(sections)
                if sections.stacks.get(selected).is_some_and(|card| card.selected))
    });
    assert!(reloaded);
}

fn empty_panel_model() -> gitvane_gpui::model::StackModel {
    use gitvane_core::remote_stacks::RemoteStackReadout;
    use gitvane_core::stack_panel::StackPanelData;
    use shared_types::{StackDiscoveryState, StackListing};

    let mut model = gitvane_gpui::model::StackModel::default();
    model.set_data(
        StackPanelData {
            listing: StackListing {
                stacks: Vec::new(),
                candidates: Vec::new(),
                rejected: Vec::new(),
                discovery_state: StackDiscoveryState::Available,
            },
            operations: Vec::new(),
            recoverable_operations: Vec::new(),
            latest_operation: None,
            selected: None,
            summaries: Vec::new(),
            reconciliations: Vec::new(),
            restore_points: Vec::new(),
            remote: RemoteStackReadout::default(),
        },
        0,
    );
    model
}

fn panel_sections(model: &gitvane_gpui::model::StackModel) -> Box<StackSections> {
    match model.body(0, &[]) {
        StackBody::Sections(sections) => sections,
        other => panic!("expected sections, got {other:?}"),
    }
}

#[test]
fn an_importable_offer_enables_import_and_raises_no_attention() {
    use gitvane_core::stack_panel::StackImportOffer;
    use shared_types::{
        ForeignStackTool, STACK_SCHEMA_VERSION, Stack, StackForeignSnapshot, StackId,
        StackImportPreview, StackProvenance,
    };

    let offer = |stacks: Vec<Stack>| StackImportOffer {
        tool: ForeignStackTool::GhStack,
        preview: StackImportPreview {
            snapshot: StackForeignSnapshot {
                tool: ForeignStackTool::GhStack,
                location: String::new(),
                detected_format: String::new(),
                detected_version: String::new(),
                digest: String::new(),
            },
            stacks,
            unimportable: Vec::new(),
            membership_choices: Vec::new(),
            binding_hints: Vec::new(),
            frozen_branches: Vec::new(),
        },
    };
    let importable = Stack {
        id: StackId::new(String::from("stack")),
        repository_identity: String::new(),
        trunk_branch: String::from("main"),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: Vec::new(),
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let mut model = empty_panel_model();
    model.set_imports(vec![offer(Vec::new())]);
    assert!(!panel_sections(&model).empty.can_import);
    model.set_imports(vec![offer(Vec::new()), offer(vec![importable])]);
    let sections = panel_sections(&model);
    assert!(sections.empty.can_import);
    assert!(sections.attention.is_empty());
}

#[test]
fn an_upstream_merge_keeps_every_action_in_the_panel() {
    use gitvane_core::stack_commands::ReparentStackPlan;
    use gitvane_core::stack_panel::{StackUpstreamMergeBanner, StackUpstreamMergeCheck};
    use gitvane_gpui::model::StackAction;
    use shared_types::{StackEdge, StackMergeDetection, StackMergeKind};

    let mut model = empty_panel_model();
    model.set_upstream(StackUpstreamMergeCheck {
        banner: Some(StackUpstreamMergeBanner {
            plan: ReparentStackPlan {
                stack_id: String::from("stack"),
                edge: StackEdge {
                    child_branch: String::from("child"),
                    parent_branch: String::from("parent"),
                    fork_oid: String::new(),
                    primary: true,
                },
                upstream_branch: String::from("main"),
                recorded_parent_tip_oid: String::new(),
                detection: StackMergeDetection::Merged {
                    merge_kind: StackMergeKind::Squash,
                    matched: Vec::new(),
                },
            },
        }),
        incomplete: false,
    });
    let attention = panel_sections(&model).attention;
    assert_eq!(attention.len(), 1);
    let actions: Vec<StackAction> =
        attention[0].actions.iter().map(|(action, _)| *action).collect();
    for wanted in [
        StackAction::ReparentUpstream,
        StackAction::ToggleUpstreamReview,
        StackAction::DismissUpstream,
    ] {
        assert!(actions.contains(&wanted));
    }
}
