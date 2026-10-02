use crate::common;

use std::path::{Path, PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{MAX_PATCH_BYTES, apply_patch};
use git2::{DiffFormat, Repository};
use shared_errors::Error;
use shared_types::PatchApplyRequest;

const ALPHA: &str = "alpha.txt";
const BETA: &str = "beta.txt";
const GAMMA: &str = "gamma.txt";
const ALPHA_BASE: &str = "alpha one\nalpha two\nalpha three\n";
const ALPHA_PATCHED: &str = "alpha one\nalpha patched\nalpha three\n";
const ALPHA_LOCAL: &str = "alpha one\nalpha local edit\nalpha three\n";
const BETA_BASE: &str = "beta one\nbeta two\nbeta three\n";
const BETA_PATCHED: &str = "beta one\nbeta patched\nbeta three\n";
const GAMMA_BASE: &str = "gamma one\ngamma two\ngamma three\n";
const GAMMA_PATCHED: &str = "gamma one\ngamma patched\ngamma three\n";
const SEED_MESSAGE: &str = "seed";
const DIFF_HEADER: &str = "diff --git ";
const OVERSIZE_FILLER: &str = "a";
const OVERSIZE_MARGIN: usize = 1;
const CONTEXT_ORIGINS: [char; 3] = ['+', '-', ' '];

const TRAVERSAL_TARGET: &str = "../ngg-patch-traversal-probe.txt";
const GIT_HOOK_TARGET: &str = ".git/hooks/pre-commit";
const SYMLINK_TARGET: &str = "escape-link";
#[cfg(unix)]
const DANGLING_LINK: &str = "dangling-link";
#[cfg(unix)]
const DANGLING_PROBE: &str = "ngg-patch-dangling-probe.txt";
#[cfg(unix)]
const PARENT_COMPONENT: &str = "..";

const MALFORMED_PATCH: &str = "this text is not a unified diff\nnor is this line\n";

const TRAVERSAL_PATCH: &str = "diff --git a/../ngg-patch-traversal-probe.txt \
b/../ngg-patch-traversal-probe.txt\n\
new file mode 100644\n\
--- /dev/null\n\
+++ b/../ngg-patch-traversal-probe.txt\n\
@@ -0,0 +1 @@\n\
+injected\n";

const GIT_DIRECTORY_PATCH: &str = "diff --git a/.git/hooks/pre-commit b/.git/hooks/pre-commit\n\
new file mode 100644\n\
--- /dev/null\n\
+++ b/.git/hooks/pre-commit\n\
@@ -0,0 +1 @@\n\
+injected\n";

const SYMLINK_PATCH: &str = "diff --git a/escape-link b/escape-link\n\
new file mode 120000\n\
--- /dev/null\n\
+++ b/escape-link\n\
@@ -0,0 +1 @@\n\
+../ngg-patch-traversal-probe.txt\n";

#[cfg(unix)]
const DANGLING_LINK_PATCH: &str = "diff --git a/dangling-link b/dangling-link\n\
new file mode 100644\n\
--- /dev/null\n\
+++ b/dangling-link\n\
@@ -0,0 +1 @@\n\
+injected\n";

struct Scratch {
    path: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch(name: &str, files: &[(&str, &str)]) -> Scratch {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");
    let mut index = repo.index().expect("index must be readable");
    for (relative, content) in files.iter().copied() {
        write_file(&path, relative, content);
        index.add_path(Path::new(relative)).expect("seed file must be stageable");
    }
    index.write().expect("index must be writable");
    drop(index);
    commit_all(&repo, SEED_MESSAGE, None);
    let canonical = path.canonicalize().expect("scratch path must be canonicalizable");
    Scratch { path: canonical }
}

fn repo_argument(scratch: &Scratch) -> &str {
    scratch.path.to_str().expect("scratch path must be valid utf8")
}

fn read_file(scratch: &Scratch, relative: &str) -> String {
    std::fs::read_to_string(scratch.path.join(relative)).expect("workdir file must be readable")
}

fn patch_from_workdir(scratch: &Scratch) -> String {
    let repo = Repository::open(&scratch.path).expect("repository must be openable");
    let tree =
        repo.head().expect("HEAD must resolve").peel_to_tree().expect("HEAD must peel to a tree");
    let diff =
        repo.diff_tree_to_workdir(Some(&tree), None).expect("workdir diff must be computable");
    let mut buffer: Vec<u8> = Vec::new();
    diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
        if CONTEXT_ORIGINS.contains(&line.origin()) {
            buffer.push(line.origin() as u8);
        }
        buffer.extend_from_slice(line.content());
        true
    })
    .expect("patch must be printable");
    String::from_utf8(buffer).expect("patch text must be valid utf8")
}

fn delta_header_count(patch_text: &str) -> usize {
    patch_text.matches(DIFF_HEADER).count()
}

fn request(patch_text: &str) -> PatchApplyRequest {
    PatchApplyRequest { patch_text: patch_text.to_string() }
}

#[test]
fn clean_patch_applies_and_reports_the_touched_path() {
    let scratch = scratch("patch-clean", &[(ALPHA, ALPHA_BASE)]);
    write_file(&scratch.path, ALPHA, ALPHA_PATCHED);
    let patch_text = patch_from_workdir(&scratch);
    write_file(&scratch.path, ALPHA, ALPHA_BASE);

    let deltas = delta_header_count(&patch_text);
    assert!(deltas > 0, "generated patch must describe at least one delta");

    let outcome =
        apply_patch(repo_argument(&scratch), request(&patch_text)).expect("clean patch must apply");

    assert_eq!(outcome.applied_paths.len(), deltas);
    assert_eq!(outcome.applied_paths, vec![ALPHA.to_string()]);
    assert!(outcome.conflicted_paths.is_empty());
    assert!(outcome.skipped_paths.is_empty());
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_PATCHED);
}

#[test]
fn multi_file_patch_reports_exact_outcome_vectors() {
    let scratch =
        scratch("patch-multi", &[(ALPHA, ALPHA_BASE), (BETA, BETA_BASE), (GAMMA, GAMMA_BASE)]);
    write_file(&scratch.path, ALPHA, ALPHA_PATCHED);
    write_file(&scratch.path, BETA, BETA_PATCHED);
    write_file(&scratch.path, GAMMA, GAMMA_PATCHED);
    let patch_text = patch_from_workdir(&scratch);
    write_file(&scratch.path, ALPHA, ALPHA_BASE);
    write_file(&scratch.path, BETA, BETA_BASE);
    write_file(&scratch.path, GAMMA, GAMMA_BASE);

    let deltas = delta_header_count(&patch_text);
    assert!(deltas > 1, "generated patch must describe several deltas");

    let outcome = apply_patch(repo_argument(&scratch), request(&patch_text))
        .expect("multi-file patch must apply");

    assert_eq!(outcome.applied_paths.len(), deltas);
    assert_eq!(outcome.applied_paths, vec![ALPHA.to_string(), BETA.to_string(), GAMMA.to_string()]);
    assert!(outcome.conflicted_paths.is_empty());
    assert!(outcome.skipped_paths.is_empty());
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_PATCHED);
    assert_eq!(read_file(&scratch, BETA), BETA_PATCHED);
    assert_eq!(read_file(&scratch, GAMMA), GAMMA_PATCHED);
}

#[test]
fn locally_modified_file_conflicts_with_the_patch() {
    let scratch = scratch("patch-conflict", &[(ALPHA, ALPHA_BASE)]);
    write_file(&scratch.path, ALPHA, ALPHA_PATCHED);
    let patch_text = patch_from_workdir(&scratch);
    write_file(&scratch.path, ALPHA, ALPHA_LOCAL);

    let deltas = delta_header_count(&patch_text);
    assert!(deltas > 0, "generated patch must describe at least one delta");

    let failure = apply_patch(repo_argument(&scratch), request(&patch_text))
        .expect_err("patch must not apply over a local modification");

    match failure {
        Error::PatchConflict { paths } => {
            assert!(!paths.is_empty(), "conflict must name the offending path");
            assert_eq!(paths, vec![ALPHA.to_string()]);
        }
        other => panic!("expected a patch conflict, got {other:?}"),
    }
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_LOCAL);
}

#[test]
fn malformed_patch_is_refused() {
    let scratch = scratch("patch-malformed", &[(ALPHA, ALPHA_BASE)]);

    let failure = apply_patch(repo_argument(&scratch), request(MALFORMED_PATCH))
        .expect_err("malformed patch text must be refused");

    assert!(
        matches!(failure, Error::PatchRejected { .. }),
        "expected a typed rejection, got {failure:?}"
    );
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_BASE);
}

#[test]
fn parent_directory_patch_is_refused() {
    let scratch = scratch("patch-traversal", &[(ALPHA, ALPHA_BASE)]);
    assert!(delta_header_count(TRAVERSAL_PATCH) > 0);
    let escaped = scratch.path.join(TRAVERSAL_TARGET);

    let failure = apply_patch(repo_argument(&scratch), request(TRAVERSAL_PATCH))
        .expect_err("a patch escaping the working directory must be refused");

    match failure {
        Error::PatchPathRefused { path, .. } => assert_eq!(path, TRAVERSAL_TARGET),
        other => panic!("expected a refused patch path, got {other:?}"),
    }
    assert!(!escaped.exists(), "no file may be written outside the working directory");
}

#[test]
fn git_directory_patch_is_refused() {
    let scratch = scratch("patch-gitdir", &[(ALPHA, ALPHA_BASE)]);
    assert!(delta_header_count(GIT_DIRECTORY_PATCH) > 0);
    let hook = scratch.path.join(GIT_HOOK_TARGET);

    let failure = apply_patch(repo_argument(&scratch), request(GIT_DIRECTORY_PATCH))
        .expect_err("a patch targeting the git directory must be refused");

    match failure {
        Error::PatchPathRefused { path, .. } => assert_eq!(path, GIT_HOOK_TARGET),
        other => panic!("expected a refused patch path, got {other:?}"),
    }
    assert!(!hook.exists(), "no file may be written into the git directory");
}

#[test]
fn symbolic_link_patch_is_refused() {
    let scratch = scratch("patch-symlink", &[(ALPHA, ALPHA_BASE)]);
    assert!(delta_header_count(SYMLINK_PATCH) > 0);
    let link = scratch.path.join(SYMLINK_TARGET);

    let failure = apply_patch(repo_argument(&scratch), request(SYMLINK_PATCH))
        .expect_err("a patch planting a symbolic link must be refused");

    match failure {
        Error::PatchPathRefused { path, .. } => assert_eq!(path, SYMLINK_TARGET),
        other => panic!("expected a refused patch path, got {other:?}"),
    }
    assert!(!link.exists(), "no symbolic link may be planted by a patch");
}

#[cfg(unix)]
#[test]
fn dangling_symbolic_link_patch_is_refused() {
    let scratch = scratch("patch-dangling-symlink", &[(ALPHA, ALPHA_BASE)]);
    assert!(delta_header_count(DANGLING_LINK_PATCH) > 0);
    let link = scratch.path.join(DANGLING_LINK);
    let probe = scratch.path.join(PARENT_COMPONENT).join(DANGLING_PROBE);
    let _ = std::fs::remove_file(&probe);
    std::os::unix::fs::symlink(Path::new(PARENT_COMPONENT).join(DANGLING_PROBE), &link)
        .expect("the dangling link must be creatable");

    assert!(
        std::fs::symlink_metadata(&link)
            .expect("the fixture link must be present")
            .file_type()
            .is_symlink(),
        "the fixture must be a symbolic link for this test to mean anything"
    );
    assert!(
        !link.exists(),
        "the fixture link must dangle for this test to mean anything, because a dangling \
         link is exactly what the ancestor walk used to step over"
    );

    let failure = apply_patch(repo_argument(&scratch), request(DANGLING_LINK_PATCH))
        .expect_err("a patch targeting a dangling symbolic link must be refused");

    match failure {
        Error::PatchPathRefused { path, .. } => assert_eq!(path, DANGLING_LINK),
        other => panic!("expected a refused patch path, got {other:?}"),
    }
    assert!(!probe.exists(), "no file may be written through a dangling symbolic link");
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_BASE);
}

#[test]
fn oversized_patch_is_refused() {
    let scratch = scratch("patch-oversized", &[(ALPHA, ALPHA_BASE)]);
    let patch_text = OVERSIZE_FILLER.repeat(MAX_PATCH_BYTES + OVERSIZE_MARGIN);
    assert!(patch_text.len() > MAX_PATCH_BYTES);

    let failure = apply_patch(repo_argument(&scratch), request(&patch_text))
        .expect_err("an oversized patch must be refused");

    assert!(
        matches!(failure, Error::PatchRejected { .. }),
        "expected a typed rejection, got {failure:?}"
    );
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_BASE);
}
