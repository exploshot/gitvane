use super::{sanitize, short_sha};
use shared_types::{CommitNode, GraphPage};
use std::collections::HashMap;

const NO_COMMITS: &str = "No commits.\n";
pub const MORE_COMMITS: &str = "More commits exist; --json gives the cursor for --cursor.\n";
const LABEL_SEPARATOR: &str = ", ";

pub fn render(
    page: &GraphPage,
    decorations: &HashMap<String, Vec<String>>,
    has_more: bool,
) -> String {
    if page.nodes.is_empty() {
        return NO_COMMITS.to_owned();
    }
    let mut output = String::new();
    for node in &page.nodes {
        output.push_str(&line(node, decorations));
    }
    if has_more {
        output.push_str(MORE_COMMITS);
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
