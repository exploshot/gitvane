use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{
    ButtonKind, ClickHandler, TextEditHandler, badge, button, meta_text, muted_text, section_title,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ACCEPT_ID, MULTIPLAN_ANSWER_ID, MULTIPLAN_ASK_ID, MULTIPLAN_ASK_OPTIONS_ID,
    MULTIPLAN_ASK_PROMPT_ID, MULTIPLAN_ASK_SUBMIT_ID, MULTIPLAN_DISMISS_ID, MULTIPLAN_MARK_READ_ID,
    MULTIPLAN_NOTE_ID, MULTIPLAN_PANEL_SELECTOR, MULTIPLAN_REOPEN_ID, multiplan_question_button_id,
};
use crate::model::{
    AskAction, AskDraft, AskField, MultiplanPanelView, MultiplanQuestionView, QuestionAction,
};
use crate::theme::MULTIPLAN_NOTE_MIN_HEIGHT_PX;

pub struct PanelHandlers<'a> {
    pub on_action: &'a dyn Fn(QuestionAction) -> ClickHandler,
    pub on_ask: &'a dyn Fn(AskAction) -> ClickHandler,
    pub on_ask_edit: &'a dyn Fn(AskField) -> TextEditHandler,
    pub on_note: TextEditHandler,
    pub on_mark_read: ClickHandler,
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
                button(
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
                        ButtonKind::Secondary,
                        multiplan_question_button_id(&view.id, MULTIPLAN_ANSWER_ID),
                        copy::MULTIPLAN_ANSWER_ACTION,
                        true,
                        act(QuestionAction::Answer),
                    )
                }))
                .children(view.can_reopen.then(|| {
                    button(
                        ButtonKind::Secondary,
                        multiplan_question_button_id(&view.id, MULTIPLAN_REOPEN_ID),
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
                            ButtonKind::Secondary,
                            multiplan_question_button_id(&view.id, MULTIPLAN_ACCEPT_ID),
                            copy::MULTIPLAN_ACCEPT_ACTION,
                            true,
                            act(QuestionAction::Accept),
                        ))
                        .child(button(
                            ButtonKind::Secondary,
                            multiplan_question_button_id(&view.id, MULTIPLAN_DISMISS_ID),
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

fn ask_form(
    ask: &AskDraft,
    enabled: bool,
    on_ask: &dyn Fn(AskAction) -> ClickHandler,
    on_edit: &dyn Fn(AskField) -> TextEditHandler,
) -> Div {
    let field = |id, text: &str, placeholder, which| {
        let edit = on_edit(which);
        text_input(id, text, placeholder, move |text, window, cx| edit(text, window, cx))
    };
    let submit = on_ask(AskAction::Submit);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(field(
            MULTIPLAN_ASK_PROMPT_ID,
            &ask.prompt,
            copy::MULTIPLAN_ASK_PROMPT_PLACEHOLDER,
            AskField::Prompt,
        ))
        .child(
            field(
                MULTIPLAN_ASK_OPTIONS_ID,
                &ask.options,
                copy::MULTIPLAN_ASK_OPTIONS_PLACEHOLDER,
                AskField::Options,
            )
            .multiline(MULTIPLAN_NOTE_MIN_HEIGHT_PX),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_ASK_SUBMIT_ID,
            copy::MULTIPLAN_ASK_SUBMIT_ACTION,
            enabled,
            move |event, window, cx| submit(event, window, cx),
        ))
}

pub fn multiplan_panel(view: &MultiplanPanelView, handlers: PanelHandlers<'_>) -> Div {
    let PanelHandlers { on_action, on_ask, on_ask_edit, on_note, on_mark_read } = handlers;
    let toggle_ask = on_ask(AskAction::Toggle);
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
                move |text, window, cx| on_note(text, window, cx),
            )
            .multiline(MULTIPLAN_NOTE_MIN_HEIGHT_PX)
        }))
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_ASK_ID,
            if view.ask.is_some() {
                copy::MULTIPLAN_STACK_CANCEL
            } else {
                copy::MULTIPLAN_ASK_ACTION
            },
            view.can_ask,
            move |event, window, cx| toggle_ask(event, window, cx),
        ))
        .children(view.ask.as_ref().map(|ask| ask_form(ask, view.can_ask, on_ask, on_ask_edit)))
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
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_MARK_READ_ID,
            copy::MULTIPLAN_MARK_READ_ACTION,
            view.can_mark_read,
            move |event, window, cx| on_mark_read(event, window, cx),
        ))
}
