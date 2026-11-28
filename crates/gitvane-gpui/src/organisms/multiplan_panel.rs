use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{
    ButtonKind, ClickHandler, TextEditHandler, badge, button, meta_text, muted_text, section_title,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ACCEPT_ID, MULTIPLAN_ANSWER_ID, MULTIPLAN_ASK_ID, MULTIPLAN_ASK_OPTIONS_ID,
    MULTIPLAN_ASK_PROMPT_ID, MULTIPLAN_ASK_SUBMIT_ID, MULTIPLAN_DISMISS_ID, MULTIPLAN_MARK_READ_ID,
    MULTIPLAN_NOTE_ID, MULTIPLAN_PANEL_SELECTOR, MULTIPLAN_REOPEN_ID,
    MULTIPLAN_REPOSITORY_ACTION_ID, multiplan_question_button_id,
};
use crate::model::{
    AskAction, AskDraft, AskField, MultiplanPanelView, MultiplanQuestionView,
    MultiplanVerifyCheckView, QuestionAction,
};
use crate::molecules::{inline_row, labelled_pill};
use crate::theme::{MULTIPLAN_NOTE_MIN_HEIGHT_PX, TYPE_ROW_SECONDARY_PX};

pub struct PanelHandlers<'a> {
    pub on_action: &'a dyn Fn(QuestionAction) -> ClickHandler,
    pub on_ask: &'a dyn Fn(AskAction) -> ClickHandler,
    pub on_ask_edit: &'a dyn Fn(AskField) -> TextEditHandler,
    pub on_note: TextEditHandler,
    pub on_mark_read: ClickHandler,
    pub on_repository: ClickHandler,
}

type QuestionBuild = fn(String) -> QuestionAction;

fn verify_check(view: &MultiplanVerifyCheckView) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            inline_row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TYPE_ROW_SECONDARY_PX))
                        .child(view.label.clone()),
                )
                .child(badge(view.location.label.clone(), view.location.tone))
                .child(badge(view.outcome.label.clone(), view.outcome.tone)),
        )
        .children(view.evidence.clone().map(muted_text))
}

fn question(
    view: &MultiplanQuestionView,
    on_action: &dyn Fn(QuestionAction) -> ClickHandler,
) -> Div {
    let action = |suffix: &str, label: &'static str, build: QuestionBuild| {
        button(
            ButtonKind::Secondary,
            multiplan_question_button_id(&view.id, suffix),
            label,
            true,
            on_action(build(view.id.clone())),
        )
    };
    let (answer, reopen, resolve) = (view.can_answer, view.can_reopen, view.can_resolve);
    let actions: [(bool, &str, &'static str, QuestionBuild); 4] = [
        (answer, MULTIPLAN_ANSWER_ID, copy::MULTIPLAN_ANSWER_ACTION, QuestionAction::Answer),
        (reopen, MULTIPLAN_REOPEN_ID, copy::MULTIPLAN_REOPEN_ACTION, QuestionAction::Reopen),
        (resolve, MULTIPLAN_ACCEPT_ID, copy::MULTIPLAN_ACCEPT_ACTION, QuestionAction::Accept),
        (resolve, MULTIPLAN_DISMISS_ID, copy::MULTIPLAN_DISMISS_ACTION, QuestionAction::Dismiss),
    ];
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(labelled_pill(view.prompt.clone(), &view.pill))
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
                    handler,
                )
            }))
        }))
        .child(
            div().flex().flex_wrap().items_center().gap_2().children(
                actions
                    .into_iter()
                    .filter(|(shown, ..)| *shown)
                    .map(|(_, id, label, build)| action(id, label, build)),
            ),
        )
}

fn group<T>(
    title: &'static str,
    empty: &'static str,
    items: &[T],
    render: impl Fn(&T) -> Div,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(title))
        .children(items.is_empty().then(|| muted_text(empty)))
        .children(items.iter().map(render))
}

fn ask_form(
    ask: &AskDraft,
    enabled: bool,
    on_ask: &dyn Fn(AskAction) -> ClickHandler,
    on_edit: &dyn Fn(AskField) -> TextEditHandler,
) -> Div {
    let field =
        |id, text: &str, placeholder, which| text_input(id, text, placeholder, on_edit(which));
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
            on_ask(AskAction::Submit),
        ))
}

pub fn multiplan_panel(view: &MultiplanPanelView, handlers: PanelHandlers<'_>) -> Div {
    let PanelHandlers { on_action, on_ask, on_ask_edit, on_note, on_mark_read, on_repository } =
        handlers;
    let toggle_ask = on_ask(AskAction::Toggle);
    let render_question = |item: &MultiplanQuestionView| question(item, on_action);
    div()
        .debug_selector(|| MULTIPLAN_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(
            inline_row()
                .child(section_title(view.heading.clone()))
                .child(badge(view.read.label.clone(), view.read.tone)),
        )
        .children(view.repository.as_ref().map(|notice| {
            inline_row().child(badge(notice.pill.label.clone(), notice.pill.tone)).child(button(
                ButtonKind::Secondary,
                MULTIPLAN_REPOSITORY_ACTION_ID,
                notice.action.label(),
                true,
                on_repository,
            ))
        }))
        .child(group(
            copy::MULTIPLAN_VERIFICATION,
            copy::MULTIPLAN_NO_CHECKS,
            &view.checks,
            verify_check,
        ))
        .child(group(
            copy::MULTIPLAN_PANEL_OPEN,
            copy::MULTIPLAN_NO_OPEN,
            &view.open,
            render_question,
        ))
        .children((!view.open.is_empty()).then(|| {
            text_input(MULTIPLAN_NOTE_ID, &view.note, copy::MULTIPLAN_NOTE_PLACEHOLDER, on_note)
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
            toggle_ask,
        ))
        .children(view.ask.as_ref().map(|ask| ask_form(ask, view.can_ask, on_ask, on_ask_edit)))
        .child(group(
            copy::MULTIPLAN_PANEL_ANSWERED,
            copy::MULTIPLAN_NO_ANSWERED,
            &view.answered,
            render_question,
        ))
        .child(group(
            copy::MULTIPLAN_PANEL_SUGGESTIONS,
            copy::MULTIPLAN_NO_SUGGESTIONS,
            &view.suggested,
            render_question,
        ))
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_MARK_READ_ID,
            copy::MULTIPLAN_MARK_READ_ACTION,
            view.can_mark_read,
            on_mark_read,
        ))
}
