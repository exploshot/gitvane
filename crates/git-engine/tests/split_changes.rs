use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use git_engine::{GitEnvironmentPolicy, create_split_commits, list_split_blocks};
use git2::{Oid, Repository};
use shared_types::Signature;
use shared_types::split_changes::{
    MAX_SPLIT_BLOCKS, SplitBlockKind, SplitCommit, SplitCommitRequest, SplitOutcome, SplitPlan,
};

struct Fixture {
    root: tempfile::TempDir,
    repo: Repository,
    head: Oid,
}

impl Fixture {
    fn new(content: &[u8]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = Repository::init(root.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Split Fixture").unwrap();
        config.set_str("user.email", "split@example.test").unwrap();
        config.set_bool("commit.gpgsign", false).unwrap();
        config.set_bool("core.autocrlf", false).unwrap();
        config.set_bool("core.filemode", true).unwrap();
        config.set_str("core.hooksPath", repo.path().join("hooks").to_str().unwrap()).unwrap();
        drop(config);
        std::fs::write(root.path().join("file"), content).unwrap();
        std::fs::write(root.path().join("sentinel"), b"unchanged\0\xff").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("file")).unwrap();
        index.add_path(Path::new("sentinel")).unwrap();
        index.write().unwrap();
        let head = {
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let author = git2::Signature::now("Split Fixture", "split@example.test").unwrap();
            repo.commit(Some("HEAD"), &author, &author, "base", &tree, &[]).unwrap()
        };
        Self { root, repo, head }
    }

    fn path(&self) -> &str {
        self.root.path().to_str().unwrap()
    }

    fn write(&self, content: &[u8]) {
        std::fs::write(self.root.path().join("file"), content).unwrap();
    }

    fn request(&self, groups: Vec<Vec<u32>>) -> SplitCommitRequest {
        SplitCommitRequest {
            plan: SplitPlan {
                fingerprint: list_split_blocks(self.path()).unwrap().fingerprint,
                commits: groups
                    .into_iter()
                    .enumerate()
                    .map(|(index, blocks)| SplitCommit {
                        message: format!("part {}", index + 1),
                        blocks,
                    })
                    .collect(),
            },
            author: Signature {
                name: "Split Fixture".to_owned(),
                email: "split@example.test".to_owned(),
                timestamp: 1_700_000_000,
                offset_minutes: 0,
            },
        }
    }

    fn create(&self, request: &SplitCommitRequest) -> shared_errors::Result<SplitOutcome> {
        create_split_commits(self.path(), request, GitEnvironmentPolicy::ScrubInherited, &|| Ok(()))
    }

    fn head(&self) -> Oid {
        self.repo.refname_to_id("HEAD").unwrap()
    }

    fn hook(&self, name: &str, body: &str) {
        let path = self.repo.path().join("hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn index_bytes(&self) -> Vec<u8> {
        std::fs::read(self.repo.path().join("index")).unwrap()
    }

    fn index_content(&self) -> Vec<u8> {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        let entry = index.get_path(Path::new("file"), 0).unwrap();
        self.repo.find_blob(entry.id).unwrap().content().to_vec()
    }
}

type Files = BTreeMap<PathBuf, (Vec<u8>, u32)>;

fn files(root: &Path) -> Files {
    fn visit(root: &Path, directory: &Path, output: &mut Files) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                visit(root, &path, output);
            } else {
                output.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    (std::fs::read(&path).unwrap(), metadata.permissions().mode()),
                );
            }
        }
    }
    let mut output = BTreeMap::new();
    visit(root, root, &mut output);
    assert!(!output.is_empty());
    output
}

fn numbered(count: usize, changed: bool) -> Vec<u8> {
    (0..count * 3)
        .map(|index| {
            if changed && index % 3 == 1 {
                format!("changed {index}\n")
            } else {
                format!("line {index}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

#[test]
fn split_one_file_into_three_commits_in_arbitrary_block_order() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    let before = files(fixture.root.path());
    let listing = list_split_blocks(fixture.path()).unwrap();
    assert_eq!(listing.blocks.len(), 3);
    assert_eq!(list_split_blocks(fixture.path()).unwrap(), listing);
    let result = fixture.create(&fixture.request(vec![vec![3], vec![1], vec![2]])).unwrap();
    assert_eq!(result.commits.len(), 3);
    assert!(result.stopped.is_none());
    assert!(result.rest.is_empty());
    assert!(!result.hook_changed_files);
    let mut previous = fixture.head;
    for (position, commit) in result.commits.iter().enumerate() {
        let commit = fixture.repo.find_commit(Oid::from_str(&commit.commit_oid).unwrap()).unwrap();
        assert_eq!(commit.parent_id(0).unwrap(), previous);
        let tree = commit.tree().unwrap();
        let content =
            fixture.repo.find_blob(tree.get_path(Path::new("file")).unwrap().id()).unwrap();
        let text = std::str::from_utf8(content.content()).unwrap();
        assert_eq!(text.lines().filter(|line| line.starts_with("changed")).count(), position + 1);
        assert!(text.contains("changed 7\n"));
        previous = commit.id();
    }
    assert_eq!(fixture.head(), previous);
    assert_eq!(fixture.index_content(), numbered(3, true));
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_includes_index_and_worktree_changes_and_stages_the_rest() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(
        &String::from_utf8(numbered(3, false))
            .unwrap()
            .replace("line 1\n", "staged 1\n")
            .into_bytes(),
    );
    git_engine::stage_file(fixture.path(), "file").unwrap();
    let final_content = String::from_utf8(numbered(3, false))
        .unwrap()
        .replace("line 1\n", "staged 1\n")
        .replace("line 7\n", "unstaged 7\n");
    fixture.write(final_content.as_bytes());
    let before = files(fixture.root.path());
    assert_eq!(list_split_blocks(fixture.path()).unwrap().blocks.len(), 2);
    let outcome = fixture.create(&fixture.request(vec![vec![2]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    assert_eq!(outcome.rest, vec![1]);
    assert_eq!(fixture.index_content(), final_content.as_bytes());
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let tree = head.tree().unwrap();
    let committed = fixture.repo.find_blob(tree.get_path(Path::new("file")).unwrap().id()).unwrap();
    assert!(std::str::from_utf8(committed.content()).unwrap().contains("line 1\n"));
    assert!(std::str::from_utf8(committed.content()).unwrap().contains("unstaged 7\n"));
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_whole_file_kinds_preserve_rename_delete_untracked_binary_and_mode() {
    for kind in [
        SplitBlockKind::Rename,
        SplitBlockKind::Delete,
        SplitBlockKind::Untracked,
        SplitBlockKind::Binary,
        SplitBlockKind::Mode,
    ] {
        let fixture = Fixture::new(b"original\n");
        match kind {
            SplitBlockKind::Rename => std::fs::rename(
                fixture.root.path().join("file"),
                fixture.root.path().join("renamed"),
            )
            .unwrap(),
            SplitBlockKind::Delete => {
                std::fs::remove_file(fixture.root.path().join("file")).unwrap()
            }
            SplitBlockKind::Untracked => {
                std::fs::write(fixture.root.path().join("untracked"), b"new\0\xff").unwrap()
            }
            SplitBlockKind::Binary => fixture.write(b"binary\0\xff"),
            SplitBlockKind::Mode => std::fs::set_permissions(
                fixture.root.path().join("file"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap(),
            _ => panic!("unexpected fixture kind"),
        }
        let before = files(fixture.root.path());
        let listing = list_split_blocks(fixture.path()).unwrap();
        assert_eq!(listing.blocks.len(), 1, "{kind:?}");
        assert_eq!(listing.blocks[0].kind, kind);
        let outcome = fixture.create(&fixture.request(vec![vec![1]])).unwrap();
        assert_eq!(outcome.commits.len(), 1);
        let tree = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
        match kind {
            SplitBlockKind::Rename => {
                assert!(tree.get_path(Path::new("file")).is_err());
                assert_eq!(
                    fixture
                        .repo
                        .find_blob(tree.get_path(Path::new("renamed")).unwrap().id())
                        .unwrap()
                        .content(),
                    b"original\n"
                );
            }
            SplitBlockKind::Delete => assert!(tree.get_path(Path::new("file")).is_err()),
            SplitBlockKind::Untracked => assert_eq!(
                fixture
                    .repo
                    .find_blob(tree.get_path(Path::new("untracked")).unwrap().id())
                    .unwrap()
                    .content(),
                b"new\0\xff"
            ),
            SplitBlockKind::Binary => assert_eq!(
                fixture
                    .repo
                    .find_blob(tree.get_path(Path::new("file")).unwrap().id())
                    .unwrap()
                    .content(),
                b"binary\0\xff"
            ),
            SplitBlockKind::Mode => {
                assert_eq!(tree.get_path(Path::new("file")).unwrap().filemode(), 0o100755)
            }
            _ => panic!("unexpected fixture kind"),
        }
        assert_eq!(files(fixture.root.path()), before, "{kind:?}");
    }
}

#[test]
fn split_keeps_crlf_and_unterminated_last_lines_byte_for_byte() {
    for (original, changed) in [
        (&b"a\r\nb\r\nc\r\nd\r\ne\r\n"[..], &b"A\r\nb\r\nc\r\nd\r\nE\r\n"[..]),
        (&b"a\nb\nc\nd\ne"[..], &b"A\nb\nc\nd\nE"[..]),
    ] {
        let fixture = Fixture::new(original);
        fixture.write(changed);
        let before = files(fixture.root.path());
        assert_eq!(list_split_blocks(fixture.path()).unwrap().blocks.len(), 2);
        let outcome = fixture.create(&fixture.request(vec![vec![2], vec![1]])).unwrap();
        assert_eq!(outcome.commits.len(), 2);
        assert_eq!(fixture.index_content(), changed);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_refuses_duplicate_unknown_empty_and_stale_plans_before_mutation() {
    for case in 0..7 {
        let fixture = Fixture::new(&numbered(3, false));
        fixture.write(&numbered(3, true));
        let mut request = fixture.request(vec![vec![1], vec![2]]);
        match case {
            0 => request.plan.commits[1].blocks = vec![1],
            1 => request.plan.commits[0].blocks = vec![4],
            2 => request.plan.commits[0].blocks = vec![1, 1],
            3 => request.plan.commits[0].blocks.clear(),
            4 => request.plan.commits[0].message = " \n".to_owned(),
            5 => fixture.write(b"changed after listing\n"),
            6 => {
                git_engine::stage_file(fixture.path(), "file").unwrap();
            }
            _ => panic!("unknown case"),
        }
        let before = files(fixture.root.path());
        let index = fixture.index_bytes();
        assert!(fixture.create(&request).is_err());
        assert_eq!(fixture.head(), fixture.head);
        assert_eq!(fixture.index_bytes(), index);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_keeps_first_commit_and_restages_remainder_when_second_hook_fails() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("pre-commit", "test \"$(git rev-list --count HEAD)\" -lt 2");
    let before = files(fixture.root.path());
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    assert_eq!(outcome.rest, vec![2, 3]);
    let stopped = outcome.stopped.unwrap();
    assert_eq!(stopped.commit_number, 2);
    assert_eq!(stopped.failure.code().unwrap(), "commit_hook_rejected");
    assert_eq!(fixture.head().to_string(), outcome.commits[0].commit_oid);
    assert_eq!(fixture.index_content(), numbered(3, true));
    assert!(!outcome.hook_changed_files);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_reports_file_edits_by_a_failing_hook_and_keeps_completed_commits() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("pre-commit", "if test \"$(git rev-list --count HEAD)\" -eq 2; then printf 'hook edit\\n' > file; exit 1; fi");
    let mut expected = files(fixture.root.path());
    expected.get_mut(Path::new("file")).unwrap().0 = b"hook edit\n".to_vec();
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    assert_eq!(outcome.stopped.unwrap().commit_number, 2);
    assert!(outcome.hook_changed_files);
    assert_eq!(fixture.index_content(), numbered(3, true));
    assert_eq!(files(fixture.root.path()), expected);
}

#[test]
fn split_rolls_head_and_index_back_when_a_hook_changes_a_successful_commit_tree() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("pre-commit", "git add -- file");
    let before = files(fixture.root.path());
    let index = fixture.index_bytes();
    let result = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]]));
    assert!(result.is_err());
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_bytes(), index);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_signing_failure_returns_a_stopped_result_and_stages_all_blocks() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.repo.config().unwrap().set_bool("commit.gpgsign", true).unwrap();
    fixture
        .repo
        .config()
        .unwrap()
        .set_str("gpg.program", fixture.root.path().join("missing-signer").to_str().unwrap())
        .unwrap();
    let before = files(fixture.root.path());
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]])).unwrap();
    assert!(outcome.commits.is_empty());
    assert_eq!(outcome.rest, vec![1, 2, 3]);
    assert_eq!(outcome.stopped.unwrap().commit_number, 1);
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_content(), numbered(3, true));
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_accepts_500_blocks_and_refuses_501() {
    for count in [MAX_SPLIT_BLOCKS, MAX_SPLIT_BLOCKS + 1] {
        let fixture = Fixture::new(&numbered(count, false));
        fixture.write(&numbered(count, true));
        let before = files(fixture.root.path());
        let index = fixture.index_bytes();
        let listing = list_split_blocks(fixture.path());
        if count == MAX_SPLIT_BLOCKS {
            let listing = listing.unwrap();
            assert_eq!(listing.blocks.len(), count);
            let numbers = listing.blocks.iter().map(|block| block.number).collect();
            let outcome = fixture.create(&fixture.request(vec![numbers])).unwrap();
            assert_eq!(outcome.commits.len(), 1);
            assert_eq!(fixture.index_content(), numbered(count, true));
        } else {
            assert!(listing.unwrap_err().to_string().contains("500"));
            assert_eq!(fixture.head(), fixture.head);
            assert_eq!(fixture.index_bytes(), index);
        }
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_refuses_active_operations_and_index_conflicts() {
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_START",
        "rebase-merge/head-name",
        "sequencer/todo",
    ] {
        let fixture = Fixture::new(&numbered(3, false));
        fixture.write(&numbered(3, true));
        let request = fixture.request(vec![vec![1]]);
        let path = fixture.repo.path().join(marker);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = if marker == "sequencer/todo" {
            format!("pick {} message\n", fixture.head)
        } else {
            format!("{}\n", fixture.head)
        };
        std::fs::write(path, content).unwrap();
        let before = files(fixture.root.path());
        let index = fixture.index_bytes();
        assert!(fixture.create(&request).is_err(), "{marker}");
        assert_eq!(fixture.head(), fixture.head);
        assert_eq!(fixture.index_bytes(), index);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_refuses_conflicted_index_entries_before_mutation() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    let request = fixture.request(vec![vec![1]]);
    let mut index = fixture.repo.index().unwrap();
    let mut entry = index.get_path(Path::new("file"), 0).unwrap();
    index.remove_path(Path::new("file")).unwrap();
    entry.flags = (entry.flags & !0x3000) | 0x1000;
    index.add(&entry).unwrap();
    index.write().unwrap();
    assert!(index.has_conflicts());
    let before = files(fixture.root.path());
    let index = fixture.index_bytes();
    assert!(fixture.create(&request).is_err());
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_bytes(), index);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_restores_head_and_index_when_a_successful_hook_changes_working_files() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("post-commit", "printf 'hook edit\\n' > file");
    let mut expected = files(fixture.root.path());
    expected.get_mut(Path::new("file")).unwrap().0 = b"hook edit\n".to_vec();
    let index = fixture.index_bytes();
    let result = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]]));
    assert!(result.unwrap_err().to_string().contains("hook changed working files"));
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_bytes(), index);
    assert_eq!(files(fixture.root.path()), expected);
}

#[test]
fn split_rolls_back_after_checkpoint_failure_without_writing_working_files() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    let before = files(fixture.root.path());
    let index = fixture.index_bytes();
    let checkpoints = std::cell::Cell::new(0);
    let result = create_split_commits(
        fixture.path(),
        &fixture.request(vec![vec![1], vec![2], vec![3]]),
        GitEnvironmentPolicy::ScrubInherited,
        &|| {
            let calls = checkpoints.get() + 1;
            checkpoints.set(calls);
            if calls == 3 {
                Err(shared_errors::Error::Validation { reason: "checkpoint refused".to_owned() })
            } else {
                Ok(())
            }
        },
    );
    assert!(result.is_err());
    assert_eq!(checkpoints.get(), 3);
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_bytes(), index);
    assert_eq!(files(fixture.root.path()), before);
}
