use chrono::{DateTime, Utc};
use gpui::SharedString;
use shared_types::provider::ProviderJobLog;

use crate::model::times::local_label;
use crate::model::{
    CheckLogGroup, CheckLogLine, CheckLogLineKind, FindState, HOffset, ParsedCheckLog, RowHeights,
    char_count, columns_for, line_rows, next_hit,
};
use crate::theme;

fn line_chars(line: &CheckLogLine) -> usize {
    let mark = match line.kind {
        CheckLogLineKind::GroupStart => theme::CHECK_LOG_GROUP_MARK_CHARS,
        _ => 0,
    };
    line.spans.iter().fold(mark, |total, span| total + char_count(&span.text))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLogPhase {
    Loading,
    Pending,
    Ready,
    Failed,
}

#[derive(Debug)]
pub struct CheckLog {
    job_id: String,
    name: SharedString,
    url: Option<String>,
    running: bool,
    duration: Option<SharedString>,
    phase: CheckLogPhase,
    parsed: ParsedCheckLog,
    collapsed: Vec<bool>,
    visible: Vec<usize>,
    truncated: bool,
    find: FindState,
    searched: Option<String>,
    hits: Vec<u64>,
    hit_rows: Vec<usize>,
    position: Option<usize>,
    wrap: bool,
    longest: usize,
    hscroll: HOffset,
    timestamps: bool,
    current_error: Option<usize>,
    opened: bool,
    reveal: Option<usize>,
    fetched: Option<DateTime<Utc>>,
}

impl CheckLog {
    pub fn new(
        job_id: String,
        name: SharedString,
        url: Option<String>,
        running: bool,
        duration: Option<SharedString>,
    ) -> Self {
        Self {
            job_id,
            name,
            url,
            running,
            duration,
            phase: CheckLogPhase::Loading,
            parsed: ParsedCheckLog::default(),
            collapsed: Vec::new(),
            visible: Vec::new(),
            truncated: false,
            find: FindState::default(),
            searched: None,
            hits: Vec::new(),
            hit_rows: Vec::new(),
            position: None,
            wrap: false,
            longest: 0,
            hscroll: HOffset::default(),
            timestamps: true,
            current_error: None,
            opened: false,
            reveal: None,
            fetched: None,
        }
    }

    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    pub fn name(&self) -> &SharedString {
        &self.name
    }

    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    pub fn phase(&self) -> CheckLogPhase {
        self.phase
    }

    pub fn duration(&self) -> Option<&SharedString> {
        self.duration.as_ref()
    }

    pub fn runner(&self) -> Option<&SharedString> {
        self.parsed.runner()
    }

    pub fn line_count(&self) -> usize {
        self.parsed.lines().len()
    }

    pub fn visible_count(&self) -> usize {
        self.visible.len()
    }

    pub fn visible_line(&self, position: usize) -> Option<(usize, &CheckLogLine)> {
        let row = *self.visible.get(position)?;
        self.parsed.lines().get(row).map(|line| (row, line))
    }

    pub fn groups(&self) -> &[CheckLogGroup] {
        self.parsed.groups()
    }

    pub fn group_collapsed(&self, group: usize) -> bool {
        self.collapsed.get(group).copied().is_some_and(|collapsed| collapsed)
    }

    pub fn error_count(&self) -> usize {
        self.parsed.errors().len()
    }

    pub fn error_rank(&self) -> Option<usize> {
        self.current_error
    }

    pub fn current_error_row(&self) -> Option<usize> {
        self.current_error.and_then(|rank| self.parsed.errors().get(rank).copied())
    }

    pub fn is_hit_row(&self, row: usize) -> bool {
        self.hit_rows.binary_search(&row).is_ok()
    }

    pub fn wrap(&self) -> bool {
        self.wrap
    }

    pub fn timestamps(&self) -> bool {
        self.timestamps
    }

    pub fn all_collapsed(&self) -> bool {
        !self.collapsed.is_empty() && self.collapsed.iter().all(|collapsed| *collapsed)
    }

    pub fn fetched_label(&self) -> Option<String> {
        self.fetched.map(local_label)
    }

    pub fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
        self.hscroll.reset();
    }

    pub fn hscroll(&self) -> &HOffset {
        &self.hscroll
    }

    pub fn longest_line(&self) -> usize {
        self.longest
    }

    pub fn text_width_px(&self, list_px: f32) -> f32 {
        let list_px = if list_px > 0.0 { list_px } else { theme::CHECK_LOG_LIST_FALLBACK_PX };
        let timestamps = if self.timestamps { theme::CHECK_LOG_TIMESTAMP_WIDTH_PX } else { 0.0 };
        list_px - theme::CHECK_LOG_NUMBER_WIDTH_PX - theme::CHECK_LOG_RULE_WIDTH_PX - timestamps
    }

    pub fn wrap_columns(&self, list_px: f32) -> Option<usize> {
        columns_for(self.text_width_px(list_px), theme::TYPE_MONO_PX).filter(|_| self.wrap)
    }

    pub fn row_heights(&self, list_px: f32) -> RowHeights {
        match self.wrap_columns(list_px) {
            Some(columns) => RowHeights::stacked(
                theme::CHECK_LOG_ROW_PX,
                self.visible
                    .iter()
                    .filter_map(|row| self.parsed.lines().get(*row))
                    .map(|line| line_rows(line_chars(line), Some(columns))),
            ),
            None => RowHeights::uniform(self.visible.len(), theme::CHECK_LOG_ROW_PX),
        }
    }

    pub fn toggle_timestamps(&mut self) {
        self.timestamps = !self.timestamps;
    }

    pub fn take_reveal(&mut self) -> Option<usize> {
        let row = self.reveal.take()?;
        self.visible.binary_search(&row).ok()
    }

    pub fn toggle_group(&mut self, group: usize) {
        if let Some(collapsed) = self.collapsed.get_mut(group) {
            *collapsed = !*collapsed;
            self.rebuild_visible();
        }
    }

    pub fn select_group(&mut self, group: usize) {
        if let Some(header) = self.parsed.groups().get(group).map(|entry| entry.header) {
            self.show_row(header);
        }
    }

    pub fn set_all_collapsed(&mut self, collapsed: bool) {
        self.collapsed.iter_mut().for_each(|state| *state = collapsed);
        self.rebuild_visible();
    }

    pub fn step_error(&mut self, forward: bool) {
        let total = self.parsed.errors().len();
        if total == 0 {
            return;
        }
        let rank = match (self.current_error, forward) {
            (None, true) => 0,
            (None, false) => total - 1,
            (Some(rank), true) => (rank + 1) % total,
            (Some(rank), false) => (rank + total - 1) % total,
        };
        self.current_error = Some(rank);
        if let Some(row) = self.parsed.errors().get(rank).copied() {
            self.show_row(row);
        }
    }

    fn show_row(&mut self, row: usize) {
        let group = self.parsed.lines().get(row).and_then(|line| line.group);
        if let Some(collapsed) = group.and_then(|group| self.collapsed.get_mut(group)) {
            *collapsed = false;
        }
        self.rebuild_visible();
        self.reveal = Some(row);
    }

    fn rebuild_visible(&mut self) {
        self.visible = self
            .parsed
            .lines()
            .iter()
            .enumerate()
            .filter(|(_, line)| {
                line.group.is_none_or(|group| {
                    line.kind == CheckLogLineKind::GroupStart || !self.group_collapsed(group)
                })
            })
            .map(|(row, _)| row)
            .collect();
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn find(&self) -> &FindState {
        &self.find
    }

    pub fn find_mut(&mut self) -> &mut FindState {
        &mut self.find
    }

    pub fn query_pending(&self) -> bool {
        let query = self.find.query();
        self.searched.as_deref() != (!query.is_empty()).then_some(query)
    }

    pub fn search_query(&self) -> Option<String> {
        let query = self.find.query();
        (!query.is_empty()).then(|| query.to_owned())
    }

    pub fn hit_count(&self) -> usize {
        self.hits.len()
    }

    pub fn position(&self) -> Option<usize> {
        self.position
    }

    pub fn running(&self) -> bool {
        self.running
    }

    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    pub fn searched(&self) -> Option<&str> {
        self.searched.as_deref()
    }

    pub fn close_find(&mut self) {
        self.find.close();
        self.searched = None;
        self.hits.clear();
        self.hit_rows.clear();
        self.position = None;
    }

    pub fn pend(&mut self) {
        if self.parsed.lines().is_empty() {
            self.phase = CheckLogPhase::Pending;
        }
    }

    pub fn reload(&mut self) {
        if matches!(self.phase, CheckLogPhase::Failed | CheckLogPhase::Pending) {
            self.phase = CheckLogPhase::Loading;
        }
    }

    pub fn step(&mut self, forward: bool) {
        self.position = next_hit(self.position, self.hits.len(), forward);
        let row = self
            .position
            .and_then(|rank| self.hits.get(rank).copied())
            .and_then(|line| self.parsed.row_of(line));
        if let Some(row) = row {
            self.show_row(row);
        }
    }

    pub fn apply(&mut self, searched: Option<String>, log: ProviderJobLog) {
        let previous = std::mem::take(&mut self.collapsed);
        self.parsed = ParsedCheckLog::parse(&log.lines);
        self.collapsed = self
            .parsed
            .groups()
            .iter()
            .enumerate()
            .map(|(index, group)| match previous.get(index) {
                Some(state) => *state,
                None => group.errors == 0,
            })
            .collect();
        self.hits = log.search_hits.iter().map(|hit| hit.line.saturating_sub(1)).collect();
        self.hit_rows = self.hits.iter().filter_map(|line| self.parsed.row_of(*line)).collect();
        self.hit_rows.sort_unstable();
        self.hit_rows.dedup();
        self.longest = self.parsed.lines().iter().map(line_chars).fold(0, usize::max);
        self.rebuild_visible();
        self.fetched = Some(Utc::now());
        if !self.opened {
            self.opened = true;
            self.current_error = None;
            self.step_error(true);
        }
        self.current_error = self.current_error.filter(|rank| *rank < self.parsed.errors().len());
        if self.searched != searched {
            self.position = None;
        }
        self.position = self.position.filter(|rank| *rank < self.hits.len());
        self.searched = searched;
        self.truncated = log.truncated;
        self.phase = CheckLogPhase::Ready;
    }

    pub fn fail(&mut self) {
        if self.parsed.lines().is_empty() {
            self.phase = CheckLogPhase::Failed;
        }
    }
}
