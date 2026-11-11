use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use workspace_runtime::dashboard::AttentionKind;

use crate::atoms::ClickHandler;
use crate::atoms::{IconName, SurfaceVariant, muted_text, surface, text_action};
use crate::copy;
use crate::element_ids::{
    ATTENTION_CLEAR_SELECTOR, ATTENTION_FOOTER_ID, ATTENTION_FOOTER_SELECTOR,
    ATTENTION_PANEL_SELECTOR,
};
use crate::model::{AttentionGroupView, AttentionState, AttentionView};
use crate::molecules::{attention_row, panel_header};
use crate::theme;

fn glyph_of(kind: AttentionKind) -> IconName {
    match kind {
        AttentionKind::Conflicts => IconName::TriangleAlert,
        AttentionKind::Changes => IconName::File,
        AttentionKind::Branches => IconName::GitBranch,
        AttentionKind::Unavailable => IconName::CircleX,
    }
}

fn section(group: &AttentionGroupView, on_item: &impl Fn(&AttentionView) -> ClickHandler) -> Div {
    let urgent = group.kind == AttentionKind::Conflicts;
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(group.heading.to_uppercase())),
        )
        .children(group.items.iter().map(|item| {
            let handler = on_item(item);
            attention_row(item, glyph_of(group.kind), urgent, move |event, window, cx| {
                handler(event, window, cx)
            })
        }))
}

fn footer(incomplete: usize, on_status: ClickHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(muted_text(SharedString::from(copy::attention_incomplete(incomplete))))
        .child(div().debug_selector(|| ATTENTION_FOOTER_SELECTOR.to_owned()).child(text_action(
            ATTENTION_FOOTER_ID,
            copy::SHOW_STATUS,
            true,
            move |event, window, cx| on_status(event, window, cx),
        )))
}

pub fn attention_panel(
    state: AttentionState,
    groups: &[AttentionGroupView],
    incomplete: usize,
    checking: bool,
    on_status: ClickHandler,
    on_item: impl Fn(&AttentionView) -> ClickHandler,
) -> Div {
    let body = match state {
        AttentionState::Empty => div().child(muted_text(copy::ATTENTION_EMPTY)),
        AttentionState::Checking => div().child(muted_text(copy::ATTENTION_CHECKING)),
        AttentionState::Clear => div()
            .debug_selector(|| ATTENTION_CLEAR_SELECTOR.to_string())
            .child(muted_text(copy::ATTENTION_CLEAR)),
        AttentionState::Groups => div()
            .flex()
            .flex_col()
            .gap_3()
            .children(groups.iter().map(|group| section(group, &on_item))),
    };
    surface(SurfaceVariant::Standard)
        .debug_selector(|| ATTENTION_PANEL_SELECTOR.to_owned())
        .child(panel_header(copy::ATTENTION_TITLE))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .px(px(theme::PANEL_PADDING_X_PX))
                .pb_3()
                .child(body)
                .children((!checking && incomplete > 0).then(|| footer(incomplete, on_status))),
        )
}
