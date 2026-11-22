#[derive(Debug, Default)]
pub struct FindState {
    open: bool,
    query: String,
    current: Option<String>,
}

impl FindState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.current = None;
    }

    pub fn position(&self, hits: &[String]) -> Option<usize> {
        let current = self.current.as_ref()?;
        hits.iter().position(|hit| hit == current)
    }

    pub fn step(&mut self, hits: &[String], forward: bool) -> Option<&str> {
        let total = hits.len();
        let next = match (self.position(hits), forward) {
            _ if total == 0 => None,
            (Some(at), true) => Some((at + 1) % total),
            (Some(at), false) => Some((at + total - 1) % total),
            (None, true) => Some(0),
            (None, false) => Some(total - 1),
        };
        self.current = next.and_then(|index| hits.get(index).cloned());
        self.current.as_deref()
    }
}
