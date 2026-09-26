use crate::commands::revision::{resolve_log_revision_for_resume, resolve_revision};
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use shared_errors::Error;
use shared_types::{
    BranchRef, GraphCursor, GraphPageRequest, GraphSeedFilter, GraphTruncation, RefKind,
};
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
const NEXT_PREFIX: &str = "next ";
const TRUNCATED_PREFIX: &str = "truncated: ";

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
    graph: bool,
    filter: git_engine::LogFilter,
    oneline: bool,
    refs: Vec<String>,
) -> Result<Output, Failure> {
    let (seed_filter, positive_refs) = seed_filter(target, &refs, cursor.is_some()).await?;
    let request = GraphPageRequest {
        seed_filter: seed_filter.clone(),
        pinned_sha: None,
        cursor: cursor.clone(),
        limit,
    };
    let result = target
        .read(ReadOperation::LogPage {
            request,
            positive_refs: positive_refs.clone(),
            filter: filter.clone(),
            graph,
            oneline,
        })
        .await?;
    let ReadResult::LogPage { page, text: stock_text } = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let next_cursor = page.next_cursor.as_ref().map(cursor_hint);
    let text = if graph || oneline {
        let stock_text = stock_text.as_deref().ok_or_else(|| result_mismatch(COMMAND))?;
        let mut text = stock_text.split('\n').map(views::sanitize).collect::<Vec<_>>().join("\n");
        if let Some(cursor) = next_cursor.as_deref() {
            text.push_str(NEXT_PREFIX);
            text.push_str(&views::sanitize(cursor));
            text.push('\n');
        }
        text
    } else {
        let decorations = decorations(target).await?;
        views::log(page, &decorations, next_cursor.as_deref())
    };
    let mut text = text;
    if let Some(reason) = page.truncation {
        text.push_str(TRUNCATED_PREFIX);
        text.push_str(match reason {
            GraphTruncation::NodeBudgetExhausted => "node budget exhausted",
            GraphTruncation::ResponseSizeBudgetExhausted => "response size budget exhausted",
        });
        text.push('\n');
    }
    Output::new(COMMAND, &ReadResult::GraphPage(page.clone()), text)
}

pub(crate) fn cursor_hint(cursor: &GraphCursor) -> String {
    format!("{}{CURSOR_SEPARATOR}{}", cursor.snapshot_id, cursor.position)
}

async fn seed_filter(
    target: &Target,
    refs: &[String],
    resuming: bool,
) -> Result<(Option<GraphSeedFilter>, Vec<String>), Failure> {
    let mut hidden = Vec::new();
    let mut positive = Vec::new();
    for reference in refs {
        match reference.strip_prefix(HIDDEN_REF_PREFIX) {
            Some(rest) if !rest.is_empty() => {
                let resolved = if resuming {
                    resolve_log_revision_for_resume(target, rest).await?
                } else {
                    resolve_revision(target, COMMAND, rest).await?
                };
                hidden.push(resolved);
            }
            Some(_) => return Err(Error::Validation { reason: EMPTY_HIDDEN_REF.to_owned() }.into()),
            None => positive.push(if resuming {
                resolve_log_revision_for_resume(target, reference).await?
            } else {
                resolve_revision(target, COMMAND, reference).await?
            }),
        }
    }
    if positive.is_empty() && hidden.is_empty() {
        let head = if resuming {
            resolve_log_revision_for_resume(target, "HEAD").await?
        } else {
            resolve_revision(target, COMMAND, "HEAD").await?
        };
        return Ok((None, vec![head]));
    }
    Ok((Some(GraphSeedFilter { hidden_refs: hidden, solo_ref: None }), positive))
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
