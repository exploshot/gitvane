use serde::{Deserialize, Serialize};
use shared_errors::{Error, InvalidRequestSite, Result};
use specta::Type;

pub const MAX_REVIEW_BRANCH_BYTES: usize = 255;
const COMMIT_OID_BYTES: usize = 40;
const FORBIDDEN_BRANCH_CHARS: [char; 8] = [' ', '~', '^', ':', '?', '*', '[', '\\'];
const FORBIDDEN_BRANCH_FRAGMENTS: [&str; 4] = ["..", "@{", "//", ".lock/"];
const FORBIDDEN_BRANCH_SUFFIXES: [&str; 3] = [".lock", "/", "."];
const FORBIDDEN_BRANCH_PREFIXES: [&str; 2] = ["-", "/"];
const FORBIDDEN_BRANCH_NAME: &str = "@";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ReviewTarget {
    #[serde(rename_all = "camelCase")]
    Branch { name: String },
    #[serde(rename_all = "camelCase")]
    CommitRange { base_oid: String, head_oid: String },
}

impl ReviewTarget {
    pub fn validate(&self) -> Result<()> {
        let valid = match self {
            Self::Branch { name } => valid_branch_name(name),
            Self::CommitRange { base_oid, head_oid } => {
                valid_commit_oid(base_oid) && valid_commit_oid(head_oid)
            }
        };
        if valid {
            Ok(())
        } else {
            Err(Error::invalid_agent_run(InvalidRequestSite::AgentRunDtoValidation))
        }
    }
}

pub fn valid_commit_oid(value: &str) -> bool {
    value.len() == COMMIT_OID_BYTES && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn valid_branch_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_REVIEW_BRANCH_BYTES
        && name != FORBIDDEN_BRANCH_NAME
        && !name.chars().any(|ch| ch.is_control() || FORBIDDEN_BRANCH_CHARS.contains(&ch))
        && !FORBIDDEN_BRANCH_FRAGMENTS.iter().any(|fragment| name.contains(fragment))
        && !FORBIDDEN_BRANCH_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
        && !FORBIDDEN_BRANCH_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        && name.split('/').all(|part| !part.starts_with('.'))
}
