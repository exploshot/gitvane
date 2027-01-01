mod fixture;

use std::path::Path;

use engine_jujutsu::{JujutsuRepository, WORKING_COPY_REVISION};
use fixture::Fixture;
use jj_lib::commit::Commit;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::rewrite::merge_commit_trees;
use pollster::block_on;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::{DiffFileStatus, DiffTarget, WorkingTreeStatus};

const ALL: usize = 100;
const OPERATION_HEADS: &str = ".jj/repo/op_heads/heads";
const STORE_TYPE: &str = ".jj/repo/store/type";
const PROGRAM_STARTERS: [&str; 7] = [
    "std::process",
    "git_subprocess",
    "GitFetch",
    "push_refs",
    "create_worktree",
    "unlink_worktree",
    ".gc(",
];

fn open(fixture: &Fixture) -> JujutsuRepository {
    let index = tempfile::tempdir().unwrap();
    JujutsuRepository::open(fixture.root(), index.path()).unwrap()
}

fn commit_on(fixture: &mut Fixture, parents: &[&Commit], tree_of: &[&Commit]) -> Commit {
    block_on(async {
        let trees = tree_of.iter().map(|commit| (*commit).clone()).collect::<Vec<_>>();
        let tree = merge_commit_trees(fixture.repo.as_ref(), &trees).await.unwrap();
        let parents = parents.iter().map(|commit| commit.id().clone()).collect();
        let mut change = fixture.repo.start_transaction();
        let commit = change.repo_mut().new_commit(parents, tree).write().await.unwrap();
        fixture.repo = change.commit("put a commit on others").await.unwrap();
        commit
    })
}

fn operation_heads(root: &Path) -> Vec<std::ffi::OsString> {
    let heads = std::fs::read_dir(root.join(OPERATION_HEADS)).unwrap();
    heads.map(|head| head.unwrap().file_name()).collect()
}

#[test]
fn history_names_changes_bookmarks_and_the_working_copy_with_and_without_a_visible_git() {
    for mut fixture in [Fixture::beside_git(), Fixture::without_visible_git()] {
        fixture.write("note", "one\n");
        let first = fixture.commit("First\n\nwhy");
        fixture.write("note", "two\n");
        let second = fixture.commit("Second");
        fixture.bookmark("main", &first);
        let repository = open(&fixture);

        let history = repository.history(0, ALL, &|| Ok(())).unwrap();
        let [current, newer, older] = history.revisions.as_slice() else {
            panic!("{history:?}");
        };
        assert!(!history.more);
        assert_eq!(current.workspaces, [repository.workspace()]);
        assert_eq!(current.commit.parents, [second.id().hex()]);
        assert_eq!(newer.change_id, second.change_id().to_string());
        assert_eq!(newer.commit.author.name, "Ada");
        assert_eq!(
            (older.commit.summary.as_str(), older.commit.body.as_deref()),
            ("First", Some("why"))
        );
        assert!(older.commit.parents.is_empty());

        let page = repository.history(1, 1, &|| Ok(())).unwrap();
        assert_eq!(page.revisions[0].commit.sha, second.id().hex());
        assert!(page.more);

        let references = repository.references(&|| Ok(())).unwrap();
        let [main] = references.as_slice() else {
            panic!("{references:?}");
        };
        assert_eq!(main.branch.full_name, "refs/heads/main");
        assert_eq!(main.branch.target_sha, first.id().hex());

        for name in ["main", &older.change_id, &older.commit.sha[..12]] {
            assert_eq!(repository.revision(name).unwrap().commit.sha, first.id().hex());
        }
        assert!(matches!(repository.revision("absent"), Err(Error::RevisionNotFound { .. })));
    }
}

#[test]
fn status_reads_the_folder_and_leaves_the_operation_log_alone() {
    let mut fixture = Fixture::beside_git();
    fixture.write("changed", "before\n");
    fixture.write("removed", "gone\n");
    fixture.write(".gitignore", "ignored\n");
    fixture.commit("Start");
    fixture.write("changed", "after\n");
    fixture.write("added", "new\n");
    fixture.write("ignored", "left out\n");
    std::fs::remove_file(fixture.root().join("removed")).unwrap();
    let heads = operation_heads(fixture.root());

    for _ in 0..2 {
        let repository = open(&fixture);
        let found = repository.status(&|| Ok(())).unwrap();
        let entries =
            found.status.entries.iter().map(|entry| (entry.path.as_str(), entry.worktree_status));
        assert_eq!(
            entries.collect::<Vec<_>>(),
            [
                ("added", WorkingTreeStatus::Added),
                ("changed", WorkingTreeStatus::Modified),
                ("removed", WorkingTreeStatus::Deleted),
            ]
        );
        assert!(found.status.jujutsu && !found.stale);

        let comparison = repository.compare(&DiffTarget::WorkdirToIndex, &|| Ok(())).unwrap();
        let files = comparison.files(&|| Ok(())).unwrap();
        let changed = files.iter().find(|file| file.path == "changed").unwrap();
        let contents = comparison.contents(&changed.summary).unwrap();
        assert_eq!(contents.before.as_deref(), Some(b"before\n".as_slice()));
        assert_eq!(contents.after.as_deref(), Some(b"after\n".as_slice()));
    }
    assert_eq!(heads.len(), 1);
    assert_eq!(operation_heads(fixture.root()), heads);
}

#[test]
fn a_whole_commit_hash_wins_over_a_bookmark_of_that_name() {
    let mut fixture = Fixture::beside_git();
    fixture.write("note", "one\n");
    let first = fixture.commit("First");
    fixture.write("note", "two\n");
    let second = fixture.commit("Second").id().hex();
    fixture.bookmark(&second, &first);
    assert_eq!(open(&fixture).revision(&second).unwrap().commit.sha, second);
}

#[test]
fn a_moved_file_is_one_rename() {
    let mut fixture = Fixture::beside_git();
    fixture.write("old", "same text\n");
    let before = fixture.commit("Start");
    std::fs::rename(fixture.root().join("old"), fixture.root().join("new")).unwrap();
    let after = fixture.commit("Move");

    let target = DiffTarget::TreeToTree { old_sha: before.id().hex(), new_sha: after.id().hex() };
    let comparison = open(&fixture).compare(&target, &|| Ok(())).unwrap();
    let files = comparison.files(&|| Ok(())).unwrap();
    let [moved] = files.as_slice() else {
        panic!("{files:?}");
    };
    assert_eq!(moved.summary.status, DiffFileStatus::Renamed);
    assert_eq!(moved.summary.old_path.as_deref(), Some("old"));
    assert_eq!(moved.summary.new_path.as_deref(), Some("new"));
}

#[test]
fn a_conflict_inside_a_commit_is_marked_and_readable() {
    let mut fixture = Fixture::beside_git();
    fixture.write("note", "start\n");
    let start = fixture.commit("Start");
    fixture.write("note", "right\n");
    let right = fixture.commit("Right");
    fixture.write("note", "left\n");
    let left = fixture.commit("Left");
    let left = commit_on(&mut fixture, &[&start], &[&left]);
    let merged = commit_on(&mut fixture, &[&left, &right], &[&left, &right]);

    let repository = open(&fixture);
    let sha = merged.id().hex();
    assert!(repository.revision(&sha).unwrap().conflicted);
    assert!(!repository.revision(WORKING_COPY_REVISION).unwrap().conflicted);
    let content = repository.file_at(&sha, "note").unwrap().unwrap();
    let text = String::from_utf8(content).unwrap();
    assert!(
        text.contains("<<<<<<<") && text.contains("left\n") && text.contains("right\n"),
        "{text}"
    );
}

#[test]
fn an_unknown_store_format_is_refused() {
    let fixture = Fixture::beside_git();
    fixture.write(STORE_TYPE, "another");
    let index = tempfile::tempdir().unwrap();
    let outcome = JujutsuRepository::open(fixture.root(), index.path());
    assert!(matches!(
        outcome.err(),
        Some(Error::Jujutsu { refusal: JujutsuRefusal::UnsupportedStore, .. })
    ));
}

#[test]
fn the_engine_names_nothing_that_starts_a_program() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = std::fs::read_dir(source).unwrap().map(|file| file.unwrap().path());
    let texts = files.map(|file| std::fs::read_to_string(file).unwrap()).collect::<Vec<_>>();
    assert!(texts.iter().any(|text| text.contains("JujutsuRepository")));
    for starter in PROGRAM_STARTERS {
        assert!(!texts.iter().any(|text| text.contains(starter)), "{starter}");
    }
}
