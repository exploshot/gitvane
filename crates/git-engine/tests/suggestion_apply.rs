use crate::common::{commit_all, scratch_repo_path, write_file};

use git2::Repository;
use shared_errors::{Error, SuggestionApplyRejection};
use shared_types::SuggestionApplyRequest;

const TRACKED: &str = "a.txt";
const ORIGINAL: &str = "one\ntwo\nthree\n";
const APPLIED: &str = "one\nTWO\nEXTRA\nthree\n";
const MISSING_HEAD: &str = "0000000000000000000000000000000000000001";

struct Fixture {
    root: std::path::PathBuf,
    repo_dir: std::path::PathBuf,
    head: String,
}

impl Fixture {
    fn new(name: &str) -> Self {
        Self::with_content(name, ORIGINAL)
    }

    fn with_content(name: &str, content: &str) -> Self {
        let root = scratch_repo_path(name);
        let repo_dir = root.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo = Repository::init(&repo_dir).unwrap();
        write_file(&repo_dir, TRACKED, content);
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new(TRACKED)).unwrap();
        index.write().unwrap();
        let head = commit_all(&repo, "initial", None).to_string();
        Fixture { root, repo_dir, head }
    }

    fn request(&self, lines: &[&str]) -> SuggestionApplyRequest {
        SuggestionApplyRequest {
            path: TRACKED.to_owned(),
            line_start: 2,
            line_end: 2,
            expected_head: self.head.clone(),
            expected_lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            replacement: vec!["TWO".to_owned(), "EXTRA".to_owned()],
        }
    }

    fn path(&self) -> &str {
        self.repo_dir.to_str().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn rejection(error: Error) -> SuggestionApplyRejection {
    match error {
        Error::SuggestionApply { reason } => reason,
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn apply_suggestion_replaces_exactly_the_anchored_lines() {
    let fixture = Fixture::new("suggestion-apply");
    git_engine::apply_suggestion(fixture.path(), &fixture.request(&["two"])).unwrap();
    assert_eq!(std::fs::read_to_string(fixture.repo_dir.join(TRACKED)).unwrap(), APPLIED);
}

#[test]
fn apply_suggestion_refuses_stale_lines_and_moved_head() {
    let fixture = Fixture::new("suggestion-refusals");
    let stale = git_engine::apply_suggestion(fixture.path(), &fixture.request(&["other"]));
    assert_eq!(rejection(stale.unwrap_err()), SuggestionApplyRejection::LinesChanged);
    let mut moved = fixture.request(&["two"]);
    moved.expected_head = MISSING_HEAD.to_owned();
    let moved = git_engine::apply_suggestion(fixture.path(), &moved);
    assert_eq!(rejection(moved.unwrap_err()), SuggestionApplyRejection::HeadMismatch);
    let mut outside = fixture.request(&["two"]);
    outside.path = "../a.txt".to_owned();
    assert!(git_engine::apply_suggestion(fixture.path(), &outside).is_err());
    assert_eq!(std::fs::read_to_string(fixture.repo_dir.join(TRACKED)).unwrap(), ORIGINAL);
}

#[test]
fn apply_suggestion_matches_raw_tab_lines() {
    let fixture = Fixture::with_content("suggestion-tab", "one\n\ttwo\nthree\n");
    git_engine::apply_suggestion(fixture.path(), &fixture.request(&["\ttwo"])).unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.repo_dir.join(TRACKED)).unwrap(),
        "one\nTWO\nEXTRA\nthree\n"
    );
    let expanded = Fixture::with_content("suggestion-tab-expanded", "one\n\ttwo\nthree\n");
    let refused = git_engine::apply_suggestion(expanded.path(), &expanded.request(&["    two"]));
    assert_eq!(rejection(refused.unwrap_err()), SuggestionApplyRejection::LinesChanged);
}

#[test]
fn apply_suggestion_keeps_crlf_line_endings() {
    let fixture = Fixture::with_content("suggestion-crlf", "one\r\ntwo\r\nthree\r\n");
    git_engine::apply_suggestion(fixture.path(), &fixture.request(&["two"])).unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.repo_dir.join(TRACKED)).unwrap(),
        "one\r\nTWO\r\nEXTRA\r\nthree\r\n"
    );
}

#[test]
fn apply_suggestion_deletes_lines_for_an_empty_replacement() {
    let fixture = Fixture::new("suggestion-delete");
    let mut request = fixture.request(&["two"]);
    request.replacement.clear();
    git_engine::apply_suggestion(fixture.path(), &request).unwrap();
    assert_eq!(std::fs::read_to_string(fixture.repo_dir.join(TRACKED)).unwrap(), "one\nthree\n");
}

#[test]
fn expanded_suggestions_use_the_replaced_lines_endings() {
    for (name, original, expected) in [
        ("suggestion-mixed-lf", "one\r\ntwo\nthree\r\n", "one\r\nTWO\nEXTRA\nTHIRD\nthree\r\n"),
        ("suggestion-mixed-crlf", "one\ntwo\r\nthree\n", "one\nTWO\r\nEXTRA\r\nTHIRD\r\nthree\n"),
        ("suggestion-no-eof", "one\r\ntwo", "one\r\nTWO\nEXTRA\nTHIRD"),
    ] {
        let fixture = Fixture::with_content(name, original);
        let mut request = fixture.request(&["two"]);
        request.replacement.push("THIRD".into());
        git_engine::apply_suggestion(fixture.path(), &request).unwrap();
        assert_eq!(std::fs::read_to_string(fixture.repo_dir.join(TRACKED)).unwrap(), expected);
    }
}
