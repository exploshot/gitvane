use std::path::PathBuf;
use std::rc::Rc;

use gitvane_core::cli_link::CliLink;
use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::element_ids::{
    CLI_LINK_ACTION_ID, CLI_LINK_ROW_SELECTOR, UPDATE_CHECK_ROW_SELECTOR,
};
use gitvane_gpui::organisms::{UpdateAction, UpdateSettings, update_settings};
use gpui::prelude::*;
use gpui::{Context, TestAppContext, Window, div, px};

use crate::support;

const HOST_WIDTH_PX: f32 = 640.0;

struct RowHost(CliLink);

impl Render for RowHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let on_action: ActionHandler<UpdateAction> = Rc::new(|_, _| {});
        let state =
            UpdateSettings { release: None, cli_link: Some(self.0.clone()), linking: false };
        div().w(px(HOST_WIDTH_PX)).child(update_settings(state, &on_action))
    }
}

fn shown(link: CliLink, selector: &str) -> bool {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| RowHost(link));
    support::redraw(window);
    support::bounds(window, selector.to_owned()).is_some()
}

#[test]
fn a_build_without_a_release_tag_offers_to_set_up_gv_and_no_update_check() {
    let link = CliLink::NotSetUp { at: PathBuf::from("bin/gv") };
    assert!(shown(link.clone(), CLI_LINK_ROW_SELECTOR));
    assert!(shown(link.clone(), CLI_LINK_ACTION_ID));
    assert!(!shown(link, UPDATE_CHECK_ROW_SELECTOR));
}

#[test]
fn a_copy_without_gv_shows_the_row_without_a_control() {
    assert!(shown(CliLink::NotBundled, CLI_LINK_ROW_SELECTOR));
    assert!(!shown(CliLink::NotBundled, CLI_LINK_ACTION_ID));
}
