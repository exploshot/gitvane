use std::collections::{HashMap, HashSet};

use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow};

pub fn layout_commits(commits: &[CommitNode], pinned_sha: Option<&str>) -> Vec<GraphLayoutRow> {
    let window_shas: HashSet<&str> = commits.iter().map(|commit| commit.sha.as_str()).collect();
    let mut lane_occupants: Vec<Option<&str>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    let mut positions: HashMap<&str, (usize, usize)> = HashMap::with_capacity(commits.len());
    if let Some(sha) = pinned_sha.filter(|sha| window_shas.contains(sha)) {
        lane_occupants.push(Some(sha));
    }
    for (row, commit) in commits.iter().enumerate() {
        let sha = commit.sha.as_str();
        let available = lane_occupants
            .iter()
            .position(|occupant| *occupant == Some(sha))
            .or_else(|| lane_occupants.iter().position(Option::is_none));
        let lane = match available {
            Some(lane) => lane,
            None => {
                lane_occupants.push(None);
                lane_occupants.len() - 1
            }
        };
        for occupant in &mut lane_occupants {
            if *occupant == Some(sha) {
                *occupant = None;
            }
        }
        positions.insert(sha, (row, lane));
        for (parent_index, parent) in commit.parents.iter().enumerate() {
            let parent = parent.as_str();
            if !window_shas.contains(parent) {
                continue;
            }
            if parent_index == 0 {
                lane_occupants[lane] = Some(parent);
            } else if !lane_occupants.contains(&Some(parent)) {
                match lane_occupants.iter().position(Option::is_none) {
                    Some(free) => lane_occupants[free] = Some(parent),
                    None => lane_occupants.push(Some(parent)),
                }
            }
        }
        rows.push(GraphLayoutRow { sha: commit.sha.clone(), row, lane, edges: Vec::new() });
    }
    for (graph_row, commit) in rows.iter_mut().zip(commits) {
        for parent in &commit.parents {
            if let Some(&(parent_row, parent_lane)) = positions.get(parent.as_str()) {
                graph_row.edges.push(GraphLayoutEdge {
                    parent_sha: parent.clone(),
                    parent_lane,
                    parent_row,
                });
            }
        }
    }
    rows
}

pub fn layout_streamed(
    commits: &[CommitNode],
    next_sha: Option<&str>,
    row_offset: usize,
    opening_lanes: &[Option<String>],
) -> (Vec<GraphLayoutRow>, Vec<Option<String>>) {
    let mut lanes = opening_lanes.to_vec();
    let mut rows = Vec::with_capacity(commits.len());
    let mut positions = HashMap::with_capacity(commits.len());
    for (offset, commit) in commits.iter().enumerate() {
        let lane = lanes
            .iter()
            .position(|occupant| occupant.as_deref() == Some(commit.sha.as_str()))
            .or_else(|| lanes.iter().position(Option::is_none));
        let lane = match lane {
            Some(lane) => lane,
            None => {
                lanes.push(None);
                lanes.len() - 1
            }
        };
        for occupant in &mut lanes {
            if occupant.as_deref() == Some(commit.sha.as_str()) {
                *occupant = None;
            }
        }
        positions.insert(commit.sha.as_str(), (row_offset + offset, lane));
        for (parent_index, parent) in commit.parents.iter().enumerate() {
            if parent_index == 0 {
                lanes[lane] = Some(parent.clone());
            } else if !lanes.iter().any(|occupant| occupant.as_ref() == Some(parent)) {
                match lanes.iter().position(Option::is_none) {
                    Some(free) => lanes[free] = Some(parent.clone()),
                    None => lanes.push(Some(parent.clone())),
                }
            }
        }
        rows.push(GraphLayoutRow {
            sha: commit.sha.clone(),
            row: row_offset + offset,
            lane,
            edges: Vec::new(),
        });
    }
    if let Some(next) = next_sha
        && let Some(lane) = lanes.iter().position(|occupant| occupant.as_deref() == Some(next))
    {
        positions.insert(next, (row_offset + commits.len(), lane));
    }
    for (row, commit) in rows.iter_mut().zip(commits) {
        for parent in &commit.parents {
            if let Some(&(parent_row, parent_lane)) = positions.get(parent.as_str()) {
                row.edges.push(GraphLayoutEdge {
                    parent_sha: parent.clone(),
                    parent_lane,
                    parent_row,
                });
            }
        }
    }
    (rows, lanes)
}

pub fn streamed_opening_rails(
    lanes: &[Option<String>],
    nodes: &[CommitNode],
    start: usize,
    count: usize,
) -> Vec<Option<usize>> {
    lanes
        .iter()
        .map(|occupant| {
            occupant.as_ref().map(|sha| {
                let relative = match nodes.iter().position(|node| node.sha.as_str() == sha.as_str())
                {
                    Some(row) => row,
                    None => count,
                };
                start + relative
            })
        })
        .collect()
}
