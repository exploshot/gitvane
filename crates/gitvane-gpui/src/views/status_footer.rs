use gpui::prelude::*;
use gpui::{AsyncApp, ClickEvent, Context, Entity, Render, WeakEntity, Window, div};
use shared_errors::Result;
use shared_types::profile_writer::ProfileWriterState;
use workspace_runtime::profile_writer::derive_profile_writer_state;

use crate::copy;
use crate::jobs::BackgroundJobs;
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::molecules::profile_writer_badge;
use crate::organisms::{
    FooterWidgets, StatusBarState, jobs_panel, jobs_trigger, message_list, repository_label,
    status_bar,
};
use crate::runtime::run_on;
use crate::shortcuts::ShortcutRegistry;
use crate::theme;
use crate::views::DashboardView;

const PROFILE_WRITER_GROUP: &str = "profile-writer";

pub struct StatusFooter {
    messages: Entity<MessageCentre>,
    dashboard: Entity<DashboardView>,
    jobs: Entity<BackgroundJobs>,
    registry: ShortcutRegistry,
    profile_writer: Option<ProfileWriterState>,
    messages_open: bool,
    jobs_open: bool,
    shortcuts_open: bool,
    seen_messages: usize,
}

impl StatusFooter {
    pub fn new(
        messages: Entity<MessageCentre>,
        dashboard: Entity<DashboardView>,
        registry: ShortcutRegistry,
        cx: &mut Context<Self>,
    ) -> Self {
        let jobs = dashboard.read(cx).jobs().clone();
        cx.observe(&messages, |_, _, cx| cx.notify()).detach();
        cx.observe(&dashboard, |_, _, cx| cx.notify()).detach();
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        Self {
            messages,
            dashboard,
            jobs,
            registry,
            profile_writer: None,
            messages_open: false,
            jobs_open: false,
            shortcuts_open: false,
            seen_messages: 0,
        }
    }

    pub fn messages_open(&self) -> bool {
        self.messages_open
    }

    pub fn jobs_open(&self) -> bool {
        self.jobs_open
    }

    pub fn shortcuts_open(&self) -> bool {
        self.shortcuts_open
    }

    pub fn registry(&self) -> &ShortcutRegistry {
        &self.registry
    }

    pub fn profile_writer(&self) -> Option<ProfileWriterState> {
        self.profile_writer
    }

    pub fn toggle_messages(&mut self, cx: &mut Context<Self>) {
        self.messages_open = !self.messages_open;
        if self.messages_open {
            self.seen_messages = self.messages.read(cx).entries().len();
        }
        cx.notify();
    }

    pub fn toggle_jobs(&mut self, cx: &mut Context<Self>) {
        self.jobs_open = !self.jobs_open;
        cx.notify();
    }

    pub fn toggle_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.shortcuts_open = !self.shortcuts_open;
        cx.notify();
    }

    pub fn apply_profile_writer(
        &mut self,
        refreshed: Result<ProfileWriterState>,
        cx: &mut Context<Self>,
    ) {
        match refreshed {
            Ok(state) => {
                let changed = self.profile_writer != Some(state);
                self.messages.update(cx, |messages, cx| {
                    messages.dismiss_group(PROFILE_WRITER_GROUP, cx);
                    match state {
                        ProfileWriterState::Unknown { cause } if changed => {
                            messages.push(copy::profile_writer_unknown(cause), None, cx);
                        }
                        _ => {}
                    }
                });
                self.profile_writer = Some(state);
            }
            Err(error) => {
                let key = MessageKey {
                    group: PROFILE_WRITER_GROUP.to_owned(),
                    kind: MessageKind::ProfileWriterRefreshFailed,
                    code: None,
                };
                self.messages.update(cx, |messages, cx| {
                    messages.push_keyed(
                        key,
                        copy::PROFILE_WRITER_REFRESH_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                });
            }
        }
        cx.notify();
    }

    pub fn watch_profile_writer(&mut self, cx: &mut Context<Self>) {
        let handle = self.dashboard.read(cx).runtime_handle();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let refreshed =
                    run_on(&handle, async { Ok(derive_profile_writer_state(None).await) }).await;
                let Some(footer) = this.upgrade() else {
                    return;
                };
                footer.update(cx, |footer, cx| footer.apply_profile_writer(refreshed, cx));
                cx.background_executor().timer(theme::PROFILE_WRITER_POLL_INTERVAL).await;
            }
        })
        .detach();
    }
}

impl Render for StatusFooter {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.messages.read(cx).entries();
        let seen = if self.messages_open { entries.len() } else { self.seen_messages };
        let repository = repository_label(self.dashboard.read(cx).filter().current.as_deref());
        let list = self.messages_open.then(|| message_list(entries));
        let state =
            StatusBarState { repository, unread_messages: entries.len().saturating_sub(seen) };
        let jobs = self.jobs.read(cx);
        let panel = self.jobs_open.then(|| jobs_panel(jobs));
        let widgets = FooterWidgets {
            jobs: jobs_trigger(
                jobs,
                self.jobs_open,
                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_jobs(cx)),
            ),
            profile_writer: self.profile_writer.map(profile_writer_badge),
            shortcuts_label: self.registry.open_shortcuts_label(),
            open_shortcuts: Box::new(
                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_shortcuts(cx)),
            ),
        };
        let bar = status_bar(
            state,
            widgets,
            cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_messages(cx)),
        );
        div().flex().flex_col().flex_none().children(list).children(panel).child(bar)
    }
}
