use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Div, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::atoms::action_button;
use crate::copy;
use crate::element_ids::{
    MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR, MESSAGE_TOAST_SELECTOR, TOAST_ACTION_ID,
    TOAST_ACTION_SELECTOR, message_entry_selector, toast_dismiss_id,
};
use crate::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: u64,
    pub summary: SharedString,
    pub detail: Option<SharedString>,
}

type ToastHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct ToastAction {
    label: &'static str,
    handler: ToastHandler,
}

impl ToastAction {
    pub fn new(label: &'static str, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { label, handler: Rc::new(handler) }
    }
}

pub struct MessageCentre {
    entries: Vec<Message>,
    toast: Option<u64>,
    toast_action: Option<ToastAction>,
    next_id: u64,
}

impl MessageCentre {
    pub fn new() -> Self {
        Self { entries: Vec::new(), toast: None, toast_action: None, next_id: 0 }
    }

    pub fn entries(&self) -> &[Message] {
        &self.entries
    }

    pub fn toast(&self) -> Option<&Message> {
        let id = self.toast?;
        self.entries.iter().find(|message| message.id == id)
    }

    pub fn push(
        &mut self,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(Message {
            id,
            summary: summary.into(),
            detail: detail.map(SharedString::from),
        });
        self.toast = Some(id);
        self.toast_action = None;
        cx.notify();
    }

    pub fn push_with_action(
        &mut self,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        self.push(summary, detail, cx);
        self.toast_action = Some(action);
    }

    pub fn toast_action_label(&self) -> Option<&'static str> {
        self.toast_action.as_ref().map(|action| action.label)
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = None;
        self.toast_action = None;
        cx.notify();
    }

    fn toast_card(message: &Message, action: Option<ToastAction>, cx: &mut Context<Self>) -> Div {
        let id = message.id;
        let action = action.map(|action| {
            let handler = action.handler.clone();
            div().debug_selector(|| TOAST_ACTION_SELECTOR.to_owned()).child(action_button(
                TOAST_ACTION_ID,
                action.label,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    handler(window, cx);
                    this.dismiss_toast(cx);
                }),
            ))
        });
        div()
            .debug_selector(|| MESSAGE_TOAST_SELECTOR.to_owned())
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .w(px(theme::TOAST_WIDTH_PX))
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::DANGER))
            .bg(rgb(theme::SURFACE_RAISED))
            .child(div().child(message.summary.clone()))
            .child(div().flex().gap_2().children(action).child(action_button(
                toast_dismiss_id(id),
                copy::DISMISS,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss_toast(cx)),
            )))
    }

    fn entry_row(message: &Message) -> Div {
        let selector = message_entry_selector(message.id);
        let detail = message.detail.clone();
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .py_1()
            .child(div().child(message.summary.clone()))
            .children(
                detail
                    .map(|detail| div().text_xs().text_color(rgb(theme::TEXT_MUTED)).child(detail)),
            )
    }
}

impl Default for MessageCentre {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for MessageCentre {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toast = self.toast().cloned();
        let action = self.toast_action.clone();
        let list = self.entries.iter().rev().map(Self::entry_row).collect::<Vec<_>>();
        let empty = list.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(toast.map(|message| Self::toast_card(&message, action, cx)))
            .child(
                div()
                    .id(MESSAGE_LIST_ID)
                    .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
                    .flex()
                    .flex_col()
                    .max_h(px(theme::MESSAGE_LIST_MAX_HEIGHT_PX))
                    .overflow_y_scroll()
                    .p_3()
                    .border_t_1()
                    .border_color(rgb(theme::BORDER))
                    .bg(rgb(theme::SURFACE))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(copy::MESSAGES_TITLE),
                    )
                    .children(empty.then(|| div().child(copy::MESSAGES_EMPTY)))
                    .children(list),
            )
    }
}
