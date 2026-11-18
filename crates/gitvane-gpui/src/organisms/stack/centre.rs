use gpui::prelude::*;
use gpui::{Div, Stateful, div, px};

use super::StackHandler;
use super::banner::{import_banner, upstream_banner};
use super::common::{entry_section, kind_button, pill, scroll_column, stack_button};
use super::sections::{branch_section, candidate_section, lines_block, preview_section, titled};
use super::table::branch_table;
use crate::atoms::{
    ButtonKind, IconButtonKind, IconName, SurfaceVariant, action_click, button, compact_tab,
    icon_button, meta_text, muted_text, pressable, surface,
};
use crate::copy;
use crate::element_ids::{
    STACK_APPLY_ID, STACK_CENTRE_COLUMN_ID, STACK_CENTRE_SELECTOR, STACK_CHECK_UPSTREAM_ID,
    STACK_CREATE_ID, STACK_DISCARD_ID, STACK_EMPTY_SELECTOR, STACK_IMPORT_ID, STACK_MORE_ID,
    STACK_NO_SELECTION_SELECTOR, STACK_PREVIEW_ID, STACK_PREVIEW_SUBMISSION_ID,
    STACK_PROVENANCE_SELECTOR, STACK_SUBMISSION_ACTIONS_SELECTOR, STACK_SUBMISSION_GRID_SELECTOR,
    STACK_SUBMISSION_PROJECTION_SELECTOR, STACK_SUBMIT_ID, STACK_SUBTITLE_SELECTOR,
    STACK_SUMMARY_SELECTOR, STACK_TITLE_SELECTOR, STACK_UPDATED_SELECTOR,
    stack_import_review_action_id, stack_import_review_id, stack_mode_id, stack_rejected_action_id,
    stack_rejected_id,
};
use crate::model::{StackAction, StackEmpty, StackMode, StackModeTab, StackSections, StackTitle};
use crate::molecules::{centred_empty_state, stack_grid};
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
}

fn status_strip(title: &StackTitle, sections: &StackSections, on_action: &StackHandler) -> Div {
    surface(SurfaceVariant::Standard)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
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
        )
        .child(div().flex_1())
        .child(restack_actions(sections, on_action))
        .children(sections.recovery.is_some().then(|| {
            icon_button(
                STACK_MORE_ID,
                IconName::Ellipsis,
                copy::STACK_MORE_ACTIONS,
                IconButtonKind::Toggle { pressed: sections.show_recoveries },
                action_click(on_action, StackAction::ToggleRecoveries),
            )
        }))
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
                    primary_kind(empty.can_import),
                    STACK_CREATE_ID,
                    copy::STACK_ACTION_CREATE,
                    true,
                    action_click(on_action, StackAction::OpenCreate),
                ))
                .children(empty.can_import.then(|| {
                    stack_button(
                        STACK_IMPORT_ID,
                        copy::STACK_ACTION_IMPORT,
                        true,
                        action_click(on_action, StackAction::OpenImport),
                    )
                })),
        )
        .child(meta_text(copy::stack_empty_import_sources()))
}

fn primary_kind(primary: bool) -> ButtonKind {
    if primary { ButtonKind::Primary } else { ButtonKind::Secondary }
}

fn restack_actions(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(sections.can_preview.then_some(PREVIEW_ACTIONS).into_iter().flatten().map(
            |(id, label, action)| {
                let primary = matches!(action, StackAction::Preview)
                    && sections.restack_needed
                    && !sections.can_apply
                    && !sections.can_submit;
                kind_button(primary_kind(primary), id, label, true, action_click(on_action, action))
            },
        ))
        .children(sections.can_submit.then(|| {
            kind_button(
                ButtonKind::Primary,
                STACK_SUBMIT_ID,
                copy::STACK_ACTION_SUBMIT,
                true,
                action_click(on_action, StackAction::Submit),
            )
        }))
        .children(sections.can_apply.then(|| {
            kind_button(
                ButtonKind::Primary,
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
        .children(sections.title.as_ref().map(|title| title_block(title, on_action)))
        .children(sections.title.as_ref().map(|title| status_strip(title, sections, on_action)))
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
