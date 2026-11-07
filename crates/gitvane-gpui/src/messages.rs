use std::rc::Rc;

use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window,
    div, px, rgb,
};

use crate::atoms::action_button;
use crate::copy;
use crate::element_ids::{
    MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR, MESSAGE_TOAST_SELECTOR, TOAST_ACTION_ID,
    message_entry_selector, toast_action_selector, toast_dismiss_id,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastTone {
    Failure,
    Success,
}

#[derive(Clone)]
struct Toast {
    id: u64,
    summary: SharedString,
    tone: ToastTone,
    action: Option<ToastAction>,
}

pub struct MessageCentre {
    entries: Vec<Message>,
    toasts: Vec<Toast>,
    next_id: u64,
}

impl MessageCentre {
    pub fn new() -> Self {
        Self { entries: Vec::new(), toasts: Vec::new(), next_id: 0 }
    }

    pub fn entries(&self) -> &[Message] {
        &self.entries
    }

    pub fn toast_summaries(&self) -> Vec<SharedString> {
        self.toasts.iter().map(|toast| toast.summary.clone()).collect()
    }

    fn show(&mut self, toast: Toast, cx: &mut Context<Self>) {
        let id = toast.id;
        let lifetime = match toast.tone {
            ToastTone::Failure => theme::TOAST_ERROR_DURATION,
            ToastTone::Success => theme::TOAST_SUCCESS_DURATION,
        };
        self.toasts.push(toast);
        let overflow = self.toasts.len().saturating_sub(theme::TOAST_QUEUE_LIMIT);
        self.toasts.drain(..overflow);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(lifetime).await;
            if let Some(centre) = this.upgrade() {
                centre.update(cx, |centre, cx| centre.dismiss_toast(id, cx));
            }
        })
        .detach();
    }

    fn next_toast_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn push(
        &mut self,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let summary = summary.into();
        let id = self.insert(summary.clone(), detail, None);
        self.show(Toast { id, summary, tone: ToastTone::Failure, action: None }, cx);
        cx.notify();
    }

    pub fn confirm_with_action(
        &mut self,
        summary: impl Into<SharedString>,
        action: ToastAction,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_toast_id();
        self.show(
            Toast { id, summary: summary.into(), tone: ToastTone::Success, action: Some(action) },
            cx,
        );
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
        let summary = summary.into();
        let id = self.insert(summary.clone(), detail, Some(key));
        self.show(Toast { id, summary, tone: ToastTone::Failure, action: None }, cx);
        cx.notify();
    }

    pub fn dismiss_group(&mut self, group: &str, cx: &mut Context<Self>) {
        let dismissed = self
            .entries
            .iter()
            .filter(|message| message.key.as_ref().is_some_and(|key| key.group == group))
            .map(|message| message.id)
            .collect::<Vec<_>>();
        self.entries.retain(|message| !dismissed.contains(&message.id));
        self.toasts.retain(|toast| !dismissed.contains(&toast.id));
        cx.notify();
    }

    fn insert(
        &mut self,
        summary: SharedString,
        detail: Option<String>,
        key: Option<MessageKey>,
    ) -> u64 {
        let id = self.next_toast_id();
        self.entries.push(Message { id, summary, detail: detail.map(SharedString::from), key });
        id
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        cx.notify();
    }

    fn toast_card(toast: Toast, cx: &mut Context<Self>) -> Div {
        let id = toast.id;
        let border = match toast.tone {
            ToastTone::Failure => theme::DANGER,
            ToastTone::Success => theme::BORDER,
        };
        let action = toast.action.map(|action| {
            let handler = action.handler.clone();
            div().debug_selector(move || toast_action_selector(id)).child(action_button(
                (TOAST_ACTION_ID, id as usize),
                action.label,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    handler(window, cx);
                    this.dismiss_toast(id, cx);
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
            .border_color(rgb(border))
            .bg(rgb(theme::SURFACE_RAISED))
            .child(div().child(toast.summary))
            .child(div().flex().gap_2().children(action).child(action_button(
                toast_dismiss_id(id),
                copy::DISMISS,
                true,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_toast(id, cx)),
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
        let hidden = self.toasts.len().saturating_sub(theme::TOAST_VISIBLE_LIMIT);
        let toasts = self.toasts[hidden..].to_vec();
        let list = self.entries.iter().rev().map(Self::entry_row).collect::<Vec<_>>();
        let empty = list.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(toasts.into_iter().map(|toast| Self::toast_card(toast, cx)))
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
