use std::rc::Rc;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, KeyDownEvent, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, ScrollRegion, action_press, button,
    icon_button, muted_text, section_title,
};
use crate::element_ids::{AGENT_ACCESS_MODAL_BODY_ID, AGENT_ACCESS_MODAL_CLOSE_ID};
use crate::theme;
use gpui_base::v_flex;

use super::{ModalSections, ModalShell, modal_bar, modal_shell};

pub struct AgentAccessOption<A> {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub action: A,
}

pub struct AgentAccessModal<'a, A> {
    pub selector: &'static str,
    pub title: &'static str,
    pub body: Option<SharedString>,
    pub options: &'a [AgentAccessOption<A>],
    pub close_label: &'static str,
    pub focus: &'a FocusHandle,
}

pub fn agent_access_modal<A: Clone + 'static>(
    props: AgentAccessModal<'_, A>,
    on_action: &ActionHandler<A>,
    on_cancel: A,
) -> AnyElement {
    let escape = Rc::clone(on_action);
    let escaped = on_cancel.clone();
    modal_shell(
        &ModalShell {
            selector: props.selector,
            width_px: theme::AGENT_ACCESS_MODAL_WIDTH_PX,
            height_px: theme::AGENT_ACCESS_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: header(props.title, props.close_label, on_action, on_cancel.clone()),
            toolbar: div(),
            body: body(props.body, props.options, on_action),
            footer: div(),
        },
        move |_: &KeyDownEvent, _, cx| escape(escaped.clone(), cx),
    )
}

fn header<A: Clone + 'static>(
    title: &'static str,
    close_label: &'static str,
    on_action: &ActionHandler<A>,
    cancel: A,
) -> Div {
    modal_bar().child(section_title(title)).child(div().flex_1()).child(icon_button(
        AGENT_ACCESS_MODAL_CLOSE_ID,
        IconName::X,
        close_label,
        IconButtonKind::Chrome,
        action_press(on_action, cancel),
    ))
}

pub fn agent_access_option_row<A: Clone + 'static>(
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    selected: bool,
    action: A,
    on_action: &ActionHandler<A>,
) -> Div {
    let kind = if selected { ButtonKind::Pressed } else { ButtonKind::Secondary };
    layout::column(layout::COMPACT)
        .child(button(kind, id, label, action_press(on_action, action)))
        .children((!detail.is_empty()).then(|| muted_text(detail)))
}

fn body<A: Clone + 'static>(
    sentence: Option<SharedString>,
    options: &[AgentAccessOption<A>],
    on_action: &ActionHandler<A>,
) -> Div {
    let content = layout::column(layout::NORMAL).p_3().children(sentence.map(muted_text)).children(
        options.iter().map(|option| {
            agent_access_option_row(
                option.id,
                option.label,
                option.detail,
                false,
                option.action.clone(),
                on_action,
            )
        }),
    );
    v_flex()
        .flex_1()
        .min_h_0()
        .child(content.flex_1().min_h_0().scroll_y(AGENT_ACCESS_MODAL_BODY_ID))
}
