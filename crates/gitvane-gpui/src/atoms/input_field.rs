use std::cell::RefCell;
use std::ffi::OsStr;
use std::path::Path;

use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, SharedString, Subscription, Window, div, rgb};
use gpui_component::input::{Editor, EditorState, Input, InputEvent, InputState};

use super::text_field::field_frame;
use crate::atoms::{IconName, icon};
use crate::theme;

pub fn input_field(state: &Entity<InputState>) -> Div {
    field_frame(search_input(state))
}

pub fn counted_input_field(state: &Entity<InputState>, count: SharedString) -> Div {
    field_frame(search_input(state).suffix(search_counter(count)))
}

pub fn search_counter(count: SharedString) -> Div {
    div().flex_none().text_color(rgb(theme::palette().text_muted)).child(count)
}

fn search_input(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .prefix(icon(IconName::Search, theme::palette().text_muted))
        .cleanable(true)
        .bg(rgb(theme::palette().surface))
        .w_full()
        .text_sm()
}

pub struct SearchInput {
    state: Entity<InputState>,
    _subscription: Subscription,
    _enter: Option<Subscription>,
    placeholder: RefCell<SharedString>,
}

impl SearchInput {
    pub fn new<V: 'static>(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let placeholder = placeholder.into();
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.clone()));
        let subscription =
            cx.subscribe_in(&state, window, move |view, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    on_change(view, state.read(cx).value().to_string(), window, cx);
                }
            });
        Self {
            state,
            _subscription: subscription,
            _enter: None,
            placeholder: RefCell::new(placeholder),
        }
    }

    pub fn on_enter<V: 'static>(
        mut self,
        window: &mut Window,
        cx: &mut Context<V>,
        on_enter: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
    ) -> Self {
        self._enter = Some(cx.subscribe_in(
            &self.state,
            window,
            move |view, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { shift, .. } = event {
                    on_enter(view, !shift, cx);
                }
            },
        ));
        self
    }

    pub fn state(&self) -> &Entity<InputState> {
        &self.state
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn sync(&self, text: &str, window: &mut Window, cx: &mut App) {
        if *self.state.read(cx).value() != *text {
            self.set_value(text, window, cx);
        }
    }

    pub fn set_placeholder(&self, placeholder: &'static str, window: &mut Window, cx: &mut App) {
        if *self.placeholder.borrow() == placeholder {
            return;
        }
        *self.placeholder.borrow_mut() = SharedString::from(placeholder);
        self.state.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
    }

    pub fn set_value(&self, value: &str, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

pub struct CodeEditor {
    state: Entity<EditorState>,
    _subscription: Subscription,
}

impl CodeEditor {
    pub fn new<V: 'static>(
        path: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let language =
            Path::new(path).extension().and_then(OsStr::to_str).map(str::to_ascii_lowercase);
        let state = cx.new(|cx| {
            let state = EditorState::new(window, cx).default_value(text.to_owned());
            match language {
                Some(language) => state.language(language),
                None => state,
            }
        });
        state.update(cx, |state, cx| state.focus(window, cx));
        let subscription =
            cx.subscribe_in(&state, window, move |view, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    on_change(view, state.read(cx).value().to_string(), window, cx);
                }
            });
        Self { state, _subscription: subscription }
    }

    pub fn element(&self, readonly: bool) -> Div {
        field_frame(Editor::new(&self.state).readonly(readonly).h_full()).h_full()
    }
}
