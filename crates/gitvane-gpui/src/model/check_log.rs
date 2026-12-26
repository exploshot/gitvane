use std::rc::Rc;

use chrono::{DateTime, Utc};
use gpui::SharedString;
use providers::contract::dto::{MAX_JOB_LOG_SEARCH_QUERY_BYTES, visible_text};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderJobLog;

use crate::copy;
use crate::model::times::local_label;
use crate::model::{
    CheckLogLine, CheckLogLineKind, FindState, ParsedCheckLog, ReviewCheck, ReviewCheckState,
    RowHeights, TextFlow, char_count, group_thousands, next_hit,
};
use crate::theme;

const GROUP_OPEN_MARK: &str = "\u{25be} ";
const GROUP_CLOSED_MARK: &str = "\u{25b8} ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLogPhase {
    Loading,
    Pending,
    Ready,
    Failed,
}

pub const GROUP_SUFFIX_SEPARATOR: &str = "  ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupHeader {
    pub mark: &'static str,
    pub suffix: Option<String>,
    pub failing: bool,
}

#[derive(Debug)]
pub struct CheckLog {
    job_id: String,
    running: bool,
    phase: CheckLogPhase,
    parsed: ParsedCheckLog,
    raw: String,
    collapsed: Vec<bool>,
    visible: Vec<usize>,
    truncated: bool,
    find: FindState,
    searched: Option<String>,
    hits: Vec<u64>,
    hit_rows: Vec<usize>,
    hits_truncated: bool,
    position: Option<usize>,
    flow: TextFlow,
    timestamps: bool,
    current_error: Option<usize>,
    opened: bool,
    reveal: Option<usize>,
    fetched: Option<DateTime<Utc>>,
}

#[derive(Debug)]
pub struct CheckDetail<S = ReviewCheck>(pub Option<(S, Option<CheckLog>)>);

impl<S> Default for CheckDetail<S> {
    fn default() -> Self {
        Self(None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSubject {
    pub job_id: Option<String>,
    pub name: SharedString,
    pub state: ReviewCheckState,
    pub workflow: Option<SharedString>,
    pub url: Option<String>,
    pub attempt: Option<u32>,
    pub duration: Option<SharedString>,
    pub excerpt: Option<SharedString>,
    pub rerunnable: bool,
}

impl From<&ReviewCheck> for LogSubject {
    fn from(check: &ReviewCheck) -> Self {
        Self {
            job_id: check.job_id.clone(),
            name: check.name.clone(),
            state: check.state,
            workflow: check.workflow.clone(),
            url: check.url.clone(),
            attempt: check.attempt,
            duration: check.duration.label(),
            excerpt: check.failure_excerpt.clone(),
            rerunnable: !check.outdated,
        }
    }
}

impl<S> CheckDetail<S> {
    pub fn log(&self) -> Option<&CheckLog> {
        self.0.as_ref()?.1.as_ref()
    }

    pub fn log_mut(&mut self) -> Option<&mut CheckLog> {
        self.0.as_mut()?.1.as_mut()
    }
}

impl CheckLog {
    pub fn new(job_id: String, running: bool) -> Self {
        Self {
            job_id,
            running,
            phase: CheckLogPhase::Loading,
            parsed: ParsedCheckLog::default(),
            raw: String::new(),
            collapsed: Vec::new(),
            visible: Vec::new(),
            truncated: false,
            find: FindState::default(),
            searched: None,
            hits: Vec::new(),
            hit_rows: Vec::new(),
            hits_truncated: false,
            position: None,
            flow: TextFlow::default(),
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

    pub fn phase(&self) -> CheckLogPhase {
        self.phase
    }

    pub fn runner(&self) -> Option<&SharedString> {
        self.parsed.runner()
    }

    pub fn line_count(&self) -> usize {
        self.parsed.lines().len()
    }

    pub fn visible_line(&self, position: usize) -> Option<(usize, &CheckLogLine)> {
        let row = *self.visible.get(position)?;
        self.parsed.lines().get(row).map(|line| (row, line))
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

    pub fn timestamps(&self) -> bool {
        self.timestamps
    }

    pub fn all_collapsed(&self) -> bool {
        !self.collapsed.is_empty() && self.collapsed.iter().all(|collapsed| *collapsed)
    }

    pub fn fetched_label(&self) -> Option<String> {
        self.fetched.map(local_label)
    }

    pub fn group_header(&self, line: &CheckLogLine) -> Option<GroupHeader> {
        let (CheckLogLineKind::GroupStart, Some(group)) = (line.kind, line.group) else {
            return None;
        };
        let entry = self.parsed.groups().get(group)?;
        let collapsed = self.group_collapsed(group);
        Some(GroupHeader {
            mark: if collapsed { GROUP_CLOSED_MARK } else { GROUP_OPEN_MARK },
            suffix: collapsed
                .then(|| copy::review_check_log_lines(&group_thousands(entry.lines as u64))),
            failing: entry.errors > 0,
        })
    }

    fn line_chars(&self, line: &CheckLogLine) -> usize {
        let header = self.group_header(line).map_or(0, |header| {
            char_count(header.mark)
                + header
                    .suffix
                    .map_or(0, |suffix| char_count(GROUP_SUFFIX_SEPARATOR) + char_count(&suffix))
        });
        let indent = if line.group.is_some() && line.kind != CheckLogLineKind::GroupStart {
            group_indent_chars()
        } else {
            0
        };
        line.spans.iter().fold(header + indent, |total, span| total + char_count(&span.text))
    }

    pub fn flow(&self) -> &TextFlow {
        &self.flow
    }

    pub fn toggle_wrap(&mut self) {
        self.flow.toggle_wrap();
    }

    pub fn text_width_px(&self, list_px: f32) -> f32 {
        let list_px = if list_px > 0.0 { list_px } else { theme::CHECK_LOG_LIST_FALLBACK_PX };
        let timestamps = if self.timestamps { theme::CHECK_LOG_TIMESTAMP_WIDTH_PX } else { 0.0 };
        list_px - theme::CHECK_LOG_NUMBER_WIDTH_PX - theme::CHECK_LOG_RULE_WIDTH_PX - timestamps
    }

    pub fn wrap_columns(&self, list_px: f32) -> Option<usize> {
        self.flow.columns(self.text_width_px(list_px), theme::sized(theme::TYPE_ROW_SECONDARY_PX))
    }

    pub fn row_heights(&self, list_px: f32) -> Rc<RowHeights> {
        self.flow.heights(theme::sized(theme::CHECK_LOG_ROW_PX), self.wrap_columns(list_px))
    }

    pub fn max_hscroll(&self, list_px: f32) -> f32 {
        self.flow
            .max_scroll(theme::sized(theme::TYPE_ROW_SECONDARY_PX), self.text_width_px(list_px))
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

    pub fn set_all_collapsed(&mut self, collapsed: bool) {
        self.collapsed.iter_mut().for_each(|state| *state = collapsed);
        self.rebuild_visible();
    }

    pub fn step_error(&mut self, forward: bool) {
        let Some(rank) = wrapping_step(self.current_error, self.parsed.errors().len(), forward)
        else {
            return;
        };
        self.current_error = Some(rank);
        if let Some(row) = self.parsed.errors().get(rank).copied() {
            self.show_row(row);
        }
    }

    pub fn jump_to_first_error(&mut self) {
        if !self.parsed.errors().is_empty() {
            self.current_error = Some(0);
        }
        if let Some(row) = self.current_error_row() {
            self.show_row(row);
        }
    }

    pub fn copyable_text(&self) -> Result<String> {
        if self.phase != CheckLogPhase::Ready || self.raw.is_empty() {
            return Err(Error::Validation {
                reason: copy::REVIEW_CHECK_LOG_COPY_UNAVAILABLE.to_owned(),
            });
        }
        Ok(self.raw.clone())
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
        let chars = self
            .visible
            .iter()
            .filter_map(|row| self.parsed.lines().get(*row))
            .map(|line| self.line_chars(line))
            .collect();
        self.flow.set_lines(chars);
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

    pub fn find_refusal(&self) -> Option<&'static str> {
        (self.find.query().len() > MAX_JOB_LOG_SEARCH_QUERY_BYTES)
            .then_some(copy::REVIEW_CHECK_LOG_QUERY_TOO_LONG)
    }

    pub fn search_query(&self) -> Option<String> {
        let query = self.find.query();
        (!query.is_empty() && self.find_refusal().is_none()).then(|| query.to_owned())
    }

    pub fn find_counter(&self) -> String {
        copy::review_check_log_find_counter(self.position, self.hits.len(), self.hits_truncated)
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

    pub fn clear_find(&mut self) {
        self.find.clear();
        self.searched = None;
        self.hits.clear();
        self.hit_rows.clear();
        self.hits_truncated = false;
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
        self.raw.clear();
        for (index, line) in log.lines.iter().enumerate() {
            if index > 0 {
                self.raw.push('\n');
            }
            self.raw.push_str(&visible_text(&line.text));
        }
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
        self.hits_truncated = log.search_hits_truncated;
        self.hits = log.search_hits.iter().map(|hit| hit.line.saturating_sub(1)).collect();
        self.hit_rows = self.hits.iter().filter_map(|line| self.parsed.row_of(*line)).collect();
        self.hit_rows.sort_unstable();
        self.hit_rows.dedup();
        self.rebuild_visible();
        self.fetched = Some(Utc::now());
        if !self.opened {
            self.opened = true;
            self.flow.reset_scroll();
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

pub fn wrapping_step(current: Option<usize>, total: usize, forward: bool) -> Option<usize> {
    let last = total.checked_sub(1)?;
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => last,
        (Some(rank), true) => (rank + 1) % total,
        (Some(rank), false) => (rank + last) % total,
    })
}

fn group_indent_chars() -> usize {
    (theme::CHECK_LOG_GROUP_INDENT_PX
        / (theme::sized(theme::TYPE_ROW_SECONDARY_PX) * theme::MONO_ADVANCE_EM))
        .ceil() as usize
}
