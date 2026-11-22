use gpui::prelude::*;
use gpui::{Div, ScrollHandle, SharedString, Stateful, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, badge, button, icon_button,
    muted_text, section_title, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_DELTA_SUMMARY_SELECTOR, DEPENDENCIES_EMPTY_CLEAR_ID, DEPENDENCIES_EMPTY_SELECTOR,
    DEPENDENCIES_LIST_ID, DEPENDENCIES_PANEL_SELECTOR, DEPENDENCIES_SIDEBAR_TOGGLE_ID,
    DEPENDENCY_SURFACE_ROW, dependency_row_selector,
};
use crate::model::{
    DependencyAction, DependencyCompareSummary, DependencyInventoryBody, DependencyInventoryView,
    DependencyLineView, DependencyRowView,
};
use crate::molecules::{
    advisory_chips, dependency_delta_header, dependency_delta_row, dependency_group_row,
    dependency_inventory_row, dependency_status_icon, dependency_table_header, empty_state,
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
        .child(div().w(px(theme::DEPENDENCY_SEARCH_WIDTH_PX)).child(search))
}

fn summary_row(summary: &DependencyCompareSummary) -> Div {
    div()
        .debug_selector(|| DEPENDENCIES_DELTA_SUMMARY_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .children(summary.kinds.iter().map(|&(kind, count)| {
            badge(copy::dependency_delta_count(kind.label(), count), kind.tone())
        }))
        .child(advisory_chips(count_label(summary.introduced), count_label(summary.fixed)))
}

fn count_label(count: usize) -> Vec<String> {
    (count > 0).then(|| count.to_string()).into_iter().collect()
}

fn list(props: &DependencyInventoryPanel, on_action: &ActionHandler<DependencyAction>) -> Div {
    match &props.view.body {
        DependencyInventoryBody::Loading => div().child(muted_text(copy::DEPENDENCY_LOADING)),
        DependencyInventoryBody::Unavailable(line) => empty_state(
            line,
            Some(copy::DEPENDENCY_UNAVAILABLE_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
        ),
        DependencyInventoryBody::NoManifests => empty_state(
            copy::DEPENDENCY_INVENTORY_NONE,
            Some(copy::DEPENDENCY_INVENTORY_NONE_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
        ),
        DependencyInventoryBody::NoMatches => empty_state(
            copy::DEPENDENCY_INVENTORY_EMPTY,
            Some(copy::DEPENDENCY_INVENTORY_EMPTY_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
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
        DependencyInventoryBody::PickBase => empty_state(
            copy::DEPENDENCY_COMPARE_PICK_BASE,
            Some(copy::DEPENDENCY_COMPARE_PICK_BASE_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
        ),
        DependencyInventoryBody::Identical => empty_state(
            copy::DEPENDENCY_COMPARE_IDENTICAL,
            Some(copy::DEPENDENCY_COMPARE_IDENTICAL_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
        ),
        DependencyInventoryBody::SameRef => empty_state(
            copy::DEPENDENCY_COMPARE_SAME_REF,
            Some(copy::DEPENDENCY_COMPARE_SAME_REF_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
        ),
        DependencyInventoryBody::Delta { rows, total, first } => {
            div().flex().flex_col().flex_1().min_h_0().child(dependency_delta_header()).child(
                virtual_list(
                    DEPENDENCIES_LIST_ID,
                    props.scroll,
                    *total,
                    *first..*first + rows.len(),
                    theme::DEPENDENCY_ROW_HEIGHT_PX,
                    rows.iter()
                        .map(|row| dependency_delta_row(row, on_action).into_any_element())
                        .collect(),
                ),
            )
        }
        DependencyInventoryBody::Rows { lines, total, first, .. } => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(dependency_table_header(props.view.sort, on_action))
            .child(virtual_list(
                DEPENDENCIES_LIST_ID,
                props.scroll,
                *total,
                *first..*first + lines.len(),
                theme::DEPENDENCY_ROW_HEIGHT_PX,
                lines
                    .iter()
                    .map(|line| match line {
                        DependencyLineView::Group(group) => {
                            dependency_group_row(group, on_action).into_any_element()
                        }
                        DependencyLineView::Row(row) => {
                            dependency_inventory_row(row, on_action).into_any_element()
                        }
                    })
                    .collect(),
            )),
    }
}

fn footer(view: &DependencyInventoryView) -> Div {
    let shown = match &view.body {
        DependencyInventoryBody::Rows { shown, .. } => *shown,
        DependencyInventoryBody::Delta { total, .. } => *total,
        DependencyInventoryBody::Loading
        | DependencyInventoryBody::Unavailable(_)
        | DependencyInventoryBody::NoManifests
        | DependencyInventoryBody::NoMatches
        | DependencyInventoryBody::PickBase
        | DependencyInventoryBody::SameRef
        | DependencyInventoryBody::Identical => 0,
    };
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(muted_text(copy::dependency_footer_count(shown, view.packages)))
        .child(muted_text(copy::DEPENDENCY_KEYBOARD_HINT))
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
        .child(section_title(copy::DEPENDENCY_INVENTORY_HEADING))
        .child(toolbar)
        .child(dependency_chips(view, on_action))
        .children(view.summary.as_ref().map(summary_row))
        .when(view.truncated, |panel| panel.child(muted_text(copy::DEPENDENCY_INVENTORY_TRUNCATED)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .children(sidebar)
                .child(div().flex().flex_col().flex_1().min_w_0().child(table))
                .children(detail),
        )
        .when(view.packages > 0, |panel| panel.child(footer(view)))
}
