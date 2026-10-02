use super::sanitize;
use shared_types::{CommitNode, GraphPage};
use std::collections::HashMap;

const SHORT_SHA_LEN: usize = 7;
const NO_COMMITS: &str = "No commits.\n";
const NEXT_PREFIX: &str = "next ";
const LABEL_SEPARATOR: &str = ", ";

pub fn render(
    page: &GraphPage,
    decorations: &HashMap<String, Vec<String>>,
    next_cursor: Option<&str>,
) -> String {
    if page.nodes.is_empty() {
        return NO_COMMITS.to_owned();
    }
    let mut output = String::new();
    for node in &page.nodes {
        output.push_str(&line(node, decorations));
    }
    if let Some(cursor) = next_cursor {
        output.push_str(&format!("{NEXT_PREFIX}{}\n", sanitize(cursor)));
    }
    output
}

fn line(node: &CommitNode, decorations: &HashMap<String, Vec<String>>) -> String {
    let mut text = sanitize(&short_sha(&node.sha));
    if let Some(labels) = decorations.get(&node.sha) {
        let joined: Vec<String> = labels.iter().map(|label| sanitize(label.as_str())).collect();
        text.push_str(&format!(" ({})", joined.join(LABEL_SEPARATOR)));
    }
    text.push(' ');
    text.push_str(&sanitize(&node.summary));
    text.push('\n');
    text
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(SHORT_SHA_LEN).collect()
}
