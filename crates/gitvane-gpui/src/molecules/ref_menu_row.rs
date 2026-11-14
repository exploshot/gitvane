use gpui::prelude::*;
use gpui::{ClickEvent, Div, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ClickHandler, IconName, IconSize, icon_sized, pressable, ref_glyph, text_tooltip, tone_colors,
};
use crate::copy;
use crate::element_ids::{
    graph_ref_action_id, graph_ref_action_selector, graph_ref_row_id, graph_ref_row_selector,
};
use crate::model::{GraphRefAction, GraphRefView, RefTone};
use crate::molecules::menu_highlight;
use crate::theme;

fn kind_detail(tone: RefTone) -> &'static str {
    match tone {
        RefTone::Remote => copy::GRAPH_REF_KIND_REMOTE,
        RefTone::Tag => copy::GRAPH_REF_KIND_TAG,
        RefTone::Head | RefTone::Tracked | RefTone::Untracked => copy::GRAPH_REF_KIND_LOCAL,
    }
}

fn current_pill() -> Div {
    let color = theme::palette().success;
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::REF_CHIP_HEIGHT_PX))
        .gap(px(theme::REF_CHIP_GAP_PX))
        .px(px(theme::REF_CHIP_PADDING_X_PX))
        .rounded(px(theme::REF_CHIP_RADIUS_PX))
        .border_1()
        .border_color(rgb(color))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(icon_sized(IconName::Check, IconSize::Chip, color))
        .child(copy::GRAPH_REF_MENU_CURRENT)
}

fn action_button(
    entry: &GraphRefView,
    label: &'static str,
    pending: bool,
    on_act: ClickHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let selector = graph_ref_action_selector(&entry.id);
    pressable(
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .h(px(theme::GRAPH_MENU_BUTTON_HEIGHT_PX))
            .px(px(theme::GRAPH_MENU_BUTTON_PADDING_X_PX))
            .rounded(px(theme::REF_CHIP_RADIUS_PX))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface_raised))
            .child(label),
        graph_ref_action_id(&entry.id),
        !pending,
        move |event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            on_act(event, window, cx)
        },
    )
    .when(pending, |button| button.tooltip(text_tooltip(copy::GRAPH_REF_MENU_BUSY)))
}

pub fn ref_menu_title(entry: &GraphRefView) -> SharedString {
    SharedString::from(entry.id.clone())
}

pub fn ref_menu_row(
    entry: &GraphRefView,
    pending: bool,
    highlighted: bool,
    on_act: ClickHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let text = tone_colors(entry.tone).text;
    let detail = match &entry.worktree {
        Some(path) => copy::graph_ref_worktree(path),
        None => kind_detail(entry.tone).to_owned(),
    };
    let title = ref_menu_title(entry);
    let action = match entry.action {
        GraphRefAction::Switch => Some(copy::GRAPH_REF_MENU_SWITCH),
        GraphRefAction::OpenWorktree => Some(copy::GRAPH_REF_MENU_OPEN_WORKTREE),
        GraphRefAction::None => None,
    };
    let row_selector = graph_ref_row_selector(&entry.id);
    let row = div()
        .id(graph_ref_row_id(&entry.id))
        .debug_selector(move || row_selector)
        .tooltip(text_tooltip(title.clone()))
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::GRAPH_MENU_ROW_HEIGHT_PX))
        .gap(px(theme::GRAPH_MENU_ROW_GAP_PX))
        .px(px(theme::GRAPH_MENU_ROW_PADDING_X_PX))
        .text_size(px(theme::GRAPH_MENU_ROW_TEXT_PX))
        .text_color(rgb(palette.text))
        .child(icon_sized(ref_glyph(entry.kind), IconSize::Chip, text))
        .child(
            div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(title)).child(
                div()
                    .truncate()
                    .text_size(px(theme::GRAPH_MENU_DETAIL_TEXT_PX))
                    .text_color(rgb(palette.text_muted))
                    .child(SharedString::from(detail)),
            ),
        )
        .when(entry.current(), |row| row.child(current_pill()))
        .when(entry.worktree.is_some(), |row| {
            row.child(icon_sized(IconName::FolderTree, IconSize::Chip, palette.teal))
        })
        .when_some(action, |row, label| row.child(action_button(entry, label, pending, on_act)))
        .when(entry.action == GraphRefAction::None && !entry.current(), |row| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(theme::GRAPH_MENU_READ_ONLY_TEXT_PX))
                    .text_color(rgb(palette.text_muted))
                    .child(copy::GRAPH_REF_MENU_READ_ONLY),
            )
        });
    menu_highlight(row, highlighted)
}
