use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use std::rc::Rc;
use texts::Caption;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};
use shared_types::preview::DeployedPreview;

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, ScrollRegion, SharedClickHandler,
    SurfaceVariant, TooltipExt, action_click, action_press, action_press_if, badge, caps_title,
    edit_action, icon_button, label_badge, meta_text, muted_text, secondary_button, surface,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    PR_ACTION_CONFIRMATION, REPO_PR_COMMENT_CANCEL_ID, REPO_PR_COMMENT_INPUT_ID,
    REPO_PR_COMMENT_POST_ID, REPO_PR_DESCRIPTION_ID, REPO_PR_DETAIL_EMPTY_SELECTOR,
    REPO_PR_DETAIL_ID, REPO_PR_DETAIL_SCROLL_ID, REPO_PR_ISSUES_ID, REPO_PR_LABEL_INPUT_ID,
    REPO_PR_LABEL_REMOVE_PREFIX, REPO_PR_REVIEWER_INPUT_ID, REPO_PR_REVIEWER_REMOVE_PREFIX,
    REPO_PR_REVIEWER_SUGGESTIONS_ID, TITLE_ISSUES_ID, repo_pr_reviewer_suggestion_id, verdict_id,
};
use crate::messages::escape_control;
use crate::model::{
    CiInsightsBody, ComparisonView, ConversationComment, LabelView, ManagementConfirmation,
    OutboxConflictView, OutboxIntent, PreviewPanelView, PreviewSide, PullRequestBarAction,
    PullRequestBarView, PullRequestControl, PullRequestRowView, RepositoryPullRequestsAction,
    ReviewTarget, ReviewVerdict, ReviewerView, comment_block, control_block, link_references,
};
use crate::molecules::{
    DetailColumns, DetailHeader, DraftEditor, IssueOpen, PickerChoice, PickerField, TitleLinks,
    assignee_stack, control_button, detail_columns, detail_header, draft_editor, empty_state,
    issue_key_links, linked_title, outbox_conflict_row, picker_input, pr_person_row,
    pr_state_badges, pull_request_action_bar, section_frame,
};
use crate::organisms::conversation_comment_row;
use crate::organisms::{
    RepositoryPullRequestsHandler, ReviewSubmitDialog, ci_insights_panel, discard_confirmation,
    review_submit_panel, sent_drafts_summary,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub struct OutboxConflicts<'a> {
    pub views: &'a [OutboxConflictView],
    pub on_action: &'a ActionHandler<OutboxIntent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DetailPlacement {
    Pane,
    Inline,
}

pub struct PullRequestDetail<'a> {
    pub placement: DetailPlacement,
    pub row: &'a PullRequestRowView,
    pub stack: &'a crate::model::ReviewStackNav,
    pub ci: Option<&'a CiInsightsBody>,
    pub preview_unavailable: Option<&'a str>,
    pub deployed: Option<&'a DeployedPreview>,
    pub preview: Option<&'a PreviewPanelView>,
    pub comparison: Option<&'a ComparisonView>,
    pub conversation: Option<&'a [ConversationComment]>,
    pub issues: &'a [SharedString],
    pub on_issue: Option<&'a IssueOpen>,
    pub links: Option<&'a TitleLinks>,
    pub on_edit_text: Option<&'a SharedClickHandler>,
    pub bar: PullRequestBarView,
    pub confirmation: Option<ManagementConfirmation>,
    pub outbox: Option<OutboxConflicts<'a>>,
}

fn section(title: &'static str, body: impl IntoElement) -> Div {
    section_with_action(title, None, body)
}

fn section_with_action(
    title: impl Into<Caption>,
    action: Option<AnyElement>,
    body: impl IntoElement,
) -> Div {
    let title: Caption = title.into();
    let trailing = action.map(|action| div().ml_auto().child(action));
    section_frame(caps_title(title), trailing, [div().min_w_0().child(body)])
}

fn outbox_section(conflicts: &OutboxConflicts<'_>) -> Option<Div> {
    (!conflicts.views.is_empty()).then(|| {
        section(
            copy::OUTBOX_SECTION.as_str(),
            layout::column(layout::NORMAL).children(
                conflicts.views.iter().map(|view| outbox_conflict_row(view, conflicts.on_action)),
            ),
        )
    })
}

fn conversation_section(comments: &[ConversationComment]) -> Option<Div> {
    (!comments.is_empty()).then(|| {
        section(
            copy::REPO_PR_SECTION_CONVERSATION.as_str(),
            layout::column(layout::NORMAL).children(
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
            placeholder: copy::PR_COMMENT_PLACEHOLDER.into(),
            save_label: copy::PR_COMMENT_POST.into(),
            cancel_label: copy::CANCEL.into(),
            buffer: &bar.comment_draft,
            height_px: theme::REVIEW_BODY_MIN_HEIGHT_PX,
            blocked: blocked.map(Into::into),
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
            dismiss: None,
            extra: None,
        },
        on_action,
    )
}

fn body_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .line_height(gpui::relative(theme::TYPE_BODY_LINE))
        .text_color(rgb(theme::palette().text_secondary))
        .child(text.into())
}

fn reviewer_input(bar: &PullRequestBarView, on_action: &RepositoryPullRequestsHandler) -> Div {
    let action = RepositoryPullRequestsAction::bar;
    let choices = bar
        .reviewer_suggestions
        .iter()
        .map(|suggestion| PickerChoice {
            name: suggestion.login.clone(),
            detail: suggestion.detail.clone(),
            pick: action(PullRequestBarAction::PickReviewer(suggestion.login.clone())),
        })
        .collect();
    picker_input(
        PickerField {
            id: REPO_PR_REVIEWER_INPUT_ID,
            suggestions_id: REPO_PR_REVIEWER_SUGGESTIONS_ID,
            suggestion_id: repo_pr_reviewer_suggestion_id,
            draft: &bar.reviewer_draft,
            placeholder: copy::PR_REVIEWER_PLACEHOLDER.into(),
        },
        choices,
        move |text| action(PullRequestBarAction::EditReviewerDraft(text)),
        action(PullRequestBarAction::AddReviewer),
        action(PullRequestBarAction::DismissReviewerSuggestions),
        on_action,
    )
}

fn add_row(input: impl IntoElement, button: impl IntoElement) -> Div {
    layout::inline(layout::NORMAL).child(layout::flexible().child(input)).child(button)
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
        copy::REPO_PR_SECTION_LABELS.as_str(),
        layout::column(layout::COMPACT)
            .child(layout::wrap(layout::NORMAL).children(labels.iter().map(|label| {
                layout::inline(layout::COMPACT)
                    .child(label_badge(label.name.clone(), label.color))
                    .when(editable, |chip| {
                        chip.child(icon_button(
                            verdict_id(REPO_PR_LABEL_REMOVE_PREFIX, &label.name),
                            IconName::Minus,
                            blocked.unwrap_or(copy::PR_ACTION_REMOVE_LABEL.as_str()),
                            IconButtonKind::Compact,
                            action_press_if(
                                blocked.is_none(),
                                on_action,
                                RepositoryPullRequestsAction::bar(
                                    PullRequestBarAction::RemoveLabel(label.name.clone()),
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
        copy::REPO_PR_SECTION_REVIEWERS.as_str(),
        layout::column(layout::COMPACT)
            .children(reviewers.iter().map(|reviewer| {
                layout::inline(layout::NORMAL)
                    .justify_between()
                    .child(muted_text(reviewer.login.clone()))
                    .child(
                        layout::inline(layout::NORMAL)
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
                                        None => copy::PR_ACTION_REMOVE_REVIEWER.as_str(),
                                    },
                                    IconButtonKind::Compact,
                                    action_press_if(
                                        blocked.is_none(),
                                        on_action,
                                        RepositoryPullRequestsAction::bar(
                                            PullRequestBarAction::RemoveReviewer(
                                                reviewer.login.clone(),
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

fn side_sections(
    props: &PullRequestDetail<'_>,
    bar: &PullRequestBarView,
    on_action: &RepositoryPullRequestsHandler,
) -> Vec<Div> {
    let row = props.row;
    let detail = &row.detail;
    let labels = detail.labels.as_deref().filter(|labels| row.is_open() || !labels.is_empty());
    let reviewers: Vec<&ReviewerView> = detail.reviewers.iter().flatten().collect();
    let assignees = detail.assignees.as_ref().filter(|assignees| !assignees.is_empty());
    let stack_expanded = !matches!(props.stack, crate::model::ReviewStackNav::Absent);
    [
        detail
            .branches
            .clone()
            .map(|branches| section(copy::REPO_PR_SECTION_BRANCHES.as_str(), body_text(branches))),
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
            section(copy::REPO_PR_SECTION_ASSIGNEES.as_str(), assignee_stack(&row.key, assignees))
        }),
        Some(section(
            copy::REPO_PR_SECTION_STACK.as_str(),
            v_flex()
                .children(
                    detail.stack_designation.clone().filter(|_| stack_expanded).map(meta_text),
                )
                .children(props.stack.layers().iter().enumerate().map(|(index, layer)| {
                    let show = layer
                        .number
                        .filter(|_| !layer.is_current())
                        .map(RepositoryPullRequestsAction::Show);
                    crate::molecules::stack_layer_row(
                        ("pr-detail-stack-layer", index),
                        layer,
                        show.and_then(|show| action_press(on_action, show)),
                    )
                }))
                .children(props.stack.layers().is_empty().then(|| {
                    muted_text(match props.stack {
                        crate::model::ReviewStackNav::Pending => copy::JOB_LOADING_REVIEW_STACK,
                        crate::model::ReviewStackNav::Failed => copy::REVIEW_STACK_LOAD_FAILED,
                        crate::model::ReviewStackNav::Unlinked => copy::REVIEW_LINK_REQUIRED,
                        _ => copy::REVIEW_STACK_ABSENT,
                    })
                }))
                .when(stack_expanded, |stack| stack.h(px(theme::DETAIL_STACK_HEIGHT_PX)))
                .scroll_y("pr-detail-stack"),
        )),
        issue_key_links(REPO_PR_ISSUES_ID, props.issues, props.on_issue)
            .map(|issues| section(copy::REPO_PR_SECTION_ISSUES.as_str(), issues)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn description_section(row: &PullRequestRowView) -> Option<Div> {
    let text = row.detail.description.as_deref()?;
    let text = link_references(text, row.reference_urls.as_deref());
    let images = crate::description_images::DescriptionImages::new(
        &row.connection_id,
        &row.repository_remote_id,
        &row.repository,
        row.head.as_ref().and_then(|head| head.branch.as_deref()),
    );
    Some(section(
        copy::REPO_PR_SECTION_DESCRIPTION.as_str(),
        div().type_primary().child(images.wrap(REPO_PR_DESCRIPTION_ID, text)),
    ))
}

pub fn detail_frame(placement: DetailPlacement, header: Div, body: Div) -> Stateful<Div> {
    let body = body.flex().flex_col().gap(px(theme::SPACE_12_PX)).p(px(theme::SPACE_16_PX));
    div()
        .id(REPO_PR_DETAIL_ID)
        .flex()
        .flex_col()
        .w_full()
        .when(placement == DetailPlacement::Pane, |frame| frame.h_full())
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
        .child(match placement {
            DetailPlacement::Pane => {
                body.flex_1().min_h_0().scroll_y(REPO_PR_DETAIL_SCROLL_ID).into_any_element()
            }
            DetailPlacement::Inline => body.into_any_element(),
        })
}

fn deployed_preview_row(
    deployed: &DeployedPreview,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let open = RepositoryPullRequestsAction::OpenDeployedPreview(deployed.address.clone());
    layout::inline(layout::NORMAL)
        .child(secondary_button(
            crate::element_ids::PR_PREVIEW_DEPLOYED_ID,
            copy::PREVIEW_OPEN_DEPLOYED,
            action_click(on_action, open),
        ))
        .child(muted_text(SharedString::from(escape_control(&deployed.host))))
}

fn detail_overlay(placement: DetailPlacement, modal: AnyElement) -> AnyElement {
    match placement {
        DetailPlacement::Pane => modal,
        DetailPlacement::Inline => div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(theme::STACK_PULL_REQUEST_DETAIL_HEIGHT_PX))
            .child(modal)
            .into_any_element(),
    }
}

pub fn pull_request_detail(
    detail: &PullRequestDetail<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let row = detail.row;
    let bar = &detail.bar;
    let side = layout::column(layout::NORMAL).children(side_sections(detail, bar, on_action));
    let read = layout::column(layout::NORMAL)
        .children(description_section(row))
        .children(detail.on_edit_text.map(|edit| {
            let edit = Rc::clone(edit);
            layout::inline(layout::NORMAL).child(crate::atoms::button(
                ButtonKind::Secondary,
                crate::element_ids::PR_TEXT_EDIT_ID,
                copy::PR_TEXT_EDIT,
                Some(Box::new(move |event, window, cx| edit(event, window, cx))),
            ))
        }))
        .children(detail.conversation.and_then(conversation_section))
        .children(
            ReviewTarget::from_row(row)
                .repository()
                .is_ok()
                .then(|| comment_composer(bar, comment_block(row, bar), on_action)),
        )
        .children(detail.outbox.as_ref().and_then(outbox_section))
        .children(detail.ci.map(|ci| ci_insights_panel(ci, on_action)))
        .children(detail.deployed.map(|deployed| deployed_preview_row(deployed, on_action)))
        .children(detail.preview_unavailable.map(|unavailable| {
            layout::inline(layout::NORMAL).child(
                crate::atoms::button(
                    ButtonKind::Secondary,
                    crate::element_ids::PR_PREVIEW_DETAILS_ID,
                    copy::PREVIEW_OPEN,
                    crate::atoms::action_press_if(
                        detail.preview.is_some() || detail.comparison.is_some(),
                        on_action,
                        RepositoryPullRequestsAction::Preview(
                            PreviewSide::Head,
                            crate::model::PreviewAction::Inspect,
                        ),
                    ),
                )
                .hint(SharedString::from(
                    if detail.preview.is_some() || detail.comparison.is_some() {
                        copy::PREVIEW_OPEN.as_str()
                    } else {
                        unavailable
                    }
                    .to_owned(),
                )),
            )
        }));
    detail_frame(
        detail.placement,
        div()
            .child(detail_header(DetailHeader {
                key: Some(meta_text(copy::pr_number(row.number)).into_any_element()),
                title: linked_title(
                    (TITLE_ISSUES_ID, row.number),
                    row.title.clone(),
                    &[],
                    detail.links,
                ),
                state: Some(
                    layout::inline(layout::COMPACT)
                        .flex_wrap()
                        .children(pr_state_badges(row))
                        .into_any_element(),
                ),
                actions: pull_request_action_bar(
                    row,
                    bar,
                    RepositoryPullRequestsAction::bar,
                    on_action,
                )
                .into_any_element(),
                close: None,
                page: false,
            }))
            .children(pr_person_row(row)),
        detail_columns(DetailColumns { read, side, late: None }, true),
    )
    .children(
        detail
            .confirmation
            .as_ref()
            .map(|text| detail_overlay(detail.placement, action_confirmation(text, on_action))),
    )
    .children(detail.bar.verdict.verdict().map(|verdict| {
        let waiting = detail
            .outbox
            .as_ref()
            .is_some_and(|outbox| outbox.views.iter().any(|view| view.review));
        detail_overlay(detail.placement, verdict_dialog(&detail.bar, verdict, waiting, on_action))
    }))
    .into_any_element()
}

fn verdict_dialog(
    bar: &PullRequestBarView,
    verdict: ReviewVerdict,
    waiting: bool,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let drafts = bar.verdict.sent_drafts();
    let panel = review_submit_panel(
        &ReviewSubmitDialog {
            title: verdict.dialog_title(),
            placeholder: copy::REVIEW_BODY_PLACEHOLDER.into(),
            confirm_label: if waiting {
                copy::REVIEW_SUBMIT_SECOND.into()
            } else {
                copy::REVIEW_SUBMIT_CONFIRM.into()
            },
            busy_label: copy::REVIEW_SUBMIT_CONFIRM.into(),
            confirm: RepositoryPullRequestsAction::bar(PullRequestBarAction::SubmitVerdict),
            cancel: RepositoryPullRequestsAction::bar(PullRequestBarAction::CancelVerdict),
            note: waiting.then_some(copy::REVIEW_WAITING.into()),
            dismiss: RepositoryPullRequestsAction::bar(PullRequestBarAction::DismissVerdict),
            type_text: |text| {
                RepositoryPullRequestsAction::bar(PullRequestBarAction::TypeVerdictBody(text))
            },
            body: &bar.verdict.body,
            submitting: bar.busy,
            blocked: bar.verdict.block().map(Into::into),
        },
        on_action,
    );
    modal_around(panel.children((!drafts.is_empty()).then(|| sent_drafts_summary(drafts)))).show()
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
    modal_around(panel).show()
}

pub fn pull_request_detail_empty() -> AnyElement {
    div()
        .p(px(theme::SPACE_16_PX))
        .child(empty_state(
            copy::REPO_PR_SELECT_PROMPT,
            Some(copy::REPO_PR_SELECT_DETAIL.into()),
            REPO_PR_DETAIL_EMPTY_SELECTOR,
        ))
        .into_any_element()
}

pub fn pull_request_detail_pane(width_px: f32, body: AnyElement) -> Div {
    surface(SurfaceVariant::Island)
        .flex_none()
        .h_full()
        .w(px(width_px))
        .child(v_flex().flex_1().min_h_0().child(body))
}
