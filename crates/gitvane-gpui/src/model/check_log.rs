use gpui::SharedString;
use shared_types::provider::ProviderJobLog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLogPhase {
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone)]
pub struct CheckLog {
    check: usize,
    generation: u64,
    phase: CheckLogPhase,
    lines: Vec<SharedString>,
    truncated: bool,
}

impl CheckLog {
    pub fn new(check: usize, generation: u64) -> Self {
        Self {
            check,
            generation,
            phase: CheckLogPhase::Loading,
            lines: Vec::new(),
            truncated: false,
        }
    }

    pub fn check(&self) -> usize {
        self.check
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

    pub fn reload(&mut self, generation: u64) {
        self.generation = generation;
        self.phase = CheckLogPhase::Loading;
    }

    pub fn apply(&mut self, generation: u64, log: ProviderJobLog) -> bool {
        let admitted = self.generation == generation;
        if admitted {
            self.lines = log.lines.into_iter().map(|line| SharedString::from(line.text)).collect();
            self.truncated = log.truncated;
            self.phase = CheckLogPhase::Ready;
        }
        admitted
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.generation == generation;
        if admitted {
            self.phase = CheckLogPhase::Failed;
        }
        admitted
    }
}
