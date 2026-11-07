use gpui::{
    AsyncApp, ClickEvent, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::atoms::action_button;
use crate::copy;
use crate::element_ids::{
    MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR, MESSAGE_TOAST_SELECTOR, message_entry_selector,
    toast_dismiss_id,
};
use crate::theme;

pub fn deliver_from_task(
    messages: &Entity<MessageCentre>,
    summary: impl Into<SharedString>,
    detail: Option<String>,
    cx: &mut AsyncApp,
) {
    messages.update(cx, |messages, cx| messages.push(summary, detail, cx));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    SyncFailed,
    TargetListingFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageKey {
    pub group: String,
    pub kind: MessageKind,
    pub code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: u64,
    pub summary: SharedString,
    pub detail: Option<SharedString>,
    pub key: Option<MessageKey>,
}

pub struct MessageCentre {
    entries: Vec<Message>,
    toast: Option<u64>,
    next_id: u64,
}

impl MessageCentre {
    pub fn new() -> Self {
        Self { entries: Vec::new(), toast: None, next_id: 0 }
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
        let id = self.insert(summary.into(), detail, None);
        self.toast = Some(id);
        cx.notify();
    }

    pub fn push_keyed(
        &mut self,
        key: MessageKey,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.entries.iter().any(|message| message.key.as_ref() == Some(&key)) {
            return;
        }
        self.insert(summary.into(), detail, Some(key));
        cx.notify();
    }

    pub fn dismiss_group(&mut self, group: &str, cx: &mut Context<Self>) {
        self.entries.retain(|message| message.key.as_ref().is_none_or(|key| key.group != group));
        cx.notify();
    }

    fn insert(
        &mut self,
        summary: SharedString,
        detail: Option<String>,
        key: Option<MessageKey>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(Message { id, summary, detail: detail.map(SharedString::from), key });
        id
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = None;
        cx.notify();
    }

    fn toast_card(message: &Message, cx: &mut Context<Self>) -> Div {
        let id = message.id;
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
            .child(action_button(
                toast_dismiss_id(id),
                copy::DISMISS,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss_toast(cx)),
            ))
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
        let list = self.entries.iter().rev().map(Self::entry_row).collect::<Vec<_>>();
        let empty = list.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(toast.map(|message| Self::toast_card(&message, cx)))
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
