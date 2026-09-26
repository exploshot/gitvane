use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_types::{CommitNode, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPageRequest};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "graph";
const NEXT_PREFIX: &str = "next ";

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
    #[serde(skip_serializing_if = "Option::is_none")]
    has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

pub async fn run(
    target: &Target,
    limit: Option<u32>,
    cursor: Option<GraphCursor>,
) -> Result<Output, Failure> {
    let (commits, layout, has_more, next_cursor) = if limit.is_some() || cursor.is_some() {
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
        (
            page.nodes,
            page.layout,
            Some(page.has_more),
            page.next_cursor.as_ref().map(super::log::cursor_hint),
        )
    } else {
        let result = target.read(ReadOperation::CommitGraph { seed_filter: None }).await?;
        let ReadResult::CommitGraph(commits) = result else {
            return Err(result_mismatch(COMMAND));
        };
        let graph = workspace_runtime::graph_layout::commit_graph(commits, None);
        (graph.nodes, graph.layout, None, None)
    };
    let refs = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &refs else {
        return Err(result_mismatch(COMMAND));
    };
    let nodes = commits
        .iter()
        .zip(&layout)
        .map(|(commit, row)| graph_node(commit, row, branches))
        .collect();
    let mut text = views::graph(&commits, &layout, branches);
    if let Some(cursor) = next_cursor.as_deref() {
        text.push_str(NEXT_PREFIX);
        text.push_str(&views::sanitize(cursor));
        text.push('\n');
    }
    let json = GraphResult { nodes, has_more, next_cursor };
    Output::new(COMMAND, &json, text)
}

fn graph_node<'a>(
    commit: &'a CommitNode,
    row: &'a GraphLayoutRow,
    branches: &'a [shared_types::BranchRef],
) -> GraphNode<'a> {
    let refs = branches
        .iter()
        .filter(|branch| branch.target_sha == commit.sha)
        .map(|branch| branch.name.clone())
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
