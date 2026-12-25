use std::ops::Range;

use gitvane_terminal::{
    KeyCode, KeyModifiers, KeyPress, MouseButton as TerminalMouseButton, MouseEventKind,
    MouseReport, PastePreview, ScrollBy, SelectionChange, SelectionKind,
};
use gpui::{
    Bounds, ClipboardItem, Context, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollEvent, UTF16Selection, Window,
};

use super::{TerminalView, TerminalViewEvent};
use crate::atoms::cell_bounds;
use crate::model::{TerminalPanelAction, terminal_line_for_row, terminal_send_text};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPasteRequest {
    pub text: String,
    pub preview: PastePreview,
}

fn modifiers_of(modifiers: Modifiers) -> KeyModifiers {
    KeyModifiers {
        shift: modifiers.shift,
        control: modifiers.control,
        alt: modifiers.alt,
        command: modifiers.platform,
    }
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let character = chars.next()?;
    chars.next().is_none().then_some(character)
}

fn named_key_code(key: &str) -> Option<KeyCode> {
    match key {
        "tab" => Some(KeyCode::Tab),
        "enter" => Some(KeyCode::Enter),
        "backspace" => Some(KeyCode::Backspace),
        "delete" => Some(KeyCode::Delete),
        "escape" => Some(KeyCode::Escape),
        "left" => Some(KeyCode::Left),
        "right" => Some(KeyCode::Right),
        "up" => Some(KeyCode::Up),
        "down" => Some(KeyCode::Down),
        "pageup" => Some(KeyCode::PageUp),
        "pagedown" => Some(KeyCode::PageDown),
        "insert" => Some(KeyCode::Insert),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        _ => key
            .strip_prefix('f')
            .and_then(|digits| digits.parse::<u8>().ok())
            .map(KeyCode::Function),
    }
}

fn primary_modifier_held(modifiers: &Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control }
}

fn is_copy_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        keystroke.modifiers.platform && !keystroke.modifiers.control && keystroke.key == "c"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "c"
    }
}

fn is_paste_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        keystroke.modifiers.platform && !keystroke.modifiers.control && keystroke.key == "v"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "v"
    }
}

fn is_new_tab_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        keystroke.modifiers.platform && !keystroke.modifiers.control && keystroke.key == "t"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "t"
    }
}

fn is_close_tab_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        keystroke.modifiers.platform && !keystroke.modifiers.control && keystroke.key == "w"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "w"
    }
}

fn is_search_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        keystroke.modifiers.platform && !keystroke.modifiers.control && keystroke.key == "f"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "f"
    }
}

impl TerminalView {
    fn cell_width_px(&self) -> f32 {
        f32::from(self.size.cell_width).max(1.0)
    }

    fn cell_height_px(&self) -> f32 {
        f32::from(self.size.cell_height).max(1.0)
    }

    fn cell_at(&self, position: Point<Pixels>, bounds: Bounds<Pixels>) -> (u16, u16) {
        let relative_x = (f32::from(position.x) - f32::from(bounds.origin.x)).max(0.0);
        let relative_y = (f32::from(position.y) - f32::from(bounds.origin.y)).max(0.0);
        let column = (relative_x / self.cell_width_px()) as u16;
        let row = (relative_y / self.cell_height_px()) as u16;
        (column, row)
    }

    fn line_for(&self, row: u16) -> i32 {
        terminal_line_for_row(self.snapshot.display_offset, row)
    }

    fn send(&mut self, key: KeyPress, cx: &mut Context<Self>) {
        if let Err(error) = self.session().send_key(key) {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
    }

    pub(super) fn request_paste(&mut self, text: String, cx: &mut Context<Self>) {
        match self.session().paste(&text) {
            Ok(None) => {}
            Ok(Some(preview)) => {
                cx.emit(TerminalViewEvent::PasteNeedsConfirmation(TerminalPasteRequest {
                    text,
                    preview,
                }));
            }
            Err(error) => cx.emit(TerminalViewEvent::InputRejected(error)),
        }
    }

    pub fn confirm_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.session().paste_confirmed(text) {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.session().selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.request_paste(text, cx);
        }
    }

    pub(super) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if is_copy_shortcut(keystroke) {
            self.copy_selection(cx);
            cx.stop_propagation();
            return;
        }
        if is_paste_shortcut(keystroke) {
            self.paste_from_clipboard(cx);
            cx.stop_propagation();
            return;
        }
        if is_new_tab_shortcut(keystroke) {
            cx.emit(TerminalViewEvent::PanelAction(TerminalPanelAction::NewTab));
            cx.stop_propagation();
            return;
        }
        if is_close_tab_shortcut(keystroke) {
            cx.emit(TerminalViewEvent::PanelAction(TerminalPanelAction::CloseTab(self.id)));
            cx.stop_propagation();
            return;
        }
        if is_search_shortcut(keystroke) {
            cx.emit(TerminalViewEvent::PanelAction(TerminalPanelAction::ToggleSearch));
            cx.stop_propagation();
            return;
        }
        let modifiers = modifiers_of(keystroke.modifiers);
        if let Some(code) = named_key_code(&keystroke.key) {
            self.send(KeyPress { code, modifiers }, cx);
            cx.stop_propagation();
            return;
        }
        if keystroke.modifiers.control {
            if let Some(character) = single_char(&keystroke.key) {
                self.send(KeyPress { code: KeyCode::Char(character), modifiers }, cx);
                cx.stop_propagation();
            }
            return;
        }
        if keystroke.modifiers.alt {
            if cfg!(target_os = "macos")
                && let Some(character) = keystroke.key_char.as_deref().and_then(single_char)
            {
                let sent_modifiers = KeyModifiers { alt: false, ..modifiers };
                self.send(
                    KeyPress { code: KeyCode::Char(character), modifiers: sent_modifiers },
                    cx,
                );
                cx.stop_propagation();
                return;
            }
            let typed = match keystroke.key_char.as_deref() {
                Some(text) => text,
                None => keystroke.key.as_str(),
            };
            if let Some(character) = single_char(typed) {
                self.send(KeyPress { code: KeyCode::Char(character), modifiers }, cx);
                cx.stop_propagation();
            }
        }
    }

    pub(super) fn handle_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / self.cell_height_px(),
        };
        if lines == 0.0 {
            return;
        }
        if let Err(error) = self.session().scroll(ScrollBy::Lines(-(lines.round() as i32))) {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
        cx.notify();
    }

    pub(super) fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        if event.button == MouseButton::Middle {
            if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
                self.request_paste(text, cx);
            }
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let bounds = self.bounds_handle.bounds();
        let (column, row) = self.cell_at(event.position, bounds);
        if self.snapshot.modes.mouse_reporting && !event.modifiers.shift {
            let report = MouseReport {
                kind: MouseEventKind::Down,
                button: TerminalMouseButton::Left,
                column,
                row,
                modifiers: modifiers_of(event.modifiers),
            };
            if let Err(error) = self.session().send_mouse(report) {
                cx.emit(TerminalViewEvent::InputRejected(error));
            }
            return;
        }
        let kind = match event.click_count {
            1 => SelectionKind::Simple,
            2 => SelectionKind::Word,
            _ => SelectionKind::Line,
        };
        let line = self.line_for(row);
        if let Err(error) =
            self.session().select(SelectionChange::Start { kind, column, row: line })
        {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
        self.selecting = true;
        cx.notify();
    }

    pub(super) fn handle_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting || !event.dragging() {
            return;
        }
        let bounds = self.bounds_handle.bounds();
        let (column, row) = self.cell_at(event.position, bounds);
        let line = self.line_for(row);
        if let Err(error) = self.session().select(SelectionChange::Extend { column, row: line }) {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
        cx.notify();
    }

    pub(super) fn handle_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting {
            self.selecting = false;
            if cfg!(target_os = "linux")
                && let Some(text) = self.session().selected_text()
            {
                cx.write_to_primary(ClipboardItem::new_string(text));
            }
            return;
        }
        if event.button != MouseButton::Left || !primary_modifier_held(&event.modifiers) {
            return;
        }
        let bounds = self.bounds_handle.bounds();
        let (column, row) = self.cell_at(event.position, bounds);
        let line = self.line_for(row);
        let Some(link) = self
            .session()
            .links_in_line(line)
            .into_iter()
            .find(|link| (link.start_column..link.end_column).contains(&column))
        else {
            return;
        };
        cx.emit(TerminalViewEvent::LinkActivated(link.kind));
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let units: Vec<u16> = self.composing.encode_utf16().collect();
        let end = range.end.min(units.len());
        let start = range.start.min(end);
        *adjusted_range = Some(start..end);
        String::from_utf16(&units[start..end]).ok()
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let length = self.composing.encode_utf16().count();
        Some(UTF16Selection { range: length..length, reversed: false })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.request_paste(text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        if let Err(error) = terminal_send_text(self.session(), text) {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = new_text.to_owned();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(cell_bounds(
            element_bounds,
            usize::from(self.snapshot.cursor.column),
            self.snapshot.cursor.row,
            self.cell_width_px(),
            self.cell_height_px(),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
