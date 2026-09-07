use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::sql::error::sql_err;
use crate::sql::records::{validate_commit_oid, PullRequestState};
use crate::sql::schema::SQL_RECORD_SUBJECT;

pub const SAVED_VIEW_FILTER_MAX_DEPTH: usize = 8;
pub const SAVED_VIEW_FILTER_MAX_CLAUSES: usize = 64;
pub const SAVED_VIEW_FILTER_MAX_TEXT_BYTES: usize = 512;

const ENCODE_OPERATION: &str = "saved_view_filter_encode";
const DECODE_OPERATION: &str = "saved_view_filter_decode";
const TOO_DEEP: &str = "saved view filter nesting exceeds its budget";
const TOO_MANY_CLAUSES: &str = "saved view filter clause count exceeds its budget";
const EMPTY_GROUP: &str = "saved view filter group needs at least one clause";
const OVERSIZED_TEXT: &str = "saved view filter text exceeds its budget";
const EMPTY_TEXT: &str = "saved view filter text must not be empty";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedViewFilter {
    All(Vec<SavedViewFilter>),
    Any(Vec<SavedViewFilter>),
    Not(Box<SavedViewFilter>),
    StateEquals(PullRequestState),
    TitleContains(String),
    HeadOidEquals(String),
    ProviderRepositoryEquals(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrViewRecord {
    pub id: crate::sql::ids::RecordId,
    pub name: String,
    pub filter: SavedViewFilter,
    pub sort_order: i64,
    pub updated_at: i64,
}

impl SavedViewFilter {
    pub fn validated(&self) -> Result<()> {
        let mut clauses = 0usize;
        self.walk(1, &mut clauses)
    }

    pub fn to_validated_json(&self) -> Result<String> {
        self.validated()?;
        serde_json::to_string(self).map_err(sql_err(ENCODE_OPERATION, SQL_RECORD_SUBJECT))
    }

    pub fn from_validated_json(raw: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(raw)
            .map_err(sql_err(DECODE_OPERATION, SQL_RECORD_SUBJECT))?;
        parsed.validated()?;
        Ok(parsed)
    }

    fn walk(&self, depth: usize, clauses: &mut usize) -> Result<()> {
        if depth > SAVED_VIEW_FILTER_MAX_DEPTH {
            return Err(Error::Validation { reason: TOO_DEEP.to_string() });
        }
        *clauses += 1;
        if *clauses > SAVED_VIEW_FILTER_MAX_CLAUSES {
            return Err(Error::Validation { reason: TOO_MANY_CLAUSES.to_string() });
        }
        match self {
            Self::All(group) | Self::Any(group) => {
                if group.is_empty() {
                    return Err(Error::Validation { reason: EMPTY_GROUP.to_string() });
                }
                for clause in group {
                    clause.walk(depth + 1, clauses)?;
                }
                Ok(())
            }
            Self::Not(clause) => clause.walk(depth + 1, clauses),
            Self::StateEquals(_) => Ok(()),
            Self::TitleContains(needle) => validate_filter_text(needle),
            Self::HeadOidEquals(oid) => validate_commit_oid(oid),
            Self::ProviderRepositoryEquals(id) => {
                crate::sql::ids::RecordId::parse(id).map(|_| ())
            }
        }
    }
}

fn validate_filter_text(value: &str) -> Result<()> {
    if value.is_empty() {
        return Err(Error::Validation { reason: EMPTY_TEXT.to_string() });
    }
    if value.len() > SAVED_VIEW_FILTER_MAX_TEXT_BYTES {
        return Err(Error::Validation {
            reason: format!("{OVERSIZED_TEXT}: {} exceeds {SAVED_VIEW_FILTER_MAX_TEXT_BYTES}", value.len()),
        });
    }
    Ok(())
}

impl SavedPrViewRecord {
    pub fn validated(&self) -> Result<()> {
        crate::sql::records::validate_text_field(
            &self.name,
            crate::sql::records::MAX_TEXT_FIELD_BYTES,
        )?;
        self.filter.validated()
    }
}
