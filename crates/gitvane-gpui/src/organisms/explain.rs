use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, FocusHandle, HighlightStyle, InteractiveText, SharedString, StyledText,
    Window, div, rgb,
};
use shared_types::explain::StoredExplainAnswer;

use super::modal_overlay::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::atoms::{
    ActionHandler, ButtonKind, action_press, action_press_if, button, muted_text, scroll_column,
    section_title,
};
use crate::copy;
use crate::element_ids::{
    EXPLAIN_ANSWER_ID, EXPLAIN_ASK_AGAIN_ID, EXPLAIN_CLOSE_ID, EXPLAIN_COPY_ID,
    EXPLAIN_MODAL_SELECTOR,
};
use crate::model::{ExplainModel, ExplainPhase, ExplainTarget, explain_span_sha};
use crate::theme;

pub type ExplainNavigate = Rc<dyn Fn(&str, &mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplainModalAction {
    Copy,
    AskAgain,
    Close,
}

fn answer_spans(
    answer: &StoredExplainAnswer,
    target: &ExplainTarget,
) -> (SharedString, Vec<Range<usize>>, Vec<String>) {
    let mut text = String::new();
    let mut ranges = Vec::new();
    let mut targets = Vec::new();
    for span in &answer.spans {
        let piece = span.text();
        let start = text.len();
        text.push_str(piece);
        if let Some(sha) = explain_span_sha(span, target) {
            ranges.push(start..text.len());
            targets.push(sha.to_owned());
        }
    }
    (SharedString::from(text), ranges, targets)
}

fn answer_text(
    answer: &StoredExplainAnswer,
    target: &ExplainTarget,
    on_navigate: &ExplainNavigate,
) -> AnyElement {
    let (text, ranges, targets) = answer_spans(answer, target);
    let highlight =
        HighlightStyle { color: Some(rgb(theme::palette().accent).into()), ..Default::default() };
    let marks = ranges.iter().cloned().map(|range| (range, highlight));
    let styled = StyledText::new(text).with_highlights(marks);
    let on_navigate = Rc::clone(on_navigate);
    InteractiveText::new(EXPLAIN_ANSWER_ID, styled)
        .on_click(ranges, move |index, window, cx| {
            if let Some(sha) = targets.get(index) {
                on_navigate(sha, window, cx);
            }
        })
        .into_any_element()
}

fn answer_body(
    model: &ExplainModel,
    answer: &StoredExplainAnswer,
    on_navigate: &ExplainNavigate,
) -> AnyElement {
    let Some(target) = model.target() else {
        return div().into_any_element();
    };
    scroll_column(EXPLAIN_ANSWER_ID)
        .p_3()
        .gap_3()
        .child(answer_text(answer, target, on_navigate))
        .child(muted_text(copy::explain_written_by(&answer.model)))
        .into_any_element()
}

fn waiting_body() -> AnyElement {
    div().p_3().child(muted_text(copy::EXPLAIN_WAITING)).into_any_element()
}

fn preparing_body() -> AnyElement {
    div().p_3().child(muted_text(copy::JOB_EXPLAINING)).into_any_element()
}

fn failed_body(message: &str) -> AnyElement {
    div()
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::EXPLAIN_FAILED))
        .child(muted_text(message.to_owned()))
        .into_any_element()
}

pub fn explain_answer_modal(
    model: &ExplainModel,
    focus: &FocusHandle,
    on_navigate: &ExplainNavigate,
    on_action: &ActionHandler<ExplainModalAction>,
) -> Option<AnyElement> {
    let body = match model.phase() {
        ExplainPhase::Preparing => preparing_body(),
        ExplainPhase::Running => waiting_body(),
        ExplainPhase::Answered => match model.answer() {
            Some(answer) => answer_body(model, answer, on_navigate),
            None => return None,
        },
        ExplainPhase::Failed => failed_body(model.error().unwrap_or(copy::EXPLAIN_FAILED)),
        ExplainPhase::Idle | ExplainPhase::Confirming => return None,
    };
    let answered = matches!(model.phase(), ExplainPhase::Answered);
    let retryable = matches!(model.phase(), ExplainPhase::Answered | ExplainPhase::Failed);
    let close = on_action.clone();
    Some(modal_shell(
        &ModalShell {
            selector: EXPLAIN_MODAL_SELECTOR,
            width_px: theme::EXPLAIN_MODAL_WIDTH_PX,
            height_px: theme::EXPLAIN_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_bar().child(section_title(copy::EXPLAIN_MODAL_TITLE)),
            toolbar: div(),
            body: div().flex_1().min_h_0().child(body),
            footer: modal_footer()
                .child(button(
                    ButtonKind::Secondary,
                    EXPLAIN_COPY_ID,
                    copy::EXPLAIN_COPY,
                    action_press_if(answered, on_action, ExplainModalAction::Copy),
                ))
                .child(button(
                    ButtonKind::Primary,
                    EXPLAIN_ASK_AGAIN_ID,
                    copy::EXPLAIN_ASK_AGAIN,
                    action_press_if(retryable, on_action, ExplainModalAction::AskAgain),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    EXPLAIN_CLOSE_ID,
                    copy::EXPLAIN_CLOSE,
                    action_press(on_action, ExplainModalAction::Close),
                )),
        },
        move |_, _, cx| close(ExplainModalAction::Close, cx),
    ))
}
