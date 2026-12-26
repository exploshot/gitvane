use std::rc::Rc;

use gitvane_core::new_pull_request::{HeadState, PullRequestOffer, PullRequestSubmission};
use gitvane_gpui::element_ids::{NEW_PR_PEOPLE_ID, NEW_PR_SCROLL_ID};
use gitvane_gpui::model::{NewPullRequestAction, NewPullRequestForm};
use gitvane_gpui::organisms::new_pull_request_modal;
use gpui::prelude::*;
use gpui::{Context, FocusHandle, Render, ScrollHandle, TestAppContext, Window, div, px, size};
use shared_types::provider::ProviderRepository;

use crate::support;

const WINDOW_WIDTH_PX: f32 = 1100.0;
const WINDOW_HEIGHT_PX: f32 = 700.0;
const CHOSEN: [&str; 6] =
    ["alexandra", "benedict", "cornelius", "dominique", "evangeline", "frederick"];

struct FormHost {
    form: NewPullRequestForm,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Render for FormHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(new_pull_request_modal(
            &self.form,
            &self.focus,
            &self.scroll,
            &(Rc::new(|_: NewPullRequestAction, _: &mut gpui::App| {}) as _),
        ))
    }
}

fn offer() -> PullRequestOffer {
    PullRequestOffer {
        repository: ProviderRepository {
            connection_id: "connection".to_owned(),
            remote_id: "1".to_owned(),
            full_path: "owner/name".to_owned(),
            web_url: "https://example.com/owner/name".to_owned(),
            can_write: true,
        },
        targets: vec!["owner/name".to_owned()],
        borrowed_from: Some("upstream-organisation/upstream-name".to_owned()),
        fork: None,
        remote_name: "origin".to_owned(),
        head_branch: "topic".to_owned(),
        head_state: HeadState::Published,
        bases: vec!["main".to_owned()],
        base_branch: "main".to_owned(),
        title: "topic".to_owned(),
        body: String::new(),
        labels: Ok(vec!["bug".to_owned()]),
        template_failure: None,
        templates: Vec::new(),
    }
}

#[test]
fn reviewers_and_labels_are_visible_without_scrolling_at_1100x700() {
    let mut form = NewPullRequestForm::default();
    form.receive(offer());
    for name in CHOSEN {
        form.apply(&NewPullRequestAction::PickReviewer(name.to_owned()));
        form.apply(&NewPullRequestAction::PickLabel(name.to_owned()));
    }
    form.settle(&PullRequestSubmission::AlreadyOpen {
        number: 1,
        web_url: "https://example.com/owner/name/pull/1".to_owned(),
    });
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(move |_, cx| FormHost {
        form,
        focus: cx.focus_handle(),
        scroll: ScrollHandle::new(),
    });
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(WINDOW_HEIGHT_PX)));
    support::redraw(window);

    let body = support::bounds(window, NEW_PR_SCROLL_ID.to_owned()).expect("form body");
    let people = support::bounds(window, NEW_PR_PEOPLE_ID.to_owned()).expect("people fields");
    assert!(people.top() >= body.top() && people.bottom() <= body.bottom(), "{people:?} {body:?}");
}
