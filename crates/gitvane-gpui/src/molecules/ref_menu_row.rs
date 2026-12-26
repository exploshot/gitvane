use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ButtonKind, ClickHandler, IconName, IconSize, TooltipExt, button, icon_sized, press_if,
    ref_glyph,
};
use crate::copy;
use crate::element_ids::{graph_ref_action_id, graph_ref_row_id, graph_ref_row_selector};
use crate::model::{GraphRefAction, GraphRefView};
use crate::molecules::menu_highlight;
use crate::theme;
use gpui_base::v_flex;

fn current_pill() -> Div {
    let color = theme::palette().success;
    layout::inline(px(theme::CHIP_GAP_PX))
        .flex_none()
        .h(px(theme::sized(theme::REF_CHIP_HEIGHT_PX)))
        .px(px(theme::CHIP_PADDING_X_PX))
        .rounded(px(theme::RADIUS_SM_PX))
        .border_1()
        .border_color(rgb(color))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(icon_sized(IconName::Check, IconSize::Chip, color))
        .child(copy::GRAPH_REF_MENU_CURRENT)
}

pub fn ref_menu_title(entry: &GraphRefView) -> SharedString {
    SharedString::from(entry.name.clone())
}

pub fn ref_menu_row(
    entry: &GraphRefView,
    pending: bool,
    highlighted: bool,
    on_act: ClickHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let text = match entry.tone {
        crate::model::RefTone::Head => palette.teal,
        crate::model::RefTone::Tracked => palette.blue,
        crate::model::RefTone::Untracked => palette.pink,
        crate::model::RefTone::Remote => palette.accent,
        crate::model::RefTone::Tag => palette.text_secondary,
    };
    let detail = match &entry.worktree {
        Some(path) => copy::graph_ref_worktree(path),
        None => entry.kind_label().to_owned(),
    };
    let title = ref_menu_title(entry);
    let action = match entry.action {
        GraphRefAction::Switch => Some(copy::GRAPH_REF_MENU_SWITCH),
        GraphRefAction::OpenWorktree => Some(copy::GRAPH_REF_MENU_OPEN_WORKTREE),
        GraphRefAction::None => None,
    };
    let row_selector = graph_ref_row_selector(&entry.id);
    let row = layout::inline(px(theme::SPACE_6_PX))
        .id(graph_ref_row_id(&entry.id))
        .debug_selector(move || row_selector)
        .flex_none()
        .h(px(theme::GRAPH_MENU_ROW_HEIGHT_PX))
        .px(px(theme::SPACE_8_PX))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .text_color(rgb(palette.text))
        .child(icon_sized(ref_glyph(entry.kind), IconSize::Chip, text))
        .child(
            v_flex().flex_1().min_w_0().child(div().truncate().child(title)).child(
                div()
                    .truncate()
                    .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                    .text_color(rgb(palette.text_muted))
                    .child(SharedString::from(detail)),
            ),
        )
        .when(entry.current(), |row| row.child(current_pill()))
        .when(entry.worktree.is_some(), |row| {
            row.child(icon_sized(IconName::FolderTree, IconSize::Chip, palette.teal))
        })
        .when_some(action, |row, label| {
            row.child(
                button(
                    ButtonKind::Secondary,
                    graph_ref_action_id(&entry.id),
                    label,
                    press_if(!pending, move |event, window, cx| {
                        cx.stop_propagation();
                        on_act(event, window, cx)
                    }),
                )
                .when(pending, |button| button.hint(copy::GRAPH_REF_MENU_BUSY)),
            )
        })
        .when(entry.action == GraphRefAction::None && !entry.current(), |row| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(theme::sized(theme::TEXT_10_PX)))
                    .text_color(rgb(palette.text_muted))
                    .child(copy::GRAPH_REF_MENU_READ_ONLY),
            )
        });
    menu_highlight(row, highlighted)
}
