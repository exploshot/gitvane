#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteStep {
    Previous,
    Next,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CommandPalette {
    query: String,
    active: usize,
}

impl CommandPalette {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn active(&self, count: usize) -> Option<usize> {
        count.checked_sub(1).map(|last| self.active.min(last))
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.active = 0;
    }

    pub fn step(&mut self, step: PaletteStep, count: usize) {
        let Some(current) = self.active(count) else {
            return;
        };
        self.active = match step {
            PaletteStep::Next => (current + 1) % count,
            PaletteStep::Previous => (current + count - 1) % count,
        };
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}
