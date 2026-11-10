use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Render, WeakEntity, Window, div, rgb,
};
use shared_errors::{Error, Result};
use shared_types::settings_schema::{SettingCategory, SettingScope};
use store::SqlStore;
use tokio::sync::mpsc::unbounded_channel;
use workspace_runtime::repository_settings;
use workspace_runtime::settings_watch::{SettingsEvent, SettingsWatch};

use crate::atoms::{
    ActionHandler, edited_query, edited_text, heading, muted_text, pressable, search_field,
    section_title, tab_pill, text_action,
};
use crate::copy;
use crate::element_ids::{
    SETTINGS_OPEN_FILE_ID, SETTINGS_PAGE_ID, SETTINGS_PAGE_SELECTOR, SETTINGS_SEARCH_ID,
    SETTINGS_SEARCH_SELECTOR, SETTINGS_UNAVAILABLE_SELECTOR, SETTINGS_VIEW_SELECTOR,
    settings_scope_id,
};
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::model::{
    RepositoryTarget, SettingChange, SettingEdit, SettingValue, SettingsDocument, SettingsModel,
    SettingsState,
};
use crate::molecules::{BeginTextHandler, EditHandler, SettingRowHandlers, setting_row};
use crate::organisms::settings_tree;
use crate::theme;

const ENTER_KEY: &str = "enter";
const ESCAPE_KEY: &str = "escape";
const NO_REPOSITORY: &str = "no repository is selected for repository settings";

fn load_state(store: &SqlStore, common: Option<&Path>) -> SettingsState {
    match SettingsDocument::load(store, common) {
        Ok(document) => SettingsState::Loaded(document),
        Err(error) => SettingsState::Unavailable(error.to_string()),
    }
}

pub struct SettingsView {
    store: Arc<SqlStore>,
    messages: Entity<MessageCentre>,
    model: SettingsModel,
    focus: FocusHandle,
    editing: Option<(&'static str, String)>,
    watch: Option<SettingsWatch>,
}

impl SettingsView {
    pub fn new(
        store: Arc<SqlStore>,
        messages: Entity<MessageCentre>,
        target: RepositoryTarget,
        cx: &mut Context<Self>,
    ) -> Self {
        let common = match &target {
            RepositoryTarget::Resolved(common) => Some(common.clone()),
            RepositoryTarget::None | RepositoryTarget::Unresolved(_) => None,
        };
        let state = load_state(&store, common.as_deref());
        let mut view = Self {
            store,
            messages,
            model: SettingsModel::new(state, target),
            focus: cx.focus_handle(),
            editing: None,
            watch: None,
        };
        view.start_watch(cx);
        view
    }

    pub fn model(&self) -> &SettingsModel {
        &self.model
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn set_target(&mut self, target: RepositoryTarget, cx: &mut Context<Self>) {
        let common = match &target {
            RepositoryTarget::Resolved(common) => Some(common.clone()),
            RepositoryTarget::None | RepositoryTarget::Unresolved(_) => None,
        };
        let state = load_state(&self.store, common.as_deref());
        self.model.replace(state, target);
        self.editing = None;
        self.start_watch(cx);
        cx.notify();
    }

    fn report(
        &self,
        kind: MessageKind,
        code: Option<String>,
        summary: &'static str,
        detail: String,
        cx: &mut Context<Self>,
    ) {
        let key = MessageKey { group: copy::SETTINGS_GROUP.to_owned(), kind, code };
        self.messages
            .update(cx, |messages, cx| messages.push_keyed(key, summary, Some(detail), cx));
    }

    fn start_watch(&mut self, cx: &mut Context<Self>) {
        if let Some(watch) = self.watch.take()
            && let Err(error) = watch.stop()
        {
            self.report(
                MessageKind::SettingsFailed,
                None,
                copy::SETTINGS_WATCH_FAILED,
                error.to_string(),
                cx,
            );
        }
        let (sender, mut events) = unbounded_channel();
        let started = SettingsWatch::start(
            Arc::clone(&self.store),
            self.model.common().map(Path::to_path_buf),
            move |event| drop(sender.send(event)),
        );
        match started {
            Ok(watch) => self.watch = Some(watch),
            Err(error) => {
                self.report(
                    MessageKind::SettingsFailed,
                    None,
                    copy::SETTINGS_WATCH_FAILED,
                    error.to_string(),
                    cx,
                );
                return;
            }
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(event) = events.recv().await {
                let Some(view) = this.upgrade() else {
                    break;
                };
                view.update(cx, |view, cx| view.apply_event(event, cx));
            }
        })
        .detach();
    }

    fn apply_event(&mut self, event: SettingsEvent, cx: &mut Context<Self>) {
        match event {
            SettingsEvent::Changed(_) => self.reload(cx),
            SettingsEvent::Invalid { path, line, reason } => {
                let location = match line {
                    Some(line) => format!(":{line}"),
                    None => String::new(),
                };
                let detail = format!("{}{location}: {reason}", path.display());
                self.report(
                    MessageKind::SettingsInvalid,
                    Some(path.display().to_string()),
                    copy::SETTINGS_INVALID,
                    detail,
                    cx,
                );
            }
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let state = load_state(&self.store, self.model.common());
        self.model.reload(state);
        cx.notify();
    }

    fn apply_edit(&mut self, edit: SettingEdit, cx: &mut Context<Self>) {
        let key = edit.key;
        let result =
            self.model.change(edit).and_then(|write| write.apply(&self.store, self.model.common()));
        match result {
            Ok(()) => self.reload(cx),
            Err(error) => self.report(
                MessageKind::SettingsFailed,
                Some(key.to_owned()),
                copy::SETTINGS_WRITE_FAILED,
                error.to_string(),
                cx,
            ),
        }
    }

    fn begin_text(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let current = self.model.rows().into_iter().find_map(|row| match row.value {
            SettingValue::Text(text) if row.descriptor.key == key => Some(text),
            _ => None,
        });
        if let Some(text) = current {
            self.editing = Some((key, text));
            cx.notify();
        }
    }

    fn select(&mut self, category: SettingCategory, cx: &mut Context<Self>) {
        self.model.select(category);
        self.editing = None;
        cx.notify();
    }

    fn set_scope(&mut self, scope: SettingScope, cx: &mut Context<Self>) {
        self.model.set_scope(scope);
        self.editing = None;
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some((key, buffer)) = self.editing.take() else {
            if let Some(query) = edited_query(self.model.query(), &event.keystroke) {
                self.model.set_query(query);
                cx.notify();
            }
            return;
        };
        match event.keystroke.key.as_str() {
            ENTER_KEY => self.apply_edit(
                SettingEdit { key, change: SettingChange::Set(SettingValue::Text(buffer)) },
                cx,
            ),
            ESCAPE_KEY => {}
            _ => {
                let next = match edited_text(&buffer, &event.keystroke, false) {
                    Some(edited) => edited,
                    None => buffer,
                };
                self.editing = Some((key, next));
            }
        }
        cx.notify();
    }

    fn settings_file(&self) -> Result<PathBuf> {
        match self.model.scope() {
            SettingScope::Global => store::global_settings_path(&self.store),
            SettingScope::Repository => {
                let common = self
                    .model
                    .common()
                    .ok_or_else(|| Error::Validation { reason: NO_REPOSITORY.to_owned() })?;
                store::repository_settings_path(&self.store, repository_settings::identity(common)?)
            }
        }
    }

    fn open_as_file(&self, cx: &mut Context<Self>) {
        let outcome = self.settings_file().and_then(|path| {
            path.try_exists()
                .map_err(|error| Error::Validation { reason: error.to_string() })
                .map(|exists| (path, exists))
        });
        match outcome {
            Ok((path, true)) => cx.open_with_system(&path),
            Ok((path, false)) => self.report(
                MessageKind::SettingsFailed,
                Some(path.display().to_string()),
                copy::SETTINGS_OPEN_FAILED,
                format!("{}: {}", copy::SETTINGS_FILE_MISSING, path.display()),
                cx,
            ),
            Err(error) => self.report(
                MessageKind::SettingsFailed,
                None,
                copy::SETTINGS_OPEN_FAILED,
                error.to_string(),
                cx,
            ),
        }
    }

    fn scope_switch(&self, cx: &Context<Self>) -> Div {
        let pills = [
            (SettingScope::Global, copy::SETTINGS_SCOPE_GLOBAL, "global"),
            (SettingScope::Repository, copy::SETTINGS_SCOPE_REPOSITORY, "repository"),
        ]
        .map(|(scope, label, slug)| {
            pressable(
                tab_pill(div().text_sm().child(label), self.model.scope() == scope),
                settings_scope_id(slug),
                true,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.set_scope(scope, cx)),
            )
        });
        div().flex().gap_2().children(pills)
    }

    fn handlers(cx: &mut Context<Self>) -> SettingRowHandlers {
        let editor = cx.entity();
        let edit: EditHandler =
            Rc::new(move |edit, cx| editor.update(cx, |view, cx| view.apply_edit(edit, cx)));
        let beginner = cx.entity();
        let begin_text: BeginTextHandler =
            Rc::new(move |key, cx| beginner.update(cx, |view, cx| view.begin_text(key, cx)));
        SettingRowHandlers { edit, begin_text }
    }
}

fn unavailable(line: &'static str, reason: Option<&str>) -> Div {
    div()
        .debug_selector(|| SETTINGS_UNAVAILABLE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .py_4()
        .child(section_title(line))
        .children(reason.map(|reason| muted_text(reason.to_owned())))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let selected = self.model.visible_category();
        let entity = cx.entity();
        let on_select: ActionHandler<SettingCategory> =
            Rc::new(move |category, cx| entity.update(cx, |view, cx| view.select(category, cx)));
        let search = div().debug_selector(|| SETTINGS_SEARCH_SELECTOR.to_owned()).child(
            search_field(
                SETTINGS_SEARCH_ID,
                self.model.query(),
                copy::SETTINGS_SEARCH_PLACEHOLDER,
                focused && self.editing.is_none(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.editing = None;
                    cx.notify();
                }),
            ),
        );
        let tree = settings_tree(search, &self.model.categories(), selected, &on_select);
        let page = self.render_page(cx);
        div()
            .debug_selector(|| SETTINGS_VIEW_SELECTOR.to_owned())
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| window.focus(&this.focus, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key_down(event, cx)))
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .child(heading(copy::SETTINGS_TITLE))
                    .child(self.scope_switch(cx))
                    .child(text_action(
                        SETTINGS_OPEN_FILE_ID,
                        copy::SETTINGS_OPEN_AS_FILE,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_as_file(cx)),
                    )),
            )
            .child(div().flex().flex_1().min_h_0().child(tree).child(page))
    }
}

impl SettingsView {
    fn render_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let scope = self.model.scope();
        let body = match (scope, self.model.target(), self.model.state()) {
            (_, _, SettingsState::Unavailable(reason)) => {
                unavailable(copy::SETTINGS_UNAVAILABLE, Some(reason.as_str()))
            }
            (SettingScope::Repository, RepositoryTarget::None, _) => {
                unavailable(copy::SETTINGS_NO_REPOSITORY, None)
            }
            (SettingScope::Repository, RepositoryTarget::Unresolved(reason), _) => {
                unavailable(copy::SETTINGS_REPOSITORY_UNAVAILABLE, Some(reason.as_str()))
            }
            _ => {
                let handlers = Self::handlers(cx);
                let editing = self.editing.clone();
                div().flex().flex_col().children(self.model.rows().iter().map(|row| {
                    let buffer = editing
                        .as_ref()
                        .filter(|(key, _)| *key == row.descriptor.key)
                        .map(|(_, buffer)| buffer.as_str());
                    setting_row(row, scope, buffer, &handlers)
                }))
            }
        };
        div()
            .debug_selector(|| SETTINGS_PAGE_SELECTOR.to_owned())
            .id(SETTINGS_PAGE_ID)
            .flex_1()
            .min_w_0()
            .p_4()
            .overflow_y_scroll()
            .child(body)
            .into_any_element()
    }
}
