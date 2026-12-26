use crate::common;

use std::{collections::BTreeSet, path::PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::preview_destructive_operation;
use git2::{Oid, Repository};
use shared_types::{DeletionLoss, DestructiveOperation};
use test_support::stage;

const TYPES_SOURCE: &str = include_str!("../../shared-types/src/lib.rs");
const README_FILE: &str = "README.md";
const FILE_A: &str = "alpha.txt";
const FILE_B: &str = "beta.txt";
const INITIAL_CONTENT: &str = "initial fixture\n";
const CONTENT_A: &str = "alpha content\n";
const CONTENT_B: &str = "beta content\n";
const INITIAL_MESSAGE: &str = "initial commit";
const MESSAGE_A: &str = "add alpha";
const MESSAGE_B: &str = "add beta";
const HEAD_REF: &str = "HEAD";
const FEATURE_BRANCH: &str = "feature";
const FEATURE_WORKTREE_NAME: &str = "feature-worktree";
const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";
const ORIGIN_MAIN: &str = "refs/remotes/origin/main";
const FIRST_MAINLINE_INDEX: u32 = 1;
const FILES_OVER_THE_LIMIT: usize = 11;
const LARGE_FILE_BYTES: u64 = 49 * 1024 * 1024;

struct Fixture {
    path: PathBuf,
    repo: Repository,
    base: Oid,
    middle: Oid,
    tip: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let path = scratch_repo_path(name);
        std::fs::create_dir_all(&path).expect("scratch directory must be creatable");
        let path = path.canonicalize().expect("scratch directory must be canonicalizable");
        let repo = Repository::init(&path).expect("repository must be initializable");
        write_file(&path, README_FILE, INITIAL_CONTENT);
        stage(&repo, README_FILE);
        let base = commit_all(&repo, INITIAL_MESSAGE, None);
        let middle = advance(&repo, FILE_A, CONTENT_A, MESSAGE_A);
        let tip = advance(&repo, FILE_B, CONTENT_B, MESSAGE_B);
        Self { path, repo, base, middle, tip }
    }

    fn repo_path(&self) -> &str {
        self.path.to_str().expect("scratch path must be valid UTF-8")
    }

    fn head_branch(&self) -> String {
        self.repo
            .head()
            .expect("HEAD must resolve")
            .shorthand()
            .expect("HEAD must be attached to a named branch")
            .to_string()
    }

    fn add_feature_worktree(&self) -> String {
        git_engine::add_worktree(
            self.repo_path(),
            FEATURE_WORKTREE_NAME,
            FEATURE_WORKTREE_NAME,
            FEATURE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("feature worktree must be creatable")
        .worktree
        .path
    }
}

fn advance(repo: &Repository, relative: &str, content: &str, message: &str) -> Oid {
    let workdir = repo.workdir().expect("fixture must have a working directory").to_path_buf();
    write_file(&workdir, relative, content);
    stage(repo, relative);
    let parent = repo
        .find_reference(HEAD_REF)
        .expect("HEAD must exist")
        .peel_to_commit()
        .expect("HEAD must peel to a commit")
        .id();
    commit_all(repo, message, Some(parent))
}

fn reset_hard(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::ResetHard {
        branch_name: fixture.head_branch(),
        target_oid: fixture.base.to_string(),
    }
}

fn drop_commit(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::DropCommit { commit_oid: fixture.middle.to_string() }
}

fn revert_commit(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::RevertCommit {
        commit_oid: fixture.tip.to_string(),
        mainline_parent_index: FIRST_MAINLINE_INDEX,
    }
}

fn remove_worktree_with_branch(worktree_path: &str) -> DestructiveOperation {
    DestructiveOperation::RemoveWorktreeWithBranch {
        worktree_path: worktree_path.to_string(),
        branch_name: FEATURE_BRANCH.to_string(),
    }
}

const ORPHAN_BRANCH: &str = "orphan";
const HELD_TAG: &str = "held";
const UNTRACKED_FILE: &str = "gamma.txt";
const CHANGED_CONTENT: &str = "changed\n";

fn deletion_operations(fixture: &Fixture) -> [DestructiveOperation; 4] {
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let tip = fixture.repo.find_commit(fixture.tip).unwrap();
    let orphan = fixture
        .repo
        .commit(None, &signature, &signature, ORPHAN_BRANCH, &tip.tree().unwrap(), &[&tip])
        .unwrap();
    let orphan = fixture.repo.find_commit(orphan).unwrap();
    fixture.repo.branch(ORPHAN_BRANCH, &orphan, false).unwrap();
    fixture.repo.tag_lightweight(HELD_TAG, orphan.as_object(), false).unwrap();
    write_file(&fixture.path, FILE_A, CHANGED_CONTENT);
    write_file(&fixture.path, UNTRACKED_FILE, CHANGED_CONTENT);
    let stash = Repository::open(&fixture.path)
        .unwrap()
        .stash_save(&signature, "wip", Some(git2::StashFlags::INCLUDE_UNTRACKED))
        .unwrap();
    write_file(&fixture.path, FILE_B, CHANGED_CONTENT);
    [
        DestructiveOperation::DeleteBranches {
            branch_names: vec![ORPHAN_BRANCH.to_string()],
            remote: None,
        },
        DestructiveOperation::DeleteTag { name: HELD_TAG.to_string() },
        DestructiveOperation::DropStash { oid: stash.to_string() },
        DestructiveOperation::DiscardFiles { paths: vec![FILE_B.to_string()] },
    ]
}

#[test]
fn deletion_previews_say_what_would_be_lost() {
    let fixture = Fixture::new("consequences-deletion");
    let previews = deletion_operations(&fixture).map(|operation| {
        preview_destructive_operation(fixture.repo_path(), &operation, &|| Ok(())).unwrap()
    });
    let lost = previews.each_ref().map(|preview| preview.discarded_commits.len());
    assert_eq!(lost, [0, 0, 0, 0], "the tag still holds the orphan commit");
    assert_eq!(previews[3].discarded_paths, [FILE_B]);
    assert_eq!(
        previews.map(|preview| preview.loss.unwrap()),
        [
            DeletionLoss::Branches { merged: Some(false), published: false },
            DeletionLoss::Tag { commit_reachable: Some(true) },
            DeletionLoss::Stash { files: 2, only_copy: true },
            DeletionLoss::Files { files: 1, bytes: CHANGED_CONTENT.len() as u64, unsaved: 0 },
        ]
    );
    fixture.repo.find_reference(&format!("refs/tags/{HELD_TAG}")).unwrap().delete().unwrap();
    let alone = preview_destructive_operation(
        fixture.repo_path(),
        &DestructiveOperation::DeleteBranches {
            branch_names: vec![ORPHAN_BRANCH.to_string()],
            remote: None,
        },
        &|| Ok(()),
    )
    .unwrap();
    assert_eq!(alone.discarded_commits.len(), 1);
}

#[test]
fn a_symbolic_ref_holds_nothing_and_an_unsavable_file_is_announced() {
    let fixture = Fixture::new("consequences-holders");
    deletion_operations(&fixture);
    fixture.repo.find_reference(&format!("refs/tags/{HELD_TAG}")).unwrap().delete().unwrap();
    let branch_ref = format!("refs/heads/{ORPHAN_BRANCH}");
    fixture.repo.reference_symbolic(ORIGIN_HEAD, &branch_ref, false, "stale").unwrap();
    std::fs::remove_file(fixture.path.join(FILE_B)).unwrap();
    std::os::unix::fs::symlink("/", fixture.path.join(FILE_B)).unwrap();
    let preview = |operation| {
        preview_destructive_operation(fixture.repo_path(), &operation, &|| Ok(())).unwrap()
    };
    let branch = preview(DestructiveOperation::DeleteBranches {
        branch_names: vec![ORPHAN_BRANCH.to_string()],
        remote: None,
    });
    assert_eq!(branch.discarded_commits.len(), 1);
    assert_eq!(branch.loss, Some(DeletionLoss::Branches { merged: Some(false), published: false }));
    let files = preview(DestructiveOperation::DiscardFiles { paths: vec![FILE_B.to_string()] });
    assert!(matches!(files.loss, Some(DeletionLoss::Files { files: 1, unsaved: 1, .. })));
}

#[test]
fn every_destructive_operation_variant_reaches_a_preview() {
    let fixture = Fixture::new("consequences-coverage");
    let worktree_path = fixture.add_feature_worktree();
    let operations = [
        DestructiveOperation::HistoryEdit {
            edit: shared_types::HistoryEdit::Drop { commit_oid: fixture.middle.to_string() },
        },
        rewrite_range(&fixture),
        reset_hard(&fixture),
        drop_commit(&fixture),
        revert_commit(&fixture),
        remove_worktree_with_branch(&worktree_path),
    ];

    let mut exercised = BTreeSet::new();
    for operation in &operations {
        preview_destructive_operation(fixture.repo_path(), operation, &|| Ok(()))
            .expect("every variant must dispatch to a preview");
        let value = serde_json::to_value(operation).unwrap();
        exercised.insert(value["kind"].as_str().unwrap().to_owned());
    }
    for operation in &deletion_operations(&fixture) {
        preview_destructive_operation(fixture.repo_path(), operation, &|| Ok(()))
            .expect("every variant must dispatch to a preview");
        let value = serde_json::to_value(operation).unwrap();
        exercised.insert(value["kind"].as_str().unwrap().to_owned());
    }

    assert_eq!(
        exercised.len(),
        common::enum_variant_count(TYPES_SOURCE, "DestructiveOperation"),
        "exercised variants: {exercised:?}"
    );
}

fn rewrite_range(fixture: &Fixture) -> DestructiveOperation {
    DestructiveOperation::RewriteRange {
        upstream_oid: Some(fixture.base.to_string()),
        head_oid: fixture.tip.to_string(),
    }
}

#[test]
fn a_rewrite_names_empty_and_lower_stacked_branches() {
    let fixture = Fixture::new("rewrite-stacked");
    for (name, at) in
        [("lower", fixture.middle), ("empty-child", fixture.tip), ("below", fixture.base)]
    {
        fixture.repo.branch(name, &fixture.repo.find_commit(at).unwrap(), false).unwrap();
    }
    let tagged = fixture.repo.find_object(fixture.tip, None).unwrap();
    fixture.repo.tag_lightweight("v1", &tagged, false).unwrap();
    let operation = rewrite_range(&fixture);
    let preview = preview_destructive_operation(fixture.repo_path(), &operation, &|| Ok(()))
        .expect("preview");
    assert_eq!(preview.branches_above, ["empty-child", "lower"]);
}

#[test]
fn rewrite_counts_multiple_remotes_and_ignores_missing_reference() {
    let fixture = Fixture::new("rewrite-remotes");
    for (remote, tip) in [("origin", fixture.middle), ("fork", fixture.tip)] {
        fixture.repo.remote(remote, "https://example.test/repo").unwrap();
        fixture
            .repo
            .reference(&format!("refs/remotes/{remote}/feature"), tip, true, "fixture")
            .unwrap();
    }
    fixture.repo.remote("missing", "https://example.test/repo").unwrap();
    let dangling = fixture.repo.commondir().join("refs/remotes/missing");
    std::fs::create_dir_all(&dangling).unwrap();
    std::fs::write(dangling.join("feature"), format!("{}\n", "f".repeat(40))).unwrap();
    std::fs::write(fixture.repo.commondir().join("FETCH_HEAD"), "fixture").unwrap();
    let preview =
        preview_destructive_operation(fixture.repo_path(), &rewrite_range(&fixture), &|| Ok(()))
            .unwrap();
    let warning = preview.remote_rewrite.unwrap();
    assert!(!warning.capped);
    assert!(warning.incomplete);
    assert_eq!(warning.published_commits, 2);
    assert_eq!(warning.branches.len(), 2);
    for (name, count) in [("origin/feature", 1), ("fork/feature", 2)] {
        assert_eq!(warning.branches[name], count);
    }
    assert!(warning.last_fetched_unix.is_some());
}

#[test]
fn own_rewrite_is_milder_only_outside_the_default_branch() {
    let fixture = Fixture::new("rewrite-own-default");
    let repo = &fixture.repo;
    let mut config = repo.config().unwrap();
    config.set_str("user.name", test_support::TEST_AUTHOR_NAME).unwrap();
    config.set_str("user.email", test_support::TEST_AUTHOR_EMAIL).unwrap();
    repo.remote("origin", "https://example.test/repo").unwrap();
    repo.reference("refs/remotes/origin/feature", fixture.tip, true, "fixture").unwrap();
    repo.reference("refs/remotes/origin/anchor", fixture.tip, true, "fixture").unwrap();
    repo.reference(ORIGIN_MAIN, fixture.base, true, "fixture").unwrap();
    repo.reference_symbolic(ORIGIN_HEAD, ORIGIN_MAIN, true, "fixture").unwrap();
    let head = fixture.head_branch();
    if head != "feature" {
        repo.find_branch(&head, git2::BranchType::Local).unwrap().rename("feature", true).unwrap();
    }
    let preview =
        preview_destructive_operation(fixture.repo_path(), &rewrite_range(&fixture), &|| Ok(()))
            .unwrap();
    let own = preview.remote_rewrite.unwrap();
    assert_eq!(own.published_commits, 2);
    assert!(own.own_branch);
    assert!(own.warning_text(None).contains("(2 on origin/feature, 2 on origin/anchor)"));
    assert_eq!(own.touches_default_branch, Some(false));
    repo.reference(ORIGIN_MAIN, fixture.tip, true, "fixture").unwrap();
    let preview =
        preview_destructive_operation(fixture.repo_path(), &rewrite_range(&fixture), &|| Ok(()))
            .unwrap();
    let default = preview.remote_rewrite.unwrap();
    assert_eq!(default.published_commits, own.published_commits);
    assert_eq!(default.touches_default_branch, Some(true));
    assert!(!default.own_branch);
}

#[test]
fn the_short_note_names_the_consequence_before_the_shortened_branches() {
    let rewrite = shared_types::RemoteRewrite {
        published_commits: 1,
        capped: false,
        incomplete: false,
        branches: ["origin/feature", "origin/main", "origin/release"]
            .map(|name| (name.to_owned(), 1))
            .into(),
        last_fetched_unix: None,
        touches_default_branch: Some(true),
        own_branch: false,
        rewritten_branch: Some("main".to_owned()),
    };
    assert_eq!(
        rewrite.summary_text(None),
        "Rewriting needs a remote overwrite. Default branch: revert is safer, others may have \
         this. 1 commit is already on origin/main and 2 more."
    );
}

#[test]
fn a_discard_too_large_to_save_is_announced_for_every_path() {
    use std::io::{Seek, SeekFrom, Write};

    let fixture = Fixture::new("consequences-size-limit");
    let names: Vec<String> =
        (0..FILES_OVER_THE_LIMIT).map(|index| format!("big-{index}.bin")).collect();
    for name in &names {
        write_file(&fixture.path, name, INITIAL_CONTENT);
        stage(&fixture.repo, name);
    }
    for (name, marker) in names.iter().zip(0_u8..) {
        let mut file =
            std::fs::OpenOptions::new().write(true).open(fixture.path.join(name)).unwrap();
        file.seek(SeekFrom::Start(LARGE_FILE_BYTES - 1)).unwrap();
        file.write_all(&[marker]).unwrap();
    }

    let preview = preview_destructive_operation(
        fixture.repo_path(),
        &DestructiveOperation::DiscardFiles { paths: names },
        &|| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        preview.loss,
        Some(DeletionLoss::Files {
            files: FILES_OVER_THE_LIMIT,
            unsaved: FILES_OVER_THE_LIMIT,
            ..
        })
    ));
}
