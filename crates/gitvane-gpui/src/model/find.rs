#[derive(Debug, Default)]
pub struct FindState {
    query: String,
    current: Option<String>,
}

impl FindState {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.current = None;
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn set_current(&mut self, sha: String) {
        self.current = Some(sha);
    }
}

pub fn next_hit(position: Option<usize>, total: usize, forward: bool) -> Option<usize> {
    match (position, forward) {
        _ if total == 0 => None,
        (Some(at), true) => Some((at + 1) % total),
        (Some(at), false) => Some((at + total - 1) % total),
        (None, true) => Some(0),
        (None, false) => Some(total - 1),
    }
}
