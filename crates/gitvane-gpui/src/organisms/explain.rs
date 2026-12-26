use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, HighlightStyle, InteractiveText, SharedString, StyledText,
    Window, div, rgb,
};
use shared_types::explain::StoredExplainAnswer;
use shared_types::text_safety::sanitize;

use super::modal_overlay::{
    ModalSections, ModalShell, modal_bar, modal_footer, modal_shell, modal_title_bar,
};
use crate::atoms::{
    ActionHandler, ButtonKind, TooltipExt as _, action_press, action_press_if, button, muted_text,
    scroll_column,
};
use crate::copy;
use crate::element_ids::{
    EXPLAIN_ANSWER_ID, EXPLAIN_ASK_AGAIN_ID, EXPLAIN_CLOSE_ID, EXPLAIN_COPY_ID, EXPLAIN_FACTS_ID,
    EXPLAIN_MODAL_SELECTOR, EXPLAIN_TARGET_ID,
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
    target: &ExplainTarget,
    answer: &StoredExplainAnswer,
    on_navigate: &ExplainNavigate,
) -> AnyElement {
    scroll_column(EXPLAIN_ANSWER_ID)
        .p_3()
        .child(answer_text(answer, target, on_navigate))
        .into_any_element()
}

fn answer_facts(answer: Option<&StoredExplainAnswer>) -> Div {
    let (summary, full) = match answer {
        None => (copy::EXPLAIN_WAITING.to_owned(), copy::EXPLAIN_WAITING.to_owned()),
        Some(answer) => {
            let written_by = copy::explain_written_by(&sanitize(&answer.model));
            match copy::ai_help_answer_note(&answer.facts) {
                Some((summary, full)) => {
                    (format!("{written_by}. {summary}"), format!("{written_by}\n{full}"))
                }
                None => (written_by.clone(), written_by),
            }
        }
    };
    div().flex_1().min_w_0().child(muted_text(summary).truncate().id(EXPLAIN_FACTS_ID).hint(full))
}

pub fn explain_answer_modal(
    model: &ExplainModel,
    target_label: String,
    focus: &FocusHandle,
    on_navigate: &ExplainNavigate,
    on_action: &ActionHandler<ExplainModalAction>,
) -> Option<AnyElement> {
    let body = match model.phase() {
        ExplainPhase::Preparing | ExplainPhase::Running => div().into_any_element(),
        ExplainPhase::Answered => answer_body(model.target()?, model.answer()?, on_navigate),
        ExplainPhase::Idle | ExplainPhase::Confirming => return None,
    };
    let answered = matches!(model.phase(), ExplainPhase::Answered);
    let close = on_action.clone();
    Some(modal_shell(
        &ModalShell {
            selector: EXPLAIN_MODAL_SELECTOR,
            width_px: theme::EXPLAIN_MODAL_WIDTH_PX,
            height_px: theme::EXPLAIN_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: modal_title_bar(
                copy::EXPLAIN_MODAL_TITLE,
                [div().min_w_0().child(
                    muted_text(target_label.clone())
                        .truncate()
                        .id(EXPLAIN_TARGET_ID)
                        .hint(target_label),
                )],
                EXPLAIN_CLOSE_ID,
                copy::EXPLAIN_CLOSE,
                action_press(on_action, ExplainModalAction::Close),
            ),
            toolbar: modal_bar().child(answer_facts(model.answer())),
            body: div().flex_1().min_h_0().child(body),
            footer: modal_footer()
                .child(div().flex_1())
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
                    action_press_if(answered, on_action, ExplainModalAction::AskAgain),
                )),
        },
        move |_, _, cx| close(ExplainModalAction::Close, cx),
    ))
}
