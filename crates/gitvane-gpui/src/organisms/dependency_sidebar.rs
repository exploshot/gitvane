use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, FocusHandle, SharedString, div, px};
use gpui_component::input::InputState;
use gpui_component::scroll::Scrollable;

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, IconSize, ScrollRegion, TooltipExt,
    action_click, action_press, action_press_if, button, chevron_action, icon_button, icon_sized,
    input_field, muted_text, section_title, toggle,
};
use shared_types::COOLDOWN_MAX_DAYS;

use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_COMPARE_SWITCH_ID, DEPENDENCIES_CONFIG_OPEN_ID, DEPENDENCIES_COOLDOWN_BYPASS_ID,
    DEPENDENCIES_COOLDOWN_CARGO_ID, DEPENDENCIES_COOLDOWN_HOLD_ID, DEPENDENCIES_COOLDOWN_NPM_ID,
    DEPENDENCIES_COOLDOWN_OVERRIDES_ID, DEPENDENCIES_GROUP_SWITCH_ID,
    DEPENDENCIES_REF_BASE_SELECTOR, DEPENDENCIES_REF_HEAD_SELECTOR, DEPENDENCIES_REF_SWAP_ID,
    DEPENDENCIES_REFRESH_ADVISORIES_ID, DEPENDENCIES_SCAN_MANIFESTS_ID,
    DEPENDENCIES_SIDEBAR_SELECTOR, DEPENDENCIES_TURN_ON_LOOKUPS_ID, choice_id,
};
use crate::model::{
    CooldownField, DependencyAction, DependencyInventoryBody, DependencyInventoryView,
    DependencyRefsView, RefSide,
};
use crate::molecules::{
    DropdownAlign, SwitcherPanel, dependency_facet_row, dependency_policy_row, disabled_reason,
    labelled_row, menu_highlight, menu_row, open_on_arrows, settings_group, switcher_dropdown,
};
use crate::theme;

pub struct DependencySidebar<'a> {
    pub view: &'a DependencyInventoryView,
    pub comparing: bool,
    pub group_by_risk: bool,
    pub refs: Option<DependencyRefsView>,
    pub ref_filter: Option<Entity<InputState>>,
    pub config_refusal: Option<&'static str>,
    pub ref_focus: &'a FocusHandle,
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
    labelled_row(label, toggle(id, on, action_press(on_action, action)))
}

fn data_row(
    label: &'static str,
    id: &'static str,
    tooltip: &'static str,
    status: Option<AnyElement>,
    enabled: bool,
    action: DependencyAction,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    labelled_row(
        label,
        layout::inline(layout::NORMAL).children(status).child(icon_button(
            id,
            IconName::RefreshCw,
            tooltip,
            IconButtonKind::Compact,
            action_press_if(enabled, on_action, action),
        )),
    )
}

fn manifests_status(view: &DependencyInventoryView) -> AnyElement {
    match view.body {
        DependencyInventoryBody::Loading => {
            icon_sized(IconName::LoaderCircle, IconSize::Chip, theme::palette().text_faint)
                .into_any_element()
        }
        DependencyInventoryBody::Blank => div().into_any_element(),
        _ => muted_text(copy::dependency_data_manifests(view.manifests)).into_any_element(),
    }
}

fn advisories_status(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<AnyElement> {
    if view.syncing || view.online {
        return view.advisories_status.clone().map(|status| muted_text(status).into_any_element());
    }
    Some(
        gpui_base::v_flex()
            .items_end()
            .gap_1()
            .child(muted_text(copy::DEPENDENCY_DATA_LOOKUPS_OFF))
            .child(button(
                ButtonKind::Ghost,
                DEPENDENCIES_TURN_ON_LOOKUPS_ID,
                copy::DEPENDENCY_DATA_TURN_ON,
                action_press(on_action, DependencyAction::EnableLookups),
            ))
            .into_any_element(),
    )
}

fn view_section(props: &DependencySidebar, on_action: &ActionHandler<DependencyAction>) -> Div {
    section(
        copy::DEPENDENCY_SECTION_VIEW,
        [
            (
                DEPENDENCIES_GROUP_SWITCH_ID,
                copy::DEPENDENCY_GROUP_BY_RISK,
                props.group_by_risk,
                DependencyAction::ToggleGroupByRisk,
            ),
            (
                DEPENDENCIES_COMPARE_SWITCH_ID,
                copy::DEPENDENCY_COMPARE_REFS,
                props.comparing,
                DependencyAction::ToggleCompare,
            ),
        ]
        .map(|(id, label, on, action)| switch(id, label, on, action, on_action)),
    )
}

fn ref_row(
    side: RefSide,
    refs: &DependencyRefsView,
    filter: Option<&Entity<InputState>>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let (selector, label, value) = match side {
        RefSide::Base => {
            (DEPENDENCIES_REF_BASE_SELECTOR, copy::DEPENDENCY_REF_BASE_LABEL, refs.base.as_deref())
        }
        RefSide::Head => (
            DEPENDENCIES_REF_HEAD_SELECTOR,
            copy::DEPENDENCY_REF_HEAD_LABEL,
            Some(refs.head.as_str()),
        ),
    };
    let open = refs.menu == Some(side);
    let value =
        SharedString::from(value.map_or(copy::DEPENDENCY_REF_UNSET, |name| name).to_owned());
    let trigger = chevron_action(
        selector,
        value.clone(),
        (IconName::ChevronDown, IconSize::Chip, false),
        action_press(on_action, DependencyAction::SetRefMenu((!open).then_some(side))),
    )
    .hint(value);
    let opener = action_click(on_action, DependencyAction::SetRefMenu(Some(side)));
    let trigger = open_on_arrows(trigger, open, opener);
    let panel = filter.filter(|_| open).map(|filter| SwitcherPanel {
        title: None,
        search: Some(input_field(filter).into_any_element()),
        rows: refs
            .choices
            .iter()
            .map(|(index, name)| {
                let row = menu_row(
                    choice_id(selector, *index),
                    SharedString::from(name.clone()),
                    false,
                    action_press(on_action, DependencyAction::PickRef(*index)),
                );
                menu_highlight(row, refs.highlighted == Some(*index)).into_any_element()
            })
            .collect(),
        highlighted: refs.choices.iter().position(|(index, _)| refs.highlighted == Some(*index)),
        empty: copy::DEPENDENCY_REF_EMPTY,
        footer: Vec::new(),
    });
    let dismiss = Rc::clone(on_action);
    layout::column(layout::COMPACT)
        .debug_selector(|| selector.to_owned())
        .child(section_title(label))
        .child(
            switcher_dropdown(
                selector,
                trigger,
                panel,
                DropdownAlign::Start,
                theme::MENU_WIDTH_PX,
                move |_, _, cx| dismiss(DependencyAction::SetRefMenu(None), cx),
            )
            .w_full(),
        )
}

fn refs_section(
    refs: &DependencyRefsView,
    filter: Option<&Entity<InputState>>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    section(
        copy::DEPENDENCY_COMPARE_REFS,
        [
            ref_row(RefSide::Base, refs, filter, on_action),
            ref_row(RefSide::Head, refs, filter, on_action),
            div().child(icon_button(
                DEPENDENCIES_REF_SWAP_ID,
                IconName::GitCompareArrows,
                copy::DEPENDENCY_REF_SWAP,
                IconButtonKind::Compact,
                action_press_if(refs.base.is_some(), on_action, DependencyAction::SwapRefs),
            )),
        ],
    )
}

fn facets_sections<'a>(
    view: &'a DependencyInventoryView,
    on_action: &'a ActionHandler<DependencyAction>,
) -> impl Iterator<Item = Div> + 'a {
    view.facets.iter().map(move |group| {
        section(
            group.group.title(),
            group
                .rows
                .iter()
                .map(|row| dependency_facet_row(row, on_action).into_any_element())
                .chain(
                    group
                        .rows
                        .is_empty()
                        .then(|| muted_text(copy::DEPENDENCY_FACET_NONE).into_any_element()),
                ),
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
                advisories_status(props.view, on_action),
                props.view.online && !props.view.syncing,
                DependencyAction::SyncCorpus,
                on_action,
            ),
        ],
    )
}

fn cooldown_stepper(
    base: &'static str,
    label: &'static str,
    days: Option<u32>,
    inherited: u32,
    field: CooldownField,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let effective = match days {
        Some(days) => days,
        None => inherited,
    };
    let step = |index: usize, glyph: IconName, tooltip: &'static str, delta: i32, enabled: bool| {
        icon_button(
            choice_id(base, index),
            glyph,
            tooltip,
            IconButtonKind::Compact,
            action_press_if(enabled, on_action, DependencyAction::StepCooldown(field, delta)),
        )
    };
    let value = days.map_or_else(
        || copy::DEPENDENCY_COOLDOWN_INHERIT.to_owned(),
        copy::dependency_cooldown_days,
    );
    labelled_row(
        label,
        layout::inline(layout::COMPACT)
            .child(step(0, IconName::Minus, copy::DEPENDENCY_COOLDOWN_DECREASE, -1, effective > 0))
            .child(muted_text(value))
            .child(step(
                1,
                IconName::Plus,
                copy::DEPENDENCY_COOLDOWN_INCREASE,
                1,
                effective < COOLDOWN_MAX_DAYS,
            )),
    )
}

fn overrides_rows(
    view: &DependencyInventoryView,
    on_action: &ActionHandler<DependencyAction>,
) -> Vec<AnyElement> {
    let cooldown = &view.cooldown;
    let glyph = if view.overrides_open { IconName::ChevronDown } else { IconName::ChevronRight };
    let disclosure = chevron_action(
        DEPENDENCIES_COOLDOWN_OVERRIDES_ID,
        copy::DEPENDENCY_COOLDOWN_OVERRIDES,
        (glyph, IconSize::Chip, true),
        action_press(on_action, DependencyAction::ToggleCooldownOverrides),
    );
    let open = [
        cooldown_stepper(
            DEPENDENCIES_COOLDOWN_CARGO_ID,
            copy::DEPENDENCY_COOLDOWN_CARGO,
            cooldown.crates_io_days,
            cooldown.global_days,
            CooldownField::Cargo,
            on_action,
        ),
        cooldown_stepper(
            DEPENDENCIES_COOLDOWN_NPM_ID,
            copy::DEPENDENCY_COOLDOWN_NPM,
            cooldown.npm_days,
            cooldown.global_days,
            CooldownField::Npm,
            on_action,
        ),
        switch(
            DEPENDENCIES_COOLDOWN_BYPASS_ID,
            copy::DEPENDENCY_COOLDOWN_BYPASS,
            cooldown.security_bypass,
            DependencyAction::ToggleSecurityBypass,
            on_action,
        ),
    ];
    std::iter::once(disclosure.into_any_element())
        .chain(
            view.overrides_open
                .then_some(open)
                .into_iter()
                .flatten()
                .map(IntoElement::into_any_element),
        )
        .collect()
}

fn cooldown_section(
    view: &DependencyInventoryView,
    config_refusal: Option<&'static str>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let hold = cooldown_stepper(
        DEPENDENCIES_COOLDOWN_HOLD_ID,
        copy::DEPENDENCY_COOLDOWN_HOLD,
        Some(view.cooldown.global_days),
        view.cooldown.global_days,
        CooldownField::Hold,
        on_action,
    );
    let config = button(
        ButtonKind::Ghost,
        DEPENDENCIES_CONFIG_OPEN_ID,
        copy::DEPENDENCY_CONFIG_OPEN,
        action_press_if(config_refusal.is_none(), on_action, DependencyAction::OpenConfig),
    );
    section(
        copy::DEPENDENCY_SECTION_COOLDOWN,
        std::iter::once(hold.into_any_element()).chain(overrides_rows(view, on_action)).chain(
            std::iter::once(
                div()
                    .child(config)
                    .children(config_refusal.map(disabled_reason))
                    .into_any_element(),
            ),
        ),
    )
}

pub fn dependency_sidebar(
    props: DependencySidebar,
    on_action: &ActionHandler<DependencyAction>,
) -> Scrollable<Div> {
    layout::column(layout::WIDE)
        .flex_none()
        .w(px(theme::DEPENDENCY_SIDEBAR_WIDTH_PX - theme::PANEL_BORDER_PX))
        .h_full()
        .p(px(theme::SPACE_12_PX))
        .pr(gpui_base::Scrollbar::width() + px(theme::SPACE_12_PX))
        .scroll_y(DEPENDENCIES_SIDEBAR_SELECTOR)
        .child(view_section(&props, on_action))
        .children(props.refs.as_ref().map(|refs| {
            refs_section(refs, props.ref_filter.as_ref(), on_action).track_focus(props.ref_focus)
        }))
        .children(facets_sections(props.view, on_action))
        .child(policies_section(props.view, on_action))
        .child(cooldown_section(props.view, props.config_refusal, on_action))
        .child(data_section(&props, on_action))
}
