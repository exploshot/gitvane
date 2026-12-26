use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, ClipboardItem, Div, SharedString, Window, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, IconButtonKind, IconName, TextEditHandler, badge,
    button, icon_button, inline_row, meta_text, mono_text, muted_text, press, press_if,
    secondary_button, section_title, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_ACCEPT_ID, MULTIPLAN_AGENT_QUESTIONS_TOGGLE_ID, MULTIPLAN_ANSWER_ID,
    MULTIPLAN_APPROVAL_SELECTOR, MULTIPLAN_APPROVE_ID, MULTIPLAN_ASK_ID, MULTIPLAN_ASK_OPTIONS_ID,
    MULTIPLAN_ASK_PROMPT_ID, MULTIPLAN_ASK_SUBMIT_ID, MULTIPLAN_CLOSE_ID, MULTIPLAN_CONFIRM_ID,
    MULTIPLAN_DEPENDS_LINK_PREFIX, MULTIPLAN_DISMISS_ID, MULTIPLAN_DRAFT_ID,
    MULTIPLAN_HINT_SELECTOR, MULTIPLAN_NEXT_ID, MULTIPLAN_NOTE_ID, MULTIPLAN_OPEN_PR_ID,
    MULTIPLAN_PANEL_BRANCH_SELECTOR, MULTIPLAN_PANEL_SELECTOR, MULTIPLAN_PREVIOUS_ID,
    MULTIPLAN_REOPEN_ID, MULTIPLAN_REPOSITORY_ACTION_ID, MULTIPLAN_START_ID,
    MULTIPLAN_SUMMARY_SELECTOR, MULTIPLAN_UNBLOCKS_LINK_PREFIX, detail_hash_copy_selector,
    multiplan_question_button_id, prefixed_id,
};
use crate::model::{
    AskAction, AskDraft, AskField, MultiplanAction, MultiplanApprovalView, MultiplanCheckView,
    MultiplanDetailState, MultiplanPanelView, MultiplanQuestionView, MultiplanSummaryView,
    MultiplanTab, QuestionAction,
};
use crate::molecules::{copy_button, identified_branch_chip, radio_row};
use crate::organisms::multiplan_edit::{WaitLinks, card_editor, step_editor};
use crate::organisms::{DetailPlacement, detail_frame, pull_request_detail_empty};
use crate::theme;
use gpui_base::v_flex;

pub struct PanelHandlers<'a> {
    pub on_action: &'a dyn Fn(QuestionAction) -> ClickHandler,
    pub on_ask: &'a dyn Fn(AskAction) -> ClickHandler,
    pub on_ask_edit: &'a dyn Fn(AskField) -> TextEditHandler,
    pub on_note: &'a dyn Fn(&str) -> TextEditHandler,
    pub on_confirm: ClickHandler,
    pub on_toggle_agent_questions: ClickHandler,
    pub on_approve: ClickHandler,
    pub on_start: ClickHandler,
    pub on_open_pr: ClickHandler,
    pub draft_pr: bool,
    pub on_toggle_draft_pr: ClickHandler,
    pub on_copy_hash: ClickHandler,
}

pub struct MultiplanDetailHandlers<'a> {
    pub on_pick: &'a dyn Fn(&str) -> ClickHandler,
    pub on_close: ClickHandler,
    pub on_repository: ClickHandler,
    pub on_action: &'a ActionHandler<MultiplanAction>,
    pub panel: PanelHandlers<'a>,
}

type QuestionBuild = fn(String) -> QuestionAction;

fn check_row(view: &MultiplanCheckView) -> Div {
    layout::column(layout::COMPACT)
        .child(
            inline_row()
                .child(
                    layout::flexible()
                        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
                        .child(view.label.clone()),
                )
                .children(view.location.as_ref().map(|at| badge(at.label.clone(), at.tone)))
                .child(badge(view.outcome.label.clone(), view.outcome.tone)),
        )
        .children(view.evidence.clone().map(muted_text))
}

fn question(
    view: &MultiplanQuestionView,
    on_action: &dyn Fn(QuestionAction) -> ClickHandler,
    on_note: &dyn Fn(&str) -> TextEditHandler,
) -> Div {
    let action = |suffix: &str, label: &'static str, build: QuestionBuild| {
        secondary_button(
            multiplan_question_button_id(&view.id, suffix),
            label,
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
    layout::column(layout::COMPACT)
        .child(
            inline_row()
                .child(meta_text(view.prompt.clone()))
                .child(badge(view.pill.label.clone(), view.pill.tone)),
        )
        .children(view.hint.clone().map(muted_text))
        .children(view.answer.clone().map(meta_text))
        .children(view.note.clone().map(muted_text))
        .children(view.options.iter().filter(|_| view.choosable).map(|option| {
            radio_row(
                multiplan_question_button_id(&view.id, &option.id),
                option.label.clone(),
                None,
                option.chosen,
                on_action(QuestionAction::Choose {
                    question: view.id.clone(),
                    option: option.id.clone(),
                }),
            )
        }))
        .children(view.choosable.then(|| {
            text_input(
                multiplan_question_button_id(&view.id, MULTIPLAN_NOTE_ID),
                &view.draft,
                copy::MULTIPLAN_NOTE_PLACEHOLDER,
                on_note(&view.id),
            )
            .multiline(theme::MULTIPLAN_NOTE_MIN_HEIGHT_PX)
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

fn group<T>(title: &'static str, items: &[T], render: impl Fn(&T) -> Div) -> Option<Div> {
    (!items.is_empty()).then(|| {
        layout::column(layout::NORMAL)
            .child(section_title(title))
            .children(items.iter().map(render))
    })
}

fn ask_form(
    ask: &AskDraft,
    enabled: bool,
    on_ask: &dyn Fn(AskAction) -> ClickHandler,
    on_edit: &dyn Fn(AskField) -> TextEditHandler,
) -> Div {
    let field =
        |id, text: &str, placeholder, which| text_input(id, text, placeholder, on_edit(which));
    layout::column(layout::NORMAL)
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
            .multiline(theme::MULTIPLAN_NOTE_MIN_HEIGHT_PX),
        )
        .child(button(
            ButtonKind::Secondary,
            MULTIPLAN_ASK_SUBMIT_ID,
            copy::MULTIPLAN_ASK_SUBMIT_ACTION,
            press_if(enabled, on_ask(AskAction::Submit)),
        ))
}

fn agent_questions_toggle(panel: &MultiplanPanelView, on_toggle: ClickHandler) -> Div {
    layout::column(layout::COMPACT).child(meta_text(copy::MULTIPLAN_AGENT_QUESTIONS_TOGGLE)).child(
        inline_row()
            .child(toggle(
                MULTIPLAN_AGENT_QUESTIONS_TOGGLE_ID,
                panel.agent_questions_enabled,
                panel.can_toggle_agent_questions.then_some(on_toggle),
            ))
            .child(muted_text(copy::MULTIPLAN_AGENT_QUESTIONS_HINT)),
    )
}

fn content_hash(hash: &str, copied: bool, on_copy: ClickHandler) -> Div {
    let full = hash.to_owned();
    let copy_hash = move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
        cx.write_to_clipboard(ClipboardItem::new_string(full.clone()));
        on_copy(event, window, cx);
    };
    let short: String = hash.chars().take(theme::CONTENT_HASH_LEN).collect();
    inline_row()
        .child(muted_text(copy::MULTIPLAN_CONTENT_HASH))
        .child(mono_text(short, theme::palette().text_secondary))
        .child(copy_button(
            SharedString::from(detail_hash_copy_selector(hash)),
            copy::MULTIPLAN_CONTENT_HASH_COPY.to_owned(),
            if copied { IconName::Check } else { IconName::Copy },
            copy_hash,
        ))
}

fn summary(view: &MultiplanSummaryView, copied: bool, on_copy: ClickHandler) -> Div {
    div()
        .debug_selector(|| MULTIPLAN_SUMMARY_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(inline_row().child(badge(view.pill.label.clone(), view.pill.tone)))
        .child(muted_text(format!("{} {}", copy::MULTIPLAN_REVISION, view.revision)))
        .child(content_hash(&view.content_hash, copied, on_copy))
        .child(meta_text(copy::MULTIPLAN_DECISION_SUMMARY))
        .children(view.decisions.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_DECISIONS)))
        .children(view.decisions.iter().map(|decision| {
            let answer = match &decision.answer {
                Some(label) => label.as_str(),
                None => copy::MULTIPLAN_UNANSWERED,
            };
            v_flex()
                .child(muted_text(decision.prompt.clone()))
                .child(meta_text(answer.to_owned()))
                .children(decision.note.clone().map(muted_text))
        }))
}

fn reason(view: &MultiplanApprovalView) -> Option<Div> {
    view.reason.clone().map(|reason| {
        div().debug_selector(|| MULTIPLAN_HINT_SELECTOR.to_owned()).child(muted_text(reason))
    })
}

fn links(
    title: &'static str,
    prefix: &str,
    items: &[(String, String)],
    on_pick: &dyn Fn(&str) -> ClickHandler,
) -> Option<Div> {
    (!items.is_empty()).then(|| {
        inline_row().flex_wrap().child(muted_text(title)).children(items.iter().map(|(id, key)| {
            button(ButtonKind::Ghost, prefixed_id(prefix, id), key.clone(), press(on_pick(id)))
        }))
    })
}

fn state_body(
    panel: &MultiplanPanelView,
    approval: &MultiplanApprovalView,
    handlers: PanelHandlers<'_>,
) -> Div {
    let PanelHandlers {
        on_action,
        on_ask,
        on_ask_edit,
        on_note,
        on_confirm,
        on_toggle_agent_questions,
        on_approve,
        on_start,
        on_open_pr,
        draft_pr,
        on_toggle_draft_pr,
        on_copy_hash,
    } = handlers;
    let state = panel.state;
    let column = layout::column(layout::NORMAL);
    let body = match state {
        MultiplanDetailState::Question => {
            column.children(panel.open.iter().map(|item| question(item, on_action, on_note)))
        }
        MultiplanDetailState::Approval => column
            .debug_selector(|| MULTIPLAN_APPROVAL_SELECTOR.to_owned())
            .children(
                approval
                    .summary
                    .as_ref()
                    .map(|view| summary(view, panel.hash_copied, on_copy_hash)),
            )
            .child(
                inline_row()
                    .child(toggle(
                        MULTIPLAN_CONFIRM_ID,
                        approval.confirmed,
                        approval.can_confirm.then_some(on_confirm),
                    ))
                    .child(muted_text(copy::MULTIPLAN_APPROVAL_CONFIRM)),
            )
            .children(reason(approval))
            .child(button(
                ButtonKind::Primary,
                MULTIPLAN_APPROVE_ID,
                copy::MULTIPLAN_APPROVE_ACTION,
                approval.can_approve.then_some(on_approve),
            )),
        MultiplanDetailState::Verify | MultiplanDetailState::Ready => column,
        MultiplanDetailState::Running => column.child(muted_text(copy::MULTIPLAN_RUNNING)),
    };
    let start_label = match state {
        MultiplanDetailState::Verify => copy::MULTIPLAN_RERUN_ACTION,
        _ => copy::MULTIPLAN_START_ACTION,
    };
    let startable = approval.can_start && state != MultiplanDetailState::Approval;
    body.child(
        inline_row()
            .children(startable.then(|| {
                button(ButtonKind::Primary, MULTIPLAN_START_ID, start_label, Some(on_start))
            }))
            .children(approval.can_open_pr.then(|| {
                inline_row()
                    .child(toggle(MULTIPLAN_DRAFT_ID, draft_pr, Some(on_toggle_draft_pr)))
                    .child(muted_text(copy::NEW_PR_DRAFT))
            }))
            .children(approval.can_open_pr.then(|| {
                button(
                    ButtonKind::Ghost,
                    MULTIPLAN_OPEN_PR_ID,
                    match approval.open_pr_armed {
                        true => copy::MULTIPLAN_OPEN_PR_CONFIRM_ACTION,
                        false => copy::MULTIPLAN_OPEN_PR_ACTION,
                    },
                    Some(on_open_pr),
                )
            }))
            .child(button(
                ButtonKind::Ghost,
                MULTIPLAN_ASK_ID,
                match panel.ask {
                    Some(_) => copy::CANCEL,
                    None => copy::MULTIPLAN_ASK_ACTION,
                },
                press_if(panel.can_ask, on_ask(AskAction::Toggle)),
            )),
    )
    .children(panel.ask.as_ref().map(|ask| ask_form(ask, panel.can_ask, on_ask, on_ask_edit)))
    .child(agent_questions_toggle(panel, on_toggle_agent_questions))
}

pub fn multiplan_detail(
    tab: &MultiplanTab,
    handlers: MultiplanDetailHandlers<'_>,
    color: impl Fn(&str, &str) -> usize,
) -> AnyElement {
    let Some(((approval, panel), [previous, next])) = tab
        .approval()
        .filter(|approval| approval.summary.is_some())
        .zip(tab.panel())
        .zip(tab.neighbours())
    else {
        return pull_request_detail_empty();
    };
    let MultiplanDetailHandlers { on_pick, on_close, on_repository, on_action, panel: actions } =
        handlers;
    let (on_question, on_note) = (actions.on_action, actions.on_note);
    let card = tab.approval_plan().and_then(|id| tab.plan_card(id));
    let waits =
        WaitLinks { prefix: MULTIPLAN_DEPENDS_LINK_PREFIX, open: MultiplanAction::QueueDecide };
    let nav = |id, icon, label, (target, enabled): (String, bool)| {
        icon_button(id, icon, label, IconButtonKind::Compact, press_if(enabled, on_pick(&target)))
    };
    let render_question = |item: &MultiplanQuestionView| question(item, on_question, on_note);
    let toolbar = inline_row()
        .child(layout::flexible().child(section_title(panel.heading.clone())))
        .child(badge(panel.read.label.clone(), panel.read.tone))
        .child(nav(
            MULTIPLAN_PREVIOUS_ID,
            IconName::ChevronUp,
            copy::MULTIPLAN_PANEL_PREVIOUS,
            previous,
        ))
        .child(nav(MULTIPLAN_NEXT_ID, IconName::ChevronDown, copy::MULTIPLAN_PANEL_NEXT, next))
        .child(icon_button(
            MULTIPLAN_CLOSE_ID,
            IconName::X,
            copy::MULTIPLAN_PANEL_CLOSE,
            IconButtonKind::Compact,
            Some(on_close),
        ));
    let body = div()
        .debug_selector(|| MULTIPLAN_PANEL_SELECTOR.to_owned())
        .children(panel.branch.clone().map(|branch| {
            let index = match panel.repository_path.as_deref() {
                Some(path) => color(path, &branch),
                None => theme::branch_color_index(&branch, None),
            };
            inline_row().child(meta_text(copy::MULTIPLAN_WANTS_MERGE)).child(
                identified_branch_chip(MULTIPLAN_PANEL_BRANCH_SELECTOR.to_owned(), (branch, index)),
            )
        }))
        .children(panel.repository.as_ref().map(|notice| {
            inline_row().child(badge(notice.pill.label.clone(), notice.pill.tone)).child(
                secondary_button(
                    MULTIPLAN_REPOSITORY_ACTION_ID,
                    notice.action.label(),
                    on_repository,
                ),
            )
        }))
        .children(card.as_ref().map(|card| card_editor(tab, card, &waits, on_action)))
        .children(
            tab.approval_plan()
                .filter(|id| tab.is_building(id))
                .map(|_| muted_text(copy::MULTIPLAN_BUILDING)),
        )
        .child(match &card {
            Some(card) => step_editor(tab, card, on_action),
            None => div().children(group(copy::MULTIPLAN_STEPS, &panel.steps, check_row)),
        })
        .children(group(copy::MULTIPLAN_VERIFICATION, &panel.checks, check_row))
        .child(state_body(&panel, approval, actions))
        .children(group(copy::MULTIPLAN_PANEL_ANSWERED, &panel.answered, render_question))
        .children(group(copy::MULTIPLAN_PANEL_SUGGESTIONS, &panel.suggested, render_question))
        .children(
            links(
                copy::MULTIPLAN_DEPENDS_ON,
                MULTIPLAN_DEPENDS_LINK_PREFIX,
                &panel.depends_on,
                on_pick,
            )
            .filter(|_| card.is_none()),
        )
        .children(links(
            copy::MULTIPLAN_UNBLOCKS,
            MULTIPLAN_UNBLOCKS_LINK_PREFIX,
            &panel.unblocks,
            on_pick,
        ));
    detail_frame(DetailPlacement::Pane, div().child(toolbar), body).into_any_element()
}
