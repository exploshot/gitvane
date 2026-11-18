use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, button, icon_button,
    muted_text, section_title,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_DETAIL_CLOSE_ID, DEPENDENCY_DETAIL_SELECTOR, DEPENDENCY_REFRESH_ID,
    DEPENDENCY_SCAN_ID, DEPENDENCY_SURFACE_PANE, DEPENDENCY_SYNC_ID,
};
use crate::model::{DependencyAction, DependencyDetailView};
use crate::molecules::{dependency_entry, dependency_status_icon};
use crate::theme;

fn lines(title: &'static str, entries: &[String]) -> Div {
    div()
        .flex()
        .flex_col()
        .child(section_title(title))
        .children(entries.iter().map(|entry| muted_text(SharedString::from(entry.clone()))))
}

pub fn dependency_detail_pane(
    view: &DependencyDetailView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let heading = div()
        .flex()
        .items_center()
        .gap_2()
        .child(dependency_status_icon(DEPENDENCY_SURFACE_PANE, &view.name, view.status))
        .child(div().min_w_0().truncate().child(SharedString::from(view.name.clone())))
        .child(div().ml_auto().child(icon_button(
            DEPENDENCY_DETAIL_CLOSE_ID,
            IconName::X,
            copy::DEPENDENCY_DETAIL_CLOSE,
            IconButtonKind::Compact { enabled: true },
            action_click(on_action, DependencyAction::CloseDetail),
        )));
    let actions = div()
        .flex()
        .items_center()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            DEPENDENCY_REFRESH_ID,
            copy::DEPENDENCY_REFRESH,
            true,
            action_click(on_action, DependencyAction::Refresh),
        ))
        .child(button(
            ButtonKind::Secondary,
            DEPENDENCY_SCAN_ID,
            copy::DEPENDENCY_SCAN,
            view.online,
            action_click(on_action, DependencyAction::Scan),
        ))
        .child(button(
            ButtonKind::Secondary,
            DEPENDENCY_SYNC_ID,
            copy::DEPENDENCY_SYNC,
            view.online,
            action_click(on_action, DependencyAction::SyncCorpus),
        ));
    div()
        .debug_selector(|| DEPENDENCY_DETAIL_SELECTOR.to_owned())
        .id(DEPENDENCY_DETAIL_SELECTOR)
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .w(px(theme::DEPENDENCY_DETAIL_WIDTH_PX))
        .h_full()
        .p(px(theme::PANEL_PADDING_X_PX))
        .border_l_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface_raised))
        .overflow_y_scroll()
        .child(heading)
        .child(muted_text(SharedString::from(view.summary.clone())))
        .child(actions)
        .children(view.rows.iter().map(dependency_entry))
        .child(lines(copy::DEPENDENCY_COMPARE_TITLE, &view.comparison))
        .child(lines(copy::DEPENDENCY_EVIDENCE_TITLE, &view.evidence))
        .child(lines(copy::DEPENDENCY_CORPUS_TITLE, &view.corpus))
}
