use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, action_click, badge, compact_button, muted_text, section_title,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_DETAIL_SELECTOR, DEPENDENCY_REFRESH_ID, DEPENDENCY_SCAN_ID, DEPENDENCY_SYNC_ID,
};
use crate::model::{
    DependencyAction, DependencyDetailRowView, DependencyDetailView, DependencyFindingView,
};
use crate::theme;

fn finding(view: &DependencyFindingView) -> Div {
    div()
        .flex()
        .flex_col()
        .pl_2()
        .border_l_1()
        .border_color(rgb(theme::palette().border))
        .child(div().text_sm().child(SharedString::from(view.title.clone())))
        .child(muted_text(SharedString::from(view.severity.clone())))
        .child(muted_text(SharedString::from(view.summary.clone())))
        .child(muted_text(SharedString::from(view.fixed.clone())))
        .child(muted_text(SharedString::from(view.licence.clone())))
}

fn dependency(row: &DependencyDetailRowView) -> Div {
    let mut head = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        .child(muted_text(SharedString::from(row.versions.clone())));
    if row.major_upgrade {
        head = head.child(badge(copy::DEPENDENCY_MAJOR_UPGRADE, BadgeTone::Warning));
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(head)
        .child(muted_text(SharedString::from(row.release.clone())))
        .children(row.findings.iter().map(finding))
}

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
    let actions = div()
        .flex()
        .items_center()
        .gap_2()
        .child(compact_button(
            DEPENDENCY_REFRESH_ID,
            copy::DEPENDENCY_REFRESH,
            true,
            action_click(on_action, DependencyAction::Refresh),
        ))
        .child(compact_button(
            DEPENDENCY_SCAN_ID,
            copy::DEPENDENCY_SCAN,
            view.online,
            action_click(on_action, DependencyAction::Scan),
        ))
        .child(compact_button(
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
        .gap_2()
        .max_h(px(theme::DEPENDENCY_DETAIL_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(view.status, view.tone))
                .child(muted_text(SharedString::from(view.summary.clone()))),
        )
        .child(actions)
        .children(view.rows.iter().map(dependency))
        .child(lines(copy::DEPENDENCY_COMPARE_TITLE, &view.comparison))
        .child(lines(copy::DEPENDENCY_CORPUS_TITLE, &view.corpus))
}
