use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, Div, Pixels, Point, SharedString, anchored, deferred, div, px, rgb,
};

use crate::atoms::{ActionHandler, action_button, action_click, text_action};
use crate::copy;
use crate::element_ids::{
    CONTEXT_MENU_ID, CONTEXT_MENU_SELECTOR, CONTEXT_PROMPT_CANCEL_ID, CONTEXT_PROMPT_SELECTOR,
    CONTEXT_PROMPT_SUBMIT_ID, context_item_id,
};
use crate::model::{ContextAction, ContextCommand, ContextItem};
use crate::molecules::menu_row;
use crate::theme;

pub type ContextHandler = ActionHandler<ContextAction>;

pub struct ContextMenuView<'a> {
    pub items: &'a [ContextItem],
    pub confirming: Option<ContextCommand>,
    pub position: Point<Pixels>,
}

fn item_label(item: &ContextItem, confirming: Option<ContextCommand>) -> SharedString {
    if confirming == Some(item.command) {
        SharedString::from(format!("{}{}", item.command.label(), copy::MENU_CONFIRM_SUFFIX))
    } else {
        SharedString::from(item.command.label())
    }
}

fn rows(props: &ContextMenuView, on_action: &ContextHandler) -> Div {
    div().flex().flex_col().children(props.items.iter().map(|item| {
        menu_row(
            context_item_id(item.command.slug()),
            item_label(item, props.confirming),
            item.enabled,
            item.command.destructive(),
            action_click(on_action, ContextAction::Activate(item.command)),
        )
    }))
}

fn prompt(field: AnyElement, on_action: &ContextHandler) -> Div {
    div()
        .debug_selector(|| CONTEXT_PROMPT_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .child(field)
        .child(
            div()
                .flex()
                .gap_3()
                .child(action_button(
                    CONTEXT_PROMPT_SUBMIT_ID,
                    copy::PROMPT_SUBMIT,
                    true,
                    action_click(on_action, ContextAction::Submit),
                ))
                .child(text_action(
                    CONTEXT_PROMPT_CANCEL_ID,
                    copy::PROMPT_CANCEL,
                    true,
                    action_click(on_action, ContextAction::Cancel),
                )),
        )
}

pub fn context_menu(
    props: &ContextMenuView,
    prompt_field: Option<AnyElement>,
    on_action: &ContextHandler,
) -> AnyElement {
    let dismiss = std::rc::Rc::clone(on_action);
    let body = match prompt_field {
        Some(field) => prompt(field, on_action),
        None => rows(props, on_action),
    };
    deferred(
        anchored().position(props.position).anchor(Anchor::TopLeft).snap_to_window().child(
            div()
                .id(CONTEXT_MENU_ID)
                .debug_selector(|| CONTEXT_MENU_SELECTOR.to_owned())
                .occlude()
                .w(px(theme::CONTEXT_MENU_WIDTH_PX))
                .bg(rgb(theme::palette().surface_raised))
                .border_1()
                .border_color(rgb(theme::palette().border))
                .py_1()
                .on_mouse_down_out(move |_, _, cx| dismiss(ContextAction::Dismiss, cx))
                .child(body),
        ),
    )
    .with_priority(1)
    .into_any_element()
}
