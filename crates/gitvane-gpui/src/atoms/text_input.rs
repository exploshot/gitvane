use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, Div, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, HighlightStyle, Keystroke, Modifiers, MouseButton, Pixels, Point,
    SharedString, Stateful, StyledText, TextLayout, UTF16Selection, Window, canvas, div, fill, px,
    rgb, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::element_ids::{
    KEY_BACKSPACE, KEY_DELETE, KEY_END, KEY_ENTER, KEY_ESCAPE, KEY_HOME, KEY_LEFT, KEY_RIGHT,
    KEY_TAB,
};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const LINE_BREAK: &str = "\n";
const WORD_CLICKS: usize = 2;
const LINE_CLICKS: usize = 3;
const CARET_WIDTH_PX: f32 = 1.0;
const KEY_SELECT_ALL: &str = "a";
const KEY_COPY: &str = "c";
const KEY_CUT: &str = "x";
const KEY_PASTE: &str = "v";

struct TextEditor;

#[derive(Default)]
struct State {
    selections: HashMap<u64, (usize, usize)>,
    active: u64,
    snapshot: Rc<str>,
    echo: Rc<str>,
    preedit: Rc<str>,
    layout: Option<TextLayout>,
    editor: Option<Entity<TextEditor>>,
    dragging: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn state<R>(access: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(access)
}

fn field_hash(id: &ElementId) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

fn claim(field: u64) {
    state(|current| {
        if current.active != field {
            current.selections.remove(&field);
        }
        current.active = field;
    });
}

fn repaint(cx: &App) {
    cx.spawn(async |cx| cx.update(|cx| cx.refresh_windows())).detach();
}

fn boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn previous_boundary(text: &str, index: usize) -> usize {
    text[..index].grapheme_indices(true).next_back().map_or(0, |(start, _)| start)
}

fn next_boundary(text: &str, index: usize) -> usize {
    text[index..].graphemes(true).next().map_or(index, |next| index + next.len())
}

fn selection(text: &str) -> (usize, usize) {
    state(|current| match current.selections.get(&current.active) {
        Some(&(anchor, cursor)) if *current.snapshot == *text => {
            (boundary(text, anchor), boundary(text, cursor))
        }
        _ => (text.len(), text.len()),
    })
}

fn select(text: &str, anchor: usize, cursor: usize) {
    state(|current| {
        current.snapshot = Rc::from(text);
        current.selections.insert(current.active, (anchor, cursor));
    });
}

fn spliced(text: &str, range: Range<usize>, insert: &str) -> String {
    [&text[..range.start], insert, &text[range.end..]].concat()
}

fn replaced(text: &str, range: Range<usize>, insert: &str) -> String {
    let end = range.start + insert.len();
    let edited = spliced(text, range, insert);
    select(&edited, end, end);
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
    select(text, anchor, cursor);
    state(|current| current.dragging = true);
}

fn drag(field: u64, text: &str, index: usize) -> bool {
    if !state(|current| current.dragging && current.active == field) {
        return false;
    }
    let (anchor, _) = selection(text);
    select(text, anchor, boundary(text, index));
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
            select(text, 0, text.len());
            repaint(cx);
            None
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
) -> bool {
    let collapse = !extend && !selected.is_empty();
    let target = match key {
        KEY_LEFT if collapse => selected.start,
        KEY_RIGHT if collapse => selected.end,
        KEY_LEFT => previous_boundary(text, cursor),
        KEY_RIGHT => next_boundary(text, cursor),
        KEY_HOME => 0,
        KEY_END => text.len(),
        _ => return false,
    };
    select(text, if extend { anchor } else { target }, target);
    true
}

pub fn edited_text(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> Option<String> {
    state(|current| current.echo = Rc::from(""));
    let (anchor, cursor) = selection(text);
    let selected = anchor.min(cursor)..anchor.max(cursor);
    let key = keystroke.key.as_str();
    let edited = if keystroke.modifiers.platform || keystroke.modifiers.control {
        clipboard_edit(text, selected, key, multiline, cx)
    } else {
        match key {
            KEY_BACKSPACE => Some(erased(text, selected, false)),
            KEY_DELETE => Some(erased(text, selected, true)),
            KEY_ENTER if multiline => Some(replaced(text, selected, LINE_BREAK)),
            _ if moved(text, key, (anchor, cursor), &selected, keystroke.modifiers.shift) => {
                repaint(cx);
                None
            }
            _ => {
                let inserted = keystroke.key_char.as_deref()?;
                if inserted.is_empty() || inserted.chars().any(char::is_control) {
                    return None;
                }
                if !key.is_empty() {
                    state(|current| current.echo = Rc::from(inserted));
                }
                Some(replaced(text, selected, inserted))
            }
        }
    };
    edited.filter(|edited| edited != text)
}

pub fn edited_query(query: &str, keystroke: &Keystroke, cx: &App) -> Option<String> {
    edited_text(query, keystroke, false, cx)
}

pub fn edited_filter(query: &str, keystroke: &Keystroke, cx: &App) -> Option<String> {
    if keystroke.key == KEY_ESCAPE {
        return (!query.is_empty()).then(String::new);
    }
    edited_query(query, keystroke, cx)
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

fn text_editor(cx: &mut App) -> Entity<TextEditor> {
    if let Some(editor) = state(|current| current.editor.clone()) {
        return editor;
    }
    let created = cx.new(|_| TextEditor);
    state(|current| current.editor = Some(created.clone()));
    created
}

fn snapshot() -> Rc<str> {
    state(|current| current.snapshot.clone())
}

impl EntityInputHandler for TextEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = snapshot();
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
        let text = snapshot();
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
        let preedit = state(|current| current.preedit.clone());
        if preedit.is_empty() {
            return None;
        }
        let text = snapshot();
        let (_, cursor) = selection(&text);
        let start = utf16_at(&text, cursor);
        Some(start..start + preedit.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        state(|current| current.preedit = Rc::from(""));
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (composed, echoed) = state(|current| {
            let composed = !current.preedit.is_empty();
            current.preedit = Rc::from("");
            (composed, std::mem::take(&mut current.echo))
        });
        if !composed && !text.is_empty() && *echoed == *text {
            return;
        }
        if let (false, Some(range)) = (composed, range) {
            let snapshot = snapshot();
            let bytes = byte_range(&snapshot, range);
            select(&snapshot, bytes.start, bytes.end);
        }
        let commit = Keystroke {
            modifiers: Modifiers::default(),
            key: String::new(),
            key_char: Some(text.to_owned()),
        };
        window.dispatch_keystroke(commit, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        state(|current| current.preedit = Rc::from(new_text));
        window.refresh();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = state(|current| current.layout.clone())?;
        let text = snapshot();
        let origin = layout.position_for_index(byte_range(&text, range_utf16).start)?;
        Some(Bounds::new(origin, size(px(CARET_WIDTH_PX), layout.line_height())))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = state(|current| current.layout.clone())?;
        Some(utf16_at(&snapshot(), index_at(&layout, point)))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let text = snapshot();
        let bytes = byte_range(&text, range_utf16);
        select(&text, bytes.start, bytes.end);
    }
}

fn input_registration(
    text: &str,
    layout: Option<TextLayout>,
    caret: Option<usize>,
) -> impl IntoElement {
    let text: Rc<str> = Rc::from(text);
    canvas(
        |bounds, _, _| bounds,
        move |_, bounds, window, cx| {
            state(|current| {
                current.snapshot = text;
                current.layout = layout.clone();
            });
            if let Some(origin) = layout.as_ref().zip(caret).and_then(|(layout, index)| {
                Some((layout.position_for_index(index)?, layout.line_height()))
            }) {
                let caret_bounds = Bounds::new(origin.0, size(px(CARET_WIDTH_PX), origin.1));
                window.paint_quad(fill(caret_bounds, rgb(theme::palette().text)));
            }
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
        .on_mouse_up(MouseButton::Left, |_, _, _| state(|current| current.dragging = false))
        .on_mouse_up_out(MouseButton::Left, |_, _, _| state(|current| current.dragging = false))
}

pub fn editable_text(id: &ElementId, text: &str, placeholder: &'static str, focused: bool) -> Div {
    let field = field_hash(id);
    if focused {
        claim(field);
    }
    let palette = theme::palette();
    let (anchor, cursor) = if focused { selection(text) } else { (0, 0) };
    let preedit = if focused { state(|current| current.preedit.clone()) } else { Rc::from("") };
    let shown = spliced(text, cursor..cursor, &preedit);
    let marked = if preedit.is_empty() {
        anchor.min(cursor)..anchor.max(cursor)
    } else {
        cursor..cursor + preedit.len()
    };
    let caret = (focused && marked.is_empty()).then_some(cursor + preedit.len());
    let mut surface = div().relative();
    let mut layout = None;
    if shown.is_empty() {
        surface = surface.text_color(rgb(palette.text_muted)).child(placeholder);
    } else {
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
        surface = surface.child(input_registration(text, layout, caret));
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
