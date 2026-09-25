use crate::commands::revision::resolve_revision;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use shared_errors::Error;
use shared_types::{BranchRef, GraphCursor, GraphPageRequest, GraphSeedFilter, RefKind};
use std::collections::HashMap;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "log";
pub const DEFAULT_LIMIT: u32 = 50;
const CURSOR_SEPARATOR: char = ':';
const HIDDEN_REF_PREFIX: char = '^';
const LIMIT_NOT_A_NUMBER: &str = "limit must be a positive integer";
const LIMIT_OUT_OF_RANGE: &str = "limit must be between 1 and the page bound";
const MALFORMED_CURSOR: &str = "cursor must be formatted as SNAPSHOT:POSITION";
const EMPTY_HIDDEN_REF: &str = "hidden ref filter must not be empty after '^'";
const HIDDEN_REF_MUST_BE_QUALIFIED: &str = "hidden ref filter must be fully qualified";
const MULTIPLE_POSITIVE_REFS: &str =
    "at most one positive ref filter is supported; prefix the rest with '^' to hide them";
const MIXED_SOLO_AND_HIDDEN: &str =
    "a single positive ref filter cannot be combined with hidden ref filters";

pub fn parse_limit(value: &str) -> Result<u32, Error> {
    let limit: u32 =
        value.parse().map_err(|_| Error::Validation { reason: LIMIT_NOT_A_NUMBER.to_owned() })?;
    let bound = git_engine::GraphPageLimits::default().max_page_nodes;
    if limit == 0 || limit > bound {
        return Err(Error::Validation { reason: format!("{LIMIT_OUT_OF_RANGE} (1..={bound})") });
    }
    Ok(limit)
}

pub fn parse_cursor(value: &str) -> Result<GraphCursor, Error> {
    let (snapshot_id, position) = value
        .split_once(CURSOR_SEPARATOR)
        .ok_or_else(|| Error::Validation { reason: MALFORMED_CURSOR.to_owned() })?;
    if snapshot_id.is_empty() || position.is_empty() {
        return Err(Error::Validation { reason: MALFORMED_CURSOR.to_owned() });
    }
    Ok(GraphCursor { snapshot_id: snapshot_id.to_owned(), position: position.to_owned() })
}

pub async fn run(
    target: &Target,
    limit: u32,
    cursor: Option<GraphCursor>,
    refs: Vec<String>,
) -> Result<Output, Failure> {
    let request = GraphPageRequest {
        seed_filter: seed_filter(target, &refs).await?,
        pinned_sha: None,
        cursor,
        limit,
    };
    let result = target.read(ReadOperation::GraphPage { request }).await?;
    let ReadResult::GraphPage(page) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let decorations = decorations(target).await?;
    let next_cursor = page.next_cursor.as_ref().map(cursor_hint);
    Output::new(COMMAND, &result, views::log(page, &decorations, next_cursor.as_deref()))
}

fn cursor_hint(cursor: &GraphCursor) -> String {
    format!("{}{CURSOR_SEPARATOR}{}", cursor.snapshot_id, cursor.position)
}

async fn seed_filter(target: &Target, refs: &[String]) -> Result<Option<GraphSeedFilter>, Failure> {
    let mut hidden = Vec::new();
    let mut positive = Vec::new();
    for reference in refs {
        match reference.strip_prefix(HIDDEN_REF_PREFIX) {
            Some(rest) if !rest.is_empty() => {
                resolve_revision(target, COMMAND, rest).await?;
                if !rest.starts_with("refs/") {
                    return Err(Error::Validation {
                        reason: HIDDEN_REF_MUST_BE_QUALIFIED.to_owned(),
                    }
                    .into());
                }
                hidden.push(rest.to_owned());
            }
            Some(_) => return Err(Error::Validation { reason: EMPTY_HIDDEN_REF.to_owned() }.into()),
            None => positive.push(resolve_revision(target, COMMAND, reference).await?),
        }
    }
    match (positive.len(), hidden.is_empty()) {
        (0, true) => Ok(None),
        (0, false) => Ok(Some(GraphSeedFilter { hidden_refs: hidden, solo_ref: None })),
        (1, true) => {
            let solo_ref = positive.into_iter().next();
            Ok(Some(GraphSeedFilter { hidden_refs: Vec::new(), solo_ref }))
        }
        (1, false) => Err(Error::Validation { reason: MIXED_SOLO_AND_HIDDEN.to_owned() }.into()),
        _ => Err(Error::Validation { reason: MULTIPLE_POSITIVE_REFS.to_owned() }.into()),
    }
}

async fn decorations(target: &Target) -> Result<HashMap<String, Vec<String>>, Failure> {
    let result = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let mut ordered: Vec<&BranchRef> = branches.iter().collect();
    ordered.sort_by(|left, right| {
        (kind_rank(left.kind), &left.name).cmp(&(kind_rank(right.kind), &right.name))
    });
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for branch in ordered {
        map.entry(branch.target_sha.clone()).or_default().push(label(branch));
    }
    Ok(map)
}

fn kind_rank(kind: RefKind) -> u8 {
    match kind {
        RefKind::LocalBranch => 0,
        RefKind::RemoteBranch => 1,
        RefKind::Tag => 2,
    }
}

fn label(branch: &BranchRef) -> String {
    match branch.kind {
        RefKind::Tag => format!("tag: {}", branch.name),
        RefKind::LocalBranch if branch.is_head => format!("HEAD -> {}", branch.name),
        RefKind::LocalBranch | RefKind::RemoteBranch => branch.name.clone(),
    }
}
