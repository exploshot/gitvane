use std::mem;
use std::path::Path;

use serde_json::{Map, Value};
use shared_errors::Error;
use shared_types::ForeignStackTool;

use super::source::{bounded_row_count, bounded_text, entry_present, read_bounded};
use super::{
    schema_unsupported, tool_busy, ForeignBranch, ForeignFork, ForeignRead, ForeignStack,
    ForeignStackDetection, FOREIGN_STACK_JSON_MAX_BYTES, FOREIGN_STACK_MAX_BRANCHES,
    FOREIGN_STACK_MAX_STACKS,
};

pub(crate) const TOOL_LABEL: &str = "gh-stack";

const TOOL: ForeignStackTool = ForeignStackTool::GhStack;
const METADATA_FILE: &str = "gh-stack";
const BUSY_STATE_FILES: [&str; 2] = ["gh-stack-rebase-state", "gh-stack-modify-state"];
const FORMAT: &str = "gh-stack-json";
const SUPPORTED_SCHEMA_VERSION: u64 = 1;
const MISSING_VERSION_FOUND: &str = "none";
const UNKNOWN_FIELD_FOUND: &str = "1 with unknown fields";
const DOCUMENT_FIELD: &str = "document";
const SCHEMA_VERSION_KEY: &str = "schemaVersion";
const REPOSITORY_KEY: &str = "repository";
const STACKS_KEY: &str = "stacks";
const ID_KEY: &str = "id";
const NUMBER_KEY: &str = "number";
const TRUNK_KEY: &str = "trunk";
const BRANCHES_KEY: &str = "branches";
const BRANCH_KEY: &str = "branch";
const HEAD_KEY: &str = "head";
const BASE_KEY: &str = "base";
const PULL_REQUEST_KEY: &str = "pullRequest";
const URL_KEY: &str = "url";
const MERGED_KEY: &str = "merged";
const FILE_KEYS: [&str; 3] = [SCHEMA_VERSION_KEY, REPOSITORY_KEY, STACKS_KEY];
const STACK_KEYS: [&str; 4] = [ID_KEY, NUMBER_KEY, TRUNK_KEY, BRANCHES_KEY];
const BRANCH_REF_KEYS: [&str; 4] = [BRANCH_KEY, HEAD_KEY, BASE_KEY, PULL_REQUEST_KEY];
const PULL_REQUEST_KEYS: [&str; 4] = [NUMBER_KEY, ID_KEY, URL_KEY, MERGED_KEY];
const MALFORMED_REASON: &str = "gh-stack metadata is malformed";
const TOO_MANY_STACKS_REASON: &str = "gh-stack metadata lists more stacks than the import bound";
const TOO_MANY_BRANCHES_REASON: &str =
    "gh-stack metadata lists more branches than the import bound";

#[derive(Clone, Copy)]
enum FieldKind {
    Text,
    Integer,
    Boolean,
}

struct BranchRef {
    name: String,
    base: Option<String>,
    pull_request_number: Option<u64>,
}

pub(crate) fn read(git_dir: &Path) -> Result<Option<ForeignRead>, Error> {
    let path = git_dir.join(METADATA_FILE);
    if !entry_present(&path)? {
        return Ok(None);
    }
    for state_file in BUSY_STATE_FILES {
        if entry_present(&git_dir.join(state_file))? {
            return Err(tool_busy(TOOL));
        }
    }
    let bytes = read_bounded(&path, FOREIGN_STACK_JSON_MAX_BYTES)?;
    let document: Value = serde_json::from_slice(&bytes)
        .map_err(|err| Error::Validation { reason: format!("{MALFORMED_REASON}: {err}") })?;
    let file = object(&document, DOCUMENT_FIELD)?;
    let version = schema_version(file)?;
    known_keys(file, &FILE_KEYS)?;
    optional_kind(file, REPOSITORY_KEY, FieldKind::Text)?;
    let stack_values = array(required(file, STACKS_KEY)?, STACKS_KEY)?;
    bounded_row_count(stack_values.len(), FOREIGN_STACK_MAX_STACKS, TOO_MANY_STACKS_REASON)?;
    let mut branch_count = 0_usize;
    let mut stacks = Vec::with_capacity(stack_values.len());
    for stack_value in stack_values {
        let stack = parse_stack(stack_value)?;
        branch_count = branch_count.saturating_add(stack.branches.len());
        bounded_row_count(branch_count, FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
        stacks.push(stack);
    }
    Ok(Some(ForeignRead {
        detection: ForeignStackDetection {
            tool: TOOL,
            location: METADATA_FILE.to_string(),
            format: FORMAT.to_string(),
            version: version.to_string(),
        },
        stacks,
        skipped: Vec::new(),
    }))
}

fn schema_version(file: &Map<String, Value>) -> Result<u64, Error> {
    let Some(value) = file.get(SCHEMA_VERSION_KEY) else {
        return Err(schema_unsupported(TOOL, MISSING_VERSION_FOUND));
    };
    let Some(version) = value.as_u64() else {
        return Err(malformed(SCHEMA_VERSION_KEY));
    };
    if version != SUPPORTED_SCHEMA_VERSION {
        return Err(schema_unsupported(TOOL, version.to_string()));
    }
    Ok(version)
}

fn parse_stack(value: &Value) -> Result<ForeignStack, Error> {
    let stack = object(value, STACKS_KEY)?;
    known_keys(stack, &STACK_KEYS)?;
    optional_kind(stack, ID_KEY, FieldKind::Text)?;
    optional_kind(stack, NUMBER_KEY, FieldKind::Integer)?;
    let trunk = parse_branch_ref(required(stack, TRUNK_KEY)?)?;
    let branch_values = array(required(stack, BRANCHES_KEY)?, BRANCHES_KEY)?;
    bounded_row_count(branch_values.len(), FOREIGN_STACK_MAX_BRANCHES, TOO_MANY_BRANCHES_REASON)?;
    let mut parent = trunk.name.clone();
    let mut branches = Vec::with_capacity(branch_values.len());
    for branch_value in branch_values {
        let branch = parse_branch_ref(branch_value)?;
        branches.push(ForeignBranch {
            parent: mem::replace(&mut parent, branch.name.clone()),
            name: branch.name,
            fork: match branch.base {
                Some(base) => ForeignFork::Recorded(base),
                None => ForeignFork::MergeBase,
            },
            change_request_numbers: branch.pull_request_number.into_iter().collect(),
            frozen: false,
        });
    }
    Ok(ForeignStack { trunk: trunk.name, trunk_fallback_ref: None, branches })
}

fn parse_branch_ref(value: &Value) -> Result<BranchRef, Error> {
    let branch = object(value, BRANCH_KEY)?;
    known_keys(branch, &BRANCH_REF_KEYS)?;
    let name = text(required(branch, BRANCH_KEY)?, BRANCH_KEY)?;
    optional_kind(branch, HEAD_KEY, FieldKind::Text)?;
    let base = match branch.get(BASE_KEY) {
        Some(base) => Some(text(base, BASE_KEY)?),
        None => None,
    };
    let pull_request_number = match branch.get(PULL_REQUEST_KEY) {
        Some(pull_request_value) => Some(parse_pull_request(pull_request_value)?),
        None => None,
    };
    Ok(BranchRef { name, base, pull_request_number })
}

fn parse_pull_request(value: &Value) -> Result<u64, Error> {
    let pull_request = object(value, PULL_REQUEST_KEY)?;
    known_keys(pull_request, &PULL_REQUEST_KEYS)?;
    optional_kind(pull_request, ID_KEY, FieldKind::Text)?;
    optional_kind(pull_request, URL_KEY, FieldKind::Text)?;
    optional_kind(pull_request, MERGED_KEY, FieldKind::Boolean)?;
    match required(pull_request, NUMBER_KEY)?.as_u64() {
        Some(number) if number > 0 => Ok(number),
        _ => Err(malformed(NUMBER_KEY)),
    }
}

fn known_keys(map: &Map<String, Value>, allowed: &[&str]) -> Result<(), Error> {
    if map.keys().all(|key| allowed.contains(&key.as_str())) {
        return Ok(());
    }
    Err(schema_unsupported(TOOL, UNKNOWN_FIELD_FOUND))
}

fn required<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a Value, Error> {
    map.get(key).ok_or_else(|| malformed(key))
}

fn optional_kind(map: &Map<String, Value>, key: &str, kind: FieldKind) -> Result<(), Error> {
    match map.get(key) {
        Some(value) => checked_kind(value, key, kind),
        None => Ok(()),
    }
}

fn checked_kind(value: &Value, key: &str, kind: FieldKind) -> Result<(), Error> {
    let matches = match kind {
        FieldKind::Text => {
            text(value, key)?;
            true
        }
        FieldKind::Integer => value.is_u64(),
        FieldKind::Boolean => value.is_boolean(),
    };
    if matches {
        return Ok(());
    }
    Err(malformed(key))
}

fn object<'a>(value: &'a Value, key: &str) -> Result<&'a Map<String, Value>, Error> {
    value.as_object().ok_or_else(|| malformed(key))
}

fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, Error> {
    value.as_array().ok_or_else(|| malformed(key))
}

fn text(value: &Value, key: &str) -> Result<String, Error> {
    match value.as_str() {
        Some(content) => bounded_text(content.to_string()),
        None => Err(malformed(key)),
    }
}

fn malformed(key: &str) -> Error {
    Error::Validation { reason: format!("{MALFORMED_REASON}: field '{key}'") }
}
