use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use git2::{ObjectType, Repository};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::Value;
use shared_errors::{Error, StackRejection};
use shared_types::{ForeignStackTool, StackUnimportableItem, StackUnimportableReason};

use crate::repository::git_err;
use crate::validation::{is_canonical_oid_hex, local_branch_name_is_valid};

use super::source::{
    bounded_row_count, bounded_text, database_sidecar_busy, entry_present, open_database_copy,
    read_bounded, sqlite_err, table_columns, table_present,
};
use super::{
    schema_unsupported, tool_busy, ForeignBranch, ForeignFork, ForeignRead, ForeignStack,
    ForeignStackDetection, FOREIGN_STACK_DATABASE_MAX_BYTES, FOREIGN_STACK_JSON_MAX_BYTES,
    FOREIGN_STACK_MAX_BRANCHES, FOREIGN_STACK_MAX_PULL_REQUESTS,
    FOREIGN_STACK_PULL_REQUEST_INFO_MAX_BYTES,
};

pub(crate) const TOOL_LABEL: &str = "Graphite";

const TOOL: ForeignStackTool = ForeignStackTool::Graphite;
const METADATA_FILE: &str = ".graphite_metadata.db";
const REPO_CONFIG_FILE: &str = ".graphite_repo_config";
const PULL_REQUEST_INFO_FILE: &str = ".graphite_pr_info";
const FORMAT: &str = "graphite-sqlite";
const REF_FORMAT: &str = "graphite-branch-metadata-json";
const REF_PREFIX: &str = "refs/branch-metadata/";
const REF_VERSION: &str = "unversioned";
const OPERATION: &str = "stack_interop";
const INVALID_REF_REASON: &str = "Graphite branch metadata reference is invalid";
const MALFORMED_REF_REASON: &str = "Graphite branch metadata blob is malformed";
const OVERSIZED_REF_REASON: &str = "Graphite branch metadata blob exceeds its size bound";
const DUPLICATE_REF_REASON: &str = "Graphite branch metadata lists the same branch twice";
const MIGRATION_TABLE: &str = "kysely_migration";
const MIGRATION_LOCK_TABLE: &str = "kysely_migration_lock";
const BRANCH_METADATA_TABLE: &str = "branch_metadata";
const SUPPORTED_MIGRATIONS: [&str; 3] = [
    "20260211_initial_schema",
    "20260212_add_validation_columns",
    "20260220_add_parent_head_revision",
];
const BRANCH_METADATA_COLUMNS: [&str; 9] = [
    "branch_name",
    "branch_revision",
    "children",
    "last_submitted_version",
    "parent_branch_name",
    "parent_branch_revision",
    "parent_head_revision",
    "state",
    "validation_result",
];
const FROZEN_STATE: &str = "frozen";
const NONE_STATE: &str = "none";
const TRUNK_VALIDATION_RESULT: &str = "TRUNK";
const VALID_VALIDATION_RESULT: &str = "VALID";
const STATE_FOUND: &str = "branch_metadata.state";
const VALIDATION_RESULT_FOUND: &str = "branch_metadata.validation_result";
const SUBMITTED_VERSION_FOUND: &str = "branch_metadata.last_submitted_version";
const PULL_REQUEST_INFO_FOUND: &str = ".graphite_pr_info";
const MIGRATION_ROW_LIMIT: usize = 64;
const MISSING_MIGRATION_FOUND: &str = "none";
const MIGRATIONS_QUERY: &str = "SELECT name FROM kysely_migration ORDER BY name LIMIT ?1";
const MIGRATION_LOCKED_QUERY: &str =
    "SELECT COUNT(*) FROM kysely_migration_lock WHERE is_locked <> 0";
const BRANCHES_QUERY: &str = "SELECT branch_name, parent_branch_name, parent_branch_revision, \
     children, state, validation_result, last_submitted_version FROM branch_metadata \
     ORDER BY branch_name LIMIT ?1";
const CONFIG_MISSING_REASON: &str = "Graphite repository config is missing";
const MALFORMED_CONFIG_REASON: &str = "Graphite repository config is malformed";
const MALFORMED_CHILDREN_REASON: &str = "Graphite branch children list is malformed";
const MALFORMED_SUBMITTED_VERSION_REASON: &str = "Graphite last submitted version is malformed";
const MALFORMED_PULL_REQUEST_INFO_REASON: &str = "Graphite pull request info is malformed";
const PULL_REQUEST_NUMBER_REASON: &str = "Graphite pull request info records a non-positive number";
const CHILDREN_MISMATCH_REASON: &str =
    "Graphite branch children disagree with the recorded parent branches";
const TRUNK_WITH_PARENT_REASON: &str = "Graphite trunk branch records a parent branch";
const TRUNK_MARK_REASON: &str =
    "Graphite marks a branch as trunk that the repository config does not";
const TOO_MANY_MIGRATIONS_REASON: &str = "Graphite metadata lists more migrations than expected";
const TOO_MANY_BRANCHES_REASON: &str =
    "Graphite metadata lists more branches than the import bound";
const INVALID_BRANCH_NAME_REASON: &str = "Graphite metadata contains an invalid local branch name";
const TOO_MANY_PULL_REQUESTS_REASON: &str =
    "Graphite pull request info lists more pull requests than the import bound";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepoConfig {
    trunk: String,
    trunks: Option<Vec<TrunkEntry>>,
    #[serde(rename = "lastFetchedPRInfoMs")]
    _last_fetched_pr_info_ms: Option<u64>,
    #[serde(rename = "lastFetchedFeatureFlagsInMs")]
    _last_fetched_feature_flags_in_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrunkEntry {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmittedVersion {
    #[serde(rename = "headSha")]
    head_sha: String,
    #[serde(rename = "baseSha")]
    base_sha: String,
    #[serde(rename = "baseName")]
    base_name: String,
    #[serde(rename = "versionNumber")]
    _version_number: Option<u64>,
    #[serde(rename = "createdAt")]
    _created_at: Option<String>,
    #[serde(rename = "isGraphiteGenerated")]
    _is_graphite_generated: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefBranchMetadata {
    #[serde(rename = "parentBranchName")]
    parent: Option<String>,
    #[serde(rename = "parentBranchRevision")]
    fork: Option<String>,
    children: Option<Vec<String>>,
    #[serde(rename = "branchRevision")]
    branch_revision: Option<String>,
    #[serde(rename = "lastSubmittedVersion")]
    submitted_version: Option<SubmittedVersion>,
    state: Option<String>,
    #[serde(rename = "validationResult")]
    validation_result: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PullRequestInfoFile {
    #[serde(rename = "prInfos")]
    pr_infos: Vec<PullRequestInfo>,
    #[serde(rename = "mergeabilityStatuses")]
    _mergeability_statuses: Option<Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PullRequestInfo {
    #[serde(rename = "prNumber")]
    pr_number: u64,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
    #[serde(rename = "title")]
    _title: Option<String>,
    #[serde(rename = "body")]
    _body: Option<String>,
    #[serde(rename = "state")]
    _state: Option<String>,
    #[serde(rename = "reviewDecision")]
    _review_decision: Option<String>,
    #[serde(rename = "isDraft")]
    _is_draft: Option<bool>,
    #[serde(rename = "baseRefName")]
    _base_ref_name: Option<String>,
    #[serde(rename = "cliTrunk")]
    _cli_trunk: Option<String>,
    #[serde(rename = "isBaseRefGraphiteBase")]
    _is_base_ref_graphite_base: Option<bool>,
    #[serde(rename = "authorGithubHandle")]
    _author_github_handle: Option<String>,
    #[serde(rename = "url")]
    _url: Option<String>,
    #[serde(rename = "versions")]
    _versions: Option<Vec<PullRequestVersion>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PullRequestVersion {
    #[serde(rename = "baseName")]
    _base_name: String,
    #[serde(rename = "baseSha")]
    _base_sha: String,
    #[serde(rename = "headSha")]
    _head_sha: String,
    #[serde(rename = "createdAt")]
    _created_at: String,
    #[serde(rename = "isGraphiteGenerated")]
    _is_graphite_generated: Option<bool>,
    #[serde(rename = "authorGithubHandle")]
    _author_github_handle: Option<String>,
}

struct BranchRow {
    parent: Option<String>,
    fork: Option<String>,
    children: Vec<String>,
    frozen: bool,
    trunk_marked: bool,
}

type BranchRowColumns = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(crate) fn read(git: &Repository) -> Result<Option<ForeignRead>, Error> {
    if let Some(read) = read_refs(git)? {
        return Ok(Some(read));
    }
    read_database(git.commondir())
}

fn read_refs(git: &Repository) -> Result<Option<ForeignRead>, Error> {
    let refs = git.references().map_err(|err| git_err(OPERATION, err))?;
    let odb = git.odb().map_err(|err| git_err(OPERATION, err))?;
    let mut rows = BTreeMap::new();
    let mut ref_count = 0_usize;
    for reference in refs {
        let reference = reference.map_err(|err| git_err(OPERATION, err))?;
        if !reference.name_bytes().starts_with(REF_PREFIX.as_bytes()) {
            continue;
        }
        let full_name = reference.name().map_err(|err| git_err(OPERATION, err))?;
        let Some(name) = full_name.strip_prefix(REF_PREFIX) else {
            continue;
        };
        ref_count += 1;
        bounded_row_count(ref_count, FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
        let name = checked_branch_name(name)?;
        let target = reference.resolve().map_err(|err| git_err(OPERATION, err))?;
        let oid = target
            .target()
            .ok_or_else(|| Error::Validation { reason: INVALID_REF_REASON.to_string() })?;
        let (object_size, object_type) =
            odb.read_header(oid).map_err(|err| git_err(OPERATION, err))?;
        let size = u64::try_from(object_size)
            .map_err(|_| Error::Validation { reason: OVERSIZED_REF_REASON.to_string() })?;
        if size > FOREIGN_STACK_JSON_MAX_BYTES {
            return Err(Error::Validation { reason: OVERSIZED_REF_REASON.to_string() });
        }
        if object_type != ObjectType::Blob {
            return Err(Error::Validation { reason: INVALID_REF_REASON.to_string() });
        }
        let blob = git.find_blob(oid).map_err(|err| git_err(OPERATION, err))?;
        let metadata: RefBranchMetadata =
            serde_json::from_slice(blob.content()).map_err(|err| Error::Validation {
                reason: format!("{MALFORMED_REF_REASON}: {err}"),
            })?;
        if let Some(revision) = &metadata.branch_revision {
            if !is_canonical_oid_hex(revision) {
                return Err(Error::Validation { reason: MALFORMED_REF_REASON.to_string() });
            }
        }
        if let Some(version) = metadata.submitted_version {
            validate_submitted_version(&version)?;
        }
        let children = match metadata.children {
            Some(children) => {
                bounded_row_count(
                    children.len(),
                    FOREIGN_STACK_MAX_BRANCHES,
                    TOO_MANY_BRANCHES_REASON,
                )?;
                children
                    .into_iter()
                    .map(|child| checked_branch_name(&child))
                    .collect::<Result<Vec<_>, _>>()
            }
            None => Ok(Vec::new()),
        }?;
        if metadata.fork.as_ref().is_some_and(|fork| !is_canonical_oid_hex(fork)) {
            return Err(Error::Validation { reason: MALFORMED_REF_REASON.to_string() });
        }
        let row = BranchRow {
            parent: metadata.parent.map(|parent| checked_branch_name(&parent)).transpose()?,
            fork: metadata.fork.map(bounded_text).transpose()?,
            children,
            frozen: frozen_state(metadata.state)?,
            trunk_marked: trunk_marked(metadata.validation_result)?,
        };
        if rows.insert(name, row).is_some() {
            return Err(Error::Validation { reason: DUPLICATE_REF_REASON.to_string() });
        }
        bounded_row_count(rows.len(), FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let config = repo_config(git.commondir())?;
    let trunks = trunk_names(config)?;
    validate_ref_children(&rows, &trunks)?;
    validate_ref_graph(&rows, &trunks)?;
    let numbers_by_branch = pull_request_numbers(git.commondir())?;
    let (stacks, skipped) = rooted_stacks(&rows, &trunks, &numbers_by_branch);
    Ok(Some(ForeignRead {
        detection: ForeignStackDetection {
            tool: TOOL,
            location: REF_PREFIX.to_string(),
            format: REF_FORMAT.to_string(),
            version: REF_VERSION.to_string(),
        },
        stacks,
        skipped,
    }))
}

fn read_database(common_dir: &Path) -> Result<Option<ForeignRead>, Error> {
    let database_path = common_dir.join(METADATA_FILE);
    if !entry_present(&database_path)? {
        return Ok(None);
    }
    ensure_idle(&database_path)?;
    let database_bytes = read_bounded(&database_path, FOREIGN_STACK_DATABASE_MAX_BYTES)?;
    ensure_idle(&database_path)?;
    let copy = open_database_copy(database_bytes)?;
    let version = detected_version(&copy.connection)?;
    if migration_locked(&copy.connection)? {
        return Err(tool_busy(TOOL));
    }
    let config = repo_config(common_dir)?;
    let rows = branch_rows(&copy.connection)?;
    let trunks = trunk_names(config)?;
    validate_children(&rows, &trunks)?;
    let numbers_by_branch = pull_request_numbers(common_dir)?;
    let (stacks, skipped) = rooted_stacks(&rows, &trunks, &numbers_by_branch);
    Ok(Some(ForeignRead {
        detection: ForeignStackDetection {
            tool: TOOL,
            location: METADATA_FILE.to_string(),
            format: FORMAT.to_string(),
            version,
        },
        stacks,
        skipped,
    }))
}

fn ensure_idle(database_path: &Path) -> Result<(), Error> {
    if database_sidecar_busy(database_path)? {
        return Err(tool_busy(TOOL));
    }
    Ok(())
}

fn repo_config(common_dir: &Path) -> Result<RepoConfig, Error> {
    let path = common_dir.join(REPO_CONFIG_FILE);
    if !entry_present(&path)? {
        return Err(Error::Validation { reason: CONFIG_MISSING_REASON.to_string() });
    }
    let bytes = read_bounded(&path, FOREIGN_STACK_JSON_MAX_BYTES)?;
    serde_json::from_slice(&bytes)
        .map_err(|err| Error::Validation { reason: format!("{MALFORMED_CONFIG_REASON}: {err}") })
}

fn detected_version(connection: &Connection) -> Result<String, Error> {
    if !table_present(connection, MIGRATION_TABLE)? {
        return Err(schema_unsupported(TOOL, MISSING_MIGRATION_FOUND));
    }
    let limit = i64::try_from(MIGRATION_ROW_LIMIT.saturating_add(1))
        .map_err(|_| Error::Validation { reason: TOO_MANY_MIGRATIONS_REASON.to_string() })?;
    let mut statement = connection.prepare(MIGRATIONS_QUERY).map_err(sqlite_err)?;
    let rows = statement.query_map([limit], |row| row.get::<_, String>(0)).map_err(sqlite_err)?;
    let mut migrations = Vec::new();
    for row in rows {
        migrations.push(bounded_text(row.map_err(sqlite_err)?)?);
    }
    bounded_row_count(migrations.len(), MIGRATION_ROW_LIMIT, TOO_MANY_MIGRATIONS_REASON)?;
    let Some(last_migration) = migrations.last().cloned() else {
        return Err(schema_unsupported(TOOL, MISSING_MIGRATION_FOUND));
    };
    if migrations != SUPPORTED_MIGRATIONS {
        return Err(schema_unsupported(TOOL, last_migration));
    }
    if !table_present(connection, BRANCH_METADATA_TABLE)? {
        return Err(schema_unsupported(TOOL, last_migration));
    }
    let mut columns = table_columns(connection, BRANCH_METADATA_TABLE)?;
    columns.sort();
    if columns != BRANCH_METADATA_COLUMNS {
        return Err(schema_unsupported(TOOL, last_migration));
    }
    Ok(last_migration)
}

fn migration_locked(connection: &Connection) -> Result<bool, Error> {
    if !table_present(connection, MIGRATION_LOCK_TABLE)? {
        return Ok(false);
    }
    let locked: i64 =
        connection.query_row(MIGRATION_LOCKED_QUERY, [], |row| row.get(0)).map_err(sqlite_err)?;
    Ok(locked > 0)
}

fn branch_rows(connection: &Connection) -> Result<BTreeMap<String, BranchRow>, Error> {
    let limit = i64::try_from(FOREIGN_STACK_MAX_BRANCHES.saturating_add(1))
        .map_err(|_| Error::Validation { reason: TOO_MANY_BRANCHES_REASON.to_string() })?;
    let mut statement = connection.prepare(BRANCHES_QUERY).map_err(sqlite_err)?;
    let rows = statement
        .query_map([limit], |row| -> rusqlite::Result<BranchRowColumns> {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .map_err(sqlite_err)?;
    let mut branches = BTreeMap::new();
    for row in rows {
        let (name, parent, fork, children, state, validation_result, submitted_version) =
            row.map_err(sqlite_err)?;
        checked_submitted_version(submitted_version)?;
        branches.insert(
            bounded_text(name)?,
            BranchRow {
                parent: parent.map(bounded_text).transpose()?,
                fork: fork.map(bounded_text).transpose()?,
                children: match children {
                    Some(list) => parsed_children(&list)?,
                    None => Vec::new(),
                },
                frozen: frozen_state(state)?,
                trunk_marked: trunk_marked(validation_result)?,
            },
        );
        bounded_row_count(branches.len(), FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
    }
    Ok(branches)
}

fn frozen_state(state: Option<String>) -> Result<bool, Error> {
    match state.as_deref() {
        None | Some(NONE_STATE) => Ok(false),
        Some(FROZEN_STATE) => Ok(true),
        Some(_) => Err(schema_unsupported(TOOL, STATE_FOUND)),
    }
}

fn trunk_marked(validation_result: Option<String>) -> Result<bool, Error> {
    match validation_result.as_deref() {
        None | Some(VALID_VALIDATION_RESULT) => Ok(false),
        Some(TRUNK_VALIDATION_RESULT) => Ok(true),
        Some(_) => Err(schema_unsupported(TOOL, VALIDATION_RESULT_FOUND)),
    }
}

fn checked_submitted_version(submitted_version: Option<String>) -> Result<(), Error> {
    let Some(text) = submitted_version else {
        return Ok(());
    };
    let document: Value = serde_json::from_str(&text).map_err(|err| Error::Validation {
        reason: format!("{MALFORMED_SUBMITTED_VERSION_REASON}: {err}"),
    })?;
    let version: SubmittedVersion = serde_json::from_value(document)
        .map_err(|_| schema_unsupported(TOOL, SUBMITTED_VERSION_FOUND))?;
    validate_submitted_version(&version)
}

fn validate_submitted_version(version: &SubmittedVersion) -> Result<(), Error> {
    if !is_canonical_oid_hex(&version.head_sha) || !is_canonical_oid_hex(&version.base_sha) {
        return Err(Error::Validation { reason: MALFORMED_SUBMITTED_VERSION_REASON.to_string() });
    }
    bounded_text(version.base_name.clone())?;
    Ok(())
}

fn validate_ref_children(
    rows: &BTreeMap<String, BranchRow>,
    trunks: &BTreeSet<String>,
) -> Result<(), Error> {
    for (name, row) in rows {
        if trunks.contains(name) && row.parent.is_some() {
            return Err(Error::Validation { reason: TRUNK_WITH_PARENT_REASON.to_string() });
        }
        if row.trunk_marked && !trunks.contains(name) {
            return Err(Error::Validation { reason: TRUNK_MARK_REASON.to_string() });
        }
        for child in &row.children {
            if rows.get(child).is_none_or(|item| item.parent.as_deref() != Some(name)) {
                return Err(Error::Validation { reason: CHILDREN_MISMATCH_REASON.to_string() });
            }
        }
    }
    Ok(())
}

fn checked_branch_name(name: &str) -> Result<String, Error> {
    let name = bounded_text(name.to_string())?;
    if !local_branch_name_is_valid(&name).map_err(|err| git_err(OPERATION, err))? {
        return Err(Error::Validation { reason: INVALID_BRANCH_NAME_REASON.to_string() });
    }
    Ok(name)
}

fn validate_ref_graph(
    rows: &BTreeMap<String, BranchRow>,
    trunks: &BTreeSet<String>,
) -> Result<(), Error> {
    let mut rooted = BTreeSet::new();
    for name in rows.keys() {
        let mut chain = Vec::new();
        let mut positions = BTreeMap::new();
        let mut current = name.as_str();
        loop {
            if trunks.contains(current) || rooted.contains(current) {
                rooted.extend(chain);
                break;
            }
            if let Some(position) = positions.insert(current, chain.len()) {
                return Err(Error::Stack {
                    reason: StackRejection::CycleDetected {
                        cycle: chain[position..]
                            .iter()
                            .map(|branch: &&str| (*branch).to_string())
                            .collect(),
                    },
                });
            }
            chain.push(current);
            let row = rows.get(current).ok_or_else(|| Error::Stack {
                reason: StackRejection::DanglingParent {
                    branch_name: name.clone(),
                    parent_branch: current.to_string(),
                },
            })?;
            current = row.parent.as_deref().ok_or_else(|| Error::Stack {
                reason: StackRejection::ParentlessNode { branch_name: current.to_string() },
            })?;
        }
    }
    Ok(())
}

fn pull_request_numbers(common_dir: &Path) -> Result<BTreeMap<String, Vec<u64>>, Error> {
    let path = common_dir.join(PULL_REQUEST_INFO_FILE);
    let mut numbers_by_branch: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    if !entry_present(&path)? {
        return Ok(numbers_by_branch);
    }
    let bytes = read_bounded(&path, FOREIGN_STACK_PULL_REQUEST_INFO_MAX_BYTES)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|err| Error::Validation {
        reason: format!("{MALFORMED_PULL_REQUEST_INFO_REASON}: {err}"),
    })?;
    let info: PullRequestInfoFile = serde_json::from_value(document)
        .map_err(|_| schema_unsupported(TOOL, PULL_REQUEST_INFO_FOUND))?;
    bounded_row_count(
        info.pr_infos.len(),
        FOREIGN_STACK_MAX_PULL_REQUESTS,
        TOO_MANY_PULL_REQUESTS_REASON,
    )?;
    for pull_request in info.pr_infos {
        if pull_request.pr_number == 0 {
            return Err(Error::Validation { reason: PULL_REQUEST_NUMBER_REASON.to_string() });
        }
        let numbers =
            numbers_by_branch.entry(bounded_text(pull_request.head_ref_name)?).or_default();
        if !numbers.contains(&pull_request.pr_number) {
            numbers.push(pull_request.pr_number);
        }
    }
    Ok(numbers_by_branch)
}

fn parsed_children(list: &str) -> Result<Vec<String>, Error> {
    let children: Vec<String> = serde_json::from_str(list).map_err(|err| Error::Validation {
        reason: format!("{MALFORMED_CHILDREN_REASON}: {err}"),
    })?;
    bounded_row_count(children.len(), FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
    children.into_iter().map(bounded_text).collect()
}

fn trunk_names(config: RepoConfig) -> Result<BTreeSet<String>, Error> {
    let mut trunks = BTreeSet::from([bounded_text(config.trunk)?]);
    for entry in config.trunks.into_iter().flatten() {
        trunks.insert(bounded_text(entry.name)?);
    }
    Ok(trunks)
}

fn validate_children(
    rows: &BTreeMap<String, BranchRow>,
    trunks: &BTreeSet<String>,
) -> Result<(), Error> {
    for (name, row) in rows {
        if trunks.contains(name) && row.parent.is_some() {
            return Err(Error::Validation { reason: TRUNK_WITH_PARENT_REASON.to_string() });
        }
        if row.trunk_marked && !trunks.contains(name) {
            return Err(Error::Validation { reason: TRUNK_MARK_REASON.to_string() });
        }
        if let Some(parent_row) = row.parent.as_ref().and_then(|parent| rows.get(parent)) {
            if !parent_row.children.contains(name) {
                return Err(Error::Validation { reason: CHILDREN_MISMATCH_REASON.to_string() });
            }
        }
        for child in &row.children {
            let consistent = rows
                .get(child)
                .is_some_and(|child_row| child_row.parent.as_deref() == Some(name.as_str()));
            if !consistent {
                return Err(Error::Validation { reason: CHILDREN_MISMATCH_REASON.to_string() });
            }
        }
    }
    Ok(())
}

fn rooted_stacks(
    rows: &BTreeMap<String, BranchRow>,
    trunks: &BTreeSet<String>,
    numbers_by_branch: &BTreeMap<String, Vec<u64>>,
) -> (Vec<ForeignStack>, Vec<StackUnimportableItem>) {
    let mut children_by_parent: BTreeMap<&str, Vec<(&str, &BranchRow)>> = BTreeMap::new();
    for (name, row) in rows {
        if let Some(parent) = row.parent.as_deref() {
            children_by_parent.entry(parent).or_default().push((name.as_str(), row));
        }
    }
    for (parent, children) in &mut children_by_parent {
        if let Some(parent_row) = rows.get(*parent) {
            children.sort_by_key(|(name, _)| {
                match parent_row.children.iter().position(|child| child.as_str() == *name) {
                    Some(position) => position,
                    None => usize::MAX,
                }
            });
        }
    }
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut stacks = Vec::new();
    for trunk in trunks {
        let roots = children_by_parent.get(trunk.as_str()).into_iter().flatten();
        for (root_name, root_row) in roots {
            let mut branches = Vec::new();
            let mut pending = vec![(*root_name, *root_row, trunk.as_str())];
            while let Some((name, row, parent)) = pending.pop() {
                if trunks.contains(name) || !visited.insert(name) {
                    continue;
                }
                branches.push(foreign_branch(name, row, parent, numbers_by_branch));
                if let Some(children) = children_by_parent.get(name) {
                    pending.extend(
                        children
                            .iter()
                            .rev()
                            .map(|(child_name, child_row)| (*child_name, *child_row, name)),
                    );
                }
            }
            stacks.push(ForeignStack { trunk: trunk.clone(), trunk_fallback_ref: None, branches });
        }
    }
    let skipped = rows
        .iter()
        .filter(|(name, _)| !trunks.contains(*name) && !visited.contains(name.as_str()))
        .map(|(name, row)| StackUnimportableItem {
            branch_name: name.clone(),
            parent_branch: row.parent.clone(),
            reason: unreached_reason(row, rows, trunks),
        })
        .collect();
    (stacks, skipped)
}

fn foreign_branch(
    name: &str,
    row: &BranchRow,
    parent: &str,
    numbers_by_branch: &BTreeMap<String, Vec<u64>>,
) -> ForeignBranch {
    ForeignBranch {
        name: name.to_string(),
        parent: parent.to_string(),
        fork: match &row.fork {
            Some(fork) => ForeignFork::Recorded(fork.clone()),
            None => ForeignFork::Missing,
        },
        change_request_numbers: numbers_by_branch
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .collect(),
        frozen: row.frozen,
    }
}

fn unreached_reason(
    row: &BranchRow,
    rows: &BTreeMap<String, BranchRow>,
    trunks: &BTreeSet<String>,
) -> StackUnimportableReason {
    match row.parent.as_deref() {
        Some(parent) if !trunks.contains(parent) && !rows.contains_key(parent) => {
            StackUnimportableReason::ParentMissing
        }
        _ => StackUnimportableReason::ShapeUnsupported,
    }
}
