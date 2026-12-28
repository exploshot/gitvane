use crate::molecules::content_layout as layout;

use gpui::prelude::*;
use gpui::{Div, FontWeight, div, px, rgb};

use super::common::pull_request_trigger;
use super::{StackCards, StackHandler, StackMarks};
use crate::atoms::{
    BadgeTone, ButtonKind, IconName, IconSize, action_click, action_press, badge, button,
    icon_sized, lane_canvas, lane_tail, meta_text, muted_text, press, pressable, section_title,
    soft_badge, text_action,
};
use crate::copy;
use crate::element_ids::{
    CANDIDATE_TITLE_ISSUES_ID, STACK_CANDIDATE_OVERFLOW_ID, STACK_NEXT_STEPS_SELECTOR,
    STACK_PREVIEW_COLLAPSES_SELECTOR, STACK_PREVIEW_GRAPH_SELECTOR, STACK_PREVIEW_GRID_SELECTOR,
    STACK_PREVIEW_SUMMARY_SELECTOR, stack_branch_action_id, stack_branch_id, stack_branch_row_id,
    stack_candidate_action_id, stack_candidate_chip_id, stack_candidate_id,
    stack_candidate_number_id, stack_chip_id, stack_commit_action_id, stack_commit_id,
    stack_overview_open_id,
};
use crate::model::{
    StackAction, StackBranchRow, StackCandidateRow, StackOverviewGroup, StackPreviewGraph,
    StackSections, StackTrunkRow,
};
use crate::molecules::{
    agent_slot, identified_branch_chip, linked_title, section_caption, stack_grid,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;
use std::rc::Rc;

fn candidate_chain(index: usize, branches: &[(String, usize)]) -> Div {
    let color = theme::palette().text_muted;
    layout::inline(layout::COMPACT).flex_wrap().children(branches.iter().enumerate().map(
        |(position, branch)| {
            let separator =
                (position > 0).then(|| icon_sized(IconName::ChevronRight, IconSize::Tiny, color));
            layout::inline(layout::COMPACT).flex_none().children(separator).child(
                identified_branch_chip(stack_candidate_chip_id(index, position), branch.clone()),
            )
        },
    ))
}

fn candidate_card(
    index: usize,
    row: &StackCandidateRow,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Div {
    let palette = theme::palette();
    let row_id = stack_candidate_id(index);
    v_flex()
        .track_focus(&cards.row_focus(&row_id))
        .focus_visible(|style| style.shadow(vec![theme::focus_ring_shadow()]))
        .debug_selector({
            let id = row_id.clone();
            move || id
        })
        .gap(px(theme::SPACE_8_PX))
        .p(px(theme::SPACE_12_PX))
        .rounded(px(theme::RADIUS_LG_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_raised))
        .type_primary()
        .children(row.title.clone().map(|title| {
            div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(linked_title(
                (CANDIDATE_TITLE_ISSUES_ID, index),
                title,
                &[],
                Some(&cards.links),
            ))
        }))
        .child(candidate_chain(index, &row.branches))
        .child(
            layout::inline(px(theme::SPACE_8_PX))
                .flex_wrap()
                .children(row.author.clone().map(muted_text))
                .children(row.numbers.iter().map(|entry| {
                    match &entry.linked {
                        Some(linked) => pull_request_trigger(linked, &row_id, cards, on_action)
                            .into_any_element(),
                        None => match entry.show {
                            Some(action) => text_action(
                                stack_candidate_number_id(index, entry.number),
                                copy::pr_number(entry.number),
                                action_press(on_action, action),
                            )
                            .into_any_element(),
                            None => soft_badge(copy::pr_number(entry.number), BadgeTone::Neutral)
                                .into_any_element(),
                        },
                    }
                }))
                .children((!row.detail.is_empty()).then(|| muted_text(row.detail.clone()))),
        )
        .child(layout::wrap(px(theme::SPACE_8_PX)).children(row.actions.iter().enumerate().map(
            |(position, (action, label))| {
                let kind = match position {
                    0 => ButtonKind::Primary,
                    _ => ButtonKind::Secondary,
                };
                button(
                    kind,
                    stack_candidate_action_id(index, label),
                    *label,
                    action_press(on_action, *action),
                )
            },
        )))
}

pub fn candidate_section(
    rows: &[StackCandidateRow],
    total: usize,
    overflow: Option<&str>,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(
        layout::column(layout::NORMAL)
            .child(section_caption(copy::STACK_CANDIDATES, Some(total)))
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| candidate_card(index, row, cards, on_action)),
            )
            .children(overflow.map(|label| {
                text_action(
                    STACK_CANDIDATE_OVERFLOW_ID,
                    label.to_owned(),
                    action_press(on_action, StackAction::ToggleCandidateOverflow),
                )
            })),
    )
}

pub fn branch_section(
    rows: &[StackBranchRow],
    trunk: Option<&StackTrunkRow>,
    marks: &StackMarks<'_>,
    on_action: &StackHandler,
) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(
        layout::column(layout::COMPACT).child(
            v_flex()
                .children(rows.iter().enumerate().map(|(index, row)| {
                    v_flex()
                        .relative()
                        .pb(layout::COMPACT)
                        .child(lane_tail(row.rail.clone()))
                        .child(pressable(
                            gpui_base::h_flex()
                                .when(row.focused, |element| {
                                    element.bg(theme::palette().accent_bg.rgba())
                                })
                                .child(lane_canvas(
                                    row.rail.clone(),
                                    theme::GRAPH_RAIL_WIDTH_PX,
                                    index,
                                    None,
                                ))
                                .child(
                                    layout::inline(layout::LOOSE)
                                        .debug_selector({
                                            let id = stack_branch_id(index);
                                            move || id
                                        })
                                        .flex_1()
                                        .min_w_0()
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
                                            layout::flexible()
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
                            action_press(on_action, row.select),
                        ))
                        .child(
                            layout::inline(layout::COMPACT)
                                .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                                .children(row.chips.iter().enumerate().map(|(position, chip)| {
                                    let id = stack_chip_id(index, position);
                                    div()
                                        .debug_selector(move || id)
                                        .child(badge(chip.label.clone(), chip.tone))
                                })),
                        )
                        .children(row.commits.iter().enumerate().map(|(position, commit)| {
                            layout::inline(layout::NORMAL)
                                .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                                .children(marks.marks.slot(&commit.oid).map(|mark| {
                                    agent_slot(&commit.oid, mark, Rc::clone(&marks.open_run))
                                }))
                                .child(muted_text(commit.short_oid.clone()))
                                .child(layout::flexible().truncate().child(commit.subject.clone()))
                                .child(text_action(
                                    stack_commit_action_id(index, position),
                                    copy::STACK_ACTION_HISTORY,
                                    action_press(on_action, commit.action),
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
                }))
                .children(trunk.map(|trunk| {
                    gpui_base::h_flex()
                        .gap_2()
                        .child(lane_canvas(
                            trunk.rail.clone(),
                            theme::GRAPH_RAIL_WIDTH_PX,
                            rows.len(),
                            None,
                        ))
                        .child(meta_text(copy::STACK_BUILT_ON))
                        .child(meta_text(trunk.branch.clone()))
                })),
        ),
    )
}

pub fn overview_section(groups: &[StackOverviewGroup], on_action: &StackHandler) -> Option<Div> {
    if groups.is_empty() {
        return None;
    }
    Some(layout::column(layout::LOOSE).children(groups.iter().enumerate().map(|(index, group)| {
        layout::column(layout::COMPACT).child(section_title(group.title)).child(
            layout::wrap(layout::COMPACT).children(group.chips.iter().enumerate().map(
                |(position, (chip, action))| {
                    let shown = badge(chip.label.clone(), chip.tone);
                    match action {
                        Some(action) => pressable(
                            shown,
                            stack_overview_open_id(index, position),
                            action_press(on_action, *action),
                        )
                        .into_any_element(),
                        None => shown.into_any_element(),
                    }
                },
            )),
        )
    })))
}

pub fn lines_block(selector: &'static str, lines: &[String]) -> Option<Div> {
    (!lines.is_empty()).then(|| {
        v_flex()
            .debug_selector(move || selector.to_owned())
            .children(lines.iter().map(|line| muted_text(line.clone())))
    })
}
fn graph_block(graphs: &[StackPreviewGraph]) -> Option<Div> {
    (!graphs.is_empty()).then(|| {
        layout::column(layout::COMPACT)
            .debug_selector(|| STACK_PREVIEW_GRAPH_SELECTOR.to_owned())
            .child(section_title(copy::STACK_GRAPH_TITLE))
            .children(graphs.iter().map(|graph| {
                layout::column(layout::COMPACT).child(muted_text(graph.heading)).children(
                    graph.rows.iter().map(|row| {
                        div()
                            .flex()
                            .pl(px(row.depth as f32 * theme::STACK_GRAPH_INDENT_PX))
                            .child(badge(row.label.clone(), row.tone))
                    }),
                )
            }))
            .child(muted_text(copy::STACK_GRAPH_UNRESOLVED_LEGEND))
            .child(muted_text(copy::STACK_GRAPH_JOIN_LEGEND))
    })
}

pub fn titled(title: &'static str, body: Option<Div>) -> Option<Div> {
    body.map(|grid| layout::column(layout::COMPACT).child(section_title(title)).child(grid))
}

pub fn preview_section(sections: &StackSections) -> Option<Div> {
    let grid = stack_grid(STACK_PREVIEW_GRID_SELECTOR, &sections.preview)?;
    let steps = v_flex()
        .debug_selector(|| STACK_NEXT_STEPS_SELECTOR.to_owned())
        .child(section_title(copy::STACK_NEXT_STEPS_TITLE))
        .children(match sections.next_steps.is_empty() {
            true => vec![muted_text(copy::STACK_NEXT_STEPS_NONE)],
            false => sections.next_steps.iter().map(|step| muted_text(step.clone())).collect(),
        });
    Some(
        layout::column(layout::COMPACT)
            .child(section_title(copy::STACK_PREVIEW_TITLE))
            .child(
                layout::row(layout::COMPACT)
                    .debug_selector(|| STACK_PREVIEW_SUMMARY_SELECTOR.to_owned())
                    .flex_wrap()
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
