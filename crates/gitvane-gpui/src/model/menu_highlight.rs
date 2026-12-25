use crate::element_ids::{KEY_DOWN, KEY_END, KEY_HOME, KEY_UP};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HighlightStep {
    Next,
    Previous,
    First,
    Last,
}

impl HighlightStep {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            KEY_DOWN => Some(Self::Next),
            KEY_UP => Some(Self::Previous),
            KEY_HOME => Some(Self::First),
            KEY_END => Some(Self::Last),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MenuHighlight {
    index: Option<usize>,
}

fn first_enabled(enabled: &[bool], mut order: impl Iterator<Item = usize>) -> Option<usize> {
    order.find(|index| enabled.get(*index).is_some_and(|on| *on))
}

impl MenuHighlight {
    pub fn index(self) -> Option<usize> {
        self.index
    }

    pub fn seed(&mut self, enabled: &[bool]) {
        if self.index.is_none() {
            self.index = first_enabled(enabled, 0..enabled.len());
        }
    }

    pub fn jump(&mut self, typed: char, labels: &[impl AsRef<str>]) -> Option<usize> {
        let count = labels.len();
        let start = self.index.map_or(0, |index| index + 1);
        let starts = |index: &usize| {
            let first = labels[*index].as_ref().chars().next();
            first.is_some_and(|first| first.to_lowercase().eq(typed.to_lowercase()))
        };
        let landed = (0..count).map(|offset| (start + offset) % count).find(starts);
        if landed.is_some() {
            self.index = landed;
        }
        landed
    }

    pub fn step(&mut self, step: HighlightStep, enabled: &[bool]) {
        let count = enabled.len();
        let landed = match (step, self.index) {
            (HighlightStep::First, _) | (HighlightStep::Next, None) => {
                first_enabled(enabled, 0..count)
            }
            (HighlightStep::Last, _) | (HighlightStep::Previous, None) => {
                first_enabled(enabled, (0..count).rev())
            }
            (HighlightStep::Next, Some(origin)) => {
                first_enabled(enabled, (1..=count).map(|offset| (origin + offset) % count))
            }
            (HighlightStep::Previous, Some(origin)) => {
                first_enabled(enabled, (1..=count).map(|offset| (origin + count - offset) % count))
            }
        };
        if landed.is_some() {
            self.index = landed;
        }
    }
}
