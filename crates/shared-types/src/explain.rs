use serde::{Deserialize, Serialize};

pub const EXPLAIN_MAX_RANGE_COMMITS: usize = 40;
pub const EXPLAIN_DEFAULT_LANGUAGE: &str = "en";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExplainScope {
    Commit { sha: String },
    Range { from: Option<String>, to: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExplainSpan {
    Text(String),
    Commit(String),
    Path(String),
}

impl ExplainSpan {
    pub fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Commit(text) | Self::Path(text) => text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExplainAnswer {
    pub spans: Vec<ExplainSpan>,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredExplainAnswer {
    pub spans: Vec<ExplainSpan>,
    pub model: String,
    pub language: String,
    pub set_at_ms: i64,
}
