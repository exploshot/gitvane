use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, Render,
    Window, deferred, div, rgb,
};

use crate::messages::MessageCentre;
use crate::model::CommitDrafts;
use crate::organisms::{icon_rail, shortcuts_modal, tab_strip};
use crate::runtime::RepositoryRuntime;
use crate::shortcuts::{OpenShortcuts, Platform, RefreshRepositories, ShortcutRegistry};
use crate::theme;
use crate::views::{DashboardEvent, DashboardView, RepositoryEvent, RepositoryView, StatusFooter};

pub struct AppShell {
    dashboard: Entity<DashboardView>,
    messages: Entity<MessageCentre>,
    footer: Entity<StatusFooter>,
    root_focus: FocusHandle,
    repository_runtime: Option<RepositoryRuntime>,
    repository: Option<Entity<RepositoryView>>,
    drafts: Rc<RefCell<CommitDrafts>>,
}

impl AppShell {
    pub fn new(
        dashboard: Entity<DashboardView>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_registry(
            dashboard,
            messages,
            ShortcutRegistry::defaults(Platform::current()),
            cx,
        )
    }

    pub fn with_registry(
        dashboard: Entity<DashboardView>,
        messages: Entity<MessageCentre>,
        registry: ShortcutRegistry,
        cx: &mut Context<Self>,
    ) -> Self {
        let footer_dashboard = dashboard.clone();
        let footer =
            cx.new(|cx| StatusFooter::new(messages.clone(), footer_dashboard, registry, cx));
        cx.observe(&footer, |_, _, cx| cx.notify()).detach();
        Self {
            dashboard,
            messages,
            footer,
            root_focus: cx.focus_handle(),
            repository_runtime: None,
            repository: None,
            drafts: Rc::default(),
        }
    }

    pub fn with_repository(mut self, runtime: RepositoryRuntime, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&self.dashboard, |this, _, event: &DashboardEvent, cx| match event {
            DashboardEvent::Opened(path) => this.open_repository(path.clone(), cx),
        })
        .detach();
        self.repository_runtime = Some(runtime);
        self
    }

    fn open_repository(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let Some(runtime) = self.repository_runtime.clone() else {
            return;
        };
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        let drafts = Rc::clone(&self.drafts);
        let view = cx.new(|cx| RepositoryView::new(runtime, path, messages, jobs, drafts, cx));
        cx.subscribe(&view, |this, _, event: &RepositoryEvent, cx| match event {
            RepositoryEvent::Closed => {
                this.repository = None;
                cx.notify();
            }
        })
        .detach();
        self.repository = Some(view);
        cx.notify();
    }

    pub fn watch_profile_writer(&self, cx: &mut Context<Self>) {
        self.footer.update(cx, |footer, cx| footer.watch_profile_writer(cx));
    }

    pub fn footer(&self) -> &Entity<StatusFooter> {
        &self.footer
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.focused(cx).is_none() {
            window.focus(&self.root_focus, cx);
        }
        let footer = self.footer.read(cx);
        let content: AnyElement = match &self.repository {
            Some(repository) => repository.clone().into_any_element(),
            None => self.dashboard.clone().into_any_element(),
        };
        let modal = footer.shortcuts_open().then(|| {
            let footer_entity = self.footer.clone();
            deferred(
                div()
                    .absolute()
                    .size_full()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .track_focus(footer.shortcuts_focus())
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        this.footer.update(cx, |footer, cx| footer.shortcuts_key(event, window, cx))
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.footer
                                .update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
                            window.prevent_default();
                        }),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(shortcuts_modal(
                                footer.registry(),
                                footer.shortcuts_query(),
                                move |_: &ClickEvent, window, cx| {
                                    footer_entity.update(cx, |footer, cx| {
                                        footer.toggle_shortcuts(window, cx)
                                    })
                                },
                            )),
                    ),
            )
        });
        div()
            .relative()
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|this, _: &OpenShortcuts, window, cx| {
                this.footer.update(cx, |footer, cx| footer.toggle_shortcuts(window, cx))
            }))
            .on_action(
                cx.listener(|this, _: &RefreshRepositories, _, cx| {
                    this.dashboard.read(cx).refresh()
                }),
            )
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::BACKGROUND))
            .text_color(rgb(theme::TEXT))
            .child(tab_strip())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(icon_rail())
                    .child(div().flex_1().min_w_0().child(content)),
            )
            .child(self.messages.clone())
            .child(self.footer.clone())
            .children(modal)
    }
}
