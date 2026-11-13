use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, action_click, badge, compact_button, muted_text, section_title,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_BANNER_SELECTOR, DEPENDENCY_DETAIL_TOGGLE_ID, DEPENDENCY_SETTINGS_ID,
    dependency_row_selector,
};
use crate::model::{DependencyAction, DependencyBannerView, DependencyRowView};
use crate::theme;

use super::dependency_detail::dependency_detail_pane;

fn row(row: &DependencyRowView) -> Div {
    let selector = dependency_row_selector(&row.path);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_2()
        .child(badge(row.status, row.tone))
        .child(div().truncate().child(SharedString::from(row.path.clone())))
        .child(muted_text(SharedString::from(row.summary.clone())))
}

pub fn dependency_banner(
    view: &DependencyBannerView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let toggle = if view.detail_open {
        copy::DEPENDENCY_DETAILS_HIDE
    } else {
        copy::DEPENDENCY_DETAILS_SHOW
    };
    div()
        .debug_selector(|| DEPENDENCY_BANNER_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .px(gpui::px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface_raised))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(section_title(copy::DEPENDENCY_TITLE))
                .child(badge(copy::DEPENDENCY_HISTORY_TAG, BadgeTone::Neutral))
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(badge(view.online, BadgeTone::Neutral))
                        .child(compact_button(
                            DEPENDENCY_DETAIL_TOGGLE_ID,
                            toggle,
                            true,
                            action_click(on_action, DependencyAction::ToggleDetail),
                        ))
                        .child(compact_button(
                            DEPENDENCY_SETTINGS_ID,
                            copy::DEPENDENCY_SETTINGS,
                            true,
                            action_click(on_action, DependencyAction::OpenSettings),
                        )),
                ),
        )
        .children(view.rows.iter().map(row))
        .children(view.detail.as_ref().map(|detail| dependency_detail_pane(detail, on_action)))
}
