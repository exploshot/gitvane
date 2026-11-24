use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::thread::LocalKey;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, Div, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, Global, HighlightStyle, Keystroke, Modifiers, MouseButton, Pixels, Point,
    SharedString, Stateful, StyledText, TextLayout, UTF16Selection, Window, canvas, div, px, rgb,
    size,
};

use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const LINE_BREAK: &str = "\n";
const AT_END: usize = usize::MAX;
const WORD_CLICKS: usize = 2;
const LINE_CLICKS: usize = 3;
const CARET_WIDTH_PX: f32 = 1.0;
const KEY_BACKSPACE: &str = "backspace";
const KEY_DELETE: &str = "delete";
const KEY_LEFT: &str = "left";
const KEY_RIGHT: &str = "right";
const KEY_HOME: &str = "home";
const KEY_END: &str = "end";
const KEY_SELECT_ALL: &str = "a";
const KEY_COPY: &str = "c";
const KEY_CUT: &str = "x";
const KEY_PASTE: &str = "v";

#[derive(Clone, Copy)]
struct Caret {
    field: u64,
    anchor: usize,
    cursor: usize,
}

const UNCLAIMED: Caret = Caret { field: 0, anchor: AT_END, cursor: AT_END };

thread_local! {
    static CARET: Cell<Caret> = const { Cell::new(UNCLAIMED) };
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
    static ECHO: Cell<Rc<str>> = Cell::new(Rc::from(""));
    static PREEDIT: Cell<Rc<str>> = Cell::new(Rc::from(""));
    static SNAPSHOT: Cell<Rc<str>> = Cell::new(Rc::from(""));
    static LAYOUT: Cell<Option<TextLayout>> = const { Cell::new(None) };
}

fn peek<T: Default + Clone + 'static>(key: &'static LocalKey<Cell<T>>) -> T {
    let value = key.take();
    key.set(value.clone());
    value
}

fn field_hash(id: &ElementId) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

fn claim(field: u64) {
    if CARET.get().field != field {
        CARET.set(Caret { field, anchor: AT_END, cursor: AT_END });
    }
}

fn boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn previous_boundary(text: &str, index: usize) -> usize {
    text[..index].char_indices().next_back().map_or(0, |(start, _)| start)
}

fn next_boundary(text: &str, index: usize) -> usize {
    text[index..].chars().next().map_or(index, |next| index + next.len_utf8())
}

fn selection(text: &str) -> (usize, usize) {
    let caret = CARET.get();
    (boundary(text, caret.anchor), boundary(text, caret.cursor))
}

fn select(text_len: usize, anchor: usize, cursor: usize) {
    let normalised = |index: usize| if index >= text_len { AT_END } else { index };
    CARET.set(Caret { anchor: normalised(anchor), cursor: normalised(cursor), ..CARET.get() });
}

fn replaced(text: &str, range: Range<usize>, insert: &str) -> String {
    let mut edited = String::with_capacity(text.len() + insert.len());
    edited.push_str(&text[..range.start]);
    edited.push_str(insert);
    edited.push_str(&text[range.end..]);
    let end = range.start + insert.len();
    select(edited.len(), end, end);
    edited
}

fn word_at(text: &str, index: usize) -> Range<usize> {
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let start = text[..index]
        .char_indices()
        .rev()
        .take_while(|(_, character)| is_word(*character))
        .last()
        .map_or(index, |(start, _)| start);
    let end = text[index..]
        .char_indices()
        .find(|(_, character)| !is_word(*character))
        .map_or(text.len(), |(offset, _)| index + offset);
    if start == end { index..next_boundary(text, index) } else { start..end }
}

fn press(field: u64, text: &str, index: usize, click_count: usize, extend: bool) {
    claim(field);
    let index = boundary(text, index);
    let (anchor, _) = selection(text);
    let (anchor, cursor) = if click_count >= LINE_CLICKS {
        (0, text.len())
    } else if click_count == WORD_CLICKS {
        let word = word_at(text, index);
        (word.start, word.end)
    } else if extend {
        (anchor, index)
    } else {
        (index, index)
    };
    select(text.len(), anchor, cursor);
    DRAGGING.set(true);
}

fn drag(field: u64, text: &str, index: usize) -> bool {
    if !DRAGGING.get() || CARET.get().field != field {
        return false;
    }
    let (anchor, _) = selection(text);
    select(text.len(), anchor, boundary(text, index));
    true
}

fn index_at(layout: &TextLayout, position: Point<Pixels>) -> usize {
    let (Ok(index) | Err(index)) = layout.index_for_position(position);
    index
}

fn copy_selection(text: &str, selected: &Range<usize>, cx: &App) {
    if !selected.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(text[selected.clone()].to_owned()));
    }
}

fn clipboard_edit(
    text: &str,
    selected: Range<usize>,
    key: &str,
    multiline: bool,
    cx: &App,
) -> Option<String> {
    match key {
        KEY_SELECT_ALL => {
            select(text.len(), 0, text.len());
            Some(text.to_owned())
        }
        KEY_COPY => {
            copy_selection(text, &selected, cx);
            None
        }
        KEY_CUT if !selected.is_empty() => {
            copy_selection(text, &selected, cx);
            Some(replaced(text, selected, ""))
        }
        KEY_PASTE => {
            let pasted = cx.read_from_clipboard()?.text()?;
            let pasted: String = if multiline {
                pasted
            } else {
                pasted.chars().filter(|character| !character.is_control()).collect()
            };
            Some(replaced(text, selected, &pasted))
        }
        _ => None,
    }
}

fn erased(text: &str, selected: Range<usize>, forward: bool) -> String {
    let range = if !selected.is_empty() {
        selected
    } else if forward {
        selected.start..next_boundary(text, selected.end)
    } else {
        previous_boundary(text, selected.start)..selected.start
    };
    replaced(text, range, "")
}

fn moved(
    text: &str,
    key: &str,
    (anchor, cursor): (usize, usize),
    selected: &Range<usize>,
    extend: bool,
) -> Option<String> {
    let collapse = !extend && !selected.is_empty();
    let target = match key {
        KEY_LEFT if collapse => selected.start,
        KEY_RIGHT if collapse => selected.end,
        KEY_LEFT => previous_boundary(text, cursor),
        KEY_RIGHT => next_boundary(text, cursor),
        KEY_HOME => 0,
        KEY_END => text.len(),
        _ => return None,
    };
    select(text.len(), if extend { anchor } else { target }, target);
    Some(text.to_owned())
}

pub(crate) fn edit(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> Option<String> {
    ECHO.take();
    let (anchor, cursor) = selection(text);
    let selected = anchor.min(cursor)..anchor.max(cursor);
    let key = keystroke.key.as_str();
    if keystroke.modifiers.platform || keystroke.modifiers.control {
        return clipboard_edit(text, selected, key, multiline, cx);
    }
    match key {
        KEY_BACKSPACE => Some(erased(text, selected, false)),
        KEY_DELETE => Some(erased(text, selected, true)),
        KEY_ENTER if multiline => Some(replaced(text, selected, LINE_BREAK)),
        _ => {
            let extend = keystroke.modifiers.shift;
            if let Some(moved) = moved(text, key, (anchor, cursor), &selected, extend) {
                return Some(moved);
            }
            let inserted = keystroke.key_char.as_deref()?;
            if inserted.is_empty() || inserted.chars().any(char::is_control) {
                return None;
            }
            if !key.is_empty() {
                ECHO.set(Rc::from(inserted));
            }
            Some(replaced(text, selected, inserted))
        }
    }
}

pub fn edited_query(query: &str, keystroke: &Keystroke, cx: &App) -> Option<String> {
    edit(query, keystroke, false, cx)
}

pub fn edited_filter(query: &str, keystroke: &Keystroke, cx: &App) -> Option<String> {
    if keystroke.key == KEY_ESCAPE {
        return (!query.is_empty()).then(String::new);
    }
    edited_query(query, keystroke, cx)
}

pub fn edited_text(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> Option<String> {
    edit(text, keystroke, multiline, cx)
}

pub enum FieldKey {
    Submit,
    Next,
    Leave,
    Edit(String),
    Idle,
}

pub fn field_key(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> FieldKey {
    match keystroke.key.as_str() {
        KEY_ENTER if !multiline => FieldKey::Submit,
        KEY_TAB => FieldKey::Next,
        KEY_ESCAPE => FieldKey::Leave,
        _ => match edited_text(text, keystroke, multiline, cx) {
            Some(edited) => FieldKey::Edit(edited),
            None => FieldKey::Idle,
        },
    }
}

fn utf16_at(text: &str, byte: usize) -> usize {
    text[..boundary(text, byte)].encode_utf16().count()
}

fn byte_at(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        if units >= utf16 {
            return index;
        }
        units += character.len_utf16();
    }
    text.len()
}

fn byte_range(text: &str, utf16: Range<usize>) -> Range<usize> {
    byte_at(text, utf16.start)..byte_at(text, utf16.end)
}

fn utf16_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    utf16_at(text, bytes.start)..utf16_at(text, bytes.end)
}

fn commit_keystroke(text: &str) -> Keystroke {
    Keystroke {
        modifiers: Modifiers::default(),
        key: String::new(),
        key_char: Some(text.to_owned()),
    }
}

struct TextEditor;

struct TextEditorHandle(Entity<TextEditor>);

impl Global for TextEditorHandle {}

fn text_editor(cx: &mut App) -> Entity<TextEditor> {
    if let Some(handle) = cx.try_global::<TextEditorHandle>() {
        return handle.0.clone();
    }
    let created = cx.new(|_| TextEditor);
    cx.set_global(TextEditorHandle(created.clone()));
    created
}

impl EntityInputHandler for TextEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = peek(&SNAPSHOT);
        let bytes = byte_range(&text, range);
        adjusted_range.replace(utf16_range(&text, bytes.clone()));
        text.get(bytes).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let text = peek(&SNAPSHOT);
        let (anchor, cursor) = selection(&text);
        Some(UTF16Selection {
            range: utf16_range(&text, anchor.min(cursor)..anchor.max(cursor)),
            reversed: anchor > cursor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let preedit = peek(&PREEDIT);
        if preedit.is_empty() {
            return None;
        }
        let text = peek(&SNAPSHOT);
        let (_, cursor) = selection(&text);
        let start = utf16_at(&text, cursor);
        Some(start..start + preedit.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        PREEDIT.set(Rc::from(""));
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composed = !peek(&PREEDIT).is_empty();
        PREEDIT.set(Rc::from(""));
        let echoed = ECHO.take();
        if !composed && !text.is_empty() && *echoed == *text {
            return;
        }
        if let (false, Some(range)) = (composed, range) {
            let snapshot = peek(&SNAPSHOT);
            let bytes = byte_range(&snapshot, range);
            select(snapshot.len(), bytes.start, bytes.end);
        }
        window.dispatch_keystroke(commit_keystroke(text), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        PREEDIT.set(Rc::from(new_text));
        window.refresh();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = peek(&LAYOUT)?;
        let text = peek(&SNAPSHOT);
        let origin = layout.position_for_index(byte_range(&text, range_utf16).start)?;
        Some(Bounds::new(origin, size(px(CARET_WIDTH_PX), layout.line_height())))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = peek(&LAYOUT)?;
        Some(utf16_at(&peek(&SNAPSHOT), index_at(&layout, point)))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let text = peek(&SNAPSHOT);
        let bytes = byte_range(&text, range_utf16);
        select(text.len(), bytes.start, bytes.end);
    }
}

fn input_registration(text: &str, layout: Option<TextLayout>) -> impl IntoElement {
    let snapshot: Rc<str> = Rc::from(text);
    canvas(
        |bounds, _, _| bounds,
        move |_, bounds, window, cx| {
            SNAPSHOT.set(snapshot);
            LAYOUT.set(layout);
            if let Some(focus) = window.focused(cx) {
                let editor = text_editor(cx);
                window.handle_input(&focus, ElementInputHandler::new(bounds, editor), cx);
            }
        },
    )
    .absolute()
    .size_full()
}

fn pointer_handlers(surface: Div, field: u64, text: &str, layout: TextLayout) -> Div {
    let owned: Rc<str> = Rc::from(text);
    let (pressed_text, pressed_layout) = (owned.clone(), layout.clone());
    surface
        .on_mouse_down(MouseButton::Left, move |event, window, _| {
            let index = index_at(&pressed_layout, event.position);
            press(field, &pressed_text, index, event.click_count, event.modifiers.shift);
            window.refresh();
        })
        .on_mouse_move(move |event, window, _| {
            if event.dragging() && drag(field, &owned, index_at(&layout, event.position)) {
                window.refresh();
            }
        })
        .on_mouse_up(MouseButton::Left, |_, _, _| DRAGGING.set(false))
        .on_mouse_up_out(MouseButton::Left, |_, _, _| DRAGGING.set(false))
}

fn composed(text: &str, cursor: usize, preedit: &str) -> String {
    let mut shown = String::with_capacity(text.len() + preedit.len());
    shown.push_str(&text[..cursor]);
    shown.push_str(preedit);
    shown.push_str(&text[cursor..]);
    shown
}

pub fn editable_text(id: &ElementId, text: &str, placeholder: &'static str, focused: bool) -> Div {
    let field = field_hash(id);
    if focused {
        claim(field);
    }
    let palette = theme::palette();
    let (anchor, cursor) = selection(text);
    let preedit = if focused { peek(&PREEDIT) } else { Rc::from("") };
    let shown = composed(text, cursor, &preedit);
    let mut surface = div().relative();
    let mut layout = None;
    if shown.is_empty() {
        surface = surface.text_color(rgb(palette.text_muted)).child(placeholder);
    } else {
        let marked = if preedit.is_empty() {
            anchor.min(cursor)..anchor.max(cursor)
        } else {
            cursor..cursor + preedit.len()
        };
        let highlight = HighlightStyle {
            background_color: Some(palette.accent_bg.rgba().into()),
            ..HighlightStyle::default()
        };
        let marks = (focused && !marked.is_empty()).then_some((marked, highlight));
        let styled = StyledText::new(SharedString::from(shown)).with_highlights(marks);
        let measured = styled.layout().clone();
        surface = surface.child(styled);
        if preedit.is_empty() {
            surface = pointer_handlers(surface, field, text, measured.clone());
        }
        layout = Some(measured);
    }
    if focused {
        surface = surface.child(input_registration(text, layout));
    }
    surface
}

pub fn text_input(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
) -> Stateful<gpui::Div> {
    text_input_flagged(id, text, placeholder, focused, min_height_px, false)
}

pub fn text_input_flagged(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
    invalid: bool,
) -> Stateful<gpui::Div> {
    let palette = theme::palette();
    let border = match (invalid, focused) {
        (true, _) => palette.danger,
        (false, true) => palette.text_muted,
        (false, false) => palette.control_border,
    };
    input_field(id, text, placeholder, focused, min_height_px, border)
}

pub fn text_input_embedded(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
) -> Stateful<gpui::Div> {
    let palette = theme::palette();
    let border = if focused { palette.text_muted } else { palette.surface_sunken };
    input_field(id, text, placeholder, focused, min_height_px, border)
}

fn input_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
    border: u32,
) -> Stateful<gpui::Div> {
    let id = id.into();
    let shown = editable_text(&id, text, placeholder, focused);
    div()
        .id(id)
        .key_context(TEXT_FIELD_CONTEXT)
        .w_full()
        .min_h(px(min_height_px))
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(theme::palette().surface_sunken))
        .text_sm()
        .child(shown)
}
