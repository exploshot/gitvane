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
            no_verify: false,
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

    fn index_entries(&self) -> Vec<(Vec<u8>, Oid, u32, u16, u16)> {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        index
            .iter()
            .map(|entry| (entry.path, entry.id, entry.mode, entry.flags, entry.flags_extended))
            .collect()
    }

    fn head_content(&self) -> Vec<u8> {
        let tree = self.repo.find_commit(self.head()).unwrap().tree().unwrap();
        let entry = tree.get_path(Path::new("file")).unwrap();
        self.repo.find_blob(entry.id()).unwrap().content().to_vec()
    }

    fn staged(&self) -> Vec<String> {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        let tree = self.repo.find_commit(self.head()).unwrap().tree().unwrap();
        let diff = self.repo.diff_tree_to_index(Some(&tree), Some(&index), None).unwrap();
        diff.deltas()
            .map(|delta| {
                let path = delta.new_file().path().unwrap().to_str().unwrap();
                format!("{:?} {path}", delta.status())
            })
            .collect()
    }

    fn undo(&self) -> shared_errors::Result<shared_types::UndoOutcome> {
        git_engine::apply_undo(
            self.path(),
            &shared_types::UndoRequest {
                entry_id: None,
                expected_entry_oid: None,
                confirm_published: false,
            },
            GitEnvironmentPolicy::ScrubInherited,
        )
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
                    (
                        if metadata.is_symlink() {
                            std::fs::read_link(&path)
                                .unwrap()
                                .as_os_str()
                                .as_encoded_bytes()
                                .to_vec()
                        } else {
                            std::fs::read(&path).unwrap()
                        },
                        metadata.permissions().mode(),
                    ),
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
    let ignored = fixture.root.path().join("ignored-output");
    std::fs::write(fixture.repo.path().join("info/exclude"), b"ignored-output\n").unwrap();
    std::fs::write(&ignored, b"ignored secret before listing").unwrap();
    let ignored_oid =
        Oid::hash_object(git2::ObjectType::Blob, b"ignored secret before listing").unwrap();
    let changed_oid = Oid::hash_object(git2::ObjectType::Blob, &numbered(3, true)).unwrap();
    let listing = list_split_blocks(fixture.path()).unwrap();
    assert_eq!(listing.blocks.len(), 3);
    assert!(!fixture.repo.odb().unwrap().exists(ignored_oid));
    assert!(!fixture.repo.odb().unwrap().exists(changed_oid));
    std::fs::write(&ignored, b"ignored output after listing").unwrap();
    assert_eq!(list_split_blocks(fixture.path()).unwrap(), listing);
    let before = files(fixture.root.path());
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
    for selected in [vec![1], vec![2], vec![3], vec![1, 3]] {
        let fixture = Fixture::new(&numbered(3, false));
        fixture.write(&numbered(3, true));
        git_engine::stage_file(fixture.path(), "file").unwrap();
        let before = files(fixture.root.path());
        let entries = fixture.index_entries();
        let listing = list_split_blocks(fixture.path()).unwrap();
        assert_eq!(listing.blocks.len(), 3);
        let outcome = fixture.create(&fixture.request(vec![selected.clone()])).unwrap();
        assert_eq!(outcome.commits.len(), 1);
        assert!(outcome.stopped.is_none(), "{outcome:?}");
        assert_eq!(
            outcome.rest,
            listing
                .blocks
                .iter()
                .filter(|block| !selected.contains(&block.number))
                .map(|block| block.number)
                .collect::<Vec<_>>()
        );
        assert_eq!(fixture.index_content(), numbered(3, true));
        assert_eq!(files(fixture.root.path()), before);
        let mut refreshed = fixture.repo.index().unwrap();
        refreshed.read(true).unwrap();
        let mut entry = refreshed.get_path(Path::new("file"), 0).unwrap();
        entry.mtime = git2::IndexTime::new(1, 0);
        refreshed.add(&entry).unwrap();
        refreshed.write().unwrap();
        git_engine::apply_undo(
            fixture.path(),
            &shared_types::UndoRequest {
                entry_id: Some(outcome.recovery_entry_id),
                expected_entry_oid: None,
                confirm_published: false,
            },
            GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        assert_eq!(fixture.head(), fixture.head);
        assert_eq!(fixture.index_entries(), entries);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_refuses_partly_staged_paths_without_touching_head_index_or_files() {
    for case in 0..4 {
        let fixture = Fixture::new(&numbered(3, false));
        fixture.write(b"only staged content\n");
        git_engine::stage_file(fixture.path(), "file").unwrap();
        match case {
            0 => fixture.write(&numbered(3, false)),
            1 => fixture.write(&numbered(3, true)),
            2 => std::fs::remove_file(fixture.root.path().join("file")).unwrap(),
            3 => {
                fixture.write(&numbered(3, false));
                let mut index = fixture.repo.index().unwrap();
                index.remove_path(Path::new("file")).unwrap();
                index.write().unwrap();
            }
            _ => unreachable!(),
        }
        let before = files(fixture.root.path());
        let index = fixture.index_bytes();
        let error = list_split_blocks(fixture.path()).unwrap_err().to_string();
        assert!(error.contains("partly staged: file"), "{error}");
        assert_eq!(fixture.head(), fixture.head);
        assert_eq!(fixture.index_bytes(), index);
        assert_eq!(files(fixture.root.path()), before);
    }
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
        let error = fixture.create(&request).unwrap_err().to_string();
        let reason = match case {
            0 | 2 => "appears twice",
            1 => "unknown split block number",
            3 | 4 => "requires a message and blocks",
            5 | 6 => "fingerprint differs",
            _ => unreachable!(),
        };
        assert!(error.contains(reason), "{error}");
        assert_eq!(fixture.head(), fixture.head);
        assert_eq!(fixture.index_bytes(), index);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_keeps_first_commit_and_leaves_the_rest_unstaged_when_second_hook_fails() {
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
    assert_eq!(fixture.index_content(), fixture.head_content());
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
    assert_eq!(outcome.stopped.as_ref().unwrap().commit_number, 2);
    assert!(outcome.hook_changed_files);
    assert_eq!(outcome.hook_changed_paths, vec!["file"]);
    assert_eq!(fixture.index_content(), fixture.head_content());
    assert_eq!(files(fixture.root.path()), expected);
}

#[test]
fn split_keeps_finished_commits_when_hooks_change_the_tree_and_reports_file_edits() {
    for edit in [false, true] {
        let fixture = Fixture::new(&numbered(3, false));
        fixture.write(&numbered(3, true));
        fixture.hook(
            "pre-commit",
            if edit { "printf 'hook edit\\n' > file; git add -- file" } else { "git add -- file" },
        );
        let mut expected = files(fixture.root.path());
        if edit {
            expected.get_mut(Path::new("file")).unwrap().0 = b"hook edit\n".to_vec();
        }
        let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]])).unwrap();
        assert_eq!(outcome.commits.len(), 1);
        assert_eq!(fixture.head().to_string(), outcome.commits[0].commit_oid);
        assert!(outcome.stopped.as_ref().unwrap().detail.contains("changed the planned tree"));
        assert_eq!(outcome.hook_changed_files, edit);
        assert_eq!(outcome.hook_changed_paths, if edit { vec!["file"] } else { vec![] });
        assert_eq!(fixture.index_content(), fixture.head_content());
        assert_eq!(files(fixture.root.path()), expected);
    }
}

#[test]
fn split_signing_failure_returns_a_stopped_result_and_leaves_unstaged_blocks_unstaged() {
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
    assert_eq!(fixture.index_content(), fixture.head_content());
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
        let expected = if marker == "sequencer/todo" { "is still open" } else { "no active merge" };
        let refusal = fixture.create(&request).unwrap_err().to_string();
        assert!(refusal.contains(expected), "{marker}: {refusal}");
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
    assert!(fixture.create(&request).unwrap_err().to_string().contains("no index conflicts"));
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_bytes(), index);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_keeps_finished_commits_when_a_successful_hook_changes_working_files() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("post-commit", "printf 'hook edit\\n' > file");
    let mut expected = files(fixture.root.path());
    expected.get_mut(Path::new("file")).unwrap().0 = b"hook edit\n".to_vec();
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2], vec![3]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    assert_eq!(fixture.head().to_string(), outcome.commits[0].commit_oid);
    assert!(outcome.stopped.as_ref().unwrap().detail.contains("hook changed working files"));
    assert_eq!(outcome.hook_changed_paths, vec!["file"]);
    assert_eq!(files(fixture.root.path()), expected);
}

#[test]
fn split_checkpoint_failure_keeps_finished_commits_and_a_recoverable_original_index() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    let before = files(fixture.root.path());
    let index = fixture.index_bytes();
    let entries = fixture.index_entries();
    fixture
        .hook("pre-commit", "test -n \"$(git for-each-ref --format='%(refname)' refs/ngg/undo/)\"");
    let checkpoints = std::cell::Cell::new(0);
    let outcome = create_split_commits(
        fixture.path(),
        &fixture.request(vec![vec![1], vec![2], vec![3]]),
        GitEnvironmentPolicy::ScrubInherited,
        &|| {
            let calls = checkpoints.get() + 1;
            checkpoints.set(calls);
            if fixture.head() != fixture.head {
                Err(shared_errors::Error::Validation { reason: "checkpoint refused".to_owned() })
            } else {
                assert_eq!(fixture.index_entries(), entries);
                Ok(())
            }
        },
    )
    .unwrap();
    assert_eq!(outcome.commits.len(), 1);
    assert!(outcome.stopped.as_ref().unwrap().detail.contains("checkpoint refused"));
    let recovery = fixture
        .repo
        .find_reference(&format!("refs/ngg/undo/{}", outcome.recovery_entry_id))
        .unwrap()
        .peel_to_commit()
        .unwrap();
    let tree = recovery.tree().unwrap();
    let saved = tree.get_path(Path::new("index-before")).unwrap();
    assert_eq!(fixture.repo.find_blob(saved.id()).unwrap().content(), index);
    let undo = git_engine::apply_undo(
        fixture.path(),
        &shared_types::UndoRequest {
            entry_id: Some(outcome.recovery_entry_id),
            expected_entry_oid: None,
            confirm_published: false,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_entries(), entries);
    assert_eq!(files(fixture.root.path()), before);
    git_engine::apply_redo(fixture.path(), &undo.opposite, GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(fixture.head().to_string(), outcome.commits[0].commit_oid);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn a_crash_between_two_commits_leaves_one_undo_step_that_restores_the_start() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    let before = files(fixture.root.path());
    let entries = fixture.index_entries();
    let request = fixture.request(vec![vec![1], vec![2], vec![3]]);
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        create_split_commits(
            fixture.path(),
            &request,
            GitEnvironmentPolicy::ScrubInherited,
            &|| {
                assert_eq!(fixture.head(), fixture.head, "crash");
                Ok(())
            },
        )
    }));
    assert!(crashed.is_err());
    assert_ne!(fixture.head(), fixture.head);
    let listing = git_engine::list_undo_steps(fixture.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].status, shared_types::UndoStepStatus::Applied);
    git_engine::apply_undo(
        fixture.path(),
        &shared_types::UndoRequest {
            entry_id: Some(listing.entries[0].entry_id.clone()),
            expected_entry_oid: None,
            confirm_published: false,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_entries(), entries);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_skips_commit_hooks_only_when_asked() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("pre-commit", "exit 1");
    let mut request = fixture.request(vec![vec![1], vec![2]]);
    request.no_verify = true;
    let outcome = fixture.create(&request).unwrap();
    assert!(outcome.stopped.is_none());
    assert_eq!(outcome.commits.len(), 2);
}

#[test]
fn a_crash_before_the_first_commit_is_undone_in_one_step() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    let before = files(fixture.root.path());
    let index = fixture.index_bytes();
    let entries = fixture.index_entries();
    let saved = tempfile::tempdir().unwrap();
    let undo = fixture.repo.path().join("refs/ngg/undo");
    let index_path = fixture.repo.path().join("index");
    fixture.hook(
        "pre-commit",
        &format!(
            "cp {}/* {}/\ncp {} {}/../$(basename {}).index\nexit 1",
            undo.display(),
            saved.path().display(),
            index_path.display(),
            saved.path().display(),
            saved.path().display(),
        ),
    );
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2]])).unwrap();
    assert!(outcome.commits.is_empty());
    let crashed_index = saved.path().with_extension("index");
    assert_ne!(std::fs::read(&crashed_index).unwrap(), index);
    std::fs::rename(crashed_index, index_path).unwrap();
    let mut restored = 0;
    for entry in std::fs::read_dir(saved.path()).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), undo.join(entry.file_name())).unwrap();
        restored += 1;
    }
    assert_eq!(restored, 1);
    let listing = git_engine::list_undo_steps(fixture.path()).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].status, shared_types::UndoStepStatus::Applied);
    git_engine::apply_undo(
        fixture.path(),
        &shared_types::UndoRequest {
            entry_id: Some(listing.entries[0].entry_id.clone()),
            expected_entry_oid: Some(listing.entries[0].expected_entry_oid.clone()),
            confirm_published: false,
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_entries(), entries);
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn a_file_added_by_a_hook_stays_committed_and_in_the_index() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("pre-commit", "echo made > generated; git add -- generated");
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    assert_eq!(outcome.rest, vec![2, 3]);
    assert_eq!(fixture.staged(), Vec::<String>::new());
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("generated"), 0).is_some());
}

#[test]
fn open_blocks_are_staged_again_only_for_paths_staged_before() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    for name in ["staged", "secret"] {
        std::fs::write(fixture.root.path().join(name), b"new\n").unwrap();
    }
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("staged")).unwrap();
    index.write().unwrap();
    let listing = list_split_blocks(fixture.path()).unwrap();
    let first = listing.blocks.iter().find(|block| block.path == "file").unwrap().number;
    assert_eq!(listing.blocks.len(), 5);
    let outcome = fixture.create(&fixture.request(vec![vec![first]])).unwrap();
    assert!(outcome.stopped.is_none());
    assert_eq!(outcome.rest.len(), 4);
    assert_eq!(fixture.staged(), vec!["Added staged"]);
    assert_eq!(fixture.index_content(), fixture.head_content());
}

#[test]
fn undo_works_after_a_split_that_leaves_blocks_and_an_intent_to_add_file() {
    let fixture = Fixture::new(&numbered(2, false));
    fixture.write(&numbered(2, true));
    std::fs::write(fixture.root.path().join("intent"), b"later\n").unwrap();
    git(&fixture, &["add", "--intent-to-add", "--", "intent"]);
    let entries = fixture.index_entries();
    let listing = list_split_blocks(fixture.path()).unwrap();
    assert_eq!(listing.blocks.len(), 3);
    let first = listing.blocks.iter().find(|block| block.path == "file").unwrap().number;
    let outcome = fixture.create(&fixture.request(vec![vec![first]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    fixture.undo().unwrap();
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_entries(), entries);
}

#[test]
fn split_leaves_an_index_that_someone_else_changed() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    fixture.hook("pre-commit", "echo theirs > notes; git add -- notes; exit 1");
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2]])).unwrap();
    assert!(outcome.commits.is_empty());
    assert!(outcome.stopped.is_some());
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("notes"), 0).is_some());
    assert!(fixture.undo().is_err());
}

#[test]
fn unstaging_everything_lets_a_split_with_a_left_index_be_undone() {
    let fixture = Fixture::new(&numbered(3, false));
    fixture.write(&numbered(3, true));
    git_engine::stage_file(fixture.path(), "file").unwrap();
    let index = fixture.index_content();
    fixture.hook("pre-commit", "echo theirs > notes; git add -- notes; exit 1");
    let outcome = fixture.create(&fixture.request(vec![vec![1], vec![2]])).unwrap();
    assert!(outcome.commits.is_empty());
    assert!(outcome.stopped.unwrap().detail.contains("unstage everything first"));
    assert!(fixture.undo().is_err());
    git(&fixture, &["reset", "-q"]);
    fixture.undo().unwrap();
    assert_eq!(fixture.head(), fixture.head);
    assert_eq!(fixture.index_content(), index);
}

#[test]
fn a_file_replacing_a_directory_needs_the_removal_first_or_together() {
    let fixture = Fixture::new(&numbered(1, false));
    std::fs::create_dir(fixture.root.path().join("a")).unwrap();
    std::fs::write(fixture.root.path().join("a/b"), b"inside\n").unwrap();
    git(&fixture, &["add", "--", "a/b"]);
    git(&fixture, &["commit", "-qm", "directory"]);
    std::fs::remove_dir_all(fixture.root.path().join("a")).unwrap();
    std::fs::write(fixture.root.path().join("a"), b"file\n").unwrap();
    let listing = list_split_blocks(fixture.path()).unwrap();
    let number = |path: &str| listing.blocks.iter().find(|b| b.path == path).unwrap().number;
    let head = fixture.head();
    assert!(fixture.create(&fixture.request(vec![vec![number("a")]])).is_err());
    assert_eq!(fixture.head(), head);
    let plan = vec![vec![number("a/b")], vec![number("a")]];
    let outcome = fixture.create(&fixture.request(plan)).unwrap();
    assert!(outcome.stopped.is_none(), "{:?}", outcome.stopped);
    assert_eq!(outcome.commits.len(), 2);
}

fn git(fixture: &Fixture, arguments: &[&str]) {
    let output = std::process::Command::new("git")
        .current_dir(fixture.root.path())
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn split_uses_staging_input_conversion_and_core_filemode_without_writing_files() {
    for conversion in ["autocrlf", "eol", "clean"] {
        let fixture = Fixture::new(b"a\nb\nc\nd\ne\n");
        let mut config = fixture.repo.config().unwrap();
        config.set_bool("core.filemode", false).unwrap();
        match conversion {
            "autocrlf" => config.set_str("core.autocrlf", "input").unwrap(),
            "eol" => {
                std::fs::write(fixture.root.path().join(".gitattributes"), b"file text eol=lf\n")
                    .unwrap()
            }
            "clean" => {
                std::fs::write(
                    fixture.root.path().join(".gitattributes"),
                    b"file filter=test-clean\n",
                )
                .unwrap();
                config.set_str("filter.test-clean.clean", "tr A-Z a-z").unwrap();
            }
            _ => unreachable!(),
        }
        drop(config);
        let (working, expected): (&[u8], &[u8]) = if conversion == "clean" {
            (b"X\nB\nC\nD\nY\n", b"x\nb\nc\nd\ny\n")
        } else {
            (b"x\r\nb\r\nc\r\nd\r\ny\r\n", b"x\nb\nc\nd\ny\n")
        };
        fixture.write(working);
        std::fs::set_permissions(
            fixture.root.path().join("file"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let before = files(fixture.root.path());
        let listing = list_split_blocks(fixture.path()).unwrap();
        let blocks: Vec<_> = listing.blocks.iter().filter(|block| block.path == "file").collect();
        assert_eq!(blocks.len(), 2, "{conversion}");
        assert!(blocks.iter().all(|block| block.kind == SplitBlockKind::Hunk));
        let outcome = fixture
            .create(&fixture.request(blocks.iter().map(|block| vec![block.number]).collect()))
            .unwrap();
        assert_eq!(outcome.commits.len(), 2, "{conversion}");
        assert!(outcome.stopped.is_none(), "{outcome:?}");
        let tree = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
        let entry = tree.get_path(Path::new("file")).unwrap();
        assert_eq!(entry.filemode(), 0o100644);
        assert_eq!(fixture.repo.find_blob(entry.id()).unwrap().content(), expected);
        assert_eq!(fixture.index_content(), expected);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_refuses_missing_and_failing_clean_filters_by_name_before_mutation() {
    for command in [None, Some("exit 1")] {
        let fixture = Fixture::new(b"base\n");
        std::fs::write(fixture.root.path().join(".gitattributes"), b"file filter=split-secret\n")
            .unwrap();
        if let Some(command) = command {
            fixture.repo.config().unwrap().set_str("filter.split-secret.clean", command).unwrap();
        }
        fixture.write(b"secret\n");
        let before = files(fixture.root.path());
        let index = fixture.index_bytes();
        let error = list_split_blocks(fixture.path()).unwrap_err().to_string();
        assert!(error.contains("split-secret"), "{error}");
        assert_eq!(fixture.head(), fixture.head);
        assert_eq!(fixture.index_bytes(), index);
        assert_eq!(files(fixture.root.path()), before);
    }
}

#[test]
fn split_preserves_sparse_and_assume_unchanged_entries_and_unchanged_intent_to_add() {
    let fixture = Fixture::new(&numbered(3, false));
    git(&fixture, &["sparse-checkout", "init", "--no-cone"]);
    git(&fixture, &["sparse-checkout", "set", "--no-cone", "/file"]);
    assert!(!fixture.root.path().join("sentinel").exists());
    git(&fixture, &["update-index", "--assume-unchanged", "file"]);
    std::fs::write(fixture.root.path().join("intent"), b"").unwrap();
    git(&fixture, &["add", "--intent-to-add", "--sparse", "--", "intent"]);
    std::fs::write(fixture.root.path().join("selected"), b"new file\n").unwrap();
    let before = files(fixture.root.path());
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    let preserved: Vec<_> = ["sentinel", "file", "intent"]
        .iter()
        .map(|name| {
            let entry = index.get_path(Path::new(name), 0).unwrap();
            (*name, entry.flags, entry.flags_extended, entry.id, entry.mode)
        })
        .collect();
    assert_eq!(preserved.len(), 3);
    let listing = list_split_blocks(fixture.path()).unwrap();
    assert_eq!(listing.blocks.len(), 2);
    let selected = listing.blocks.iter().find(|block| block.path == "selected").unwrap().number;
    let outcome = fixture.create(&fixture.request(vec![vec![selected]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    index.read(true).unwrap();
    for (name, flags, extended, oid, mode) in preserved {
        let entry = index.get_path(Path::new(name), 0).unwrap();
        assert_eq!(
            (entry.flags, entry.flags_extended, entry.id, entry.mode),
            (flags, extended, oid, mode),
            "{name}"
        );
    }
    assert_eq!(files(fixture.root.path()), before);
}

#[test]
fn split_refuses_unborn_heads_nested_repositories_and_directory_replacements_by_name() {
    let directory = tempfile::tempdir().unwrap();
    Repository::init(directory.path()).unwrap();
    assert!(
        list_split_blocks(directory.path().to_str().unwrap())
            .unwrap_err()
            .to_string()
            .contains("existing HEAD")
    );
    for nested in [false, true] {
        let fixture = Fixture::new(b"base\n");
        std::fs::remove_file(fixture.root.path().join("file")).unwrap();
        std::fs::create_dir(fixture.root.path().join("file")).unwrap();
        if nested {
            Repository::init(fixture.root.path().join("file")).unwrap();
        } else {
            std::fs::write(fixture.root.path().join("file/child"), b"child\n").unwrap();
        }
        let error = list_split_blocks(fixture.path()).unwrap_err().to_string();
        assert!(error.contains("file"), "{error}");
        assert!(
            error.contains(if nested { "nested repository" } else { "directory replacing" }),
            "{error}"
        );
    }
}

#[test]
fn split_stages_symlink_targets_without_filtering_or_following_them() {
    let fixture = Fixture::new(b"base\n");
    std::fs::remove_file(fixture.root.path().join("file")).unwrap();
    std::os::unix::fs::symlink("sentinel", fixture.root.path().join("file")).unwrap();
    std::fs::write(fixture.root.path().join(".gitattributes"), b"file filter=missing-driver\n")
        .unwrap();
    let before = files(fixture.root.path());
    let listing = list_split_blocks(fixture.path()).unwrap();
    let block = listing.blocks.iter().find(|block| block.path == "file").unwrap();
    let outcome = fixture.create(&fixture.request(vec![vec![block.number]])).unwrap();
    assert_eq!(outcome.commits.len(), 1);
    let tree = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    let entry = tree.get_path(Path::new("file")).unwrap();
    assert_eq!(entry.filemode(), 0o120000);
    assert_eq!(fixture.repo.find_blob(entry.id()).unwrap().content(), b"sentinel");
    assert_eq!(files(fixture.root.path()), before);
}
