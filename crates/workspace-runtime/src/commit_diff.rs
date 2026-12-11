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
