use std::rc::Rc;

use gitvane_core::agent_run_choice_copy::{
    AGENT_RUN_CHOICE_MICROVM_TEXT, AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
    AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT,
};
use shared_types::RepositoryAgentChoice;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, action_press, action_press_if, button,
    muted_text, secondary_button, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    AGENT_ACCESS_DOCS_ID, AGENT_ACCESS_MODAL_BODY_ID, AGENT_ACCESS_MODAL_CANCEL_ID,
    AGENT_ACCESS_MODAL_CONFIRM_ID,
};
use crate::model::{AgentRunAction, StartAnswer};
use crate::molecules::radio_row;
use crate::theme;
use gpui_base::v_flex;

use super::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};

pub struct AgentAccessOption {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub answer: StartAnswer,
}

pub const fn repository_access_options(ids: [&'static str; 3]) -> [AgentAccessOption; 3] {
    [
        AgentAccessOption {
            id: ids[0],
            label: copy::AGENT_ACCESS_ON_THIS_COMPUTER_LABEL,
            detail: AGENT_RUN_CHOICE_THIS_COMPUTER_TEXT,
            answer: StartAnswer::Access(RepositoryAgentChoice::OnThisComputer),
        },
        AgentAccessOption {
            id: ids[1],
            label: copy::AGENT_ACCESS_IN_MICRO_VM_LABEL,
            detail: AGENT_RUN_CHOICE_MICROVM_TEXT,
            answer: StartAnswer::Access(RepositoryAgentChoice::InMicroVm),
        },
        AgentAccessOption {
            id: ids[2],
            label: copy::AGENT_ACCESS_NOT_ALLOWED_LABEL,
            detail: AGENT_RUN_CHOICE_NOT_ALLOWED_TEXT,
            answer: StartAnswer::Access(RepositoryAgentChoice::NotAllowed),
        },
    ]
}

pub struct AgentAccessModal<'a> {
    pub selector: &'static str,
    pub title: &'static str,
    pub body: Option<String>,
    pub options: &'a [AgentAccessOption],
    pub picked: Option<StartAnswer>,
    pub confirm_label: &'static str,
    pub can_confirm: bool,
    pub focus: &'a FocusHandle,
    pub documented: bool,
}

pub fn agent_access_modal(
    question: AgentAccessModal<'_>,
    on_action: &ActionHandler<AgentRunAction>,
) -> AnyElement {
    let escape = Rc::clone(on_action);
    let pick = Rc::clone(on_action);
    let on_pick: ActionHandler<StartAnswer> =
        Rc::new(move |answer, cx| pick(AgentRunAction::PickStartAnswer(answer), cx));
    let footer = modal_footer()
        .child(div().flex_1().flex().children(question.documented.then(|| {
            text_action(
                AGENT_ACCESS_DOCS_ID,
                copy::AGENT_ACCESS_DOCS_LINK,
                action_press(on_action, AgentRunAction::OpenAgentsDocs),
            )
        })))
        .child(secondary_button(
            AGENT_ACCESS_MODAL_CANCEL_ID,
            copy::CANCEL,
            action_click(on_action, AgentRunAction::CancelStartQuestion),
        ))
        .child(button(
            ButtonKind::Primary,
            AGENT_ACCESS_MODAL_CONFIRM_ID,
            question.confirm_label,
            action_press_if(question.can_confirm, on_action, AgentRunAction::ConfirmStartAnswer),
        ));
    modal_shell(
        &ModalShell {
            selector: question.selector,
            width_px: theme::AGENT_ACCESS_MODAL_WIDTH_PX,
            height_px: theme::AGENT_ACCESS_MODAL_HEIGHT_PX,
            focus: question.focus,
        },
        ModalSections {
            header: modal_bar().child(section_title(question.title)),
            toolbar: div(),
            body: agent_access_body(question.body, question.options, question.picked, &on_pick),
            footer,
        },
        move |_: &KeyDownEvent, _, cx| escape(AgentRunAction::CancelStartQuestion, cx),
    )
}

pub fn agent_access_body(
    sentence: Option<String>,
    options: &[AgentAccessOption],
    picked: Option<StartAnswer>,
    on_pick: &ActionHandler<StartAnswer>,
) -> Div {
    let content = layout::column(layout::NORMAL).p_3().children(sentence.map(muted_text)).children(
        options.iter().map(|option| {
            let on_this_computer =
                option.answer == StartAnswer::Access(RepositoryAgentChoice::OnThisComputer);
            let detail = match (on_this_computer, option.detail.is_empty()) {
                (true, _) => Some(SharedString::from(format!(
                    "{} {}",
                    option.detail,
                    copy::AGENT_ACCESS_HOST_TERMINAL_NOTE
                ))),
                (false, true) => None,
                (false, false) => Some(SharedString::from(option.detail)),
            };
            radio_row(
                option.id.into(),
                option.label,
                detail,
                picked == Some(option.answer),
                Box::new(action_click(on_pick, option.answer)),
            )
        }),
    );
    v_flex()
        .flex_1()
        .min_h_0()
        .child(content.flex_1().min_h_0().scroll_y(AGENT_ACCESS_MODAL_BODY_ID))
}
