use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::{Subcommand, ValueEnum};
use serde::Serialize;
use shared_errors::{Error, ErrorClass};
use shared_types::repository_insights::{
    GraphDateMapOutcome, GraphDateSelectionOutcome, GraphHeatRangeOutcome,
    GraphInsightUnavailableReason,
};
use shared_types::{
    CommitNode, GraphCursor, GraphDateMap, GraphDateSelection, GraphHeatMetric, GraphHeatRange,
    GraphLayoutEdge, GraphLayoutRow, GraphPageRequest, GraphSeedFilter, GraphTruncation,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "graph";
const INITIAL_COMMAND: &str = "graph.initial";
const INITIAL_ABOUT: &str = "Read the initial commit graph and pinned layout";
const INVALID_SEED_FILTER: &str = "invalid graph seed filter";
const NEXT_PREFIX: &str = "next ";
const TRUNCATED_PREFIX: &str = "truncated: ";
const INDEX_STATUS_COMMAND: &str = "graph.index-status";
const INDEX_PROGRESS_COMMAND: &str = "graph.index-progress";
const RANGE_COMMAND: &str = "graph.range";
const POSITION_COMMAND: &str = "graph.position";
const INDEX_STATUS_ABOUT: &str = "Index and report commit history status";
const INDEX_PROGRESS_ABOUT: &str = "Read commit index progress";
const RANGE_ABOUT: &str = "Read an indexed commit range";
const POSITION_ABOUT: &str = "Find a commit in an indexed snapshot";
const COMMIT_ABSENT: &str = "commit absent\n";
const DATE_MAP_COMMAND: &str = "graph.date-map";
const DATE_SELECTION_COMMAND: &str = "graph.date-selection";
const HEAT_RANGE_COMMAND: &str = "graph.heat-range";
const DATE_MAP_ABOUT: &str = "Read the repository history date minimap";
const DATE_SELECTION_ABOUT: &str = "Map a date interval to indexed history positions";
const HEAT_RANGE_ABOUT: &str = "Read commit churn or changed-file counts from indexed history";
const HEAT_UNAVAILABLE: &str = "Commit heat is unavailable.\n";
const DATE_MAP_UNAVAILABLE: &str = "Commit date map is unavailable.\n";
const DATE_SELECTION_UNAVAILABLE: &str = "Commit date selection is unavailable.\n";

#[derive(Clone, Copy)]
pub enum GraphInsightKind {
    DateMap,
    DateSelection,
    HeatRange,
}

pub fn insight_kind(command: &GraphCommand) -> Option<GraphInsightKind> {
    match command {
        GraphCommand::DateMap { .. } => Some(GraphInsightKind::DateMap),
        GraphCommand::DateSelection { .. } => Some(GraphInsightKind::DateSelection),
        GraphCommand::HeatRange { .. } => Some(GraphInsightKind::HeatRange),
        _ => None,
    }
}

fn insight_loss(error: &Failure) -> Option<GraphInsightUnavailableReason> {
    if matches!(
        error.code(),
        "repository_path_unavailable" | "repository_not_found" | "worktree_not_a_working_tree"
    ) {
        Some(GraphInsightUnavailableReason::Repository)
    } else if error.class() == ErrorClass::Transport {
        Some(GraphInsightUnavailableReason::RemoteSession)
    } else {
        None
    }
}

pub fn unavailable_insight(kind: GraphInsightKind, error: Failure) -> Result<Output, Failure> {
    match insight_loss(&error) {
        Some(reason) => match kind {
            GraphInsightKind::DateMap => {
                date_map_output(GraphDateMapOutcome::Unavailable { reason })
            }
            GraphInsightKind::DateSelection => {
                date_selection_output(GraphDateSelectionOutcome::Unavailable { reason })
            }
            GraphInsightKind::HeatRange => {
                heat_output(GraphHeatRangeOutcome::Unavailable { reason })
            }
        },
        None => Err(error),
    }
}

pub fn settle_insight(
    kind: GraphInsightKind,
    output: Result<Output, Failure>,
    closed: Result<(), Error>,
) -> Result<Output, Failure> {
    match (output, closed) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(error)) => unavailable_insight(kind, Failure::Local(error)),
        (Err(error), closed) => Failure::settle(Err(error), closed),
    }
}

fn date_map_output(outcome: GraphDateMapOutcome) -> Result<Output, Failure> {
    let text = match &outcome {
        GraphDateMapOutcome::Ready(GraphDateMap { indexed_count, bins, .. }) => {
            format!("{} commits across {} date bins\n", indexed_count, bins.len())
        }
        GraphDateMapOutcome::Unavailable { .. } => DATE_MAP_UNAVAILABLE.to_owned(),
    };
    Output::new(DATE_MAP_COMMAND, &outcome, text)
}

fn date_selection_output(outcome: GraphDateSelectionOutcome) -> Result<Output, Failure> {
    let text = match &outcome {
        GraphDateSelectionOutcome::Ready(GraphDateSelection {
            first_position,
            last_position,
            ..
        }) => match (*first_position).zip(*last_position) {
            Some((first, last)) => format!("positions {first} through {last}\n"),
            None => COMMIT_ABSENT.to_owned(),
        },
        GraphDateSelectionOutcome::Unavailable { .. } => DATE_SELECTION_UNAVAILABLE.to_owned(),
    };
    Output::new(DATE_SELECTION_COMMAND, &outcome, text)
}

fn heat_output(outcome: GraphHeatRangeOutcome) -> Result<Output, Failure> {
    let text = match &outcome {
        GraphHeatRangeOutcome::Ready(GraphHeatRange { start, points, .. }) => {
            format!("{} commit heat values from {start}\n", points.len())
        }
        GraphHeatRangeOutcome::Unavailable { .. } => HEAT_UNAVAILABLE.to_owned(),
    };
    Output::new(HEAT_RANGE_COMMAND, &outcome, text)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HeatMetric {
    Churn,
    FilesChanged,
}

impl From<HeatMetric> for GraphHeatMetric {
    fn from(value: HeatMetric) -> Self {
        match value {
            HeatMetric::Churn => Self::Churn,
            HeatMetric::FilesChanged => Self::FilesChanged,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GraphCommand {
    #[command(about = INITIAL_ABOUT)]
    Initial {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON graph seed filter")]
        seed_filter: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Commit SHA pinned by the graph layout")]
        pinned: Option<String>,
    },
    #[command(about = INDEX_STATUS_ABOUT)]
    IndexStatus {
        #[arg(long, help = "Retry failed graph indexing work")]
        retry_failed: bool,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
    #[command(about = INDEX_PROGRESS_ABOUT)]
    IndexProgress {
        #[arg(value_parser = crate::parse_text, help = "Graph snapshot to read")]
        snapshot: String,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
    #[command(about = RANGE_ABOUT)]
    Range {
        #[arg(value_parser = crate::parse_text, help = "Graph snapshot to read")]
        snapshot: String,
        #[arg(help = "First commit position in the page")]
        start: u64,
        #[arg(help = "Number of commits to read")]
        count: u32,
        #[arg(long, value_parser = crate::parse_text, help = "Commit SHA pinned by the graph snapshot")]
        pinned_sha: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
    #[command(about = POSITION_ABOUT)]
    Position {
        #[arg(value_parser = crate::parse_text, help = "Graph snapshot to read")]
        snapshot: String,
        #[arg(value_parser = crate::parse_text, help = "Commit SHA to locate")]
        sha: String,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
    #[command(about = DATE_MAP_ABOUT)]
    DateMap {
        #[arg(value_parser = crate::parse_text, help = "Graph snapshot to read")]
        snapshot: String,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
    #[command(about = DATE_SELECTION_ABOUT)]
    DateSelection {
        #[arg(value_parser = crate::parse_text, help = "Graph snapshot to read")]
        snapshot: String,
        #[arg(help = "First Unix timestamp in the selected interval")]
        from_timestamp: i64,
        #[arg(help = "Last Unix timestamp in the selected interval")]
        to_timestamp: i64,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
    #[command(about = HEAT_RANGE_ABOUT)]
    HeatRange {
        #[arg(value_parser = crate::parse_text, help = "Graph snapshot to read")]
        snapshot: String,
        #[arg(help = "First indexed commit position to read")]
        start: u64,
        #[arg(help = "Number of indexed commits to read")]
        count: u32,
        #[arg(long, value_enum, help = "Heat measure for the commit range")]
        metric: HeatMetric,
        #[arg(long, value_parser = crate::parse_text, help = "Show history reachable from this ref")]
        solo_ref: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Hide history reachable from this ref")]
        hidden_ref: Vec<String>,
    },
}

fn seed_filter(solo_ref: Option<String>, hidden_refs: Vec<String>) -> Option<GraphSeedFilter> {
    if solo_ref.is_none() && hidden_refs.is_empty() {
        None
    } else {
        Some(GraphSeedFilter { hidden_refs, solo_ref })
    }
}

pub async fn run_subcommand(target: &Target, command: GraphCommand) -> Result<Output, Failure> {
    match command {
        GraphCommand::Initial { seed_filter, pinned } => {
            workspace_runtime::graph_layout::validate_pinned_sha(pinned.as_deref())?;
            let seed_filter = seed_filter
                .map(|value| {
                    serde_json::from_str::<GraphSeedFilter>(&value).map_err(|error| {
                        Error::Validation { reason: format!("{INVALID_SEED_FILTER}: {error}") }
                    })
                })
                .transpose()?;
            let result = target.read(ReadOperation::CommitGraph { seed_filter }).await?;
            let ReadResult::CommitGraph(nodes) = result else {
                return Err(result_mismatch(INITIAL_COMMAND));
            };
            let graph = workspace_runtime::graph_layout::commit_graph(nodes, pinned.as_deref());
            let refs = target.read(ReadOperation::Branches {}).await?;
            let ReadResult::Branches(branches) = &refs else {
                return Err(result_mismatch(INITIAL_COMMAND));
            };
            let refs_by_sha = views::graph_ref_index(branches);
            let text = views::graph(&graph.nodes, &graph.layout, &refs_by_sha, &[])?;
            Output::new(INITIAL_COMMAND, &graph, text)
        }
        GraphCommand::IndexStatus { retry_failed, solo_ref, hidden_ref } => {
            let seed_filter = seed_filter(solo_ref, hidden_ref);
            let result = target
                .indexed_read(ReadOperation::CommitIndexStatus { seed_filter, retry_failed }, None)
                .await?;
            let ReadResult::CommitIndexStatus(status) = result else {
                return Err(result_mismatch(INDEX_STATUS_COMMAND));
            };
            Output::new(
                INDEX_STATUS_COMMAND,
                &status,
                format!("{} commits indexed; snapshot {}\n", status.indexed_count, status.snapshot),
            )
        }
        GraphCommand::IndexProgress { snapshot, solo_ref, hidden_ref } => {
            let result = target
                .indexed_read(
                    ReadOperation::CommitIndexProgress { snapshot },
                    seed_filter(solo_ref, hidden_ref),
                )
                .await?;
            let ReadResult::CommitIndexProgress(status) = result else {
                return Err(result_mismatch(INDEX_PROGRESS_COMMAND));
            };
            Output::new(
                INDEX_PROGRESS_COMMAND,
                &status,
                format!(
                    "{} commits indexed; complete {}\n",
                    status.indexed_count, status.is_complete
                ),
            )
        }
        GraphCommand::Range { snapshot, start, count, pinned_sha, solo_ref, hidden_ref } => {
            let result = target
                .indexed_read(
                    ReadOperation::CommitRange { snapshot, start, count, pinned_sha },
                    seed_filter(solo_ref, hidden_ref),
                )
                .await?;
            let ReadResult::CommitRange(range) = result else {
                return Err(result_mismatch(RANGE_COMMAND));
            };
            Output::new(
                RANGE_COMMAND,
                &range,
                format!("{} commits from {}\n", range.nodes.len(), range.start),
            )
        }
        GraphCommand::Position { snapshot, sha, solo_ref, hidden_ref } => {
            let result = target
                .indexed_read(
                    ReadOperation::CommitPosition { snapshot, sha },
                    seed_filter(solo_ref, hidden_ref),
                )
                .await?;
            let ReadResult::CommitPosition(position) = result else {
                return Err(result_mismatch(POSITION_COMMAND));
            };
            let text = match position {
                Some(index) => format!("{index}\n"),
                None => COMMIT_ABSENT.to_owned(),
            };
            Output::new(POSITION_COMMAND, &position, text)
        }
        GraphCommand::DateMap { snapshot, solo_ref, hidden_ref } => {
            let result = match target
                .indexed_read(
                    ReadOperation::GraphDateMap { snapshot },
                    seed_filter(solo_ref, hidden_ref),
                )
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable_insight(GraphInsightKind::DateMap, error),
            };
            let ReadResult::GraphDateMap(map) = result else {
                return Err(result_mismatch(DATE_MAP_COMMAND));
            };
            date_map_output(GraphDateMapOutcome::Ready(map))
        }
        GraphCommand::DateSelection {
            snapshot,
            from_timestamp,
            to_timestamp,
            solo_ref,
            hidden_ref,
        } => {
            let result = match target
                .indexed_read(
                    ReadOperation::GraphDateSelection { snapshot, from_timestamp, to_timestamp },
                    seed_filter(solo_ref, hidden_ref),
                )
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable_insight(GraphInsightKind::DateSelection, error),
            };
            let ReadResult::GraphDateSelection(selection) = result else {
                return Err(result_mismatch(DATE_SELECTION_COMMAND));
            };
            date_selection_output(GraphDateSelectionOutcome::Ready(selection))
        }
        GraphCommand::HeatRange { snapshot, start, count, metric, solo_ref, hidden_ref } => {
            let result = match target
                .indexed_read(
                    ReadOperation::GraphHeatRange { snapshot, start, count, metric: metric.into() },
                    seed_filter(solo_ref, hidden_ref),
                )
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable_insight(GraphInsightKind::HeatRange, error),
            };
            let ReadResult::GraphHeatRange(range) = result else {
                return Err(result_mismatch(HEAT_RANGE_COMMAND));
            };
            heat_output(GraphHeatRangeOutcome::Ready(range))
        }
    }
}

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
    solo_ref: Option<String>,
    hidden_ref: Vec<String>,
    pinned: Option<String>,
) -> Result<Output, Failure> {
    let request = GraphPageRequest {
        seed_filter: seed_filter(solo_ref, hidden_ref),
        pinned_sha: pinned,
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
