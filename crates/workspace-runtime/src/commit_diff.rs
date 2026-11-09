use shared_types::DiffTarget;

pub fn commit_diff_target(sha: &str, parents: &[String]) -> DiffTarget {
    match parents.first() {
        Some(parent) => DiffTarget::TreeToTree { old_sha: parent.clone(), new_sha: sha.to_owned() },
        None => DiffTarget::EmptyTreeToTree { new_sha: sha.to_owned() },
    }
}
