use git2::Repository;
use test_support::stage;

const FILE: &str = "tracked.txt";
const BASE: &str = "one\ntwo\nthree\n";
const EDITED: &str = "one\nchanged\nthree\n";

#[test]
fn committed_and_uncommitted_lines_are_unioned_in_base_coordinates() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    crate::common::write_file(directory.path(), FILE, BASE);
    stage(&repo, FILE);
    let base = crate::common::commit_all(&repo, "base", None);
    crate::common::write_file(directory.path(), FILE, EDITED);
    stage(&repo, FILE);
    crate::common::commit_all(&repo, "commit", Some(base));
    crate::common::write_file(directory.path(), "untracked.txt", "new\n");
    let git_engine::BoundedChangedRanges::Complete { files: result, .. } =
        git_engine::changed_ranges_bounded(
            directory.path().to_str().unwrap(),
            &base.to_string(),
            usize::MAX,
        )
        .unwrap()
    else {
        panic!("unbounded overlap result was truncated");
    };
    assert!(!result.files.is_empty());
    assert_eq!(result.files.len(), 2);
    let tracked = result.files.iter().find(|file| file.path == FILE).unwrap();
    assert!(!tracked.ranges.is_empty());
    assert_eq!(tracked.ranges[0].start, 2);
    assert_eq!(tracked.ranges[0].end, 3);
    assert!(result.files.iter().any(|file| file.path == "untracked.txt"));
}
