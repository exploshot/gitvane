use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, action_click, tab_pill};
use crate::copy;
use crate::element_ids::{TAB_DASHBOARD_ID, TAB_REPOSITORY_ID};
use crate::model::{ShellEntry, ShellEntryKind, ShellPage};
use crate::theme;

pub fn tab_strip(
    entries: &[ShellEntry],
    repository_label: SharedString,
    on_select: &ActionHandler<ShellPage>,
) -> Div {
    let strip = div()
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .h(px(theme::TITLEBAR_HEIGHT_PX))
        .pl(px(theme::TITLEBAR_INSET_PX))
        .pr_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface));
    entries.iter().fold(strip, |strip, entry| {
        let (id, label) = match entry.kind {
            ShellEntryKind::Dashboard => {
                (TAB_DASHBOARD_ID, SharedString::from(copy::TAB_DASHBOARD))
            }
            ShellEntryKind::Repository => (TAB_REPOSITORY_ID, repository_label.clone()),
        };
        strip.child(
            tab_pill(div().id(id).text_sm().cursor_pointer().child(label), entry.selected)
                .on_click(action_click(on_select, entry.page)),
        )
    })
}
