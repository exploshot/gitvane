use gpui::prelude::*;
use gpui::{Div, Stateful, div};
use workspace_runtime::branch_review::{BranchReviewSnapshot, BranchReviewThread, ReviewVerdict};

use crate::atoms::{
    ActionHandler, action_click, edit_action, muted_text, press, secondary_button, section_title,
    text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    BRANCH_REVIEW_APPROVE_ID, BRANCH_REVIEW_CLOSE_ID, BRANCH_REVIEW_COMMENT_ID,
    BRANCH_REVIEW_LOAD_ID, BRANCH_REVIEW_OPEN_THREAD_ID, BRANCH_REVIEW_PANEL_SELECTOR,
    BRANCH_REVIEW_REPLY_ID, BRANCH_REVIEW_REQUEST_CHANGES_ID, branch_review_comment_body_id,
    branch_review_field_id, branch_review_resolve_id, branch_review_select_id,
};
use crate::model::{BranchReviewAction, BranchReviewField, BranchReviewModel};
use crate::molecules::{labeled_input, muted_row, panel_frame, plain_comment_body};
use gpui_base::v_flex;

pub type BranchReviewHandler = ActionHandler<BranchReviewAction>;

fn field(
    model: &BranchReviewModel,
    field: BranchReviewField,
    label: &'static str,
    placeholder: &'static str,
    on_action: &BranchReviewHandler,
) -> Div {
    labeled_input(
        label,
        text_input(
            branch_review_field_id(field.slug()),
            model.text(field),
            placeholder,
            edit_action(on_action, move |text| BranchReviewAction::Edit(field, text)),
        ),
    )
}

fn thread_row(thread: &BranchReviewThread, selected: bool, on_action: &BranchReviewHandler) -> Div {
    let (toggle_label, resolved_after) = if thread.resolved {
        (copy::BRANCH_REVIEW_REOPEN, false)
    } else {
        (copy::BRANCH_REVIEW_RESOLVE, true)
    };
    let title = if selected {
        section_title(thread.anchor.clone())
    } else {
        div().child(text_action(
            branch_review_select_id(&thread.id),
            thread.anchor.clone(),
            press(action_click(on_action, BranchReviewAction::Select(thread.id.clone()))),
        ))
    };
    v_flex()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(title)
                .children(thread.resolved.then(|| muted_text(copy::BRANCH_REVIEW_RESOLVED)))
                .child(text_action(
                    branch_review_resolve_id(&thread.id),
                    toggle_label,
                    press(action_click(
                        on_action,
                        BranchReviewAction::Resolve(thread.id.clone(), resolved_after),
                    )),
                )),
        )
        .children(thread.comments.iter().map(|comment| {
            v_flex().child(muted_text(comment.author.clone())).child(plain_comment_body(
                branch_review_comment_body_id(&thread.id, &comment.id),
                &comment.body,
            ))
        }))
}

fn count_lines(snapshot: &BranchReviewSnapshot) -> impl Iterator<Item = Div> {
    [
        (snapshot.reanchored_threads, copy::BRANCH_REVIEW_REANCHORED),
        (snapshot.outdated_threads, copy::BRANCH_REVIEW_OUTDATED),
        (snapshot.stale_threads, copy::BRANCH_REVIEW_STALE),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| muted_row(copy::branch_review_count_line(count, what)))
}

fn snapshot_sections(
    snapshot: &BranchReviewSnapshot,
    selected: Option<&str>,
    on_action: &BranchReviewHandler,
) -> Div {
    v_flex()
        .gap_2()
        .child(muted_row(copy::branch_review_head_line(&snapshot.branch, &snapshot.head)))
        .child(section_title(copy::BRANCH_REVIEW_VERDICTS))
        .children(snapshot.verdicts.is_empty().then(|| muted_row(copy::BRANCH_REVIEW_NO_VERDICTS)))
        .children(snapshot.verdicts.iter().map(|verdict| {
            muted_row(copy::branch_review_verdict_line(&verdict.reviewer, verdict.verdict))
        }))
        .child(section_title(copy::BRANCH_REVIEW_THREADS))
        .children(count_lines(snapshot))
        .children(snapshot.threads.is_empty().then(|| muted_row(copy::BRANCH_REVIEW_NO_THREADS)))
        .children(
            snapshot
                .threads
                .iter()
                .map(|thread| thread_row(thread, selected == Some(thread.id.as_str()), on_action)),
        )
}

pub fn branch_review_panel(
    model: &BranchReviewModel,
    on_action: &BranchReviewHandler,
) -> Stateful<Div> {
    panel_frame(BRANCH_REVIEW_PANEL_SELECTOR)
        .id(BRANCH_REVIEW_PANEL_SELECTOR)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::BRANCH_REVIEW_TITLE))
                .child(text_action(
                    BRANCH_REVIEW_CLOSE_ID,
                    copy::BRANCH_REVIEW_CLOSE,
                    press(action_click(on_action, BranchReviewAction::Close)),
                )),
        )
        .child(field(
            model,
            BranchReviewField::Branch,
            copy::BRANCH_REVIEW_BRANCH,
            copy::BRANCH_REVIEW_BRANCH_PLACEHOLDER,
            on_action,
        ))
        .child(secondary_button(
            BRANCH_REVIEW_LOAD_ID,
            copy::BRANCH_REVIEW_LOAD,
            action_click(on_action, BranchReviewAction::Load),
        ))
        .children(
            model
                .snapshot()
                .map(|snapshot| snapshot_sections(snapshot, model.selected(), on_action)),
        )
        .children(model.snapshot().map(|_| {
            v_flex()
                .gap_2()
                .child(field(
                    model,
                    BranchReviewField::Path,
                    copy::BRANCH_REVIEW_PATH,
                    copy::BRANCH_REVIEW_PATH_PLACEHOLDER,
                    on_action,
                ))
                .child(field(
                    model,
                    BranchReviewField::Line,
                    copy::BRANCH_REVIEW_LINE,
                    copy::BRANCH_REVIEW_LINE_PLACEHOLDER,
                    on_action,
                ))
                .child(field(
                    model,
                    BranchReviewField::Body,
                    copy::BRANCH_REVIEW_BODY,
                    copy::BRANCH_REVIEW_BODY_PLACEHOLDER,
                    on_action,
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(secondary_button(
                            BRANCH_REVIEW_OPEN_THREAD_ID,
                            copy::BRANCH_REVIEW_OPEN_THREAD,
                            action_click(on_action, BranchReviewAction::OpenThread),
                        ))
                        .child(secondary_button(
                            BRANCH_REVIEW_REPLY_ID,
                            copy::BRANCH_REVIEW_REPLY,
                            action_click(on_action, BranchReviewAction::Reply),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(secondary_button(
                            BRANCH_REVIEW_APPROVE_ID,
                            copy::BRANCH_REVIEW_APPROVE,
                            action_click(
                                on_action,
                                BranchReviewAction::Verdict(ReviewVerdict::Approve),
                            ),
                        ))
                        .child(secondary_button(
                            BRANCH_REVIEW_COMMENT_ID,
                            copy::BRANCH_REVIEW_COMMENT,
                            action_click(
                                on_action,
                                BranchReviewAction::Verdict(ReviewVerdict::Comment),
                            ),
                        ))
                        .child(secondary_button(
                            BRANCH_REVIEW_REQUEST_CHANGES_ID,
                            copy::BRANCH_REVIEW_REQUEST_CHANGES,
                            action_click(
                                on_action,
                                BranchReviewAction::Verdict(ReviewVerdict::RequestChanges),
                            ),
                        )),
                )
        }))
}
