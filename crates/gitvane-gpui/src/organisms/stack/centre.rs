use gpui::prelude::*;
use gpui::{Div, div, px};
use gpui_component::scroll::Scrollable;

use super::common::{entry_section, kind_button, pill, stack_button};
use super::sections::{
    branch_section, candidate_section, lines_block, overview_section, preview_section, titled,
};
use super::table::branch_table;
use super::{StackHandler, StackTree};
use crate::atoms::{
    ButtonKind, IconName, action_click, compact_tab, meta_text, muted_text, press, pressable,
    scroll_column, secondary_button, text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_APPLY_ID, STACK_CENTRE_COLUMN_ID, STACK_CENTRE_SELECTOR, STACK_CHECK_UPSTREAM_ID,
    STACK_DISCARD_ID, STACK_EMPTY_SELECTOR, STACK_IMPORT_ID, STACK_MERGE_MATCHED_SELECTOR,
    STACK_MERGE_UNMATCHED_SELECTOR, STACK_NO_SELECTION_SELECTOR, STACK_PLAN_ENTRY_ID,
    STACK_PREVIEW_ID, STACK_PREVIEW_SUBMISSION_ID, STACK_PROVENANCE_SELECTOR, STACK_RENAME_ID,
    STACK_SUBMISSION_ACTIONS_SELECTOR, STACK_SUBMISSION_GRID_SELECTOR,
    STACK_SUBMISSION_PROJECTION_SELECTOR, STACK_SUBMIT_ID, STACK_SUBTITLE_SELECTOR,
    STACK_TITLE_SELECTOR, STACK_UPDATED_SELECTOR, stack_attention_action_id, stack_attention_id,
    stack_import_review_action_id, stack_import_review_id, stack_mode_id, stack_rejected_action_id,
    stack_rejected_id,
};
use crate::model::{StackAction, StackEmpty, StackMode, StackModeTab, StackSections, StackTitle};
use crate::molecules::{centred_empty_state, stack_grid};
use crate::theme;
use gpui_base::v_flex;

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
            press(action_click(on_action, StackAction::SetMode(tab.mode))),
        ))
    }))
}

fn toolbar(title: &StackTitle, sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_TITLE_SELECTOR.to_owned())
        .flex()
        .flex_wrap()
        .items_start()
        .justify_between()
        .gap_3()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .line_clamp(theme::STACK_TITLE_MAX_LINES)
                                .child(title.name.clone()),
                        )
                        .child(text_action(
                            STACK_RENAME_ID,
                            copy::STACK_ACTION_RENAME,
                            press(action_click(on_action, StackAction::OpenRename)),
                        )),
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
                        .child(
                            div()
                                .debug_selector(|| STACK_SUBTITLE_SELECTOR.to_owned())
                                .child(muted_text(title.subtitle.clone())),
                        )
                        .child(
                            div()
                                .debug_selector(|| STACK_UPDATED_SELECTOR.to_owned())
                                .child(meta_text(title.updated.clone())),
                        ),
                )
                .child(mode_tabs(&title.modes, on_action)),
        )
        .child(restack_actions(sections, on_action))
}

fn empty_hero(empty: &StackEmpty, on_action: &StackHandler) -> Div {
    centred_empty_state(IconName::Layers, empty.title, empty.detail, STACK_EMPTY_SELECTOR)
        .flex_1()
        .child(
            div()
                .max_w(px(theme::STACK_EMPTY_HERO_TEXT_MAX_PX))
                .text_center()
                .child(muted_text(copy::STACK_EMPTY_EXPLAINER)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kind_button(
                    ButtonKind::Primary,
                    STACK_PLAN_ENTRY_ID,
                    copy::STACK_ACTION_PLAN,
                    press(action_click(on_action, StackAction::OpenPlan)),
                ))
                .children(empty.can_import.then(|| {
                    stack_button(
                        STACK_IMPORT_ID,
                        copy::STACK_ACTION_IMPORT,
                        press(action_click(on_action, StackAction::OpenImport)),
                    )
                })),
        )
        .child(meta_text(copy::stack_empty_import_sources()))
}

fn restack_actions(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(sections.can_preview.then_some(PREVIEW_ACTIONS).into_iter().flatten().map(
            |(id, label, action)| stack_button(id, label, press(action_click(on_action, action))),
        ))
        .children(sections.can_submit.then(|| {
            kind_button(
                ButtonKind::Primary,
                STACK_SUBMIT_ID,
                copy::STACK_ACTION_SUBMIT,
                press(action_click(on_action, StackAction::Submit)),
            )
        }))
        .children(sections.can_apply.then(|| {
            kind_button(
                ButtonKind::Primary,
                STACK_APPLY_ID,
                copy::STACK_ACTION_APPLY,
                press(action_click(on_action, StackAction::Apply)),
            )
        }))
        .children((sections.can_apply || sections.can_submit).then(|| {
            secondary_button(
                STACK_DISCARD_ID,
                copy::STACK_ACTION_DISCARD,
                action_click(on_action, StackAction::DiscardPreview),
            )
        }))
}

pub fn centre_column(
    sections: &StackSections,
    tree: &StackTree,
    on_action: &StackHandler,
) -> Scrollable<Div> {
    let table = matches!(sections.mode, StackMode::Native);
    let lanes = matches!(sections.mode, StackMode::Tree);
    let overview = matches!(sections.mode, StackMode::Overview);
    scroll_column(STACK_CENTRE_COLUMN_ID)
        .debug_selector(|| STACK_CENTRE_SELECTOR.to_owned())
        .gap_2()
        .min_w_0()
        .children(sections.stacks.is_empty().then(|| empty_hero(&sections.empty, on_action)))
        .children((!sections.stacks.is_empty() && sections.title.is_none()).then(|| {
            centred_empty_state(
                IconName::Layers,
                copy::STACK_NO_SELECTION_TITLE,
                copy::STACK_NO_SELECTION_DETAIL,
                STACK_NO_SELECTION_SELECTOR,
            )
            .flex_1()
        }))
        .children(sections.title.as_ref().map(|title| toolbar(title, sections, on_action)))
        .children(
            table
                .then(|| branch_table(&sections.table, sections.trunk.as_ref(), tree, on_action))
                .flatten(),
        )
        .children(lanes.then(|| branch_section(&sections.branches, on_action)).flatten())
        .children(overview.then(|| overview_section(&sections.overview)).flatten())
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
        .children(titled(
            copy::STACK_UPSTREAM_REVIEW_TITLE,
            stack_grid(STACK_MERGE_MATCHED_SELECTOR, &sections.upstream_matched),
        ))
        .children(stack_grid(STACK_MERGE_UNMATCHED_SELECTOR, &sections.upstream_unmatched))
        .children(entry_section(
            copy::STACK_ATTENTION_TITLE,
            &sections.attention,
            stack_attention_id,
            stack_attention_action_id,
            on_action,
        ))
        .children(candidate_section(
            &sections.candidates,
            sections.candidate_overflow.as_deref(),
            on_action,
        ))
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
