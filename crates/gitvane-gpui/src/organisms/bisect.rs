use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, SharedString, div, px, rgb};

use super::{ModalSections, ModalShell, modal_footer, modal_shell};
use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, action_press, button, muted_text, press,
    secondary_button, section_title, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    BISECT_BAD_BUTTON_ID, BISECT_BAD_INPUT_ID, BISECT_BAR_SELECTOR, BISECT_CANCEL_ID,
    BISECT_FIRST_PARENT_TOGGLE_ID, BISECT_GOOD_BUTTON_ID, BISECT_GOOD_INPUT_ID,
    BISECT_OPEN_BUTTON_ID, BISECT_PATHS_INPUT_ID, BISECT_PREVIEW_INFO_SCROLL_ID,
    BISECT_PREVIEW_SELECTOR, BISECT_RESULT_CLOSE_ID, BISECT_RESULT_COPY_ID, BISECT_RESULT_OPEN_ID,
    BISECT_RESULT_REVERT_ID, BISECT_RESULT_SELECTOR, BISECT_RESULT_STOP_ID,
    BISECT_RESULT_TESTED_LIST_ID, BISECT_REVERT_CANCEL_ID, BISECT_REVERT_CONFIRM_ID,
    BISECT_SKIP_BUTTON_ID, BISECT_START_ID, BISECT_STOP_BUTTON_ID, BISECT_SWAP_ID,
    BISECT_VIEW_RESULT_BUTTON_ID, bisect_candidate_id,
};
use crate::model::{
    BisectBarAction, BisectBarView, BisectPreviewAction, BisectPreviewForm, BisectResultAction,
    BisectResultView, CommitPullRequestsOutcome, bisect_verdict_label, short_oid,
};
use crate::molecules::content_layout as layout;
use crate::theme;
use shared_types::bisect::BisectMark;

const BAR_BUTTONS: [(BisectBarAction, &str, &str); 6] = [
    (BisectBarAction::Good, BISECT_GOOD_BUTTON_ID, copy::BISECT_GOOD),
    (BisectBarAction::Bad, BISECT_BAD_BUTTON_ID, copy::BISECT_BAD),
    (BisectBarAction::Skip, BISECT_SKIP_BUTTON_ID, copy::BISECT_SKIP),
    (BisectBarAction::OpenWorktree, BISECT_OPEN_BUTTON_ID, copy::BISECT_OPEN),
    (BisectBarAction::ViewResult, BISECT_VIEW_RESULT_BUTTON_ID, copy::BISECT_VIEW_RESULT),
    (BisectBarAction::Stop, BISECT_STOP_BUTTON_ID, copy::BISECT_STOP),
];

pub fn bisect_bar(view: &BisectBarView, on_action: &ActionHandler<BisectBarAction>) -> Div {
    layout::inline(layout::NORMAL)
        .debug_selector(|| BISECT_BAR_SELECTOR.to_owned())
        .px_3()
        .child(muted_text(SharedString::from(view.line.clone())))
        .children(view.steps_left.clone().map(muted_text))
        .children(view.more.clone().map(muted_text))
        .child(div().flex_1())
        .children(
            BAR_BUTTONS.into_iter().filter(|(action, _, _)| view.offers.contains(action)).map(
                |(action, id, label)| secondary_button(id, label, action_click(on_action, action)),
            ),
        )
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
    layout::column(layout::COMPACT).child(section_title(label)).child(text_input(
        id,
        value,
        placeholder,
        move |value, _, cx| handler(make(value), cx),
    ))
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
        .child(secondary_button(
            BISECT_SWAP_ID,
            copy::BISECT_SWAP,
            action_click(on_action, BisectPreviewAction::Swap),
        ))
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
            action_press(on_action, BisectPreviewAction::Start).filter(|_| can_start),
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
    pub result: &'a BisectResultView,
    pub pull_requests: Option<&'a CommitPullRequestsOutcome>,
    pub revert_target: Option<&'a str>,
    pub revert_confirm: Option<&'a str>,
    pub focus: &'a FocusHandle,
}

fn pull_request_row(pull_requests: Option<&CommitPullRequestsOutcome>) -> Div {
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
    on_action: &ActionHandler<BisectResultAction>,
) -> Div {
    layout::column(layout::COMPACT).children(candidates.iter().map(|sha| {
        let selected = chosen == Some(sha.as_str());
        let label =
            if selected { copy::marked(copy::MARK_DONE, &short_oid(sha)) } else { short_oid(sha) };
        text_action(
            bisect_candidate_id(sha.as_str()),
            label,
            press(action_click(on_action, BisectResultAction::ChooseCandidate(sha.clone()))),
        )
    }))
}

fn revert_confirm_row(sha: &str, on_action: &ActionHandler<BisectResultAction>) -> Div {
    layout::inline(layout::NORMAL)
        .child(muted_text(SharedString::from(copy::bisect_revert_confirm_line(&short_oid(sha)))))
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

fn tested_list(marks: &[BisectMark]) -> Div {
    layout::column(layout::COMPACT)
        .max_h(px(theme::BISECT_RESULT_TESTED_MAX_HEIGHT_PX))
        .scroll_y_fit(BISECT_RESULT_TESTED_LIST_ID)
        .children(marks.iter().map(|mark| {
            layout::inline(layout::NORMAL)
                .child(muted_text(SharedString::from(short_oid(&mark.commit_oid))))
                .child(muted_text(bisect_verdict_label(mark.verdict)))
        }))
}

fn result_footer(props: &BisectResultProps, on_action: &ActionHandler<BisectResultAction>) -> Div {
    let revert_click = match (props.revert_target, props.revert_confirm) {
        (Some(sha), None) => action_press(on_action, BisectResultAction::Revert(sha.to_owned())),
        _ => None,
    };
    let open_click = match props.result {
        BisectResultView::Found { commit } => {
            action_press(on_action, BisectResultAction::Open(commit.clone()))
        }
        _ => None,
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
            .child(muted_text(SharedString::from(short_oid(commit))))
            .child(pull_request_row(props.pull_requests)),
        BisectResultView::Ambiguous { candidates } => {
            body.child(candidate_list(candidates, props.revert_target, on_action))
        }
        BisectResultView::FixedSince { merge_base } => {
            body.child(muted_text(SharedString::from(short_oid(merge_base))))
        }
    };
    if let Some(sha) = props.revert_confirm {
        body = body.child(revert_confirm_row(sha, on_action));
    }
    body =
        body.child(section_title(copy::BISECT_RESULT_TESTED_TITLE)).child(tested_list(props.marks));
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
