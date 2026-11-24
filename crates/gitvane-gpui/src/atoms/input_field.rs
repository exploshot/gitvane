use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, Subscription, Window, div};
use gpui_component::input::{Input, InputEvent, InputState};

use crate::atoms::{IconName, icon};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

pub fn input_field(state: &Entity<InputState>) -> Div {
    div().key_context(TEXT_FIELD_CONTEXT).w_full().child(
        Input::new(state)
            .prefix(icon(IconName::Search, theme::palette().text_muted))
            .cleanable(true)
            .w_full()
            .text_sm(),
    )
}

pub struct SearchInput {
    state: Entity<InputState>,
    _subscription: Subscription,
}

impl SearchInput {
    pub fn new<V: 'static>(
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription =
            cx.subscribe_in(&state, window, move |view, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    on_change(view, state.read(cx).value().to_string(), window, cx);
                }
            });
        Self { state, _subscription: subscription }
    }

    pub fn state(&self) -> &Entity<InputState> {
        &self.state
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn set_value(&self, value: &str, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}
