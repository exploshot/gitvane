use std::path::Path;

use redb::{TableDefinition, TableHandle};
use sha2::{Digest, Sha256};
use shared_types::endpoint::{
    is_remote_endpoint, parse_repository_endpoint, repository_endpoint_uri,
};
use shared_types::{RepositoryIdentity, RepositoryIdentityError};

pub const SCHEMA_VERSION: u32 = 30;

pub const SCHEMA_VERSION_KEY: &str = "schema_version";

pub const STORE_FILE_NAME: &str = "state.redb";

pub const CACHE_IDENTITY_TABLE: TableDefinition<&str, &str> =
    TableDefinition::new("cache_identity_v1");

pub const AGENT_RUN_STATS_CACHE_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("agent_run_stats_cache_v2");

pub const META_TABLE: TableDefinition<&str, u32> = TableDefinition::new("meta");

pub const COMMIT_GRAPH_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_graph_cache");

pub const COMMIT_NODE_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_node_cache_v1");

pub const PR_FLOW_INSIGHTS_CACHE_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("pr_flow_insights_v1");

pub const CI_INSIGHTS_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("ci_insights_cache_v1");

pub const COUPLING_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("coupling_cache_v1");

pub const GRAPH_DATE_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("graph_date_cache_v1");

pub const GRAPH_HEAT_CACHE_TABLE: TableDefinition<(&[u8], &str), &[u8]> =
    TableDefinition::new("graph_heat_cache_v1");

pub const RETIRED_BRANCH_HEALTH_CACHE_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("branch_health_cache_v1");

pub const BRANCH_CLASSIFICATION_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("branch_classification_cache_v1");

pub const ISSUE_CACHE_TABLE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("issue_cache_v1");

pub const ISSUE_FENCE_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("issue_fence_v1");

pub const REGISTRY_RELEASE_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("registry_release_cache_v1");

pub const ACCOUNT_EMAIL_LOGINS_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_email_logins_cache_v1");

pub const OWNERSHIP_GAPS_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("ownership_gaps_cache_v1");

pub const CACHE_ENTRY_BYTES_TABLE: TableDefinition<&[u8], u64> =
    TableDefinition::new("cache_entry_bytes_v1");

pub const CACHE_TOTAL_BYTES_TABLE: TableDefinition<&[u8], u64> =
    TableDefinition::new("cache_total_bytes_v1");

pub const WORKTREE_VIEW_STATE_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("worktree_view_state");

pub const APP_SETTINGS_CURRENT_KEY: &str = "current";

pub const WORKSPACE_SESSION_CURRENT_SLOT: &str = "current";

const WORKTREE_VIEW_STATE_KEY_OPERATION: &str = "worktree_view_state_key";
const REPOSITORY_CONFIGURATION_KEY_OPERATION: &str = "repository_configuration_identity";
const DIRECTORY_IDENTITY_REQUIRES_DIRECTORY: &str =
    "store identity must refer to an existing directory";

pub(crate) fn remote_endpoint_key(path: &Path) -> Result<Option<String>, shared_errors::Error> {
    match path.to_str() {
        Some(text) if is_remote_endpoint(text) => {
            repository_endpoint_uri(&parse_repository_endpoint(text)?).map(Some)
        }
        _ => Ok(None),
    }
}

pub(crate) fn view_state_path(
    worktree_path: &Path,
) -> Result<std::path::PathBuf, shared_errors::Error> {
    match remote_endpoint_key(worktree_path)? {
        Some(key) => Ok(std::path::PathBuf::from(key)),
        None => std::fs::canonicalize(worktree_path).map_err(|error| shared_errors::Error::Store {
            operation: WORKTREE_VIEW_STATE_KEY_OPERATION,
            table: WORKTREE_VIEW_STATE_TABLE.name().to_string(),
            detail: format!("{}: {error}", worktree_path.display()),
        }),
    }
}

pub fn worktree_view_state_key(worktree_path: &Path) -> Result<String, shared_errors::Error> {
    if let Some(key) = remote_endpoint_key(worktree_path)? {
        return Ok(key);
    }
    directory_identity(
        worktree_path,
        WORKTREE_VIEW_STATE_KEY_OPERATION,
        WORKTREE_VIEW_STATE_TABLE.name(),
    )
}

pub fn repository_configuration_identity(
    repository_path: &Path,
) -> Result<String, shared_errors::Error> {
    directory_identity(
        repository_path,
        REPOSITORY_CONFIGURATION_KEY_OPERATION,
        crate::engine::REPOSITORY_CONFIGURATION.name(),
    )
}

fn directory_identity(
    directory: &Path,
    operation: &'static str,
    table: &str,
) -> Result<String, shared_errors::Error> {
    let canonical =
        std::fs::canonicalize(directory).map_err(|error| shared_errors::Error::Store {
            operation,
            table: table.to_string(),
            detail: format!("{}: {error}", directory.display()),
        })?;
    if !canonical.is_dir() {
        return Err(shared_errors::Error::Validation {
            reason: DIRECTORY_IDENTITY_REQUIRES_DIRECTORY.to_string(),
        });
    }
    canonical.to_str().ok_or_else(|| shared_errors::Error::Validation {
        reason: format!("path {} is not valid UTF-8", canonical.display()),
    })?;
    RepositoryIdentity::from_directory(&canonical)
        .map(|identity| identity.as_str().to_string())
        .map_err(|error| directory_identity_error(error, operation, table))
}

fn directory_identity_error(
    error: RepositoryIdentityError,
    operation: &'static str,
    table: &str,
) -> shared_errors::Error {
    match error {
        RepositoryIdentityError::Metadata { detail, .. } => {
            shared_errors::Error::Store { operation, table: table.to_string(), detail }
        }
        RepositoryIdentityError::NotUtf8 { path } => shared_errors::Error::Validation {
            reason: format!("path {} is not valid UTF-8", path.display()),
        },
        RepositoryIdentityError::MalformedRecorded => shared_errors::Error::Store {
            operation,
            table: table.to_string(),
            detail: MALFORMED_RECORDED_IDENTITY.to_string(),
        },
    }
}

const MALFORMED_RECORDED_IDENTITY: &str = "recorded repository identity is malformed";

const COMMIT_GRAPH_CACHE_KEY_VERSION: u8 = 2;
const COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR: u8 = 0;

pub fn commit_graph_cache_key(repo_id: &str, seed_tips: &[(&str, &str)]) -> Vec<u8> {
    let mut ordered_seed_tips = seed_tips.to_vec();
    ordered_seed_tips.sort_unstable();

    let mut hasher = Sha256::new();
    for (name, target_oid) in ordered_seed_tips {
        hasher.update(name.as_bytes());
        hasher.update([COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR]);
        hasher.update(target_oid.as_bytes());
        hasher.update([COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR]);
    }
    let digest = hasher.finalize();

    let mut key = Vec::with_capacity(2 + repo_id.len() + digest.len());
    key.push(COMMIT_GRAPH_CACHE_KEY_VERSION);
    key.extend_from_slice(repo_id.as_bytes());
    key.push(COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR);
    key.extend_from_slice(digest.as_slice());
    key
}

const CACHE_KEY_DIGEST_BYTES: usize = 32;
const CACHE_KEY_FRAMING_BYTES: usize = 2;
const CACHE_KEY_VALIDATION_OPERATION: &str = "cache_key_validation";
const INVALID_CACHE_KEY_DETAIL: &str = "invalid versioned repository cache key";

pub(crate) fn cache_repository_prefix(key: &[u8]) -> Result<&[u8], shared_errors::Error> {
    let invalid_key = || shared_errors::Error::Store {
        operation: CACHE_KEY_VALIDATION_OPERATION,
        table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
        detail: INVALID_CACHE_KEY_DETAIL.to_string(),
    };
    if key.len() < CACHE_KEY_DIGEST_BYTES + CACHE_KEY_FRAMING_BYTES {
        return Err(invalid_key());
    }
    let separator = key.len() - CACHE_KEY_DIGEST_BYTES - 1;
    if key[0] != COMMIT_GRAPH_CACHE_KEY_VERSION
        || key[separator] != COMMIT_GRAPH_CACHE_KEY_FIELD_SEPARATOR
    {
        return Err(invalid_key());
    }
    Ok(&key[..separator])
}

pub const COMMIT_INDEX_ROWS: TableDefinition<(&[u8], u64), &[u8]> =
    TableDefinition::new("commit_index_v3");
pub const COMMIT_INDEX_ROW_ORIGIN: TableDefinition<&[u8], u64> =
    TableDefinition::new("commit_index_row_origin_v1");
pub const COMMIT_INDEX_ROW_ORDER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_index_row_order_v1");
pub const COMMIT_INDEX_NODES: TableDefinition<(&[u8], &str), &[u8]> =
    TableDefinition::new("commit_index_nodes_v1");
pub const COMMIT_INDEX_TIPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_index_tips_v1");
pub const COMMIT_INDEX_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_repo_index_meta_v3");
pub const COMMIT_INDEX_BYTES: TableDefinition<&[u8], u64> =
    TableDefinition::new("commit_index_bytes_v3");

pub const COMMIT_INDEX_POSITIONS: TableDefinition<(&[u8], &str), u64> =
    TableDefinition::new("commit_index_positions_v3");

pub const COMMIT_INDEX_LAYOUT: TableDefinition<(&[u8], u64), &[u8]> =
    TableDefinition::new("commit_index_layout_v2");
pub const COMMIT_INDEX_PIN_LAYOUT: TableDefinition<(&[u8], &[u8]), &[u8]> =
    TableDefinition::new("commit_index_pin_layout_v2");
pub const COMMIT_INDEX_PIN_COVERAGE: TableDefinition<(&[u8], &[u8]), u64> =
    TableDefinition::new("commit_index_pin_coverage_v2");

pub const CODE_SYMBOLS_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("code_symbols_v1");
pub const CODE_POSTINGS_CACHE_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("code_postings_v1");
pub const CODE_INDEX_RECENCY_TABLE: TableDefinition<u64, &[u8]> =
    TableDefinition::new("code_index_recency_v1");

pub const REPOSITORY_ACTIVITY_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("repository_activity_meta_v1");
pub const REPOSITORY_ACTIVITY_LINE_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("repository_activity_line_meta_v1");
pub const REPOSITORY_ACTIVITY_LINE_STATS: TableDefinition<(&[u8], &str), &[u8]> =
    TableDefinition::new("repository_activity_line_stats_v1");
pub const REPOSITORY_ACTIVITY_DAYS: TableDefinition<(&[u8], u64), &[u8]> =
    TableDefinition::new("repository_activity_days_v1");
pub const REPOSITORY_ACTIVITY_COMMITS: TableDefinition<(&[u8], &[u8]), &[u8]> =
    TableDefinition::new("repository_activity_commits_v1");
pub const REPOSITORY_ACTIVITY_RANK: TableDefinition<(&[u8], &[u8]), &[u8]> =
    TableDefinition::new("repository_activity_rank_v1");
