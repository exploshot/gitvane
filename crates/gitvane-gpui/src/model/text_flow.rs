use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use unicode_width::UnicodeWidthStr;

use crate::theme;

const TAB_DISPLAY_COLUMNS: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct HOffset(Arc<AtomicU32>);

impl HOffset {
    pub fn px(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn reset(&self) {
        self.0.store(0.0_f32.to_bits(), Ordering::Relaxed);
    }

    pub fn scroll_by(&self, delta_px: f32, max_px: f32) -> bool {
        let before = self.px();
        let after = (before - delta_px).clamp(0.0, max_px.max(0.0));
        self.0.store(after.to_bits(), Ordering::Relaxed);
        after != before
    }

    pub fn clamped(&self, max_px: f32) -> f32 {
        self.px().min(max_px.max(0.0))
    }
}

fn text_width_px(chars: usize, font_px: f32) -> f32 {
    chars as f32 * font_px * theme::MONO_ADVANCE_EM
}

fn max_scroll_px(longest_chars: usize, font_px: f32, viewport_px: f32) -> f32 {
    (text_width_px(longest_chars, font_px) + theme::SPACE_16_PX - viewport_px).max(0.0)
}

pub fn columns_for(width_px: f32, font_px: f32) -> Option<usize> {
    let advance = font_px * theme::MONO_ADVANCE_EM;
    (width_px > advance).then_some((width_px / advance) as usize)
}

pub fn line_rows(chars: usize, columns: Option<usize>) -> usize {
    match columns {
        Some(columns) if columns > 0 => chars.div_ceil(columns).max(1),
        _ => 1,
    }
}

fn terminal_char_width(character: char) -> usize {
    if character == '\t' {
        return TAB_DISPLAY_COLUMNS;
    }
    UnicodeWidthStr::width(character.encode_utf8(&mut [0; 4]) as &str)
}

pub fn wrapped_rows(source: &str, columns: Option<usize>) -> Vec<&str> {
    let Some(columns) = columns.filter(|columns| *columns > 0) else {
        return vec![source];
    };
    let mut rows = Vec::new();
    let mut start = 0_usize;
    let mut used = 0_usize;
    for (position, character) in source.char_indices() {
        let width = terminal_char_width(character);
        if used > 0 && used + width > columns {
            rows.push(&source[start..position]);
            start = position;
            used = 0;
        }
        used += width;
    }
    rows.push(&source[start..]);
    rows
}

pub fn char_count(text: &str) -> usize {
    text.chars().count()
}

#[derive(Debug, Clone)]
pub struct WrappedText {
    text: Option<String>,
    breaks: Vec<usize>,
}

impl WrappedText {
    pub fn new(source: &str, columns: Option<usize>) -> Self {
        let Some(columns) = columns.filter(|columns| *columns > 0) else {
            return Self { text: None, breaks: Vec::new() };
        };
        let mut text = String::with_capacity(source.len());
        let mut breaks = Vec::new();
        for (column, (at, character)) in source.char_indices().enumerate() {
            if column > 0 && column % columns == 0 {
                text.push('\n');
                breaks.push(at);
            }
            text.push(character);
        }
        Self { text: Some(text), breaks }
    }

    pub fn take_text(&mut self) -> Option<String> {
        self.text.take()
    }

    pub fn shift(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.breaks.partition_point(|at| *at <= range.start);
        let end = self.breaks.partition_point(|at| *at < range.end);
        range.start + start..range.end + end
    }

    pub fn original(&self, index: usize) -> usize {
        let mut passed = 0;
        for at in &self.breaks {
            if at + passed < index {
                passed += 1;
            } else {
                break;
            }
        }
        index - passed
    }
}

#[derive(Debug, Clone)]
pub struct RowHeights {
    row_px: f32,
    count: usize,
    starts: Option<Vec<usize>>,
}

impl RowHeights {
    pub fn uniform(count: usize, row_px: f32) -> Self {
        Self { row_px, count, starts: None }
    }

    pub fn stacked(row_px: f32, lines: impl Iterator<Item = usize>) -> Self {
        let mut starts = Vec::new();
        let mut total = 0;
        for rows in lines {
            starts.push(total);
            total += rows;
        }
        let count = starts.len();
        starts.push(total);
        Self { row_px, count, starts: Some(starts) }
    }

    pub fn row_px(&self) -> f32 {
        self.row_px
    }

    fn lines_before(&self, index: usize) -> usize {
        let index = index.min(self.count);
        match &self.starts {
            Some(starts) => starts[index],
            None => index,
        }
    }

    pub fn offset_of(&self, index: usize) -> f32 {
        self.lines_before(index) as f32 * self.row_px
    }

    pub fn height_of(&self, index: usize) -> f32 {
        self.offset_of(index + 1) - self.offset_of(index)
    }

    pub fn total_px(&self) -> f32 {
        self.offset_of(self.count)
    }

    pub fn index_at(&self, offset_px: f32) -> usize {
        let line = (offset_px.max(0.0) / self.row_px) as usize;
        let index = match &self.starts {
            Some(starts) => starts[..self.count].partition_point(|start| *start <= line),
            None => line + 1,
        };
        index.saturating_sub(1).min(self.count.saturating_sub(1))
    }

    pub fn window(&self, offset_px: f32, viewport_px: f32, overscan: usize) -> Range<usize> {
        if self.count == 0 || offset_px >= self.total_px() {
            return self.count..self.count;
        }
        let first = self.index_at(offset_px);
        let last = self.index_at(offset_px + viewport_px);
        first.saturating_sub(overscan)..(last + 1 + overscan).min(self.count)
    }

    pub fn deepest_offset(&self, viewport_px: f32) -> f32 {
        (self.total_px() - viewport_px).max(0.0)
    }
}

#[derive(Debug)]
struct CachedHeights {
    columns: usize,
    generation: u64,
    heights: Rc<RowHeights>,
}

#[derive(Debug, Default)]
pub struct TextFlow {
    unwrapped: bool,
    chars: Vec<usize>,
    longest: usize,
    hscroll: HOffset,
    generation: u64,
    cached: RefCell<Option<CachedHeights>>,
}

impl TextFlow {
    pub fn wrap(&self) -> bool {
        !self.unwrapped
    }

    pub fn toggle_wrap(&mut self) {
        self.unwrapped = !self.unwrapped;
        self.hscroll.reset();
    }

    pub fn hscroll(&self) -> &HOffset {
        &self.hscroll
    }

    pub fn reset_scroll(&self) {
        self.hscroll.reset();
    }

    pub fn set_lines(&mut self, chars: Vec<usize>) {
        self.longest = chars.iter().copied().fold(0, usize::max);
        self.chars = chars;
        self.generation += 1;
    }

    pub fn columns(&self, text_px: f32, font_px: f32) -> Option<usize> {
        columns_for(text_px, font_px).filter(|_| self.wrap())
    }

    pub fn max_scroll(&self, font_px: f32, text_px: f32) -> f32 {
        if self.wrap() { 0.0 } else { max_scroll_px(self.longest, font_px, text_px) }
    }

    pub fn x_px(&self, max_px: f32) -> f32 {
        self.hscroll.clamped(max_px)
    }

    pub fn heights(&self, row_px: f32, columns: Option<usize>) -> Rc<RowHeights> {
        let Some(columns) = columns else {
            return Rc::new(RowHeights::uniform(self.chars.len(), row_px));
        };
        let mut cached = self.cached.borrow_mut();
        if let Some(hit) = cached
            .as_ref()
            .filter(|hit| hit.columns == columns && hit.generation == self.generation)
        {
            return Rc::clone(&hit.heights);
        }
        let heights = Rc::new(RowHeights::stacked(
            row_px,
            self.chars.iter().map(|chars| line_rows(*chars, Some(columns))),
        ));
        *cached = Some(CachedHeights {
            columns,
            generation: self.generation,
            heights: Rc::clone(&heights),
        });
        heights
    }
}
