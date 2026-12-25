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
        self.text.len() >= MIN_OID_PREFIX_CHARS && node.sha.starts_with(&self.text)
            || [&node.summary, &node.author.name, &node.author.email]
                .into_iter()
                .chain(node.body.as_ref())
                .any(|value| value.to_lowercase().contains(&self.text))
    }
}
