use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, SharedString, Stateful, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, SurfaceVariant, action_click, button,
    icon_button, muted_text, surface, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_EMPTY_CLEAR_ID, DEPENDENCIES_EMPTY_SELECTOR, DEPENDENCIES_LIST_ID,
    DEPENDENCIES_NOTICE_ACTION_ID, DEPENDENCIES_PANEL_SELECTOR, DEPENDENCIES_SIDEBAR_TOGGLE_ID,
    DEPENDENCY_SURFACE_ROW, dependency_row_selector,
};
use crate::model::{
    DependencyAction, DependencyInventoryBody, DependencyInventoryView, DependencyLineView,
    DependencyRowView,
};
use crate::molecules::{
    dependency_delta_header, dependency_delta_row, dependency_group_row, dependency_inventory_row,
    dependency_status_icon, dependency_table_header, empty_state,
};
use crate::organisms::dependency_chips;
use crate::theme;

pub fn dependency_row(row: &DependencyRowView) -> Div {
    let selector = dependency_row_selector(&row.path);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_2()
        .child(dependency_status_icon(DEPENDENCY_SURFACE_ROW, &row.path, row.status))
        .child(div().truncate().child(SharedString::from(row.path.clone())))
        .child(muted_text(SharedString::from(row.summary.clone())))
}

pub struct DependencyInventoryPanel<'a> {
    pub view: &'a DependencyInventoryView,
    pub scroll: &'a ScrollHandle,
    pub table: Stateful<Div>,
    pub search: Stateful<Div>,
    pub sidebar: Option<Stateful<Div>>,
    pub detail: Option<Stateful<Div>>,
}

fn toolbar(
    search: Stateful<Div>,
    sidebar_open: bool,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(icon_button(
            DEPENDENCIES_SIDEBAR_TOGGLE_ID,
            IconName::ListFilter,
            copy::DEPENDENCY_SIDEBAR_TOGGLE,
            IconButtonKind::Toggle { pressed: sidebar_open },
            action_click(on_action, DependencyAction::ToggleSidebar),
        ))
        .child(div().flex_1().min_w_0().child(search))
}

fn empty(line: &'static str, detail: &'static str) -> Div {
    empty_state(line, Some(detail), DEPENDENCIES_EMPTY_SELECTOR)
}

fn list(props: &DependencyInventoryPanel, on_action: &ActionHandler<DependencyAction>) -> Div {
    match &props.view.body {
        DependencyInventoryBody::Loading => div().child(muted_text(copy::DEPENDENCY_LOADING)),
        DependencyInventoryBody::Unavailable(line) => {
            empty(line, copy::DEPENDENCY_UNAVAILABLE_DETAIL)
        }
        DependencyInventoryBody::NoManifests => {
            empty(copy::DEPENDENCY_INVENTORY_NONE, copy::DEPENDENCY_INVENTORY_NONE_DETAIL)
        }
        DependencyInventoryBody::NoMatches => empty(
            copy::DEPENDENCY_INVENTORY_EMPTY,
            copy::DEPENDENCY_INVENTORY_EMPTY_DETAIL,
        )
        .when(props.view.filtered, |empty| {
            empty.child(button(
                ButtonKind::Secondary,
                DEPENDENCIES_EMPTY_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
                true,
                action_click(on_action, DependencyAction::ClearFilters),
            ))
        }),
        DependencyInventoryBody::PickBase => {
            empty(copy::DEPENDENCY_COMPARE_PICK_BASE, copy::DEPENDENCY_COMPARE_PICK_BASE_DETAIL)
        }
        DependencyInventoryBody::Identical => {
            empty(copy::DEPENDENCY_COMPARE_IDENTICAL, copy::DEPENDENCY_COMPARE_IDENTICAL_DETAIL)
        }
        DependencyInventoryBody::SameRef => {
            empty(copy::DEPENDENCY_COMPARE_SAME_REF, copy::DEPENDENCY_COMPARE_SAME_REF_DETAIL)
        }
        DependencyInventoryBody::Delta { rows, total, first } => table_body(
            dependency_delta_header(),
            props,
            *total,
            *first..*first + rows.len(),
            rows.iter().map(|row| dependency_delta_row(row, on_action).into_any_element()),
        ),
        DependencyInventoryBody::Rows { lines, total, first, .. } => table_body(
            dependency_table_header(props.view.sort, on_action),
            props,
            *total,
            *first..*first + lines.len(),
            lines.iter().map(|line| match line {
                DependencyLineView::Group(group) => {
                    dependency_group_row(group, on_action).into_any_element()
                }
                DependencyLineView::Row(row) => {
                    dependency_inventory_row(row, on_action).into_any_element()
                }
            }),
        ),
    }
}

fn table_body(
    header: Div,
    props: &DependencyInventoryPanel,
    total: usize,
    window: std::ops::Range<usize>,
    items: impl Iterator<Item = AnyElement>,
) -> Div {
    div().flex().flex_col().flex_1().min_h_0().child(header).child(virtual_list(
        DEPENDENCIES_LIST_ID,
        props.scroll,
        total,
        window,
        theme::DEPENDENCY_ROW_HEIGHT_PX,
        items.collect(),
    ))
}

fn footer(view: &DependencyInventoryView) -> Div {
    let shown = match &view.body {
        DependencyInventoryBody::Rows { shown, .. } => *shown,
        DependencyInventoryBody::Delta { total, .. } => *total,
        _ => 0,
    };
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(muted_text(copy::dependency_footer_count(shown, view.packages)))
        .child(muted_text(copy::DEPENDENCY_KEYBOARD_HINT))
}

fn assessment_notice(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let (text, label, action) = if view.online {
        (
            copy::DEPENDENCY_CORPUS_ABSENT_NOTICE,
            copy::DEPENDENCY_DATA_REFRESH_ADVISORIES,
            DependencyAction::SyncCorpus,
        )
    } else {
        (copy::DEPENDENCY_OFFLINE_NOTICE, copy::DEPENDENCY_SETTINGS, DependencyAction::OpenSettings)
    };
    div().flex().items_center().gap_2().child(muted_text(text)).child(button(
        ButtonKind::Secondary,
        DEPENDENCIES_NOTICE_ACTION_ID,
        label,
        true,
        action_click(on_action, action),
    ))
}

pub fn dependency_inventory_panel(
    props: DependencyInventoryPanel,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let rows = list(&props, on_action);
    let DependencyInventoryPanel { view, table, search, sidebar, detail, .. } = props;
    let table = table.flex().flex_col().flex_1().min_h_0().child(rows);
    let toolbar = toolbar(search, sidebar.is_some(), on_action);
    div()
        .debug_selector(|| DEPENDENCIES_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p(px(theme::PANEL_PADDING_X_PX))
        .child(toolbar)
        .child(dependency_chips(view, on_action))
        .children(view.omission.map(muted_text))
        .children(view.advisories_offline.then(|| assessment_notice(view, on_action)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(theme::ISLAND_GAP_PX))
                .children(
                    sidebar
                        .map(|sidebar| surface(SurfaceVariant::Island).flex_none().child(sidebar)),
                )
                .child(surface(SurfaceVariant::Island).flex_1().min_w_0().child(table))
                .children(detail.map(|detail| {
                    surface(SurfaceVariant::Island)
                        .flex_none()
                        .w(px(theme::DEPENDENCY_DETAIL_WIDTH_PX))
                        .child(detail.w_full())
                })),
        )
        .when(view.packages > 0, |panel| panel.child(footer(view)))
}
