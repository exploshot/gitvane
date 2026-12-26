use crate::support;
use gitvane_gpui::element_ids::{FOOTER_JOBS_SELECTOR, FOOTER_SYNC_SELECTOR};
use gitvane_gpui::model::{FooterBranch, FooterHead};
use gitvane_gpui::organisms::{FooterWidgets, StatusBarState, status_bar};
use gpui::prelude::*;
use gpui::{Context, TestAppContext, Window, div, px, size};

struct StatusHost;

impl Render for StatusHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_col().size_full().child(status_bar(
            StatusBarState {
                repository: "GitVane".into(),
                review: None,
                unavailable: false,
                branch: Some(FooterBranch {
                    head: FooterHead::Branch("feat/2399-agent-thread".to_owned(), 0),
                    ahead: None,
                    behind: None,
                    changes: 1,
                    fetch_age: "Repository fetched 1 minute ago".to_owned(),
                    fetch_hint: String::new(),
                    fetch_failed: false,
                }),
                messages: div().w(px(200.)).flex_none().child("Recent messages").into_any_element(),
            },
            FooterWidgets {
                jobs: Some(
                    div()
                        .debug_selector(|| FOOTER_JOBS_SELECTOR.to_owned())
                        .w(px(400.))
                        .flex_none()
                        .child("Loading repository history 00:12"),
                ),
                profile_writer: None,
                engine_metrics: None,
                terminal_toggle: None,
                update: None,
                shortcuts_label: Some("Ctrl+?".into()),
                open_shortcuts: Box::new(|_, _, _| {}),
            },
        ))
    }
}

#[gpui::test]
fn branch_details_do_not_overlap_a_job_in_small_or_large_windows(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    support::install_shortcuts(cx);
    let (_, window) = cx.add_window_view(|_, _| StatusHost);
    for (width, height) in [(1100., 700.), (1920., 1080.)] {
        window.simulate_resize(size(px(width), px(height)));
        support::redraw(window);
        let location =
            support::bounds(window, FOOTER_SYNC_SELECTOR.to_owned()).expect("branch details");
        let job = support::bounds(window, FOOTER_JOBS_SELECTOR.to_owned()).expect("running job");
        assert!(location.right() <= job.left(), "overlap at {width}x{height}");
        assert_eq!(job.size.width, px(400.));
    }
}
