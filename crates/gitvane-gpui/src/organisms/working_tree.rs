use crate::molecules::content_layout as layout;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, MouseButton, Pixels, Point, ScrollHandle, SharedString, Stateful, div,
    px, rgb,
};

use crate::atoms::{
    IconButtonKind, IconName, IconSize, SurfaceVariant, TooltipExt, icon_button, icon_sized,
    muted_text, press, press_if, pressable, scrolled_rows, skeleton_block, surface, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    WORKING_LIST_ID, WORKING_TITLE_SELECTOR, working_action_id, working_bulk_id, working_group_id,
    working_group_selector, working_row_id, working_row_selector,
};
use crate::model::times::{epoch_seconds, stored_age};
use crate::model::{
    OwnershipGapsModel, WorkingGroup, WorkingRow, WorkingSection, WorkingStatus, WorkingTreeModel,
};
use crate::molecules::{RowReveal, changed_file_row, ownership_panel, panel_header};
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};

pub type WorkingRowAction = Rc<dyn Fn(usize, &mut App)>;
pub type WorkingRowHover = Rc<dyn Fn(usize, bool, &mut App)>;
pub type WorkingRowContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;
pub type WorkingGroupAction = Rc<dyn Fn(WorkingGroup, &mut App)>;

pub struct WorkingTree<'a> {
    pub model: &'a WorkingTreeModel,
    pub ownership: Option<&'a OwnershipGapsModel>,
    pub scroll: &'a ScrollHandle,
    pub title: SharedString,
    pub path: Option<SharedString>,
    pub refused: Option<SharedString>,
}

pub struct WorkingActions {
    pub select: WorkingRowAction,
    pub mark: WorkingRowAction,
    pub extend: WorkingRowAction,
    pub toggle: WorkingRowAction,
    pub collapse: WorkingGroupAction,
    pub context: WorkingRowContext,
    pub hover: WorkingRowHover,
    pub bulk: WorkingGroupAction,
}

const ROW_HOVER: &str = "working-row-hover";

fn bulk_button(
    group: WorkingGroup,
    filtered: bool,
    enabled: bool,
    refused: Option<SharedString>,
    on_bulk: WorkingGroupAction,
) -> Stateful<Div> {
    let palette = theme::palette();
    let color = if group == WorkingGroup::Staged { palette.danger } else { palette.success };
    let id = working_bulk_id(group.label());
    let selector = id.clone();
    pressable(
        div()
            .px(px(theme::SPACE_8_PX))
            .py(px(theme::SPACE_HAIRLINE_PX))
            .rounded(px(theme::RADIUS_SM_PX))
            .border_1()
            .border_color(rgb(color))
            .type_secondary()
            .text_color(rgb(color))
            .child(group.bulk_label(filtered)),
        id,
        press_if(enabled, move |_, _, cx| on_bulk(group, cx)),
    )
    .debug_selector(move || selector.to_string())
    .when(enabled, |button| button.hover(move |hover| hover.bg(rgb(palette.wash_hover))))
    .when_some(refused, |button, reason| button.hint(reason))
}

fn header_row(
    group: WorkingGroup,
    count: usize,
    filtered: bool,
    collapsed: bool,
    bulk_enabled: bool,
    refused: Option<SharedString>,
    actions: &WorkingActions,
) -> AnyElement {
    let bulk = Rc::clone(&actions.bulk);
    let collapse = Rc::clone(&actions.collapse);
    let palette = theme::palette();
    let chevron = if collapsed { IconName::ChevronRight } else { IconName::ChevronDown };
    h_flex()
        .size_full()
        .justify_between()
        .px(px(theme::SPACE_16_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .debug_selector(move || working_group_selector(group.label()))
        .child(pressable(
            layout::inline(px(theme::SPACE_4_PX))
                .flex_1()
                .h_full()
                .child(icon_sized(chevron, IconSize::Tiny, palette.text_muted))
                .child(muted_text(SharedString::from(copy::group_count(group.label(), count)))),
            working_group_id(group.label()),
            press(move |_, _, cx| collapse(group, cx)),
        ))
        .children(
            (group != WorkingGroup::Untracked)
                .then(|| bulk_button(group, filtered, bulk_enabled, refused, bulk)),
        )
        .into_any_element()
}

fn row_action(
    index: usize,
    group: WorkingGroup,
    refused: Result<bool, SharedString>,
    toggle: WorkingRowAction,
) -> Rc<dyn Fn() -> AnyElement> {
    let palette = theme::palette();
    let (glyph, color) = match group {
        WorkingGroup::Staged => (IconName::Minus, palette.danger),
        _ => (IconName::Plus, palette.success),
    };
    Rc::new(move || {
        let toggle = Rc::clone(&toggle);
        let enabled = matches!(refused, Ok(true));
        icon_button(
            working_action_id(index),
            glyph,
            group.action_label(),
            IconButtonKind::Tinted { color },
            press_if(enabled, move |_, _, cx| {
                cx.stop_propagation();
                toggle(index, cx)
            }),
        )
        .when_some(refused.clone().err(), |button, reason| button.hint(reason))
        .into_any_element()
    })
}

fn file_row(
    model: &WorkingTreeModel,
    index: usize,
    row: &WorkingRow,
    actions: &WorkingActions,
    enabled: Result<bool, SharedString>,
) -> AnyElement {
    let select = Rc::clone(&actions.select);
    let mark = Rc::clone(&actions.mark);
    let extend = Rc::clone(&actions.extend);
    let context = Rc::clone(&actions.context);
    let hover = Rc::clone(&actions.hover);
    let reveal = RowReveal {
        revealed: model.is_hovered(index) || model.is_selected(index),
        action: row_action(index, row.group, enabled, Rc::clone(&actions.toggle)),
    };
    h_flex()
        .id((ROW_HOVER, index))
        .debug_selector(move || working_row_selector(index))
        .on_hover(move |entered, _, cx| hover(index, *entered, cx))
        .on_mouse_down(MouseButton::Right, move |event, _, cx| context(index, event.position, cx))
        .size_full()
        .pr(px(theme::WORKING_ROW_INSET_PX))
        .child(
            layout::flexible().h_full().child(
                changed_file_row(
                    working_row_id(index),
                    row.entry.title.clone(),
                    0,
                    &row.entry,
                    model.is_highlighted(index),
                    Some(reveal),
                    move |event, _, cx| {
                        let modifiers = event.modifiers();
                        if modifiers.secondary(cx) {
                            mark(index, cx)
                        } else if modifiers.shift {
                            extend(index, cx)
                        } else {
                            select(index, cx)
                        }
                    },
                )
                .when(model.is_selected(index), |row| row.aria_active_descendant()),
            ),
        )
        .into_any_element()
}

enum ListRow<'a> {
    Heading(&'a WorkingSection),
    File(usize, &'a WorkingRow),
}

fn list_row(row: &ListRow, props: &WorkingTree, actions: &WorkingActions) -> AnyElement {
    let model = props.model;
    let refused = props.refused.clone();
    let idle = !model.mutating() && model.stored_at().is_none() && refused.is_none();
    match *row {
        ListRow::Heading(section) => {
            let WorkingSection { group, count, filtered, collapsed, .. } = *section;
            let bulk_enabled =
                idle && group != WorkingGroup::Untracked && model.bulk_count(group) > 0;
            header_row(group, count, filtered, collapsed, bulk_enabled, refused, actions)
        }
        ListRow::File(index, row) => {
            file_row(model, index, row, actions, refused.map_or(Ok(idle), Err))
        }
    }
}

fn file_list(props: &WorkingTree, actions: &WorkingActions) -> Stateful<Div> {
    let listed: Vec<_> = props
        .model
        .listed_sections()
        .flat_map(|section| {
            let files = section.files.iter().map(|(index, row)| ListRow::File(*index, row));
            std::iter::once(ListRow::Heading(section)).chain(files)
        })
        .collect();
    let window =
        scrolled_rows(props.scroll, listed.len(), theme::sized(theme::COMMIT_ROW_HEIGHT_PX));
    let rows = listed[window.clone()].iter().map(|row| list_row(row, props, actions)).collect();
    virtual_list(
        WORKING_LIST_ID,
        props.scroll,
        listed.len(),
        window,
        theme::sized(theme::COMMIT_ROW_HEIGHT_PX),
        rows,
    )
}

fn stored_note(read_at_millis: i64) -> Div {
    let age = stored_age(read_at_millis, epoch_seconds(SystemTime::now()));
    div().flex_none().child(muted_text(SharedString::from(age)))
}

pub fn working_tree(props: &WorkingTree, filter: Div, actions: &WorkingActions) -> Div {
    let body = match props.model.status() {
        WorkingStatus::Loading => {
            skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS).p_3().into_any_element()
        }
        WorkingStatus::Failed | WorkingStatus::Unavailable(_) => div().into_any_element(),
        WorkingStatus::Ready | WorkingStatus::Stored(_) => {
            file_list(props, actions).into_any_element()
        }
    };
    surface(SurfaceVariant::Standard)
        .flex_1()
        .min_h(px(theme::WORKING_TREE_MIN_HEIGHT_PX))
        .child(
            panel_header(props.title.clone())
                .debug_selector(|| WORKING_TITLE_SELECTOR.to_owned())
                .children(props.model.stored_at().map(stored_note)),
        )
        .children(
            props.path.clone().map(|path| {
                div().px(px(theme::SPACE_16_PX)).pb_1().truncate().child(muted_text(path))
            }),
        )
        .children(
            props
                .ownership
                .filter(|_| matches!(props.model.status(), WorkingStatus::Ready))
                .and_then(|ownership| ownership_panel(ownership.rows())),
        )
        .child(div().px(px(theme::SPACE_16_PX)).pb_2().child(filter))
        .child(v_flex().flex_1().min_h(px(theme::WORKING_LIST_MIN_HEIGHT_PX)).child(body))
}
