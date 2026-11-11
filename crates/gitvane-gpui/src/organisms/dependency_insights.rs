use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{BadgeTone, badge, muted_text, section_title};
use crate::copy;
use crate::element_ids::{DEPENDENCY_BANNER_SELECTOR, dependency_row_selector};
use crate::model::{DependencyBannerView, DependencyRowView};
use crate::theme;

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

pub fn dependency_banner(view: &DependencyBannerView) -> Div {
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
                .child(div().ml_auto().child(badge(view.online, BadgeTone::Neutral))),
        )
        .children(view.rows.iter().map(row))
}
