use super::sanitize;
use shared_types::{BranchRef, CommitNode, GraphLayoutRow};

const SHORT_SHA_LEN: usize = 7;
const NO_COMMITS: &str = "No commits.\n";
const LANE_SPACING: usize = 2;

pub fn render(commits: &[CommitNode], layout: &[GraphLayoutRow], branches: &[BranchRef]) -> String {
    if commits.is_empty() {
        return NO_COMMITS.to_owned();
    }
    let lane_count = match layout.iter().map(|row| row.lane + 1).max() {
        Some(count) => count,
        None => return NO_COMMITS.to_owned(),
    };
    let mut output = String::new();
    for (commit, row) in commits.iter().zip(layout) {
        let mut rails = vec![' '; lane_count * LANE_SPACING];
        for edge in layout.iter().take(row.row).flat_map(|prior| &prior.edges) {
            if edge.parent_row >= row.row {
                rails[edge.parent_lane * LANE_SPACING] = '|';
            }
        }
        rails[row.lane * LANE_SPACING] = '*';
        output.push_str(rails.iter().collect::<String>().trim_end());
        output.push(' ');
        output.push_str(&sanitize(&commit.sha.chars().take(SHORT_SHA_LEN).collect::<String>()));
        let labels: Vec<_> = branches
            .iter()
            .filter(|branch| branch.target_sha == commit.sha)
            .map(|branch| sanitize(&branch.name))
            .collect();
        if !labels.is_empty() {
            output.push_str(" (");
            output.push_str(&labels.join(", "));
            output.push(')');
        }
        output.push(' ');
        output.push_str(&sanitize(&commit.summary));
        output.push('\n');
        if row.edges.iter().any(|edge| edge.parent_lane != row.lane) {
            let mut connectors = vec![' '; lane_count * LANE_SPACING];
            for edge in &row.edges {
                let column = edge.parent_lane * LANE_SPACING;
                connectors[column] = match edge.parent_lane.cmp(&row.lane) {
                    std::cmp::Ordering::Less => '/',
                    std::cmp::Ordering::Equal => '|',
                    std::cmp::Ordering::Greater => '\\',
                };
            }
            output.push_str(connectors.iter().collect::<String>().trim_end());
            output.push('\n');
        }
    }
    output
}
