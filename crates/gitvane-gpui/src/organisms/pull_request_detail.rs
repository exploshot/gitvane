use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, deferred, div, px, rgb};

use crate::atoms::{
    BadgeTone, ButtonKind, ClickHandler, IconButtonKind, IconName, SurfaceVariant, action_click,
    avatar, badge, button, caps_title, icon_button, markdown_text, meta_text, muted_text, surface,
    toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_APPROVAL_SELECTOR, MULTIPLAN_APPROVE_ID, MULTIPLAN_CLOSE_ID, MULTIPLAN_CONFIRM_ID,
    MULTIPLAN_HINT_SELECTOR, MULTIPLAN_NEXT_ID, MULTIPLAN_PREVIOUS_ID, MULTIPLAN_START_ID,
    MULTIPLAN_SUMMARY_SELECTOR, PR_ACTION_CONFIRMATION, REPO_PR_ASIDE_SELECTOR,
    REPO_PR_DESCRIPTION_ID, REPO_PR_DETAIL_EMPTY_SELECTOR, REPO_PR_DETAIL_ID,
    REPO_PR_DETAIL_SCROLL_ID, REPO_PR_OPEN_BROWSER_ID,
};
use crate::model::{
    CiInsightsBody, ManagementConfirmation, MultiplanApprovalView, MultiplanSummaryView,
    MultiplanTab, PreviewPanelView, PullRequestBarAction, PullRequestBarView, PullRequestControl,
    PullRequestRowView, RepositoryPullRequestsAction, ReviewTarget, control_block, initials,
    state_pill,
};
use crate::molecules::{control_button, empty_state, inline_row, pull_request_action_bar};
use crate::organisms::multiplan_panel::{PanelHandlers, multiplan_panel};
use crate::organisms::{
    RepositoryPullRequestsHandler, ci_insights_panel, discard_confirmation, modal_frame,
    pr_preview_panel,
};
use crate::theme;

pub struct PullRequestDetail<'a> {
    pub row: &'a PullRequestRowView,
    pub ci: Option<&'a CiInsightsBody>,
    pub preview: Option<&'a PreviewPanelView>,
    pub bar: PullRequestBarView,
    pub confirmation: Option<ManagementConfirmation>,
}

fn section(title: &'static str, body: impl IntoElement) -> Div {
    section_with_action(title, None, body)
}

fn section_with_action(
    title: &'static str,
    action: Option<AnyElement>,
    body: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div().flex().items_center().justify_between().child(caps_title(title)).children(action),
        )
        .child(div().min_w_0().child(body))
}

fn body_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::DETAIL_BODY_TEXT_PX))
        .line_height(gpui::relative(theme::DETAIL_BODY_LINE_HEIGHT))
        .text_color(rgb(theme::palette().text_secondary))
        .child(text.into())
}

fn header(row: &PullRequestRowView, on_action: &RepositoryPullRequestsHandler) -> Div {
    let state = row.detail.state.as_ref().map(state_pill);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(meta_text(copy::pr_number(row.number)))
                .child(icon_button(
                    REPO_PR_OPEN_BROWSER_ID,
                    IconName::ExternalLink,
                    copy::REPO_PR_OPEN_BROWSER,
                    IconButtonKind::Compact { enabled: true },
                    action_click(
                        on_action,
                        RepositoryPullRequestsAction::Bar(PullRequestBarAction::OpenInBrowser(
                            ReviewTarget::from_row(row),
                        )),
                    ),
                ))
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
                .text_size(px(theme::DETAIL_SUBJECT_TEXT_PX))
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
            .gap(px(theme::DETAIL_IDENTITY_GAP_PX))
            .child(avatar(initials(author), theme::AVATAR_DETAIL_PX))
            .child(
                div()
                    .flex()
                    .flex_col()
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
                                .text_size(px(theme::DETAIL_IDENTITY_META_TEXT_PX))
                                .text_color(rgb(theme::palette().text_muted))
                                .child(SharedString::from(meta)),
                        )
                    }),
            ),
    )
}

fn sections(
    row: &PullRequestRowView,
    bar: &PullRequestBarView,
    on_action: &RepositoryPullRequestsHandler,
) -> Vec<Div> {
    let detail = &row.detail;
    let labels = detail.labels.as_ref().filter(|labels| !labels.is_empty());
    let reviewers = detail.reviewers.as_ref().filter(|reviewers| !reviewers.is_empty());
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
                    RepositoryPullRequestsAction::Bar,
                    on_action,
                )
                .into_any_element()
            });
            section_with_action(copy::REPO_PR_SECTION_CHECKS, action, body_text(checks))
        }),
        labels.map(|labels| {
            section(
                copy::REPO_PR_SECTION_LABELS,
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(labels.iter().map(|label| badge(label.clone(), BadgeTone::Info))),
            )
        }),
        reviewers.map(|reviewers| {
            section(
                copy::REPO_PR_SECTION_REVIEWERS,
                div().flex().flex_col().gap_1().children(reviewers.iter().map(|reviewer| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(muted_text(reviewer.login.clone()))
                        .children(
                            reviewer
                                .state
                                .as_ref()
                                .map(|pill| badge(pill.label.clone(), pill.tone)),
                        )
                })),
            )
        }),
        detail.stack_position.map(|position| {
            section(copy::REPO_PR_SECTION_STACK, body_text(copy::repo_pr_stack_position(position)))
        }),
        detail.description.clone().map(|text| {
            section(
                copy::REPO_PR_SECTION_DESCRIPTION,
                div().text_sm().child(markdown_text(REPO_PR_DESCRIPTION_ID, text)),
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn pull_request_detail(
    detail: &PullRequestDetail<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    let row = detail.row;
    let palette = theme::palette();
    div()
        .id(REPO_PR_DETAIL_ID)
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_3()
                .p(px(theme::DETAIL_PADDING_PX))
                .border_b_1()
                .border_color(rgb(palette.border))
                .child(header(row, on_action))
                .children(person_row(row))
                .child(pull_request_action_bar(
                    row,
                    &detail.bar,
                    RepositoryPullRequestsAction::Bar,
                    on_action,
                )),
        )
        .child(
            div()
                .id(REPO_PR_DETAIL_SCROLL_ID)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap(px(theme::DETAIL_SECTION_GAP_PX))
                .p(px(theme::DETAIL_PADDING_PX))
                .children(sections(row, &detail.bar, on_action))
                .children(detail.ci.map(|ci| ci_insights_panel(ci, on_action)))
                .children(detail.preview.map(|preview| pr_preview_panel(preview, on_action))),
        )
        .children(detail.confirmation.as_ref().map(|text| action_confirmation(text, on_action)))
        .into_any_element()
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
            confirm(RepositoryPullRequestsAction::Bar(PullRequestBarAction::Confirm), cx)
        }),
        Box::new(move |_, _, cx| {
            cancel(RepositoryPullRequestsAction::Bar(PullRequestBarAction::Cancel), cx)
        }),
    );
    deferred(modal_frame(panel)).with_priority(1).into_any_element()
}

pub fn pull_request_detail_empty() -> AnyElement {
    div()
        .p(px(theme::DETAIL_PADDING_PX))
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
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}

pub struct MultiplanDetailHandlers<'a> {
    pub on_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_close: ClickHandler,
    pub on_confirm: ClickHandler,
    pub on_approve: ClickHandler,
    pub on_start: ClickHandler,
    pub panel: PanelHandlers<'a>,
}

fn neighbour_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    target: Option<String>,
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> impl IntoElement {
    let enabled = target.is_some();
    let handler: ClickHandler = match target {
        Some(id) => on_pick(&id),
        None => Box::new(|_, _, _| {}),
    };
    icon_button(id, icon, label, IconButtonKind::Compact { enabled }, handler)
}

pub fn multiplan_detail(
    tab: &MultiplanTab,
    handlers: MultiplanDetailHandlers<'_>,
) -> Option<AnyElement> {
    let view = tab.approval().filter(|approval| approval.summary.is_some())?;
    let MultiplanDetailHandlers { on_pick, on_close, on_confirm, on_approve, on_start, panel } =
        handlers;
    let (previous, next) = tab.neighbours();
    let palette = theme::palette();
    let toolbar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .p(px(theme::DETAIL_PADDING_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(neighbour_button(
            MULTIPLAN_PREVIOUS_ID,
            IconName::ChevronLeft,
            copy::MULTIPLAN_PANEL_PREVIOUS,
            previous,
            on_pick,
        ))
        .child(neighbour_button(
            MULTIPLAN_NEXT_ID,
            IconName::ChevronRight,
            copy::MULTIPLAN_PANEL_NEXT,
            next,
            on_pick,
        ))
        .child(icon_button(
            MULTIPLAN_CLOSE_ID,
            IconName::X,
            copy::MULTIPLAN_PANEL_CLOSE,
            IconButtonKind::Compact { enabled: true },
            on_close,
        ));
    Some(
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(toolbar)
            .child(
                div()
                    .id(REPO_PR_DETAIL_SCROLL_ID)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(theme::DETAIL_SECTION_GAP_PX))
                    .p(px(theme::DETAIL_PADDING_PX))
                    .children(tab.panel().map(|panel_view| multiplan_panel(&panel_view, panel)))
                    .child(approval(view, on_confirm, on_approve, on_start)),
            )
            .into_any_element(),
    )
}

fn summary(view: &MultiplanSummaryView) -> Div {
    div()
        .debug_selector(|| MULTIPLAN_SUMMARY_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(inline_row().child(badge(view.pill.label.clone(), view.pill.tone)))
        .child(muted_text(format!("{} {}", copy::MULTIPLAN_REVISION, view.revision)))
        .child(muted_text(format!("{} {}", copy::MULTIPLAN_CONTENT_HASH, view.content_hash)))
        .child(meta_text(copy::MULTIPLAN_DECISION_SUMMARY))
        .children(view.decisions.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_DECISIONS)))
        .children(view.decisions.iter().map(|decision| {
            let answer = match &decision.answer {
                Some(label) => label.as_str(),
                None => copy::MULTIPLAN_UNANSWERED,
            };
            div()
                .flex()
                .flex_col()
                .child(muted_text(decision.prompt.clone()))
                .child(meta_text(answer.to_owned()))
                .children(decision.note.clone().map(muted_text))
        }))
        .child(meta_text(copy::MULTIPLAN_STEPS))
        .children(view.steps.iter().cloned().map(muted_text))
}

fn approval(
    view: &MultiplanApprovalView,
    on_confirm: ClickHandler,
    on_approve: ClickHandler,
    on_start: ClickHandler,
) -> Div {
    div()
        .debug_selector(|| MULTIPLAN_APPROVAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .children(view.summary.as_ref().map(summary))
        .children(view.show_confirm.then(|| {
            inline_row()
                .child(toggle(MULTIPLAN_CONFIRM_ID, view.confirmed, view.can_confirm, on_confirm))
                .child(muted_text(copy::MULTIPLAN_APPROVAL_CONFIRM))
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_APPROVE_ID,
                    copy::MULTIPLAN_APPROVE_ACTION,
                    view.can_approve,
                    on_approve,
                ))
                .child(button(
                    ButtonKind::Secondary,
                    MULTIPLAN_START_ID,
                    copy::MULTIPLAN_START_ACTION,
                    view.can_start,
                    on_start,
                )),
        )
        .children(view.reason.clone().map(|reason| {
            div().debug_selector(|| MULTIPLAN_HINT_SELECTOR.to_owned()).child(muted_text(reason))
        }))
}
