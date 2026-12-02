use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use super::provider_review::{ReviewAction, ReviewHandler};
use crate::atoms::{BadgeTone, IconName, TooltipExt, action_click, badge, meta_text};
use crate::copy;
use crate::element_ids::{
    REVIEW_COPY_SOURCE_BRANCH_ID, REVIEW_COPY_TARGET_BRANCH_ID, REVIEW_SUMMARY_KEY,
    REVIEW_SUMMARY_MERGEABILITY_ID, REVIEW_SUMMARY_OPENED_ID, REVIEW_SUMMARY_SELECTOR,
};
use crate::model::{
    BranchSide, LineCounts, MergeabilityView, ReviewHeader, ReviewSummary, RowChange,
};
use crate::molecules::{
    author_chip, change_bar, ci_bar, ci_pill, copy_button, label_badges, reviewer_stack,
};
use crate::theme;

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(theme::REVIEW_SUMMARY_GAP_PX))
}

pub(super) fn mergeability(id: &'static str, view: &MergeabilityView) -> Stateful<Div> {
    div()
        .id(id)
        .card_hint(view.card.clone())
        .flex_none()
        .child(badge(view.pill.label.clone(), view.pill.tone))
}

fn opened(summary: &ReviewSummary) -> Option<Stateful<Div>> {
    let ago = summary.created.as_deref()?;
    let text = div().id(REVIEW_SUMMARY_OPENED_ID).child(meta_text(copy::review_opened(ago)));
    Some(match summary.created_absolute.clone() {
        Some(absolute) => text.hint(absolute),
        None => text,
    })
}

fn branch(name: &str, side: BranchSide, header: &ReviewHeader, on_action: &ReviewHandler) -> Div {
    let copied = header.copied_branch == Some(side);
    let (id, tooltip) = match side {
        BranchSide::Source => (REVIEW_COPY_SOURCE_BRANCH_ID, copy::REVIEW_COPY_SOURCE_BRANCH),
        BranchSide::Target => (REVIEW_COPY_TARGET_BRANCH_ID, copy::REVIEW_COPY_TARGET_BRANCH),
    };
    let glyph = if copied { IconName::Check } else { IconName::Copy };
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .max_w_full()
        .child(badge(name.to_owned(), BadgeTone::Neutral).flex_shrink_1().min_w_0().truncate())
        .child(div().flex_none().child(copy_button(
            SharedString::from(id),
            tooltip.to_owned(),
            glyph,
            action_click(on_action, ReviewAction::CopyBranch(side)),
        )))
}

fn size(files: Option<u64>, change: Option<RowChange>) -> Option<Div> {
    let palette = theme::palette();
    let files = files.and_then(|count| i64::try_from(count).ok());
    let stats = row().children(files.map(|count| meta_text(copy::pr_file_count(count)))).children(
        change.map(|change| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.success))
                        .child(copy::pr_additions(change.additions)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.danger))
                        .child(copy::pr_deletions(change.deletions)),
                )
                .child(change_bar(LineCounts::saturating(change.additions, change.deletions)))
        }),
    );
    (files.is_some() || change.is_some()).then_some(stats)
}

pub fn review_summary(header: &ReviewHeader, on_action: &ReviewHandler) -> Div {
    let summary = header.summary.as_deref();
    let people = summary.filter(|summary| {
        summary.reviewers.as_ref().is_some_and(|list| !list.is_empty())
            || summary.labels.as_ref().is_some_and(|list| !list.is_empty())
    });
    div()
        .debug_selector(|| REVIEW_SUMMARY_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(theme::REVIEW_SUMMARY_GAP_PX))
        .p(px(theme::REVIEW_SUMMARY_PADDING_PX))
        .border_1()
        .border_color(rgb(theme::palette().border))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .bg(rgb(theme::palette().surface))
        .child(
            row().child(meta_text(copy::pr_number(header.number))).children(
                summary
                    .and_then(|summary| summary.mergeability.as_ref())
                    .map(|view| mergeability(REVIEW_SUMMARY_MERGEABILITY_ID, view)),
            ),
        )
        .child(
            row()
                .child(author_chip(REVIEW_SUMMARY_KEY, &header.author))
                .children(summary.and_then(opened)),
        )
        .child(
            row()
                .child(branch(&header.source_branch, BranchSide::Source, header, on_action))
                .child(branch(&header.target_branch, BranchSide::Target, header, on_action)),
        )
        .children(size(header.changed_files, summary.and_then(|summary| summary.change)))
        .children(people.map(|summary| {
            row()
                .child(reviewer_stack(REVIEW_SUMMARY_KEY, summary.reviewers.as_deref()))
                .children(label_badges(summary.labels.as_deref(), theme::REVIEW_SUMMARY_LABELS_MAX))
        }))
        .children(summary.and_then(|summary| summary.ci.as_ref()).map(|ci| {
            row()
                .children(ci.counts.map(|counts| ci_bar(counts.cells)))
                .child(ci_pill(REVIEW_SUMMARY_KEY, ci))
        }))
}
