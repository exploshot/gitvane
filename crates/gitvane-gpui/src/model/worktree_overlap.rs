use std::collections::{BTreeMap, BTreeSet};

use shared_types::text_safety::{bounded_line, sanitize};
use shared_types::{Worktree, WorktreeOverlapReport};

use super::describe_worktree;
use crate::copy;
use crate::theme::{WORKTREE_OVERLAP_HINT_MAX_FILES, WORKTREE_OVERLAP_NAME_MAX_CHARS};

fn safe_name(raw: &str) -> String {
    sanitize(&bounded_line(raw, WORKTREE_OVERLAP_NAME_MAX_CHARS))
}

pub fn worktree_overlap_hints(
    report: &WorktreeOverlapReport,
    worktrees: &[Worktree],
) -> BTreeMap<String, String> {
    let names: BTreeMap<&str, String> = worktrees
        .iter()
        .map(|tree| (tree.path.as_str(), safe_name(&describe_worktree(tree).name)))
        .collect();
    let mut by_owner: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    for overlap in &report.overlaps {
        let file = safe_name(&overlap.path);
        for (owner, other) in [
            (overlap.left_owner.as_str(), overlap.right_owner.as_str()),
            (overlap.right_owner.as_str(), overlap.left_owner.as_str()),
        ] {
            let other_name = match names.get(other) {
                Some(name) => name.clone(),
                None => safe_name(other),
            };
            let entry = by_owner.entry(owner.to_owned()).or_default();
            entry.0.insert(other_name);
            entry.1.insert(file.clone());
        }
    }
    by_owner
        .into_iter()
        .map(|(owner, (others, files))| {
            let hidden = files.len().saturating_sub(WORKTREE_OVERLAP_HINT_MAX_FILES);
            let shown: Vec<String> =
                files.into_iter().take(WORKTREE_OVERLAP_HINT_MAX_FILES).collect();
            let others: Vec<String> = others.into_iter().collect();
            (owner, copy::worktree_overlap_hint(&others, &shown, hidden))
        })
        .collect()
}
