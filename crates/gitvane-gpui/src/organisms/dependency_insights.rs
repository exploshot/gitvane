use gpui::prelude::*;
use gpui::{Div, ScrollHandle, SharedString, Stateful, div, px};

use crate::atoms::{
    ActionHandler, action_click, count_badge, muted_text, pressable, section_title, tab_pill,
    virtual_list,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_EMPTY_SELECTOR, DEPENDENCIES_LIST_ID, DEPENDENCIES_PANEL_SELECTOR,
    DEPENDENCY_SURFACE_ROW, dependencies_pill_id, dependency_row_selector,
};
use crate::model::{
    DependencyAction, DependencyCompareBody, DependencyInventoryBody, DependencyInventoryView,
    DependencyRowView, ReleaseLookup, ecosystem_label,
};
use crate::molecules::{dependency_inventory_row, dependency_status_icon, empty_state};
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
    pub search: Stateful<Div>,
    pub refs: Option<(Stateful<Div>, Stateful<Div>)>,
    pub comparing: bool,
    pub detail: Option<Stateful<Div>>,
}

fn pill(
    slug: &str,
    label: &'static str,
    count: Option<usize>,
    selected: bool,
    action: DependencyAction,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let body = tab_pill(
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(SharedString::from(label))
            .children(count.map(|count| count_badge(count.to_string()))),
        selected,
    );
    pressable(body, dependencies_pill_id(slug), true, action_click(on_action, action))
}

fn toolbar(
    view: &DependencyInventoryView,
    comparing: bool,
    search: Stateful<Div>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(div().w(px(theme::DEPENDENCY_SEARCH_WIDTH_PX)).child(search))
        .child(pill(
            "all",
            copy::DEPENDENCY_ALL_ECOSYSTEMS,
            None,
            view.all_ecosystems,
            DependencyAction::PickEcosystem(None),
            on_action,
        ))
        .children(view.ecosystems.iter().map(|&(ecosystem, selected)| {
            pill(
                ecosystem.name(),
                ecosystem_label(ecosystem),
                None,
                selected,
                DependencyAction::PickEcosystem(Some(ecosystem)),
                on_action,
            )
        }))
        .children(view.filters.iter().map(|entry| {
            pill(
                entry.filter.slug(),
                entry.filter.label(),
                Some(entry.count),
                entry.selected,
                DependencyAction::PickFilter(entry.filter),
                on_action,
            )
        }))
        .child(div().ml_auto().child(pill(
            "compare",
            copy::DEPENDENCY_COMPARE_TOGGLE,
            None,
            comparing,
            DependencyAction::ToggleCompare,
            on_action,
        )))
}

fn compare_section(body: &DependencyCompareBody) -> Div {
    match body {
        DependencyCompareBody::Loading => div().child(muted_text(copy::DEPENDENCY_LOADING)),
        DependencyCompareBody::Unavailable(line) => empty_state(
            line,
            Some(copy::DEPENDENCY_UNAVAILABLE_DETAIL),
            DEPENDENCIES_EMPTY_SELECTOR,
        ),
        DependencyCompareBody::Ready { lines, changes, partial } => div()
            .flex()
            .flex_col()
            .children(partial.map(muted_text))
            .child(section_title(copy::DEPENDENCY_COMPARE_CHANGED))
            .children(
                changes
                    .iter()
                    .chain(lines)
                    .map(|line| muted_text(SharedString::from(line.clone()))),
            ),
    }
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
        ),
        DependencyInventoryBody::Rows { rows, total, first } => {
            div().flex().flex_col().flex_1().min_h_0().child(virtual_list(
                DEPENDENCIES_LIST_ID,
                props.scroll,
                *total,
                *first..*first + rows.len(),
                theme::DEPENDENCY_ROW_HEIGHT_PX,
                rows.iter()
                    .map(|row| dependency_inventory_row(row, on_action).into_any_element())
                    .collect(),
            ))
        }
    }
}

pub fn dependency_inventory_panel(
    props: DependencyInventoryPanel,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let table = list(&props, on_action);
    let DependencyInventoryPanel { view, search, refs, comparing, detail, .. } = props;
    let toolbar = toolbar(view, comparing, search, on_action);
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
        .children(refs.map(|(base, head)| div().flex().gap_2().child(base).child(head)))
        .children(view.compare.as_ref().map(compare_section))
        .when(view.truncated, |panel| panel.child(muted_text(copy::DEPENDENCY_INVENTORY_TRUNCATED)))
        .when(view.releases == ReleaseLookup::Offline, |panel| {
            panel.child(muted_text(copy::DEPENDENCY_RELEASES_OFFLINE))
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(div().flex().flex_col().flex_1().min_w_0().child(table))
                .children(detail),
        )
}
