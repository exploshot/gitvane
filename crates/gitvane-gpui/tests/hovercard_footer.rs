use gitvane_gpui::{copy, messages::MessageCentre, views::open_external};
use gpui::{AppContext, TestAppContext};

#[test]
fn grouped_browser_refusals_deduplicate_and_dismiss_without_clearing_other_messages() {
    for detailed in [false, true] {
        let mut cx = TestAppContext::single();
        let messages = cx.new(|_| MessageCentre::new());
        cx.update(|cx| {
            messages.update(cx, |messages, cx| messages.push(copy::ISSUE_OPEN_FAILED, None, cx));
            for _ in 0..2 {
                let url = if detailed {
                    Err(shared_errors::Error::Validation { reason: "refused".into() })
                } else {
                    Ok(None)
                };
                open_external(
                    url,
                    copy::ACCOUNT_SIGN_IN_OPEN_FAILED,
                    &messages,
                    Some(copy::ACCOUNT_GITVANE_GROUP),
                    cx,
                );
            }
        });
        messages.read_with(&cx, |messages, _| {
            assert_eq!(messages.entries().len(), 2);
            let detail = messages.entries()[1].detail.as_ref();
            assert_eq!(detail.is_some(), detailed);
            if detailed {
                assert!(detail.expect("error detail").contains("refused"));
            }
        });
        messages.update(&mut cx, |messages, cx| {
            messages.dismiss_group(copy::ACCOUNT_GITVANE_GROUP, cx)
        });
        messages.read_with(&cx, |messages, _| {
            assert_eq!(messages.entries().len(), 1);
            assert_eq!(messages.entries()[0].summary.as_ref(), copy::ISSUE_OPEN_FAILED);
        });
        assert_eq!(cx.opened_url(), None);
    }
}

#[test]
fn superseded_browser_errors_post_nothing() {
    for group in [None, Some(copy::ACCOUNT_GITVANE_GROUP)] {
        let mut cx = TestAppContext::single();
        let messages = cx.new(|_| MessageCentre::new());
        cx.update(|cx| {
            open_external(
                Err(shared_errors::Error::JobCancelled {
                    query_key: "pull-request-url".into(),
                    sequence: 1,
                    reason: "superseded".into(),
                    cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
                }),
                copy::PULL_REQUEST_START_FAILED,
                &messages,
                group,
                cx,
            );
        });
        messages.read_with(&cx, |messages, _| assert_eq!(messages.entries().len(), 0));
        assert_eq!(cx.opened_url(), None);
    }
}

use std::{cell::RefCell, rc::Rc};

use gitvane_core::issue_references::ReferenceBinding;
use gitvane_gpui::{
    atoms::{BadgeTone, ClickHandler, IconName},
    element_ids::*,
    model::{
        BlameCommit, BranchCardView, CardTarget, CardView, CommitCardView, DependencyCardView,
        DependencyDetailRowView, DependencyStatus, GraphRefAction, GraphRefView,
        PreviewRuntimeState, RefRowKind, RefTone, RefTracking,
    },
    molecules::{self, CommitHovercard, HovercardActions},
};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Render, Window, div,
};

use crate::{click_support, pull_request_support, support};

type Draw = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;
struct Host(Draw);
impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

fn primary(log: &Rc<RefCell<Vec<&'static str>>>, id: &'static str) -> ClickHandler {
    let log = Rc::clone(log);
    Box::new(move |_, _, _| log.borrow_mut().push(id))
}

fn actions() -> HovercardActions {
    (Rc::new(|_, _| {}), Rc::new(|_, _, _, _| {}), Rc::new(|_, _, _, _| {}))
}

fn exercise(draw: Draw, expected: &[&'static str], log: Rc<RefCell<Vec<&'static str>>>) {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(move |_, _| Host(draw));
    support::redraw(window);
    assert_eq!(
        support::bounds(window, HOVERCARD_FOOTER_SELECTOR.into()).is_some(),
        !expected.is_empty()
    );
    let mut previous = None;
    for id in expected {
        let bounds = support::bounds(window, (*id).into()).expect("footer action");
        if let Some((x, y)) = previous {
            assert!(bounds.origin.y > y || (bounds.origin.y == y && bounds.origin.x > x));
        }
        previous = Some((bounds.origin.x, bounds.origin.y));
        click_support::click(window, (*id).into());
    }
    assert_eq!(log.borrow().as_slice(), expected);
    assert_eq!(cx.opened_url(), None);
}

#[test]
fn blame_footer_orders_and_dispatches_in_app_actions() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let clicked = Rc::clone(&log);
    exercise(
        Box::new(move |_, _| {
            let commit = BlameCommit {
                sha: "abcd".into(),
                short: "abcd".into(),
                author: "Ada".into(),
                email: "ada@example.test".into(),
                initials: "AL".into(),
                age: "now".into(),
                when: "now".into(),
                summary: "Commit".into(),
                heat: 0.0,
                before: None,
            };
            molecules::blame_hovercard(
                &commit,
                None,
                ReferenceBinding::default(),
                &actions(),
                Some(primary(&clicked, BLAME_CARD_SHOW_ID)),
                Some(primary(&clicked, BLAME_CARD_BEFORE_ID)),
            )
            .into_any_element()
        }),
        &[BLAME_CARD_SHOW_ID, BLAME_CARD_BEFORE_ID],
        log,
    );
}

#[test]
fn branch_card_has_no_footer_or_browser_action() {
    exercise(
        Box::new(|_, _| {
            molecules::branch_hovercard(&BranchCardView {
                entry: GraphRefView {
                    id: "refs/heads/topic".into(),
                    name: "topic".into(),
                    kind: RefRowKind::LocalBranch,
                    tone: RefTone::Untracked,
                    worktree: None,
                    action: GraphRefAction::Switch,
                    tracking: RefTracking::Untracked,
                },
                tip_short: "abcd".into(),
                tip_summary: "Commit".into(),
            })
            .into_any_element()
        }),
        &[],
        Rc::default(),
    );
}

#[test]
fn commit_card_has_no_footer_or_browser_action() {
    exercise(
        Box::new(|_, _| {
            let card = CommitCardView {
                sha: "abcd".into(),
                summary: "Commit".into(),
                body: None,
                author: "Ada".into(),
                author_email: "ada@example.test".into(),
                initials: "AL".into(),
                picture: None,
                committer: "Ada".into(),
                committer_email: "ada@example.test".into(),
                when: "now".into(),
                parents: vec![],
                refs: vec![],
            };
            let (on_copy, on_issue, on_issue_hover) = actions();
            molecules::commit_hovercard(CommitHovercard {
                card: &card,
                pinned: false,
                copied: false,
                issue_binding: ReferenceBinding::default(),
                on_copy: &on_copy,
                on_issue: &on_issue,
                on_issue_hover: &on_issue_hover,
            })
            .into_any_element()
        }),
        &[],
        Rc::default(),
    );
}

#[test]
fn dependency_footer_dispatches_details_in_app() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let clicked = Rc::clone(&log);
    exercise(
        Box::new(move |_, _| {
            let card = DependencyCardView {
                ecosystem: "Cargo".into(),
                status: DependencyStatus {
                    text: "Current",
                    label: "Current",
                    tone: BadgeTone::Neutral,
                    icon: IconName::Check,
                },
                row: DependencyDetailRowView {
                    name: "example".into(),
                    versions: "1.0".into(),
                    release: "Current".into(),
                    major_upgrade: false,
                    findings: vec![],
                },
            };
            molecules::dependency_hovercard(
                &card,
                false,
                |_, _, _| {},
                Some(primary(&clicked, DEPENDENCY_CARD_DETAILS_ID)),
            )
            .into_any_element()
        }),
        &[DEPENDENCY_CARD_DETAILS_ID],
        log,
    );
}

#[test]
fn issue_footer_dispatches_open_in_app_and_loading_has_no_actions() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let clicked = Rc::clone(&log);
    exercise(
        Box::new(move |_, _| {
            molecules::issue_hovercard(
                &CardView {
                    target: CardTarget::Issue,
                    heading: "NGG-4286".into(),
                    description: None,
                    badges: vec![],
                    sections: vec![],
                },
                None,
                primary(&clicked, ISSUE_CARD_OPEN_ID),
            )
            .into_any_element()
        }),
        &[ISSUE_CARD_OPEN_ID],
        log,
    );
    exercise(
        Box::new(|_, _| molecules::issue_hovercard_loading().into_any_element()),
        &[],
        Rc::default(),
    );
}

#[test]
fn preview_footer_dispatches_install_and_disables_it_while_installing() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let clicked = Rc::clone(&log);
    exercise(
        Box::new(move |_, _| {
            let callback = primary(&clicked, REVIEW_PREVIEW_INSTALL_ID);
            molecules::preview_runtime_hovercard(PreviewRuntimeState::Missing, callback)
                .into_any_element()
        }),
        &[REVIEW_PREVIEW_INSTALL_ID],
        log,
    );
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let clicked = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&clicked);
    let (_, window) = cx.add_window_view(move |_, _| {
        Host(Box::new(move |_, _| {
            molecules::preview_runtime_hovercard(
                PreviewRuntimeState::Installing,
                primary(&log, REVIEW_PREVIEW_INSTALL_ID),
            )
            .into_any_element()
        }))
    });
    support::redraw(window);
    click_support::click(window, REVIEW_PREVIEW_INSTALL_ID.into());
    assert!(clicked.borrow().is_empty());
    exercise(
        Box::new(|_, _| {
            molecules::preview_runtime_hovercard(
                PreviewRuntimeState::UnavailableInBuild,
                |_, _, _| {},
            )
            .into_any_element()
        }),
        &[],
        Rc::default(),
    );
}

#[test]
fn pull_request_footer_orders_primary_before_guarded_browser_and_reports_refusals() {
    for url in ["https://example.test/pull/7", "file:///provider-entity"] {
        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);
        let messages = cx.new(|_| MessageCentre::new());
        let centre = messages.clone();
        let log = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::clone(&log);
        let (_, window) = cx.add_window_view(move |_, _| {
            Host(Box::new(move |_, _| {
                let mut rows =
                    pull_request_support::listed_rows(vec![pull_request_support::pull_request(
                        7, false,
                    )]);
                let row = rows.remove(0);
                let messages = centre.clone();
                molecules::pull_request_hovercard(
                    &row,
                    primary(&clicked, PR_HOVERCARD_OPEN_ID),
                    Some(Box::new(move |_, _, cx| {
                        open_external(
                            Ok(Some(url.into())),
                            copy::REVIEW_OPEN_FAILED,
                            &messages,
                            None,
                            cx,
                        )
                    })),
                )
                .into_any_element()
            }))
        });
        support::redraw(window);
        let first = support::bounds(window, PR_HOVERCARD_OPEN_ID.into()).expect("primary");
        let second = support::bounds(window, PR_HOVERCARD_BROWSER_ID.into()).expect("browser");
        assert!(
            first.origin.y < second.origin.y
                || (first.origin.y == second.origin.y && first.origin.x < second.origin.x)
        );
        assert_eq!(first.size.height, second.size.height);
        click_support::click(window, PR_HOVERCARD_OPEN_ID.into());
        assert_eq!(*log.borrow(), [PR_HOVERCARD_OPEN_ID]);
        click_support::click(window, PR_HOVERCARD_BROWSER_ID.into());
        messages.read_with(window, |messages, _| {
            assert_eq!(messages.entries().len(), usize::from(url.starts_with("file:")))
        });
        assert_eq!(cx.opened_url().as_deref(), url.starts_with("https:").then_some(url));
    }
}

#[test]
fn issue_detail_content_preserves_description_id_and_rich_sections() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| {
        Host(Box::new(|_, _| {
            let issue = serde_json::from_value(serde_json::json!({
                "connectionId": "yt", "issueId": "NGG-4286", "summary": "Issue",
                "project": {"key": "NGG", "name": "NGG"}, "stateCategory": "open",
                "assignees": [], "labels": [],
                "linkedIssues": [{"linkType": "relates", "issueId": "NGG-1", "summary": "Linked"}],
                "subtaskProgress": {"resolved": 1, "total": 2},
                "descriptionExcerpt": "Excerpt",
                "details": {"partial": true, "linkedPullRequests": [], "description": "Full **description**", "comments": [{"body": "Reply", "createdAtMillis": 0}]}
            }))
            .expect("issue");
            let mut markdown = Vec::new();
            let mut sections = Vec::new();
            let pane = molecules::issue_detail_content(
                &issue,
                |id, text| {
                    markdown.push((id.to_string(), text.to_string()));
                    div().child(text).into_any_element()
                },
                Some(div().child("Attachment")),
                Some(div().debug_selector(|| "local-prs".into()).child("PR")),
                div(),
                |label, content| {
                    let selector = if sections.last() == Some(&label) { "detail-prs" } else { label };
                    sections.push(label);
                    div().debug_selector(move || selector.to_owned()).child(label).child(content)
                },
            );
            assert_eq!(
                markdown,
                [
                    ("triage-description".into(), "Full **description**".into()),
                    ("triage-comment-0".into(), "Reply".into())
                ]
            );
            assert_eq!(
                sections,
                [
                    copy::TRIAGE_DESCRIPTION,
                    copy::TRIAGE_FILES,
                    copy::TRIAGE_LINKS,
                    copy::ISSUE_LINKED_PULL_REQUESTS,
                    copy::ISSUE_LINKED_PULL_REQUESTS,
                    copy::TRIAGE_COMMENTS,
                    copy::TRIAGE_DETAILS,
                    copy::JIRA_DEVELOPMENT
                ]
            );
            pane.into_any_element()
        }))
    });
    support::redraw(window);
    let selectors = [
        copy::TRIAGE_DESCRIPTION,
        copy::TRIAGE_FILES,
        copy::TRIAGE_SUBTASKS,
        copy::TRIAGE_LINKS,
        "local-prs",
        "detail-prs",
        copy::TRIAGE_PARTIAL,
        copy::TRIAGE_COMMENTS,
        copy::TRIAGE_DETAILS,
        copy::JIRA_DEVELOPMENT,
    ];
    let sections: Vec<_> = selectors
        .iter()
        .filter_map(|selector| support::bounds(window, (*selector).into()))
        .collect();
    assert_eq!(sections.len(), selectors.len());
    for pair in sections.windows(2) {
        assert!(pair[0].bottom() <= pair[1].top(), "{pair:?}");
    }
}

#[test]
fn rich_issue_fields_preserve_placeholders_without_repeating_state_or_project() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| {
        Host(Box::new(|_, _| {
            let issue = serde_json::from_value(serde_json::json!({
                "connectionId": "yt", "issueId": "NGG-4286", "summary": "Issue",
                "project": {"key": "NGG", "name": "NGG"}, "stateCategory": "open",
                "state": {"name": "Open"}, "assignees": [], "labels": [], "linkedIssues": []
            }))
            .expect("issue");
            molecules::issue_detail_content(
                &issue,
                |_, text| div().child(text).into_any_element(),
                None,
                None,
                div(),
                |_, content| content,
            )
            .into_any_element()
        }))
    });
    support::redraw(window);
    assert!(support::bounds(window, ISSUE_RICH_CONTENT_SELECTOR.into()).is_some());
    for (label, value, present) in [
        (copy::ISSUES_COLUMN_ASSIGNEE, copy::ISSUE_UNASSIGNED, true),
        (copy::ISSUE_FIELD_REPORTER, "–", true),
        (copy::ISSUE_FIELD_STATE, "Open", false),
        (copy::ISSUE_FIELD_PROJECT, "NGG", false),
    ] {
        assert_eq!(
            support::bounds(window, format!("{label}:{value}")).is_some(),
            present,
            "{label}"
        );
    }
}

#[test]
fn issue_pane_builds_rich_content_only_when_expanded_or_jira() {
    use gitvane_core::issue_intake::{IssueCursor, IssueListing};
    use gitvane_gpui::model::IssuesAction;
    use shared_types::{TrackerConnection, TrackerSource};

    let root = tempfile::tempdir().expect("temporary directory");
    let path = crate::repository_mount::init_repository(root.path());
    crate::repository_mount::commit_files(
        &path,
        &[("issue.txt".into(), "Issue fixture".into())],
        "Initial commit",
    );
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut cx = TestAppContext::single();
    let (shell, dashboard, window) = crate::repository_mount::mount(&mut cx, &runtime, root.path());
    let repository = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    repository.update(window, |view, cx| {
        view.show_subview(gitvane_gpui::model::RepositorySubview::Issues, cx)
    });
    let jobs = dashboard.read_with(&*window, |dashboard, _| dashboard.jobs().clone());
    crate::repository_mount::wait_until(window, "Issues panel ready with settled jobs", |window| {
        jobs.read_with(&*window, |jobs, _| jobs.active_count() == 0)
            && support::bounds(window, ISSUES_PANEL_SELECTOR.into()).is_some()
    });
    for jira in [false, true] {
        repository.update(window, |view, cx| {
            let issue = serde_json::from_value(serde_json::json!({
                "connectionId": "yt", "issueId": "NGG-4283", "summary": "Open issue",
                "project": {"key": "NGG", "name": "NGG"}, "stateCategory": "open",
                "assignees": [], "labels": [], "linkedIssues": [],
                "descriptionExcerpt": "A **description**"
            }))
            .expect("issue fixture");
            let generation = view.issues.begin_refresh();
            assert!(view.issues.apply(
                generation,
                IssueListing {
                    issues: vec![issue],
                    connections: vec![TrackerConnection {
                        connection_id: "yt".into(),
                        base_url: "https://tracker.example.com/".into(),
                        label: "Tracker".into(),
                        source: if jira { TrackerSource::Jira } else { TrackerSource::YouTrack }
                    }],
                    linked: true,
                    failures: vec![],
                    stale: false,
                    cursor: IssueCursor::new(),
                },
                false
            ));
            assert_eq!(view.issues.visible().len(), 1);
            view.issues_action(IssuesAction::SelectIssue(0), cx);
            assert_eq!(view.issues.selected_index(), Some(0));
        });
        support::redraw(window);
        assert!(support::bounds(window, ISSUE_DETAIL_SELECTOR.into()).is_some());
        assert_eq!(support::bounds(window, ISSUE_RICH_CONTENT_SELECTOR.into()).is_some(), jira);
        assert_eq!(support::bounds(window, ISSUE_CARD_SECTIONS_SELECTOR.into()).is_some(), !jira);
        repository.update(window, |view, cx| view.issues_action(IssuesAction::OpenIssue(0), cx));
        support::redraw(window);
        assert!(support::bounds(window, ISSUE_RICH_CONTENT_SELECTOR.into()).is_some());
        assert!(support::bounds(window, ISSUE_CARD_SECTIONS_SELECTOR.into()).is_none());
        repository.update(window, |view, cx| view.issues_action(IssuesAction::CloseDetail, cx));
    }
}

#[test]
fn shared_content_layout_preserves_row_column_wrap_and_slot_styles() {
    use gitvane_gpui::molecules::content_layout as layout;
    use gpui::{Div, FlexDirection, StyleRefinement, Styled, px};

    fn style(mut element: Div) -> StyleRefinement {
        let mut style = element.style().clone();
        style.flex_direction.get_or_insert(FlexDirection::Row);
        style
    }

    let pairs = [
        (layout::row(layout::COMPACT), div().flex().gap_1()),
        (layout::inline(layout::NORMAL), div().flex().items_center().gap_2()),
        (layout::inline(layout::LOOSE), gpui_base::h_flex().gap_3()),
        (layout::column(layout::WIDE), gpui_base::v_flex().gap_4()),
        (layout::wrap(px(12.0)), div().flex().flex_wrap().gap(px(12.0))),
        (layout::flexible(), div().flex_1().min_w_0()),
    ];
    for (shared, original) in pairs {
        assert_eq!(style(shared), style(original));
    }
}

#[test]
fn rich_linked_rows_keep_state_within_a_narrow_aside() {
    const WIDTH: f32 = 380.0;
    const STATE: &str = "In progress";
    let summary = "A linked issue with a long summary ".repeat(20);
    let label = copy::issue_linked_line("relates", "NGG-1", &summary);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(move |_, _| {
        Host(Box::new(move |_, _| {
            let issue = serde_json::from_value(serde_json::json!({
                "connectionId": "jira", "issueId": "NGG-3718", "summary": "Issue",
                "project": {"key": "NGG", "name": "NGG"}, "stateCategory": "open",
                "assignees": [], "labels": [],
                "linkedIssues": [{"linkType": "relates", "issueId": "NGG-1",
                    "summary": summary, "state": {"name": STATE}},
                    {"linkType": "relates", "issueId": "NGG-2", "summary": "Short"}]
            }))
            .expect("issue");
            div()
                .w(gpui::px(WIDTH))
                .child(molecules::issue_detail_content(
                    &issue,
                    |_, text| div().child(text).into_any_element(),
                    None,
                    None,
                    div(),
                    |label, content| div().debug_selector(move || label.into()).child(content),
                ))
                .into_any_element()
        }))
    });
    support::redraw(window);
    let section =
        support::bounds(window, copy::TRIAGE_LINKS.into()).expect("linked issues section");
    let row = support::bounds(window, label).expect("linked issue row");
    let state = support::bounds(window, STATE.into()).expect("linked issue state remains visible");
    assert!(section.size.width > gpui::px(0.0));
    assert!(section.size.width <= gpui::px(WIDTH));
    assert!(row.left() >= section.left() && row.right() <= section.right());
    assert!(state.left() > row.left() && state.right() <= row.right());
    let short = support::bounds(window, copy::issue_linked_line("relates", "NGG-2", "Short"))
        .expect("short linked issue row");
    assert!(row.size.height <= short.size.height.max(state.size.height));
}
