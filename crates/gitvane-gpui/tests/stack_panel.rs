use providers::transport::SpendCaller;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::stack_panel::{
    adopt_candidate, create_stack_from_plan, read_stack_panel, save_stack_plan,
};
use gitvane_gpui::element_ids::{
    STACK_APPLY_ID, STACK_CONFIRM_ID, STACK_MENU_ID, STACK_PREVIEW_ID,
    STACK_RESTORE_EMPTY_SELECTOR, STACK_TIMELINE_SELECTOR, STACK_TITLE_SELECTOR,
    stack_inspector_field_id, stack_restore_id, stack_row_id, stack_table_row_id,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{RepositorySubview, StackBody, StackSections};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{
    AppContext, Bounds, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::DashboardSession;

use crate::click_support;
use crate::git_fixture::git;
use crate::support;

const READY_POLLS: usize = 200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const WINDOW_WIDTH_PX: f32 = 1920.0;
const WINDOW_HEIGHT_PX: f32 = 1080.0;
const STACK_CENTRE_SCROLL_WINDOW_HEIGHT_PX: f32 = 380.0;
const DETAILS_EDGE_PX: f32 = 8.0;
const STACK_DETAILS_SCROLL_WINDOW_HEIGHT_PX: f32 = 600.0;
const STACK_DETAILS_SCROLL_LINES: f32 = -200.0;
const CHAIN: [&str; 3] = ["feat-a", "feat-b", "feat-c"];
const SIDE_BRANCH: &str = "side";
const SIDE_STACK_NAME: &str = "Side work";
const TRUNK: &str = "main";
const CHAIN_BRANCHES: usize = 3;
const STACKS: usize = 2;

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
    cx: &'a mut VisualTestContext,
    chain: usize,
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

    fn select_chain(&mut self) {
        self.show(RepositorySubview::Stacks);
        let selector = stack_row_id(self.chain);
        assert!(self.settle(|mounted| mounted.present(&selector)), "stacks never loaded");
        self.click(&selector);
        assert!(
            self.settle(|mounted| {
                mounted.present(STACK_TIMELINE_SELECTOR)
                    && mounted.present(&stack_table_row_id(CHAIN_BRANCHES - 1))
            }),
            "chain stack never selected"
        );
    }

    fn resize(&mut self) {
        self.cx.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
        self.redraw();
    }
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime, root: &tempfile::TempDir) -> Mounted<'a> {
    let data = root.path().join("state");
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = crate::support::open_session(tokio, Arc::clone(&database));
    let canonical =
        tokio.block_on(session.open_repository(root.path().join("repository"))).expect("path");
    let chain = seed_stacks(tokio, &session, &canonical);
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
    let mut mounted = Mounted { shell, cx: window_cx, chain };
    let ready = mounted.settle(|mounted| {
        mounted.shell.read_with(&*mounted.cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        })
    });
    assert!(ready, "repository never became ready");
    mounted.resize();
    mounted
}

fn seed_stacks(tokio: &Runtime, session: &DashboardSession, canonical: &Path) -> usize {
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
    let listing = tokio
        .block_on(read_stack_panel(session, canonical.to_path_buf(), None))
        .expect("seeded listing")
        .listing;
    assert_eq!(listing.stacks.len(), STACKS);
    listing
        .stacks
        .iter()
        .position(|stack| stack.nodes.len() == CHAIN_BRANCHES)
        .expect("three-branch stack")
}

#[test]
fn applying_a_restack_lands_an_undo_entry_in_the_timeline() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.select_chain();
    assert!(mounted.present(STACK_RESTORE_EMPTY_SELECTOR));
    assert!(mounted.present(STACK_TIMELINE_SELECTOR));
    mounted.click(STACK_MENU_ID);
    mounted.click(STACK_PREVIEW_ID);
    let previewed = mounted.settle(|mounted| mounted.present(STACK_APPLY_ID));
    assert!(previewed, "preview never arrived");
    mounted.click(STACK_APPLY_ID);
    mounted.click(STACK_CONFIRM_ID);
    assert!(
        mounted.settle(|mounted| mounted.present(&stack_restore_id(0))),
        "no restore point after the restack"
    );
}

#[test]
fn scrolling_stack_details_leaves_the_rail_and_centre_in_place() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.select_chain();
    mounted
        .cx
        .simulate_resize(size(px(WINDOW_WIDTH_PX), px(STACK_DETAILS_SCROLL_WINDOW_HEIGHT_PX)));
    mounted.redraw();
    let rail_selector = stack_row_id(mounted.chain);
    let centre_selector = stack_table_row_id(CHAIN_BRANCHES - 1);
    let detail_selector = stack_inspector_field_id("state");
    let rail_before = mounted.bounds(&rail_selector).expect("rail row before scroll");
    let centre_before = mounted.bounds(&centre_selector).expect("centre row before scroll");
    let detail_before = mounted.bounds(&detail_selector).expect("detail field before scroll");
    let details = mounted.bounds(STACK_TIMELINE_SELECTOR).expect("details column");
    mounted.cx.simulate_event(ScrollEvent {
        position: details.origin + point(px(DETAILS_EDGE_PX), px(DETAILS_EDGE_PX)),
        delta: ScrollDelta::Lines(point(0.0, STACK_DETAILS_SCROLL_LINES)),
        ..Default::default()
    });
    mounted.redraw();
    mounted.cx.executor().advance_clock(Duration::from_millis(16));
    mounted.redraw();
    let rail_after = mounted.bounds(&rail_selector).expect("rail row after scroll");
    let centre_after = mounted.bounds(&centre_selector).expect("centre row after scroll");
    let detail_after = mounted.bounds(&detail_selector).expect("detail field after scroll");
    assert_eq!(rail_after, rail_before, "scrolling the details column moved the rail");
    assert_eq!(centre_after, centre_before, "scrolling the details column moved the centre");
    assert_ne!(
        detail_after.origin.y, detail_before.origin.y,
        "scrolling the details column did not move its own content"
    );
    mounted.click(&stack_table_row_id(0));
    let other_branch = mounted.bounds(&detail_selector).expect("detail field of another branch");
    assert_eq!(
        other_branch.origin.y, detail_before.origin.y,
        "the details did not start at the top"
    );
    mounted.cx.simulate_resize(size(px(WINDOW_WIDTH_PX), px(STACK_CENTRE_SCROLL_WINDOW_HEIGHT_PX)));
    mounted.redraw();
    let title = mounted.bounds(STACK_TITLE_SELECTOR).expect("stack title");
    let first_row = mounted.bounds(&stack_table_row_id(0)).expect("first centre row");
    let centre_row = mounted.bounds(&centre_selector).expect("centre row before its own scroll");
    mounted.cx.simulate_event(ScrollEvent {
        position: first_row.center(),
        delta: ScrollDelta::Lines(point(0.0, STACK_DETAILS_SCROLL_LINES)),
        ..Default::default()
    });
    mounted.redraw();
    mounted.cx.executor().advance_clock(Duration::from_millis(16));
    mounted.redraw();
    let scrolled = mounted.bounds(&centre_selector).expect("centre row after its own scroll");
    assert!(scrolled.origin.y < centre_row.origin.y, "the centre column did not scroll");
    assert_eq!(mounted.bounds(STACK_TITLE_SELECTOR), Some(title), "the header moved");
}

fn panel_model(
    remote: gitvane_core::remote_stacks::RemoteStackReadout,
) -> gitvane_gpui::model::StackModel {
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
            remote,
        },
        0,
    );
    model
}

fn panel_sections(model: &gitvane_gpui::model::StackModel) -> Box<StackSections> {
    match model.body(0, &[], false, None) {
        StackBody::Sections(sections) => sections,
        other => panic!("expected sections, got {other:?}"),
    }
}

#[test]
fn an_upstream_merge_keeps_every_action_in_the_panel() {
    use gitvane_core::stack_commands::ReparentStackPlan;
    use gitvane_core::stack_panel::{StackUpstreamMergeBanner, StackUpstreamMergeCheck};
    use gitvane_gpui::model::StackAction;
    use shared_types::{StackEdge, StackMergeDetection, StackMergeKind};

    let mut model = panel_model(Default::default());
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

struct CandidateHost {
    model: gitvane_gpui::model::StackModel,
    actions: Rc<std::cell::RefCell<Vec<gitvane_gpui::model::StackAction>>>,
}

impl gpui::Render for CandidateHost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gitvane_gpui::organisms::{StackCards, StackMarks, StackSide, StackTree, stack_panel};

        let actions = Rc::clone(&self.actions);
        let on_action: gitvane_gpui::organisms::StackHandler =
            Rc::new(move |action, _| actions.borrow_mut().push(action));
        let ring = Default::default();
        let side = StackSide {
            marks: StackMarks { marks: &Default::default(), open_run: Rc::new(|_, _| {}) },
            tree: StackTree { handle: cx.focus_handle(), on_key: Rc::new(|_, _| {}) },
            cards: StackCards {
                on_hover: Rc::new(|_, _, _, _| {}),
                links: gitvane_gpui::molecules::TitleLinks {
                    prefixes: Rc::default(),
                    provider_path: None,
                    on_open: Rc::new(|_, _, _, _| {}),
                    on_hover: Rc::new(|_, _, _, _| {}),
                },
                on_dismiss: Rc::new(|_| {}),
                focus: (&ring, &**cx),
            },
            card_host: None,
            layout: &gitvane_gpui::model::SplitLayout::new(
                gitvane_gpui::model::SplitSide::Inspector,
            ),
            on_intent: Rc::new(|_, _| {}),
            handle: None,
            pull_request: None,
        };
        let body = self.model.body(0, &[], false, None);
        stack_panel(&body, None, None, false, None, side, &on_action)
    }
}

#[test]
fn a_candidates_pull_request_number_asks_for_that_pull_request() {
    use gitvane_core::remote_stacks::{RemoteStack, RemoteStackBranch, RemoteStackReadout};

    const NUMBER: i32 = 578;
    let branch = RemoteStackBranch {
        branch_name: SIDE_BRANCH.to_owned(),
        number: NUMBER,
        title: SIDE_BRANCH.to_owned(),
        author: None,
    };
    let stack = RemoteStack { trunk_branch: TRUNK.to_owned(), branches: vec![branch] };
    let readout = RemoteStackReadout { remote_name: None, stacks: vec![stack], gap: None };
    let model = panel_model(readout);
    let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&actions);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_host, window) = cx.add_window_view(move |_, _| CandidateHost { model, actions: seen });
    support::redraw(window);
    let selector = gitvane_gpui::element_ids::stack_candidate_number_id(0, NUMBER).to_string();
    let bounds = support::bounds(window, selector).expect("candidate number rendered");

    window.simulate_click(bounds.center(), gpui::Modifiers::default());

    let asked = vec![gitvane_gpui::model::StackAction::ShowPullRequest(578)];
    assert_eq!(*actions.borrow(), asked);
}

#[test]
fn a_stack_gap_says_nothing_while_the_keychain_question_is_open() {
    use gitvane_core::remote_stacks::RemoteStackGap;
    use gitvane_core::repository_pull_requests::NotLinkedReason;
    use gitvane_gpui::model::remote_stack_notice;

    let unread = RemoteStackGap::CacheNotSynced;
    assert!(remote_stack_notice(&unread, true).is_none());
    assert!(remote_stack_notice(&unread, false).is_some());
    assert!(remote_stack_notice(&RemoteStackGap::AmbiguousRemotes, true).is_some());
    let no_account = RemoteStackGap::Unlinked(NotLinkedReason::UnconnectedHost);
    assert!(remote_stack_notice(&no_account, false).is_none());
}
