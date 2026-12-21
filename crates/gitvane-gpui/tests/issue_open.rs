use std::rc::Rc;

use gitvane_gpui::element_ids::{
    ISSUE_CARD_OPEN_ID, ISSUE_DETAIL_OPEN_ID, ISSUE_DETAIL_OVERFLOW_ID, ISSUE_DETAIL_SELECTOR,
};
use gitvane_gpui::model::{CardView, IssuesAction, IssuesModel};
use gitvane_gpui::molecules::issue_hovercard;
use gitvane_gpui::organisms::{IssueDetail, IssuesHandler, IssuesPanel, JiraInputs, issues_panel};
use gpui::prelude::*;
use gpui::{AppContext, Context, IntoElement, Render, ScrollHandle, TestAppContext, Window, div};

use crate::{click_support, issue_intake, support};

struct Host {
    model: IssuesModel,
    scroll: ScrollHandle,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let handler: IssuesHandler = Rc::new(move |action, cx| {
            entity.update(cx, |host, cx| {
                match action {
                    IssuesAction::OpenIssue(index) => {
                        let _ = host.model.select(index);
                        host.model.expand_detail();
                    }
                    IssuesAction::SetDetailMenu(open) => host.model.set_detail_menu(open),
                    _ => {}
                }
                cx.notify();
            });
        });
        let visible = self.model.visible();
        let issue = visible[0];
        let view = self.model.view_for(issue, &[]);
        if self.model.selected().is_none() {
            let on_open = Rc::clone(&handler);
            return div().child(issue_hovercard(
                &CardView::tracker(&view, issue),
                None,
                Box::new(move |_, _, cx| on_open(IssuesAction::OpenIssue(0), cx)),
            ));
        }
        let body = self.model.body();
        issues_panel(
            IssuesPanel {
                body: &body,
                previews: &visible,
                now: 0,
                states: self.model.offered_states(),
                state: self.model.state(),
                sort: self.model.sort(),
                cached: false,
                hide_reviewed: false,
                status_menu: false,
                review: None,
                scope: self.model.filter(),
                input: div(),
                list: div().id("test-issues"),
                scroll: &self.scroll,
                show_source: false,
                card: None,
                detail: Some(IssueDetail {
                    index: 0,
                    view: &view,
                    issue,
                    transitions: &[],
                    chosen_transition: 0,
                    menu_open: self.model.detail_menu_open(),
                    expanded: self.model.detail_expanded(),
                    rich: None,
                    jira: JiraInputs {
                        comment: div(),
                        pull_request_url: div(),
                        pull_request_title: div(),
                        busy: false,
                        can_comment: false,
                        can_link: false,
                    },
                }),
            },
            &handler,
            &Rc::new(|_, _, _, _| {}),
            &Rc::new(|_, _, _| {}),
        )
    }
}

fn mount(cx: &mut TestAppContext) -> &mut gpui::VisualTestContext {
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| Host {
        model: issue_intake::loaded(true),
        scroll: ScrollHandle::new(),
    });
    support::redraw(window);
    window
}

#[test]
fn hovercard_open_shows_issue_details_without_opening_a_browser() {
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx);
    assert!(support::bounds(window, ISSUE_DETAIL_SELECTOR.to_owned()).is_none());
    click_support::click(window, ISSUE_CARD_OPEN_ID.to_owned());
    support::redraw(window);
    assert!(support::bounds(window, ISSUE_DETAIL_SELECTOR.to_owned()).is_some());
    assert_eq!(window.opened_url(), None);
}

#[test]
fn browser_action_is_only_visible_inside_the_detail_overflow_menu() {
    let mut cx = TestAppContext::single();
    let window = mount(&mut cx);
    click_support::click(window, ISSUE_CARD_OPEN_ID.to_owned());
    support::redraw(window);
    assert!(support::bounds(window, ISSUE_DETAIL_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, ISSUE_DETAIL_OPEN_ID.to_owned()).is_none());
    click_support::click(window, ISSUE_DETAIL_OVERFLOW_ID.to_owned());
    support::redraw(window);
    assert!(support::bounds(window, ISSUE_DETAIL_OPEN_ID.to_owned()).is_some());
    assert_eq!(window.opened_url(), None);
}

#[test]
fn tracker_detail_keeps_the_full_body_and_comment_thread() {
    use shared_types::{IssueComment, IssueDetails};

    let mut model = issue_intake::loaded(true);
    let (generation, _) = model.select(0).expect("tracker detail read");
    let mut detail = model.visible()[0].clone();
    let details = IssueDetails {
        jira: None,
        description: Some("Full body beyond the list excerpt".to_owned()),
        comments: Some(vec![IssueComment {
            body: "A reply with **Markdown**".to_owned(),
            author: Some("ada".to_owned()),
            created_at_millis: 42,
        }]),
        linked_issues: None,
        linked_pull_requests: None,
        partial: false,
    };
    detail.details = Some(details.clone());
    assert!(model.settle_description(generation, Some(Box::new(detail))));
    let visible = model.visible();
    assert!(!visible.is_empty());
    assert_eq!(model.detail_issue(visible[0]).details.as_ref(), Some(&details));
}
