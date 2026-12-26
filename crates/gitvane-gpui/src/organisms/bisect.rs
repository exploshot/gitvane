use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, div, px, rgb};

use super::{ModalSections, ModalShell, modal_footer, modal_shell};
use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, action_press, action_press_if, button,
    muted_text, press, scrollbar_frame, scrolled_rows, secondary_button, section_title,
    text_action, text_input, toggle, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    BISECT_AUTOMATIC_BUTTON_ID, BISECT_BAD_BUTTON_ID, BISECT_BAD_INPUT_ID, BISECT_BAR_COMMIT_ID,
    BISECT_BAR_SELECTOR, BISECT_CANCEL_ID, BISECT_FIRST_PARENT_TOGGLE_ID, BISECT_GOOD_BUTTON_ID,
    BISECT_GOOD_INPUT_ID, BISECT_NEXT_BUTTON_ID, BISECT_OPEN_BUTTON_ID, BISECT_PATHS_INPUT_ID,
    BISECT_PREVIEW_INFO_SCROLL_ID, BISECT_PREVIEW_SELECTOR, BISECT_RESULT_CANDIDATE_LIST_ID,
    BISECT_RESULT_CLOSE_ID, BISECT_RESULT_COPY_ID, BISECT_RESULT_OPEN_ID,
    BISECT_RESULT_PR_RETRY_ID, BISECT_RESULT_REVERT_ID, BISECT_RESULT_SELECTOR,
    BISECT_RESULT_STOP_ID, BISECT_RESULT_TESTED_LIST_ID, BISECT_REVERT_CANCEL_ID,
    BISECT_REVERT_CONFIRM_ID, BISECT_RUN_ACCESS_HOST_ID, BISECT_RUN_ACCESS_MICRO_VM_ID,
    BISECT_RUN_ACCESS_NOT_ALLOWED_ID, BISECT_RUN_BACK_ID, BISECT_RUN_CANCEL_ID,
    BISECT_RUN_COMMAND_INPUT_ID, BISECT_RUN_CONFIRM_ID, BISECT_RUN_OUTPUT_SCROLL_ID,
    BISECT_RUN_RUN_ID, BISECT_RUN_SELECTOR, BISECT_RUN_STOP_ID, BISECT_RUN_TIMEOUT_INPUT_ID,
    BISECT_SKIP_BUTTON_ID, BISECT_START_ID, BISECT_STOP_BUTTON_ID, BISECT_SWAP_ID,
    BISECT_TAKE_BACK_BUTTON_ID, BISECT_VIEW_RESULT_BUTTON_ID, bisect_candidate_id,
};
use crate::model::{
    BisectBarAction, BisectBarView, BisectCommitRef, BisectPreviewAction, BisectPreviewForm,
    BisectResultAction, BisectResultView, BisectRunAction, BisectRunLocation, BisectRunModel,
    BisectRunStage, CommitPullRequestsOutcome, StartAnswer, bisect_verdict_label, short_oid,
};
use crate::molecules::content_layout as layout;
use crate::theme;
use shared_types::bisect::BisectMark;

const BAR_BUTTONS: [(BisectBarAction, &str, &str); 9] = [
    (BisectBarAction::Good, BISECT_GOOD_BUTTON_ID, copy::BISECT_GOOD),
    (BisectBarAction::Bad, BISECT_BAD_BUTTON_ID, copy::BISECT_BAD),
    (BisectBarAction::Skip, BISECT_SKIP_BUTTON_ID, copy::BISECT_SKIP),
    (BisectBarAction::Next, BISECT_NEXT_BUTTON_ID, copy::BISECT_NEXT),
    (BisectBarAction::TakeBack, BISECT_TAKE_BACK_BUTTON_ID, copy::BISECT_TAKE_BACK),
    (BisectBarAction::OpenWorktree, BISECT_OPEN_BUTTON_ID, copy::BISECT_OPEN),
    (BisectBarAction::Automatic, BISECT_AUTOMATIC_BUTTON_ID, copy::BISECT_AUTOMATIC),
    (BisectBarAction::ViewResult, BISECT_VIEW_RESULT_BUTTON_ID, copy::BISECT_VIEW_RESULT),
    (BisectBarAction::Stop, BISECT_STOP_BUTTON_ID, copy::BISECT_STOP),
];

fn bisect_bar_commit(
    current: Option<BisectCommitRef>,
    on_action: &ActionHandler<BisectBarAction>,
) -> Option<impl IntoElement> {
    let commit = current?;
    Some(text_action(
        BISECT_BAR_COMMIT_ID,
        copy::bisect_bar_commit_line(&short_oid(commit.oid), commit.subject),
        press(action_click(on_action, BisectBarAction::Reveal)),
    ))
}

pub fn bisect_bar(view: &BisectBarView, on_action: &ActionHandler<BisectBarAction>) -> Div {
    layout::inline(layout::NORMAL)
        .debug_selector(|| BISECT_BAR_SELECTOR.to_owned())
        .px_3()
        .child(
            layout::inline(layout::NORMAL)
                .flex_1()
                .min_w_0()
                .child(muted_text(SharedString::from(view.line.clone())).truncate())
                .children(bisect_bar_commit(view.current, on_action))
                .children(view.steps_left.clone().map(muted_text))
                .children(view.more.clone().map(muted_text)),
        )
        .child(layout::inline(layout::NORMAL).flex_shrink_0().children(
            BAR_BUTTONS.into_iter().filter(|(action, _, _)| view.offers.contains(action)).map(
                |(action, id, label)| {
                    button(
                        ButtonKind::Secondary,
                        id,
                        label,
                        action_press_if(!view.busy, on_action, action),
                    )
                },
            ),
        ))
}

fn preview_field(
    label: &'static str,
    id: &'static str,
    value: &str,
    placeholder: &'static str,
    on_action: &ActionHandler<BisectPreviewAction>,
    make: fn(String) -> BisectPreviewAction,
) -> Div {
    let handler = Rc::clone(on_action);
    let paths = id == BISECT_PATHS_INPUT_ID;
    layout::column(layout::COMPACT).child(section_title(label)).child(
        text_input(id, value, placeholder, move |value, _, cx| handler(make(value), cx))
            .selector(id)
            .multiline_when(paths, theme::BISECT_PATHS_HEIGHT_PX),
    )
}

fn preview_info(form: &BisectPreviewForm) -> Div {
    let lines: Vec<AnyElement> = match &form.preview {
        None if form.request().is_none() => {
            vec![muted_text(copy::BISECT_PREVIEW_NEEDS_PAIR).into_any_element()]
        }
        None => vec![muted_text(copy::BISECT_PREVIEW_LOADING).into_any_element()],
        Some(Err(detail)) => vec![
            muted_text(copy::BISECT_PREVIEW_FAILED)
                .text_color(rgb(theme::palette().danger))
                .into_any_element(),
            muted_text(SharedString::from(detail.clone())).into_any_element(),
        ],
        Some(Ok(preview)) => {
            let mut lines =
                vec![muted_text(copy::bisect_preview_commits(preview.commits)).into_any_element()];
            lines.extend(
                preview
                    .steps
                    .map(|steps| muted_text(copy::bisect_preview_steps(steps)).into_any_element()),
            );
            lines.push(
                muted_text(copy::bisect_preview_first_commit(&short_oid(&preview.first_commit)))
                    .into_any_element(),
            );
            lines.push(
                muted_text(copy::bisect_preview_worktree(&preview.worktree_path))
                    .into_any_element(),
            );
            if preview.merge_base_first {
                lines.push(muted_text(copy::BISECT_PREVIEW_MERGE_BASE_NOTE).into_any_element());
            }
            lines.push(muted_text(copy::BISECT_PREVIEW_CLEANUP_NOTE).into_any_element());
            lines
        }
    };
    div().h(px(theme::BISECT_PREVIEW_INFO_HEIGHT_PX)).flex_shrink_0().child(
        layout::column(layout::COMPACT)
            .h_full()
            .scroll_y_fit(BISECT_PREVIEW_INFO_SCROLL_ID)
            .children(lines),
    )
}

pub fn bisect_preview_modal(
    form: &BisectPreviewForm,
    focus: &FocusHandle,
    on_action: &ActionHandler<BisectPreviewAction>,
) -> AnyElement {
    let body = layout::column(layout::LOOSE)
        .p_3()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(section_title(copy::BISECT_PREVIEW_TITLE))
        .child(preview_field(
            copy::BISECT_GOOD_LABEL,
            BISECT_GOOD_INPUT_ID,
            &form.good,
            copy::BISECT_GOOD_PLACEHOLDER,
            on_action,
            BisectPreviewAction::Good,
        ))
        .child(preview_field(
            copy::BISECT_BAD_LABEL,
            BISECT_BAD_INPUT_ID,
            &form.bad,
            copy::BISECT_BAD_PLACEHOLDER,
            on_action,
            BisectPreviewAction::Bad,
        ))
        .child(layout::inline(layout::NORMAL).child(secondary_button(
            BISECT_SWAP_ID,
            copy::BISECT_SWAP,
            action_click(on_action, BisectPreviewAction::Swap),
        )))
        .child(
            layout::inline(layout::NORMAL)
                .child(toggle(
                    BISECT_FIRST_PARENT_TOGGLE_ID,
                    form.first_parent,
                    action_press(on_action, BisectPreviewAction::ToggleFirstParent),
                ))
                .child(muted_text(copy::BISECT_FIRST_PARENT_ONLY)),
        )
        .child(preview_field(
            copy::BISECT_PATHS_LABEL,
            BISECT_PATHS_INPUT_ID,
            &form.paths,
            copy::BISECT_PATHS_PLACEHOLDER,
            on_action,
            BisectPreviewAction::Paths,
        ))
        .child(preview_info(form));
    let can_start = matches!(form.preview, Some(Ok(_))) && !form.starting;
    let footer = modal_footer()
        .child(button(
            ButtonKind::Primary,
            BISECT_START_ID,
            copy::BISECT_START,
            action_press_if(can_start, on_action, BisectPreviewAction::Start),
        ))
        .child(text_action(
            BISECT_CANCEL_ID,
            copy::BISECT_CANCEL,
            press(action_click(on_action, BisectPreviewAction::Cancel)),
        ));
    let escape = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: BISECT_PREVIEW_SELECTOR,
            width_px: theme::FORM_DIALOG_WIDTH_PX,
            height_px: theme::BISECT_PREVIEW_HEIGHT_PX,
            focus,
        },
        ModalSections { header: div(), toolbar: div(), body, footer },
        move |_: &KeyDownEvent, _, cx| escape(BisectPreviewAction::Cancel, cx),
    )
}

pub struct BisectResultProps<'a> {
    pub marks: &'a [BisectMark],
    pub result: &'a BisectResultView<'a>,
    pub result_commit: Option<BisectCommitRef<'a>>,
    pub commit_name: &'a dyn Fn(&str) -> String,
    pub pull_requests: Option<&'a CommitPullRequestsOutcome>,
    pub revert_target: Option<&'a str>,
    pub revert_confirm: Option<(&'a str, Option<&'a str>)>,
    pub tested_scroll: &'a ScrollHandle,
    pub candidate_scroll: &'a ScrollHandle,
    pub focus: &'a FocusHandle,
}

fn result_commit_line(commit: &str, detail: Option<BisectCommitRef>) -> Div {
    match detail {
        Some(detail) => layout::column(layout::COMPACT)
            .child(muted_text(SharedString::from(copy::bisect_bar_commit_line(
                &short_oid(detail.oid),
                detail.subject,
            ))))
            .child(muted_text(SharedString::from(copy::bisect_commit_detail_line(
                detail.author,
                detail.date,
            )))),
        None => {
            layout::column(layout::COMPACT).child(muted_text(SharedString::from(short_oid(commit))))
        }
    }
}

fn pull_request_row(
    pull_requests: Option<&CommitPullRequestsOutcome>,
    on_action: &ActionHandler<BisectResultAction>,
) -> Div {
    let content: AnyElement = match pull_requests {
        None => muted_text(copy::BISECT_PREVIEW_LOADING).into_any_element(),
        Some(CommitPullRequestsOutcome::Found(requests)) => layout::column(layout::COMPACT)
            .children(requests.iter().map(|request| {
                muted_text(SharedString::from(copy::bisect_pull_request_line(
                    request.number,
                    &request.title,
                )))
                .into_any_element()
            }))
            .into_any_element(),
        Some(CommitPullRequestsOutcome::Failed) => layout::inline(layout::NORMAL)
            .child(muted_text(copy::BISECT_RESULT_PULL_REQUEST_FAILED))
            .child(secondary_button(
                BISECT_RESULT_PR_RETRY_ID,
                copy::RETRY,
                action_click(on_action, BisectResultAction::RetryPullRequests),
            ))
            .into_any_element(),
        Some(outcome) => match outcome.line() {
            Some(line) => muted_text(line).into_any_element(),
            None => div().into_any_element(),
        },
    };
    div().h(px(theme::BISECT_RESULT_PR_HEIGHT_PX)).flex_shrink_0().overflow_hidden().child(content)
}

fn candidate_list(
    candidates: &[String],
    chosen: Option<&str>,
    commit_name: &dyn Fn(&str) -> String,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<BisectResultAction>,
) -> Div {
    let total = candidates.len();
    let window = scrolled_rows(scroll, total, theme::sized(theme::ROW_H_PX));
    let rows = candidates[window.clone()]
        .iter()
        .map(|sha| {
            let selected = chosen == Some(sha.as_str());
            let label = if selected {
                copy::marked(copy::MARK_DONE, &commit_name(sha))
            } else {
                commit_name(sha)
            };
            text_action(
                bisect_candidate_id(sha.as_str()),
                label,
                press(action_click(on_action, BisectResultAction::ChooseCandidate(sha.clone()))),
            )
            .into_any_element()
        })
        .collect();
    layout::column(layout::COMPACT).h(px(theme::BISECT_RESULT_LIST_HEIGHT_PX)).child(virtual_list(
        BISECT_RESULT_CANDIDATE_LIST_ID,
        scroll,
        total,
        window,
        theme::sized(theme::ROW_H_PX),
        rows,
    ))
}

fn revert_confirm_row(
    (sha, branch): (&str, Option<&str>),
    on_action: &ActionHandler<BisectResultAction>,
) -> Div {
    layout::inline(layout::NORMAL)
        .child(muted_text(SharedString::from(copy::bisect_revert_confirm_line(
            &short_oid(sha),
            branch,
        ))))
        .child(button(
            ButtonKind::Danger,
            BISECT_REVERT_CONFIRM_ID,
            copy::BISECT_RESULT_REVERT,
            action_press(on_action, BisectResultAction::ConfirmRevert),
        ))
        .child(text_action(
            BISECT_REVERT_CANCEL_ID,
            copy::BISECT_CANCEL,
            press(action_click(on_action, BisectResultAction::CancelRevert)),
        ))
}

fn tested_list(
    marks: &[BisectMark],
    commit_name: &dyn Fn(&str) -> String,
    height_px: f32,
    scroll: &ScrollHandle,
) -> Div {
    let total = marks.len();
    let window = scrolled_rows(scroll, total, theme::sized(theme::ROW_H_PX));
    let rows = marks[window.clone()]
        .iter()
        .map(|mark| {
            layout::inline(layout::NORMAL)
                .child(
                    muted_text(bisect_verdict_label(mark.verdict))
                        .w(px(theme::BISECT_RESULT_VERDICT_WIDTH_PX))
                        .flex_shrink_0(),
                )
                .child(muted_text(SharedString::from(commit_name(&mark.commit_oid))).truncate())
                .into_any_element()
        })
        .collect();
    layout::column(layout::COMPACT).h(px(height_px)).child(virtual_list(
        BISECT_RESULT_TESTED_LIST_ID,
        scroll,
        total,
        window,
        theme::sized(theme::ROW_H_PX),
        rows,
    ))
}

fn result_footer(props: &BisectResultProps, on_action: &ActionHandler<BisectResultAction>) -> Div {
    if let Some(question) = props.revert_confirm {
        return modal_footer().child(revert_confirm_row(question, on_action));
    }
    let revert_click = match props.revert_target {
        Some(sha) => action_press(on_action, BisectResultAction::Revert(sha.to_owned())),
        None => None,
    };
    let open_click = match props.revert_target {
        Some(sha) => action_press(on_action, BisectResultAction::Open(sha.to_owned())),
        None => None,
    };
    modal_footer()
        .child(button(
            ButtonKind::Secondary,
            BISECT_RESULT_REVERT_ID,
            copy::BISECT_RESULT_REVERT,
            revert_click,
        ))
        .child(button(
            ButtonKind::Secondary,
            BISECT_RESULT_OPEN_ID,
            copy::BISECT_RESULT_OPEN,
            open_click,
        ))
        .child(secondary_button(
            BISECT_RESULT_COPY_ID,
            copy::BISECT_RESULT_COPY_REPORT,
            action_click(on_action, BisectResultAction::CopyReport),
        ))
        .child(text_action(
            BISECT_RESULT_STOP_ID,
            copy::BISECT_RESULT_STOP,
            press(action_click(on_action, BisectResultAction::Stop)),
        ))
        .child(text_action(
            BISECT_RESULT_CLOSE_ID,
            copy::BISECT_RESULT_CLOSE,
            press(action_click(on_action, BisectResultAction::Close)),
        ))
}

pub fn bisect_result_modal(
    props: &BisectResultProps,
    on_action: &ActionHandler<BisectResultAction>,
) -> AnyElement {
    let (title, lead) = match props.result {
        BisectResultView::Found { .. } => (copy::BISECT_RESULT_TITLE, None),
        BisectResultView::Ambiguous { .. } => {
            (copy::BISECT_RESULT_AMBIGUOUS_TITLE, Some(copy::BISECT_RESULT_AMBIGUOUS_LINE))
        }
        BisectResultView::FixedSince { .. } => (copy::BISECT_BAR_FIXED_SINCE, None),
    };
    let mut body = layout::column(layout::LOOSE)
        .p_3()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(section_title(title))
        .children(lead.map(muted_text));
    body = match props.result {
        BisectResultView::Found { commit } => body
            .child(result_commit_line(commit, props.result_commit))
            .child(pull_request_row(props.pull_requests, on_action)),
        BisectResultView::Ambiguous { candidates } => body.child(candidate_list(
            candidates,
            props.revert_target,
            props.commit_name,
            props.candidate_scroll,
            on_action,
        )),
        BisectResultView::FixedSince { merge_base } => {
            body.child(muted_text(SharedString::from(short_oid(merge_base))))
        }
    };
    let tested_height = match props.result {
        BisectResultView::Ambiguous { .. } => theme::BISECT_RESULT_LIST_HEIGHT_PX,
        _ => theme::BISECT_RESULT_TALL_LIST_HEIGHT_PX,
    };
    body = body.child(section_title(copy::BISECT_RESULT_TESTED_TITLE)).child(tested_list(
        props.marks,
        props.commit_name,
        tested_height,
        props.tested_scroll,
    ));
    let footer = result_footer(props, on_action);
    let escape = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: BISECT_RESULT_SELECTOR,
            width_px: theme::FORM_DIALOG_WIDTH_PX,
            height_px: theme::BISECT_RESULT_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections { header: div(), toolbar: div(), body, footer },
        move |_: &KeyDownEvent, _, cx| escape(BisectResultAction::Close, cx),
    )
}

pub fn bisect_run_modal(
    model: &BisectRunModel,
    focus: &FocusHandle,
    on_action: &ActionHandler<BisectRunAction>,
) -> AnyElement {
    let Some(stage) = model.stage() else {
        return div().into_any_element();
    };
    let body = bisect_run_body(model, stage, on_action);
    let footer = bisect_run_footer(stage, model, on_action);
    let escape = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: BISECT_RUN_SELECTOR,
            width_px: theme::FORM_DIALOG_WIDTH_PX,
            height_px: theme::BISECT_RUN_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: div().p_3().child(section_title(copy::BISECT_RUN_TITLE)),
            toolbar: div(),
            body,
            footer,
        },
        move |_: &KeyDownEvent, _, cx| escape(BisectRunAction::Dismiss, cx),
    )
}

fn bisect_run_body(
    model: &BisectRunModel,
    stage: &BisectRunStage,
    on_action: &ActionHandler<BisectRunAction>,
) -> Div {
    match stage {
        BisectRunStage::Resolving => {
            layout::column(layout::NORMAL).p_3().child(muted_text(copy::BISECT_RUN_RESOLVING))
        }
        BisectRunStage::Blocked(reason) => layout::column(layout::NORMAL)
            .p_3()
            .child(section_title(copy::BISECT_RUN_NOT_ALLOWED_TITLE))
            .child(muted_text(SharedString::from(*reason))),
        BisectRunStage::AskAccess => bisect_run_access_body(model, on_action),
        BisectRunStage::Ready(location) => bisect_run_form_body(model, *location, on_action),
        BisectRunStage::Paused { commit_oid } => layout::column(layout::NORMAL)
            .p_3()
            .child(section_title(copy::BISECT_RUN_PAUSED_TITLE))
            .child(muted_text(SharedString::from(
                gitvane_core::agent_run_choice_copy::agent_run_fork_confirmation_prompt(
                    &short_oid(commit_oid),
                ),
            ))),
        BisectRunStage::Running | BisectRunStage::Stopping => bisect_run_progress_body(model),
        BisectRunStage::Stopped { reason } => layout::column(layout::NORMAL)
            .p_3()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(section_title(copy::BISECT_RUN_STOPPED))
            .child(muted_text(SharedString::from(reason.clone())))
            .child(bisect_run_output(model)),
    }
}

fn bisect_run_access_body(
    model: &BisectRunModel,
    on_action: &ActionHandler<BisectRunAction>,
) -> Div {
    let pick = Rc::clone(on_action);
    let on_pick: ActionHandler<StartAnswer> = Rc::new(move |answer, cx| {
        if let StartAnswer::Access(choice) = answer {
            pick(BisectRunAction::PickAccess(choice), cx);
        }
    });
    super::agent_access_body(
        Some(copy::BISECT_RUN_ACCESS_SCOPE.to_owned()),
        &super::repository_access_options([
            BISECT_RUN_ACCESS_HOST_ID,
            BISECT_RUN_ACCESS_MICRO_VM_ID,
            BISECT_RUN_ACCESS_NOT_ALLOWED_ID,
        ]),
        model.picked_access().map(StartAnswer::Access),
        &on_pick,
    )
}

fn bisect_run_form_body(
    model: &BisectRunModel,
    location: BisectRunLocation,
    on_action: &ActionHandler<BisectRunAction>,
) -> Div {
    let command_handler = Rc::clone(on_action);
    let timeout_handler = Rc::clone(on_action);
    let location_line = match location {
        BisectRunLocation::Host => copy::BISECT_RUN_LOCATION_HOST,
        BisectRunLocation::MicroVm => copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
    };
    layout::column(layout::LOOSE)
        .p_3()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(
            layout::column(layout::COMPACT)
                .child(section_title(copy::BISECT_RUN_COMMAND_LABEL))
                .child(
                    text_input(
                        BISECT_RUN_COMMAND_INPUT_ID,
                        &model.command,
                        copy::BISECT_RUN_COMMAND_PLACEHOLDER,
                        move |value, _, cx| command_handler(BisectRunAction::SetCommand(value), cx),
                    )
                    .selector(BISECT_RUN_COMMAND_INPUT_ID)
                    .autofocus(true)
                    .on_enter_action(on_action, BisectRunAction::Start),
                ),
        )
        .child(
            layout::column(layout::COMPACT)
                .child(section_title(copy::bisect_run_timeout_label()))
                .child(text_input(
                    BISECT_RUN_TIMEOUT_INPUT_ID,
                    &model.timeout_secs_text,
                    copy::BISECT_RUN_TIMEOUT_PLACEHOLDER,
                    move |value, _, cx| timeout_handler(BisectRunAction::SetTimeoutSecs(value), cx),
                )),
        )
        .child(muted_text(location_line))
}

fn bisect_run_progress_body(model: &BisectRunModel) -> Div {
    let progress = &model.progress;
    let testing_line = match &progress.current_commit {
        Some(commit_oid) => copy::bisect_run_testing_line(&short_oid(commit_oid)),
        None => copy::BISECT_RUN_RESOLVING.to_owned(),
    };
    layout::column(layout::NORMAL)
        .p_3()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .child(muted_text(SharedString::from(testing_line)))
        .child(muted_text(SharedString::from(format!(
            "{}{}",
            copy::BISECT_RUN_TESTED_PREFIX,
            progress.tested
        ))))
        .child(div().h(px(theme::sized(theme::LOG_ROW_PX))).flex_shrink_0().children(
            progress.steps_left.map(|steps_left| {
                muted_text(SharedString::from(format!(
                    "{}{}",
                    copy::BISECT_RUN_STEPS_LEFT_PREFIX,
                    steps_left
                )))
            }),
        ))
        .child(bisect_run_output(model))
}

fn bisect_run_output(model: &BisectRunModel) -> Div {
    div()
        .h(px(theme::BISECT_RUN_OUTPUT_HEIGHT_PX))
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(scrollbar_frame(
            BISECT_RUN_OUTPUT_SCROLL_ID,
            &model.output_scroll,
            div().id(BISECT_RUN_OUTPUT_SCROLL_ID).w_full().min_w_0().child(
                muted_text(SharedString::from(model.progress.output_tail.clone()))
                    .font_family(theme::MONO_FONT_FAMILY),
            ),
        ))
}

fn bisect_run_footer(
    stage: &BisectRunStage,
    model: &BisectRunModel,
    on_action: &ActionHandler<BisectRunAction>,
) -> Div {
    match stage {
        BisectRunStage::Resolving => modal_footer().child(text_action(
            BISECT_RUN_CANCEL_ID,
            copy::BISECT_CANCEL,
            press(action_click(on_action, BisectRunAction::Dismiss)),
        )),
        BisectRunStage::Blocked(_) => modal_footer().child(text_action(
            BISECT_RUN_CANCEL_ID,
            copy::BISECT_RESULT_CLOSE,
            press(action_click(on_action, BisectRunAction::Dismiss)),
        )),
        BisectRunStage::AskAccess => {
            let can_confirm = model.picked_access().is_some();
            modal_footer()
                .child(button(
                    ButtonKind::Primary,
                    BISECT_RUN_CONFIRM_ID,
                    copy::AGENT_ACCESS_SAVE,
                    action_press_if(can_confirm, on_action, BisectRunAction::ConfirmAccess),
                ))
                .child(text_action(
                    BISECT_RUN_CANCEL_ID,
                    copy::BISECT_CANCEL,
                    press(action_click(on_action, BisectRunAction::Dismiss)),
                ))
        }
        BisectRunStage::Ready(_) => {
            let can_start = model.can_start();
            modal_footer()
                .child(button(
                    ButtonKind::Primary,
                    BISECT_RUN_RUN_ID,
                    copy::BISECT_RUN_RUN,
                    action_press_if(can_start, on_action, BisectRunAction::Start),
                ))
                .child(text_action(
                    BISECT_RUN_CANCEL_ID,
                    copy::BISECT_CANCEL,
                    press(action_click(on_action, BisectRunAction::Dismiss)),
                ))
        }
        BisectRunStage::Paused { .. } => modal_footer()
            .child(button(
                ButtonKind::Primary,
                BISECT_RUN_CONFIRM_ID,
                copy::BISECT_RUN_CONFIRM,
                action_press(on_action, BisectRunAction::ConfirmPause),
            ))
            .child(text_action(
                BISECT_RUN_CANCEL_ID,
                copy::BISECT_CANCEL,
                press(action_click(on_action, BisectRunAction::Dismiss)),
            )),
        BisectRunStage::Running | BisectRunStage::Stopping => {
            let stopping = matches!(stage, BisectRunStage::Stopping);
            modal_footer().child(button(
                ButtonKind::Danger,
                BISECT_RUN_STOP_ID,
                if stopping { copy::BISECT_RUN_STOPPING } else { copy::BISECT_RUN_STOP },
                action_press_if(!stopping, on_action, BisectRunAction::Stop),
            ))
        }
        BisectRunStage::Stopped { .. } => modal_footer()
            .child(secondary_button(
                BISECT_RUN_BACK_ID,
                copy::BISECT_RUN_BACK,
                action_click(on_action, BisectRunAction::Back),
            ))
            .child(text_action(
                BISECT_RUN_CANCEL_ID,
                copy::BISECT_RESULT_CLOSE,
                press(action_click(on_action, BisectRunAction::Dismiss)),
            )),
    }
}
