use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, ScrollRegion, SurfaceVariant,
    action_click, avatar, badge, caps_title, edit_action, icon_button, label_badge, meta_text,
    muted_text, press_if, surface, text_input,
};
use crate::copy;
use crate::element_ids::{
    PR_ACTION_CONFIRMATION, REPO_PR_ASIDE_SELECTOR, REPO_PR_COMMENT_CANCEL_ID,
    REPO_PR_COMMENT_INPUT_ID, REPO_PR_COMMENT_POST_ID, REPO_PR_DESCRIPTION_ID,
    REPO_PR_DETAIL_EMPTY_SELECTOR, REPO_PR_DETAIL_ID, REPO_PR_DETAIL_SCROLL_ID,
    REPO_PR_LABEL_INPUT_ID, REPO_PR_LABEL_REMOVE_PREFIX, REPO_PR_REVIEWER_INPUT_ID,
    REPO_PR_REVIEWER_REMOVE_PREFIX, REPO_PR_REVIEWER_SUGGESTIONS_ID,
    repo_pr_reviewer_suggestion_id, verdict_id,
};
use crate::model::{
    CiInsightsBody, ComparisonView, ConversationComment, LabelView, ManagementConfirmation,
    OutboxConflictView, PreviewPanelView, PreviewSide, PullRequestBarAction, PullRequestBarView,
    PullRequestControl, PullRequestRowView, RepositoryPullRequestsAction, ReviewTarget,
    ReviewVerdict, ReviewerView, comment_block, control_block, initials, state_pill,
};
use crate::molecules::{
    DraftEditor, DropdownAlign, SwitcherChoice, assignee_stack, choice_row, control_button,
    conversation_comment_row, draft_editor, dropdown_host, empty_state, outbox_conflict_row,
    pull_request_action_bar,
};
use crate::organisms::{
    RepositoryPullRequestsHandler, ReviewSubmitDialog, ci_insights_panel, discard_confirmation,
    pr_preview_panel, preview_comparison_panel, review_submit_panel, scrim_modal,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;

pub struct OutboxConflicts<'a> {
    pub views: &'a [OutboxConflictView],
    pub on_action: &'a ActionHandler<PullRequestSnapshotOperation>,
}

pub struct PullRequestDetail<'a> {
    pub row: &'a PullRequestRowView,
    pub ci: Option<&'a CiInsightsBody>,
    pub preview: Option<&'a PreviewPanelView>,
    pub comparison: Option<&'a ComparisonView>,
    pub conversation: Option<&'a [ConversationComment]>,
    pub bar: PullRequestBarView,
    pub confirmation: Option<ManagementConfirmation>,
    pub outbox: Option<OutboxConflicts<'a>>,
}

fn section(title: &'static str, body: impl IntoElement) -> Div {
    section_with_action(title, None, body)
}

fn section_with_action(
    title: &'static str,
    action: Option<AnyElement>,
    body: impl IntoElement,
) -> Div {
    v_flex()
        .gap_1()
        .child(
            div().flex().items_center().justify_between().child(caps_title(title)).children(action),
        )
        .child(div().min_w_0().child(body))
}

fn outbox_section(conflicts: &OutboxConflicts<'_>) -> Option<Div> {
    (!conflicts.views.is_empty()).then(|| {
        section(
            copy::OUTBOX_SECTION,
            v_flex().gap_2().children(
                conflicts.views.iter().map(|view| outbox_conflict_row(view, conflicts.on_action)),
            ),
        )
    })
}

fn conversation_section(comments: &[ConversationComment]) -> Option<Div> {
    (!comments.is_empty()).then(|| {
        section(
            copy::REPO_PR_SECTION_CONVERSATION,
            v_flex().gap_2().children(
                comments
                    .iter()
                    .enumerate()
                    .map(|(index, comment)| conversation_comment_row(index, comment)),
            ),
        )
    })
}

fn comment_composer(
    bar: &PullRequestBarView,
    blocked: Option<&'static str>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    draft_editor(
        DraftEditor {
            field: REPO_PR_COMMENT_INPUT_ID.into(),
            save_id: REPO_PR_COMMENT_POST_ID.into(),
            cancel_id: REPO_PR_COMMENT_CANCEL_ID.into(),
            placeholder: copy::PR_COMMENT_PLACEHOLDER,
            save_label: copy::PR_COMMENT_POST,
            cancel_label: copy::CANCEL,
            buffer: &bar.comment_draft,
            height_px: theme::REVIEW_BODY_MIN_HEIGHT_PX,
            blocked,
            busy: bar.busy,
            readonly: false,
            autofocus: false,
            type_text: |text| {
                RepositoryPullRequestsAction::bar(PullRequestBarAction::EditCommentDraft(text))
            },
            save: RepositoryPullRequestsAction::bar(PullRequestBarAction::PostComment),
            cancel: RepositoryPullRequestsAction::bar(PullRequestBarAction::EditCommentDraft(
                String::new(),
            )),
            extra: None,
        },
        on_action,
    )
}

fn body_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::TYPE_ROW_SECONDARY_PX))
        .line_height(gpui::relative(theme::TYPE_BODY_LINE))
        .text_color(rgb(theme::palette().text_secondary))
        .child(text.into())
}

fn header(row: &PullRequestRowView) -> Div {
    let state = row.detail.state.as_ref().map(state_pill);
    v_flex()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(meta_text(copy::pr_number(row.number)))
                .children(state.map(|pill| badge(pill.label, pill.tone)))
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone)))
                .children(
                    row.detail
                        .mergeability
                        .as_ref()
                        .map(|pill| badge(pill.label.clone(), pill.tone)),
                ),
        )
        .child(
            div()
                .min_w_0()
                .text_size(px(theme::TYPE_TITLE_PX))
                .line_height(gpui::relative(theme::DETAIL_SUBJECT_LINE_HEIGHT))
                .font_weight(FontWeight::SEMIBOLD)
                .child(SharedString::from(row.title.clone())),
        )
}

fn person_row(row: &PullRequestRowView) -> Option<Div> {
    let author = row.author.as_deref()?;
    let meta = [
        row.detail.created.as_deref().map(copy::repo_pr_created),
        row.updated.as_deref().map(copy::repo_pr_updated),
        row.detail.comments.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(copy::REPO_PR_META_SEPARATOR);
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(theme::INLINE_GROUP_GAP_PX))
            .child(
                avatar(initials(author), theme::AVATAR_DETAIL_PX).image(row.author_picture.clone()),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(theme::DETAIL_IDENTITY_NAME_TEXT_PX))
                            .child(SharedString::from(author.to_owned())),
                    )
                    .when(!meta.is_empty(), |column| {
                        column.child(
                            div()
                                .truncate()
                                .text_size(px(theme::TEXT_DETAIL_PX))
                                .text_color(rgb(theme::palette().text_muted))
                                .child(SharedString::from(meta)),
                        )
                    }),
            ),
    )
}

fn reviewer_input(bar: &PullRequestBarView, on_action: &RepositoryPullRequestsHandler) -> Div {
    let input = text_input(
        REPO_PR_REVIEWER_INPUT_ID,
        &bar.reviewer_draft,
        copy::PR_REVIEWER_PLACEHOLDER,
        edit_action(on_action, |text| {
            RepositoryPullRequestsAction::bar(PullRequestBarAction::EditReviewerDraft(text))
        }),
    )
    .on_enter_action(
        on_action,
        RepositoryPullRequestsAction::bar(PullRequestBarAction::AddReviewer),
    );
    let panel = (!bar.reviewer_suggestions.is_empty()).then(|| {
        v_flex()
            .children(bar.reviewer_suggestions.iter().enumerate().map(|(index, suggestion)| {
                let login = SharedString::from(suggestion.login.clone());
                choice_row(SwitcherChoice {
                    id: repo_pr_reviewer_suggestion_id(index),
                    leading: None,
                    title: login.clone(),
                    tooltip: login,
                    detail: suggestion.detail.clone().map(SharedString::from),
                    meta: None,
                    highlighted: false,
                    on_click: Box::new(action_click(
                        on_action,
                        RepositoryPullRequestsAction::bar(PullRequestBarAction::PickReviewer(
                            suggestion.login.clone(),
                        )),
                    )),
                })
            }))
            .into_any_element()
    });
    let handler = Rc::clone(on_action);
    dropdown_host(
        REPO_PR_REVIEWER_SUGGESTIONS_ID,
        input,
        panel,
        theme::PR_REVIEWER_SUGGESTIONS_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| {
            handler(
                RepositoryPullRequestsAction::bar(PullRequestBarAction::DismissReviewerSuggestions),
                cx,
            )
        },
    )
}

fn add_row(input: impl IntoElement, button: impl IntoElement) -> Div {
    div().flex().items_center().gap_2().child(div().flex_1().min_w_0().child(input)).child(button)
}

fn labels_section(
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
    labels: &[LabelView],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let editable = row.is_open();
    let control = PullRequestControl::Labels;
    let blocked = control_block(control, row, bar);
    section(
        copy::REPO_PR_SECTION_LABELS,
        v_flex()
            .gap_1()
            .child(div().flex().flex_wrap().gap_2().children(labels.iter().map(|label| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(label_badge(label.name.clone(), label.color))
                    .when(editable, |chip| {
                        chip.child(icon_button(
                            verdict_id(REPO_PR_LABEL_REMOVE_PREFIX, &label.name),
                            IconName::Minus,
                            blocked.unwrap_or(copy::PR_ACTION_REMOVE_LABEL),
                            IconButtonKind::Compact,
                            press_if(
                                blocked.is_none(),
                                action_click(
                                    on_action,
                                    RepositoryPullRequestsAction::bar(
                                        PullRequestBarAction::RemoveLabel(label.name.clone()),
                                    ),
                                ),
                            ),
                        ))
                    })
            })))
            .when(editable, |list| {
                list.child(add_row(
                    text_input(
                        REPO_PR_LABEL_INPUT_ID,
                        &bar.label_draft,
                        copy::PR_LABEL_PLACEHOLDER,
                        edit_action(on_action, |text| {
                            RepositoryPullRequestsAction::bar(PullRequestBarAction::EditLabelDraft(
                                text,
                            ))
                        }),
                    )
                    .on_enter_action(
                        on_action,
                        RepositoryPullRequestsAction::bar(PullRequestBarAction::AddLabel),
                    ),
                    control_button(
                        control,
                        ButtonKind::Ghost,
                        blocked,
                        RepositoryPullRequestsAction::bar,
                        on_action,
                    ),
                ))
            }),
    )
}

fn reviewers_section(
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
    reviewers: &[&ReviewerView],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let editable = row.is_open();
    let control = PullRequestControl::Reviewers;
    let blocked = control_block(control, row, bar);
    section(
        copy::REPO_PR_SECTION_REVIEWERS,
        v_flex()
            .gap_1()
            .children(reviewers.iter().map(|reviewer| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(muted_text(reviewer.login.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(
                                reviewer
                                    .state
                                    .as_ref()
                                    .map(|pill| badge(pill.label.clone(), pill.tone)),
                            )
                            .when(editable && reviewer.removable, |actions| {
                                actions.child(icon_button(
                                    verdict_id(REPO_PR_REVIEWER_REMOVE_PREFIX, &reviewer.login),
                                    IconName::Minus,
                                    match blocked {
                                        Some(reason) => reason,
                                        None => copy::PR_ACTION_REMOVE_REVIEWER,
                                    },
                                    IconButtonKind::Compact,
                                    press_if(
                                        blocked.is_none(),
                                        action_click(
                                            on_action,
                                            RepositoryPullRequestsAction::bar(
                                                PullRequestBarAction::RemoveReviewer(
                                                    reviewer.login.clone(),
                                                ),
                                            ),
                                        ),
                                    ),
                                ))
                            }),
                    )
            }))
            .when(editable, |list| {
                list.child(add_row(
                    reviewer_input(bar, on_action),
                    control_button(
                        control,
                        ButtonKind::Ghost,
                        blocked,
                        RepositoryPullRequestsAction::bar,
                        on_action,
                    ),
                ))
            }),
    )
}

fn sections(
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
    on_action: &RepositoryPullRequestsHandler,
) -> Vec<Div> {
    let detail = &row.detail;
    let labels = detail.labels.as_deref().filter(|labels| row.is_open() || !labels.is_empty());
    let reviewers: Vec<&ReviewerView> = detail.reviewers.iter().flatten().collect();
    let assignees = detail.assignees.as_ref().filter(|assignees| !assignees.is_empty());
    [
        detail
            .branches
            .clone()
            .map(|branches| section(copy::REPO_PR_SECTION_BRANCHES, body_text(branches))),
        detail.checks.clone().map(|checks| {
            let rerun = PullRequestControl::RerunChecks;
            let action = rerun.applies_to(row).then(|| {
                control_button(
                    rerun,
                    ButtonKind::Ghost,
                    control_block(rerun, row, bar),
                    RepositoryPullRequestsAction::bar,
                    on_action,
                )
                .into_any_element()
            });
            section_with_action(copy::REPO_PR_SECTION_CHECKS, action, body_text(checks))
        }),
        labels.map(|labels| labels_section(row, bar, labels, on_action)),
        (row.is_open() || !reviewers.is_empty())
            .then(|| reviewers_section(row, bar, &reviewers, on_action)),
        assignees.map(|assignees| {
            section(copy::REPO_PR_SECTION_ASSIGNEES, assignee_stack(&row.key, assignees))
        }),
        detail
            .stack_designation
            .clone()
            .map(|designation| section(copy::REPO_PR_SECTION_STACK, body_text(designation))),
        detail.description.clone().map(|text| {
            let images = crate::description_images::DescriptionImages::new(
                &row.connection_id,
                &row.repository_remote_id,
                &row.repository,
                row.head.as_ref().map(|head| head.branch.as_str()),
            );
            section(
                copy::REPO_PR_SECTION_DESCRIPTION,
                div().type_primary().child(images.wrap(REPO_PR_DESCRIPTION_ID, text)),
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn detail_frame(header: Div, body: Div) -> Stateful<Div> {
    div()
        .id(REPO_PR_DETAIL_ID)
        .flex()
        .flex_col()
        .size_full()
        .child(
            header
                .flex()
                .flex_col()
                .flex_none()
                .gap_3()
                .p(px(theme::SPACE_16_PX))
                .border_b_1()
                .border_color(rgb(theme::palette().border)),
        )
        .child(
            body.flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(theme::SPACE_12_PX))
                .p(px(theme::SPACE_16_PX))
                .scroll_y(REPO_PR_DETAIL_SCROLL_ID),
        )
}

pub fn pull_request_detail(
    detail: &PullRequestDetail<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let row = detail.row;
    detail_frame(
        div().child(header(row)).children(person_row(row)).child(pull_request_action_bar(
            row,
            &detail.bar,
            RepositoryPullRequestsAction::bar,
            on_action,
        )),
        div()
            .children(sections(row, &detail.bar, on_action))
            .children(detail.conversation.and_then(conversation_section))
            .children(
                ReviewTarget::from_row(row).repository().is_ok().then(|| {
                    comment_composer(&detail.bar, comment_block(row, &detail.bar), on_action)
                }),
            )
            .children(detail.outbox.as_ref().and_then(outbox_section))
            .children(detail.ci.map(|ci| ci_insights_panel(ci, on_action)))
            .children(
                detail
                    .preview
                    .map(|preview| pr_preview_panel(preview, PreviewSide::Head, on_action)),
            )
            .children(
                detail.comparison.map(|comparison| preview_comparison_panel(comparison, on_action)),
            ),
    )
    .children(detail.confirmation.as_ref().map(|text| action_confirmation(text, on_action)))
    .children(
        detail.bar.verdict.verdict().map(|verdict| verdict_dialog(&detail.bar, verdict, on_action)),
    )
    .into_any_element()
}

fn verdict_dialog(
    bar: &PullRequestBarView,
    verdict: ReviewVerdict,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    scrim_modal(review_submit_panel(
        &ReviewSubmitDialog {
            title: verdict.dialog_title(),
            placeholder: copy::REVIEW_BODY_PLACEHOLDER,
            confirm_label: copy::REVIEW_SUBMIT_CONFIRM,
            busy_label: copy::REVIEW_SUBMIT_CONFIRM,
            confirm: RepositoryPullRequestsAction::bar(PullRequestBarAction::SubmitVerdict),
            cancel: RepositoryPullRequestsAction::bar(PullRequestBarAction::CancelVerdict),
            type_text: |text| {
                RepositoryPullRequestsAction::bar(PullRequestBarAction::TypeVerdictBody(text))
            },
            body: bar.verdict.body(),
            submitting: bar.busy,
            blocked: bar.verdict.block(),
        },
        on_action,
    ))
}

fn action_confirmation(
    text: &ManagementConfirmation,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let confirm = Rc::clone(on_action);
    let cancel = Rc::clone(on_action);
    let panel = discard_confirmation(
        PR_ACTION_CONFIRMATION,
        text.title,
        &text.subject,
        text.warning,
        text.confirm,
        Box::new(move |_, _, cx| {
            confirm(RepositoryPullRequestsAction::bar(PullRequestBarAction::Confirm), cx)
        }),
        Box::new(move |_, _, cx| {
            cancel(RepositoryPullRequestsAction::bar(PullRequestBarAction::Cancel), cx)
        }),
    );
    scrim_modal(panel)
}

pub fn pull_request_detail_empty() -> AnyElement {
    div()
        .p(px(theme::SPACE_16_PX))
        .child(empty_state(
            copy::REPO_PR_SELECT_PROMPT,
            Some(copy::REPO_PR_SELECT_DETAIL),
            REPO_PR_DETAIL_EMPTY_SELECTOR,
        ))
        .into_any_element()
}

pub fn pull_request_detail_pane(width_px: f32, body: AnyElement) -> Div {
    surface(SurfaceVariant::Island)
        .flex_none()
        .h_full()
        .w(px(width_px))
        .debug_selector(|| REPO_PR_ASIDE_SELECTOR.to_owned())
        .child(v_flex().flex_1().min_h_0().child(body))
}
