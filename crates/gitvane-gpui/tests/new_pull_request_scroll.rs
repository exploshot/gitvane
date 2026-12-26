use std::rc::Rc;

use gitvane_core::new_pull_request::{HeadState, PullRequestOffer};
use gitvane_gpui::element_ids::{NEW_PR_PEOPLE_ID, NEW_PR_SCROLL_ID};
use gitvane_gpui::model::{NewPullRequestAction, NewPullRequestForm};
use gitvane_gpui::organisms::new_pull_request_modal;
use gpui::prelude::*;
use gpui::{
    Context, FocusHandle, Render, ScrollDelta, ScrollEvent, ScrollHandle, TestAppContext, Window,
    div, point, px, size,
};
use shared_types::provider::ProviderRepository;

use crate::support;

const WINDOW_WIDTH_PX: f32 = 1100.0;
const WINDOW_HEIGHT_PX: f32 = 700.0;
const WHEEL_STEPS: usize = 40;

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
        borrowed_from: None,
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
    }
}

#[test]
fn the_wheel_reaches_reviewers_and_labels_inside_a_1100x700_window() {
    let mut form = NewPullRequestForm::default();
    form.receive(offer());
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
    for _ in 0..WHEEL_STEPS {
        window.simulate_event(ScrollEvent {
            position: point(body.center().x, body.top() + px(1.0)),
            delta: ScrollDelta::Lines(point(0.0, -1.0)),
            ..Default::default()
        });
        support::redraw(window);
    }

    let people = support::bounds(window, NEW_PR_PEOPLE_ID.to_owned()).expect("people fields");
    assert!(people.top() >= body.top() && people.bottom() <= body.bottom(), "{people:?} {body:?}");
}
