use std::collections::{BTreeMap, BTreeSet};

use shared_types::Worktree;
use shared_types::text_safety::{bounded_line, sanitize};

use super::describe_worktree;
use crate::copy;
use crate::theme::{
    WORKTREE_OVERLAP_HINT_MAX_FILES, WORKTREE_OVERLAP_HINT_MAX_PARTNERS,
    WORKTREE_OVERLAP_NAME_MAX_CHARS,
};

type PartnerFiles<'a> = BTreeMap<(&'a str, &'a str), BTreeSet<String>>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeCommittedTouch {
    pub head_oid: String,
    pub base_oid: String,
    pub files: BTreeSet<String>,
}

fn safe_name(raw: &str) -> String {
    sanitize(&bounded_line(raw, WORKTREE_OVERLAP_NAME_MAX_CHARS))
}

pub fn worktree_overlap_hints(
    touched: &BTreeMap<String, BTreeSet<String>>,
    worktrees: &[Worktree],
) -> BTreeMap<String, String> {
    let named: Vec<(&str, String)> = worktrees
        .iter()
        .map(|tree| (tree.path.as_str(), safe_name(&describe_worktree(tree).name)))
        .collect();
    let mut by_file: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for (path, name) in named.iter().map(|(path, name)| (*path, name.as_str())) {
        for file in touched.get(path).into_iter().flatten() {
            by_file.entry(file.as_str()).or_default().push((path, name));
        }
    }
    let mut by_owner: BTreeMap<&str, PartnerFiles<'_>> = BTreeMap::new();
    for (&file, owners) in by_file.iter().filter(|(_, owners)| owners.len() > 1) {
        for &(owner, _) in owners {
            for &(partner, partner_name) in owners {
                if owner != partner {
                    by_owner
                        .entry(owner)
                        .or_default()
                        .entry((partner, partner_name))
                        .or_default()
                        .insert(safe_name(file));
                }
            }
        }
    }
    by_owner
        .into_iter()
        .map(|(owner, partners)| {
            let hidden_partners = partners.len().saturating_sub(WORKTREE_OVERLAP_HINT_MAX_PARTNERS);
            let lines: Vec<String> = partners
                .into_iter()
                .take(WORKTREE_OVERLAP_HINT_MAX_PARTNERS)
                .map(|((_, partner_name), files)| {
                    let hidden_files = files.len().saturating_sub(WORKTREE_OVERLAP_HINT_MAX_FILES);
                    let shown: Vec<String> =
                        files.into_iter().take(WORKTREE_OVERLAP_HINT_MAX_FILES).collect();
                    copy::worktree_overlap_partner_line(partner_name, &shown, hidden_files)
                })
                .collect();
            (owner.to_owned(), copy::worktree_overlap_hint(&lines, hidden_partners))
        })
        .collect()
}
