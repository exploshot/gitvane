use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, div, px};

use super::StackHandler;
use crate::atoms::{
    IconName, IconSize, action_click, badge, icon_sized, lane_canvas, muted_text, press, pressable,
    section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_NEXT_STEPS_SELECTOR, STACK_PREVIEW_COLLAPSES_SELECTOR, STACK_PREVIEW_GRAPH_SELECTOR,
    STACK_PREVIEW_GRID_SELECTOR, STACK_PREVIEW_SUMMARY_SELECTOR, stack_branch_action_id,
    stack_branch_id, stack_branch_row_id, stack_candidate_action_id, stack_candidate_chip_id,
    stack_candidate_id, stack_chip_id, stack_commit_action_id, stack_commit_id,
};
use crate::model::{
    StackBranchRow, StackCandidateRow, StackOverviewGroup, StackPreviewGraph, StackSections,
};
use crate::molecules::{action_row_with_label, identified_branch_chip, stack_grid};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn candidate_chain(index: usize, branches: &[String]) -> AnyElement {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap_1()
        .children(branches.iter().enumerate().flat_map(|(position, branch)| {
            let separator = (position > 0).then(|| {
                icon_sized(IconName::ChevronRight, IconSize::Tiny, theme::palette().text_muted)
                    .into_any_element()
            });
            separator.into_iter().chain(std::iter::once(
                identified_branch_chip(stack_candidate_chip_id(index, position), branch.clone())
                    .into_any_element(),
            ))
        }))
        .into_any_element()
}

pub fn candidate_section(rows: &[StackCandidateRow], on_action: &StackHandler) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(v_flex().gap_1().child(section_title(copy::STACK_CANDIDATES)).children(
        rows.iter().enumerate().map(|(index, row)| {
            action_row_with_label(
                stack_candidate_id(index),
                candidate_chain(index, &row.branches),
                &row.detail,
                &row.actions,
                |label| stack_candidate_action_id(index, label),
                on_action,
                false,
            )
        }),
    ))
}

pub fn branch_section(rows: &[StackBranchRow], on_action: &StackHandler) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(v_flex().gap_1().child(section_title(copy::STACK_BUILT_ON)).children(
        rows.iter().enumerate().map(|(index, row)| {
            v_flex()
                .child(pressable(
                    div()
                        .flex()
                        .items_center()
                        .when(row.focused, |element| element.bg(theme::palette().accent_bg.rgba()))
                        .child(lane_canvas(
                            row.rail.clone(),
                            theme::GRAPH_RAIL_WIDTH_PX,
                            index,
                            None,
                        ))
                        .child(
                            div()
                                .debug_selector({
                                    let id = stack_branch_id(index);
                                    move || id
                                })
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_3()
                                .type_primary()
                                .child(
                                    div()
                                        .flex_none()
                                        .max_w(px(theme::STACK_TREE_NAME_MAX_PX))
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(row.label.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .children(row.detail.clone().map(muted_text)),
                                )
                                .children(row.actions.iter().map(|(action, label)| {
                                    let id = stack_branch_action_id(index, label);
                                    let click = action_click(on_action, *action);
                                    text_action(
                                        id,
                                        *label,
                                        press(move |event, window, cx| {
                                            cx.stop_propagation();
                                            click(event, window, cx)
                                        }),
                                    )
                                })),
                        ),
                    stack_branch_row_id(index),
                    press(action_click(on_action, row.select)),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                        .children(row.chips.iter().enumerate().map(|(position, chip)| {
                            let id = stack_chip_id(index, position);
                            div()
                                .debug_selector(move || id)
                                .child(badge(chip.label.clone(), chip.tone))
                        })),
                )
                .children(row.commits.iter().enumerate().map(|(position, commit)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                        .child(muted_text(commit.short_oid.clone()))
                        .child(div().flex_1().min_w_0().truncate().child(commit.subject.clone()))
                        .child(text_action(
                            stack_commit_action_id(index, position),
                            copy::STACK_ACTION_HISTORY,
                            press(action_click(on_action, commit.action)),
                        ))
                        .debug_selector({
                            let id = stack_commit_id(index, position);
                            move || id
                        })
                }))
                .children(row.more_commits.then(|| {
                    div()
                        .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                        .child(muted_text(copy::STACK_MORE_COMMITS))
                }))
        }),
    ))
}

pub fn overview_section(groups: &[StackOverviewGroup]) -> Option<Div> {
    if groups.is_empty() {
        return None;
    }
    Some(v_flex().gap_3().children(groups.iter().map(|group| {
        v_flex().gap_1().child(section_title(group.title)).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(group.chips.iter().map(|chip| badge(chip.label.clone(), chip.tone))),
        )
    })))
}

pub fn lines_block(selector: &'static str, lines: &[String]) -> Option<Div> {
    (!lines.is_empty()).then(|| {
        div()
            .debug_selector(move || selector.to_owned())
            .flex()
            .flex_col()
            .children(lines.iter().map(|line| muted_text(line.clone())))
    })
}
fn graph_block(graphs: &[StackPreviewGraph]) -> Option<Div> {
    (!graphs.is_empty()).then(|| {
        div()
            .debug_selector(|| STACK_PREVIEW_GRAPH_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(section_title(copy::STACK_GRAPH_TITLE))
            .children(graphs.iter().map(|graph| {
                v_flex().gap_1().child(muted_text(graph.heading)).children(graph.rows.iter().map(
                    |row| {
                        div()
                            .flex()
                            .pl(px(row.depth as f32 * theme::STACK_GRAPH_INDENT_PX))
                            .child(badge(row.label.clone(), row.tone))
                    },
                ))
            }))
            .child(muted_text(copy::STACK_GRAPH_UNRESOLVED_LEGEND))
            .child(muted_text(copy::STACK_GRAPH_JOIN_LEGEND))
    })
}

pub fn titled(title: &'static str, body: Option<Div>) -> Option<Div> {
    body.map(|grid| v_flex().gap_1().child(section_title(title)).child(grid))
}

pub fn preview_section(sections: &StackSections) -> Option<Div> {
    let grid = stack_grid(STACK_PREVIEW_GRID_SELECTOR, &sections.preview)?;
    let steps = div()
        .debug_selector(|| STACK_NEXT_STEPS_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .child(section_title(copy::STACK_NEXT_STEPS_TITLE))
        .children(match sections.next_steps.is_empty() {
            true => vec![muted_text(copy::STACK_NEXT_STEPS_NONE)],
            false => sections.next_steps.iter().map(|step| muted_text(step.clone())).collect(),
        });
    Some(
        v_flex()
            .gap_1()
            .child(section_title(copy::STACK_PREVIEW_TITLE))
            .child(
                div()
                    .debug_selector(|| STACK_PREVIEW_SUMMARY_SELECTOR.to_owned())
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(
                        sections
                            .preview_summary
                            .iter()
                            .map(|chip| badge(chip.label.clone(), chip.tone)),
                    ),
            )
            .children(graph_block(&sections.preview_graphs))
            .child(grid)
            .children(lines_block(STACK_PREVIEW_COLLAPSES_SELECTOR, &sections.preview_collapses))
            .child(steps),
    )
}
