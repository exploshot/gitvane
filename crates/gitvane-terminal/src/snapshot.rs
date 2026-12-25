use alacritty_terminal::event::EventListener;
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

use crate::limits::MAX_COMBINING_MARKS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalColor {
    Named(u16),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl Default for TerminalColor {
    fn default() -> Self {
        TerminalColor::Named(NamedColor::Foreground as u16)
    }
}

fn resolve_color(color: Color, colors: &alacritty_terminal::term::color::Colors) -> TerminalColor {
    let index = match color {
        Color::Named(named) => Some(named as usize),
        Color::Indexed(index) => Some(usize::from(index)),
        Color::Spec(_) => None,
    };
    if let Some(rgb) = index.and_then(|index| colors[index]) {
        return TerminalColor::Rgb(rgb.r, rgb.g, rgb.b);
    }
    match color {
        Color::Named(named) => TerminalColor::Named(named as u16),
        Color::Indexed(index) => TerminalColor::Indexed(index),
        Color::Spec(rgb) => TerminalColor::Rgb(rgb.r, rgb.g, rgb.b),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

fn underline_style(flags: Flags) -> UnderlineStyle {
    if flags.contains(Flags::DOUBLE_UNDERLINE) {
        UnderlineStyle::Double
    } else if flags.contains(Flags::UNDERCURL) {
        UnderlineStyle::Curly
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        UnderlineStyle::Dotted
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        UnderlineStyle::Dashed
    } else if flags.contains(Flags::UNDERLINE) {
        UnderlineStyle::Single
    } else {
        UnderlineStyle::None
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerminalCell {
    pub glyph: char,
    pub marks: Vec<char>,
    pub foreground: TerminalColor,
    pub background: TerminalColor,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: UnderlineStyle,
    pub underline_color: Option<TerminalColor>,
    pub strikeout: bool,
    pub inverse: bool,
    pub hidden: bool,
    pub wide: bool,
    pub wide_spacer: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShapeKind {
    #[default]
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

fn cursor_shape_kind(shape: CursorShape) -> CursorShapeKind {
    match shape {
        CursorShape::Block => CursorShapeKind::Block,
        CursorShape::Underline => CursorShapeKind::Underline,
        CursorShape::Beam => CursorShapeKind::Beam,
        CursorShape::HollowBlock => CursorShapeKind::HollowBlock,
        CursorShape::Hidden => CursorShapeKind::Hidden,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CursorState {
    pub column: u16,
    pub row: u16,
    pub shape: CursorShapeKind,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalModes {
    pub application_cursor_keys: bool,
    pub application_keypad: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub mouse_reporting: bool,
    pub line_wrap: bool,
}

#[derive(Clone, Default)]
pub struct ScreenSnapshot {
    pub columns: u16,
    pub rows: u16,
    pub cells: Vec<TerminalCell>,
    pub cursor: CursorState,
    pub modes: TerminalModes,
    pub display_offset: usize,
}

impl ScreenSnapshot {
    pub fn row(&self, row: u16) -> &[TerminalCell] {
        let columns = usize::from(self.columns);
        let start = usize::from(row) * columns;
        let end = (start + columns).min(self.cells.len());
        if start >= self.cells.len() { &[] } else { &self.cells[start..end] }
    }
}

fn fill_cell(
    cell: &mut TerminalCell,
    source: &alacritty_terminal::term::cell::Cell,
    selected: bool,
    colors: &alacritty_terminal::term::color::Colors,
) {
    cell.glyph = source.c;
    cell.marks.clear();
    if let Some(marks) = source.zerowidth() {
        cell.marks.extend(marks.iter().take(MAX_COMBINING_MARKS));
    }
    cell.foreground = resolve_color(source.fg, colors);
    cell.background = resolve_color(source.bg, colors);
    cell.bold = source.flags.contains(Flags::BOLD);
    cell.dim = source.flags.contains(Flags::DIM);
    cell.italic = source.flags.contains(Flags::ITALIC);
    cell.underline = underline_style(source.flags);
    cell.underline_color = source.underline_color().map(|color| resolve_color(color, colors));
    cell.strikeout = source.flags.contains(Flags::STRIKEOUT);
    cell.inverse = source.flags.contains(Flags::INVERSE);
    cell.hidden = source.flags.contains(Flags::HIDDEN);
    cell.wide = source.flags.contains(Flags::WIDE_CHAR);
    cell.wide_spacer =
        source.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
    cell.selected = selected;
}

pub(crate) fn populate<T: EventListener>(
    term: &Term<T>,
    columns: u16,
    rows: u16,
    reuse: &mut ScreenSnapshot,
) {
    let content = term.renderable_content();
    let total = usize::from(columns) * usize::from(rows);
    if reuse.cells.len() != total {
        reuse.cells.resize_with(total, TerminalCell::default);
    }
    reuse.columns = columns;
    reuse.rows = rows;
    reuse.display_offset = content.display_offset;
    reuse.cursor = CursorState::default();
    reuse.modes = TerminalModes {
        application_cursor_keys: content
            .mode
            .contains(alacritty_terminal::term::TermMode::APP_CURSOR),
        application_keypad: content.mode.contains(alacritty_terminal::term::TermMode::APP_KEYPAD),
        bracketed_paste: content.mode.contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE),
        focus_events: content.mode.contains(alacritty_terminal::term::TermMode::FOCUS_IN_OUT),
        mouse_reporting: content.mode.intersects(
            alacritty_terminal::term::TermMode::MOUSE_REPORT_CLICK
                | alacritty_terminal::term::TermMode::MOUSE_MOTION
                | alacritty_terminal::term::TermMode::MOUSE_DRAG,
        ),
        line_wrap: content.mode.contains(alacritty_terminal::term::TermMode::LINE_WRAP),
    };
    let selection = content.selection;
    let cursor_point = content.cursor.point;
    let cursor_visible = content.mode.contains(alacritty_terminal::term::TermMode::SHOW_CURSOR)
        && !matches!(content.cursor.shape, CursorShape::Hidden);
    for (index, indexed) in content.display_iter.enumerate() {
        if index >= total {
            break;
        }
        let selected = selection.is_some_and(|range| range.contains(indexed.point));
        fill_cell(&mut reuse.cells[index], indexed.cell, selected, content.colors);
        if indexed.point == cursor_point {
            reuse.cursor = CursorState {
                column: (index % usize::from(columns)) as u16,
                row: (index / usize::from(columns)) as u16,
                shape: cursor_shape_kind(content.cursor.shape),
                visible: cursor_visible,
            };
        }
    }
}
