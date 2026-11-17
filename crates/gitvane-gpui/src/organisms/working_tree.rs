use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, MouseButton, Pixels, Point, ScrollHandle, SharedString, Stateful, div,
    px, rgb,
};

use crate::atoms::{
    SurfaceVariant, muted_text, scrolled_rows, section_title, surface, text_action, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    OWNERSHIP_LIST_ID, OWNERSHIP_NOTICE_SELECTOR, OWNERSHIP_PANEL_SELECTOR, WORKING_EMPTY_SELECTOR,
    WORKING_HEADER_SELECTOR, WORKING_LIST_ID, WORKING_LIST_SELECTOR, WORKING_TITLE_SELECTOR,
    working_action_id, working_action_selector, working_bulk_id, working_ignore_id, working_row_id,
    working_row_selector,
};
use crate::model::{
    OwnershipGapsModel, OwnershipLine, OwnershipRows, WorkingGroup, WorkingItem, WorkingRow,
    WorkingStatus, WorkingTreeModel, unavailable_line,
};
use crate::molecules::{changed_file_row, empty_state, panel_frame, panel_header};
use crate::theme;

pub type WorkingRowAction = Rc<dyn Fn(usize, &mut App)>;
pub type WorkingRowContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;
pub type WorkingGroupAction = Rc<dyn Fn(WorkingGroup, &mut App)>;

pub struct WorkingTree<'a> {
    pub model: &'a WorkingTreeModel,
    pub ownership: Option<&'a OwnershipGapsModel>,
    pub scroll: &'a ScrollHandle,
    pub title: SharedString,
    pub path: Option<SharedString>,
}

pub struct WorkingActions {
    pub select: WorkingRowAction,
    pub toggle: WorkingRowAction,
    pub ignore: WorkingRowAction,
    pub context: WorkingRowContext,
    pub bulk: WorkingGroupAction,
}

fn notice(line: &'static str, detail: Option<&'static str>) -> AnyElement {
    empty_state(line, detail, WORKING_EMPTY_SELECTOR).p_3().into_any_element()
}

fn header_row(
    group: WorkingGroup,
    count: usize,
    filtered: bool,
    bulk_enabled: bool,
    on_bulk: &WorkingGroupAction,
) -> AnyElement {
    let bulk = Rc::clone(on_bulk);
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_between()
        .px(px(theme::PANEL_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(muted_text(SharedString::from(copy::group_count(group.label(), count))))
        .children((group != WorkingGroup::Untracked).then(|| {
            text_action(
                working_bulk_id(group.label()),
                group.bulk_label(filtered),
                bulk_enabled,
                move |_, _, cx| bulk(group, cx),
            )
        }))
        .into_any_element()
}

fn file_row(
    model: &WorkingTreeModel,
    index: usize,
    row: &WorkingRow,
    actions: &WorkingActions,
    enabled: bool,
) -> AnyElement {
    let select = Rc::clone(&actions.select);
    let toggle = Rc::clone(&actions.toggle);
    let ignore = Rc::clone(&actions.ignore);
    let context = Rc::clone(&actions.context);
    let ignorable = row.group.edits_source();
    div()
        .debug_selector(move || working_row_selector(index))
        .on_mouse_down(MouseButton::Right, move |event, _, cx| context(index, event.position, cx))
        .flex()
        .size_full()
        .items_center()
        .child(div().flex_1().min_w_0().h_full().child(changed_file_row(
            working_row_id(index),
            row.entry.title.clone(),
            0,
            &row.entry,
            model.is_selected(index),
            move |_, _, cx| select(index, cx),
        )))
        .child(
            div()
                .debug_selector(move || working_action_selector(index))
                .flex()
                .flex_none()
                .w(px(theme::WORKING_ACTION_COLUMN_PX))
                .gap_3()
                .px(px(theme::PANEL_PADDING_X_PX))
                .children(ignorable.then(|| {
                    text_action(
                        working_ignore_id(index),
                        copy::ACTION_IGNORE,
                        enabled,
                        move |_, _, cx| ignore(index, cx),
                    )
                }))
                .child(text_action(
                    working_action_id(index),
                    row.group.action_label(),
                    enabled,
                    move |_, _, cx| toggle(index, cx),
                )),
        )
        .into_any_element()
}

fn column_header() -> AnyElement {
    let edge = px(theme::PANEL_PADDING_X_PX);
    div()
        .debug_selector(|| WORKING_HEADER_SELECTOR.to_owned())
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(theme::FILE_ROW_GAP_PX))
                .px(edge)
                .child(div().w(px(theme::FILE_STATUS_COLUMN_PX)).flex_none())
                .child(
                    div().flex_1().child(muted_text(SharedString::from(copy::WORKING_COLUMN_PATH))),
                ),
        )
        .child(
            div()
                .w(px(theme::WORKING_ACTION_COLUMN_PX))
                .flex_none()
                .px(edge)
                .child(muted_text(SharedString::from(copy::WORKING_COLUMN_ACTION))),
        )
        .into_any_element()
}

fn list(props: &WorkingTree, actions: &WorkingActions) -> AnyElement {
    let model = props.model;
    let idle = !model.mutating();
    let items = model.items();
    let window = scrolled_rows(props.scroll, items.len(), theme::COMMIT_ROW_HEIGHT_PX);
    let rows = items[window.clone()]
        .iter()
        .map(|item| match item {
            WorkingItem::Header { group, count, filtered } => {
                let bulk_enabled =
                    idle && *group != WorkingGroup::Untracked && model.bulk_count(*group) > 0;
                header_row(*group, *count, *filtered, bulk_enabled, &actions.bulk)
            }
            WorkingItem::File { index, row } => file_row(model, *index, row, actions, idle),
        })
        .collect();
    virtual_list(
        WORKING_LIST_ID,
        props.scroll,
        items.len(),
        window,
        theme::COMMIT_ROW_HEIGHT_PX,
        rows,
    )
    .debug_selector(|| WORKING_LIST_SELECTOR.to_owned())
    .into_any_element()
}

fn ownership_line(line: &OwnershipLine) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_sm()
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(line.path.clone())))
        .child(muted_text(SharedString::from(line.detail.clone())))
}

fn ownership_panel(model: &OwnershipGapsModel) -> Option<Div> {
    let body = match model.rows() {
        OwnershipRows::Hidden => return None,
        OwnershipRows::Absent => muted_text(copy::OWNERSHIP_ABSENT).into_any_element(),
        OwnershipRows::Unavailable => muted_text(copy::OWNERSHIP_UNAVAILABLE).into_any_element(),
        OwnershipRows::Covered => muted_text(copy::OWNERSHIP_NO_GAPS)
            .debug_selector(|| OWNERSHIP_NOTICE_SELECTOR.to_owned())
            .into_any_element(),
        OwnershipRows::Gaps(lines) => div()
            .id(OWNERSHIP_LIST_ID)
            .max_h(px(theme::OWNERSHIP_LIST_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(lines.iter().map(ownership_line))
            .into_any_element(),
    };
    Some(
        panel_frame(OWNERSHIP_PANEL_SELECTOR)
            .child(section_title(copy::OWNERSHIP_TITLE))
            .child(body),
    )
}

pub fn working_tree(props: &WorkingTree, filter: Stateful<Div>, actions: &WorkingActions) -> Div {
    let body = match props.model.status() {
        WorkingStatus::Loading | WorkingStatus::Failed => div().into_any_element(),
        WorkingStatus::Unavailable(reason) => {
            notice(copy::WORKING_UNAVAILABLE, Some(unavailable_line(reason)))
        }
        WorkingStatus::Ready if props.model.filtered_out() => notice(copy::WORKING_NO_MATCH, None),
        WorkingStatus::Ready if props.model.is_empty() => notice(copy::WORKING_CLEAN, None),
        WorkingStatus::Ready => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(column_header())
            .child(list(props, actions))
            .into_any_element(),
    };
    surface(SurfaceVariant::Standard)
        .flex_1()
        .min_h_0()
        .child(
            panel_header(props.title.clone()).debug_selector(|| WORKING_TITLE_SELECTOR.to_owned()),
        )
        .children(props.path.clone().map(|path| {
            div().px(px(theme::PANEL_PADDING_X_PX)).pb_1().truncate().child(muted_text(path))
        }))
        .children(
            props
                .ownership
                .filter(|_| matches!(props.model.status(), WorkingStatus::Ready))
                .and_then(ownership_panel),
        )
        .child(div().px(px(theme::PANEL_PADDING_X_PX)).pb_2().child(filter))
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}
