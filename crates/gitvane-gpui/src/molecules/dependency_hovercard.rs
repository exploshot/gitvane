use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, HoverHandler, badge, muted_text};
use crate::copy;
use crate::element_ids::DEPENDENCY_CARD_SELECTOR;
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::model::{DependencyCardView, DependencyDetailRowView, DependencyFindingView};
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

pub fn dependency_entry(row: &DependencyDetailRowView) -> Div {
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

pub fn dependency_hovercard(view: &DependencyCardView, on_hover: HoverHandler) -> impl IntoElement {
    let header = hovercard_header()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(SharedString::from(view.ecosystem.clone()))
        .child(badge(view.status, view.tone));
    hovercard_frame(DEPENDENCY_CARD_SELECTOR, on_hover)
        .child(header)
        .child(div().p(px(theme::COMMIT_CARD_BODY_PADDING_PX)).child(dependency_entry(&view.row)))
}
