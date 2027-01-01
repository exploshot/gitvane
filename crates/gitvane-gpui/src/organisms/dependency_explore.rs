use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};
use shared_types::dependency_actions::MAX_USAGES;

use super::dependency_package_facts::{listed_section, section};
use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_press, action_press_if, button, dialog_panel,
    meta_text, mono_text, muted_text, pressable, skeleton_line, text_action,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_PART_FIX, DEPENDENCIES_PART_LOCATION, DEPENDENCIES_PART_TREE,
    DEPENDENCIES_PART_USAGE, dependencies_part_id,
};
use crate::model::{
    BumpPlanView, DependencyAction, ExploreView, FixView, TreeRowView, UsageGroupView, UsagesView,
};
use crate::molecules::{dependency_tree_cells, dependency_tree_mark};
use crate::theme;

const FIX_CHOICES_ID: &str = "dependency-fix-choices";

fn tree_row(
    position: usize,
    row: &TreeRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let mark = (row.family.is_none() && row.more.is_none())
        .then(|| dependency_tree_mark(position, row.status));
    let content = layout::row(layout::NORMAL).items_stretch().children(dependency_tree_cells(
        row,
        mark,
        Div::into_any_element,
        true,
    ));
    if !row.expandable {
        return content.into_any_element();
    }
    let id = dependencies_part_id(DEPENDENCIES_PART_TREE, position);
    let click = action_press(on_action, DependencyAction::ToggleTreeNode(position));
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
                    action_press(on_action, DependencyAction::OpenUsage(row.index)),
                ))
                .child(mono_text(SharedString::from(row.text.clone()), palette.text_secondary))
        }))
        .children((group.hidden > 0).then(|| {
            text_action(
                dependencies_part_id(DEPENDENCIES_PART_USAGE, group.title),
                SharedString::from(copy::dependency_usage_more(group.hidden)),
                action_press(on_action, DependencyAction::ShowAllUsages),
            )
        }))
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
                    copy::DEPENDENCY_FIX_APPLY.as_str(),
                    action_press_if(!busy, on_action, DependencyAction::ConfirmBump),
                ))
                .child(button(
                    ButtonKind::Ghost,
                    dependencies_part_id(DEPENDENCIES_PART_FIX, "cancel"),
                    copy::CANCEL.as_str(),
                    action_press_if(!busy, on_action, DependencyAction::DismissBump),
                )),
        )
}

fn fix_body(fix: &FixView, on_action: &ActionHandler<DependencyAction>) -> Vec<AnyElement> {
    let plan = |part: &'static str, label: &'static str, action| {
        button(
            ButtonKind::Secondary,
            dependencies_part_id(DEPENDENCIES_PART_FIX, part),
            label,
            action_press_if(!fix.busy, on_action, action),
        )
        .into_any_element()
    };
    let mut choices = Vec::new();
    if fix.latest_offered {
        choices.push(plan("plan", copy::DEPENDENCY_FIX_PLAN.as_str(), DependencyAction::PlanBump));
    }
    if fix.wanted_offered {
        choices.push(plan(
            "plan-wanted",
            copy::DEPENDENCY_FIX_PLAN_WANTED.as_str(),
            DependencyAction::PlanWantedBump,
        ));
    }
    if !fix.versions.is_empty() {
        choices.push(plan(
            "choose",
            copy::DEPENDENCY_FIX_CHOOSE.as_str(),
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
                    action_press_if(!fix.busy, on_action, DependencyAction::PlanFixedBump(index)),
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
            copy::CANCEL.as_str(),
            action_press_if(!fix.busy, on_action, DependencyAction::DismissBump),
        ))
}

pub(super) fn dependency_help_section(
    help: &[String],
    fix: &FixView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    let lines = help.iter().map(|line| muted_text(SharedString::from(line.clone())));
    let choices = fix.offered.then(|| fix_body(fix, on_action));
    listed_section(
        copy::DEPENDENCY_HELPS_TITLE.as_str(),
        lines.map(IntoElement::into_any_element).chain(choices.into_iter().flatten()).collect(),
    )
}

pub(super) fn dependency_usage_section(
    usages: &UsagesView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    match usages {
        UsagesView::Absent => None,
        UsagesView::Loading => Some(section(
            copy::DEPENDENCY_USAGES_TITLE.as_str(),
            vec![skeleton_line(theme::INSIGHTS_STAT_SKELETON_WIDTH).into_any_element()],
            None,
        )),
        UsagesView::VersionUnclear => Some(section(
            copy::DEPENDENCY_USAGES_TITLE.as_str(),
            Vec::new(),
            Some(copy::DEPENDENCY_USAGES_VERSION_UNCLEAR.as_str()),
        )),
        UsagesView::Found { groups, total, truncated, skipped, not_declared } => Some(section(
            &copy::dependency_usages_heading(*total),
            groups
                .iter()
                .map(|group| usage_group(group, on_action))
                .chain(truncated.then(|| {
                    meta_text(copy::dependency_usages_truncated(MAX_USAGES)).into_any_element()
                }))
                .chain((*skipped > 0).then(|| {
                    meta_text(copy::dependency_usages_skipped(*skipped)).into_any_element()
                }))
                .collect(),
            Some(if *not_declared {
                copy::DEPENDENCY_USAGES_NOT_DECLARED.as_str()
            } else {
                copy::DEPENDENCY_USAGES_NONE.as_str()
            }),
        )),
    }
}

pub(super) fn dependency_declared_section(
    explore: &ExploreView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    let declared = explore.declared.iter().map(|(kind, label)| {
        text_action(
            dependencies_part_id(DEPENDENCIES_PART_LOCATION, label),
            SharedString::from(label.clone()),
            action_press(on_action, DependencyAction::OpenLocation(*kind)),
        )
        .into_any_element()
    });
    listed_section(copy::DEPENDENCY_DECLARED_TITLE.as_str(), declared.collect())
}

pub(super) fn dependency_brings_section(
    explore: &ExploreView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    let root = explore.tree.first()?;
    let truncated = explore
        .tree_truncated
        .then(|| meta_text(copy::DEPENDENCY_TREE_TRUNCATED).into_any_element());
    let tree = explore.tree.iter().enumerate().skip(1).map(|(position, row)| {
        let mut row = row.clone();
        row.depth -= 1;
        tree_row(position, &row, on_action)
    });
    (root.members > 0).then(|| {
        section(
            &copy::dependency_brings_heading(root.members),
            tree.chain(truncated).collect(),
            None,
        )
    })
}
