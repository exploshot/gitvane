use gitvane_core::new_pull_request::{HeadState, PullRequestOffer};
use gitvane_core::pull_request_text::{PullRequestText, TextWrite};
use gitvane_core::repository_pull_requests::RepositoryPullRequests;
use gitvane_gpui::atoms::{ActionHandler, ClickHandler};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    KEY_DOWN, REPO_PR_SEARCH_ID, SCROLLBAR_OVERLAY_SELECTOR, repo_pr_query_suggestion_id,
};
use gitvane_gpui::model::{
    AccountViews, CiInsightsBody, PullRequestRowView, PullRequestStateFilter,
    RepositoryOfflineMarks, RepositoryPullRequestsBody, RepositoryPullRequestsModel, ReviewBucket,
    ReviewVerdict, SavedField, SavedKind, SavedPullRequests, Suggestion, qualifier_names,
};
use gitvane_gpui::model::{
    NewPullRequestAction, NewPullRequestForm, PullRequestTextAction, PullRequestTextForm,
    TextTarget,
};
use gitvane_gpui::molecules::{QueryBoxActions, QueryBoxProps, pr_query_box};
use gitvane_gpui::organisms::{PullRequestRows, SavedHandler, pull_request_browser};
use gpui::{
    App, Context, IntoElement, Render, ScrollHandle, TestAppContext, Window, div, prelude::*,
};
use pull_request_support::{FULL_PATH, NOW, pull_request};
use shared_types::StaleRemoteUrl;
use shared_types::pr_query::{PrQuery, PrQueryRange, PrQueryReview, PrQueryState};
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{
    PrReviewDecision, PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
    PullRequestReviewerDisplayState,
};
use shared_types::saved_pr_view_ipc::{SavedPrViewDto, SavedPrViewOrigin};
use std::collections::HashSet;
use std::rc::Rc;

use crate::pull_request_support;
use crate::support;

const NUMBER_FIRST: i32 = 7;
const NUMBER_SECOND: i32 = 9;
const STALE_FROM: &str = "octo/old";
const VIEW_AUTHOR: &str = "octocat";
const OWN_VIEW: &str = "mine here";
const SECONDS_PER_DAY: i64 = 86_400;

const DAY_START: i64 = 1_704_067_200;

const MIN_SAVED_CASES: usize = 30;
const EXPECTED_ROWS: usize = 2;
const MANY_SUGGESTIONS: usize = 60;
const SEARCH_TOP_PX: f32 = 80.0;
const SEARCH_HEIGHT_PX: f32 = 32.0;
const FIRST_KEY: u64 = 7;
const REREQUESTED_REVIEWER: &str = "reviewer";
const BLOCKING_REVIEWER: &str = "blocker";
const REVIEW_REQUIRED_QUERY: &str = "review:required";

fn load(model: &mut RepositoryPullRequestsModel, loaded: &RepositoryPullRequests) {
    let generation = model.begin_load();
    model.apply_loaded(generation, loaded, NOW).expect("load applies");
}

fn linked(truncated: bool, stale: bool) -> RepositoryPullRequests {
    let mut listing = pull_request_support::linked_listing(vec![
        pull_request(NUMBER_FIRST, true),
        pull_request(NUMBER_SECOND, false),
    ]);
    listing.stale_remote_url = stale.then(|| StaleRemoteUrl {
        remote_full_path: STALE_FROM.to_owned(),
        current_full_path: FULL_PATH.to_owned(),
    });
    listing.page.truncated = truncated;
    RepositoryPullRequests::Linked(Box::new(listing))
}

#[test]
fn a_superseded_load_cannot_overwrite_a_newer_one() {
    let mut model = RepositoryPullRequestsModel::default();
    let older = model.begin_load();
    let newer = model.begin_load();
    model.apply_loaded(newer, &RepositoryPullRequests::Local(Vec::new()), NOW).expect("newer");
    model.apply_loaded(older, &linked(false, false), NOW).expect("older ignored");
    assert!(matches!(model.body(), Some(RepositoryPullRequestsBody::Local(_))));
    model.fail_load(older);
    assert!(model.body().is_some());
}

#[test]
fn a_row_still_opens_after_a_failed_reload() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    let reload = model.begin_load();
    model.fail_load(reload);
    assert!(model.select(FIRST_KEY).is_some());
}

#[test]
fn a_stored_list_after_a_failed_load_waits_for_nothing() {
    for failed in [false, true] {
        let mut model = RepositoryPullRequestsModel::default();
        let generation = model.begin_load();
        if failed {
            assert!(model.fail_load(generation));
        }
        assert!(model.apply_stored(generation, &linked(false, false), NOW).expect("stored list"));
        assert_eq!(model.confirming(), !failed);
        assert_eq!(model.is_loading(), !failed);
    }
}

#[test]
fn a_paged_reload_without_the_selected_row_keeps_the_selection_and_its_detail() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    let RepositoryPullRequests::Linked(mut reloaded) = linked(false, false) else {
        unreachable!("linked fixture is linked");
    };
    reloaded.page.items = vec![pull_request(NUMBER_SECOND, false)];
    reloaded.page.returned = reloaded.page.items.len();
    reloaded.page.has_more = true;
    let generation = model.begin_reload();
    model
        .apply_loaded(generation, &RepositoryPullRequests::Linked(reloaded), NOW)
        .expect("reload applies");
    assert_eq!(model.selected_row().map(|row| row.number), Some(FIRST_KEY));
    assert_eq!(model.ci(), Some(&CiInsightsBody::Loading));
}

#[test]
fn load_more_rejects_a_page_that_is_not_the_next_one() {
    let mut model = RepositoryPullRequestsModel::default();
    let RepositoryPullRequests::Linked(mut full) = linked(false, false) else {
        panic!("linked fixture");
    };
    full.page.has_more = true;
    load(&mut model, &RepositoryPullRequests::Linked(full.clone()));
    let (generation, _, next) = model.begin_load_more().expect("more pages");
    assert_eq!(next, 1);
    let mut skipped = full.page.clone();
    skipped.page = 2;
    skipped.items = vec![pull_request(NUMBER_SECOND + 1, false)];
    model.apply_page(generation, &skipped, NOW).expect("page applies");
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    assert!(!view.paging);
}

struct ListHost {
    scroll: ScrollHandle,
    saved: SavedPullRequests,
    dialog: gitvane_gpui::molecules::DialogFocus,
    focus: gpui::FocusHandle,
}

impl ListHost {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            scroll: ScrollHandle::new(),
            saved: SavedPullRequests::default(),
            dialog: gitvane_gpui::molecules::DialogFocus::new(cx),
            focus,
        }
    }
}

impl Render for ListHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.dialog.follow_inside(
            self.saved.editor().is_some() || self.saved.naming().is_some(),
            window,
            cx,
        );
        let on_row = |_: &PullRequestRowView| -> ClickHandler {
            Box::new(|_: &gpui::ClickEvent, _: &mut Window, _: &mut App| {})
        };
        let entity = cx.entity();
        let on_action: SavedHandler = Rc::new(move |action, cx| {
            entity.update(cx, |host, cx| {
                use gitvane_gpui::model::SavedAction;
                match action {
                    SavedAction::CancelEditor => host.saved.close_editor(),
                    SavedAction::CancelNaming => host.saved.cancel_naming(),
                    _ => panic!("unexpected action"),
                }
                cx.notify();
            })
        });
        div()
            .size_full()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .child(pull_request_browser(
                &[],
                &PullRequestRows {
                    loading: false,
                    offline: &RepositoryOfflineMarks::default(),
                    now_seconds: NOW,
                    query: "",
                    collapsed_stacks: &HashSet::new(),
                    selected: None,
                    scroll: &self.scroll,
                },
                &on_action,
                &on_row,
            ))
            .children(gitvane_gpui::organisms::saved_forms(
                &self.saved,
                &self.dialog.trap,
                &on_action,
            ))
    }
}

#[test]
fn the_pull_request_list_renders_inside_the_scrollbar_frame() {
    let mut cx = TestAppContext::single();
    let (_host, window) = cx.add_window_view(ListHost::new);
    support::redraw(window);
    let overlay = support::bounds(window, SCROLLBAR_OVERLAY_SELECTOR.to_owned());
    let overlay = overlay.expect("the list should carry a scrollbar overlay");
    assert!(overlay.size.height > gpui::px(0.0));
}

#[test]
fn the_saved_view_editor_keeps_its_size_and_escape_gives_the_list_back() {
    use gitvane_gpui::element_ids::{KEY_ESCAPE, SAVED_EDITOR_SELECTOR};
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    support::install_shortcuts(&mut cx);
    let (host, window) = cx.add_window_view(ListHost::new);
    support::redraw(window);
    let before = window.debug_bounds(SCROLLBAR_OVERLAY_SELECTOR).expect("list viewport");
    assert!(before.size.height > gpui::px(0.0));
    host.update(window, |host, cx| {
        host.saved
            .begin_view(&gitvane_core::dashboard_pull_requests::dashboard_default_filter())
            .expect("new view");
        host.saved
            .set_text(SavedField::ClauseValue(0), VIEW_AUTHOR.to_owned())
            .expect("author clause");
        cx.notify();
    });
    support::redraw(window);
    window.update(|window, cx| assert!(host.read(cx).dialog.trap.contains_focused(window, cx)));
    let editor = window.debug_bounds(SAVED_EDITOR_SELECTOR).expect("editor modal");
    assert_eq!(editor.size.width, gpui::px(gitvane_gpui::theme::SAVED_EDITOR_WIDTH_PX));
    assert_eq!(editor.size.height, gpui::px(gitvane_gpui::theme::SAVED_EDITOR_HEIGHT_PX));
    host.update(window, |host, cx| {
        host.saved.editor_required().expect("editor").set_raw(true).expect("raw mode");
        cx.notify();
    });
    support::redraw(window);
    assert_eq!(window.debug_bounds(SAVED_EDITOR_SELECTOR), Some(editor));
    window.simulate_keystrokes(KEY_ESCAPE);
    support::redraw(window);
    assert!(window.debug_bounds(SAVED_EDITOR_SELECTOR).is_none());
    assert_eq!(window.debug_bounds(SCROLLBAR_OVERLAY_SELECTOR), Some(before));
    window.update(|window, cx| assert!(host.read(cx).focus.is_focused(window)));
}

struct QueryHost {
    scroll: ScrollHandle,
}

impl Render for QueryHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let suggestions: Vec<Suggestion> = (0..MANY_SUGGESTIONS)
            .map(|index| Suggestion {
                label: index.to_string(),
                description: Some("detail"),
                count: None,
                adornment: None,
                applied: String::new(),
                caret: 0,
                completes_term: false,
            })
            .collect();
        let on_action: ActionHandler<()> = Rc::new(|(), _: &mut App| {});
        let field =
            div().debug_selector(|| REPO_PR_SEARCH_ID.to_owned()).h(gpui::px(SEARCH_HEIGHT_PX));
        div().size_full().flex().flex_col().child(div().h(gpui::px(SEARCH_TOP_PX))).child(
            pr_query_box(
                field,
                QueryBoxProps {
                    suggestions: &suggestions,
                    suggestions_open: true,
                    highlighted: None,
                    scroll: &self.scroll,
                    hint: None,
                },
                QueryBoxActions { pick: |_| (), dismiss: (), replace: |_, _, _| () },
                &on_action,
            ),
        )
    }
}

#[test]
fn a_long_suggestion_list_opens_below_the_search_field() {
    let mut cx = TestAppContext::single();
    let (_host, window) = cx.add_window_view(|_, _| QueryHost { scroll: ScrollHandle::new() });
    support::redraw(window);
    let field = support::bounds(window, REPO_PR_SEARCH_ID.to_owned()).expect("search field");
    let first = support::bounds(window, repo_pr_query_suggestion_id(0).to_string())
        .expect("first suggestion");
    assert!(first.origin.y >= field.origin.y + field.size.height);
}

mod github_merge {
    use super::*;
    use gitvane_gpui::model::{
        PullRequestBarAction as Click, PullRequestBarEffect as Effect, PullRequestBarState,
        PullRequestCommand, PullRequestControl, PullRequestHead,
    };
    use shared_errors::Error;
    use shared_types::provider::{
        ProviderKind, ProviderMergeMethod as Method, ProviderMergeMode as Mode,
        ProviderMergeOptions as Options, ProviderPullRequestAction as Action,
    };

    fn row() -> PullRequestRowView {
        let mut model = RepositoryPullRequestsModel::default();
        load(&mut model, &linked(false, false));
        model.select(FIRST_KEY).expect("linked selection");
        let mut row = model.selected_row().expect("selected PR").clone();
        row.provider_kind = Some(ProviderKind::GitHub);
        row.detail.draft = false;
        row.head = Some(PullRequestHead {
            oid: "abc".into(),
            branch: Some("topic".into()),
            from_fork: false,
        });
        row
    }

    fn set_mode(bar: &mut PullRequestBarState, row: &PullRequestRowView, mode: Mode) {
        let revision = bar.begin_merge_options(row, true).expect("request");
        let methods = match mode {
            Mode::Direct | Mode::EnableAuto => vec![Method::Squash],
            _ => vec![],
        };
        let options = Options { mode, methods, ..Default::default() };
        bar.finish_merge_options(revision, Ok(options));
    }

    #[test]
    fn an_open_non_draft_pull_request_converts_to_draft_and_a_draft_refuses() {
        let mut row = row();
        row.detail.state = Some(PrQueryState::Open);
        let mut bar = PullRequestBarState::default();
        assert!(PullRequestControl::ConvertToDraft.applies_to(&row));
        let Effect::Run(PullRequestCommand::Action(request)) =
            bar.apply(Click::ConvertToDraft, &row, false)
        else {
            panic!("expected a convert to draft action")
        };
        assert_eq!(request.action, Action::ConvertToDraft);
        bar.finish(true, None);
        row.detail.draft = true;
        assert!(!PullRequestControl::ConvertToDraft.applies_to(&row));
        assert!(PullRequestControl::MarkReady.applies_to(&row));
        assert!(matches!(bar.apply(Click::ConvertToDraft, &row, false), Effect::Refused(_)));
    }

    #[test]
    fn the_own_pull_request_takes_a_comment_review_but_no_verdict() {
        let mut row = row();
        row.detail.state = Some(PrQueryState::Open);
        row.viewer.authored = true;
        let mut bar = PullRequestBarState::default();
        assert!(PullRequestControl::Review.applies_to(&row));
        assert!(matches!(
            bar.apply(Click::OpenVerdict(ReviewVerdict::Approve), &row, false),
            Effect::Refused(reason) if reason == copy::PR_ACTION_OWN_PULL_REQUEST.as_str()
        ));
        assert!(matches!(
            bar.apply(Click::OpenVerdict(ReviewVerdict::Comment), &row, false),
            Effect::CountDrafts(..)
        ));
    }

    #[test]
    fn only_the_confirmed_github_action_is_dispatched() {
        let mut row = row();
        row.detail.unsuccessful_checks = Some(1);
        for (mode, action, label) in [
            (
                Mode::Direct,
                Action::Merge { method: Method::Squash },
                copy::PR_ACTION_BUTTON_SQUASH.as_str(),
            ),
            (
                Mode::EnableAuto,
                Action::EnableAutoMerge { method: Some(Method::Squash) },
                copy::PR_AUTO_SQUASH.as_str(),
            ),
            (
                Mode::EnableAutoQueue,
                Action::EnableAutoMerge { method: None },
                copy::PR_AUTO_QUEUE.as_str(),
            ),
            (Mode::DisableAuto, Action::DisableAutoMerge, copy::PR_DISABLE_AUTO.as_str()),
            (Mode::Enqueue, Action::Enqueue, copy::PR_ENQUEUE.as_str()),
            (Mode::Dequeue, Action::Dequeue, copy::PR_DEQUEUE.as_str()),
        ] {
            let mut bar = PullRequestBarState::default();
            set_mode(&mut bar, &row, mode);
            let view = bar.view_for(&row, false);
            if matches!(mode, Mode::Direct | Mode::EnableAuto) {
                assert_eq!(view.merge_method, Method::Squash);
                assert!(matches!(
                    bar.apply(Click::Merge(Method::Rebase), &row, false),
                    Effect::Refused(_)
                ));
            }
            assert_eq!(view.merge_label(view.merge_method), label);
            assert!(matches!(
                bar.apply(Click::Merge(view.merge_method), &row, false),
                Effect::None
            ));
            assert_eq!(bar.confirmation(&row).expect("confirmation").confirm, label);
            let Effect::Run(PullRequestCommand::Action(request)) =
                bar.apply(Click::Confirm, &row, false)
            else {
                panic!("expected a confirmed action")
            };
            assert_eq!(request.expected_head, "abc");
            assert_eq!(request.action, action);
        }
    }

    #[test]
    fn a_gitlab_merge_bar_offers_only_the_methods_the_project_allows() {
        let mut row = row();
        row.provider_kind = Some(ProviderKind::GitLab);
        let mut bar = PullRequestBarState::default();
        set_mode(&mut bar, &row, Mode::Direct);
        assert_eq!(bar.view_for(&row, false).allowed, [false, true, false]);
        assert!(matches!(bar.apply(Click::Merge(Method::Merge), &row, false), Effect::Refused(_)));
    }

    #[test]
    fn unavailable_or_stale_options_never_fall_back_to_direct_merge() {
        let mut row = row();
        let mut bar = PullRequestBarState::default();
        let click = Click::Merge(Method::Squash);
        let old = bar.begin_merge_options(&row, false).unwrap();
        bar.reset();
        let current = bar.begin_merge_options(&row, false).unwrap();
        bar.finish_merge_options(
            old,
            Ok(Options { methods: vec![Method::Squash], ..Default::default() }),
        );
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        bar.finish_merge_options(
            current,
            Err(Error::Validation { reason: "merge options".to_owned() }),
        );
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        set_mode(&mut bar, &row, Mode::Blocked);
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        set_mode(&mut bar, &row, Mode::Direct);
        assert!(bar.begin_merge_options(&row, false).is_none());
        bar.finish(true, None);
        let refreshing = bar.begin_merge_options(&row, false).unwrap();
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        bar.finish_merge_options(
            refreshing,
            Err(Error::Validation { reason: "merge options".to_owned() }),
        );
        set_mode(&mut bar, &row, Mode::EnableAuto);
        bar.apply(click.clone(), &row, true);
        set_mode(&mut bar, &row, Mode::Direct);
        assert!(matches!(bar.apply(Click::Confirm, &row, true), Effect::None));
        bar.apply(click, &row, true);
        row.head.as_mut().unwrap().oid = "def".into();
        assert!(bar.confirmation(&row).is_none());
        assert!(matches!(bar.apply(Click::Confirm, &row, true), Effect::Refused(_)));
    }
}

mod stack_layers_detail {
    use super::*;
    use gitvane_core::remote_stacks::{PullRequestStack, StackMember};
    use gitvane_gpui::element_ids::stack_layer_row_selector;
    use gitvane_gpui::model::{
        PullRequestBarState, ReviewStackLayer, ReviewStackNav, ReviewTarget,
    };
    use gitvane_gpui::organisms::{
        DetailPlacement, PullRequestDetail, RepositoryPullRequestsHandler, pull_request_detail,
    };
    use shared_types::provider::{ProviderKind, ProviderRequestState};
    use shared_types::{PrQueryState, Stack, StackNode, StackProviderBinding};
    use std::rc::Rc;

    const BASE_BRANCH: &str = crate::stack_order::TRUNK;
    const MIDDLE_BRANCH: &str = "middle";
    const FEATURE_BRANCH: &str = "feature";

    fn selected_row() -> PullRequestRowView {
        let mut model = RepositoryPullRequestsModel::default();
        load(&mut model, &linked(false, false));
        model.select(FIRST_KEY).expect("linked selection");
        model.selected_row().expect("selected PR").clone()
    }

    fn current_node(row: &PullRequestRowView) -> StackNode {
        StackNode {
            branch_name: FEATURE_BRANCH.to_owned(),
            tip_oid: "feature-oid".to_owned(),
            provider_binding: Some(StackProviderBinding {
                provider: ProviderKind::GitHub,
                account_id: "account".to_owned(),
                remote_repository_id: row.repository_remote_id.clone(),
                source_repository_id: None,
                change_request_number: row.number,
                last_seen_head_oid: "feature-oid".to_owned(),
                target_branch: MIDDLE_BRANCH.to_owned(),
                state: ProviderRequestState::Open,
            }),
        }
    }

    fn stacked_nav(row: &PullRequestRowView) -> ReviewStackNav {
        let nodes = vec![
            crate::stack_order::node(BASE_BRANCH),
            crate::stack_order::node(MIDDLE_BRANCH),
            current_node(row),
        ];
        let edges = vec![
            crate::stack_order::edge(MIDDLE_BRANCH, BASE_BRANCH),
            crate::stack_order::edge(FEATURE_BRANCH, MIDDLE_BRANCH),
        ];
        let stack: Stack = crate::stack_order::stack(nodes, edges);
        let target = ReviewTarget::from_row(row);
        ReviewStackNav::from_stacks(&[stack], &target, &ReviewStackNav::Pending)
    }

    #[test]
    fn a_remote_stack_gives_the_header_its_place_and_neighbours_without_a_repository() {
        let row = selected_row();
        let target = ReviewTarget::from_row(&row);
        let member = |number, branch: &str| StackMember {
            number,
            branch: branch.to_owned(),
            title: format!("change {number}"),
            state: PrQueryState::Open,
        };
        let remote = [PullRequestStack {
            path: vec![
                member(row.number + 1, MIDDLE_BRANCH),
                member(row.number, FEATURE_BRANCH),
                member(row.number + 2, "top"),
            ],
            others: vec![member(row.number + 3, "side")],
        }];

        let nav = ReviewStackNav::from_sources(None, &remote, &target, &ReviewStackNav::Pending);

        let place = nav.layers().iter().position(ReviewStackLayer::is_current);
        assert_eq!((place, nav.layers().len()), (Some(1), 3));
        let number = |delta| nav.neighbour(delta, &target).map(|sibling| sibling.number);
        assert_eq!(number(1), Some(row.number + 1));
        assert_eq!(number(-1), Some(row.number + 2));
        assert_eq!(nav.sibling(3, &target).map(|sibling| sibling.number), Some(row.number + 3));
    }

    #[test]
    fn layers_without_a_pull_request_are_not_reported_as_merged_or_closed() {
        let nav = stacked_nav(&selected_row());

        let stack = nav.chosen().expect("local stack");

        assert!(stack.layers.iter().any(|layer| layer.state.is_none()));
        assert!(!stack.lower_layers_settled());
    }

    struct DetailHost {
        row: PullRequestRowView,
        stack: ReviewStackNav,
        bar: PullRequestBarState,
        list: bool,
        opened: Rc<std::cell::RefCell<Vec<String>>>,
        selected: Rc<std::cell::Cell<usize>>,
    }

    impl DetailHost {
        fn new(_: &mut Window, _: &mut Context<Self>) -> Self {
            let row = selected_row();
            let stack = stacked_nav(&row);
            let (bar, opened, selected) = Default::default();
            Self { row, stack, bar, list: false, opened, selected }
        }
    }

    impl Render for DetailHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let on_action: RepositoryPullRequestsHandler = Rc::new(|_, _| {});
            let opened = Rc::clone(&self.opened);
            let links = gitvane_gpui::molecules::TitleLinks {
                prefixes: vec!["ABC".to_owned()].into(),
                provider_path: None,
                on_open: Rc::new(move |key, _, _, _| opened.borrow_mut().push(key.to_owned())),
                on_hover: Rc::new(|_, _, _, _| {}),
            };
            if self.list {
                use gitvane_gpui::molecules::{PullRequestRowOptions, pull_request_row};
                let selected = Rc::clone(&self.selected);
                let options = PullRequestRowOptions {
                    title_links: Some(links),
                    ..PullRequestRowOptions::dashboard(gitvane_gpui::model::PrDensity::Compact)
                };
                let row = pull_request_row(&self.row, options, false, move |_, _, _| {
                    selected.set(selected.get() + 1)
                });
                return div().size_full().child(row);
            }
            div().size_full().child(pull_request_detail(
                &PullRequestDetail {
                    deployed: None,
                    placement: DetailPlacement::Pane,
                    row: &self.row,
                    stack: &self.stack,
                    ci: None,
                    preview_unavailable: None,
                    preview: None,
                    comparison: None,
                    conversation: None,
                    issues: &[],
                    on_issue: None,
                    links: Some(&links),
                    on_edit_text: None,
                    bar: self.bar.view_for(&self.row, true),
                    confirmation: self.bar.confirmation(&self.row),
                    outbox: None,
                },
                &on_action,
            ))
        }
    }

    #[test]
    fn a_bound_key_in_a_title_opens_the_issue_and_not_the_pull_request() {
        const KEY: &str = "ABC-123";
        const STEP_PX: f32 = 4.0;
        for list in [false, true] {
            let mut cx = TestAppContext::single();
            cx.update(gpui_component::init);
            let (host, window) = cx.add_window_view(DetailHost::new);
            let (opened, selected, row) = host.update(window, |host, cx| {
                host.list = list;
                host.row.title = format!("{KEY} {KEY} {KEY}");
                cx.notify();
                let row = gitvane_gpui::element_ids::pull_request_row_selector(&host.row.key);
                (Rc::clone(&host.opened), Rc::clone(&host.selected), row)
            });
            support::redraw(window);
            let lines = match support::bounds(window, row) {
                Some(row) => vec![f32::from(row.center().y)],
                None => (0_u8..50).map(|line| f32::from(line) * STEP_PX).collect(),
            };
            for y in lines {
                let mut x = 0.0;
                while x < 600.0 && opened.borrow().is_empty() {
                    selected.set(0);
                    let at = gpui::point(gpui::px(x), gpui::px(y));
                    window.simulate_click(at, gpui::Modifiers::default());
                    x += STEP_PX;
                }
            }
            assert_eq!(*opened.borrow(), vec![KEY.to_owned()], "list: {list}");
            assert_eq!(selected.get(), 0, "list: {list}");
        }
    }

    #[test]
    fn the_stack_section_lists_layers_with_the_base_branch_at_the_bottom() {
        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);
        let (_host, window) = cx.add_window_view(DetailHost::new);
        support::redraw(window);
        let base = support::bounds(window, stack_layer_row_selector(BASE_BRANCH))
            .expect("base branch layer row never rendered");
        let middle = support::bounds(window, stack_layer_row_selector(MIDDLE_BRANCH))
            .expect("middle branch layer row never rendered");
        let feature = support::bounds(window, stack_layer_row_selector(FEATURE_BRANCH))
            .expect("current branch layer row never rendered");
        assert!(feature.top() < middle.top(), "the current branch must render above its parent");
        assert!(middle.top() < base.top(), "the base branch must render below its children");
    }
}

fn repository_view(name: &str, repository: &str) -> SavedPrViewDto {
    SavedPrViewDto {
        id: name.to_owned(),
        provider_account_id: "account".to_owned(),
        name: name.to_owned(),
        filter: PrQuery::And(vec![
            PrQuery::RepoPattern(repository.to_owned()),
            PrQuery::Author(VIEW_AUTHOR.to_owned()),
        ]),
        sort_order: 0,
        updated_at: NOW,
        origin: SavedPrViewOrigin::Custom,
    }
}

fn saved_filter_for(query: &str) -> PrQuery {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: Vec::new(),
        last_sort_order: None,
    }));
    model.set_query(query.to_owned());
    model.begin_view_naming().expect("saved view accepts the query");
    model.edit_view_name("drafts".to_owned());
    model.prepare_view_save().expect("prepared save").1.filter
}

fn saved_filter_if_accepted(query: &str) -> Option<PrQuery> {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: Vec::new(),
        last_sort_order: None,
    }));
    model.set_query(query.to_owned());
    model.begin_view_naming().ok()?;
    model.edit_view_name("round trip".to_owned());
    model.prepare_view_save().ok().map(|(_, input)| input.filter)
}

fn day_range(day_start: i64) -> PrQueryRange {
    PrQueryRange { min: Some(day_start), max: Some(day_start + SECONDS_PER_DAY - 1) }
}

fn rendered_chip_query(filter: PrQuery) -> String {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: vec![SavedPrViewDto { filter, ..repository_view(OWN_VIEW, FULL_PATH) }],
        last_sort_order: Some(0),
    }));
    model.view_chips().into_iter().find(|chip| chip.name == OWN_VIEW).expect("view chip").query
}

#[test]
fn the_saved_view_list_leaves_other_shortcuts_to_the_pull_requests() {
    let mut saved = SavedPullRequests::default();
    saved.focus(Some(SavedField::List));
    assert!(saved.claims_key(KEY_DOWN));
    assert!(!saved.claims_key("z"));
    saved.release_list();
    assert_eq!(saved.focused(), None);
}

#[test]
fn rejected_saved_rows_keep_their_rejection_details() {
    use gitvane_gpui::model::{SavedKind, SavedSnapshot};
    use shared_types::pull_request_inbox::SavedPrInboxFilterRejectionDto;
    use shared_types::saved_pr_view_ipc::{SavedPrViewRejectionDto, SavedPrViewRejectionReason};

    let mut saved = SavedPullRequests::default();
    saved.apply_snapshot(SavedSnapshot {
        rejected_filters: vec![SavedPrInboxFilterRejectionDto {
            id: "filter".to_owned(),
            name: "broken filter".to_owned(),
            sort_order: 0,
            origin: SavedPrViewOrigin::Custom,
            reason: SavedPrViewRejectionReason::Undecodable { detail: "invalid JSON".to_owned() },
        }],
        rejected_views: vec![SavedPrViewRejectionDto {
            id: "view".to_owned(),
            name: "broken view".to_owned(),
            sort_order: 0,
            origin: SavedPrViewOrigin::Custom,
            filter_json: None,
            reason: SavedPrViewRejectionReason::UnsupportedPredicate {
                predicate: "unsupported condition".to_owned(),
            },
        }],
        ..SavedSnapshot::default()
    });
    let filters = saved.rows(SavedKind::Filter);
    let views = saved.rows(SavedKind::View);
    assert_eq!((filters.len(), views.len()), (1, 1));
    assert_eq!(filters[0].detail, "invalid JSON");
    assert_eq!(views[0].detail, "unsupported condition");
    assert!(filters[0].rejected && views[0].rejected);
    assert!(!filters[0].applicable && !views[0].applicable);
}

#[test]
fn an_unsupported_saved_condition_is_refused_by_its_name() {
    use gitvane_gpui::model::SavedSnapshot;
    use shared_types::saved_pr_view_ipc::{SavedPrViewRejectionDto, SavedPrViewRejectionReason};

    let mut saved = SavedPullRequests::default();
    saved.apply_snapshot(SavedSnapshot {
        rejected_views: vec![SavedPrViewRejectionDto {
            id: "view".to_owned(),
            name: "nested view".to_owned(),
            sort_order: 0,
            origin: SavedPrViewOrigin::Custom,
            filter_json: Some(r#"{"and":[{"or":[{"author":"ada"}]}]}"#.to_owned()),
            reason: SavedPrViewRejectionReason::UnsupportedPredicate { predicate: "or".to_owned() },
        }],
        ..SavedSnapshot::default()
    });
    let reasons = saved.edit_view("view").expect("repair editor");
    assert_eq!(reasons.len(), 1);
    assert!(reasons[0].to_string().contains("\"or\""), "{}", reasons[0]);
}

#[test]
fn whitespace_only_qualifiers_show_a_hint_and_cannot_be_saved() {
    use gitvane_gpui::model::PrListQuery;

    let input = "author:\"   \"";
    let parsed = PrListQuery::parse(input);
    assert_eq!(parsed.terms.len(), 1);
    assert!(parsed.hint(input).is_some());
    assert!(saved_filter_if_accepted(input).is_none());
    assert!(PrListQuery::parse("author:ada,").hint("author:ada,").is_none());
}

#[test]
fn one_unavailable_saved_count_preserves_the_other_rows_and_counts() {
    use gitvane_gpui::model::{SavedKind, SavedSnapshot, SavedViewEntry};
    use shared_types::saved_pr_view_ipc::SavedPrViewMatchPreview;

    let mut saved = SavedPullRequests::default();
    saved.apply_snapshot(SavedSnapshot {
        views: vec![
            SavedViewEntry {
                view: repository_view("available", FULL_PATH),
                matches: Ok(SavedPrViewMatchPreview { matched: 7, truncated: false, limit: 50 }),
            },
            SavedViewEntry {
                view: repository_view("unavailable", FULL_PATH),
                matches: Err(shared_errors::Error::Validation {
                    reason: "count failed".to_owned(),
                }),
            },
            SavedViewEntry {
                view: repository_view("bounded", FULL_PATH),
                matches: Ok(SavedPrViewMatchPreview { matched: 50, truncated: true, limit: 50 }),
            },
        ],
        ..SavedSnapshot::default()
    });
    let rows = saved.rows(SavedKind::View);
    assert_eq!(rows.len(), 3);
    for (name, count) in [
        ("available", "7"),
        ("unavailable", copy::SAVED_MATCH_UNAVAILABLE.as_str()),
        ("bounded", "50+"),
    ] {
        let row = rows.iter().find(|row| row.name == name).expect("saved row retained");
        assert_eq!(row.count.as_deref(), Some(count));
        assert!(row.applicable && row.editable);
    }
}

#[test]
fn a_typed_term_beyond_the_cap_is_ignored_with_a_hint() {
    use gitvane_gpui::model::{HintProblem, MAX_QUERY_TERMS, PrListQuery};

    let capped = std::iter::repeat_n("is:open", MAX_QUERY_TERMS).collect::<Vec<_>>().join(" ");
    assert!(PrListQuery::parse(&capped).hint(&capped).is_none());
    let trailing = format!("{capped}   ");
    assert!(PrListQuery::parse(&trailing).hint(&trailing).is_none());
    let overflow = format!("{capped} is:closed");
    let parsed = PrListQuery::parse(&overflow);
    assert_eq!(parsed.terms.len(), MAX_QUERY_TERMS);
    let hint = parsed.hint(&overflow).expect("overflow hint");
    assert_eq!(hint.problem, HintProblem::TermLimit);
    assert!(hint.fix.is_none());
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.set_query(overflow);
    assert_eq!(model.matched_count(), EXPECTED_ROWS);
}

#[test]
fn scrolling_at_a_fixed_bottom_renews_only_one_bounded_search_round() {
    use gitvane_gpui::model::SEARCH_WALK_MAX_PAGES;

    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    listing.page.has_more = true;
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing.clone()));
    model.set_query("author:missing-viewer".to_owned());
    assert_eq!(model.matched_count(), 0);
    for round in 0..2 {
        if round > 0 {
            model.rearm_search_on_scroll();
        }
        for _ in 0..SEARCH_WALK_MAX_PAGES {
            let (generation, _, next) = model.begin_search_walk().expect("bounded page");
            model.rearm_search_on_scroll();
            let mut page = listing.page.clone();
            page.page = next;
            page.items.clear();
            page.returned = 0;
            model.apply_page(generation, &page, NOW).expect("page applies");
        }
        assert!(model.begin_search_walk().is_none());
        assert!(model.begin_scroll_page().is_none());
    }
}

#[test]
fn typed_text_stays_with_its_branch_when_the_form_opens_for_another() {
    let offer = |branch: &str| PullRequestOffer {
        repository: ProviderRepository {
            connection_id: "connection".to_owned(),
            remote_id: "1".to_owned(),
            full_path: "owner/name".to_owned(),
            web_url: "https://example.com/owner/name".to_owned(),
            can_write: true,
        },
        targets: vec!["owner/name".to_owned()],
        borrowed_from: None,
        fork: None,
        remote_name: "origin".to_owned(),
        head_branch: branch.to_owned(),
        head_state: HeadState::Published,
        bases: vec!["main".to_owned()],
        base_branch: "main".to_owned(),
        title: branch.to_owned(),
        body: String::new(),
        labels: Ok(Vec::new()),
        template_failure: None,
        templates: Vec::new(),
    };
    let mut form = NewPullRequestForm::default();
    form.receive(offer("first"));
    form.apply(&NewPullRequestAction::Title("mine".to_owned()));
    form.apply(&NewPullRequestAction::Cancel);

    form.receive(offer("second"));
    assert_eq!(form.title(), "second");
    assert!(form.holds_text());

    form.receive(offer("first"));
    assert_eq!(form.title(), "mine");
}

#[test]
fn saved_views_translate_draft_filters_and_render_them_back() {
    assert_eq!(saved_filter_for("is:draft"), PrQuery::IsDraft(true));
    assert_eq!(saved_filter_for("-is:draft"), PrQuery::Not(Box::new(PrQuery::IsDraft(true))));
    assert_eq!(rendered_chip_query(PrQuery::IsDraft(true)), "is:draft");
    assert_eq!(rendered_chip_query(PrQuery::Not(Box::new(PrQuery::IsDraft(true)))), "-is:draft");
    assert_eq!(rendered_chip_query(PrQuery::IsDraft(false)), "-is:draft");
}

#[test]
fn every_qualifier_saves_renders_and_parses_back_to_the_same_query() {
    let negated = |query| Some(PrQuery::Not(Box::new(query)));
    let text = |build: fn(String) -> PrQuery, value: &str| Some(build(value.to_owned()));
    let count = PrQueryRange { min: Some(5), max: None };
    let cases: Vec<(&str, Option<PrQuery>, bool)> = vec![
        ("is:draft", Some(PrQuery::IsDraft(true)), true),
        ("-is:draft", negated(PrQuery::IsDraft(true)), true),
        ("is:merged", Some(PrQuery::State(PrQueryState::Merged)), true),
        ("state:closed", Some(PrQuery::State(PrQueryState::Closed)), true),
        ("draft:yes", Some(PrQuery::IsDraft(true)), true),
        ("wip:no", negated(PrQuery::IsDraft(true)), true),
        ("no:assignee", Some(PrQuery::HasAssignee(false)), true),
        ("author:octocat", text(PrQuery::Author, "octocat"), true),
        ("assignee:octocat", text(PrQuery::Assignee, "octocat"), true),
        ("review-requested:octocat", text(PrQuery::ReviewRequested, "octocat"), true),
        ("team-review-requested:core", text(PrQuery::TeamReviewRequested, "core"), true),
        ("team-review-requested:@me", text(PrQuery::TeamReviewRequested, "@me"), true),
        ("reviewed-by:octocat", text(PrQuery::ReviewedBy, "octocat"), true),
        ("approved-by:octocat", text(PrQuery::ApprovedBy, "octocat"), true),
        ("involves:octocat", text(PrQuery::Involves, "octocat"), true),
        ("label:unit", text(PrQuery::Label, "unit"), true),
        ("ci:success", text(PrQuery::CiStatus, "success"), true),
        ("status:success", text(PrQuery::CiStatus, "success"), true),
        ("review:approved", Some(PrQuery::Review(PrQueryReview::Approved)), true),
        ("base:main", text(PrQuery::BaseBranch, "main"), true),
        ("target-branch:main", text(PrQuery::BaseBranch, "main"), true),
        ("head:topic", text(PrQuery::HeadBranch, "topic"), true),
        ("source-branch:topic", text(PrQuery::HeadBranch, "topic"), true),
        ("stack:alpha", None, false),
        ("repo:elsewhere", text(PrQuery::RepoPattern, "elsewhere"), false),
        ("repo-id:other", text(PrQuery::RepoIdEquals, "other"), false),
        ("head-oid:abc123", text(PrQuery::HeadOidEquals, "abc123"), true),
        ("stacked-on:main", text(PrQuery::StackedOnMyBranches, "main"), true),
        ("sort:created", None, false),
        ("created:2024-01-01", Some(PrQuery::Created(day_range(DAY_START))), true),
        ("updated:2024-01-01", Some(PrQuery::Updated(day_range(DAY_START))), true),
        ("merged:2024-01-01", Some(PrQuery::Merged(day_range(DAY_START))), true),
        ("closed:2024-01-01", Some(PrQuery::Closed(day_range(DAY_START))), true),
        ("comments:>=5", Some(PrQuery::Comments(count)), true),
        ("mentions:octocat", None, false),
        ("commenter:octocat", None, false),
        ("my-reaction:eyes", None, false),
        ("milestone:v1", None, false),
        ("no:milestone", None, false),
        ("is:pr", Some(PrQuery::Anything), true),
        ("-is:pr", None, false),
        ("(author:octocat", None, false),
        ("author:octocat)", None, false),
        (
            "is:pr OR author:octocat",
            Some(PrQuery::Or(vec![PrQuery::Anything, PrQuery::Author("octocat".to_owned())])),
            true,
        ),
        (
            "author:a OR (label:b label:c)",
            Some(PrQuery::Or(vec![
                PrQuery::Author("a".to_owned()),
                PrQuery::And(vec![PrQuery::Label("b".to_owned()), PrQuery::Label("c".to_owned())]),
            ])),
            true,
        ),
        (
            "label:a,b",
            Some(PrQuery::Or(vec![PrQuery::Label("a".to_owned()), PrQuery::Label("b".to_owned())])),
            true,
        ),
    ];
    assert!(cases.len() >= qualifier_names().len());
    for name in qualifier_names() {
        let prefixes = [format!("{name}:"), format!("-{name}:"), format!("({name}:")];
        assert!(
            cases.iter().any(|(input, _, _)| prefixes.iter().any(|prefix| input.contains(prefix))),
            "no case exercises {name}"
        );
    }
    assert!(cases.iter().filter(|(_, expected, _)| expected.is_some()).count() >= MIN_SAVED_CASES);
    for (input, expected, renders) in cases {
        assert_eq!(saved_filter_if_accepted(input), expected, "{input}");
        let Some(filter) = expected.filter(|_| renders) else { continue };
        let rendered = rendered_chip_query(filter.clone());
        assert_eq!(saved_filter_if_accepted(&rendered), Some(filter), "{input} -> {rendered}");
    }
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    listing.page.items[0].display.stack_name = Some("Alpha".to_owned());
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.set_query("stack:Alpha".to_owned());
    assert_eq!(visible_numbers(&model), vec![FIRST_KEY]);
}

#[test]
fn a_re_requested_review_after_changes_requested_is_review_required() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    listing.page.items[0].review_decision = Some(PrReviewDecision::ChangesRequested);
    listing.page.items[0].display.reviewers = Some(vec![PullRequestReviewerDisplay {
        kind: Some(PullRequestReviewerDisplayKind::User),
        login: REREQUESTED_REVIEWER.to_owned(),
        avatar_url: None,
        state: Some(PullRequestReviewerDisplayState::Requested),
    }]);
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.set_query(REVIEW_REQUIRED_QUERY.to_owned());
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert_eq!(view.row(FIRST_KEY).expect("re-requested row").facts.review, ReviewBucket::Required);
    assert_eq!(view.visible(model.filter()).len(), 1);

    let RepositoryPullRequests::Linked(mut blocked) = linked(false, false) else {
        panic!("linked fixture");
    };
    blocked.page.items[0].review_decision = Some(PrReviewDecision::ChangesRequested);
    blocked.page.items[0].display.reviewers = Some(vec![
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: BLOCKING_REVIEWER.to_owned(),
            avatar_url: None,
            state: Some(PullRequestReviewerDisplayState::ChangesRequested),
        },
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: REREQUESTED_REVIEWER.to_owned(),
            avatar_url: None,
            state: Some(PullRequestReviewerDisplayState::Requested),
        },
    ]);
    let mut blocked_model = RepositoryPullRequestsModel::default();
    load(&mut blocked_model, &RepositoryPullRequests::Linked(blocked));
    let Some(RepositoryPullRequestsBody::Linked(blocked_view)) = blocked_model.body() else {
        panic!("linked body");
    };
    assert_eq!(
        blocked_view.row(FIRST_KEY).expect("blocked row").facts.review,
        ReviewBucket::Changes
    );
}

#[test]
fn a_confirmed_approval_is_applied_to_the_loaded_row_at_once() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    for item in &mut listing.page.items {
        item.review_decision = Some(PrReviewDecision::ReviewRequired);
    }
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.apply_review_verdict(FIRST_KEY, ReviewVerdict::Approve);
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    let approved = view.row(FIRST_KEY).expect("approved row");
    assert_eq!(approved.facts.review, ReviewBucket::Approved);
    assert_eq!(
        approved.detail.decision.as_ref().map(|pill| pill.label.as_str()),
        Some(copy::PR_FACET_REVIEW_APPROVED.as_str())
    );
    assert!(
        approved.pills.iter().any(|pill| pill.label == copy::PR_FACET_REVIEW_APPROVED.as_str())
    );
    assert_ne!(
        view.row(NUMBER_SECOND as u64).expect("other row").facts.review,
        ReviewBucket::Approved
    );
}

#[test]
fn a_collapsed_stack_shows_only_its_first_pull_request() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    for item in &mut listing.page.items {
        item.display.stack_name = Some("stack".to_owned());
    }
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    let numbers = visible_numbers(&model);
    assert!(numbers.len() > 1);
    assert_eq!(model.shown_rows().len(), numbers.len());
    let key = model.stacks()[&model.shown_rows()[0].key].key.clone();
    model.toggle_stack(key.clone());
    let shown: Vec<u64> = model.shown_rows().iter().map(|row| row.number).collect();
    assert_eq!(shown, &numbers[..1]);
    model.toggle_stack(key);
    assert_eq!(model.shown_rows().len(), numbers.len());
}

fn visible_numbers(model: &RepositoryPullRequestsModel) -> Vec<u64> {
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    view.visible(model.filter()).iter().map(|row| row.number).collect()
}

#[test]
fn showing_the_pull_requests_subview_keeps_the_selected_pull_request_open() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    let (generation, auto_sync) = model.begin_subview_load();
    assert!(!auto_sync);
    model.apply_loaded(generation, &linked(false, false), NOW).expect("reload applies");
    assert_eq!(model.selected_row().map(|row| row.number), Some(FIRST_KEY));
}

#[test]
fn a_requested_selection_survives_the_load_that_deselects() {
    let mut model = RepositoryPullRequestsModel::default();
    assert!(model.request_selection(FIRST_KEY).is_none());
    load(&mut model, &linked(false, false));
    assert!(model.selected_row().is_none());
    assert_eq!(model.take_requested_selection().map(|(_, number)| number), Some(FIRST_KEY));
    assert_eq!(model.selected_row().map(|row| row.number), Some(FIRST_KEY));
    assert!(model.take_requested_selection().is_none());
}

#[test]
fn a_requested_number_outside_the_loaded_page_selects_that_pull_request() {
    const OUTSIDE: i32 = 41;
    let number = u64::try_from(OUTSIDE).expect("positive number");
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(true, false));
    assert!(model.request_selection(number).is_some());
    let generation = model.begin_reload();
    model.apply_loaded(generation, &linked(true, false), NOW).expect("reload applies");
    assert_eq!(model.unloaded_request().map(|(_, wanted)| wanted), Some(number));
    let found = pull_request(OUTSIDE, false);
    let selection = model.apply_requested(generation, &found, NOW).expect("row applies");
    assert_eq!(selection.map(|(_, selected)| selected), Some(number));
    assert_eq!(model.selected_row().map(|row| row.number), Some(number));
    let listed = model.listed_count();
    let RepositoryPullRequests::Linked(mut next) = linked(true, false) else {
        panic!("linked fixture");
    };
    next.page.page += 1;
    next.page.items = vec![found];
    model.apply_page(generation, &next.page, NOW).expect("page applies");
    assert_eq!(model.listed_count(), listed);
    assert!(model.preview_inputs().is_some_and(|(targets, _)| targets.contains_key(&number)));
}

#[test]
fn a_later_user_selection_supersedes_a_requested_selection() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.request_selection(FIRST_KEY).is_some());
    let second = u64::try_from(NUMBER_SECOND).expect("positive number");
    assert!(model.select(second).is_some());
    let generation = model.begin_reload();
    model.apply_loaded(generation, &linked(false, false), NOW).expect("reload applies");
    assert!(model.take_requested_selection().is_none());
    assert_eq!(model.selected_row().map(|row| row.number), Some(second));
}

#[test]
fn a_reload_that_no_longer_lists_the_selected_pull_request_clears_the_selection() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    let mut shrunk = linked(false, false);
    let RepositoryPullRequests::Linked(content) = &mut shrunk else {
        panic!("linked expected");
    };
    content.page.items.retain(|item| item.number != NUMBER_FIRST);
    let generation = model.begin_reload();
    model.apply_loaded(generation, &shrunk, NOW).expect("reload applies");
    assert!(model.selected_row().is_none());
    assert!(visible_numbers(&model).len() < EXPECTED_ROWS);
}

#[test]
fn mergeability_is_only_shown_for_open_pull_requests() {
    let rows = pull_request_support::listed_rows(vec![pull_request(NUMBER_FIRST, false)]);
    assert_eq!(rows.len(), 1);
    let mut detail = rows[0].detail.clone();
    assert!(detail.mergeability.is_some());
    detail.state = Some(PrQueryState::Closed);
    detail.refresh_mergeability();
    assert!(detail.mergeability.is_none());
    detail.state = Some(PrQueryState::Merged);
    detail.refresh_mergeability();
    assert!(detail.mergeability.is_none());
}

#[test]
fn review_request_pill_is_only_shown_for_open_pull_requests() {
    use shared_types::provider::{ProviderAccount, ProviderDeployment, ProviderKind};

    let mut listing = pull_request_support::linked_listing(vec![pull_request(NUMBER_FIRST, false)]);
    listing.page.items[0].display.reviewers = Some(vec![PullRequestReviewerDisplay {
        login: REREQUESTED_REVIEWER.to_owned(),
        kind: Some(PullRequestReviewerDisplayKind::User),
        avatar_url: None,
        state: Some(PullRequestReviewerDisplayState::Requested),
    }]);
    let mut model = RepositoryPullRequestsModel::default();
    model.set_viewers(&[ProviderAccount {
        connection_id: listing.repository.connection_id.clone(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: listing.page.provider_account_id.clone(),
        login: REREQUESTED_REVIEWER.to_owned(),
        api_origin: listing.repository.web_url.clone(),
        web_origin: listing.repository.web_url.clone(),
        server_version: None,
    }]);
    for state in [PrQueryState::Open, PrQueryState::Merged, PrQueryState::Closed] {
        listing.page.items[0].state = state.clone();
        load(&mut model, &RepositoryPullRequests::Linked(Box::new(listing.clone())));
        let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
            panic!("linked body");
        };
        assert_eq!(view.rows.len(), listing.page.items.len());
        let row = view.row(FIRST_KEY).expect("requested row");
        assert!(row.viewer.review_requested);
        assert!(!row.pills.is_empty());
        assert_eq!(
            row.pills.iter().any(|pill| pill.label == copy::PR_YOUR_REVIEW_REQUESTED.as_str()),
            state == PrQueryState::Open,
        );
    }
}

#[test]
fn ci_rollup_keeps_its_verdict_and_omits_contradictory_counts() {
    use gitvane_gpui::atoms::StatusKind;
    use gitvane_gpui::model::TooltipCard;
    use shared_types::pull_request_ipc::PullRequestMergeability;

    for (rollup, passed, failed, pending, status, shows_counts) in [
        ("failure", 0, 0, 0, StatusKind::Failure, false),
        ("failure", 5, 0, 0, StatusKind::Failure, false),
        ("failure", 5, 1, 0, StatusKind::Failure, true),
        ("success", 5, 0, 0, StatusKind::Success, true),
    ] {
        let mut item = pull_request(NUMBER_FIRST, false);
        item.display.ci_rollup = Some(rollup.to_owned());
        item.display.ci_success_count = Some(passed);
        item.display.ci_failure_count = Some(failed);
        item.display.ci_pending_count = Some(pending);
        item.display.mergeability = Some(PullRequestMergeability::Mergeable);
        let rows = pull_request_support::listed_rows(vec![item]);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(
            row.detail.checks,
            shows_counts.then(|| copy::repo_pr_checks(passed, failed, None, pending)),
        );
        let ci = row.detail.ci.as_ref().expect("provider CI verdict");
        assert_eq!(ci.status, status);
        let label = if status == StatusKind::Success {
            copy::PR_CHECKS_PASSED.as_str()
        } else {
            copy::PR_CHECKS_FAILED.as_str()
        };
        assert_eq!(ci.pill.label, label);
        assert!(!row.pills.is_empty());
        assert!(row.pills.contains(&ci.pill));
        assert_eq!(
            ci.counts.map(|counts| (counts.passed, counts.failed, counts.pending)),
            shows_counts.then_some((passed, failed, pending)),
        );
        let mut card = TooltipCard::titled(label);
        if shows_counts {
            card = card
                .row(copy::REPO_PR_CHECKS_PASSED.as_str(), passed.to_string())
                .row(copy::REPO_PR_CHECKS_FAILED.as_str(), failed.to_string())
                .row(copy::REPO_PR_CHECKS_PENDING.as_str(), pending.to_string());
        } else {
            card = card.row(
                copy::PR_CHECKS_REPORTED_BY_HOST.as_str(),
                copy::PR_CHECKS_COUNTS_MISSING.as_str(),
            );
        }
        assert_eq!(ci.card, card);
        let mut detail = row.detail.clone();
        detail.refresh_mergeability();
        assert_eq!(
            detail.mergeability.expect("open mergeability").label,
            if status == StatusKind::Failure {
                copy::REPO_PR_NO_CONFLICTS.as_str()
            } else {
                copy::REPO_PR_MERGEABLE.as_str()
            },
        );
    }
}

#[test]
fn cached_state_tab_keeps_its_count_while_reloading() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    let counts = view.counts.clone();
    assert_eq!(counts[0], Some(EXPECTED_ROWS.to_string()));
    assert!(model.set_state_filter(PullRequestStateFilter::Merged));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert!(view.counts[2].is_none());
    assert!(model.set_state_filter(PullRequestStateFilter::Open));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert!(view.loading);
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    assert_eq!(view.counts, counts);
    model.set_query("no-such-pull-request".to_owned());
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert!(view.loading);
    assert_eq!(view.counts[0], Some("0".to_owned()));
}

struct LinkedLocalHost {
    model: RepositoryPullRequestsModel,
    scroll: ScrollHandle,
    modal_focus: gpui::FocusHandle,
    modal_scroll: ScrollHandle,
    height: f32,
    actions: Rc<std::cell::RefCell<Vec<gitvane_gpui::model::RepositoryPullRequestsAction>>>,
}

impl Render for LinkedLocalHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gitvane_gpui::organisms::{
            RepositoryPullRequestsHandler, RepositoryPullRequestsView, local_pull_request_modal,
            repository_pull_requests_panel,
        };
        let actions = Rc::clone(&self.actions);
        let handler: RepositoryPullRequestsHandler =
            std::rc::Rc::new(move |action, _| actions.borrow_mut().push(action));
        div()
            .flex()
            .flex_col()
            .w(gpui::px(640.0))
            .h(gpui::px(self.height))
            .child(repository_pull_requests_panel(
                &RepositoryPullRequestsView {
                    repository: None,
                    body: self.model.body(),
                    syncing: false,
                    selected: None,
                    marked: self.model.marked(),
                    stacks: self.model.stacks(),
                    filter: self.model.filter(),
                    shown: self.model.shown_rows(),
                    density: gitvane_gpui::model::PrDensity::Comfortable,
                    scroll: &self.scroll,
                    now_seconds: NOW,
                    offline: self.model.offline(),
                    links: None,
                },
                div(),
                &handler,
            ))
            .children(self.model.local_form.is_open().then(|| {
                local_pull_request_modal(
                    &self.model.local_form,
                    &["main", "feature"],
                    &self.modal_focus,
                    &self.modal_scroll,
                    &handler,
                )
            }))
    }
}

#[test]
fn linked_repository_keeps_local_pull_requests() {
    use gitvane_core::repository_pull_requests::LocalListing;
    use gitvane_gpui::element_ids::{
        REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_SELECTOR, local_pull_request_row_id,
    };
    let mut listing = pull_request_support::linked_listing(vec![pull_request(NUMBER_FIRST, false)]);
    listing.local = LocalListing::Listed(vec![git_engine::LocalPullRequest {
        id: git_engine::LocalPullRequestId::parse("local-review").expect("local id"),
        title: "Local change".into(),
        state: git_engine::LocalPullRequestState::Open,
        base_oid: "a".repeat(40),
        head_oid: "b".repeat(40),
        revision: 1,
        revision_oid: "c".repeat(40),
        merge_oid: None,
        head_branch: None,
        head_committed_at: None,
    }]);
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(Box::new(listing)));
    assert_eq!(model.visible_rows().len(), 1);
    assert_eq!(model.listed_count(), 2);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, cx| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        modal_focus: cx.focus_handle(),
        modal_scroll: ScrollHandle::new(),
        height: 1600.0,
        actions: Rc::default(),
    });
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).is_some());
    host.update(window, |host, _| host.model.local_form.open());
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_FORM_SELECTOR.into()).is_some());
    host.update(window, |host, _| host.model.local_form.close());
    support::redraw(window);
    assert!(support::bounds(window, local_pull_request_row_id(0).to_string()).is_some());
    for (state, shown) in
        [(PullRequestStateFilter::Closed, false), (PullRequestStateFilter::Open, true)]
    {
        host.update(window, |host, _| assert!(host.model.set_state_filter(state)));
        support::redraw(window);
        let row = support::bounds(window, local_pull_request_row_id(0).to_string());
        assert_eq!(row.is_some(), shown);
    }
}

#[test]
fn a_failed_first_load_says_so_and_offers_to_try_again() {
    use gitvane_gpui::element_ids::{REPO_PR_NOTICE_SELECTOR, REPO_PR_RETRY_ID};
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.fail_load(generation);
    assert!(matches!(model.body(), Some(RepositoryPullRequestsBody::Unavailable)));
    let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = Rc::clone(&actions);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_host, window) = cx.add_window_view(move |_, cx| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        modal_focus: cx.focus_handle(),
        modal_scroll: ScrollHandle::new(),
        height: 400.0,
        actions: recorded,
    });
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_NOTICE_SELECTOR.into()).is_some());
    let retry = support::bounds(window, REPO_PR_RETRY_ID.into()).expect("retry");
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    assert_eq!(*actions.borrow(), [gitvane_gpui::model::RepositoryPullRequestsAction::Sync]);
}

#[test]
fn empty_local_section_requires_an_unlinked_repository() {
    use gitvane_gpui::element_ids::{REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_SELECTOR};
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Local(Vec::new()));
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, cx| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        modal_focus: cx.focus_handle(),
        modal_scroll: ScrollHandle::new(),
        height: 400.0,
        actions: Rc::default(),
    });
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).is_some());
    assert!(
        support::bounds(window, gitvane_gpui::element_ids::REPO_PR_LOCAL_OPEN_ID.into()).is_some()
    );
    host.update(window, |host, _| host.model.local_form.open());
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_FORM_SELECTOR.into()).is_some());
    host.update(window, |host, _| host.model.local_form.close());
    host.update(window, |host, _| load(&mut host.model, &linked(false, false)));
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).is_none());
    assert!(support::bounds(window, REPO_PR_LOCAL_FORM_SELECTOR.into()).is_none());
    host.update(window, |host, _| {
        assert_eq!(host.model.visible_rows().len(), EXPECTED_ROWS);
        assert!(host.scroll.bounds().size.height > gpui::px(0.0));
    });
}

#[test]
fn crowded_local_section_opens_create_modal_without_hiding_remote_rows() {
    use gitvane_core::repository_pull_requests::LocalListing;
    use gitvane_gpui::element_ids::{REPO_PR_LOCAL_CREATE_ID, REPO_PR_LOCAL_SELECTOR};
    const LOCAL_COUNT: usize = 32;
    let mut listing = pull_request_support::linked_listing(vec![pull_request(NUMBER_FIRST, false)]);
    listing.local = LocalListing::Listed(
        (0..LOCAL_COUNT)
            .map(|index| git_engine::LocalPullRequest {
                id: git_engine::LocalPullRequestId::parse(&format!("local-{index}"))
                    .expect("local id"),
                title: format!("Local change {index}"),
                state: git_engine::LocalPullRequestState::Open,
                base_oid: "a".repeat(40),
                head_oid: "b".repeat(40),
                revision: 1,
                revision_oid: "c".repeat(40),
                merge_oid: None,
                head_branch: None,
                head_committed_at: None,
            })
            .collect(),
    );
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(Box::new(listing)));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body")
    };
    assert_eq!(view.local.len(), LOCAL_COUNT);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, cx| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        modal_focus: cx.focus_handle(),
        modal_scroll: ScrollHandle::new(),
        height: 400.0,
        actions: Rc::default(),
    });
    support::redraw(window);
    let local = support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).expect("local section");
    assert!(local.size.height > gpui::px(0.0));
    assert!(local.size.height <= gpui::px(200.0));
    host.update(window, |host, _| {
        assert_eq!(host.model.visible_rows().len(), 1);
        assert!(host.scroll.bounds().size.height > gpui::px(0.0));
    });
    host.update(window, |host, _| host.model.local_form.open());
    support::redraw(window);
    let form =
        support::bounds(window, gitvane_gpui::element_ids::REPO_PR_LOCAL_FORM_SELECTOR.into())
            .expect("local modal");
    let create = support::bounds(window, REPO_PR_LOCAL_CREATE_ID.into()).expect("create action");
    assert!(create.top() >= form.top() && create.bottom() <= form.bottom());
}

#[test]
fn only_one_saved_dialog_is_open_and_the_name_prompt_closes_with_its_repository() {
    let mut saved = SavedPullRequests::default();
    saved.begin_naming();
    saved.ask_delete(SavedKind::View, OWN_VIEW.to_owned());
    assert!(saved.naming().is_none() && saved.confirming().is_some());
    saved.begin_naming();
    assert!(saved.naming().is_some() && saved.confirming().is_none());
    saved.cancel_naming();
    assert!(!saved.dialog_open());

    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: Vec::new(),
        last_sort_order: None,
    }));
    model.set_query("is:draft".to_owned());
    model.begin_view_naming().expect("the name prompt opens");
    model.edit_view_name("drafts".to_owned());
    model.begin_load();
    assert_eq!(model.view_naming(), Some("drafts"));
    model.close();
    assert_eq!(model.view_naming(), None);
}

#[test]
fn a_caret_move_lists_the_suggestions_of_the_token_it_lands_in() {
    let mut model = RepositoryPullRequestsModel::default();
    let query = "is:open sort:";
    model.edit_query(query.to_owned(), Some(query.len()));
    let at_end: Vec<String> = model.suggestions().iter().map(|item| item.label.clone()).collect();
    assert!(!at_end.is_empty());

    assert!(model.move_caret(query, "is:".len()));

    let moved: Vec<String> = model.suggestions().iter().map(|item| item.label.clone()).collect();
    assert!(!moved.is_empty());
    assert_ne!(moved, at_end);
}

#[test]
fn an_opening_quote_alone_filters_nothing() {
    use gitvane_gpui::model::PrListQuery;

    assert!(PrListQuery::parse("label:bug").narrows_beyond_state());
    assert!(!PrListQuery::parse("label:\"").narrows_beyond_state());
}

#[test]
fn a_click_on_the_check_mark_asks_for_the_checks_and_nothing_else() {
    use gitvane_gpui::element_ids::pull_request_ci_id;
    use gitvane_gpui::model::{PullRequestBarAction, RepositoryPullRequestsAction};
    let mut model = RepositoryPullRequestsModel::default();
    let listing = pull_request_support::linked_listing(vec![pull_request(NUMBER_FIRST, false)]);
    load(&mut model, &RepositoryPullRequests::Linked(Box::new(listing)));
    let row = model.shown_rows().first().map(|row| (row.key.clone(), row.number));
    let (key, number) = row.expect("a listed row");
    let actions: Rc<std::cell::RefCell<Vec<RepositoryPullRequestsAction>>> = Rc::default();
    let recorded = Rc::clone(&actions);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_host, window) = cx.add_window_view(move |_, cx| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        modal_focus: cx.focus_handle(),
        modal_scroll: ScrollHandle::new(),
        height: 1600.0,
        actions: recorded,
    });
    support::redraw(window);
    let mark = support::bounds(window, pull_request_ci_id(&key).to_string()).expect("check mark");

    window.simulate_click(mark.center(), gpui::Modifiers::default());

    assert_eq!(
        *actions.borrow(),
        vec![
            RepositoryPullRequestsAction::Select(number),
            RepositoryPullRequestsAction::Bar(Box::new(PullRequestBarAction::OpenChecks)),
        ]
    );
}

#[test]
fn a_text_changed_on_the_server_is_asked_about_before_it_is_replaced() {
    let target = TextTarget {
        repository: ProviderRepository {
            connection_id: "connection".to_owned(),
            remote_id: "1".to_owned(),
            full_path: "owner/name".to_owned(),
            web_url: "https://example.com/owner/name".to_owned(),
            can_write: true,
        },
        number: 1,
    };
    let text = |title: &str| PullRequestText { title: title.to_owned(), body: String::new() };
    let mut form = PullRequestTextForm::default();
    assert!(!form.reopen(&target));
    form.receive(target, text("seen"));
    form.apply(&PullRequestTextAction::Title("mine".to_owned()));
    assert!(form.begin_save().expect("complete").is_some());

    form.finish_save(Some(TextWrite::Changed(text("theirs"))));

    assert!(form.changed_on_server());
    assert_eq!(form.shown(), Some(("mine", "")));
    let (_, seen, new) = form.begin_save().expect("complete").expect("asked again");
    assert_eq!((seen, new), (text("theirs"), text("mine")));
}
