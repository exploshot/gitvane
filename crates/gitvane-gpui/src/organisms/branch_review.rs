use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, Stateful};
use workspace_runtime::branch_review::{BranchReviewSnapshot, BranchReviewThread};

use crate::atoms::{
    ActionHandler, action_click, edit_action, press, secondary_button, section_title, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    BRANCH_REVIEW_BRANCH_ID, BRANCH_REVIEW_CLOSE_ID, BRANCH_REVIEW_LOAD_ID,
    BRANCH_REVIEW_OPEN_THREAD_ID, BRANCH_REVIEW_PANEL_SELECTOR, BRANCH_REVIEW_REPLY_ID,
    branch_review_field_id, branch_review_verdict_id,
};
use crate::model::{
    BranchReviewAction, BranchReviewField, BranchReviewModel, ReviewVerdict, ThreadCommentView,
    ThreadView,
};
use crate::molecules::{SelectState, branch_select, labeled_input, muted_row, panel_frame};
use crate::organisms::review_thread;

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

fn thread_view(thread: &BranchReviewThread, selected: Option<&str>) -> ThreadView {
    ThreadView {
        id: thread.id.clone(),
        location: thread.anchor.clone(),
        resolved: thread.resolved,
        selected: selected == Some(thread.id.as_str()),
        comments: thread
            .comments
            .iter()
            .map(|comment| ThreadCommentView {
                author: comment.author.clone(),
                body: comment.body.clone(),
            })
            .collect(),
    }
}

fn count_lines(snapshot: &BranchReviewSnapshot) -> impl Iterator<Item = Div> {
    [
        (snapshot.reanchored_threads, copy::branch_review_reanchored as fn(usize) -> String),
        (snapshot.outdated_threads, copy::branch_review_outdated),
        (snapshot.stale_threads, copy::branch_review_stale),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, line)| muted_row(line(count)))
}

fn snapshot_sections(
    snapshot: &BranchReviewSnapshot,
    selected: Option<&str>,
    on_action: &BranchReviewHandler,
) -> Div {
    layout::column(layout::NORMAL)
        .child(muted_row(copy::branch_review_head_line(&snapshot.branch, &snapshot.head)))
        .child(section_title(copy::BRANCH_REVIEW_VERDICTS))
        .children(snapshot.verdicts.is_empty().then(|| muted_row(copy::BRANCH_REVIEW_NO_VERDICTS)))
        .children(snapshot.verdicts.iter().map(|verdict| {
            muted_row(copy::branch_review_verdict_line(
                &verdict.reviewer,
                ReviewVerdict::from(verdict.verdict).label(),
            ))
        }))
        .child(section_title(copy::BRANCH_REVIEW_THREADS))
        .children(count_lines(snapshot))
        .children(snapshot.threads.is_empty().then(|| muted_row(copy::BRANCH_REVIEW_NO_THREADS)))
        .children(snapshot.threads.iter().enumerate().map(|(index, thread)| {
            review_thread(
                index,
                &thread_view(thread, selected),
                action_click(on_action, BranchReviewAction::Select(thread.id.clone())),
                action_click(
                    on_action,
                    BranchReviewAction::Resolve(thread.id.clone(), !thread.resolved),
                ),
            )
        }))
}

pub fn branch_review_panel(
    model: &BranchReviewModel,
    branches: &[&str],
    on_action: &BranchReviewHandler,
) -> Stateful<Div> {
    panel_frame(BRANCH_REVIEW_PANEL_SELECTOR)
        .id(BRANCH_REVIEW_PANEL_SELECTOR)
        .child(
            gpui_base::h_flex()
                .justify_between()
                .child(section_title(copy::BRANCH_REVIEW_TITLE))
                .child(text_action(
                    BRANCH_REVIEW_CLOSE_ID,
                    copy::BRANCH_REVIEW_CLOSE,
                    press(action_click(on_action, BranchReviewAction::Close)),
                )),
        )
        .child(branch_select(
            (BRANCH_REVIEW_BRANCH_ID, Some(copy::BRANCH_REVIEW_BRANCH.into())),
            (Some(model.text(BranchReviewField::Branch)), None),
            branches,
            SelectState { open: model.menu, enabled: true },
            (BranchReviewAction::Menu, |branch| {
                BranchReviewAction::Edit(BranchReviewField::Branch, branch)
            }),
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
            layout::column(layout::NORMAL)
                .child(field(
                    model,
                    BranchReviewField::Path,
                    copy::BRANCH_REVIEW_PATH.as_str(),
                    copy::BRANCH_REVIEW_PATH_PLACEHOLDER.as_str(),
                    on_action,
                ))
                .child(field(
                    model,
                    BranchReviewField::Line,
                    copy::BRANCH_REVIEW_LINE.as_str(),
                    copy::BRANCH_REVIEW_LINE_PLACEHOLDER.as_str(),
                    on_action,
                ))
                .child(field(
                    model,
                    BranchReviewField::Body,
                    copy::BRANCH_REVIEW_BODY.as_str(),
                    copy::BRANCH_REVIEW_BODY_PLACEHOLDER.as_str(),
                    on_action,
                ))
                .child(
                    layout::row(layout::NORMAL)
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
                .child(layout::row(layout::NORMAL).children(ReviewVerdict::ALL.into_iter().map(
                    |verdict| {
                        secondary_button(
                            branch_review_verdict_id(verdict.slug()),
                            verdict.label(),
                            action_click(on_action, BranchReviewAction::Verdict(verdict)),
                        )
                    },
                )))
        }))
}
