use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, MouseButton, MouseDownEvent, SharedString, Stateful, Window, div, px, rgb,
};

use crate::atoms::{IconName, icon, pressable};
use crate::copy;
use crate::element_ids::{ref_row_id, ref_row_selector};
use crate::model::{RefRowKind, RefRowView};
use crate::theme;

fn glyph(kind: RefRowKind) -> IconName {
    match kind {
        RefRowKind::LocalBranch | RefRowKind::RemoteBranch => IconName::GitBranch,
        RefRowKind::Tag => IconName::File,
        RefRowKind::Stash => IconName::Folder,
    }
}

fn counter(text: String, color: u32) -> Div {
    div()
        .flex_none()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_xs()
        .text_color(rgb(color))
        .child(SharedString::from(text))
}

pub fn ref_row(
    row: &RefRowView,
    selected: bool,
    indented: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_context: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = ref_row_selector(&row.id);
    let leading = if indented {
        theme::PANEL_PADDING_X_PX + theme::REF_ROW_INDENT_PX
    } else {
        theme::PANEL_PADDING_X_PX
    };
    let label_color = if row.current { theme::palette().text } else { theme::palette().text_muted };
    let base = div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .gap(px(theme::REF_ROW_GAP_PX))
        .h(px(theme::REF_ROW_HEIGHT_PX))
        .pl(px(leading))
        .pr(px(theme::PANEL_PADDING_X_PX))
        .text_sm()
        .on_mouse_down(MouseButton::Right, on_context)
        .when(selected, |element| element.bg(rgb(theme::palette().surface_raised)))
        .child(icon(glyph(row.kind), label_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(rgb(label_color))
                .child(SharedString::from(row.label.clone())),
        )
        .when(row.current, |element| element.child(icon(IconName::Check, theme::SUCCESS)))
        .when(row.ahead > 0, |element| {
            element.child(counter(copy::ahead(row.ahead), theme::SUCCESS))
        })
        .when(row.behind > 0, |element| {
            element.child(counter(copy::behind(row.behind), theme::BLUE))
        });
    pressable(base, ref_row_id(&row.id), true, on_click)
}
