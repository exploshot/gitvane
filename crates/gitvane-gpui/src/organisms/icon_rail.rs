use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{ActionHandler, IconName, action_click, rail_item};
use crate::element_ids::{RAIL_DASHBOARD_ID, RAIL_REPOSITORY_ID, RAIL_SETTINGS_ID};
use crate::model::{ShellEntry, ShellEntryKind, ShellPage};
use crate::theme;

const RAIL_PADDING_PX: f32 = 8.0;

pub fn icon_rail(
    active: ShellPage,
    entries: &[ShellEntry],
    on_select: &ActionHandler<ShellPage>,
) -> Div {
    let item = |page: ShellPage, id: &'static str, name: IconName, selected: bool| {
        rail_item(id, name, selected).cursor_pointer().on_click(action_click(on_select, page))
    };
    let rail = div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .w(px(theme::RAIL_WIDTH_PX))
        .p(px(RAIL_PADDING_PX))
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface));
    let selected =
        |kind: ShellEntryKind| entries.iter().any(|entry| entry.kind == kind && entry.selected);
    let repository_open = entries.iter().any(|entry| entry.kind == ShellEntryKind::Repository);
    rail.child(item(
        ShellPage::Dashboard,
        RAIL_DASHBOARD_ID,
        IconName::House,
        selected(ShellEntryKind::Dashboard),
    ))
    .when(repository_open, |rail| {
        rail.child(item(
            ShellPage::Workspace,
            RAIL_REPOSITORY_ID,
            IconName::Folder,
            selected(ShellEntryKind::Repository),
        ))
    })
    .child(item(
        ShellPage::Settings,
        RAIL_SETTINGS_ID,
        IconName::Settings,
        active == ShellPage::Settings,
    ))
}
