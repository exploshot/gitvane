use gpui::prelude::*;
use gpui::{Div, Stateful, div};

use super::StackHandler;
use super::banner::{import_banner, upstream_banner};
use super::common::{entry_section, pill, scroll_column, stack_button};
use super::sections::{branch_section, candidate_section, lines_block, preview_section, titled};
use super::table::branch_table;
use crate::atoms::{ButtonKind, action_click, button, compact_tab, muted_text, pressable};
use crate::copy;
use crate::element_ids::{
    STACK_APPLY_ID, STACK_CENTRE_COLUMN_ID, STACK_CENTRE_SELECTOR, STACK_CHECK_UPSTREAM_ID,
    STACK_DISCARD_ID, STACK_PREVIEW_ID, STACK_PREVIEW_SUBMISSION_ID, STACK_PROVENANCE_SELECTOR,
    STACK_SUBMISSION_ACTIONS_SELECTOR, STACK_SUBMISSION_GRID_SELECTOR,
    STACK_SUBMISSION_PROJECTION_SELECTOR, STACK_SUBMIT_ID, STACK_SUBTITLE_SELECTOR,
    STACK_SUMMARY_SELECTOR, STACK_TITLE_SELECTOR, STACK_UPDATED_SELECTOR,
    stack_import_review_action_id, stack_import_review_id, stack_mode_id, stack_rejected_action_id,
    stack_rejected_id,
};
use crate::model::{StackAction, StackMode, StackModeTab, StackSections, StackTitle};
use crate::molecules::stack_grid;
use crate::theme;

const PREVIEW_ACTIONS: [(&str, &str, StackAction); 3] = [
    (STACK_PREVIEW_ID, copy::STACK_ACTION_PREVIEW, StackAction::Preview),
    (
        STACK_PREVIEW_SUBMISSION_ID,
        copy::STACK_ACTION_PREVIEW_SUBMISSION,
        StackAction::PreviewSubmission,
    ),
    (STACK_CHECK_UPSTREAM_ID, copy::STACK_ACTION_CHECK_UPSTREAM, StackAction::CheckUpstream),
];

fn mode_tabs(tabs: &[StackModeTab], on_action: &StackHandler) -> Div {
    div().flex().items_center().gap_1().children(tabs.iter().enumerate().map(|(index, tab)| {
        let id = stack_mode_id(index);
        div().debug_selector(move || id.clone()).child(pressable(
            compact_tab(div().child(tab.mode.label()), tab.selected),
            stack_mode_id(index),
            true,
            action_click(on_action, StackAction::SetMode(tab.mode)),
        ))
    }))
}

fn title_block(title: &StackTitle, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_TITLE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .min_w_0()
                .text_lg()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .line_clamp(theme::STACK_TITLE_MAX_LINES)
                .child(title.name.clone()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| STACK_PROVENANCE_SELECTOR.to_owned())
                        .child(pill(&title.provenance)),
                )
                .child(pill(&title.shape))
                .child(mode_tabs(&title.modes, on_action)),
        )
        .child(
            div()
                .debug_selector(|| STACK_SUBTITLE_SELECTOR.to_owned())
                .child(muted_text(title.subtitle.clone())),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| STACK_SUMMARY_SELECTOR.to_owned())
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(title.summary.iter().map(pill)),
                )
                .child(
                    div()
                        .debug_selector(|| STACK_UPDATED_SELECTOR.to_owned())
                        .child(muted_text(title.updated.clone())),
                ),
        )
}

fn restack_actions(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(sections.can_preview.then_some(PREVIEW_ACTIONS).into_iter().flatten().map(
            |(id, label, action)| stack_button(id, label, true, action_click(on_action, action)),
        ))
        .children(sections.can_submit.then(|| {
            stack_button(
                STACK_SUBMIT_ID,
                copy::STACK_ACTION_SUBMIT,
                true,
                action_click(on_action, StackAction::Submit),
            )
        }))
        .children(sections.can_apply.then(|| {
            stack_button(
                STACK_APPLY_ID,
                copy::STACK_ACTION_APPLY,
                true,
                action_click(on_action, StackAction::Apply),
            )
        }))
        .children((sections.can_apply || sections.can_submit).then(|| {
            button(
                ButtonKind::Secondary,
                STACK_DISCARD_ID,
                copy::STACK_ACTION_DISCARD,
                true,
                action_click(on_action, StackAction::DiscardPreview),
            )
        }))
}

pub fn centre_column(sections: &StackSections, on_action: &StackHandler) -> Stateful<Div> {
    let table = !matches!(sections.mode, StackMode::Tree);
    let lanes = !matches!(sections.mode, StackMode::Native);
    scroll_column(STACK_CENTRE_COLUMN_ID, STACK_CENTRE_SELECTOR)
        .flex_1()
        .min_w_0()
        .children(import_banner(&sections.imports, on_action))
        .children(sections.stacks.is_empty().then(|| muted_text(sections.empty.title)))
        .children(sections.title.as_ref().map(|title| title_block(title, on_action)))
        .children(sections.title.as_ref().map(|_| restack_actions(sections, on_action)))
        .children(sections.upstream.as_ref().map(|notice| upstream_banner(notice, on_action)))
        .children(
            table
                .then(|| branch_table(&sections.table, sections.trunk.as_ref(), on_action))
                .flatten(),
        )
        .children(lanes.then(|| branch_section(&sections.branches, on_action)).flatten())
        .children(preview_section(sections))
        .children(titled(
            copy::STACK_SUBMISSION_TITLE,
            stack_grid(STACK_SUBMISSION_GRID_SELECTOR, &sections.submission),
        ))
        .children(titled(
            copy::STACK_PROJECTION_TITLE,
            lines_block(STACK_SUBMISSION_PROJECTION_SELECTOR, &sections.submission_projection),
        ))
        .children(titled(
            copy::STACK_PROVIDER_ACTIONS_TITLE,
            lines_block(STACK_SUBMISSION_ACTIONS_SELECTOR, &sections.submission_actions),
        ))
        .children(candidate_section(&sections.candidates, on_action))
        .children(entry_section(
            copy::STACK_IMPORT_REVIEW,
            &sections.import_review,
            stack_import_review_id,
            stack_import_review_action_id,
            on_action,
        ))
        .children(entry_section(
            copy::STACK_REJECTED,
            &sections.rejected,
            stack_rejected_id,
            stack_rejected_action_id,
            on_action,
        ))
}
