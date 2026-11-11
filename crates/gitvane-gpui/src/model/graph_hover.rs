use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::theme;

#[derive(Debug, Clone)]
pub struct GraphHover {
    pub sha: String,
    dimmed: Rc<HashSet<usize>>,
    since: Instant,
}

impl GraphHover {
    pub fn new(sha: String, dimmed: HashSet<usize>, since: Instant) -> Self {
        Self { sha, dimmed: Rc::new(dimmed), since }
    }

    pub fn dims(&self, row: usize) -> bool {
        self.dimmed.contains(&row)
    }

    pub fn dimmed_count(&self) -> usize {
        self.dimmed.len()
    }

    pub fn progress(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.since);
        (elapsed.as_secs_f32() / Duration::from_millis(theme::GRAPH_HOVER_FADE_MS).as_secs_f32())
            .min(1.0)
    }

    pub fn opacity(&self, now: Instant) -> f32 {
        1.0 + (theme::GRAPH_HOVER_DIM_OPACITY - 1.0) * self.progress(now)
    }

    pub fn fading(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }
}
