use shared_errors::{Error, Result};

pub const PR_QUERY_MAX_DEPTH: usize = 8;
pub const PR_QUERY_MAX_CLAUSES: usize = 64;
pub const PR_QUERY_MAX_TEXT_BYTES: usize = 4_096;
pub const PR_QUERY_MAX_LABEL_BYTES: usize = 256;
pub const PR_QUERY_EMPTY_GROUP: &str = "pull request query group needs at least one clause";

const ROOT_DEPTH: usize = 1;
const TOO_DEEP: &str = "pull request query nesting exceeds its budget";
const TOO_MANY_CLAUSES: &str = "pull request query clause count exceeds its budget";
const EMPTY_TEXT: &str = "pull request query text must not be empty";
const OVERSIZED_TEXT: &str = "pull request query text exceeds its stored budget";
const CONTROL_TEXT: &str = "pull request query text must not contain control characters";
const ENCODE_FAILURE: &str = "pull request query could not be encoded";
const DECODE_FAILURE: &str = "pull request query could not be decoded";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrQueryState {
    Open,
    Merged,
    Closed,
    Locked,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrQuery {
    And(Vec<PrQuery>),
    Or(Vec<PrQuery>),
    Not(Box<PrQuery>),
    Author(String),
    State(PrQueryState),
    Label(String),
    RepoPattern(String),
    RepoIdEquals(String),
    TitleContains(String),
    HeadOidEquals(String),
    Assignee(String),
    ReviewRequested(String),
    CiStatus(String),
    HasConflict(bool),
    IsStacked(bool),
    StackedOnMyBranches(String),
}

impl PrQuery {
    pub fn validated(&self) -> Result<()> {
        let mut clauses = 0usize;
        self.walk(ROOT_DEPTH, &mut clauses)
    }

    pub fn to_validated_json(&self) -> Result<String> {
        self.validated()?;
        serde_json::to_string(self)
            .map_err(|error| Error::Validation { reason: format!("{ENCODE_FAILURE}: {error}") })
    }

    pub fn from_validated_json(raw: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(raw)
            .map_err(|error| Error::Validation { reason: format!("{DECODE_FAILURE}: {error}") })?;
        parsed.validated()?;
        Ok(parsed)
    }

    fn walk(&self, depth: usize, clauses: &mut usize) -> Result<()> {
        if depth > PR_QUERY_MAX_DEPTH {
            return Err(Error::Validation { reason: TOO_DEEP.to_string() });
        }
        *clauses += 1;
        if *clauses > PR_QUERY_MAX_CLAUSES {
            return Err(Error::Validation { reason: TOO_MANY_CLAUSES.to_string() });
        }
        match self {
            Self::And(group) | Self::Or(group) => {
                if group.is_empty() {
                    return Err(Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() });
                }
                for clause in group {
                    clause.walk(depth + 1, clauses)?;
                }
                Ok(())
            }
            Self::Not(clause) => clause.walk(depth + 1, clauses),
            Self::State(_) | Self::HasConflict(_) | Self::IsStacked(_) => Ok(()),
            Self::Label(text) => validate_text(text, PR_QUERY_MAX_LABEL_BYTES),
            Self::Author(text)
            | Self::RepoPattern(text)
            | Self::RepoIdEquals(text)
            | Self::TitleContains(text)
            | Self::HeadOidEquals(text)
            | Self::Assignee(text)
            | Self::ReviewRequested(text)
            | Self::CiStatus(text) => validate_text(text, PR_QUERY_MAX_TEXT_BYTES),
            Self::StackedOnMyBranches(text) => validate_text(text, PR_QUERY_MAX_TEXT_BYTES),
        }
    }
}

fn validate_text(value: &str, budget: usize) -> Result<()> {
    if value.is_empty() {
        return Err(Error::Validation { reason: EMPTY_TEXT.to_string() });
    }
    if value.len() > budget {
        return Err(Error::Validation {
            reason: format!("{OVERSIZED_TEXT}: {} exceeds {budget}", value.len()),
        });
    }
    if value.chars().any(char::is_control) {
        return Err(Error::Validation { reason: CONTROL_TEXT.to_string() });
    }
    Ok(())
}
