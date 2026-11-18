use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, div, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, action_click, badge, icon_button,
    muted_text, section_title, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_BANNER_SELECTOR, DEPENDENCY_HEADER_SCAN_ID, DEPENDENCY_HISTORY_TAG_ID,
    DEPENDENCY_ONLINE_PILL_ID, DEPENDENCY_SETTINGS_ID, DEPENDENCY_SURFACE_ROW,
    dependency_row_selector,
};
use crate::model::{DependencyAction, DependencyBannerView, DependencyRowView};
use crate::molecules::dependency_status_icon;
use crate::theme;

pub fn dependency_row(row: &DependencyRowView) -> Div {
    let selector = dependency_row_selector(&row.path);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_2()
        .child(dependency_status_icon(DEPENDENCY_SURFACE_ROW, &row.path, row.status))
        .child(div().truncate().child(SharedString::from(row.path.clone())))
        .child(muted_text(SharedString::from(row.summary.clone())))
}

fn online_pill(view: &DependencyBannerView) -> impl IntoElement {
    let (label, tone, tooltip) = if view.online {
        (copy::DEPENDENCY_ONLINE_ON, BadgeTone::Success, copy::DEPENDENCY_ONLINE_ENABLED_TOOLTIP)
    } else {
        (copy::DEPENDENCY_ONLINE_OFF, BadgeTone::Neutral, copy::DEPENDENCY_ONLINE_DISABLED_TOOLTIP)
    };
    div()
        .id(ElementId::from(DEPENDENCY_ONLINE_PILL_ID))
        .debug_selector(|| DEPENDENCY_ONLINE_PILL_ID.to_owned())
        .tooltip(text_tooltip(tooltip))
        .child(badge(label, tone))
}

pub fn dependency_banner(
    view: &DependencyBannerView,
    history: bool,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let scan = view.online.then(|| {
        icon_button(
            DEPENDENCY_HEADER_SCAN_ID,
            IconName::ScanSearch,
            copy::DEPENDENCY_SCAN_ONLINE,
            IconButtonKind::Compact { enabled: !view.loading },
            action_click(on_action, DependencyAction::Scan),
        )
    });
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
                .children(history.then(|| {
                    div()
                        .id(ElementId::from(DEPENDENCY_HISTORY_TAG_ID))
                        .debug_selector(|| DEPENDENCY_HISTORY_TAG_ID.to_owned())
                        .tooltip(text_tooltip(copy::DEPENDENCY_HISTORY_TOOLTIP))
                        .child(badge(copy::DEPENDENCY_HISTORY_TAG, BadgeTone::Neutral))
                }))
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(online_pill(view))
                        .children(scan)
                        .child(icon_button(
                            DEPENDENCY_SETTINGS_ID,
                            IconName::Settings,
                            copy::DEPENDENCY_SETTINGS,
                            IconButtonKind::Compact { enabled: true },
                            action_click(on_action, DependencyAction::OpenSettings),
                        )),
                ),
        )
        .children(view.rows.iter().map(dependency_row))
}
