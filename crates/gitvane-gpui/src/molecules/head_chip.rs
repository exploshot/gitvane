use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon_sized, press, pressable};
use crate::copy;
use crate::element_ids::SIDEBAR_HEAD_CHIP_ID;
use crate::model::HeadChip;
use crate::theme;

fn counter(prefix: &str, count: u32, color: u32) -> Div {
    div().text_color(rgb(color)).child(SharedString::from(format!("{prefix}{count}")))
}

pub fn head_chip(
    chip: &HeadChip,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let status = chip.status();
    let status_color = match chip.changes {
        None => palette.text_muted,
        Some(0) => palette.success,
        Some(_) => palette.warning,
    };
    let frame = div()
        .debug_selector(|| SIDEBAR_HEAD_CHIP_ID.to_owned())
        .flex()
        .items_center()
        .gap(px(theme::SPACE_8_PX))
        .w_full()
        .min_w_0()
        .h(px(theme::HEAD_CHIP_HEIGHT_PX))
        .px(px(theme::SPACE_8_PX))
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(palette.panel_border))
        .bg(rgb(theme::composite(
            palette.panel_background,
            theme::tint(palette.teal, theme::HEAD_CHIP_TEAL_PERCENT),
        )))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::TYPE_CAPTION_PX))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::CHIP_GAP_PX))
                .min_w_0()
                .text_color(rgb(palette.teal))
                .child(icon_sized(IconName::GitBranch, IconSize::Branch, palette.teal))
                .child(div().truncate().child(SharedString::from(chip.name.clone()))),
        )
        .children(chip.tracking.map(|(ahead, behind)| {
            div()
                .flex()
                .gap(px(theme::SPACE_4_PX))
                .children((ahead > 0).then(|| counter(copy::AHEAD_PREFIX, ahead, palette.success)))
                .children((behind > 0).then(|| counter(copy::BEHIND_PREFIX, behind, palette.blue)))
        }))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(theme::SPACE_4_PX))
                .ml_auto()
                .text_color(rgb(status_color))
                .when(chip.changes == Some(0), |status| {
                    status.child(icon_sized(IconName::Check, IconSize::Branch, status_color))
                })
                .child(SharedString::from(status)),
        );
    pressable(frame, SIDEBAR_HEAD_CHIP_ID, press(on_click))
}
