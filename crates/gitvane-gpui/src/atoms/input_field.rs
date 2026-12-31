use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{
    App, Context, Div, Entity, IntoElement, RenderOnce, SharedString, Subscription, Window, div,
    px, rgb,
};
use gpui_base::input::{InputBaseState, InputModeKind};
use gpui_component::input::{EditorState, Input, InputEvent, InputState};
use texts::Label;

use super::text_field::{code_editor, code_state, field_frame, sync_value};
use crate::atoms::{IconButtonKind, IconName, icon, icon_button, press};
use crate::copy;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB, SEARCH_FIELD_CLEAR_ID_PREFIX};
use crate::model::{SyntaxLanguage, syntax_language};
use crate::shortcuts::CODE_EDITOR_CONTEXT;
use crate::theme::{self, ThemeStyle};
use gpui_base::h_flex;

pub fn input_field(state: &Entity<InputState>) -> Div {
    adorned_input_field(state, ClearField { state: state.clone() })
}

pub fn name_input_field(state: &Entity<InputState>) -> Div {
    field_frame(plain_input(state))
}

pub fn adorned_input_field(state: &Entity<InputState>, trailing: impl IntoElement) -> Div {
    field_frame(search_input(state).suffix(trailing))
}

pub fn counted_input_field(state: &Entity<InputState>, count: SharedString) -> Div {
    adorned_input_field(
        state,
        h_flex().child(search_counter(count)).child(ClearField { state: state.clone() }),
    )
}

#[derive(IntoElement)]
struct ClearField {
    state: Entity<InputState>,
}

impl RenderOnce for ClearField {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state;
        let filled = !state.read(cx).text().to_string().is_empty();
        div().children(filled.then(|| {
            icon_button(
                format!("{SEARCH_FIELD_CLEAR_ID_PREFIX}{}", state.entity_id().as_u64()),
                IconName::X,
                copy::SEARCH_FIELD_CLEAR.as_str(),
                IconButtonKind::Compact,
                press(move |_, window, cx| {
                    state.update(cx, |state, cx| {
                        state.clean(window, cx);
                        state.focus(window, cx);
                    });
                }),
            )
        }))
    }
}

pub fn search_counter(count: SharedString) -> Div {
    div().flex_none().text_color(rgb(theme::palette().text_muted)).child(count)
}

pub enum SearchKey {
    Release,
    Clear,
    Ignore,
}

pub fn search_key(key: &str, query_empty: bool) -> SearchKey {
    match key {
        KEY_ENTER | KEY_TAB => SearchKey::Release,
        KEY_ESCAPE if query_empty => SearchKey::Release,
        KEY_ESCAPE => SearchKey::Clear,
        _ => SearchKey::Ignore,
    }
}

fn search_input(state: &Entity<InputState>) -> Input {
    plain_input(state).prefix(icon(IconName::Search, theme::palette().text_muted))
}

fn plain_input(state: &Entity<InputState>) -> Input {
    Styled::h(Input::new(state), px(theme::sized(theme::CONTROL_H_PX)))
        .bg(rgb(theme::palette().surface))
        .w_full()
        .type_primary()
}

type NoEnter<V> = fn(&mut V, bool, &mut Context<V>);

fn subscribe_text<V: 'static, M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    window: &mut Window,
    cx: &mut Context<V>,
    on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    on_enter: Option<impl Fn(&mut V, bool, &mut Context<V>) + 'static>,
) -> Subscription {
    cx.subscribe_in(state, window, move |view, state, event: &InputEvent, window, cx| match event {
        InputEvent::Change => on_change(view, state.read(cx).text().to_string(), window, cx),
        InputEvent::PressEnter { shift, .. } => {
            if let Some(on_enter) = &on_enter {
                on_enter(view, !shift, cx);
            }
        }
        _ => {}
    })
}

pub struct SearchInput {
    state: Entity<InputState>,
    _subscription: Subscription,
    label: RefCell<Label>,
    shown: RefCell<SharedString>,
}

impl SearchInput {
    pub fn new<V: 'static>(
        placeholder: impl Into<Label>,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        Self::build(placeholder, window, cx, on_change, None::<NoEnter<V>>)
    }

    pub fn with_enter<V: 'static>(
        placeholder: impl Into<Label>,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
        on_enter: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
    ) -> Self {
        Self::build(placeholder, window, cx, on_change, Some(on_enter))
    }

    fn build<V: 'static>(
        placeholder: impl Into<Label>,
        window: &mut Window,
        cx: &mut Context<V>,
        on_change: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
        on_enter: Option<impl Fn(&mut V, bool, &mut Context<V>) + 'static>,
    ) -> Self {
        let label = placeholder.into();
        let shown = SharedString::from(label.clone());
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(shown.clone()));
        let subscription = subscribe_text(&state, window, cx, on_change, on_enter);
        let (label, shown) = (RefCell::new(label), RefCell::new(shown));
        Self { state, _subscription: subscription, label, shown }
    }

    pub fn state(&self) -> &Entity<InputState> {
        &self.state
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn sync(&self, text: &str, window: &mut Window, cx: &mut App) {
        sync_value(&self.state, text, None, window, cx);
    }

    pub fn set_placeholder(
        &self,
        placeholder: impl Into<Label>,
        window: &mut Window,
        cx: &mut App,
    ) {
        *self.label.borrow_mut() = placeholder.into();
        self.relabel(window, cx);
    }

    pub fn relabel(&self, window: &mut Window, cx: &mut App) {
        let text = SharedString::from(self.label.borrow().clone());
        if *self.shown.borrow() == text {
            return;
        }
        *self.shown.borrow_mut() = text.clone();
        self.state.update(cx, |state, cx| state.set_placeholder(text, window, cx));
    }

    pub fn cursor(&self, cx: &App) -> usize {
        self.state.read(cx).selected_range().end
    }

    pub fn place_caret(&self, offset: usize, cx: &mut App) {
        self.state.update(cx, |state, cx| state.set_selected_range(offset..offset, cx));
    }

    pub fn set_value(&self, value: &str, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

pub fn search_state<V: 'static>(
    slot: &mut Option<SearchInput>,
    placeholder: impl Into<Label>,
    window: &mut Window,
    cx: &mut Context<V>,
    apply: fn(&mut V, String),
) -> Entity<InputState> {
    let placeholder = placeholder.into();
    let search = slot.get_or_insert_with(|| {
        SearchInput::new(placeholder.clone(), window, cx, move |view, query, _, cx| {
            apply(view, query);
            cx.notify();
        })
    });
    search.set_placeholder(placeholder, window, cx);
    search.state().clone()
}

pub struct CodeEditor {
    state: Entity<EditorState>,
    language: Option<SyntaxLanguage>,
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
        let language = syntax_language(path);
        let state = cx.new(|cx| code_state(text, SharedString::default(), language, window, cx));
        state.update(cx, |state, cx| state.focus(window, cx));
        let subscription = subscribe_text(&state, window, cx, on_change, None::<NoEnter<V>>);
        Self { state, language, _subscription: subscription }
    }

    pub fn lock(&self, cx: &mut App) {
        self.state.update(cx, |state, cx| state.set_readonly(true, cx));
    }

    pub fn element(&self, readonly: bool) -> Div {
        div()
            .key_context(CODE_EDITOR_CONTEXT)
            .h_full()
            .child(field_frame(code_editor(&self.state, self.language, readonly).h_full()).h_full())
    }
}
