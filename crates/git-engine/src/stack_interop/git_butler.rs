use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use diesel::prelude::*;
use git2::{ErrorCode, Repository};
use rusqlite::Connection;
use shared_errors::Error;
use shared_types::{ForeignStackTool, StackUnimportableItem, StackUnimportableReason};

use super::source::{
    TableColumn, bounded_row_count, bounded_text, database_sidecar_busy, diesel_err, entry_present,
    open_database_copy, read_bounded_beneath, sqlite_err, table_present, table_shape,
};
use super::{
    FOREIGN_STACK_DATABASE_MAX_BYTES, FOREIGN_STACK_MAX_BRANCHES, FOREIGN_STACK_MAX_STACKS,
    ForeignBranch, ForeignFork, ForeignRead, ForeignStack, ForeignStackDetection,
    schema_unsupported, tool_busy,
};
use crate::ref_prefixes::REMOTE_BRANCH_REF_PREFIX;
use crate::repository::git_err;
use crate::validation::nearest_existing_ancestor;

pub(crate) const TOOL_LABEL: &str = "GitButler";

const TOOL: ForeignStackTool = ForeignStackTool::GitButler;
const OPERATION: &str = "stack_interop";
const STORAGE_DIR: &str = "gitbutler";
const DATABASE_FILE: &str = "but.sqlite";
const LOCATION: &str = "gitbutler/but.sqlite";
const FORMAT: &str = "but-sqlite";
const STORAGE_PATH_KEYS: [&str; 3] =
    ["gitbutler.storagePath", "gitbutler.nightly.storagePath", "gitbutler.dev.storagePath"];
const SUPPORTED_USER_VERSION: i64 = 0;
const USER_VERSION_FOUND_PREFIX: &str = "user_version";
const MIGRATIONS_TABLE: &str = "__diesel_schema_migrations";
const REQUIRED_MIGRATION: &str = "20260219130000";
const MISSING_MIGRATION_FOUND: &str = "without migration 20260219130000";
const COLUMNS_FOUND_SUFFIX: &str = "columns";
const STATE_TABLE: &str = "vb_state";
const STACKS_TABLE: &str = "vb_stacks";
const HEADS_TABLE: &str = "vb_stack_heads";
const INTEGER_TYPE: &str = "INTEGER";
const TEXT_TYPE: &str = "TEXT";
const NOT_ARCHIVED: i64 = 0;
const ARCHIVED: i64 = 1;
const STATE_SHAPE: [ColumnShape; 10] = [
    ColumnShape("id", INTEGER_TYPE, false, 1),
    ColumnShape("initialized", INTEGER_TYPE, true, 0),
    ColumnShape("default_target_remote_name", TEXT_TYPE, false, 0),
    ColumnShape("default_target_branch_name", TEXT_TYPE, false, 0),
    ColumnShape("default_target_remote_url", TEXT_TYPE, false, 0),
    ColumnShape("default_target_sha", TEXT_TYPE, false, 0),
    ColumnShape("default_target_push_remote_name", TEXT_TYPE, false, 0),
    ColumnShape("last_pushed_base_sha", TEXT_TYPE, false, 0),
    ColumnShape("toml_last_seen_mtime_ns", INTEGER_TYPE, false, 0),
    ColumnShape("toml_last_seen_sha256", TEXT_TYPE, false, 0),
];
const STACKS_SHAPE: [ColumnShape; 15] = [
    ColumnShape("id", TEXT_TYPE, true, 1),
    ColumnShape("source_refname", TEXT_TYPE, false, 0),
    ColumnShape("upstream_remote_name", TEXT_TYPE, false, 0),
    ColumnShape("upstream_branch_name", TEXT_TYPE, false, 0),
    ColumnShape("sort_order", INTEGER_TYPE, true, 0),
    ColumnShape("in_workspace", INTEGER_TYPE, true, 0),
    ColumnShape("legacy_name", TEXT_TYPE, true, 0),
    ColumnShape("legacy_notes", TEXT_TYPE, true, 0),
    ColumnShape("legacy_ownership", TEXT_TYPE, true, 0),
    ColumnShape("legacy_allow_rebasing", INTEGER_TYPE, true, 0),
    ColumnShape("legacy_post_commits", INTEGER_TYPE, true, 0),
    ColumnShape("legacy_tree_sha", TEXT_TYPE, true, 0),
    ColumnShape("legacy_head_sha", TEXT_TYPE, true, 0),
    ColumnShape("legacy_created_timestamp_ms", TEXT_TYPE, true, 0),
    ColumnShape("legacy_updated_timestamp_ms", TEXT_TYPE, true, 0),
];
const HEADS_SHAPE: [ColumnShape; 7] = [
    ColumnShape("stack_id", TEXT_TYPE, true, 1),
    ColumnShape("position", INTEGER_TYPE, true, 2),
    ColumnShape("name", TEXT_TYPE, true, 0),
    ColumnShape("head_sha", TEXT_TYPE, true, 0),
    ColumnShape("pr_number", INTEGER_TYPE, false, 0),
    ColumnShape("archived", INTEGER_TYPE, true, 0),
    ColumnShape("review_id", TEXT_TYPE, false, 0),
];
mod foreign_schema {
    diesel::table! {
        __diesel_schema_migrations (version) {
            version -> Text,
        }
    }

    diesel::table! {
        vb_state (id) {
            id -> BigInt,
            default_target_branch_name -> Nullable<Text>,
            default_target_remote_name -> Nullable<Text>,
        }
    }

    diesel::table! {
        vb_stacks (id) {
            id -> Text,
            sort_order -> BigInt,
            in_workspace -> BigInt,
        }
    }

    diesel::table! {
        vb_stack_heads (stack_id, position) {
            stack_id -> Text,
            position -> BigInt,
            name -> Text,
            pr_number -> Nullable<BigInt>,
            archived -> BigInt,
        }
    }
}

use foreign_schema::{__diesel_schema_migrations, vb_stack_heads, vb_stacks, vb_state};

// see NGG-1951
const USER_VERSION_QUERY: &str = "PRAGMA user_version";
const TARGET_MISSING_REASON: &str = "GitButler metadata records no single default target branch";
const REMOTE_REF_INVALID_REASON: &str = "GitButler default target remote reference is invalid";
const TARGET_REF_CONFIG_KEY: &str = "gitbutler.project.targetref";
const DUPLICATE_STACK_REASON: &str = "GitButler metadata lists the same stack more than once";
const UNKNOWN_STACK_REASON: &str = "GitButler branch head names a stack that does not exist";
const ARCHIVED_FLAG_REASON: &str = "GitButler branch head archived flag is neither 0 nor 1";
const IN_WORKSPACE_FLAG_REASON: &str = "GitButler stack in_workspace flag is neither 0 nor 1";
const PULL_REQUEST_NUMBER_REASON: &str = "GitButler branch head records a non-positive PR number";
const TOO_MANY_STACKS_REASON: &str = "GitButler metadata lists more stacks than the import bound";
const TOO_MANY_BRANCHES_REASON: &str =
    "GitButler metadata lists more branches than the import bound";
const NOT_IN_WORKSPACE: i64 = 0;
const IN_WORKSPACE: i64 = 1;
const INVALID_STORAGE_PATH_REASON: &str =
    "GitButler storagePath resolves outside repository metadata";

struct ColumnShape(&'static str, &'static str, bool, i64);

struct DefaultTarget {
    branch: String,
    fallback_ref: Option<String>,
}

struct StackHead {
    name: String,
    change_request_number: Option<u64>,
    archived: bool,
}

struct StackMeta {
    frozen: bool,
}

pub(crate) fn read(git: &Repository) -> Result<Option<ForeignRead>, Error> {
    let (root, relative, location) = database_location(git)?;
    let database_path = root.join(&relative);
    if !entry_present(&database_path)? {
        return Ok(None);
    }
    ensure_idle(&database_path)?;
    let bytes = read_bounded_beneath(&root, &relative, FOREIGN_STACK_DATABASE_MAX_BYTES)?;
    ensure_idle(&database_path)?;
    let copy = open_database_copy(bytes)?;
    let mut typed = copy.diesel_connection()?;
    supported_schema(&copy.connection, &mut typed)?;
    let target = match default_target_from_config(git)? {
        Some(target) => target,
        None => default_target(&mut typed)?,
    };
    let (stacks, skipped) = stacks(&mut typed, &target)?;
    Ok(Some(ForeignRead {
        detection: ForeignStackDetection {
            tool: TOOL,
            location,
            format: FORMAT.to_string(),
            version: SUPPORTED_USER_VERSION.to_string(),
        },
        stacks,
        skipped,
    }))
}

fn database_location(git: &Repository) -> Result<(PathBuf, PathBuf, String), Error> {
    let root = git.commondir().canonicalize().map_err(|err| Error::Repo {
        operation: OPERATION,
        path: Some(git.commondir().to_path_buf()),
        detail: err.to_string(),
    })?;
    let config = git.config().map_err(|err| git_err(OPERATION, err))?;
    for key in STORAGE_PATH_KEYS {
        match config.get_entry(key) {
            Ok(entry) => {
                let value = bounded_text(
                    entry.value().map_err(|err| git_err(OPERATION, err))?.to_string(),
                )?;
                let configured = Path::new(&value);
                if value.is_empty()
                    || configured.components().any(|component| {
                        !matches!(
                            component,
                            Component::Normal(_) | Component::RootDir | Component::CurDir
                        )
                    })
                {
                    return Err(invalid_storage_path());
                }
                let storage = if configured.is_absolute() {
                    configured.to_path_buf()
                } else {
                    root.join(configured)
                };
                if !storage.starts_with(&root) {
                    return Err(invalid_storage_path());
                }
                let ancestor = nearest_existing_ancestor(&storage)?;
                let canonical = ancestor.canonicalize().map_err(|err| Error::Repo {
                    operation: OPERATION,
                    path: Some(ancestor),
                    detail: err.to_string(),
                })?;
                if !canonical.starts_with(&root) {
                    return Err(invalid_storage_path());
                }
                let relative = storage.strip_prefix(&root).map_err(|_| invalid_storage_path())?;
                let location = relative
                    .join(DATABASE_FILE)
                    .to_str()
                    .ok_or_else(invalid_storage_path)?
                    .to_string();
                return Ok((root, relative.join(DATABASE_FILE), location));
            }
            Err(err) if err.code() == ErrorCode::NotFound => {}
            Err(err) => return Err(git_err(OPERATION, err)),
        }
    }
    Ok((root, PathBuf::from(STORAGE_DIR).join(DATABASE_FILE), LOCATION.to_string()))
}

fn invalid_storage_path() -> Error {
    Error::Validation { reason: INVALID_STORAGE_PATH_REASON.to_string() }
}

fn ensure_idle(database_path: &Path) -> Result<(), Error> {
    if database_sidecar_busy(database_path)? {
        return Err(tool_busy(TOOL));
    }
    Ok(())
}

fn supported_schema(connection: &Connection, typed: &mut SqliteConnection) -> Result<(), Error> {
    let user_version: i64 =
        connection.query_row(USER_VERSION_QUERY, [], |row| row.get(0)).map_err(sqlite_err)?;
    if user_version != SUPPORTED_USER_VERSION {
        return Err(schema_unsupported(
            TOOL,
            format!("{USER_VERSION_FOUND_PREFIX} {user_version}"),
        ));
    }
    if !table_present(connection, MIGRATIONS_TABLE)? {
        return Err(schema_unsupported(TOOL, MISSING_MIGRATION_FOUND));
    }
    let applied: i64 = __diesel_schema_migrations::table
        .filter(__diesel_schema_migrations::version.eq(REQUIRED_MIGRATION))
        .count()
        .get_result(typed)
        .map_err(diesel_err)?;
    if applied == 0 {
        return Err(schema_unsupported(TOOL, MISSING_MIGRATION_FOUND));
    }
    for (table, expected) in [
        (STATE_TABLE, STATE_SHAPE.as_slice()),
        (STACKS_TABLE, STACKS_SHAPE.as_slice()),
        (HEADS_TABLE, HEADS_SHAPE.as_slice()),
    ] {
        let found = table_shape(connection, table)?;
        let matches = found.len() == expected.len()
            && found.iter().zip(expected).all(|(column, shape)| column_matches(column, shape));
        if !matches {
            return Err(schema_unsupported(TOOL, format!("{table} {COLUMNS_FOUND_SUFFIX}")));
        }
    }
    Ok(())
}

fn column_matches(column: &TableColumn, shape: &ColumnShape) -> bool {
    let ColumnShape(name, declared_type, not_null, primary_key_position) = shape;
    column.name == *name
        && column.declared_type == *declared_type
        && column.not_null == *not_null
        && column.primary_key_position == *primary_key_position
}

fn default_target_from_config(git: &Repository) -> Result<Option<DefaultTarget>, Error> {
    let config = git.config().map_err(|err| git_err(OPERATION, err))?;
    let target_ref = match config.get_entry(TARGET_REF_CONFIG_KEY) {
        Ok(entry) => {
            let value = entry.value().map_err(|err| git_err(OPERATION, err))?;
            bounded_text(value.to_string())?
        }
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    if !git2::Reference::is_valid_name(&target_ref) {
        return Err(Error::Validation { reason: REMOTE_REF_INVALID_REASON.to_string() });
    }
    let Some(remainder) = target_ref.strip_prefix(REMOTE_BRANCH_REF_PREFIX) else {
        return Err(Error::Validation { reason: REMOTE_REF_INVALID_REASON.to_string() });
    };
    let Some((_remote, branch)) = remainder.split_once('/') else {
        return Err(Error::Validation { reason: REMOTE_REF_INVALID_REASON.to_string() });
    };
    if branch.is_empty() {
        return Err(Error::Validation { reason: REMOTE_REF_INVALID_REASON.to_string() });
    }
    Ok(Some(DefaultTarget { branch: branch.to_string(), fallback_ref: Some(target_ref) }))
}

fn default_target(connection: &mut SqliteConnection) -> Result<DefaultTarget, Error> {
    let targets: Vec<(Option<String>, Option<String>)> = vb_state::table
        .select((vb_state::default_target_branch_name, vb_state::default_target_remote_name))
        .limit(2)
        .load(connection)
        .map_err(diesel_err)?;
    let [(Some(branch), remote)] = <[_; 1]>::try_from(targets)
        .map_err(|_| Error::Validation { reason: TARGET_MISSING_REASON.to_string() })?
    else {
        return Err(Error::Validation { reason: TARGET_MISSING_REASON.to_string() });
    };
    let branch = bounded_text(branch)?;
    let fallback_ref = match remote {
        Some(remote) => {
            let fallback_ref =
                format!("{REMOTE_BRANCH_REF_PREFIX}{}/{branch}", bounded_text(remote)?);
            if !git2::Reference::is_valid_name(&fallback_ref) {
                return Err(Error::Validation { reason: REMOTE_REF_INVALID_REASON.to_string() });
            }
            Some(fallback_ref)
        }
        None => None,
    };
    Ok(DefaultTarget { branch, fallback_ref })
}

fn stacks(
    connection: &mut SqliteConnection,
    target: &DefaultTarget,
) -> Result<(Vec<ForeignStack>, Vec<StackUnimportableItem>), Error> {
    let stack_limit = row_limit(FOREIGN_STACK_MAX_STACKS, TOO_MANY_STACKS_REASON)?;
    let rows: Vec<(String, i64)> = vb_stacks::table
        .order((vb_stacks::sort_order.asc(), vb_stacks::id.asc()))
        .limit(stack_limit)
        .select((vb_stacks::id, vb_stacks::in_workspace))
        .load(connection)
        .map_err(diesel_err)?;
    let mut stack_order: Vec<String> = Vec::new();
    let mut stack_meta: BTreeMap<String, StackMeta> = BTreeMap::new();
    let mut heads_by_stack: BTreeMap<String, Vec<StackHead>> = BTreeMap::new();
    for (stack_id, in_workspace) in rows {
        let stack_id = bounded_text(stack_id)?;
        bounded_row_count(
            stack_order.len().saturating_add(1),
            FOREIGN_STACK_MAX_STACKS,
            TOO_MANY_STACKS_REASON,
        )?;
        heads_by_stack.insert(stack_id.clone(), Vec::new());
        stack_meta
            .insert(stack_id.clone(), StackMeta { frozen: !in_workspace_flag(in_workspace)? });
        stack_order.push(stack_id);
    }
    let head_limit = row_limit(FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
    let rows: Vec<(String, String, Option<i64>, i64)> = vb_stack_heads::table
        .order((vb_stack_heads::stack_id.asc(), vb_stack_heads::position.asc()))
        .limit(head_limit)
        .select((
            vb_stack_heads::stack_id,
            vb_stack_heads::name,
            vb_stack_heads::pr_number,
            vb_stack_heads::archived,
        ))
        .load(connection)
        .map_err(diesel_err)?;
    let mut head_count = 0_usize;
    for (stack_id, name, pr_number, archived) in rows {
        head_count = head_count.saturating_add(1);
        bounded_row_count(head_count, FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
        let Some(heads) = heads_by_stack.get_mut(&stack_id) else {
            return Err(Error::Validation { reason: UNKNOWN_STACK_REASON.to_string() });
        };
        heads.push(StackHead {
            name: bounded_text(name)?,
            change_request_number: pr_number.map(change_request_number).transpose()?,
            archived: archived_flag(archived)?,
        });
    }
    let mut stacks = Vec::with_capacity(stack_order.len());
    let mut skipped = Vec::new();
    for stack_id in &stack_order {
        let Some(heads) = heads_by_stack.remove(stack_id) else {
            return Err(Error::Validation { reason: DUPLICATE_STACK_REASON.to_string() });
        };
        let Some(meta) = stack_meta.remove(stack_id) else {
            return Err(Error::Validation { reason: DUPLICATE_STACK_REASON.to_string() });
        };
        let mut parent = target.branch.clone();
        let mut branches = Vec::with_capacity(heads.len());
        for head in heads {
            if head.archived {
                skipped.push(StackUnimportableItem {
                    branch_name: head.name,
                    parent_branch: Some(parent.clone()),
                    reason: StackUnimportableReason::BranchArchived,
                });
                continue;
            }
            branches.push(ForeignBranch {
                parent: std::mem::replace(&mut parent, head.name.clone()),
                name: head.name,
                fork: ForeignFork::MergeBase,
                change_request_numbers: head.change_request_number.into_iter().collect(),
                frozen: meta.frozen,
            });
        }
        stacks.push(ForeignStack {
            trunk: target.branch.clone(),
            trunk_fallback_ref: target.fallback_ref.clone(),
            branches,
        });
    }
    Ok((stacks, skipped))
}

fn change_request_number(pr_number: i64) -> Result<u64, Error> {
    match u64::try_from(pr_number) {
        Ok(number) if number > 0 => Ok(number),
        _ => Err(Error::Validation { reason: PULL_REQUEST_NUMBER_REASON.to_string() }),
    }
}

fn archived_flag(archived: i64) -> Result<bool, Error> {
    match archived {
        NOT_ARCHIVED => Ok(false),
        ARCHIVED => Ok(true),
        _ => Err(Error::Validation { reason: ARCHIVED_FLAG_REASON.to_string() }),
    }
}

fn in_workspace_flag(in_workspace: i64) -> Result<bool, Error> {
    match in_workspace {
        NOT_IN_WORKSPACE => Ok(false),
        IN_WORKSPACE => Ok(true),
        _ => Err(Error::Validation { reason: IN_WORKSPACE_FLAG_REASON.to_string() }),
    }
}

fn row_limit(max: usize, reason: &str) -> Result<i64, Error> {
    i64::try_from(max.saturating_add(1))
        .map_err(|_| Error::Validation { reason: reason.to_string() })
}
