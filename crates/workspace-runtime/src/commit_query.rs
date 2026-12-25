use git_engine::MIN_OID_PREFIX_CHARS;
use shared_types::CommitNode;

#[derive(Debug, Clone)]
pub struct CommitQuery {
    text: String,
}

impl CommitQuery {
    pub fn new(term: &str) -> Self {
        Self { text: term.trim().to_lowercase() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn matches(&self, node: &CommitNode) -> bool {
        self.text.len() >= MIN_OID_PREFIX_CHARS && self.found_in(&node.sha)
            || [&node.summary, &node.author.name, &node.author.email]
                .into_iter()
                .chain(node.body.as_ref())
                .any(|value| self.found_in(value))
    }

    pub fn found_in(&self, value: &str) -> bool {
        self.text.is_empty()
            || value.char_indices().any(|(at, _)| {
                let mut rest = value[at..].chars().flat_map(char::to_lowercase);
                self.text.chars().all(|wanted| rest.next() == Some(wanted))
            })
    }
}
