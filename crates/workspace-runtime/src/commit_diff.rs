use shared_types::DiffTarget;

pub fn commit_diff_target(sha: &str, parents: &[String]) -> DiffTarget {
    match parents.first() {
        Some(parent) => DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: sha.to_owned() },
        None => DiffTarget::EmptyTreeToTree { new_sha: sha.to_owned() },
    }
}

pub fn stash_diff_targets(
    parent_oid: &str,
    oid: &str,
    untracked_oid: Option<&str>,
) -> Vec<DiffTarget> {
    let tracked =
        DiffTarget::TreeToTree { old_sha: parent_oid.to_owned(), new_sha: oid.to_owned() };
    let untracked =
        untracked_oid.map(|new_sha| DiffTarget::EmptyTreeToTree { new_sha: new_sha.to_owned() });
    std::iter::once(tracked).chain(untracked).collect()
}

pub fn diff_path_matches(old: Option<&str>, new: Option<&str>, path: &str) -> bool {
    let requested = path.trim_end_matches('/');
    let descendant = |candidate: &str| {
        candidate.strip_prefix(requested).is_some_and(|suffix| suffix.starts_with('/'))
    };
    old.is_some_and(|old| descendant(old) || (!path.ends_with('/') && old == requested))
        || new.is_some_and(|new| descendant(new) || (!path.ends_with('/') && new == requested))
}
