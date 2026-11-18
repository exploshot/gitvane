use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{
    ButtonKind, ClickHandler, badge, meta_text, muted_text, section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ACCEPT_ID, MULTIPLAN_ANSWER_ID, MULTIPLAN_DISMISS_ID, MULTIPLAN_MARK_READ_ID,
    MULTIPLAN_NOTE_ID, MULTIPLAN_PANEL_SELECTOR, MULTIPLAN_REOPEN_ID, multiplan_question_button_id,
};
use crate::model::{MultiplanPanelView, MultiplanQuestionView, QuestionAction};
use crate::theme::MULTIPLAN_NOTE_MIN_HEIGHT_PX;

pub struct PanelHandlers<'a> {
    pub on_action: &'a dyn Fn(QuestionAction) -> ClickHandler,
    pub on_note: ClickHandler,
    pub on_mark_read: ClickHandler,
}

fn button(
    question: &MultiplanQuestionView,
    action: &str,
    label: &'static str,
    enabled: bool,
    handler: ClickHandler,
) -> gpui::Stateful<Div> {
    crate::atoms::button(
        ButtonKind::Secondary,
        multiplan_question_button_id(&question.id, action),
        label,
        enabled,
        move |e, w, cx| handler(e, w, cx),
    )
}

fn question(
    view: &MultiplanQuestionView,
    on_action: &dyn Fn(QuestionAction) -> ClickHandler,
) -> Div {
    let id = view.id.clone();
    let act = |build: fn(String) -> QuestionAction| on_action(build(id.clone()));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(meta_text(view.prompt.clone()))
                .child(badge(view.pill.label.clone(), view.pill.tone)),
        )
        .children(view.hint.clone().map(muted_text))
        .children(view.answer.clone().map(meta_text))
        .children(view.note.clone().map(muted_text))
        .children(view.choosable.then(|| {
            div().flex().flex_wrap().gap_2().children(view.options.iter().map(|option| {
                let handler = on_action(QuestionAction::Choose {
                    question: view.id.clone(),
                    option: option.id.clone(),
                });
                crate::atoms::button(
                    ButtonKind::Secondary,
                    multiplan_question_button_id(&view.id, &option.id),
                    option.label.clone(),
                    !option.chosen,
                    move |e, w, cx| handler(e, w, cx),
                )
            }))
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(view.can_answer.then(|| {
                    button(
                        view,
                        MULTIPLAN_ANSWER_ID,
                        copy::MULTIPLAN_ANSWER_ACTION,
                        true,
                        act(QuestionAction::Answer),
                    )
                }))
                .children(view.can_reopen.then(|| {
                    button(
                        view,
                        MULTIPLAN_REOPEN_ID,
                        copy::MULTIPLAN_REOPEN_ACTION,
                        true,
                        act(QuestionAction::Reopen),
                    )
                }))
                .children(view.can_resolve.then(|| {
                    div()
                        .flex()
                        .gap_2()
                        .child(button(
                            view,
                            MULTIPLAN_ACCEPT_ID,
                            copy::MULTIPLAN_ACCEPT_ACTION,
                            true,
                            act(QuestionAction::Accept),
                        ))
                        .child(button(
                            view,
                            MULTIPLAN_DISMISS_ID,
                            copy::MULTIPLAN_DISMISS_ACTION,
                            true,
                            act(QuestionAction::Dismiss),
                        ))
                })),
        )
}

fn group(
    title: &'static str,
    empty: &'static str,
    questions: &[MultiplanQuestionView],
    on_action: &dyn Fn(QuestionAction) -> ClickHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(title))
        .children(questions.is_empty().then(|| muted_text(empty)))
        .children(questions.iter().map(|view| question(view, on_action)))
}

pub fn multiplan_panel(view: &MultiplanPanelView, handlers: PanelHandlers<'_>) -> Div {
    let PanelHandlers { on_action, on_note, on_mark_read } = handlers;
    div()
        .debug_selector(|| MULTIPLAN_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(section_title(view.heading.clone()))
                .child(badge(view.read.label.clone(), view.read.tone)),
        )
        .child(group(copy::MULTIPLAN_PANEL_OPEN, copy::MULTIPLAN_NO_OPEN, &view.open, on_action))
        .children((!view.open.is_empty()).then(|| {
            text_input(
                MULTIPLAN_NOTE_ID,
                &view.note,
                copy::MULTIPLAN_NOTE_PLACEHOLDER,
                view.note_focused,
                MULTIPLAN_NOTE_MIN_HEIGHT_PX,
            )
            .cursor_text()
            .on_click(move |event, window, cx| on_note(event, window, cx))
        }))
        .child(group(
            copy::MULTIPLAN_PANEL_ANSWERED,
            copy::MULTIPLAN_NO_ANSWERED,
            &view.answered,
            on_action,
        ))
        .child(group(
            copy::MULTIPLAN_PANEL_SUGGESTIONS,
            copy::MULTIPLAN_NO_SUGGESTIONS,
            &view.suggested,
            on_action,
        ))
        .child(crate::atoms::button(
            ButtonKind::Secondary,
            MULTIPLAN_MARK_READ_ID,
            copy::MULTIPLAN_MARK_READ_ACTION,
            view.can_mark_read,
            move |event, window, cx| on_mark_read(event, window, cx),
        ))
}
