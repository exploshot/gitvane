use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, ScrollRegion, action_click, action_press, compact_tab,
    icon_button, meta_text, muted_text, pressable, secondary_button, skeleton_block, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_EMPTY_CLEAR_ID, DEPENDENCIES_EMPTY_SELECTOR, DEPENDENCIES_LIST_ID,
    DEPENDENCIES_PANEL_SELECTOR, DEPENDENCIES_SIDEBAR_SELECTOR, DEPENDENCIES_SIDEBAR_TOGGLE_ID,
    DEPENDENCY_DETAIL_SELECTOR, DEPENDENCY_SURFACE_ROW, dependency_row_selector,
};
use crate::model::{
    DependencyAction, DependencyInventoryBody, DependencyInventoryView, DependencyLineView,
    DependencyRowView,
};
use crate::molecules::{
    dependency_delta_header, dependency_delta_row, dependency_group_row, dependency_status_icon,
    dependency_table_header, empty_state, inventory_row,
};
use crate::organisms::dependency_chips;
use crate::theme;
use gpui_base::{h_flex, v_flex};
use gpui_component::scroll::Scrollable;

pub fn dependency_row(row: &DependencyRowView) -> Div {
    let selector = dependency_row_selector(&row.path);
    layout::inline(layout::NORMAL)
        .debug_selector(move || selector)
        .child(dependency_status_icon(DEPENDENCY_SURFACE_ROW, &row.path, row.status))
        .child(div().truncate().child(SharedString::from(row.path.clone())))
        .child(muted_text(SharedString::from(row.summary.clone())))
}

pub struct DependencyInventoryPanel<'a> {
    pub view: &'a DependencyInventoryView,
    pub scroll: &'a ScrollHandle,
    pub table: Stateful<Div>,
    pub search: Div,
    pub sidebar: Option<Scrollable<Div>>,
    pub detail: Option<Scrollable<Div>>,
}

fn bar(padding_y: f32) -> Div {
    layout::inline(layout::NORMAL)
        .py(px(padding_y))
        .px(px(theme::SPACE_12_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().panel_border))
        .bg(rgb(theme::palette().panel_background))
}

fn toolbar(search: Div, sidebar_open: bool, on_action: &ActionHandler<DependencyAction>) -> Div {
    bar(theme::SPACE_8_PX)
        .child(icon_button(
            DEPENDENCIES_SIDEBAR_TOGGLE_ID,
            IconName::ListFilter,
            copy::DEPENDENCY_SIDEBAR_TOGGLE,
            IconButtonKind::Toggle { pressed: sidebar_open },
            action_press(on_action, DependencyAction::ToggleSidebar),
        ))
        .child(layout::flexible().child(search))
}

fn empty(line: &'static str, detail: &'static str) -> Div {
    empty_state(line, Some(detail), DEPENDENCIES_EMPTY_SELECTOR).px(px(theme::SPACE_12_PX))
}

fn list(props: &DependencyInventoryPanel, on_action: &ActionHandler<DependencyAction>) -> Div {
    match &props.view.body {
        DependencyInventoryBody::Loading => skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS),
        DependencyInventoryBody::Blank => div(),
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
            empty.child(secondary_button(
                DEPENDENCIES_EMPTY_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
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
            dependency_table_header(props.view.sort, props.view.tree_mode, on_action),
            props,
            *total,
            *first..*first + lines.len(),
            lines.iter().map(|line| match line {
                DependencyLineView::Tree { position, row, tree } => {
                    inventory_row(row, Some((*position, tree)), on_action).into_any_element()
                }
                DependencyLineView::Message(text) => h_flex()
                    .h(px(theme::sized(theme::ROW_H_PX)))
                    .px(px(theme::SPACE_12_PX))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(meta_text(SharedString::from(text.clone()))),
                    )
                    .into_any_element(),
                DependencyLineView::Group(group) => {
                    dependency_group_row(group, on_action).into_any_element()
                }
                DependencyLineView::Row(row) => {
                    inventory_row(row, None, on_action).into_any_element()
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
    v_flex().flex_1().min_h_0().child(header).child(virtual_list(
        DEPENDENCIES_LIST_ID,
        props.scroll,
        total,
        window,
        theme::sized(theme::ROW_H_PX),
        items.collect(),
    ))
}

fn footer(view: &DependencyInventoryView) -> Div {
    let shown = match &view.body {
        DependencyInventoryBody::Rows { shown, .. } => *shown,
        DependencyInventoryBody::Delta { total, .. } => *total,
        _ => 0,
    };
    let palette = theme::palette();
    layout::inline(layout::LOOSE)
        .py_1p5()
        .px(px(theme::SPACE_12_PX))
        .border_t_1()
        .border_color(rgb(palette.panel_border))
        .bg(rgb(palette.panel_background))
        .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
        .text_color(rgb(palette.text_faint))
        .child(copy::dependency_footer_count(shown, view.packages))
        .child(div().ml_auto().child(copy::DEPENDENCY_KEYBOARD_HINT))
}

const LIST_MODE: &str = "list-mode";

const PROJECT_RISK_ID: &str = "dependencies-project-risk";

fn project_risk(view: &DependencyInventoryView) -> Scrollable<Div> {
    layout::column(layout::COMPACT)
        .flex_none()
        .h(px(theme::DEPENDENCY_PROJECT_RISK_HEIGHT_PX))
        .p(px(theme::SPACE_12_PX))
        .child(meta_text(copy::DEPENDENCY_PROJECT_RISK))
        .child(muted_text(copy::dependency_project_count(view.packages, view.manifests)))
        .children(
            view.risk
                .iter()
                .map(|&(label, count)| muted_text(copy::dependency_delta_count(label, count))),
        )
        .scroll_y(PROJECT_RISK_ID)
}

fn column<E: Styled>(element: E) -> E {
    let palette = theme::palette();
    element
        .flex_none()
        .h_full()
        .border_color(rgb(palette.panel_border))
        .bg(rgb(palette.panel_background))
}

pub fn dependency_inventory_panel(
    props: DependencyInventoryPanel,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let rows = list(&props, on_action);
    let DependencyInventoryPanel { view, table, search, sidebar, detail, .. } = props;
    let table = table.flex().flex_col().flex_1().min_h_0().child(rows);
    let toolbar = toolbar(search, sidebar.is_some(), on_action).child(
        layout::inline(layout::COMPACT).flex_none().children(
            [(false, copy::DEPENDENCY_VIEW_TABLE), (true, copy::DEPENDENCY_VIEW_TREE)].map(
                |(tree, label)| {
                    pressable(
                        compact_tab(div().child(label), view.tree_mode == tree),
                        crate::element_ids::dependencies_part_id(LIST_MODE, tree as usize),
                        action_press(on_action, DependencyAction::SetTreeMode(tree)),
                    )
                },
            ),
        ),
    );
    let detail = match detail {
        Some(detail) => detail.w_full().into_any_element(),
        None => empty_state(
            copy::DEPENDENCY_DETAIL_EMPTY,
            Some(copy::DEPENDENCY_DETAIL_EMPTY_DETAIL),
            DEPENDENCY_DETAIL_SELECTOR,
        )
        .px(px(theme::SPACE_16_PX))
        .into_any_element(),
    };
    gpui_base::v_flex()
        .debug_selector(|| DEPENDENCIES_PANEL_SELECTOR.to_owned())
        .flex_1()
        .min_h_0()
        .child(toolbar)
        .child(bar(theme::CHIP_PADDING_X_PX).child(dependency_chips(view, on_action)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .children(sidebar.map(|sidebar| {
                    column(
                        div()
                            .debug_selector(|| DEPENDENCIES_SIDEBAR_SELECTOR.to_owned())
                            .w(px(theme::DEPENDENCY_SIDEBAR_WIDTH_PX)),
                    )
                    .border_r_1()
                    .child(sidebar)
                }))
                .child(gpui_base::v_flex().flex_1().min_w_0().child(table))
                .child(
                    column(div().w(px(theme::DEPENDENCY_DETAIL_WIDTH_PX)).border_l_1())
                        .flex()
                        .flex_col()
                        .child(project_risk(view))
                        .child(div().flex_1().min_h_0().child(detail)),
                ),
        )
        .child(footer(view))
}
