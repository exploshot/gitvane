use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, count_badge, icon_sized, pressable, text_tooltip};
use crate::copy;
use crate::element_ids::{
    ref_folder_id, ref_folder_selector, remote_fetch_id, remote_fetch_selector,
    stash_drop_decision_id, stash_drop_decision_selector, stash_row_button_id,
    stash_row_button_selector, subtree_pull_id, subtree_pull_selector,
};
use crate::model::{BranchDrag, RefFolder, StashRowAction};
use crate::molecules::DragPreview;
use crate::theme;

pub fn ref_folder_row(
    folder: &RefFolder,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = ref_folder_selector(&folder.key);
    let chevron = if folder.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let muted = theme::palette().text_muted;
    let row = div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap(px(theme::REF_ROW_GAP_PX))
        .h(px(theme::REF_ROW_HEIGHT_PX))
        .mx(px(theme::REF_ROW_INSET_PX))
        .pl(px(theme::REF_ROW_PADDING_X_PX + theme::REF_ROW_INDENT_PX * folder.depth as f32))
        .pr(px(theme::REF_ROW_PADDING_X_PX))
        .text_size(px(theme::REF_ROW_TEXT_PX))
        .text_color(rgb(muted))
        .child(icon_sized(chevron, IconSize::Branch, muted))
        .child(icon_sized(IconName::Folder, IconSize::Nav, muted))
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(folder.name.clone())))
        .child(count_badge(folder.count.to_string()));
    pressable(row, ref_folder_id(&folder.key), true, on_toggle)
}

pub fn branch_drag_source(row: Stateful<Div>, id: &str, label: &str) -> Stateful<Div> {
    let label = SharedString::from(label.to_owned());
    row.on_drag(BranchDrag { id: id.to_owned() }, move |_, _, _, cx| {
        cx.new(|_| DragPreview { label: label.clone() })
    })
}

pub fn branch_drop_target(
    row: Stateful<Div>,
    on_drop: impl Fn(&BranchDrag, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    row.drag_over::<BranchDrag>(|style, _, _, _| style.bg(theme::palette().accent_bg.rgba()))
        .on_drop::<BranchDrag>(on_drop)
}

pub fn remote_fetch_button(
    remote: &str,
    enabled: bool,
    on_fetch: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = remote_fetch_selector(remote);
    pressable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(theme::SIDEBAR_ACTION_PX))
            .rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX))
            .child(icon_sized(IconName::Download, IconSize::Nav, theme::palette().text_secondary)),
        remote_fetch_id(remote),
        enabled,
        on_fetch,
    )
    .debug_selector(move || selector)
    .tooltip(text_tooltip(copy::sidebar_fetch_remote(remote)))
    .hover(|hover| hover.bg(rgb(theme::palette().surface_raised)))
}

fn row_button(
    selector: String,
    id: SharedString,
    icon: IconName,
    tooltip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(theme::SIDEBAR_ACTION_PX))
            .rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX))
            .child(icon_sized(icon, IconSize::Nav, theme::palette().text_secondary)),
        id,
        true,
        on_click,
    )
    .debug_selector(move || selector)
    .tooltip(text_tooltip(tooltip))
    .hover(|hover| hover.bg(rgb(theme::palette().surface_raised)))
}

pub fn subtree_pull_button(
    row: &str,
    on_pull: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    row_button(
        subtree_pull_selector(row),
        subtree_pull_id(row),
        IconName::Download,
        copy::SUBTREE_PULL,
        on_pull,
    )
}

pub fn stash_row_button(
    action: StashRowAction,
    row: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon = match action {
        StashRowAction::Apply => IconName::Check,
        StashRowAction::Pop => IconName::ArchiveRestore,
        StashRowAction::Drop => IconName::Trash,
    };
    row_button(
        stash_row_button_selector(action, row),
        stash_row_button_id(action, row),
        icon,
        action.label(),
        on_click,
    )
}

pub const STASH_ROW_GROUP: &str = "sidebar-stash-row";

pub fn stash_row_actions(buttons: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .absolute()
        .right_0()
        .top_0()
        .bottom_0()
        .flex()
        .items_center()
        .rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX))
        .bg(rgb(theme::palette().surface_raised))
        .opacity(theme::STASH_ACTIONS_HIDDEN_OPACITY)
        .group_hover(STASH_ROW_GROUP, |hover| hover.opacity(theme::STASH_ACTIONS_VISIBLE_OPACITY))
        .children(buttons)
}

pub fn group_heading(label: &str, action: Option<Stateful<Div>>) -> Div {
    div()
        .flex()
        .items_center()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .text_xs()
        .text_color(rgb(theme::palette().text_muted))
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label.to_owned())))
        .children(action)
}

pub fn stash_drop_confirm(
    row: &str,
    on_decision: impl Fn(bool, &mut App) + Clone + 'static,
) -> Div {
    let palette = theme::palette();
    let decision = |confirmed: bool, icon: IconName, tooltip: &'static str| {
        let decide = on_decision.clone();
        row_button(
            stash_drop_decision_selector(confirmed, row),
            stash_drop_decision_id(confirmed, row),
            icon,
            tooltip,
            move |_, _, cx| decide(confirmed, cx),
        )
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(theme::REF_ROW_GAP_PX))
        .pl(px(theme::REF_ROW_PADDING_X_PX))
        .h(px(theme::REF_ROW_HEIGHT_PX))
        .text_size(px(theme::REF_ROW_TEXT_PX))
        .text_color(rgb(palette.text_muted))
        .child(div().flex_1().min_w_0().truncate().child(copy::DROP_STASH_TITLE))
        .child(decision(true, IconName::Check, copy::STASH_DROP_CONFIRM_YES))
        .child(decision(false, IconName::X, copy::STASH_DROP_CONFIRM_CANCEL))
}
