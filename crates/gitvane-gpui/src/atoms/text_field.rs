use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Action, App, Div, ElementId, Entity, FocusHandle, Focusable, Global, IntoElement, MouseButton,
    SharedString, Subscription, Window, div, px, rgb,
};
use gpui_base::input::{InputBaseState, InputModeKind};
use gpui_component::input::{
    Editor, EditorState, IndentInline, Input, InputContentType, InputEvent, InputState,
    OutdentInline, Position, TabSize, Textarea, TextareaState,
};
use team_docs::Zeroizing;

use super::pressable::ActionHandler;
use crate::model::SyntaxLanguage;
use crate::shortcuts::{FocusNext, FocusPrev, TEXT_FIELD_CONTEXT};
use crate::theme::{self, ThemeStyle};
use crate::theme_bridge::editor_theme;

type EditHandler = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub type TextEditHandler = Box<dyn Fn(String, &mut Window, &mut App)>;

type EventHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
struct Handlers {
    edit: EditHandler,
    enter: Option<EventHandler>,
    focus: Option<EventHandler>,
}

#[derive(Default)]
struct TextFocus(Option<FocusHandle>);

impl Global for TextFocus {}

pub fn typing_in_field(window: &Window, cx: &App) -> bool {
    cx.try_global::<TextFocus>()
        .and_then(|focus| focus.0.as_ref())
        .is_some_and(|handle| handle.is_focused(window))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Caret {
    start: usize,
    end: usize,
    reversed: bool,
}

fn caret_of<M: InputModeKind>(state: &Entity<InputBaseState<M>>, cx: &App) -> Caret {
    let state = state.read(cx);
    let range = state.selected_range();
    Caret { start: range.start, end: range.end, reversed: state.is_selection_reversed() }
}

pub(crate) fn sync_value<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    text: &str,
    restore: Option<Caret>,
    window: &mut Window,
    cx: &mut App,
) {
    if *state.read(cx).value() == *text {
        return;
    }
    state.update(cx, |state, cx| {
        state.set_value(text, window, cx);
        if let Some(caret) = restore {
            state.set_selected_range_with_direction(caret.start..caret.end, caret.reversed, cx);
        }
    })
}

const SPACES_2: TabSize = TabSize { tab_size: 2, hard_tabs: false };
const SPACES_4: TabSize = TabSize { tab_size: 4, hard_tabs: false };
const HARD_TAB: TabSize = TabSize { tab_size: 4, hard_tabs: true };
const HARD_TAB_LANGUAGES: [SyntaxLanguage; 2] = ["go", "make"];
const SPACES_4_LANGUAGES: [SyntaxLanguage; 5] = ["rust", "python", "c", "cpp", "csharp"];

fn tab_size(language: SyntaxLanguage) -> TabSize {
    if HARD_TAB_LANGUAGES.contains(&language) {
        HARD_TAB
    } else if SPACES_4_LANGUAGES.contains(&language) {
        SPACES_4
    } else {
        SPACES_2
    }
}

pub(super) fn code_state(
    text: &str,
    placeholder: impl Into<SharedString>,
    language: Option<SyntaxLanguage>,
    window: &mut Window,
    cx: &mut gpui::Context<EditorState>,
) -> EditorState {
    let state =
        EditorState::new(window, cx).default_value(text.to_owned()).placeholder(placeholder);
    match language {
        Some(language) => state.language(language).tab_size(tab_size(language)),
        None => state,
    }
}

pub(super) fn code_editor(
    state: &Entity<EditorState>,
    language: Option<SyntaxLanguage>,
    readonly: bool,
) -> Editor {
    let editor = Editor::new(state).readonly(readonly);
    match editor_theme(language) {
        Some(theme) => editor.highlight_theme(theme),
        None => editor,
    }
}

#[derive(Clone)]
enum Surface {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
    Code(Entity<EditorState>),
}

macro_rules! on_surface {
    ($surface:expr, $state:ident => $body:expr) => {
        match $surface {
            Surface::Line($state) => $body,
            Surface::Area($state) => $body,
            Surface::Code($state) => $body,
        }
    };
}

impl Surface {
    fn caret(&self, cx: &App) -> Caret {
        on_surface!(self, state => caret_of(state, cx))
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        on_surface!(self, state => state.update(cx, |state, cx| state.focus(window, cx)))
    }
}

struct Shared {
    handlers: RefCell<Handlers>,
    placeholder: RefCell<SharedString>,
    last_caret: Cell<Caret>,
    revealed: Cell<Option<u32>>,
    edits: RefCell<Vec<(Caret, Zeroizing<String>)>>,
}

struct FieldState {
    surface: Surface,
    shared: Rc<Shared>,
    _subscriptions: [Subscription; 2],
}

fn restore_caret(edits: &[(Caret, Zeroizing<String>)], accepted: &str) -> Option<Caret> {
    let first_rejected =
        edits.iter().rposition(|(_, value)| value.as_str() == accepted).map_or(0, |i| i + 1);
    edits.get(first_rejected).map(|(caret, _)| *caret)
}

fn dispatch(
    shared: &Shared,
    handle: FocusHandle,
    value: String,
    event: &InputEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let handlers = shared.handlers.borrow().clone();
    match event {
        InputEvent::Change => {
            let edited = Zeroizing::new(value.clone());
            shared.edits.borrow_mut().push((shared.last_caret.get(), edited));
            (handlers.edit)(value, window, cx);
        }
        InputEvent::PressEnter { .. } => {
            if let Some(enter) = handlers.enter {
                enter(window, cx);
            }
        }
        InputEvent::Focus => {
            cx.default_global::<TextFocus>().0 = Some(handle);
            if let Some(focus) = handlers.focus {
                focus(window, cx);
            }
        }
        InputEvent::Blur => {}
    }
}

fn watch(
    surface: &Surface,
    shared: &Rc<Shared>,
    window: &mut Window,
    cx: &mut gpui::Context<FieldState>,
) -> [Subscription; 2] {
    let edits = shared.clone();
    let carets = shared.clone();
    let ignore_enter = matches!(surface, Surface::Area(_) | Surface::Code(_));
    on_surface!(surface, state => [
        cx.subscribe_in(state, window, move |_, state, event: &InputEvent, window, cx| {
            if ignore_enter && matches!(event, InputEvent::PressEnter { .. }) {
                return;
            }
            let handle = state.read(cx).focus_handle(cx);
            dispatch(&edits, handle, state.read(cx).value().to_string(), event, window, cx);
        }),
        cx.observe(state, move |_, state, cx| carets.last_caret.set(caret_of(&state, cx))),
    ])
}

#[derive(IntoElement)]
pub struct TextInput {
    id: ElementId,
    text: SharedString,
    placeholder: SharedString,
    height_px: Option<f32>,
    fill_height: bool,
    stretch: bool,
    autofocus: bool,
    focus_now: bool,
    invalid: bool,
    embedded: bool,
    masked: bool,
    secret: bool,
    readonly: bool,
    tab_navigates: bool,
    reveal_row: Option<u32>,
    selector: Option<&'static str>,
    language: Option<SyntaxLanguage>,
    handlers: Handlers,
}

pub fn text_input(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: impl Into<SharedString>,
    on_edit: impl Fn(String, &mut Window, &mut App) + 'static,
) -> TextInput {
    TextInput {
        id: id.into(),
        text: SharedString::from(text.to_owned()),
        placeholder: placeholder.into(),
        height_px: None,
        fill_height: false,
        stretch: false,
        autofocus: false,
        focus_now: false,
        invalid: false,
        embedded: false,
        masked: false,
        secret: false,
        readonly: false,
        tab_navigates: false,
        reveal_row: None,
        selector: None,
        language: None,
        handlers: Handlers { edit: Rc::new(on_edit), enter: None, focus: None },
    }
}

impl TextInput {
    pub fn multiline(mut self, height_px: f32) -> Self {
        self.height_px = Some(height_px);
        self
    }

    pub fn multiline_when(self, multiline: bool, height_px: f32) -> Self {
        if multiline { self.multiline(height_px) } else { self }
    }

    pub fn fill_height(mut self) -> Self {
        self.fill_height = true;
        self
    }

    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }

    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.autofocus = autofocus;
        self
    }

    pub fn focus_now(mut self, focus_now: bool) -> Self {
        self.focus_now = focus_now;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self.secret = true;
        self
    }

    pub fn readonly(mut self, readonly: bool) -> Self {
        self.readonly = readonly;
        self
    }

    pub fn tab_navigates(mut self) -> Self {
        self.tab_navigates = true;
        self
    }

    pub fn reveal_row(mut self, row: Option<u32>) -> Self {
        self.reveal_row = row;
        self
    }

    pub fn selector(mut self, selector: &'static str) -> Self {
        self.selector = Some(selector);
        self
    }

    pub fn language(mut self, language: Option<SyntaxLanguage>) -> Self {
        self.language = language;
        self
    }

    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    pub fn on_enter_action<A: Clone + 'static>(
        mut self,
        handler: &ActionHandler<A>,
        action: A,
    ) -> Self {
        let handler = Rc::clone(handler);
        self.handlers.enter = Some(Rc::new(move |_, cx| handler(action.clone(), cx)));
        self
    }

    pub fn on_focus_action<A: Clone + 'static>(
        mut self,
        handler: &ActionHandler<A>,
        action: A,
    ) -> Self {
        let handler = Rc::clone(handler);
        self.handlers.focus = Some(Rc::new(move |_, cx| handler(action.clone(), cx)));
        self
    }
}

impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let placeholder = self.placeholder;
        let fill_height = self.fill_height;
        let stretch = self.stretch;
        let multiline = self.height_px.is_some() || fill_height;
        let autofocus = self.autofocus;
        let masked = self.masked;
        let language = self.language;
        let key = match language {
            Some(language) => ElementId::from((self.id.clone(), language)),
            None => self.id.clone(),
        };
        let field = window.use_keyed_state(key, cx, |window, cx| {
            let surface = if multiline && (language.is_some() || fill_height) {
                let placeholder = placeholder.clone();
                Surface::Code(cx.new(|cx| code_state("", placeholder, language, window, cx)))
            } else if multiline {
                let placeholder = placeholder.clone();
                Surface::Area(cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder)))
            } else {
                Surface::Line(cx.new(|cx| {
                    InputState::new(window, cx).placeholder(placeholder.clone()).masked(masked)
                }))
            };
            let shared = Rc::new(Shared {
                handlers: RefCell::new(self.handlers.clone()),
                placeholder: RefCell::new(placeholder.clone()),
                last_caret: Cell::new(Caret::default()),
                revealed: Cell::new(None),
                edits: RefCell::new(Vec::new()),
            });
            let subscriptions = watch(&surface, &shared, window, cx);
            if autofocus {
                surface.focus(window, cx);
            }
            FieldState { surface, shared, _subscriptions: subscriptions }
        });
        let surface = field.read(cx).surface.clone();
        if let Surface::Line(state) = &surface
            && state.read(cx).presentation().is_masked() != masked
        {
            state.update(cx, |state, cx| state.set_masked(masked, window, cx));
        }
        let shared = field.read(cx).shared.clone();
        *shared.handlers.borrow_mut() = self.handlers;
        if shared.placeholder.replace(placeholder.clone()) != placeholder {
            on_surface!(&surface, state => state.update(cx, |state, cx| {
                state.set_placeholder(placeholder.clone(), window, cx)
            }));
        }
        if self.focus_now {
            surface.focus(window, cx);
        }
        let restore = restore_caret(&shared.edits.take(), &self.text);
        on_surface!(&surface, state => sync_value(state, &self.text, restore, window, cx));
        shared.last_caret.set(surface.caret(cx));
        if let Some(row) = self.reveal_row
            && shared.revealed.replace(Some(row)) != Some(row)
        {
            on_surface!(&surface, state => {
                let state = state.clone();
                window.on_next_frame(move |window, cx| {
                    state.update(cx, |state, cx| {
                        state.set_cursor_position(Position::new(row, 0), window, cx)
                    });
                });
            });
        }
        let palette = theme::palette();
        let surface_bg = rgb(palette.surface);
        let control = match &surface {
            Surface::Line(state) => Input::new(state)
                .when(self.secret, |input| input.content_type(InputContentType::Password))
                .readonly(self.readonly)
                .appearance(!self.embedded)
                .bg(surface_bg)
                .w_full()
                .type_primary()
                .into_any_element(),
            Surface::Code(state) => code_editor(state, language, self.readonly)
                .appearance(!self.embedded)
                .bg(surface_bg)
                .when_some(self.height_px, |area, height_px| area.h(px(height_px)))
                .when(fill_height, |area| area.h_full())
                .w_full()
                .type_primary()
                .into_any_element(),
            Surface::Area(state) => Textarea::new(state)
                .readonly(self.readonly)
                .appearance(!self.embedded)
                .bg(surface_bg)
                .when_some(self.height_px, |area, height_px| area.h(px(height_px)))
                .when(stretch, |area| area.h_full())
                .w_full()
                .type_primary()
                .into_any_element(),
        };
        field_frame(control)
            .when(fill_height || stretch, |frame| frame.h_full())
            .when_some(self.selector, |frame, selector| {
                frame.debug_selector(move || selector.to_owned())
            })
            .when(self.tab_navigates, |frame| {
                frame
                    .capture_action(|_: &IndentInline, window, cx| {
                        window.dispatch_action(FocusNext.boxed_clone(), cx);
                        cx.stop_propagation();
                    })
                    .capture_action(|_: &OutdentInline, window, cx| {
                        window.dispatch_action(FocusPrev.boxed_clone(), cx);
                        cx.stop_propagation();
                    })
            })
            .when(self.invalid, |frame| {
                frame.border_1().border_color(rgb(palette.danger)).radius_md()
            })
    }
}

pub fn field_frame(control: impl IntoElement) -> Div {
    div()
        .key_context(TEXT_FIELD_CONTEXT)
        .w_full()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(control)
}

pub fn edit_action<A: 'static>(
    handler: &ActionHandler<A>,
    action: impl Fn(String) -> A + 'static,
) -> impl Fn(String, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |text, _, cx| handler(action(text), cx)
}
