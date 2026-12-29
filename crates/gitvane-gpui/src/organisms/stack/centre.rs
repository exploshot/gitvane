use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px};

use super::common::{entry_section, kind_button, pill, stack_button};
use super::sections::{branch_section, candidate_section, lines_block, overview_section, titled};
use super::table::branch_table;
use super::{StackCards, StackHandler, StackMarks, StackTree};
use crate::atoms::{
    ButtonKind, IconName, action_click, action_press, clamped_text, meta_text, muted_text,
    scroll_column, toggle,
};
use crate::copy;
use crate::element_ids::{
    STACK_ALERT_PREVIEW_ID, STACK_ALERT_SELECTOR, STACK_APPLY_ID, STACK_CENTRE_COLUMN_ID,
    STACK_CENTRE_SELECTOR, STACK_CHECK_UPSTREAM_ID, STACK_CONTINUE_LAND_ID, STACK_DISCARD_ID,
    STACK_DRAFT_ID, STACK_EMPTY_SELECTOR, STACK_FORGET_LANDING_ID, STACK_IMPORT_ID, STACK_LAND_ID,
    STACK_MENU_ID, STACK_MERGE_MATCHED_SELECTOR, STACK_MERGE_UNMATCHED_SELECTOR, STACK_NAME_ID,
    STACK_NO_SELECTION_SELECTOR, STACK_PLAN_ENTRY_ID, STACK_PREVIEW_BAR_SELECTOR, STACK_PREVIEW_ID,
    STACK_PREVIEW_SUBMISSION_ID, STACK_PROVENANCE_SELECTOR, STACK_RENAME_ID, STACK_RESTACK_ID,
    STACK_STOP_LANDING_ID, STACK_SUBMISSION_ACTIONS_SELECTOR, STACK_SUBMISSION_GRID_SELECTOR,
    STACK_SUBMISSION_PROJECTION_SELECTOR, STACK_SUBMIT_ID, STACK_SUBTITLE_SELECTOR,
    STACK_TITLE_SELECTOR, STACK_UPDATED_SELECTOR, stack_attention_action_id, stack_attention_id,
    stack_import_review_action_id, stack_import_review_id, stack_mode_id, stack_rejected_action_id,
    stack_rejected_id,
};
use crate::model::{StackAction, StackEmpty, StackMode, StackSections, StackTitle};
use crate::molecules::{
    OverflowItem, OverflowMenu, centred_empty_state, choice_segments, overflow_menu, stack_grid,
};
use crate::theme::{self, Tint};
use gpui_base::v_flex;

fn toolbar(title: &StackTitle, sections: &StackSections, on_action: &StackHandler) -> Div {
    layout::row(layout::LOOSE)
        .debug_selector(|| STACK_TITLE_SELECTOR.to_owned())
        .flex_wrap()
        .items_start()
        .justify_between()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    layout::inline(layout::NORMAL)
                        .child(
                            clamped_text(
                                STACK_NAME_ID,
                                title.name.clone(),
                                theme::STACK_TITLE_MAX_LINES,
                            )
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD),
                        )
                        .children(stack_menu(sections, on_action)),
                )
                .child(
                    layout::inline(layout::NORMAL)
                        .flex_wrap()
                        .child(
                            div()
                                .debug_selector(|| STACK_PROVENANCE_SELECTOR.to_owned())
                                .child(pill(&title.provenance)),
                        )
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
                .child(choice_segments(
                    StackMode::ALL,
                    sections.mode,
                    |index| stack_mode_id(index).into(),
                    StackMode::label,
                    StackAction::SetMode,
                    on_action,
                )),
        )
        .child(restack_actions(sections, on_action))
}

fn stack_menu(sections: &StackSections, on_action: &StackHandler) -> Option<Div> {
    let item = |id: &'static str, label: &'static str, action: StackAction| OverflowItem {
        id: id.into(),
        label: label.into(),
        selected: None,
        on_click: Box::new(action_click(on_action, action)),
    };
    let dismiss = std::rc::Rc::clone(on_action);
    let open = sections.menu_open;
    overflow_menu(
        OverflowMenu {
            trigger_id: STACK_MENU_ID,
            tooltip: copy::STACK_MENU_TOOLTIP,
            items: vec![
                item(
                    STACK_CHECK_UPSTREAM_ID,
                    copy::STACK_ACTION_CHECK_UPSTREAM,
                    StackAction::CheckUpstream,
                ),
                item(STACK_RENAME_ID, copy::STACK_ACTION_RENAME, StackAction::OpenRename),
                item(STACK_PREVIEW_ID, copy::STACK_ACTION_PREVIEW, StackAction::Preview),
                item(STACK_LAND_ID, copy::STACK_ACTION_LAND, StackAction::PreviewLand),
            ]
            .into_iter()
            .filter(|entry| sections.can_preview || &*entry.id != STACK_PREVIEW_ID)
            .filter(|entry| sections.can_land || &*entry.id != STACK_LAND_ID)
            .collect(),
            open,
            focus: None,
        },
        Box::new(action_click(on_action, StackAction::ToggleMenu)),
        move |_, _, cx| {
            if open {
                dismiss(StackAction::ToggleMenu, cx);
            }
        },
    )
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
            layout::inline(layout::NORMAL)
                .child(kind_button(
                    ButtonKind::Primary,
                    STACK_PLAN_ENTRY_ID,
                    copy::STACK_ACTION_PLAN,
                    action_press(on_action, StackAction::OpenPlan),
                ))
                .children(empty.can_import.then(|| {
                    stack_button(
                        STACK_IMPORT_ID,
                        copy::STACK_ACTION_IMPORT,
                        action_press(on_action, StackAction::OpenImport),
                    )
                })),
        )
        .child(meta_text(copy::stack_empty_import_sources()))
}

fn restack_actions(sections: &StackSections, on_action: &StackHandler) -> Div {
    let previewing = sections.preview_bar.is_some();
    let restack = !previewing && !sections.can_submit && sections.out_of_sync > 0;
    let continues_landing =
        !previewing && !sections.can_submit && !restack && sections.can_continue_land;
    let primary: Option<(&'static str, SharedString, StackAction)> = if previewing {
        None
    } else if sections.can_submit {
        Some((STACK_SUBMIT_ID, copy::STACK_ACTION_SUBMIT.into(), StackAction::Submit))
    } else if restack {
        Some((
            STACK_RESTACK_ID,
            copy::stack_restack_layers(sections.out_of_sync).into(),
            StackAction::Preview,
        ))
    } else if sections.can_continue_land {
        Some((
            STACK_CONTINUE_LAND_ID,
            copy::STACK_ACTION_CONTINUE_LAND.into(),
            StackAction::ContinueLand,
        ))
    } else if sections.can_preview {
        Some((
            STACK_PREVIEW_SUBMISSION_ID,
            copy::STACK_ACTION_SUBMIT_STACK.into(),
            StackAction::PreviewSubmission,
        ))
    } else {
        None
    };
    layout::inline(layout::NORMAL)
        .flex_wrap()
        .children(primary.map(|(id, label, action)| {
            kind_button(ButtonKind::Primary, id, label, action_press(on_action, action))
        }))
        .children((restack || continues_landing).then(|| {
            stack_button(
                STACK_PREVIEW_SUBMISSION_ID,
                copy::STACK_ACTION_SUBMIT_MORE,
                action_press(on_action, StackAction::PreviewSubmission),
            )
        }))
        .children(sections.can_forget_landing.then(|| {
            stack_button(
                STACK_FORGET_LANDING_ID,
                copy::STACK_ACTION_FORGET_LANDING,
                action_press(on_action, StackAction::ForgetLanding),
            )
        }))
        .children(sections.can_stop_landing.then(|| {
            stack_button(
                STACK_STOP_LANDING_ID,
                copy::STACK_ACTION_STOP_LANDING,
                action_press(on_action, StackAction::StopLanding),
            )
        }))
        .children(sections.can_submit.then(|| {
            layout::inline(layout::COMPACT)
                .child(toggle(
                    STACK_DRAFT_ID,
                    sections.draft,
                    Some(Box::new(action_click(on_action, StackAction::ToggleDraft))),
                ))
                .child(muted_text(copy::NEW_PR_DRAFT))
        }))
        .children((!previewing && sections.can_submit).then(|| discard_button(on_action)))
}

fn discard_button(on_action: &StackHandler) -> Stateful<Div> {
    stack_button(
        STACK_DISCARD_ID,
        copy::STACK_ACTION_DISCARD,
        action_press(on_action, StackAction::DiscardPreview),
    )
}

fn notice_bar(selector: &'static str, tint: Tint, result: String, detail: String) -> Div {
    layout::inline(layout::NORMAL)
        .debug_selector(move || selector.to_owned())
        .px_2()
        .py_1()
        .rounded(px(theme::RADIUS_MD_PX))
        .bg(tint.rgba())
        .child(layout::flexible().child(result).child(muted_text(detail)))
}

fn restack_bar(sections: &StackSections, on_action: &StackHandler) -> Option<Div> {
    let palette = theme::palette();
    if let Some(bar) = &sections.preview_bar {
        let tint = match bar.conflicted {
            true => palette.failed_bg,
            false => palette.passed_bg,
        };
        let notice =
            notice_bar(STACK_PREVIEW_BAR_SELECTOR, tint, bar.result.clone(), bar.detail.clone());
        return Some(notice.child(discard_button(on_action)).child(kind_button(
            ButtonKind::Primary,
            STACK_APPLY_ID,
            copy::STACK_ACTION_APPLY,
            action_press(on_action, StackAction::Apply),
        )));
    }
    let shown = sections.out_of_sync > 0 && !sections.can_submit;
    shown.then(|| {
        notice_bar(
            STACK_ALERT_SELECTOR,
            palette.running_bg,
            copy::stack_restack_alert(sections.out_of_sync),
            copy::STACK_RESTACK_ALERT_DETAIL.to_owned(),
        )
        .child(stack_button(
            STACK_ALERT_PREVIEW_ID,
            copy::STACK_ACTION_PREVIEW,
            action_press(on_action, StackAction::Preview),
        ))
    })
}

pub fn centre_column(
    sections: &StackSections,
    tree: &StackTree,
    cards: &StackCards<'_>,
    marks: &StackMarks<'_>,
    on_action: &StackHandler,
) -> Div {
    let table = matches!(sections.mode, StackMode::Native);
    let lanes = matches!(sections.mode, StackMode::Tree);
    let overview = matches!(sections.mode, StackMode::Overview);
    let body = scroll_column(STACK_CENTRE_COLUMN_ID)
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
        .children(restack_bar(sections, on_action))
        .children(
            table
                .then(|| {
                    branch_table(&sections.table, sections.trunk.as_ref(), tree, cards, on_action)
                })
                .flatten(),
        )
        .children(
            lanes
                .then(|| {
                    branch_section(
                        &sections.branches,
                        sections.branch_trunk.as_ref(),
                        marks,
                        on_action,
                    )
                })
                .flatten(),
        )
        .children(overview.then(|| overview_section(&sections.overview, on_action)).flatten())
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
            sections.candidate_total,
            sections.candidate_overflow.as_deref(),
            cards,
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
        ));
    layout::column(layout::NORMAL)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .children(sections.title.as_ref().map(|title| toolbar(title, sections, on_action)))
        .child(body)
}
