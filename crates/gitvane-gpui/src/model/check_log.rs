use gpui::SharedString;
use shared_types::provider::ProviderJobLog;

use crate::model::{FindState, next_hit};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLogPhase {
    Loading,
    Ready,
    Failed,
}

#[derive(Debug)]
pub struct CheckLog {
    job_id: String,
    name: SharedString,
    url: Option<String>,
    generation: u64,
    phase: CheckLogPhase,
    lines: Vec<SharedString>,
    truncated: bool,
    find: FindState,
    searched: Option<String>,
    hits: Vec<usize>,
    position: Option<usize>,
}

fn displayed(text: &str) -> SharedString {
    text.chars()
        .take(theme::CHECK_LOG_LINE_MAX_CHARS)
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect::<String>()
        .into()
}

impl CheckLog {
    pub fn new(job_id: String, name: SharedString, url: Option<String>, generation: u64) -> Self {
        Self {
            job_id,
            name,
            url,
            generation,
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

    pub fn generation(&self) -> u64 {
        self.generation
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

    pub fn reload(&mut self, generation: u64) {
        self.generation = generation;
        self.phase = CheckLogPhase::Loading;
    }

    pub fn step(&mut self, forward: bool) -> Option<usize> {
        self.position = next_hit(self.position, self.hits.len(), forward);
        self.position.and_then(|rank| self.hits.get(rank).copied())
    }

    pub fn apply(&mut self, generation: u64, searched: Option<String>, log: ProviderJobLog) {
        if self.generation != generation {
            return;
        }
        self.lines = log.lines.iter().map(|line| displayed(&line.text)).collect();
        self.hits = log
            .search_hits
            .iter()
            .filter_map(|hit| usize::try_from(hit.line).ok()?.checked_sub(1))
            .collect();
        self.position = None;
        self.searched = searched;
        self.truncated = log.truncated;
        self.phase = CheckLogPhase::Ready;
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.generation == generation;
        if admitted {
            self.phase = CheckLogPhase::Failed;
        }
        admitted
    }
}
