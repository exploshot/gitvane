use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{AnyElement, App, Div, ListState, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, action_click, action_press, badge, icon_button,
    measured_list, meta_text, muted_text, resize_list, secondary_button, skeleton_block, toggle,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_EMPTY_CLEAR_ID, DEPENDENCIES_EMPTY_SELECTOR, DEPENDENCIES_LIST_ID,
    DEPENDENCIES_ONLY_PROBLEMS_ID, DEPENDENCIES_SIDEBAR_SELECTOR, DEPENDENCIES_SIDEBAR_TOGGLE_ID,
    DEPENDENCY_DETAIL_SELECTOR, DEPENDENCY_SURFACE_ROW, dependencies_part_id,
    dependency_row_selector,
};
use crate::model::{
    DependencyAction, DependencyInventoryBody, DependencyInventoryView, DependencyLineView,
    DependencyRowView,
};
use crate::molecules::{
    choice_segments, dependency_delta_row, dependency_family_row, dependency_group_row,
    dependency_status_icon, dependency_table_header, empty_state, inventory_row, labelled_row,
    share_bar,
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

pub type LineSource = Rc<dyn Fn(usize, &mut App) -> Option<DependencyLineView>>;

pub struct DependencyInventoryPanel<'a> {
    pub view: &'a DependencyInventoryView,
    pub scroll: &'a ListState,
    pub line: LineSource,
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
    empty_state(line, Some(detail.into()), DEPENDENCIES_EMPTY_SELECTOR).px(px(theme::SPACE_12_PX))
}

fn list(props: &DependencyInventoryPanel, on_action: &ActionHandler<DependencyAction>) -> Div {
    match &props.view.body {
        DependencyInventoryBody::Loading => skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS),
        DependencyInventoryBody::Blank => div(),
        DependencyInventoryBody::Unavailable(line) => {
            empty(line, copy::DEPENDENCY_UNAVAILABLE_DETAIL.as_str())
        }
        DependencyInventoryBody::NoManifests => empty(
            copy::DEPENDENCY_INVENTORY_NONE.as_str(),
            copy::DEPENDENCY_INVENTORY_NONE_DETAIL.as_str(),
        ),
        DependencyInventoryBody::NoMatches => empty(
            copy::DEPENDENCY_INVENTORY_EMPTY.as_str(),
            copy::DEPENDENCY_INVENTORY_EMPTY_DETAIL.as_str(),
        )
        .when(props.view.filtered, |empty| {
            empty.child(secondary_button(
                DEPENDENCIES_EMPTY_CLEAR_ID,
                copy::DEPENDENCY_CLEAR_FILTERS,
                action_click(on_action, DependencyAction::ClearFilters),
            ))
        }),
        DependencyInventoryBody::PickBase => empty(
            copy::DEPENDENCY_COMPARE_PICK_BASE.as_str(),
            copy::DEPENDENCY_COMPARE_PICK_BASE_DETAIL.as_str(),
        ),
        DependencyInventoryBody::Identical => empty(
            copy::DEPENDENCY_COMPARE_IDENTICAL.as_str(),
            copy::DEPENDENCY_COMPARE_IDENTICAL_DETAIL.as_str(),
        ),
        DependencyInventoryBody::SameRef => empty(
            copy::DEPENDENCY_COMPARE_SAME_REF.as_str(),
            copy::DEPENDENCY_COMPARE_SAME_REF_DETAIL.as_str(),
        ),
        DependencyInventoryBody::Delta { lines, .. } => {
            let (total, lines) = (lines.len(), lines.clone());
            table_body(
                dependency_table_header(true, false, props.view.sort, on_action),
                props.scroll,
                (total, Rc::new(move |index: usize, _: &mut App| lines.get(index).cloned())),
                on_action,
            )
        }
        DependencyInventoryBody::Rows { total, .. } => table_body(
            rows_header(props.view, on_action),
            props.scroll,
            (*total, Rc::clone(&props.line)),
            on_action,
        ),
    }
}

fn rows_header(view: &DependencyInventoryView, on_action: &ActionHandler<DependencyAction>) -> Div {
    if !view.tree_mode {
        return dependency_table_header(false, view.versions, view.sort, on_action);
    }
    bar(theme::SPACE_4_PX).children(view.only_problems.map(|only| {
        let press = action_press(on_action, DependencyAction::ToggleOnlyProblems);
        labelled_row(
            copy::DEPENDENCY_ONLY_PROBLEMS,
            toggle(DEPENDENCIES_ONLY_PROBLEMS_ID, only, press),
        )
    }))
}

fn line_element(
    line: &DependencyLineView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    match line {
        DependencyLineView::Tree { position, row, tree } => {
            inventory_row(row, Some((*position, tree)), on_action).into_any_element()
        }
        DependencyLineView::Family { position, tree } => {
            dependency_family_row(*position, tree, on_action).into_any_element()
        }
        DependencyLineView::Message(text) => h_flex()
            .h(px(theme::sized(theme::ROW_H_PX)))
            .px(px(theme::SPACE_12_PX))
            .child(div().min_w_0().truncate().child(meta_text(SharedString::from(text.clone()))))
            .into_any_element(),
        DependencyLineView::Group(group) => {
            dependency_group_row(group, on_action).into_any_element()
        }
        DependencyLineView::Row(row) => inventory_row(row, None, on_action).into_any_element(),
        DependencyLineView::Delta(row) => dependency_delta_row(row, on_action).into_any_element(),
    }
}

fn table_body(
    header: Div,
    list: &ListState,
    (total, line): (usize, LineSource),
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    resize_list(list, total, theme::sized(theme::ROW_H_PX));
    let on_action = Rc::clone(on_action);
    let body = div().id(DEPENDENCIES_LIST_ID);
    v_flex().flex_1().min_h_0().child(header).child(measured_list(
        DEPENDENCIES_LIST_ID,
        list,
        body,
        move |index, _, cx| {
            let line = line(index, cx).map(|line| line_element(&line, &on_action));
            div().w_full().children(line).into_any_element()
        },
    ))
}

fn footer(view: &DependencyInventoryView) -> Div {
    let shown = match &view.body {
        DependencyInventoryBody::Rows { shown, .. }
        | DependencyInventoryBody::Delta { shown, .. } => *shown,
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

fn project_overview(view: &DependencyInventoryView) -> Div {
    if view.risk.is_empty() {
        return empty_state(
            copy::DEPENDENCY_DETAIL_EMPTY,
            Some(copy::DEPENDENCY_DETAIL_EMPTY_DETAIL.into()),
            DEPENDENCY_DETAIL_SELECTOR,
        );
    }
    let packages: usize = view.risk.iter().map(|(_, count, _)| count).sum();
    let segments: Vec<_> =
        view.risk.iter().map(|&(_, count, tone)| (count, tone.color())).collect();
    empty_state(copy::DEPENDENCY_PROJECT_RISK, None, DEPENDENCY_DETAIL_SELECTOR)
        .child(muted_text(copy::dependency_project_count(packages, view.manifests)))
        .children(view.advisories_status.clone().map(muted_text))
        .child(share_bar(&segments))
        .children(view.risk.iter().map(|&(label, count, tone)| {
            layout::inline(layout::NORMAL)
                .child(badge(label, tone))
                .child(div().ml_auto().child(muted_text(count.to_string())))
        }))
        .children(view.unchecked_reason.map(muted_text))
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
        choice_segments(
            [false, true],
            view.tree_mode,
            |index| dependencies_part_id(LIST_MODE, index),
            |tree| if tree { copy::DEPENDENCY_VIEW_TREE } else { copy::DEPENDENCY_VIEW_TABLE },
            DependencyAction::SetTreeMode,
            on_action,
        )
        .flex_none(),
    );
    let detail = match detail {
        Some(detail) => detail.w_full().into_any_element(),
        None => project_overview(view).px(px(theme::SPACE_16_PX)).into_any_element(),
    };
    gpui_base::v_flex()
        .flex_1()
        .min_h_0()
        .child(toolbar)
        .child(bar(theme::CHIP_PADDING_X_PX).child(dependency_chips(view, on_action)))
        .children(view.licence_rules_unread.then(|| {
            bar(theme::CHIP_PADDING_X_PX).child(muted_text(copy::DEPENDENCY_LICENCE_RULES_UNREAD))
        }))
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
                        .child(div().flex_1().min_h_0().child(detail)),
                ),
        )
        .child(footer(view))
}
