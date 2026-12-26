use std::rc::Rc;
use std::sync::Arc;

use crate::support;

use gitvane_gpui::element_ids::review_thread_id;
use gitvane_gpui::model::{
    AgentMarks, AnalysisState, DiffLayout, DraftPhase, OwnershipRows, PendingControls, ReviewRuns,
    ReviewSideTab, ReviewThread, ReviewThreadComment, ReviewThreadState, ReviewThreadsStatus,
    ThreadAnchor, ThreadBlock, ThreadColumn, ThreadDisplay, ThreadFilter, ThreadListIntent,
    ThreadSlot, ThreadUi, grouped_threads, thread_slot,
};
use gitvane_gpui::organisms::{CommitList, ReviewSide, review_side_pane};
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{App, Context, ListAlignment, ListState, ScrollHandle, TestAppContext, Window, div, px};
use shared_types::DiffSide;

#[path = "../../store/tests/support/bus_seed.rs"]
mod bus_seed;

const LONG_REVIEW: usize = 200;

fn block(slot: Option<ThreadSlot>) -> ThreadBlock {
    ThreadBlock {
        id: 0,
        thread: Arc::new(ReviewThread {
            id: None,
            root_comment_id: None,
            can_reply: None,
            can_resolve: None,
            state: ReviewThreadState::Unresolved,
            location: "a.rs:3".into(),
            path: Some("a.rs".to_owned()),
            line: Some(3),
            outdated: false,
            anchor: slot.map(|slot| ThreadAnchor { path: "a.rs".to_owned(), slot }),
            hunk: None,
            hunk_emphases: Vec::new(),
            raw_original: None,
            comments: Vec::new(),
        }),
        open: true,
        grouped: false,
        rows: 4,
        truncated: false,
        view: ThreadDisplay::default(),
    }
}

fn line(side: DiffSide) -> Option<ThreadSlot> {
    Some(ThreadSlot::spanning(side, 3, 3))
}

#[test]
fn split_threads_stay_in_their_own_column() {
    assert_eq!(block(line(DiffSide::Old)).column(DiffLayout::Split), ThreadColumn::Old);
    assert_eq!(block(line(DiffSide::New)).column(DiffLayout::Split), ThreadColumn::New);
    assert_eq!(block(Some(ThreadSlot::File)).column(DiffLayout::Split), ThreadColumn::Full);
    assert_eq!(block(line(DiffSide::Old)).column(DiffLayout::Unified), ThreadColumn::Full);
    assert_eq!(block(line(DiffSide::New)).column(DiffLayout::Unified), ThreadColumn::Full);
}

fn listed_thread(state: ReviewThreadState, outdated: bool) -> Arc<ReviewThread> {
    let mut thread = Arc::unwrap_or_clone(block(None).thread);
    thread.state = state;
    thread.outdated = outdated;
    Arc::new(thread)
}

fn listed(threads: &[Arc<ReviewThread>], ui: &ThreadUi) -> Vec<usize> {
    grouped_threads(threads, ui)
        .flat_map(|group| group.members.into_iter().map(|(index, _)| index))
        .collect()
}

#[test]
fn thread_filters_combine_and_expand_all_reaches_only_listed_threads() {
    let threads = [
        listed_thread(ReviewThreadState::Unresolved, false),
        listed_thread(ReviewThreadState::Resolved, true),
        listed_thread(ReviewThreadState::Resolved, false),
    ];
    let mut ui = ThreadUi::default();

    ui.apply(ThreadListIntent::Filter(ThreadFilter::Resolved), &threads);
    ui.apply(ThreadListIntent::Filter(ThreadFilter::Outdated), &threads);
    ui.apply(ThreadListIntent::SetOpen(true), &threads);

    assert_eq!(listed(&threads, &ui), [1]);
    assert!(ui.is_open(&threads[1], 1));
    assert!(!ui.is_open(&threads[2], 2));
    assert_eq!(thread_slot(&threads, &ui, 2, false), None);

    ui.apply(ThreadListIntent::ClearFilters, &threads);
    ui.apply(ThreadListIntent::SetOpen(false), &threads);

    assert_eq!(listed(&threads, &ui), [0, 1, 2]);
    assert!(threads.iter().enumerate().all(|(index, thread)| !ui.is_open(thread, index)));
}

#[test]
fn mine_compares_the_author_with_the_account_when_the_host_sends_no_authorship() {
    let mut thread = Arc::unwrap_or_clone(listed_thread(ReviewThreadState::Unresolved, false));
    thread.comments = vec![ReviewThreadComment {
        node_id: None,
        kind: None,
        author: "Ada".into(),
        picture: None,
        bot: false,
        association: None,
        created_at: "".into(),
        edited: false,
        body: "".into(),
        segments: Vec::new(),
        reactions: Vec::new(),
        minimized: None,
        permissions: None,
        review_state: None,
        viewer_can_dismiss: false,
    }];
    let mut ui = ThreadUi::default();

    assert!(!ui.matches(ThreadFilter::Mine, &thread));
    ui.set_viewer(Some("ada".to_owned()));
    assert!(ui.matches(ThreadFilter::Mine, &thread));
    ui.set_viewer(Some("grace".to_owned()));
    assert!(!ui.matches(ThreadFilter::Mine, &thread));
}

#[test]
fn state_filters_keep_a_conversation_comment_listed() {
    let threads = [
        listed_thread(ReviewThreadState::Unresolved, false),
        listed_thread(ReviewThreadState::Conversation, false),
    ];
    for filter in [ThreadFilter::Open, ThreadFilter::Outdated, ThreadFilter::Resolved] {
        let mut ui = ThreadUi::default();

        ui.apply(ThreadListIntent::Filter(filter), &threads);

        assert!(ui.shows(&threads[1]), "{filter:?}");
    }
}

struct ThreadsHost {
    threads: Vec<Arc<ReviewThread>>,
    thread_ui: ThreadUi,
    list: ListState,
    ownership: OwnershipRows,
}

impl Render for ThreadsHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = ReviewSide {
            notes: None,
            tab: ReviewSideTab::Threads,
            threads: &self.threads,
            thread_ui: &self.thread_ui,
            list: &self.list,
            threads_status: ReviewThreadsStatus::Loaded,
            pending_review: None,
            confirming_pending_delete: false,
            pending_busy: false,
            pending_stale: false,
            checks: &[],
            checks_empty: "",
            check_runs: &[],
            now_seconds: 0,
            ci: None,
            pending: &[],
            pending_phase: DraftPhase::default(),
            pending_controls: PendingControls {
                recovery: None,
                discard_armed: false,
                busy: false,
                discardable: false,
            },
            pending_edit: None,
            analysis: None,
            group_files: &[],
            selected_file: None,
            analysis_state: &AnalysisState::Idle,
            ownership: &self.ownership,
            runs: &ReviewRuns::default(),
            commits: CommitList {
                unsynced: false,
                listed: None,
                shown: None,
                head: None,
                checks: &[],
                marks: &AgentMarks::default(),
                open_run: Rc::new(|_, _| {}),
                scroll: &ScrollHandle::new(),
                focus: &cx.focus_handle(),
                cursor: None,
                now_seconds: 0,
            },
        };
        div().flex().size_full().child(review_side_pane(
            theme::REVIEW_SIDE_DEFAULT_WIDTH_PX,
            &side,
            div().into_any_element(),
            &(Rc::new(|_, _: &mut App| {}) as _),
        ))
    }
}

#[gpui::test]
fn an_off_screen_review_thread_is_not_rendered(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    support::install_shortcuts(cx);
    let thread = block(line(DiffSide::New)).thread;
    let (_, window) = cx.add_window_view(move |_, _| ThreadsHost {
        threads: vec![thread; LONG_REVIEW],
        thread_ui: ThreadUi::default(),
        list: ListState::new(0, ListAlignment::Top, px(theme::LIST_OVERDRAW_PX)).measure_all(),
        ownership: OwnershipRows::default(),
    });
    support::redraw(window);
    support::redraw(window);
    let row = |index| review_thread_id(index).to_string();
    assert!(support::bounds(window, row(0)).is_some());
    assert!(support::bounds(window, row(LONG_REVIEW - 1)).is_none());
}

#[test]
fn resolved_lfs_lines_have_no_anchors_marks_or_inline_threads() {
    use gitvane_gpui::model::{Anchoring, DiffEffect, DiffModel, DiffRow, LineAnchor, RangeSource};
    use shared_types::{DiffBlob, DiffLineOrigin, DiffTarget, LfsBlobStatus};

    let mut file = crate::diff_support::file(
        "a.rs",
        vec![shared_types::DiffHunk {
            selection: None,
            header: "@@ -1,2 +1,2 @@".to_owned(),
            old_start: 1,
            old_lines: 2,
            new_start: 1,
            new_lines: 2,
            lines: vec![
                crate::diff_support::numbered_line(DiffLineOrigin::Context, 1),
                crate::diff_support::numbered_line(DiffLineOrigin::Deletion, 2),
                crate::diff_support::numbered_line(DiffLineOrigin::Addition, 2),
            ],
        }],
    );
    file.new_blob = Some(DiffBlob {
        working: None,
        oid: Some("blob".to_owned()),
        bytes: 16,
        lfs: Some(LfsBlobStatus::Found { size: 16 }),
    });
    let thread = block(Some(ThreadSlot::spanning(DiffSide::New, 2, 2))).thread;
    let mark = thread.anchor.clone().unwrap();
    for layout in [DiffLayout::Unified, DiffLayout::Split] {
        let mut model = DiffModel::default();
        model.set_layout(layout);
        model.set_anchoring(Anchoring::Commenting);
        let generation = model.begin("review");
        assert_eq!(model.apply(generation, Ok(vec![file.clone()])), DiffEffect::Applied);
        model.set_threads(vec![Arc::clone(&thread)]);
        model.set_draft_marks(vec![mark.clone()]);
        model.set_revealed(Some(mark.clone()));
        let rows = model.visible(0..model.len());
        let lines: Vec<_> = rows
            .iter()
            .flat_map(|row| match row {
                DiffRow::Unified(view) => vec![view],
                DiffRow::Split { old, new } => old.iter().chain(new.iter()).collect(),
                _ => Vec::new(),
            })
            .collect();
        assert!(lines.len() >= 3);
        for view in lines {
            assert!(view.anchor.is_none());
            assert!(!model.draft_marked(view, None));
        }
        let hunk = rows.iter().position(|row| matches!(row, DiffRow::Hunk { .. })).unwrap();
        let thread_row = model.thread_row(0).unwrap();
        assert!(thread_row < hunk);
        let DiffRow::Thread { block, .. } = &rows[thread_row] else { panic!("thread row") };
        assert!(block.grouped);
        assert_eq!(block.column(layout), ThreadColumn::Full);
        assert!(!rows.iter().any(|row| matches!(row, DiffRow::OutdatedHeading { .. })));
        assert!(model.range_lines(LineAnchor { file: 0, hunk: 0, index: 2 }).is_none());
        assert!(model.revert_operation(&DiffTarget::WorkdirToIndex, 0, 0).is_none());
        assert!(model.new_side_lines("a.rs", 2, 2).is_none());
        let jump = model.reveal_line("a.rs", DiffSide::New, 2).unwrap();
        assert!(matches!(model.visible(jump..jump + 1), [DiffRow::File(_)]));
    }
}

#[derive(Clone)]
struct ReviewNavigation {
    shell: gpui::Entity<gitvane_gpui::views::AppShell>,
    review: gpui::Entity<gitvane_gpui::views::ReviewView>,
    common: std::path::PathBuf,
}

struct AgentThreadHost {
    block: ThreadBlock,
    opened: Rc<std::cell::RefCell<Vec<gitvane_gpui::organisms::ThreadIntent>>>,
    navigation: Option<ReviewNavigation>,
}

impl Render for AgentThreadHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.opened.borrow().is_empty()
            && let Some(navigation) = &self.navigation
        {
            return div().size_full().child(navigation.shell.clone());
        }
        let destination = self
            .block
            .thread
            .comments
            .first()
            .and_then(|comment| comment.node_id.as_ref())
            .and_then(|id| self.block.view.agent_threads.get(id))
            .and_then(|bridge| Some((bridge.receiving_run?, bridge.thread_id.clone())));
        let opened = self.opened.clone();
        let navigation = self.navigation.clone();
        let host = cx.entity();
        let action: gitvane_gpui::organisms::ThreadAction = Rc::new(move |intent, cx| {
            opened.borrow_mut().push(intent);
            if matches!(intent, gitvane_gpui::organisms::ThreadIntent::OpenAgentThread(_))
                && let (Some(navigation), Some((run, thread))) = (&navigation, &destination)
            {
                navigation.review.update(cx, |_, cx| {
                    cx.emit(gitvane_gpui::views::ReviewEvent::OpenAgentRun {
                        common: navigation.common.clone(),
                        run: *run,
                        thread: Some(thread.clone()),
                    })
                });
            }
            host.update(cx, |_, cx| cx.notify());
        });
        div()
            .w(px(theme::REVIEW_SIDE_MIN_WIDTH_PX))
            .debug_selector(|| "agent-comment-column".to_owned())
            .child(gitvane_gpui::organisms::inline_thread(&self.block, Some(&action), None))
    }
}

#[gpui::test]
fn a_sent_review_comment_opens_its_agent_thread_only_with_a_receiving_run(cx: &mut TestAppContext) {
    use gitvane_gpui::element_ids::{ThreadControl, thread_control_id};
    use gitvane_gpui::model::CommentRef;
    use gitvane_gpui::organisms::ThreadIntent;
    use shared_types::agent_bus::{BusPrincipalId, BusReviewBridge, BusThreadId};
    cx.update(gpui_component::init);
    support::install_shortcuts(cx);
    let thread = own_thread();
    let threads = vec![Arc::new(thread)];
    let mut ui = ThreadUi::default();
    let mut bridge = BusReviewBridge {
        duplicate: false,
        held: false,
        principal_id: BusPrincipalId("review".to_owned()),
        thread_id: BusThreadId("review-thread".to_owned()),
        review_ref: "review-7".to_owned(),
        receiving_run: None,
    };
    ui.bridge_comment("comment-7".to_owned(), bridge.clone());
    let mut row = block(line(DiffSide::New));
    row.thread = threads[0].clone();
    row.view = ui.view(0, &threads[0]);
    let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = opened.clone();
    let (host, window) =
        cx.add_window_view(move |_, _| AgentThreadHost { block: row, opened, navigation: None });
    support::redraw(window);
    let button = thread_control_id(false, 0, 0, ThreadControl::OpenAgentThread).to_string();
    assert!(support::bounds(window, button.clone()).is_none());
    let send = thread_control_id(false, 0, 0, ThreadControl::SendToAgent).to_string();
    let send_bounds = support::bounds(window, send.clone()).expect("send button before outcome");
    bridge.receiving_run = Some(shared_types::AgentRunId::generate().expect("run"));
    ui.bridge_comment("comment-7".to_owned(), bridge);
    ui = ui.carried_over(&threads, &threads);
    host.update(window, |host, cx| {
        host.block.view = ui.view(0, &threads[0]);
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(support::bounds(window, send).expect("send button after outcome"), send_bounds);
    let column = support::bounds(window, "agent-comment-column".to_owned()).expect("300px column");
    assert_eq!(column.size.width, px(theme::REVIEW_SIDE_MIN_WIDTH_PX));
    let controls = [
        ThreadControl::Edit,
        ThreadControl::Apply,
        ThreadControl::Minimize,
        ThreadControl::Delete,
        ThreadControl::OpenAgentThread,
        ThreadControl::SendToAgent,
    ];
    let rendered: Vec<_> = controls
        .into_iter()
        .map(|control| {
            support::bounds(window, thread_control_id(false, 0, 0, control).to_string())
                .expect("reachable action")
        })
        .collect();
    assert!(rendered.len() >= threads[0].comments.len());
    for control in &rendered {
        assert!(control.origin.x >= column.origin.x);
        assert!(control.right() <= column.right());
        assert_eq!(control.origin.y, rendered[0].origin.y);
        assert!(control.size.height <= px(theme::ROW_H_DENSE_PX));
    }
    crate::click_support::click(window, button);
    assert_eq!(
        *recorded.borrow(),
        vec![ThreadIntent::OpenAgentThread(CommentRef { thread: 0, comment: 0 })]
    );
}

fn own_thread() -> ReviewThread {
    use gitvane_gpui::model::ReviewThreadComment;
    let mut thread = (*block(line(DiffSide::New)).thread).clone();
    thread.comments.push(ReviewThreadComment {
        node_id: Some("comment-7".to_owned()),
        kind: Some(shared_types::provider::ProviderCommentKind::ReviewThreadComment),
        author: "You".into(),
        picture: None,
        bot: false,
        association: None,
        created_at: "now".into(),
        edited: false,
        body: "Please change this".into(),
        segments: vec![gitvane_gpui::model::BodySegment::Suggestion {
            original: vec!["old".to_owned()],
            suggested: vec!["new".to_owned()],
            original_emphases: Vec::new(),
            suggested_emphases: Vec::new(),
        }],
        reactions: Vec::new(),
        minimized: None,
        permissions: Some(shared_types::provider::ProviderCommentPermissions {
            update: true,
            delete: true,
            react: true,
            minimize: true,
            unminimize: false,
            did_author: true,
        }),
        review_state: None,
        viewer_can_dismiss: false,
    });
    thread.raw_original = Some(vec!["old".to_owned()]);
    thread
}

#[test]
fn open_agent_thread_shows_agents_on_the_filtered_bus_panel() {
    use gitvane_core::provider_environment::ProviderEnvironment;
    use gitvane_gpui::element_ids::{
        AGENT_BUS_ALL_THREADS_ID, AGENT_BUS_PANEL_SELECTOR, AGENTS_VIEW_SELECTOR, ThreadControl,
        thread_control_id,
    };
    use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
    use gitvane_gpui::managed::ManagedBackend;
    use gitvane_gpui::messages::MessageCentre;
    use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
    use gitvane_gpui::views::{AgentsView, AppShell, DashboardEvent, DashboardView, ReviewView};
    use gpui::AppContext;
    use providers::transport::SpendCaller;
    use workspace_runtime::agent_bus::BusService;
    let mut single = TestAppContext::single();
    let cx = &mut single;
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    support::install_shortcuts(cx);
    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let directory = tempfile::tempdir().expect("directory");
    crate::git_fixture::git(directory.path(), &["init", "--quiet", "repository"]);
    let data = directory.path().join("data");
    let store = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = support::open_session(&tokio, store.clone());
    let repository = tokio
        .block_on(session.open_repository(directory.path().join("repository")))
        .expect("repository");
    let common =
        git_engine::repository_identity(repository.to_str().expect("path")).expect("common");
    let run = shared_types::AgentRunId::generate().expect("run");
    let seed = bus_seed::BusSeed::open(&data).expect("seed");
    let mut record = bus_seed::StoredAgentRun::running(&run.to_hex(), "owner", 1, None);
    record.repository_id = common.to_str().expect("common path").to_owned();
    record.lease_id = None;
    record.lease_fence = None;
    record.owner_instance_id = None;
    seed.put_run(&record).expect("run");
    seed.put_principal(&bus_seed::StoredBusPrincipal::agent_run(&run.to_hex(), None, 1))
        .expect("principal");
    seed.put_accepting_mailbox(&run.to_hex(), 1).expect("mailbox");
    let bus = BusService::new(store.bus().expect("bus"));
    tokio.block_on(bus.register_gui_human()).expect("human");
    let (bridge, failure) = tokio
        .block_on(bus.bridge_review_comment(
            "review-7".to_owned(),
            "comment-7".to_owned(),
            "Please change this".to_owned(),
            Ok(vec![run]),
        ))
        .expect("bridge");
    assert!(failure.is_none());
    assert_eq!(bridge.receiving_run, Some(run));
    let conversation = tokio.block_on(bus.gui_run_conversation(run, None)).expect("conversation");
    assert_eq!(conversation.rows.len(), 1);
    assert_eq!(conversation.rows[0].message.thread_id, bridge.thread_id);
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session.clone());
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session).with_bus(bus);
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
    let agents_slot = Rc::new(std::cell::RefCell::new(None));
    let captured = agents_slot.clone();
    let _agents_observer = cx.update(|cx| {
        cx.observe_new::<AgentsView>(move |_, _, cx| {
            *captured.borrow_mut() = Some(cx.entity());
        })
    });
    let review_slot = Rc::new(std::cell::RefCell::new(None));
    let captured = review_slot.clone();
    let _review_observer = cx.update(|cx| {
        cx.observe_new::<ReviewView>(move |_, _, cx| {
            *captured.borrow_mut() = Some(cx.entity());
        })
    });
    let shell = cx.new(|cx| {
        AppShell::new(dashboard.clone(), messages, cx)
            .with_repository(runtime, cx)
            .with_settings(store, backend, cx)
    });
    let loaded = agents_slot.borrow_mut().take().expect("agents view");
    let thread = Arc::new(own_thread());
    let mut ui = ThreadUi::default();
    ui.bridge_comment("comment-7".to_owned(), bridge);
    let mut row = block(line(DiffSide::New));
    row.view = ui.view(0, &thread);
    row.thread = thread;
    let (host, window) = cx.add_window_view(move |_, _| AgentThreadHost {
        block: row,
        opened: Rc::new(std::cell::RefCell::new(Vec::new())),
        navigation: None,
    });
    dashboard.update(window, |_, cx| cx.emit(DashboardEvent::Opened(repository)));
    crate::repository_mount::wait_until(window, "repository tab did not open", |window| {
        shell.read_with(&*window, |shell, _| shell.repository_view().is_some())
    });
    dashboard.update(window, |_, cx| {
        cx.emit(DashboardEvent::ShowReview(Box::new(crate::review_verdict_before_status::target())))
    });
    crate::repository_mount::wait_until(window, "review view did not open", |_| {
        review_slot.borrow().is_some()
    });
    let review = review_slot.borrow_mut().take().expect("review view");
    host.update(window, |host, cx| {
        host.navigation = Some(ReviewNavigation { shell, review, common });
        cx.notify();
    });
    crate::repository_mount::wait_until(window, "agent runs did not load", |window| {
        loaded.read_with(&*window, |view, _| matches!(view.run_rows(), gitvane_gpui::model::SourceState::Ready(rows) if !rows.is_empty()))
    });
    support::redraw(window);
    crate::click_support::click(
        window,
        thread_control_id(false, 0, 0, ThreadControl::OpenAgentThread).to_string(),
    );
    crate::repository_mount::wait_until(window, "agent bus did not open", |window| {
        support::bounds(window, AGENT_BUS_PANEL_SELECTOR.to_owned()).is_some()
    });
    assert!(support::bounds(window, AGENTS_VIEW_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, AGENT_BUS_ALL_THREADS_ID.to_owned()).is_some());
}
