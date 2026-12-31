use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, TooltipExt, icon_sized, press, pressable, ref_chip};
use crate::element_ids::SIDEBAR_HEAD_CHIP_ID;
use crate::model::{HeadChip, RefRowKind};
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
    let clean = chip.changes == Some(0) && !chip.unborn;
    let status_color = match chip.changes {
        Some(0) if clean => palette.success,
        None | Some(0) => palette.text_muted,
        Some(_) => palette.warning,
    };
    let frame = layout::inline(px(theme::SPACE_8_PX))
        .debug_selector(|| SIDEBAR_HEAD_CHIP_ID.to_owned())
        .w_full()
        .min_w_0()
        .h(px(theme::sized(theme::HEAD_CHIP_HEIGHT_PX)))
        .px(px(theme::SPACE_8_PX))
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(palette.panel_border))
        .bg(rgb(palette.panel_background))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .child(ref_chip(chip.name.clone(), Some(chip.color), RefRowKind::LocalBranch))
        .children(chip.tracking.map(|(ahead, behind)| {
            layout::row(px(theme::SPACE_4_PX))
                .children(
                    (ahead > 0).then(|| counter(symbols::AHEAD_PREFIX, ahead, palette.success)),
                )
                .children(
                    (behind > 0).then(|| counter(symbols::BEHIND_PREFIX, behind, palette.blue)),
                )
        }))
        .child(
            layout::inline(px(theme::SPACE_4_PX))
                .flex_none()
                .ml_auto()
                .text_color(rgb(status_color))
                .when(clean, |status| {
                    status.child(icon_sized(IconName::Check, IconSize::Branch, status_color))
                })
                .child(SharedString::from(status)),
        );
    pressable(frame, SIDEBAR_HEAD_CHIP_ID, press(on_click)).hint(chip.label())
}
