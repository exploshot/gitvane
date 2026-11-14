use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{
    BadgeTone, HoverHandler, IconButtonKind, IconName, badge, compact_button, icon, icon_button,
    muted_text, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_CARD_CLOSE_ID, DEPENDENCY_CARD_DETAILS_ID, DEPENDENCY_CARD_SELECTOR,
    DEPENDENCY_SURFACE_CARD, dependency_status_id,
};
use crate::model::{
    DependencyCardView, DependencyDetailRowView, DependencyFindingView, DependencyStatus,
};
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;

pub fn dependency_status_icon(surface: &str, key: &str, status: DependencyStatus) -> Stateful<Div> {
    div()
        .id(ElementId::from(dependency_status_id(surface, key)))
        .flex_none()
        .tooltip(text_tooltip(status.text))
        .child(icon(status.icon, status.tone.color()))
}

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
        .child(muted_text(SharedString::from(view.affected_versions.clone())))
        .children(view.ranges.iter().map(|range| muted_text(SharedString::from(range.clone()))))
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
    let findings = if row.findings.is_empty() {
        div().child(muted_text(copy::DEPENDENCY_NO_FINDINGS))
    } else {
        div().flex().flex_col().gap_1().children(row.findings.iter().map(finding))
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(head)
        .child(muted_text(SharedString::from(row.release.clone())))
        .child(findings)
}

pub fn dependency_hovercard(
    view: &DependencyCardView,
    pinned: bool,
    on_hover: HoverHandler,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_details: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut title = div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .child(dependency_status_icon(DEPENDENCY_SURFACE_CARD, &view.row.name, view.status))
        .child(div().truncate().child(SharedString::from(view.row.name.clone())))
        .child(muted_text(SharedString::from(view.ecosystem.clone())));
    if pinned {
        title = title.child(badge(copy::DEPENDENCY_PINNED, BadgeTone::Accent));
    }
    let header =
        hovercard_header().flex().items_center().justify_between().gap_2().child(title).child(
            icon_button(
                DEPENDENCY_CARD_CLOSE_ID,
                IconName::X,
                copy::DEPENDENCY_DETAIL_CLOSE,
                IconButtonKind::Compact { enabled: true },
                on_close,
            ),
        );
    hovercard_frame(DEPENDENCY_CARD_SELECTOR, on_hover).child(header).child(
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
            .child(dependency_entry(&view.row))
            .child(div().flex().justify_end().child(compact_button(
                DEPENDENCY_CARD_DETAILS_ID,
                copy::DEPENDENCY_DETAILS,
                true,
                on_details,
            ))),
    )
}
