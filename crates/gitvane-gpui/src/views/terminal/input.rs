use std::ops::Range;

use gitvane_terminal::{
    KeyCode, KeyModifiers, KeyPress, KeypadKey, MouseButton as TerminalMouseButton, MouseEventKind,
    MouseReport, PastePreview, ScrollBy, SelectionChange, SelectionKind,
};
use gpui::{
    Bounds, ClipboardItem, Context, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, UTF16Selection, Window,
};
use shared_errors::{Error, TerminalError};

use super::{ArmedLink, TerminalView, TerminalViewEvent};
use crate::atoms::cell_bounds;
use crate::model::{TerminalPanelAction, take_whole_lines, terminal_line_for_row};
use crate::theme;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn read_primary_selection(cx: &mut Context<TerminalView>) -> Option<String> {
    cx.read_from_primary().and_then(|item| item.text())
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn read_primary_selection(_cx: &mut Context<TerminalView>) -> Option<String> {
    None
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn write_primary_selection(cx: &mut Context<TerminalView>, text: String) {
    cx.write_to_primary(ClipboardItem::new_string(text));
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn write_primary_selection(_cx: &mut Context<TerminalView>, _text: String) {}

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
        "space" => Some(KeyCode::Char(' ')),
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
        "add" => Some(KeyCode::Keypad(KeypadKey::Add)),
        "subtract" => Some(KeyCode::Keypad(KeypadKey::Subtract)),
        "multiply" => Some(KeyCode::Keypad(KeypadKey::Multiply)),
        "divide" => Some(KeyCode::Keypad(KeypadKey::Divide)),
        "decimal" => Some(KeyCode::Keypad(KeypadKey::Decimal)),
        "separator" => Some(KeyCode::Keypad(KeypadKey::Separator)),
        "equal" => Some(KeyCode::Keypad(KeypadKey::Equal)),
        _ => key
            .strip_prefix('f')
            .and_then(|digits| digits.parse::<u8>().ok())
            .map(KeyCode::Function),
    }
}

fn primary_modifier_held(modifiers: &Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control }
}

fn is_command(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    modifiers.platform && !modifiers.control && !modifiers.shift && !modifiers.alt
}

fn is_copy_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        is_command(keystroke) && keystroke.key == "c"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "c"
    }
}

fn is_paste_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        is_command(keystroke) && keystroke.key == "v"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "v"
    }
}

fn is_new_tab_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        is_command(keystroke) && keystroke.key == "t"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "t"
    }
}

fn is_close_tab_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        is_command(keystroke) && keystroke.key == "w"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "w"
    }
}

fn is_search_shortcut(keystroke: &Keystroke) -> bool {
    if cfg!(target_os = "macos") {
        is_command(keystroke) && keystroke.key == "f"
    } else {
        keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "f"
    }
}

fn is_next_tab_shortcut(keystroke: &Keystroke) -> bool {
    keystroke.modifiers.control && !keystroke.modifiers.shift && keystroke.key == "tab"
}

fn is_previous_tab_shortcut(keystroke: &Keystroke) -> bool {
    keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "tab"
}

fn page_scroll(keystroke: &Keystroke) -> Option<ScrollBy> {
    if is_command(keystroke) {
        return match keystroke.key.as_str() {
            "up" => Some(ScrollBy::Top),
            "down" => Some(ScrollBy::Bottom),
            _ => None,
        };
    }
    if !keystroke.modifiers.shift {
        return None;
    }
    match keystroke.key.as_str() {
        "pageup" => Some(ScrollBy::PageUp),
        "pagedown" => Some(ScrollBy::PageDown),
        _ => None,
    }
}

fn terminal_mouse_button(button: MouseButton) -> TerminalMouseButton {
    match button {
        MouseButton::Left => TerminalMouseButton::Left,
        MouseButton::Right => TerminalMouseButton::Right,
        MouseButton::Middle => TerminalMouseButton::Middle,
        MouseButton::Navigate(_) => TerminalMouseButton::None,
    }
}

fn is_ended(error: &Error) -> bool {
    matches!(error, Error::Terminal { reason: TerminalError::Ended })
}

impl TerminalView {
    fn cell_width_px(&self) -> f32 {
        self.glyph_size_px.0.max(1.0)
    }

    fn cell_height_px(&self) -> f32 {
        self.glyph_size_px.1.max(1.0)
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

    fn link_at(&self, position: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<ArmedLink> {
        if !bounds.contains(&position) {
            return None;
        }
        let (column, row) = self.cell_at(position, bounds);
        let line = self.line_for(row);
        self.session()
            .links_in_line(line)
            .into_iter()
            .find(|link| (link.start_column..link.end_column).contains(&column))
            .map(|link| ArmedLink { line, link })
    }

    fn report_terminal_error(&mut self, error: Error, cx: &mut Context<Self>) {
        if is_ended(&error) {
            if self.ended_hint_shown {
                return;
            }
            self.ended_hint_shown = true;
        }
        cx.emit(TerminalViewEvent::InputRejected(error));
    }

    fn send(&mut self, key: KeyPress, cx: &mut Context<Self>) {
        if let Err(error) = self.session().send_key(key) {
            self.report_terminal_error(error, cx);
        }
    }

    fn report_mouse(
        &mut self,
        kind: MouseEventKind,
        button: TerminalMouseButton,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.surface_bounds.get();
        let (column, row) = self.cell_at(position, bounds);
        let report = MouseReport { kind, button, column, row, modifiers: modifiers_of(modifiers) };
        if let Err(error) = self.session().send_mouse(report)
            && !is_ended(&error)
        {
            cx.emit(TerminalViewEvent::InputRejected(error));
        }
    }

    pub(super) fn request_paste(&mut self, text: String, cx: &mut Context<Self>) {
        match self.session().paste(&text, self.ask_before_multiline_paste) {
            Ok(None) => {}
            Ok(Some(preview)) => {
                cx.emit(TerminalViewEvent::PasteNeedsConfirmation(TerminalPasteRequest {
                    text,
                    preview,
                }));
            }
            Err(error) => self.report_terminal_error(error, cx),
        }
    }

    pub fn replace_selected_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.request_paste(text.to_owned(), cx);
    }

    fn commit_typed_text(&mut self, text: String, cx: &mut Context<Self>) {
        match self.session().send_text(&text, self.ask_before_multiline_paste) {
            Ok(()) => {}
            Err(Error::Terminal { reason: TerminalError::TextRequiresConfirmation }) => {
                self.request_paste(text, cx);
            }
            Err(error) => self.report_terminal_error(error, cx),
        }
    }

    pub fn confirm_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.session().paste_confirmed(text) {
            self.report_terminal_error(error, cx);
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

    fn update_hover(
        &mut self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.surface_bounds.get();
        let hovered = primary_modifier_held(&modifiers).then(|| self.link_at(position, bounds));
        let hovered = hovered.flatten();
        if hovered != self.hovered_link {
            self.hovered_link = hovered;
            cx.notify();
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
        if is_next_tab_shortcut(keystroke) {
            cx.emit(TerminalViewEvent::PanelAction(TerminalPanelAction::SelectNextTab));
            cx.stop_propagation();
            return;
        }
        if is_previous_tab_shortcut(keystroke) {
            cx.emit(TerminalViewEvent::PanelAction(TerminalPanelAction::SelectPreviousTab));
            cx.stop_propagation();
            return;
        }
        if let Some(scroll) = page_scroll(keystroke) {
            if let Err(error) = self.session().scroll(scroll) {
                cx.emit(TerminalViewEvent::InputRejected(error));
            }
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
            let option_composes = cfg!(target_os = "macos")
                && keystroke.key_char.as_deref().is_some_and(|text| !text.is_empty());
            if option_composes {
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

    pub(super) fn handle_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pointer_inside {
            return;
        }
        self.update_hover(window.mouse_position(), event.modifiers, cx);
    }

    pub(super) fn handle_hover_changed(
        &mut self,
        hovering: &bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pointer_inside = *hovering;
        if !hovering && self.hovered_link.is_some() {
            self.hovered_link = None;
            cx.notify();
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
        let (lines, remainder) = take_whole_lines(self.scroll_remainder, lines);
        self.scroll_remainder = remainder;
        if lines == 0 {
            return;
        }
        if self.snapshot.modes.mouse_reporting && !event.modifiers.shift {
            let kind =
                if lines > 0 { MouseEventKind::ScrollUp } else { MouseEventKind::ScrollDown };
            let button = TerminalMouseButton::None;
            for _ in 0..lines.unsigned_abs().min(theme::TERMINAL_MAX_WHEEL_REPORTS) {
                self.report_mouse(kind, button, event.position, event.modifiers, cx);
            }
            return;
        }
        if let Err(error) = self.session().scroll(ScrollBy::Lines(lines)) {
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
        let reporting = self.snapshot.modes.mouse_reporting && !event.modifiers.shift;
        if event.button == MouseButton::Middle && !reporting {
            if let Some(text) = read_primary_selection(cx) {
                self.request_paste(text, cx);
            }
            return;
        }
        if event.button != MouseButton::Left {
            if reporting {
                let button = terminal_mouse_button(event.button);
                self.report_mouse(
                    MouseEventKind::Down,
                    button,
                    event.position,
                    event.modifiers,
                    cx,
                );
            }
            return;
        }
        let bounds = self.surface_bounds.get();
        if primary_modifier_held(&event.modifiers) {
            self.armed_link = self.link_at(event.position, bounds);
            return;
        }
        self.armed_link = None;
        self.report_mouse(
            MouseEventKind::Down,
            TerminalMouseButton::Left,
            event.position,
            event.modifiers,
            cx,
        );
        if self.snapshot.modes.mouse_reporting && !event.modifiers.shift {
            return;
        }
        let (column, row) = self.cell_at(event.position, bounds);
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
        if self.selecting {
            if event.dragging() {
                let bounds = self.surface_bounds.get();
                let (column, row) = self.cell_at(event.position, bounds);
                let line = self.line_for(row);
                if let Err(error) =
                    self.session().select(SelectionChange::Extend { column, row: line })
                {
                    cx.emit(TerminalViewEvent::InputRejected(error));
                }
                cx.notify();
            }
            return;
        }
        if self.armed_link.is_some() {
            return;
        }
        match event.pressed_button {
            Some(button) => self.report_mouse(
                MouseEventKind::Drag,
                terminal_mouse_button(button),
                event.position,
                event.modifiers,
                cx,
            ),
            None => self.report_mouse(
                MouseEventKind::Move,
                TerminalMouseButton::None,
                event.position,
                event.modifiers,
                cx,
            ),
        }
        self.update_hover(event.position, event.modifiers, cx);
    }

    pub(super) fn handle_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(armed) = self.armed_link.take() {
            if event.button == MouseButton::Left && primary_modifier_held(&event.modifiers) {
                let bounds = self.surface_bounds.get();
                if self.link_at(event.position, bounds).as_ref() == Some(&armed)
                    && let Some(directory) = self.shell_directory(cx)
                {
                    cx.emit(TerminalViewEvent::LinkActivated(armed.link.kind, directory));
                }
            }
            return;
        }
        if self.selecting {
            self.selecting = false;
            if let Some(text) = self.session().selected_text() {
                write_primary_selection(cx, text);
            }
            return;
        }
        let button = terminal_mouse_button(event.button);
        self.report_mouse(MouseEventKind::Up, button, event.position, event.modifiers, cx);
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
        self.commit_typed_text(text.to_owned(), cx);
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
            1,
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
