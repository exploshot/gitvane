use std::sync::mpsc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as AlacrittyEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Config as TermConfig, Term};
use alacritty_terminal::vte::ansi::{Processor as AnsiProcessor, Timeout};

use crate::guard::{FilteredPiece, Guard};
use crate::keys::{SelectionChange, SelectionKind};
use crate::limits::{MAX_COMBINING_MARKS, MAX_REPLY_BYTES, REPLY_QUEUE_BYTES, SCROLLBACK_LINES};
use crate::links::{self, ColumnText, TerminalLink};
use crate::session::GridSize;
use crate::snapshot::{self, ScreenSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindDirection {
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindHit {
    pub line: i32,
    pub start_column: u16,
    pub end_column: u16,
}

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
    sender: mpsc::Sender<AlacrittyEvent>,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: AlacrittyEvent) {
        let _ = self.sender.send(event);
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

fn fallback_rgb(index: usize) -> (u8, u8, u8) {
    match BASE_PALETTE.get(index) {
        Some(rgb) => *rgb,
        None => (0x30, 0x30, 0x30),
    }
}

fn is_valid_reply(bytes: &[u8]) -> bool {
    if bytes.len() < 3 || bytes.len() > MAX_REPLY_BYTES {
        return false;
    }
    if bytes[0] != 0x1B {
        return false;
    }
    if bytes[1] != b'[' && bytes[1] != b']' {
        return false;
    }
    let body = &bytes[2..];
    if body.iter().any(|byte| *byte == b'\n' || *byte == b'\r') {
        return false;
    }
    let payload = if body.last() == Some(&0x07) {
        &body[..body.len() - 1]
    } else if body.len() >= 2 && body[body.len() - 2] == 0x1B && body[body.len() - 1] == b'\\' {
        &body[..body.len() - 2]
    } else {
        return false;
    };
    payload.iter().all(|byte| {
        byte.is_ascii_digit()
            || matches!(byte, b';' | b'?' | b'>' | b'$' | b'/' | b':')
            || byte.is_ascii_alphabetic()
    })
}

pub(crate) struct Screen {
    term: Term<EventProxy>,
    processor: AnsiProcessor<NeverPendingTimeout>,
    guard: Guard,
    events: mpsc::Receiver<AlacrittyEvent>,
    reply_queue: Vec<u8>,
    bell_pending: bool,
    sync_deadline: Option<Instant>,
    grid_size: GridSize,
}

impl Screen {
    pub(crate) fn new(grid_size: GridSize) -> Self {
        let (sender, events) = mpsc::channel();
        let proxy = EventProxy { sender };
        let config = TermConfig {
            scrolling_history: SCROLLBACK_LINES,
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
        }
    }

    pub(crate) fn filter(&mut self, raw: &[u8]) -> Vec<FilteredPiece> {
        self.guard.filter(raw)
    }

    pub(crate) fn advance_bytes(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
        self.drain_events();
    }

    pub(crate) fn advance_mark(&mut self, mark: char) -> bool {
        let saturated = {
            let cell = self.term.grid_mut().cursor_cell();
            match cell.zerowidth() {
                Some(marks) => marks.len() >= MAX_COMBINING_MARKS,
                None => false,
            }
        };
        if saturated {
            return false;
        }
        let mut buffer = [0_u8; 4];
        let encoded = mark.encode_utf8(&mut buffer);
        let bytes = encoded.as_bytes().to_vec();
        self.processor.advance(&mut self.term, &bytes);
        self.drain_events();
        true
    }

    pub(crate) fn begin_sync(&mut self) {
        self.sync_deadline = Some(Instant::now() + crate::limits::SYNC_UPDATE_HOLD);
    }

    pub(crate) fn end_sync(&mut self) {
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
        let take = bytes.len().min(remaining);
        self.reply_queue.extend_from_slice(&bytes[..take]);
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                AlacrittyEvent::Bell => self.bell_pending = true,
                AlacrittyEvent::PtyWrite(text) => self.queue_reply(text.into_bytes()),
                AlacrittyEvent::ColorRequest(index, format) => {
                    let rgb = match self.term.colors()[index] {
                        Some(color) => (color.r, color.g, color.b),
                        None => fallback_rgb(index),
                    };
                    self.queue_reply(
                        format(alacritty_terminal::vte::ansi::Rgb { r: rgb.0, g: rgb.1, b: rgb.2 })
                            .into_bytes(),
                    );
                }
                AlacrittyEvent::TextAreaSizeRequest(format) => {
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
        let grid = self.term.grid();
        let row = &grid[Line(line)];
        (0..self.grid_size.columns).map(|column| row[Column(usize::from(column))].c).collect()
    }

    pub(crate) fn topmost_line(&self) -> i32 {
        self.term.grid().topmost_line().0
    }

    pub(crate) fn bottommost_line(&self) -> i32 {
        self.term.grid().bottommost_line().0
    }

    pub(crate) fn find_in_lines(
        &self,
        query: &str,
        lines: impl Iterator<Item = i32>,
    ) -> Option<FindHit> {
        if query.is_empty() {
            return None;
        }
        for line in lines {
            let chars = self.row_chars(line);
            let source = ColumnText::build(&chars);
            if let Some((start, end)) = source.find_substring(query) {
                return Some(FindHit { line, start_column: start, end_column: end });
            }
        }
        None
    }

    pub(crate) fn links_in_line(&self, line: i32) -> Vec<TerminalLink> {
        links::find_links(&self.row_chars(line))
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
    }
}
