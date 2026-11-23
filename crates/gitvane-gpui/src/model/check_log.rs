use gpui::SharedString;
use shared_types::provider::ProviderJobLog;

use crate::messages::needs_escape;
use crate::model::{FindState, next_hit};
use crate::theme;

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
    phase: CheckLogPhase,
    lines: Vec<SharedString>,
    truncated: bool,
    find: FindState,
    searched: Option<String>,
    hits: Vec<u64>,
    position: Option<usize>,
}

fn displayed(text: &str) -> SharedString {
    text.chars()
        .take(theme::CHECK_LOG_LINE_MAX_CHARS)
        .map(|character| if needs_escape(character) { ' ' } else { character })
        .collect::<String>()
        .into()
}

impl CheckLog {
    pub fn new(job_id: String, name: SharedString, url: Option<String>, running: bool) -> Self {
        Self {
            job_id,
            name,
            url,
            running,
            phase: CheckLogPhase::Loading,
            lines: Vec::new(),
            truncated: false,
            find: FindState::default(),
            searched: None,
            hits: Vec::new(),
            position: None,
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

    pub fn lines(&self) -> &[SharedString] {
        &self.lines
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
        self.position = None;
    }

    pub fn pend(&mut self) {
        if self.lines.is_empty() {
            self.phase = CheckLogPhase::Pending;
        }
    }

    pub fn reload(&mut self) {
        if matches!(self.phase, CheckLogPhase::Failed | CheckLogPhase::Pending) {
            self.phase = CheckLogPhase::Loading;
        }
    }

    pub fn step(&mut self, forward: bool) -> Option<u64> {
        self.position = next_hit(self.position, self.hits.len(), forward);
        self.position.and_then(|rank| self.hits.get(rank).copied())
    }

    pub fn apply(&mut self, searched: Option<String>, log: ProviderJobLog) {
        self.lines = log.lines.iter().map(|line| displayed(&line.text)).collect();
        self.hits = log.search_hits.iter().map(|hit| hit.line.saturating_sub(1)).collect();
        if self.searched != searched {
            self.position = None;
        }
        self.position = self.position.filter(|rank| *rank < self.hits.len());
        self.searched = searched;
        self.truncated = log.truncated;
        self.phase = CheckLogPhase::Ready;
    }

    pub fn fail(&mut self) {
        if self.lines.is_empty() {
            self.phase = CheckLogPhase::Failed;
        }
    }
}
