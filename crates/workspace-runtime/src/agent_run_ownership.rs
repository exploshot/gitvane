use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::{AgentWorktreeOwnership, AgentWorktreeOwnershipSnapshot};

const PAGE_LIMIT: usize = store::AGENT_RUN_PAGE_LIMIT as usize;
pub const MAX_AGENT_RUN_RESULT_BYTES: usize = 120 * 1024;
const MAX_FIELD_BYTES: usize = 8 * 1024;
const CURSOR_PREFIX: &str = "v2:";
const REVISION_PREFIX: &str = "v1:";
const SHA256_HEX_BYTES: usize = 64;
const MCP_FIELD_SHRINK_DIVISOR: usize = 2;
const CURSOR_INVALID: &str = "agent worktree ownership cursor is invalid";
const OFFSET_INVALID: &str = "agent worktree ownership field offset is invalid";
const RESULT_TOO_LARGE: &str = "agent result exceeds the output limit";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnershipField {
    Path,
    BranchName,
    HeadOid,
    LockReason,
    OwnerRepositoryId,
    OwnerWorktreePath,
}

impl OwnershipField {
    fn value(self, ownership: &AgentWorktreeOwnership) -> Option<&str> {
        match self {
            Self::Path => Some(&ownership.worktree.path),
            Self::BranchName => ownership.worktree.branch_name.as_deref(),
            Self::HeadOid => ownership.worktree.head_oid.as_deref(),
            Self::LockReason => ownership.worktree.lock_reason.as_deref(),
            Self::OwnerRepositoryId => {
                ownership.owner.as_ref().map(|owner| owner.repository_id.as_str())
            }
            Self::OwnerWorktreePath => {
                ownership.owner.as_ref().map(|owner| owner.worktree_path.as_str())
            }
        }
    }

    fn value_mut(self, ownership: &mut AgentWorktreeOwnership) -> Option<&mut String> {
        match self {
            Self::Path => Some(&mut ownership.worktree.path),
            Self::BranchName => ownership.worktree.branch_name.as_mut(),
            Self::HeadOid => ownership.worktree.head_oid.as_mut(),
            Self::LockReason => ownership.worktree.lock_reason.as_mut(),
            Self::OwnerRepositoryId => {
                ownership.owner.as_mut().map(|owner| &mut owner.repository_id)
            }
            Self::OwnerWorktreePath => {
                ownership.owner.as_mut().map(|owner| &mut owner.worktree_path)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnershipRow {
    #[serde(flatten)]
    pub ownership: AgentWorktreeOwnership,
    pub truncated_fields: Vec<OwnershipField>,
    pub path_cursor: String,
}

impl OwnershipRow {
    pub fn shrink_for_mcp(&mut self) -> bool {
        let mut candidates = vec![(OwnershipField::Path, self.ownership.worktree.path.len())];
        for field in [
            OwnershipField::BranchName,
            OwnershipField::HeadOid,
            OwnershipField::LockReason,
            OwnershipField::OwnerRepositoryId,
            OwnershipField::OwnerWorktreePath,
        ] {
            if let Some(value) = field.value(&self.ownership) {
                candidates.push((field, value.len()));
            }
        }
        let Some((field, size)) = candidates.into_iter().max_by_key(|(_, size)| *size) else {
            return false;
        };
        if size == 0 {
            return false;
        }
        let Some(value) = field.value_mut(&mut self.ownership) else {
            return false;
        };
        let mut end = size / MCP_FIELD_SHRINK_DIVISOR;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
        if !self.truncated_fields.contains(&field) {
            self.truncated_fields.push(field);
        }
        true
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
pub enum OwnershipPage {
    AvailablePage {
        rows: Vec<OwnershipRow>,
        #[serde(rename = "nextCursor")]
        next_cursor: Option<String>,
    },
    RepositoryUnavailable {
        #[serde(rename = "repositoryPath")]
        repository_path: String,
    },
    CursorChanged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
pub enum OwnershipFieldResult {
    Available {
        chunk: String,
        revision: String,
        #[serde(rename = "nextOffset")]
        next_offset: Option<usize>,
    },
    RepositoryUnavailable {
        #[serde(rename = "repositoryPath")]
        repository_path: String,
    },
    WorktreeUnavailable,
    FieldUnavailable {
        field: OwnershipField,
    },
    Changed {
        field: OwnershipField,
    },
}

pub fn ownership_page(
    snapshot: AgentWorktreeOwnershipSnapshot,
    cursor: Option<String>,
) -> Result<OwnershipPage> {
    let mut rows = match snapshot {
        AgentWorktreeOwnershipSnapshot::Available { rows } => rows,
        AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path } => {
            return Ok(OwnershipPage::RepositoryUnavailable { repository_path });
        }
    };
    let path = cursor.as_deref().map(validate_cursor).transpose()?;
    rows.sort_by(|left, right| left.worktree.path.cmp(&right.worktree.path));
    let total = rows.len();
    let start = match path {
        Some(value) => {
            match rows.iter().rposition(|row| encode_cursor(&row.worktree.path) == value) {
                Some(index) => index + 1,
                None => return Ok(OwnershipPage::CursorChanged),
            }
        }
        None => 0,
    };
    let mut rows =
        rows.into_iter().skip(start).take(PAGE_LIMIT).map(bounded_row).collect::<Vec<_>>();
    loop {
        let end = start + rows.len();
        let next_cursor = if end < total {
            Some(rows.last().ok_or_else(result_too_large)?.path_cursor.clone())
        } else {
            None
        };
        let page = OwnershipPage::AvailablePage { rows: rows.clone(), next_cursor };
        if serialized_size(&page)? <= MAX_AGENT_RUN_RESULT_BYTES {
            return Ok(page);
        }
        rows.pop();
        if rows.is_empty() {
            return Err(result_too_large());
        }
    }
}

pub fn ownership_field(
    snapshot: AgentWorktreeOwnershipSnapshot,
    cursor: String,
    selected_field: OwnershipField,
    offset: usize,
    revision: Option<String>,
) -> Result<OwnershipFieldResult> {
    let rows = match snapshot {
        AgentWorktreeOwnershipSnapshot::Available { rows } => rows,
        AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path } => {
            return Ok(OwnershipFieldResult::RepositoryUnavailable { repository_path });
        }
    };
    validate_cursor(&cursor)?;
    let row = match rows.into_iter().find(|row| encode_cursor(&row.worktree.path) == cursor) {
        Some(row) => row,
        None => return Ok(OwnershipFieldResult::WorktreeUnavailable),
    };
    let Some(value) = selected_field.value(&row) else {
        if offset > 0 || revision.is_some() {
            return Ok(OwnershipFieldResult::Changed { field: selected_field });
        }
        return Ok(OwnershipFieldResult::FieldUnavailable { field: selected_field });
    };
    let current_revision = format!("{REVISION_PREFIX}{:x}", Sha256::digest(value.as_bytes()));
    if (offset > 0 && revision.as_deref() != Some(current_revision.as_str()))
        || revision.as_ref().is_some_and(|expected| expected != &current_revision)
    {
        return Ok(OwnershipFieldResult::Changed { field: selected_field });
    }
    if offset > value.len() || !value.is_char_boundary(offset) {
        return Err(Error::Validation { reason: OFFSET_INVALID.to_owned() });
    }
    let mut end = value.len().min(offset.saturating_add(MAX_FIELD_BYTES));
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    let chunk = value
        .get(offset..end)
        .ok_or_else(|| Error::Validation { reason: OFFSET_INVALID.to_owned() })?;
    Ok(OwnershipFieldResult::Available {
        chunk: chunk.to_owned(),
        revision: current_revision,
        next_offset: (end < value.len()).then_some(end),
    })
}

fn bounded_row(mut ownership: AgentWorktreeOwnership) -> OwnershipRow {
    let path_cursor = encode_cursor(&ownership.worktree.path);
    let mut truncated_fields = Vec::new();
    truncate_field(&mut ownership.worktree.path, OwnershipField::Path, &mut truncated_fields);
    for (field, value) in [
        (OwnershipField::BranchName, &mut ownership.worktree.branch_name),
        (OwnershipField::HeadOid, &mut ownership.worktree.head_oid),
        (OwnershipField::LockReason, &mut ownership.worktree.lock_reason),
    ] {
        if let Some(value) = value {
            truncate_field(value, field, &mut truncated_fields);
        }
    }
    if let Some(owner) = &mut ownership.owner {
        truncate_field(
            &mut owner.repository_id,
            OwnershipField::OwnerRepositoryId,
            &mut truncated_fields,
        );
        truncate_field(
            &mut owner.worktree_path,
            OwnershipField::OwnerWorktreePath,
            &mut truncated_fields,
        );
    }
    OwnershipRow { ownership, truncated_fields, path_cursor }
}

fn truncate_field(
    value: &mut String,
    field: OwnershipField,
    truncated_fields: &mut Vec<OwnershipField>,
) {
    if value.len() <= MAX_FIELD_BYTES {
        return;
    }
    let mut end = MAX_FIELD_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
    truncated_fields.push(field);
}

fn encode_cursor(path: &str) -> String {
    format!("{CURSOR_PREFIX}{:x}", Sha256::digest(path.as_bytes()))
}

fn validate_cursor(cursor: &str) -> Result<&str> {
    let invalid = || Error::Validation { reason: CURSOR_INVALID.to_owned() };
    let encoded = cursor.strip_prefix(CURSOR_PREFIX).ok_or_else(invalid)?;
    if encoded.len() != SHA256_HEX_BYTES
        || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid());
    }
    Ok(cursor)
}

fn serialized_size<T: Serialize>(value: &T) -> Result<usize> {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len())
        .map_err(|_| Error::AgentRun { reason: shared_errors::AgentRunError::Persistence })
}

fn result_too_large() -> Error {
    Error::Validation { reason: RESULT_TOO_LARGE.to_owned() }
}
