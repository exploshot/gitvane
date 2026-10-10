use git2::{Repository, build::CheckoutBuilder};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const BRANCH: &str = "oversized-driver";
const OUTPUT_LINES: usize = 300;
const OUTPUT_LINE_WIDTH: usize = 1024;
const EXPECTED_MERGE_OUTPUT_LIMIT_BYTES: usize = 256 * 1024;

#[test]
fn merge_driver_stderr_is_capped() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    repo.config().unwrap().set_str("user.name", "Merge Fixture").unwrap();
    repo.config().unwrap().set_str("user.email", "merge@example.invalid").unwrap();
    std::fs::write(directory.path().join(".gitattributes"), "sample.txt merge=excessive\n")
        .unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(".gitattributes")).unwrap();
    index.write().unwrap();
    commit_file_at(&repo, "sample.txt", "base\n");
    let original_head = repo.head().unwrap().name().unwrap().to_owned();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(BRANCH, &base, false).unwrap();
    repo.set_head(&format!("refs/heads/{BRANCH}")).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file_at(&repo, "sample.txt", "theirs\n");
    repo.set_head(&original_head).unwrap();
    repo.checkout_head(Some(CheckoutBuilder::new().force())).unwrap();
    commit_file_at(&repo, "sample.txt", "ours\n");

    let driver = directory.path().join("merge-driver");
    let driver_body = format!(
        "#!/bin/sh\ncount=0\nwhile [ \"$count\" -lt {OUTPUT_LINES} ]; do\n  printf '%0{OUTPUT_LINE_WIDTH}d' 0 >&2\n  count=$((count + 1))\ndone\nexit 1\n"
    );
    std::fs::write(&driver, driver_body).unwrap();
    std::fs::set_permissions(&driver, std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.config()
        .unwrap()
        .set_str("merge.excessive.driver", &format!("'{}' %O %A %B %L %P", driver.display()))
        .unwrap();

    let result = git_engine::start_merge(
        directory.path().to_str().unwrap(),
        BRANCH,
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );

    assert!(matches!(
        result,
        Err(shared_errors::Error::OutputLimitExceeded {
            operation: "merge",
            limit: EXPECTED_MERGE_OUTPUT_LIMIT_BYTES
        })
    ));
}

fn commit_file_at(repo: &Repository, path: &str, content: &str) {
    let workdir = repo.workdir().unwrap();
    std::fs::write(workdir.join(path), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("merge fixture", "merge@example.invalid").unwrap();
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parent_refs).unwrap();
}
