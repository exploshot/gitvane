use super::sanitize;
use shared_errors::Error;
use shared_types::{BranchRef, CommitNode, GraphLayoutRow};
use std::collections::HashMap;

const SHORT_SHA_LEN: usize = 7;
const NO_COMMITS: &str = "No commits.\n";
const INVALID_LAYOUT: &str = "graph layout contains an invalid lane index";
const LANE_SPACING: usize = 2;

pub type GraphRefIndex<'a> = HashMap<&'a str, Vec<&'a str>>;

pub fn ref_index(branches: &[BranchRef]) -> GraphRefIndex<'_> {
    let mut index = GraphRefIndex::new();
    for branch in branches {
        index.entry(branch.target_sha.as_str()).or_default().push(branch.name.as_str());
    }
    index
}

pub fn render(
    commits: &[CommitNode],
    layout: &[GraphLayoutRow],
    refs_by_sha: &GraphRefIndex<'_>,
    opening_rails: &[Option<usize>],
) -> Result<String, Error> {
    if commits.is_empty() {
        return Ok(NO_COMMITS.to_owned());
    }
    let lane_bound = layout
        .iter()
        .try_fold(opening_rails.len(), |count, row| {
            count.checked_add(1)?.checked_add(row.edges.len())
        })
        .ok_or_else(|| Error::Validation { reason: INVALID_LAYOUT.to_owned() })?;
    let lane_count = match layout
        .iter()
        .flat_map(|row| {
            std::iter::once(row.lane).chain(row.edges.iter().map(|edge| edge.parent_lane))
        })
        .chain(opening_rails.len().checked_sub(1))
        .max()
        .map(|lane| lane.checked_add(1))
    {
        Some(Some(count)) if count <= lane_bound => count,
        Some(_) => return Err(Error::Validation { reason: INVALID_LAYOUT.to_owned() }),
        None => return Ok(NO_COMMITS.to_owned()),
    };
    let buffer_len = lane_count
        .checked_mul(LANE_SPACING)
        .ok_or_else(|| Error::Validation { reason: INVALID_LAYOUT.to_owned() })?;
    let mut output = String::new();
    let mut rail_end = opening_rails.to_vec();
    rail_end.resize(lane_count, None);
    for (commit, row) in commits.iter().zip(layout) {
        let mut rails = vec![' '; buffer_len];
        for (lane, end) in rail_end.iter().enumerate() {
            if end.is_some_and(|end| end >= row.row) {
                rails[lane * LANE_SPACING] = '|';
            }
        }
        rails[row.lane * LANE_SPACING] = '*';
        output.push_str(rails.iter().collect::<String>().trim_end());
        output.push(' ');
        output.push_str(&sanitize(&commit.sha.chars().take(SHORT_SHA_LEN).collect::<String>()));
        let labels: Vec<_> = refs_by_sha
            .get(commit.sha.as_str())
            .into_iter()
            .flatten()
            .map(|name| sanitize(name))
            .collect();
        if !labels.is_empty() {
            output.push_str(" (");
            output.push_str(&labels.join(", "));
            output.push(')');
        }
        output.push(' ');
        output.push_str(&sanitize(&commit.summary));
        output.push('\n');
        for edge in &row.edges {
            let end = &mut rail_end[edge.parent_lane];
            if end.is_none_or(|known| edge.parent_row > known) {
                *end = Some(edge.parent_row);
            }
        }
        if row.edges.iter().any(|edge| edge.parent_lane != row.lane) {
            let mut connectors = vec![' '; buffer_len];
            for (lane, end) in rail_end.iter().enumerate() {
                if end.is_some_and(|end| end > row.row) {
                    connectors[lane * LANE_SPACING] = '|';
                }
            }
            for edge in &row.edges {
                let column = edge.parent_lane * LANE_SPACING;
                match edge.parent_lane.cmp(&row.lane) {
                    std::cmp::Ordering::Less => connectors[row.lane * LANE_SPACING - 1] = '/',
                    std::cmp::Ordering::Equal => connectors[column] = '|',
                    std::cmp::Ordering::Greater => connectors[column] = '\\',
                }
            }
            output.push_str(connectors.iter().collect::<String>().trim_end());
            output.push('\n');
        }
    }
    Ok(output)
}
