use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::theme;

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

pub fn text_width_px(chars: usize, font_px: f32) -> f32 {
    chars as f32 * font_px * theme::MONO_ADVANCE_EM
}

pub fn max_scroll_px(longest_chars: usize, font_px: f32, viewport_px: f32) -> f32 {
    (text_width_px(longest_chars, font_px) + theme::HSCROLL_END_PAD_PX - viewport_px).max(0.0)
}

pub fn columns_for(width_px: f32, font_px: f32) -> Option<usize> {
    let advance = font_px * theme::MONO_ADVANCE_EM;
    (width_px > advance).then(|| (width_px / advance) as usize)
}

pub fn line_rows(chars: usize, columns: Option<usize>) -> usize {
    match columns {
        Some(columns) if columns > 0 => chars.div_ceil(columns).max(1),
        _ => 1,
    }
}

pub fn char_count(text: &str) -> usize {
    text.chars().count()
}

#[derive(Debug, Clone)]
pub struct WrappedText {
    pub text: String,
    breaks: Vec<usize>,
}

impl WrappedText {
    pub fn new(source: &str, columns: Option<usize>) -> Self {
        let Some(columns) = columns.filter(|columns| *columns > 0) else {
            return Self { text: source.to_owned(), breaks: Vec::new() };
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
        Self { text, breaks }
    }

    pub fn take_text(&mut self) -> String {
        std::mem::take(&mut self.text)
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

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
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
        if self.count == 0 {
            return 0..0;
        }
        let first = self.index_at(offset_px);
        let last = self.index_at(offset_px + viewport_px);
        first.saturating_sub(overscan)..(last + 1 + overscan).min(self.count)
    }

    pub fn reveal_offset(&self, index: usize, viewport_px: f32, offset_px: f32) -> f32 {
        let top = self.offset_of(index);
        super::reveal_span(top, self.height_of(index), viewport_px, offset_px)
    }

    pub fn deepest_offset(&self, viewport_px: f32) -> f32 {
        (self.total_px() - viewport_px).max(0.0)
    }
}
