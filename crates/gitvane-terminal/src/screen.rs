use std::sync::mpsc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::{Processor as AnsiProcessor, Timeout};

use crate::guard::{FilteredPiece, Guard};
use crate::keys::{SelectionChange, SelectionKind};
use crate::limits::{
    MAX_COMBINING_MARKS, MAX_REPLY_BYTES, MAX_WRAPPED_LINK_ROWS, REPLY_QUEUE_BYTES,
    SCROLLBACK_HISTORY_CAPACITY, SCROLLBACK_LINES, SCROLLBACK_TRIM_THRESHOLD,
};
use crate::links::{self, ColumnText, TerminalLink};
use crate::session::GridSize;
use crate::snapshot::{self, ScreenSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindDirection {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy)]
pub struct FindHit {
    pub line: i32,
    pub start_column: u16,
    pub end_column: u16,
    pub(crate) generation: u64,
    pub(crate) reflow_epoch: u64,
}

impl PartialEq for FindHit {
    fn eq(&self, other: &Self) -> bool {
        self.line == other.line
            && self.start_column == other.start_column
            && self.end_column == other.end_column
    }
}

impl Eq for FindHit {}

#[derive(Default)]
struct NeverPendingTimeout;

impl Timeout for NeverPendingTimeout {
    fn set_timeout(&mut self, _duration: Duration) {}

    fn clear_timeout(&mut self) {}

    fn pending_timeout(&self) -> bool {
        false
    }
}

#[derive(Clone)]
pub(crate) struct EventProxy {
    sender: mpsc::Sender<Event>,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        if self.sender.send(event).is_err() {
            tracing::debug!("a terminal event arrived after its screen was gone");
        }
    }
}

struct GridDimensions {
    columns: usize,
    screen_lines: usize,
}

impl Dimensions for GridDimensions {
    fn total_lines(&self) -> usize {
        self.screen_lines
    }

    fn screen_lines(&self) -> usize {
        self.screen_lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

const BASE_PALETTE: [(u8, u8, u8); 16] = [
    (0x00, 0x00, 0x00),
    (0xCD, 0x00, 0x00),
    (0x00, 0xCD, 0x00),
    (0xCD, 0xCD, 0x00),
    (0x00, 0x00, 0xEE),
    (0xCD, 0x00, 0xCD),
    (0x00, 0xCD, 0xCD),
    (0xE5, 0xE5, 0xE5),
    (0x7F, 0x7F, 0x7F),
    (0xFF, 0x00, 0x00),
    (0x00, 0xFF, 0x00),
    (0xFF, 0xFF, 0x00),
    (0x5C, 0x5C, 0xFF),
    (0xFF, 0x00, 0xFF),
    (0x00, 0xFF, 0xFF),
    (0xFF, 0xFF, 0xFF),
];

pub type PaletteColor = (u8, u8, u8);

#[derive(Clone, Copy)]
pub struct TerminalPalette {
    pub foreground: PaletteColor,
    pub background: PaletteColor,
    pub cursor: PaletteColor,
    pub colors: [PaletteColor; 16],
}

impl Default for TerminalPalette {
    fn default() -> Self {
        Self {
            foreground: (0xe5, 0xe5, 0xe5),
            background: (0, 0, 0),
            cursor: (0xe5, 0xe5, 0xe5),
            colors: BASE_PALETTE,
        }
    }
}

impl TerminalPalette {
    fn color(&self, index: usize) -> Option<PaletteColor> {
        use alacritty_terminal::vte::ansi::NamedColor;
        match index {
            0..=15 => Some(self.colors[index]),
            16..=231 => {
                let offset = index - 16;
                let component = |value: usize| if value == 0 { 0 } else { (55 + value * 40) as u8 };
                Some((component(offset / 36), component(offset / 6 % 6), component(offset % 6)))
            }
            232..=255 => {
                let value = (8 + (index - 232) * 10) as u8;
                Some((value, value, value))
            }
            value if value == NamedColor::Foreground as usize => Some(self.foreground),
            value if value == NamedColor::Background as usize => Some(self.background),
            value if value == NamedColor::Cursor as usize => Some(self.cursor),
            _ => None,
        }
    }
}

fn is_valid_reply(bytes: &[u8]) -> bool {
    if !(3..=MAX_REPLY_BYTES).contains(&bytes.len()) || bytes[0] != 0x1b {
        return false;
    }
    let payload = match bytes[1] {
        b'[' if bytes.last().is_some_and(u8::is_ascii_alphabetic) => &bytes[2..],
        b']' => {
            if let Some(payload) = bytes[2..].strip_suffix(b"\x07") {
                payload
            } else if let Some(payload) = bytes[2..].strip_suffix(b"\x1b\\") {
                payload
            } else {
                return false;
            }
        }
        _ => return false,
    };
    !payload.is_empty()
        && payload.iter().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b';' | b'?' | b'>' | b'$' | b'/' | b':')
        })
}

pub(crate) struct Screen {
    term: Term<EventProxy>,
    processor: AnsiProcessor<NeverPendingTimeout>,
    guard: Guard,
    events: mpsc::Receiver<Event>,
    reply_queue: Vec<u8>,
    bell_pending: bool,
    sync_deadline: Option<Instant>,
    sync_active: bool,
    grid_size: GridSize,
    palette: TerminalPalette,
    scroll_generation: u64,
    last_history_size: usize,
    last_alt_screen: bool,
    reflow_epoch: u64,
}

impl Screen {
    pub(crate) fn new(grid_size: GridSize) -> Self {
        let (sender, events) = mpsc::channel();
        let proxy = EventProxy { sender };
        let config = TermConfig {
            scrolling_history: SCROLLBACK_HISTORY_CAPACITY,
            kitty_keyboard: false,
            osc52: alacritty_terminal::term::Osc52::Disabled,
            ..TermConfig::default()
        };
        let dimensions = GridDimensions {
            columns: usize::from(grid_size.columns),
            screen_lines: usize::from(grid_size.rows),
        };
        let term = Term::new(config, &dimensions, proxy);
        Self {
            term,
            processor: AnsiProcessor::new(),
            guard: Guard::new(),
            events,
            reply_queue: Vec::new(),
            bell_pending: false,
            sync_deadline: None,
            sync_active: false,
            grid_size,
            palette: TerminalPalette::default(),
            scroll_generation: 0,
            last_history_size: 0,
            last_alt_screen: false,
            reflow_epoch: 0,
        }
    }

    fn track_scroll(&mut self) {
        let alt_screen = self.term.mode().contains(TermMode::ALT_SCREEN);
        let history_size = self.term.grid().history_size();
        if alt_screen == self.last_alt_screen && history_size > self.last_history_size {
            self.scroll_generation += (history_size - self.last_history_size) as u64;
        }
        self.last_alt_screen = alt_screen;
        self.last_history_size = history_size;
        if history_size > SCROLLBACK_TRIM_THRESHOLD {
            self.term.grid_mut().update_history(SCROLLBACK_LINES);
            self.term.grid_mut().update_history(SCROLLBACK_HISTORY_CAPACITY);
            self.last_history_size = self.term.grid().history_size();
        }
    }

    pub(crate) fn scroll_generation(&self) -> u64 {
        self.scroll_generation
    }

    pub(crate) fn reflow_epoch(&self) -> u64 {
        self.reflow_epoch
    }

    pub(crate) fn set_palette(&mut self, palette: TerminalPalette) {
        self.palette = palette;
    }

    pub(crate) fn filter(&mut self, raw: &[u8]) -> Vec<FilteredPiece> {
        self.guard.filter(raw)
    }

    pub(crate) fn advance_bytes(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
        self.drain_events();
        self.track_scroll();
    }

    pub(crate) fn advance_mark(&mut self, mark: char) {
        let saturated = {
            let grid = self.term.grid();
            let point = grid.cursor.point;
            let mut column = point.column.0;
            if !grid.cursor.input_needs_wrap {
                column = column.saturating_sub(1);
            }
            if grid[point.line][Column(column)]
                .flags
                .contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER)
            {
                column = column.saturating_sub(1);
            }
            grid[point.line][Column(column)]
                .zerowidth()
                .is_some_and(|marks| marks.len() >= MAX_COMBINING_MARKS)
        };
        if saturated {
            return;
        }
        let mut buffer = [0_u8; 4];
        let encoded = mark.encode_utf8(&mut buffer);
        self.processor.advance(&mut self.term, encoded.as_bytes());
        self.drain_events();
        self.track_scroll();
    }

    pub(crate) fn begin_sync(&mut self) {
        if !self.sync_active {
            self.sync_active = true;
            self.sync_deadline = Some(Instant::now() + crate::limits::SYNC_UPDATE_HOLD);
        }
    }

    pub(crate) fn end_sync(&mut self) {
        self.sync_active = false;
        self.sync_deadline = None;
    }

    pub(crate) fn sync_held(&mut self) -> bool {
        match self.sync_deadline {
            Some(deadline) if Instant::now() < deadline => true,
            Some(_) => {
                self.sync_deadline = None;
                false
            }
            None => false,
        }
    }

    pub(crate) fn sync_wait(&self) -> Option<Duration> {
        self.sync_deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    pub(crate) fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell_pending)
    }

    pub(crate) fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.reply_queue)
    }

    fn queue_reply(&mut self, bytes: Vec<u8>) {
        if !is_valid_reply(&bytes) {
            return;
        }
        let remaining = REPLY_QUEUE_BYTES.saturating_sub(self.reply_queue.len());
        if bytes.len() <= remaining {
            self.reply_queue.extend_from_slice(&bytes);
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Bell => self.bell_pending = true,
                Event::PtyWrite(text) => self.queue_reply(text.into_bytes()),
                Event::ColorRequest(index, format) => {
                    let rgb = match self.term.colors()[index] {
                        Some(color) => Some((color.r, color.g, color.b)),
                        None => self.palette.color(index),
                    };
                    let Some(rgb) = rgb else {
                        continue;
                    };
                    self.queue_reply(
                        format(alacritty_terminal::vte::ansi::Rgb { r: rgb.0, g: rgb.1, b: rgb.2 })
                            .into_bytes(),
                    );
                }
                Event::TextAreaSizeRequest(format) => {
                    let response = format(alacritty_terminal::event::WindowSize {
                        num_lines: self.grid_size.rows,
                        num_cols: self.grid_size.columns,
                        cell_width: self.grid_size.cell_width,
                        cell_height: self.grid_size.cell_height,
                    });
                    self.queue_reply(response.into_bytes());
                }
                _ => {}
            }
        }
    }

    pub(crate) fn resize(&mut self, grid_size: GridSize) {
        self.grid_size = grid_size;
        let dimensions = GridDimensions {
            columns: usize::from(grid_size.columns),
            screen_lines: usize::from(grid_size.rows),
        };
        self.term.resize(dimensions);
        self.last_history_size = self.term.grid().history_size();
        self.reflow_epoch += 1;
    }

    pub(crate) fn select(&mut self, change: SelectionChange) {
        match change {
            SelectionChange::Start { kind, column, row } => {
                let selection_type = match kind {
                    SelectionKind::Simple => SelectionType::Simple,
                    SelectionKind::Word => SelectionType::Semantic,
                    SelectionKind::Line => SelectionType::Lines,
                    SelectionKind::Block => SelectionType::Block,
                };
                let point = Point::new(Line(row), Column(usize::from(column)));
                self.term.selection = Some(Selection::new(selection_type, point, Side::Left));
            }
            SelectionChange::Extend { column, row } => {
                if let Some(selection) = self.term.selection.as_mut() {
                    let point = Point::new(Line(row), Column(usize::from(column)));
                    selection.update(point, Side::Right);
                }
            }
            SelectionChange::Clear => {
                self.term.selection = None;
            }
        }
    }

    pub(crate) fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    pub(crate) fn row_chars(&self, line: i32) -> Vec<char> {
        if line < self.topmost_line() || line > self.bottommost_line() {
            return Vec::new();
        }
        let grid = self.term.grid();
        let row = &grid[Line(line)];
        (0..self.grid_size.columns)
            .map(|column| {
                let cell = &row[Column(usize::from(column))];
                if cell.flags.contains(alacritty_terminal::term::cell::Flags::HIDDEN) {
                    ' '
                } else if cell.flags.intersects(
                    alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER
                        | alacritty_terminal::term::cell::Flags::LEADING_WIDE_CHAR_SPACER,
                ) {
                    '\0'
                } else {
                    cell.c
                }
            })
            .collect()
    }

    pub(crate) fn topmost_line(&self) -> i32 {
        self.term.grid().topmost_line().0.max(-(SCROLLBACK_LINES as i32))
    }

    pub(crate) fn bottommost_line(&self) -> i32 {
        self.term.grid().bottommost_line().0
    }

    pub(crate) fn find_in_line(&self, query: &str, line: i32) -> Vec<FindHit> {
        let chars = self.row_chars(line);
        let generation = self.scroll_generation;
        let reflow_epoch = self.reflow_epoch;
        ColumnText::build(&chars)
            .find_substrings(query)
            .into_iter()
            .map(|(start_column, end_column)| FindHit {
                line,
                start_column,
                end_column,
                generation,
                reflow_epoch,
            })
            .collect()
    }

    pub(crate) fn links_in_line(&self, line: i32) -> Vec<TerminalLink> {
        if !(self.topmost_line()..=self.bottommost_line()).contains(&line) {
            return Vec::new();
        }
        let first = self.wrapped_start(line);
        let last = self.wrapped_end(line);
        let columns = self.grid_size.columns;
        let cells: Vec<char> = (first..=last).flat_map(|row| self.row_chars(row)).collect();
        let row_start = (line - first).unsigned_abs().saturating_mul(u32::from(columns));
        links::links_in_window(&cells, row_start, columns)
    }

    fn wraps(&self, line: i32) -> bool {
        line >= self.topmost_line()
            && line < self.bottommost_line()
            && self.grid_size.columns.checked_sub(1).is_some_and(|last| {
                self.term.grid()[Line(line)][Column(usize::from(last))]
                    .flags
                    .contains(alacritty_terminal::term::cell::Flags::WRAPLINE)
            })
    }

    fn wrapped_start(&self, line: i32) -> i32 {
        let mut first = line;
        while line - first < MAX_WRAPPED_LINK_ROWS && self.wraps(first - 1) {
            first -= 1;
        }
        first
    }

    fn wrapped_end(&self, line: i32) -> i32 {
        let mut last = line;
        while last - line < MAX_WRAPPED_LINK_ROWS && self.wraps(last) {
            last += 1;
        }
        last
    }

    pub(crate) fn snapshot(&self, reuse: &mut ScreenSnapshot) {
        snapshot::populate(&self.term, self.grid_size.columns, self.grid_size.rows, reuse);
    }

    pub(crate) fn mode(&self) -> alacritty_terminal::term::TermMode {
        *self.term.mode()
    }

    pub(crate) fn scroll(&mut self, amount: crate::keys::ScrollBy) {
        use crate::keys::ScrollBy;
        use alacritty_terminal::grid::Scroll;
        let scroll = match amount {
            ScrollBy::Lines(delta) => Scroll::Delta(delta),
            ScrollBy::PageUp => Scroll::PageUp,
            ScrollBy::PageDown => Scroll::PageDown,
            ScrollBy::Top => Scroll::Top,
            ScrollBy::Bottom => Scroll::Bottom,
        };
        self.term.scroll_display(scroll);
        let offset = self.term.renderable_content().display_offset;
        if offset > SCROLLBACK_LINES {
            let excess = (offset - SCROLLBACK_LINES).min(i32::MAX as usize) as i32;
            self.term.scroll_display(Scroll::Delta(-excess));
        }
    }
}
