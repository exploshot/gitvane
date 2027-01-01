use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful,
    Window, div, px, rgb,
};

use crate::atoms::{
    ClickHandler, IconName, IconSize, TooltipExt, count_badge, hover_reveal, icon_sized, press,
    press_if, pressable,
};
use crate::copy;
use crate::element_ids::{
    ref_folder_id, ref_folder_selector, remote_fetch_id, remote_fetch_selector,
    stash_drop_decision_id, stash_drop_decision_selector, stash_drop_detail_id,
    stash_row_button_id, stash_row_button_selector, subtree_pull_id, subtree_pull_selector,
};
use crate::model::{BranchDrag, RefFolder, StashRowAction};
use crate::molecules::DragPreview;
use crate::theme::{self, ThemeStyle};

pub fn ref_folder_row(
    folder: &RefFolder,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_context: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = ref_folder_selector(&folder.key);
    let chevron = if folder.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let muted = theme::palette().text_muted;
    let row = layout::inline(px(theme::SPACE_6_PX))
        .debug_selector(move || selector)
        .h(px(theme::sized(theme::ROW_H_PX)))
        .mx(px(theme::REF_ROW_INSET_PX))
        .pl(px(theme::SPACE_8_PX + theme::REF_ROW_INDENT_PX * folder.depth as f32))
        .pr(px(theme::SPACE_8_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(muted))
        .on_mouse_down(MouseButton::Right, on_context)
        .child(icon_sized(chevron, IconSize::Branch, muted))
        .child(icon_sized(IconName::Folder, IconSize::Nav, muted))
        .child(layout::flexible().truncate().child(SharedString::from(folder.name.clone())))
        .child(count_badge(folder.count.to_string()));
    pressable(row, ref_folder_id(&folder.key), press(on_toggle))
}

pub fn branch_drag_source(row: Stateful<Div>, id: &str, label: &str) -> Stateful<Div> {
    let label = SharedString::from(label.to_owned());
    row.on_drag(BranchDrag { id: id.to_owned() }, move |_, _, _, cx| {
        cx.new(|_| DragPreview { label: label.clone() })
    })
}

pub type BranchDropValidator = Rc<dyn Fn(&str, &str, &App) -> bool>;
pub type BranchDropHandler = Rc<dyn Fn(&str, &str, Point<Pixels>, &mut App)>;

#[derive(Clone)]
pub struct BranchDropWiring {
    pub can_drop: BranchDropValidator,
    pub on_drop: BranchDropHandler,
}

impl BranchDropWiring {
    pub fn target(&self, row: Stateful<Div>, target_id: &str) -> Stateful<Div> {
        let can_drop = Rc::clone(&self.can_drop);
        let on_drop = Rc::clone(&self.on_drop);
        let highlight_id = target_id.to_owned();
        let drop_id = target_id.to_owned();
        row.drag_over::<BranchDrag>(move |style, drag, _, cx| {
            if can_drop(&drag.id, &highlight_id, cx) {
                style.bg(theme::palette().accent_bg.rgba())
            } else {
                style
            }
        })
        .on_drop::<BranchDrag>(move |drag, window, cx| {
            on_drop(&drag.id, &drop_id, window.mouse_position(), cx)
        })
    }
}

pub fn remote_fetch_button(remote: &str, on_fetch: Option<ClickHandler>) -> Stateful<Div> {
    row_button(
        remote_fetch_selector(remote),
        remote_fetch_id(remote),
        IconName::Download,
        copy::sidebar_fetch_remote(remote),
        on_fetch,
    )
}

fn row_button(
    selector: String,
    id: SharedString,
    icon: IconName,
    tooltip: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    pressable(
        gpui_base::h_flex()
            .flex_none()
            .justify_center()
            .size(px(theme::sized(theme::CONTROL_H_SM_PX)))
            .rounded(px(theme::RADIUS_SM_PX))
            .child(icon_sized(icon, IconSize::Nav, theme::palette().text_secondary)),
        id,
        on_click,
    )
    .debug_selector(move || selector)
    .hint(tooltip)
    .hover(|hover| hover.bg(rgb(theme::palette().wash_hover)))
}

fn writing_row_button(
    selector: String,
    id: SharedString,
    icon: IconName,
    tooltip: &'static str,
    refused: Option<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    match refused {
        Some(reason) => row_button(selector, id, icon, reason, None),
        None => row_button(selector, id, icon, tooltip, press(on_click)),
    }
}

pub fn subtree_pull_button(
    row: &str,
    refused: Option<SharedString>,
    on_pull: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    writing_row_button(
        subtree_pull_selector(row),
        subtree_pull_id(row),
        IconName::Download,
        copy::SUBTREE_PULL,
        refused,
        on_pull,
    )
}

pub fn stash_row_button(
    action: StashRowAction,
    row: &str,
    refused: Option<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon = match action {
        StashRowAction::Apply => IconName::Check,
        StashRowAction::Pop => IconName::ArchiveRestore,
        StashRowAction::Drop => IconName::Trash,
    };
    writing_row_button(
        stash_row_button_selector(action, row),
        stash_row_button_id(action, row),
        icon,
        action.label(),
        refused,
        on_click,
    )
}

pub const STASH_ROW_GROUP: &str = "sidebar-stash-row";

pub fn stash_row_actions(
    row: &str,
    buttons: impl IntoIterator<Item = Stateful<Div>>,
) -> impl IntoElement {
    let strip = gpui_base::h_flex()
        .h_full()
        .rounded(px(theme::RADIUS_SM_PX))
        .bg(rgb(theme::palette().surface_raised))
        .children(buttons);
    div().absolute().right_0().top_0().bottom_0().child(hover_reveal(
        SharedString::from(format!("{STASH_ROW_GROUP}-{row}")),
        strip,
        STASH_ROW_GROUP,
        false,
    ))
}

pub fn group_heading(label: impl AsRef<str>, action: Option<Stateful<Div>>) -> Div {
    gpui_base::h_flex()
        .px(px(theme::SPACE_16_PX))
        .h(px(theme::sized(theme::ROW_H_PX)))
        .type_secondary()
        .text_color(rgb(theme::palette().text_muted))
        .child(layout::flexible().truncate().child(SharedString::from(label.as_ref().to_owned())))
        .children(action)
}

pub fn stash_drop_confirm(
    row: &str,
    (confirmable, detail): (bool, SharedString),
    on_decision: impl Fn(bool, &mut App) + Clone + 'static,
) -> Div {
    let palette = theme::palette();
    let decision = |confirmed: bool, icon: IconName, tooltip: SharedString| {
        let decide = on_decision.clone();
        row_button(
            stash_drop_decision_selector(confirmed, row),
            stash_drop_decision_id(confirmed, row),
            icon,
            tooltip,
            press_if(confirmable || !confirmed, move |_, _, cx| decide(confirmed, cx)),
        )
    };
    layout::inline(px(theme::SPACE_6_PX))
        .flex_1()
        .min_w_0()
        .pl(px(theme::SPACE_8_PX))
        .h(px(theme::sized(theme::ROW_H_PX)))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(palette.text_muted))
        .child(
            layout::flexible()
                .id(stash_drop_detail_id(row))
                .truncate()
                .child(detail.clone())
                .hint(detail),
        )
        .child(decision(true, IconName::Check, copy::STASH_DROP_CONFIRM_YES.into()))
        .child(decision(false, IconName::X, copy::COMMON_CANCEL.into()))
}
