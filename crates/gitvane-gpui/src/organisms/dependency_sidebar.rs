use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, action_click, button, icon_button,
    muted_text, toggle,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_COMPARE_SWITCH_ID, DEPENDENCIES_CONFIG_OPEN_ID, DEPENDENCIES_GROUP_SWITCH_ID,
    DEPENDENCIES_REF_BASE_SELECTOR, DEPENDENCIES_REF_HEAD_SELECTOR, DEPENDENCIES_REF_SWAP_ID,
    DEPENDENCIES_REFRESH_ADVISORIES_ID, DEPENDENCIES_SCAN_MANIFESTS_ID,
    DEPENDENCIES_SIDEBAR_SELECTOR,
};
use crate::model::{
    DependencyAction, DependencyInventoryBody, DependencyInventoryView, DependencyRefsView, RefSide,
};
use crate::molecules::{
    SelectState, dependency_facet_row, dependency_policy_row, labelled_row, select_row,
    settings_group,
};
use crate::theme;

pub struct DependencySidebar<'a> {
    pub view: &'a DependencyInventoryView,
    pub comparing: bool,
    pub group_by_risk: bool,
    pub refs: Option<DependencyRefsView>,
    pub config_available: bool,
}

fn section<E: IntoElement>(
    title: impl Into<SharedString>,
    rows: impl IntoIterator<Item = E>,
) -> Div {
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
        | DependencyInventoryBody::PickBase
        | DependencyInventoryBody::SameRef
        | DependencyInventoryBody::Identical
        | DependencyInventoryBody::Delta { .. }
        | DependencyInventoryBody::Rows { .. } => copy::dependency_data_manifests(view.manifests),
    }
}

fn advisories_status(view: &DependencyInventoryView) -> Option<String> {
    if matches!(
        view.body,
        DependencyInventoryBody::Loading
            | DependencyInventoryBody::NoManifests
            | DependencyInventoryBody::Unavailable(_)
    ) {
        None
    } else if view.online {
        view.advisories_checked.clone()
    } else {
        Some(copy::DEPENDENCY_DATA_OFFLINE.to_owned())
    }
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

fn ref_row(
    selector: &'static str,
    label: &'static str,
    side: RefSide,
    value: Option<&str>,
    refs: &DependencyRefsView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    select_row(
        selector,
        label,
        value.map_or_else(
            || SharedString::from(copy::DEPENDENCY_REF_UNSET),
            |name| SharedString::from(name.to_owned()),
        ),
        SelectState { open: refs.menu == Some(side), enabled: true },
        move |open| DependencyAction::SetRefMenu(open.then_some(side)),
        refs.choices
            .iter()
            .enumerate()
            .map(|(index, name)| (name.clone(), DependencyAction::PickRef(index)))
            .collect(),
        on_action,
    )
}

fn refs_section(refs: &DependencyRefsView, on_action: &ActionHandler<DependencyAction>) -> Div {
    section(
        copy::DEPENDENCY_COMPARE_REFS,
        [
            ref_row(
                DEPENDENCIES_REF_BASE_SELECTOR,
                copy::DEPENDENCY_REF_BASE_LABEL,
                RefSide::Base,
                refs.base.as_deref(),
                refs,
                on_action,
            ),
            ref_row(
                DEPENDENCIES_REF_HEAD_SELECTOR,
                copy::DEPENDENCY_REF_HEAD_LABEL,
                RefSide::Head,
                Some(&refs.head),
                refs,
                on_action,
            ),
            div().child(icon_button(
                DEPENDENCIES_REF_SWAP_ID,
                IconName::GitCompareArrows,
                copy::DEPENDENCY_REF_SWAP,
                IconButtonKind::Compact { enabled: refs.base.is_some() },
                action_click(on_action, DependencyAction::SwapRefs),
            )),
        ],
    )
}

fn facets_sections<'a>(
    view: &'a DependencyInventoryView,
    on_action: &'a ActionHandler<DependencyAction>,
) -> impl Iterator<Item = Div> + 'a {
    view.facets.iter().filter(|group| !group.rows.is_empty()).map(move |group| {
        section(
            group.group.title(),
            group.rows.iter().map(|row| dependency_facet_row(row, on_action)),
        )
    })
}

fn policies_section(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let rows =
        view.policies.iter().enumerate().map(|(index, policy)| {
            dependency_policy_row(index, policy, on_action).into_any_element()
        });
    section(
        copy::dependency_policies_heading(view.policies.len()),
        rows.chain(
            view.policies
                .is_empty()
                .then(|| muted_text(copy::DEPENDENCY_POLICIES_NONE).into_any_element()),
        ),
    )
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
                advisories_status(props.view),
                props.view.online,
                DependencyAction::SyncCorpus,
                on_action,
            ),
        ],
    )
}

fn config_section(available: bool, on_action: &ActionHandler<DependencyAction>) -> Div {
    section(
        copy::DEPENDENCY_SECTION_CONFIG,
        [div().child(button(
            ButtonKind::Secondary,
            DEPENDENCIES_CONFIG_OPEN_ID,
            copy::DEPENDENCY_CONFIG_OPEN,
            available,
            action_click(on_action, DependencyAction::OpenConfig),
        ))],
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
        .children(props.refs.as_ref().map(|refs| refs_section(refs, on_action)))
        .children(facets_sections(props.view, on_action))
        .child(policies_section(props.view, on_action))
        .child(data_section(&props, on_action))
        .child(config_section(props.config_available, on_action))
}
