use gpui::{Context, Entity, IntoElement, Render, Window};

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{PR_HOVERCARD_BROWSER_ID, PR_HOVERCARD_OPEN_ID};
use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{PullRequestRowView, RepositorySubview};
use gitvane_gpui::views::RepositoryView;

use crate::{click_support, issue_open, pull_request_support, support};

const NUMBER: i32 = 7;
const URL: &str = "https://example.test/octo/widgets/pull/7";

struct Host {
    repository: Entity<RepositoryView>,
    row: PullRequestRowView,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.repository.update(cx, |view, cx| view.stack_pull_request_hovercard(&self.row, cx))
    }
}

fn click_card(url: Option<&str>, browser: bool) -> Option<String> {
    issue_open::with_repository_app(|repository, messages, cx| {
        let mut rows = pull_request_support::listed_rows(vec![pull_request_support::pull_request(
            NUMBER, false,
        )]);
        assert_eq!(rows.len(), 1);
        let mut row = rows.remove(0);
        row.web_url = url.map(str::to_owned);
        let host = Host { repository: repository.clone(), row };
        let (_, window) = cx.add_window_view(move |_, _| host);
        support::redraw(window);
        let primary = support::bounds(window, PR_HOVERCARD_OPEN_ID.into()).expect("primary");
        if let Some(browser) = support::bounds(window, PR_HOVERCARD_BROWSER_ID.into()) {
            assert!(primary.origin.y <= browser.origin.y);
            if primary.origin.y == browser.origin.y {
                assert!(primary.origin.x < browser.origin.x);
            }
        }
        assert_eq!(
            support::bounds(window, PR_HOVERCARD_BROWSER_ID.into()).is_some(),
            url.is_some()
        );
        let before = repository.read_with(window, |view, _| view.subview());
        assert_ne!(before, RepositorySubview::PullRequests);
        click_support::click(
            window,
            if browser { PR_HOVERCARD_BROWSER_ID } else { PR_HOVERCARD_OPEN_ID }.into(),
        );
        repository.read_with(window, |view, _| {
            assert_eq!(
                view.subview(),
                if browser { before } else { RepositorySubview::PullRequests }
            );
        });
        if browser && url != Some(URL) {
            messages.read_with(window, |messages, _| {
                let refusals: Vec<_> = messages
                    .entries()
                    .iter()
                    .filter(|message| message.summary.as_ref() == copy::REVIEW_OPEN_FAILED)
                    .collect();
                assert_eq!(refusals.len(), 1);
                assert_eq!(refusals[0].severity, MessageSeverity::Error);
            });
        }
    })
}

#[test]
fn stack_card_primary_opens_in_app_with_or_without_a_web_url() {
    assert_eq!(click_card(Some(URL), false), None);
    assert_eq!(click_card(None, false), None);
}

#[test]
fn stack_card_browser_action_opens_only_the_browser() {
    assert_eq!(click_card(Some(URL), true).as_deref(), Some(URL));
}

#[test]
fn stack_card_browser_action_reports_an_unsafe_url() {
    assert_eq!(click_card(Some("file:///provider-entity"), true), None);
}
