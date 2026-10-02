use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_types::{
    CommitNode, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPageRequest, GraphTruncation,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "graph";
const NEXT_PREFIX: &str = "next ";
const TRUNCATED_PREFIX: &str = "truncated: ";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GraphNode<'a> {
    sha: &'a str,
    parents: &'a [String],
    summary: &'a str,
    lane: usize,
    edges: &'a [GraphLayoutEdge],
    refs: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GraphResult<'a> {
    nodes: Vec<GraphNode<'a>>,
    has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    truncation: Option<GraphTruncation>,
}

pub async fn run(
    target: &Target,
    limit: Option<u32>,
    cursor: Option<GraphCursor>,
) -> Result<Output, Failure> {
    let request = GraphPageRequest {
        seed_filter: None,
        pinned_sha: None,
        cursor,
        limit: match limit {
            Some(value) => value,
            None => super::log::DEFAULT_LIMIT,
        },
    };
    let result = target.read(ReadOperation::GraphPage { request }).await?;
    let ReadResult::GraphPage(page) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let next_cursor = page.next_cursor.as_ref().map(super::log::cursor_hint);
    let refs = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &refs else {
        return Err(result_mismatch(COMMAND));
    };
    let refs_by_sha = views::graph_ref_index(branches);
    let mut text = views::graph(&page.nodes, &page.layout, &refs_by_sha, &page.opening_rails)?;
    let nodes = page
        .nodes
        .iter()
        .zip(&page.layout)
        .map(|(commit, row)| graph_node(commit, row, &refs_by_sha))
        .collect();
    if let Some(cursor) = next_cursor.as_deref() {
        text.push_str(NEXT_PREFIX);
        text.push_str(&views::sanitize(cursor));
        text.push('\n');
    }
    if let Some(reason) = page.truncation {
        text.push_str(TRUNCATED_PREFIX);
        text.push_str(match reason {
            GraphTruncation::NodeBudgetExhausted => "node budget exhausted",
            GraphTruncation::ResponseSizeBudgetExhausted => "response size budget exhausted",
        });
        text.push('\n');
    }
    let json =
        GraphResult { nodes, has_more: page.has_more, next_cursor, truncation: page.truncation };
    Output::new(COMMAND, &json, text)
}

fn graph_node<'a>(
    commit: &'a CommitNode,
    row: &'a GraphLayoutRow,
    refs_by_sha: &views::GraphRefIndex<'_>,
) -> GraphNode<'a> {
    let refs = refs_by_sha
        .get(commit.sha.as_str())
        .into_iter()
        .flatten()
        .map(|name| (*name).to_owned())
        .collect();
    GraphNode {
        sha: &commit.sha,
        parents: &commit.parents,
        summary: &commit.summary,
        lane: row.lane,
        edges: &row.edges,
        refs,
    }
}
