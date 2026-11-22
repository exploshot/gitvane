use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, action_click, count_badge, icon_button, muted_text,
    pressable, tab_pill, toggle,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_COMPARE_SWITCH_ID, DEPENDENCIES_GROUP_SWITCH_ID,
    DEPENDENCIES_REFRESH_ADVISORIES_ID, DEPENDENCIES_SCAN_MANIFESTS_ID,
    DEPENDENCIES_SIDEBAR_SELECTOR, dependencies_pill_id,
};
use crate::model::{
    DependencyAction, DependencyInventoryBody, DependencyInventoryView, ecosystem_label,
};
use crate::molecules::{labelled_row, settings_group};
use crate::theme;

pub struct DependencySidebar<'a> {
    pub view: &'a DependencyInventoryView,
    pub comparing: bool,
    pub group_by_risk: bool,
}

fn section(title: &'static str, rows: impl IntoIterator<Item = Div>) -> Div {
    settings_group(title, None, None, rows.into_iter().map(IntoElement::into_any_element))
}

fn switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    action: DependencyAction,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    labelled_row(label, toggle(id, on, true, action_click(on_action, action)))
}

fn data_row(
    label: &'static str,
    id: &'static str,
    tooltip: &'static str,
    status: Option<String>,
    enabled: bool,
    action: DependencyAction,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    labelled_row(
        label,
        div().flex().items_center().gap_2().children(status.map(muted_text)).child(icon_button(
            id,
            IconName::RefreshCw,
            tooltip,
            IconButtonKind::Compact { enabled },
            action_click(on_action, action),
        )),
    )
}

fn manifests_status(view: &DependencyInventoryView) -> String {
    match view.body {
        DependencyInventoryBody::Loading => copy::DEPENDENCY_DATA_SCANNING.to_owned(),
        DependencyInventoryBody::Unavailable(_)
        | DependencyInventoryBody::NoManifests
        | DependencyInventoryBody::NoMatches
        | DependencyInventoryBody::Rows { .. } => copy::dependency_data_manifests(view.manifests),
    }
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

fn view_section(props: &DependencySidebar, on_action: &ActionHandler<DependencyAction>) -> Div {
    section(
        copy::DEPENDENCY_SECTION_VIEW,
        [
            switch(
                DEPENDENCIES_GROUP_SWITCH_ID,
                copy::DEPENDENCY_GROUP_BY_RISK,
                props.group_by_risk,
                DependencyAction::ToggleGroupByRisk,
                on_action,
            ),
            switch(
                DEPENDENCIES_COMPARE_SWITCH_ID,
                copy::DEPENDENCY_COMPARE_REFS,
                props.comparing,
                DependencyAction::ToggleCompare,
                on_action,
            ),
        ],
    )
}

fn filters_section(props: &DependencySidebar, on_action: &ActionHandler<DependencyAction>) -> Div {
    let view = props.view;
    let pills = div()
        .flex()
        .flex_wrap()
        .gap_2()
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
        }));
    section(copy::DEPENDENCY_SECTION_FILTERS, [pills])
}

fn data_section(props: &DependencySidebar, on_action: &ActionHandler<DependencyAction>) -> Div {
    section(
        copy::DEPENDENCY_SECTION_DATA,
        [
            data_row(
                copy::DEPENDENCY_DATA_MANIFESTS,
                DEPENDENCIES_SCAN_MANIFESTS_ID,
                copy::DEPENDENCY_DATA_SCAN_MANIFESTS,
                Some(manifests_status(props.view)),
                true,
                DependencyAction::ScanManifests,
                on_action,
            ),
            data_row(
                copy::DEPENDENCY_DATA_ADVISORIES,
                DEPENDENCIES_REFRESH_ADVISORIES_ID,
                copy::DEPENDENCY_DATA_REFRESH_ADVISORIES,
                props.view.releases_offline.then(|| copy::DEPENDENCY_DATA_OFFLINE.to_owned()),
                !props.view.releases_offline,
                DependencyAction::SyncCorpus,
                on_action,
            ),
        ],
    )
}

pub fn dependency_sidebar(
    props: DependencySidebar,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    div()
        .debug_selector(|| DEPENDENCIES_SIDEBAR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .gap_4()
        .w(px(theme::DEPENDENCY_SIDEBAR_WIDTH_PX))
        .h_full()
        .p(px(theme::PANEL_PADDING_X_PX))
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .id(DEPENDENCIES_SIDEBAR_SELECTOR)
        .overflow_y_scroll()
        .child(view_section(&props, on_action))
        .child(filters_section(&props, on_action))
        .child(data_section(&props, on_action))
}
