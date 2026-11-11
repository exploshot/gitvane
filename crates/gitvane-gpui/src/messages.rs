use std::rc::Rc;
use std::time::SystemTime;

use gpui::{
    App, AsyncApp, ClickEvent, ClipboardItem, Context, Div, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity, Window, div, px, rgb,
};

use crate::atoms::action_button;
use crate::copy;
use crate::element_ids::{
    MESSAGE_TOAST_SELECTOR, TOAST_ACTION_ID, toast_action_selector, toast_dismiss_id,
};
use crate::theme;

const CLIPBOARD_GROUP: &str = "clipboard";
pub const MESSAGES_TARGET: &str = "gitvane::messages";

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
    ProfileWriterRefreshFailed,
    ProfileWriterTransition,
    CopyUnavailable,
    WindowBoundsSaveFailed,
    SettingsInvalid,
    SettingsFailed,
    RepositoryTagsFailed,
    RepositoryWorktreesFailed,
    RepositorySubmodulesFailed,
    RepositorySubtreesFailed,
    RemoteWorkerProfilesFailed,
    RemoteWorkerAcknowledgeFailed,
    CouplingWarning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageKey {
    pub group: String,
    pub kind: MessageKind,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageSeverity {
    Error,
    Warning,
    Info,
}

impl MessageSeverity {
    pub const ALL: [Self; 3] = [Self::Error, Self::Warning, Self::Info];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }

    fn toast_tone(self) -> ToastTone {
        match self {
            Self::Error | Self::Warning => ToastTone::Failure,
            Self::Info => ToastTone::Success,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: u64,
    pub severity: MessageSeverity,
    pub at: SystemTime,
    pub summary: SharedString,
    pub detail: Option<SharedString>,
    pub key: Option<MessageKey>,
    pub action: Option<ToastAction>,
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

    pub fn label(&self) -> &'static str {
        self.label
    }

    pub fn run(&self, window: &mut Window, cx: &mut App) {
        (self.handler)(window, cx);
    }
}

impl std::fmt::Debug for ToastAction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ToastAction").field("label", &self.label).finish()
    }
}

impl PartialEq for ToastAction {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
            && std::ptr::addr_eq(Rc::as_ptr(&self.handler), Rc::as_ptr(&other.handler))
    }
}

impl Eq for ToastAction {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastTone {
    Failure,
    Success,
}

#[derive(Clone)]
struct Toast {
    id: u64,
    entries: Vec<u64>,
    summary: SharedString,
    tone: ToastTone,
    action: Option<ToastAction>,
    count: usize,
}

impl Toast {
    fn repeats(&self, other: &Self) -> bool {
        self.summary == other.summary
            && self.tone == other.tone
            && self.action.is_none()
            && other.action.is_none()
    }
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

    pub fn watermark(&self) -> u64 {
        self.next_id
    }

    pub fn toast_summaries(&self) -> Vec<SharedString> {
        self.toasts.iter().map(|toast| toast.summary.clone()).collect()
    }

    pub fn toast_counts(&self) -> Vec<usize> {
        self.toasts.iter().map(|toast| toast.count).collect()
    }

    fn show(&mut self, mut toast: Toast, cx: &mut Context<Self>) {
        if let Some(position) = self.toasts.iter().position(|shown| shown.repeats(&toast)) {
            let repeated = self.toasts.remove(position);
            toast.count = repeated.count + 1;
            toast.entries.extend(repeated.entries);
        }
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
        self.push_severity(MessageSeverity::Error, summary, detail, None, cx);
    }

    pub fn push_severity(
        &mut self,
        severity: MessageSeverity,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let summary = summary.into();
        let id = self.insert(severity, summary.clone(), detail, None, action.clone());
        self.show(
            Toast { id, entries: vec![id], summary, tone: severity.toast_tone(), action, count: 1 },
            cx,
        );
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
            Toast {
                id,
                entries: Vec::new(),
                summary: summary.into(),
                tone: ToastTone::Success,
                action: Some(action),
                count: 1,
            },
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
        self.push_keyed_severity(key, MessageSeverity::Error, summary, detail, cx);
    }

    pub fn push_keyed_severity(
        &mut self,
        key: MessageKey,
        severity: MessageSeverity,
        summary: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.entries.iter().any(|message| message.key.as_ref() == Some(&key)) {
            return;
        }
        let summary = summary.into();
        let id = self.insert(severity, summary.clone(), detail, Some(key), None);
        self.show(
            Toast {
                id,
                entries: vec![id],
                summary,
                tone: severity.toast_tone(),
                action: None,
                count: 1,
            },
            cx,
        );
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
        self.forget_toast_entries(&dismissed);
        cx.notify();
    }

    pub fn dismiss_key(&mut self, key: &MessageKey, cx: &mut Context<Self>) {
        let dismissed = self
            .entries
            .iter()
            .filter(|message| message.key.as_ref() == Some(key))
            .map(|message| message.id)
            .collect::<Vec<_>>();
        self.entries.retain(|message| !dismissed.contains(&message.id));
        self.forget_toast_entries(&dismissed);
        cx.notify();
    }

    fn forget_toast_entries(&mut self, ids: &[u64]) {
        self.toasts.retain_mut(|toast| {
            let tracked = toast.entries.len();
            toast.entries.retain(|id| !ids.contains(id));
            if tracked > 0 {
                toast.count = toast.entries.len();
            }
            tracked == 0 || !toast.entries.is_empty()
        });
    }

    fn insert(
        &mut self,
        severity: MessageSeverity,
        summary: SharedString,
        detail: Option<String>,
        key: Option<MessageKey>,
        action: Option<ToastAction>,
    ) -> u64 {
        macro_rules! log_message {
            ($level:expr) => {
                tracing::event!(
                    target: MESSAGES_TARGET,
                    $level,
                    severity = severity.slug(),
                    summary = %summary,
                    detail = detail.as_deref()
                )
            };
        }
        match severity {
            MessageSeverity::Error => log_message!(tracing::Level::ERROR),
            MessageSeverity::Warning => log_message!(tracing::Level::WARN),
            MessageSeverity::Info => log_message!(tracing::Level::INFO),
        }
        let id = self.next_toast_id();
        self.entries.push(Message {
            id,
            severity,
            at: SystemTime::now(),
            summary,
            detail: detail.map(SharedString::from),
            key,
            action,
        });
        self.evict_notices();
        id
    }

    fn evict_notices(&mut self) {
        let is_notice =
            |message: &Message| message.severity != MessageSeverity::Error && message.key.is_none();
        let excess = self.entries.iter().filter(|message| is_notice(message)).count();
        let mut remaining = excess.saturating_sub(theme::MESSAGE_LIMIT);
        self.entries.retain(|message| {
            let evict = remaining > 0 && is_notice(message);
            if evict {
                remaining -= 1;
            }
            !evict
        });
    }

    pub fn dismiss_entries(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        self.entries.retain(|message| !ids.contains(&message.id));
        self.forget_toast_entries(ids);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.entries.clear();
        self.toasts.clear();
        cx.notify();
    }

    pub fn copy_detail(&mut self, id: u64, cx: &mut Context<Self>) {
        let key = MessageKey {
            group: CLIPBOARD_GROUP.to_owned(),
            kind: MessageKind::CopyUnavailable,
            code: None,
        };
        let text =
            self.entries.iter().find(|message| message.id == id).map(|message| {
                match &message.detail {
                    Some(detail) => detail.clone(),
                    None => message.summary.clone(),
                }
            });
        match text {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                self.dismiss_group(CLIPBOARD_GROUP, cx);
            }
            None => self.push_keyed(key, copy::COPY_UNAVAILABLE, None, cx),
        }
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        cx.notify();
    }

    fn toast_card(toast: Toast, cx: &mut Context<Self>) -> Div {
        let id = toast.id;
        let border = match toast.tone {
            ToastTone::Failure => theme::palette().danger,
            ToastTone::Success => theme::palette().border,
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
            .bg(rgb(theme::palette().surface_raised))
            .child(div().child(toast.summary))
            .children((toast.count > 1).then(|| {
                div().child(SharedString::from(format!("{}{}", toast.count, copy::REPEAT_SUFFIX)))
            }))
            .child(div().flex().gap_2().children(action).child(action_button(
                toast_dismiss_id(id),
                copy::DISMISS,
                true,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_toast(id, cx)),
            )))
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
        div()
            .absolute()
            .bottom(px(theme::TOAST_BOTTOM_OFFSET_PX))
            .right(px(theme::TOAST_RIGHT_OFFSET_PX))
            .flex()
            .flex_col()
            .gap_2()
            .children(toasts.into_iter().map(|toast| Self::toast_card(toast, cx)))
    }
}
