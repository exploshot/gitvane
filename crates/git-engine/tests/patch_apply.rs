use crate::common;

use std::path::{Path, PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{HunkRange, apply_patch, revert_hunk};
use git2::{DiffFormat, Oid, Repository};
use shared_errors::Error;
use shared_types::PatchApplyRequest;

const ALPHA: &str = "alpha.txt";
const BETA: &str = "beta.txt";
const GAMMA: &str = "gamma.txt";
const IGNORE_FILE: &str = ".gitignore";
const ALPHA_BASE: &str = "alpha one\nalpha two\nalpha three\n";
const ALPHA_PATCHED: &str = "alpha one\nalpha patched\nalpha three\n";
const ALPHA_LOCAL: &str = "alpha one\nalpha local edit\nalpha three\n";
const BETA_BASE: &str = "beta one\nbeta two\nbeta three\n";
const BETA_PATCHED: &str = "beta one\nbeta patched\nbeta three\n";
const GAMMA_BASE: &str = "gamma one\ngamma two\ngamma three\n";
const GAMMA_PATCHED: &str = "gamma one\ngamma patched\ngamma three\n";
const SEED_MESSAGE: &str = "seed";
const DIFF_HEADER: &str = "diff --git ";
const CONTEXT_ORIGINS: [char; 3] = ['+', '-', ' '];

const TRAVERSAL_TARGET: &str = "../ngg-patch-traversal-probe.txt";
const GIT_HOOK_TARGET: &str = ".git/hooks/pre-commit";
#[cfg(unix)]
const DANGLING_LINK: &str = "dangling-link";
#[cfg(unix)]
const DANGLING_PROBE: &str = "ngg-patch-dangling-probe.txt";
#[cfg(unix)]
const PARENT_COMPONENT: &str = "..";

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

fn commit_step(scratch: &Scratch, removed: Option<&str>, added: Option<(&str, &str)>) -> String {
    let repo = Repository::open(&scratch.path).expect("repository must be openable");
    let mut index = repo.index().expect("index must be readable");
    if let Some(removed) = removed {
        std::fs::remove_file(scratch.path.join(removed)).expect("file must be removable");
        index.remove_path(Path::new(removed)).expect("entry must be removable");
    }
    if let Some((relative, content)) = added {
        write_file(&scratch.path, relative, content);
        index.add_path(Path::new(relative)).expect("file must be stageable");
    }
    index.write().expect("index must be writable");
    commit_all(&repo, SEED_MESSAGE, Some(head(&repo))).to_string()
}

fn head(repo: &Repository) -> Oid {
    repo.head().expect("HEAD must resolve").target().expect("HEAD must name a commit")
}

fn head_oid(scratch: &Scratch) -> String {
    head(&Repository::open(&scratch.path).expect("repository must be openable")).to_string()
}

const ALPHA_ADDED: HunkRange = HunkRange { old_start: 0, old_lines: 0, new_start: 1, new_lines: 3 };

#[test]
fn reverting_the_hunk_of_an_added_file_deletes_only_the_committed_content() {
    let scratch = scratch("revert-added", &[(BETA, BETA_BASE)]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, None, Some((ALPHA, ALPHA_BASE)));
    let revert = || revert_hunk(repo_argument(&scratch), Some(&old), &new, ALPHA, ALPHA_ADDED);

    let edited = format!("{ALPHA_BASE}later local line\n");
    write_file(&scratch.path, ALPHA, &edited);
    let failure = revert().expect_err("later local edits must stop the deletion");
    assert!(matches!(failure, Error::PatchConflict { .. }), "{failure:?}");
    assert_eq!(read_file(&scratch, ALPHA), edited);

    write_file(&scratch.path, ALPHA, ALPHA_BASE);
    revert().expect("an unedited added file must be reverted");
    assert!(!scratch.path.join(ALPHA).exists());
}

#[test]
fn reverting_a_hunk_of_a_renamed_file_changes_nothing() {
    let scratch = scratch("revert-renamed", &[(ALPHA, ALPHA_BASE)]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, Some(ALPHA), Some((BETA, ALPHA_PATCHED)));
    let range = HunkRange { old_start: 1, old_lines: 3, new_start: 1, new_lines: 3 };

    let failure = revert_hunk(repo_argument(&scratch), Some(&old), &new, BETA, range)
        .expect_err("a hunk of a renamed file must be refused");

    assert!(matches!(failure, Error::PatchRejected { .. }), "{failure:?}");
    assert_eq!(read_file(&scratch, BETA), ALPHA_PATCHED);
    assert!(!scratch.path.join(ALPHA).exists());
}

#[test]
fn removal_patch_keeps_a_locally_edited_file() {
    let scratch = scratch("patch-removal", &[(ALPHA, ALPHA_BASE), (BETA, BETA_BASE)]);
    std::fs::remove_file(scratch.path.join(ALPHA)).expect("file must be removable");
    let patch_text = patch_from_workdir(&scratch);
    let edited = format!("{ALPHA_BASE}later local line\n");
    write_file(&scratch.path, ALPHA, &edited);

    let failure = apply_patch(repo_argument(&scratch), request(&patch_text))
        .expect_err("a removal must account for the whole file");

    assert!(matches!(failure, Error::PatchConflict { .. }), "{failure:?}");
    assert_eq!(read_file(&scratch, ALPHA), edited);

    write_file(&scratch.path, ALPHA, ALPHA_BASE);
    apply_patch(repo_argument(&scratch), request(&patch_text))
        .expect("the removal of an unedited file must apply");
    assert!(!scratch.path.join(ALPHA).exists());
}

#[test]
fn reverting_a_deletion_keeps_the_ignored_file_at_that_path() {
    let scratch = scratch("revert-ignored", &[(ALPHA, ALPHA_BASE), (BETA, BETA_BASE)]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, Some(ALPHA), Some((IGNORE_FILE, ALPHA)));
    write_file(&scratch.path, ALPHA, ALPHA_LOCAL);
    let range = HunkRange { old_start: 1, old_lines: 3, new_start: 0, new_lines: 0 };

    let failure = revert_hunk(repo_argument(&scratch), Some(&old), &new, ALPHA, range)
        .expect_err("an ignored file must not be overwritten");

    assert!(matches!(failure, Error::PatchConflict { .. }), "{failure:?}");
    assert_eq!(read_file(&scratch, ALPHA), ALPHA_LOCAL);
}

const BLOCKER: &str = "config";
const BLOCKED: &str = "config/app.yml";
const BLOCKED_PATCH: &str = "diff --git a/config/app.yml b/config/app.yml\n\
new file mode 100644\n\
--- /dev/null\n\
+++ b/config/app.yml\n\
@@ -0,0 +1 @@\n\
+added\n";

#[test]
fn a_file_in_place_of_a_parent_directory_stops_the_patch_and_the_revert() {
    let scratch = scratch("patch-blocked-parent", &[(BLOCKED, ALPHA_BASE), (BETA, BETA_BASE)]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, Some(BLOCKED), None);
    std::fs::remove_dir(scratch.path.join(BLOCKER)).expect("empty directory must be removable");
    write_file(&scratch.path, BLOCKER, ALPHA_LOCAL);
    let range = HunkRange { old_start: 1, old_lines: 3, new_start: 0, new_lines: 0 };

    let reverted = revert_hunk(repo_argument(&scratch), Some(&old), &new, BLOCKED, range);
    let applied = apply_patch(repo_argument(&scratch), request(BLOCKED_PATCH));

    for outcome in [reverted, applied] {
        assert!(matches!(outcome, Err(Error::PatchConflict { .. })), "{outcome:?}");
    }
    assert_eq!(read_file(&scratch, BLOCKER), ALPHA_LOCAL);
}

#[test]
fn reverting_a_binary_file_preserves_local_edits_and_backs_up_the_replacement() {
    let scratch = scratch("revert-binary-file", &[(ALPHA, "old\0binary")]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, None, Some((ALPHA, "new\0binary")));
    let revert =
        || git_engine::revert_file(repo_argument(&scratch), Some(&old), &new, ALPHA, ALPHA);
    write_file(&scratch.path, ALPHA, "local\0binary");
    let failure = revert().expect_err("local binary edits must be refused");
    assert!(
        matches!(
            failure,
            Error::RevertFileRefused { reason: shared_errors::RevertFileRefusal::LocalChanges, .. }
        ),
        "{failure:?}"
    );
    assert_eq!(std::fs::read(scratch.path.join(ALPHA)).unwrap(), b"local\0binary");
    write_file(&scratch.path, ALPHA, "new\0binary");
    revert().expect("unchanged binary must revert");
    assert_eq!(std::fs::read(scratch.path.join(ALPHA)).unwrap(), b"old\0binary");
    let listing = git_engine::list_discards(repo_argument(&scratch)).unwrap();
    assert_eq!(listing.entries.len(), 1);
    git_engine::restore_discard(repo_argument(&scratch), &listing.entries[0].id).unwrap();
    assert_eq!(std::fs::read(scratch.path.join(ALPHA)).unwrap(), b"new\0binary");
}

#[test]
fn reverting_an_lfs_file_requires_the_old_object_before_writing() {
    use sha2::{Digest, Sha256};
    let pointer = |bytes: &[u8]| {
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{:x}\nsize {}\n",
            Sha256::digest(bytes),
            bytes.len()
        )
    };
    let old_pointer = pointer(b"old image");
    let new_pointer = pointer(b"new image");
    let scratch = scratch(
        "revert-lfs-file",
        &[(ALPHA, &old_pointer), (".gitattributes", "*.txt filter=lfs\n")],
    );
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, None, Some((ALPHA, &new_pointer)));
    let repo = Repository::open(&scratch.path).unwrap();
    let clean = repo.path().join("clean-lfs");
    common::script_fixture::write_executable(
        &clean,
        &format!("#!/bin/sh\ncat >/dev/null\nprintf '%s' '{}'\n", new_pointer),
    );
    let mut config = repo.config().unwrap();
    config.set_str("filter.lfs.clean", clean.to_str().unwrap()).unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    write_file(&scratch.path, ALPHA, "new image");
    let failure = git_engine::revert_file(repo_argument(&scratch), Some(&old), &new, ALPHA, ALPHA)
        .expect_err("missing old LFS content must stop the revert");
    assert!(
        matches!(
            failure,
            Error::RevertFileRefused {
                reason: shared_errors::RevertFileRefusal::LfsDownloadRequired,
                ..
            }
        ),
        "{failure:?}"
    );
    assert_eq!(read_file(&scratch, ALPHA), "new image");
}

#[cfg(unix)]
#[test]
fn reverting_an_added_file_refuses_a_symlink_directory_without_removing_its_target() {
    let outside = scratch("revert-added-link-target", &[("added.bin", "added\0binary")]);
    let scratch = scratch("revert-added-through-link", &[(ALPHA, ALPHA_BASE)]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, None, Some(("directory/added.bin", "added\0binary")));
    std::fs::remove_file(scratch.path.join("directory/added.bin")).unwrap();
    std::fs::remove_dir(scratch.path.join("directory")).unwrap();
    std::os::unix::fs::symlink(&outside.path, scratch.path.join("directory")).unwrap();
    let failure = git_engine::revert_file(
        repo_argument(&scratch),
        Some(&old),
        &new,
        "directory/added.bin",
        "directory/added.bin",
    )
    .expect_err("linked parent must be refused");
    assert!(
        matches!(
            failure,
            Error::RevertFileRefused { reason: shared_errors::RevertFileRefusal::UnsafePath, .. }
        ),
        "{failure:?}"
    );
    assert_eq!(std::fs::read(outside.path.join("added.bin")).unwrap(), b"added\0binary");
}

fn assert_revert_refused(
    outcome: Result<shared_types::DiscardCaptureOutcome, Error>,
    expected: shared_errors::RevertFileRefusal,
) {
    match outcome {
        Err(Error::RevertFileRefused { reason, .. }) => assert_eq!(reason, expected),
        other => panic!("expected {expected:?}, got {other:?}"),
    }
}

#[test]
fn reverting_a_renamed_file_restores_the_old_path_and_names_the_backup() {
    let scratch = scratch("revert-renamed-file", &[(ALPHA, "old\0binary")]);
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, Some(ALPHA), Some((GAMMA, "new\0binary")));

    let outcome =
        git_engine::revert_file(repo_argument(&scratch), Some(&old), &new, GAMMA, ALPHA).unwrap();

    assert_eq!(read_file(&scratch, ALPHA), "old\0binary");
    assert!(!scratch.path.join(GAMMA).exists());
    let listing = git_engine::list_discards(repo_argument(&scratch)).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(outcome.discard_id.as_ref(), Some(&listing.entries[0].id));
    let mut names: Vec<_> = std::fs::read_dir(&scratch.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [".git", ALPHA]);
}

#[test]
fn reverting_a_filtered_file_in_an_agent_worktree_is_refused() {
    let scratch = scratch(
        "revert-foreign-filter",
        &[(ALPHA, "old\0binary"), (".gitattributes", "*.txt filter=madeup\n")],
    );
    let old = head_oid(&scratch);
    let new = commit_step(&scratch, None, Some((ALPHA, "new\0binary")));
    let mut config = Repository::open(&scratch.path).unwrap().config().unwrap();
    config.set_str("filter.madeup.smudge", "cat").unwrap();
    std::fs::write(scratch.path.join(".git/gitvane-agent-run"), "").unwrap();

    let outcome = git_engine::revert_file(repo_argument(&scratch), Some(&old), &new, ALPHA, ALPHA);

    assert_revert_refused(outcome, shared_errors::RevertFileRefusal::UnsupportedFilter);
    assert_eq!(read_file(&scratch, ALPHA), "new\0binary");
}

#[test]
fn reverting_a_file_below_a_submodule_is_refused() {
    let below = "module/file.bin";
    let scratch = scratch("revert-below-submodule", &[(below, "old\0binary"), (BETA, BETA_BASE)]);
    let old = head_oid(&scratch);
    commit_step(&scratch, Some(below), None);
    let module = scratch.path.join("module");
    commit_all(&Repository::init(&module).unwrap(), SEED_MESSAGE, None);
    let repo = Repository::open(&scratch.path).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("module")).unwrap();
    index.write().unwrap();
    let new = commit_all(&repo, SEED_MESSAGE, Some(head(&repo))).to_string();
    std::fs::remove_dir_all(&module).unwrap();

    let outcome = git_engine::revert_file(repo_argument(&scratch), Some(&old), &new, below, below);

    assert_revert_refused(outcome, shared_errors::RevertFileRefusal::InsideRepository);
    assert!(!module.exists());
}

#[test]
fn a_failing_required_filter_leaves_every_file_of_a_patch_as_it_was() {
    let scratch = scratch(
        "patch-failing-filter",
        &[(ALPHA, "one\ntwo\n"), (BETA, "one\ntwo\n"), (".gitattributes", "*.txt filter=half\n")],
    );
    write_file(&scratch.path, ALPHA, "ONE\ntwo\n");
    write_file(&scratch.path, BETA, "ONE\ntwo\n");
    let patch = patch_from_workdir(&scratch);
    write_file(&scratch.path, ALPHA, "one\ntwo\n");
    write_file(&scratch.path, BETA, "one\ntwo\n");
    let mut config = Repository::open(&scratch.path).unwrap().config().unwrap();
    config.set_str("filter.half.clean", "cat").unwrap();
    config.set_str("filter.half.smudge", "test %f != beta.txt && cat").unwrap();
    config.set_bool("filter.half.required", true).unwrap();

    apply_patch(repo_argument(&scratch), request(&patch)).expect_err("the smudge filter fails");

    assert_eq!(read_file(&scratch, ALPHA), "one\ntwo\n");
    assert_eq!(read_file(&scratch, BETA), "one\ntwo\n");
}

#[test]
fn a_patch_without_a_mode_takes_the_mode_of_the_file_on_disk() {
    let scratch = scratch("patch-without-mode", &[(ALPHA, ALPHA_BASE)]);
    let patch = format!(
        "diff --git a/{ALPHA} b/{ALPHA}\n--- a/{ALPHA}\n+++ b/{ALPHA}\n@@ -1,3 +1,3 @@\n alpha one\n-alpha two\n+alpha patched\n alpha three\n"
    );

    apply_patch(repo_argument(&scratch), request(&patch)).expect("the patch applies");

    assert_eq!(read_file(&scratch, ALPHA), ALPHA_PATCHED);
}
