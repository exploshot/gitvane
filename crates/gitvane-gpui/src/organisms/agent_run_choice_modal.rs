use std::rc::Rc;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, button, muted_text, press_if,
    secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::{
    AGENT_ACCESS_MODAL_BODY_ID, AGENT_ACCESS_MODAL_CANCEL_ID, AGENT_ACCESS_MODAL_CONFIRM_ID,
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

pub struct AgentAccessModal<'a> {
    pub selector: &'static str,
    pub title: &'static str,
    pub body: Option<String>,
    pub options: &'a [AgentAccessOption],
    pub picked: Option<StartAnswer>,
    pub confirm_label: &'static str,
    pub can_confirm: bool,
    pub focus: &'a FocusHandle,
}

pub fn agent_access_modal(
    question: AgentAccessModal<'_>,
    on_action: &ActionHandler<AgentRunAction>,
) -> AnyElement {
    let escape = Rc::clone(on_action);
    let footer = modal_footer()
        .child(div().flex_1())
        .child(secondary_button(
            AGENT_ACCESS_MODAL_CANCEL_ID,
            copy::CANCEL,
            action_click(on_action, AgentRunAction::CancelStartQuestion),
        ))
        .child(button(
            ButtonKind::Primary,
            AGENT_ACCESS_MODAL_CONFIRM_ID,
            question.confirm_label,
            press_if(
                question.can_confirm,
                action_click(on_action, AgentRunAction::ConfirmStartAnswer),
            ),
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
            body: body(question.body, question.options, question.picked, on_action),
            footer,
        },
        move |_: &KeyDownEvent, _, cx| escape(AgentRunAction::CancelStartQuestion, cx),
    )
}

fn body(
    sentence: Option<String>,
    options: &[AgentAccessOption],
    picked: Option<StartAnswer>,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let content = layout::column(layout::NORMAL).p_3().children(sentence.map(muted_text)).children(
        options.iter().map(|option| {
            radio_row(
                option.id.into(),
                option.label,
                (!option.detail.is_empty()).then(|| SharedString::from(option.detail)),
                picked == Some(option.answer),
                Box::new(action_click(on_action, AgentRunAction::PickStartAnswer(option.answer))),
            )
        }),
    );
    v_flex()
        .flex_1()
        .min_h_0()
        .child(content.flex_1().min_h_0().scroll_y(AGENT_ACCESS_MODAL_BODY_ID))
}
