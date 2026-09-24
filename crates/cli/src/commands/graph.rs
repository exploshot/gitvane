use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "graph";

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
struct GraphResult<'a> {
    nodes: Vec<GraphNode<'a>>,
}

pub async fn run(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::CommitGraph { seed_filter: None }).await?;
    let ReadResult::CommitGraph(commits) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let refs = target.read(ReadOperation::Branches {}).await?;
    let ReadResult::Branches(branches) = &refs else {
        return Err(result_mismatch(COMMAND));
    };
    let graph = workspace_runtime::graph_layout::commit_graph(commits, None);
    let nodes = graph
        .nodes
        .iter()
        .zip(&graph.layout)
        .map(|(commit, row)| graph_node(commit, row, branches))
        .collect();
    let json = GraphResult { nodes };
    Output::new(COMMAND, &json, views::graph(&graph.nodes, &graph.layout, branches))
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
