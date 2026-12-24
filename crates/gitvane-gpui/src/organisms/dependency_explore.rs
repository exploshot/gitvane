use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};

use super::dependency_package_facts::{listed_section, section};
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ChipSize, IconName, IconSize, ScrollRegion, action_click,
    button, dialog_panel, icon_sized, meta_text, mono_text, muted_text, outline_chip, press,
    press_if, pressable, skeleton_line, text_action,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_PART_FIX, DEPENDENCIES_PART_LOCATION, DEPENDENCIES_PART_TREE,
    DEPENDENCIES_PART_USAGE, dependencies_part_id,
};
use crate::model::StatusNote;
use crate::model::{
    BumpPlanView, DependencyAction, ExploreView, FixView, TreeRowView, UsageGroupView, UsagesView,
};
use crate::molecules::dependency_status_pills;
use crate::theme;
use gpui_component::scroll::Scrollable;

const FIX_CHOICES_ID: &str = "dependency-fix-choices";

fn tree_row(
    position: usize,
    row: &TreeRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let palette = theme::palette();
    let chevron = if row.expandable {
        let name = if row.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
        icon_sized(name, IconSize::Chip, palette.text_muted).into_any_element()
    } else {
        div().size(px(IconSize::Chip.px())).into_any_element()
    };
    let content = layout::inline(layout::NORMAL)
        .child(chevron)
        .child(mono_text(SharedString::from(row.name.clone()), palette.text))
        .child(meta_text(SharedString::from(row.version.clone())))
        .child(dependency_status_pills(row.status, &StatusNote::None, None))
        .children((row.advisories > 0).then(|| {
            outline_chip(
                SharedString::from(copy::dependency_tree_advisories(row.advisories)),
                BadgeTone::Danger,
                ChipSize::Compact,
            )
        }))
        .children(
            row.license
                .clone()
                .map(|license| outline_chip(license, BadgeTone::Neutral, ChipSize::Compact)),
        );
    let content = layout::column(layout::COMPACT)
        .pl(px(theme::DEPENDENCY_TREE_INDENT_PX * row.depth as f32))
        .child(content)
        .child(meta_text(SharedString::from(row.branch.clone())).whitespace_nowrap());
    if !row.expandable {
        return content.into_any_element();
    }
    let id = dependencies_part_id(DEPENDENCIES_PART_TREE, position);
    let click = press(action_click(on_action, DependencyAction::ToggleTreeNode(position)));
    pressable(content, id, click).into_any_element()
}

fn usage_group(group: &UsageGroupView, on_action: &ActionHandler<DependencyAction>) -> AnyElement {
    let palette = theme::palette();
    layout::column(layout::COMPACT)
        .child(meta_text(group.title))
        .children(group.rows.iter().map(|row| {
            let id = dependencies_part_id(DEPENDENCIES_PART_USAGE, row.index);
            div()
                .pl_2()
                .child(text_action(
                    id,
                    SharedString::from(row.location.clone()),
                    press(action_click(on_action, DependencyAction::OpenUsage(row.index))),
                ))
                .child(mono_text(SharedString::from(row.text.clone()), palette.text_secondary))
        }))
        .children((group.hidden > 0).then(|| meta_text(copy::dependency_usage_more(group.hidden))))
        .into_any_element()
}

fn bump_plan(plan: &BumpPlanView, busy: bool, on_action: &ActionHandler<DependencyAction>) -> Div {
    let palette = theme::palette();
    layout::column(layout::COMPACT)
        .child(mono_text(SharedString::from(plan.range.clone()), palette.text))
        .children(plan.diff.iter().map(|line| {
            let color = if line.added { palette.success } else { palette.danger };
            mono_text(SharedString::from(line.text.clone()), color)
        }))
        .child(muted_text(plan.lockfile_note))
        .child(
            layout::row(layout::NORMAL)
                .child(button(
                    ButtonKind::Primary,
                    dependencies_part_id(DEPENDENCIES_PART_FIX, "apply"),
                    copy::DEPENDENCY_FIX_APPLY,
                    press_if(!busy, action_click(on_action, DependencyAction::ConfirmBump)),
                ))
                .child(button(
                    ButtonKind::Ghost,
                    dependencies_part_id(DEPENDENCIES_PART_FIX, "cancel"),
                    copy::CANCEL,
                    press_if(!busy, action_click(on_action, DependencyAction::DismissBump)),
                )),
        )
}

fn fix_body(fix: &FixView, on_action: &ActionHandler<DependencyAction>) -> Vec<AnyElement> {
    let plan = |part: &'static str, label: &'static str, action| {
        button(
            ButtonKind::Secondary,
            dependencies_part_id(DEPENDENCIES_PART_FIX, part),
            label,
            press_if(!fix.busy, action_click(on_action, action)),
        )
        .into_any_element()
    };
    let mut choices = vec![plan("plan", copy::DEPENDENCY_FIX_PLAN, DependencyAction::PlanBump)];
    if fix.wanted_offered {
        choices.push(plan(
            "plan-wanted",
            copy::DEPENDENCY_FIX_PLAN_WANTED,
            DependencyAction::PlanWantedBump,
        ));
    }
    if !fix.versions.is_empty() {
        choices.push(plan(
            "choose",
            copy::DEPENDENCY_FIX_CHOOSE,
            DependencyAction::ChooseFixedBump,
        ));
    }
    choices
}

pub fn dependency_fix_dialog(fix: &FixView, on_action: &ActionHandler<DependencyAction>) -> Div {
    let content = match &fix.plan {
        Some(plan) => vec![bump_plan(plan, fix.busy, on_action).into_any_element()],
        None => fix
            .versions
            .iter()
            .enumerate()
            .map(|(index, version)| {
                button(
                    ButtonKind::Secondary,
                    dependencies_part_id(DEPENDENCIES_PART_FIX, index),
                    SharedString::from(shared_types::text_safety::bounded_line(
                        version,
                        shared_types::MAX_DEPENDENCY_VERSION_BYTES,
                    )),
                    press_if(
                        !fix.busy,
                        action_click(on_action, DependencyAction::PlanFixedBump(index)),
                    ),
                )
                .into_any_element()
            })
            .collect(),
    };
    dialog_panel(theme::palette().border)
        .p_3()
        .child(meta_text(copy::DEPENDENCY_FIX_TITLE))
        .child(
            layout::column(layout::NORMAL)
                .h(px(theme::DEPENDENCY_CONFIG_BODY_MAX_HEIGHT_PX))
                .scroll_y(FIX_CHOICES_ID)
                .children(content),
        )
        .child(button(
            ButtonKind::Ghost,
            dependencies_part_id(DEPENDENCIES_PART_FIX, "close"),
            copy::CANCEL,
            press_if(!fix.busy, action_click(on_action, DependencyAction::DismissBump)),
        ))
}

pub fn dependency_fix_section(
    fix: &FixView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    fix.offered.then(|| section(copy::DEPENDENCY_FIX_TITLE, fix_body(fix, on_action), None))
}

fn usages_section(usages: &UsagesView, on_action: &ActionHandler<DependencyAction>) -> Option<Div> {
    match usages {
        UsagesView::Absent => None,
        UsagesView::Loading => Some(section(
            copy::DEPENDENCY_USAGES_TITLE,
            vec![skeleton_line(theme::INSIGHTS_STAT_SKELETON_WIDTH).into_any_element()],
            None,
        )),
        UsagesView::Found { groups, total, truncated } => Some(section(
            &copy::dependency_usages_heading(*total),
            groups
                .iter()
                .map(|group| usage_group(group, on_action))
                .chain(
                    truncated
                        .then(|| meta_text(copy::DEPENDENCY_USAGES_TRUNCATED).into_any_element()),
                )
                .collect(),
            Some(copy::DEPENDENCY_USAGES_NONE),
        )),
    }
}

pub fn dependency_explore_sections(
    explore: &ExploreView,
    on_action: &ActionHandler<DependencyAction>,
) -> Vec<Div> {
    let declared = explore.declared.iter().map(|(kind, label)| {
        text_action(
            dependencies_part_id(DEPENDENCIES_PART_LOCATION, label),
            SharedString::from(label.clone()),
            press(action_click(on_action, DependencyAction::OpenLocation(*kind))),
        )
        .into_any_element()
    });
    let tree = explore
        .tree
        .iter()
        .enumerate()
        .map(|(position, row)| tree_row(position, row, on_action))
        .chain(
            explore
                .tree_truncated
                .then(|| meta_text(copy::DEPENDENCY_TREE_TRUNCATED).into_any_element()),
        );
    [
        listed_section(copy::DEPENDENCY_DECLARED_TITLE, declared.collect()),
        usages_section(&explore.usages, on_action),
        listed_section(copy::DEPENDENCY_TREE_TITLE, tree.collect()),
    ]
    .into_iter()
    .flatten()
    .collect()
}
