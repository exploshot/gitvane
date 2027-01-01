use super::{sanitize, short_sha};
use crate::copy;
use shared_types::{CommitMark, CommitNode, GraphPage};
use std::collections::HashMap;

const LABEL_SEPARATOR: &str = ", ";

pub fn render(
    page: &GraphPage,
    decorations: &HashMap<String, Vec<String>>,
    has_more: bool,
) -> String {
    if page.nodes.is_empty() {
        return format!("{}\n", copy::LOG_NONE);
    }
    let mut output = String::new();
    for node in &page.nodes {
        output.push_str(&line(node, page.marks.get(&node.sha), decorations));
    }
    if has_more {
        output.push_str(&format!("{}\n", copy::LOG_MORE));
    }
    output
}

pub fn mark_labels(mark: &CommitMark) -> Vec<String> {
    let mut labels = vec![copy::log_change(short_sha(&mark.change_id))];
    if !mark.working_copies.is_empty() {
        labels.push(copy::log_working_copy(mark.working_copies.join(LABEL_SEPARATOR)));
    }
    if mark.conflicted {
        labels.push(copy::COMMON_CONFLICT_2.as_str().to_owned());
    }
    labels
}

fn line(
    node: &CommitNode,
    mark: Option<&CommitMark>,
    decorations: &HashMap<String, Vec<String>>,
) -> String {
    let mut text = sanitize(&short_sha(&node.sha));
    let mut labels: Vec<String> = mark.map(mark_labels).into_iter().flatten().collect();
    labels.extend(decorations.get(&node.sha).into_iter().flatten().cloned());
    if !labels.is_empty() {
        let joined: Vec<String> = labels.iter().map(|label| sanitize(label.as_str())).collect();
        text.push_str(&format!(" ({})", joined.join(LABEL_SEPARATOR)));
    }
    text.push(' ');
    text.push_str(&sanitize(&node.summary));
    text.push('\n');
    text
}
