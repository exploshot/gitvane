use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use git2::{MergeOptions, Oid, Repository, Signature};
use tempfile::TempDir;

const FILE_MODE: i32 = 0o100644;
const CONTENT_LINES: usize = 40;
const HISTORY_COMMITS: usize = 16;
const SAMPLES: usize = 5;
const WIDTHS: [usize; 2] = [16, 128];
const SOURCE: &str = "source.txt";
const MOVED: &str = "moved.txt";
const OTHER: &str = "other.txt";

type Files = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug)]
enum Detection {
    Default,
    Enabled,
    Disabled,
}

struct Fixture {
    _directory: TempDir,
    repository: Repository,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let repository = Repository::init_bare(directory.path()).expect("fixture repository");
        Self { _directory: directory, repository }
    }

    fn tree(&self, files: &Files) -> Oid {
        assert!(!files.is_empty());
        let mut builder = self.repository.treebuilder(None).expect("tree builder");
        for (name, content) in files {
            let blob = self.repository.blob(content.as_bytes()).expect("blob");
            builder.insert(name, blob, FILE_MODE).expect("tree entry");
        }
        builder.write().expect("tree")
    }

    fn commit(&self, tree: Oid, parent: Option<Oid>) -> Oid {
        let tree = self.repository.find_tree(tree).expect("commit tree");
        let signature = Signature::now("NGG-406", "fixture@example.invalid").expect("signature");
        let parent = parent.map(|oid| self.repository.find_commit(oid).expect("parent"));
        let parents: Vec<_> = parent.iter().collect();
        self.repository
            .commit(None, &signature, &signature, "rename fixture", &tree, &parents)
            .expect("commit")
    }

    fn merge(&self, trees: [Oid; 3], detection: Detection) -> git2::Index {
        let trees = trees.map(|oid| self.repository.find_tree(oid).expect("merge tree"));
        let mut options = MergeOptions::new();
        let options = match detection {
            Detection::Default => None,
            Detection::Enabled => Some(options.find_renames(true)),
            Detection::Disabled => Some(options.find_renames(false)),
        };
        self.repository
            .merge_trees(&trees[0], &trees[1], &trees[2], options.as_deref())
            .expect("three-way merge")
    }

    fn assert_clean(&self, trees: [Oid; 3], detection: Detection, expected: Oid) {
        let mut merged = self.merge(trees, detection);
        assert!(merged.iter().count() > 0);
        assert!(!merged.has_conflicts(), "{detection:?}");
        assert_eq!(merged.write_tree_to(&self.repository).expect("merged tree"), expected);
    }
}

fn content(file: usize) -> String {
    (0..CONTENT_LINES).map(|line| format!("file {file} unique line {line}\n")).collect()
}

fn original() -> Files {
    Files::from([(SOURCE.to_string(), content(0)), (OTHER.to_string(), content(1))])
}

// see NGG-406: None already requests rename detection in vendored libgit2.
#[test]
fn default_and_explicit_detection_transport_edit_to_renamed_file() {
    let fixture = Fixture::new();
    let base = original();
    let mut ours = base.clone();
    let moved = ours.remove(SOURCE).expect("source");
    ours.insert(MOVED.to_string(), moved);
    let mut theirs = base.clone();
    theirs.insert(SOURCE.to_string(), content(0).replace("line 25", "edited line 25"));
    let expected = Files::from([
        (MOVED.to_string(), theirs[SOURCE].clone()),
        (OTHER.to_string(), base[OTHER].clone()),
    ]);
    let trees = [fixture.tree(&base), fixture.tree(&ours), fixture.tree(&theirs)];
    for detection in [Detection::Default, Detection::Enabled] {
        fixture.assert_clean(trees, detection, fixture.tree(&expected));
    }
    let disabled = fixture.merge(trees, Detection::Disabled);
    assert!(disabled.iter().count() > 0);
    assert!(disabled.has_conflicts());
}

#[test]
fn competing_renames_remain_conflicted_with_both_detection_modes() {
    let fixture = Fixture::new();
    let base = original();
    let mut ours = base.clone();
    let moved = ours.remove(SOURCE).expect("source");
    ours.insert(MOVED.to_string(), moved);
    let mut theirs = base.clone();
    let competing = theirs.remove(SOURCE).expect("source");
    theirs.insert("competing.txt".to_string(), competing);
    let trees = [fixture.tree(&base), fixture.tree(&ours), fixture.tree(&theirs)];
    let signatures: Vec<_> = [Detection::Default, Detection::Enabled]
        .into_iter()
        .map(|mode| {
            let index = fixture.merge(trees, mode);
            assert!(index.iter().count() > 0);
            assert!(index.has_conflicts());
            index
                .conflicts()
                .expect("conflicts")
                .map(|conflict| {
                    let conflict = conflict.expect("conflict entry");
                    [conflict.ancestor, conflict.our, conflict.their]
                        .map(|entry| entry.map(|entry| (entry.path, entry.id)))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(!signatures[0].is_empty());
    assert_eq!(signatures[0], signatures[1]);
    let paths: BTreeSet<_> = signatures[0]
        .iter()
        .flat_map(|conflict| conflict.iter().flatten())
        .map(|(path, _)| path.as_slice())
        .collect();
    assert_eq!(paths, BTreeSet::from([SOURCE.as_bytes(), MOVED.as_bytes(), b"competing.txt"]));
}

#[test]
fn unrelated_edit_survives_rename_with_detection_on_or_off() {
    let fixture = Fixture::new();
    let base = original();
    let mut ours = base.clone();
    let moved = ours.remove(SOURCE).expect("source");
    ours.insert(MOVED.to_string(), moved);
    let mut theirs = base.clone();
    theirs.insert(OTHER.to_string(), content(1).replace("line 25", "edited line 25"));
    let expected = Files::from([
        (MOVED.to_string(), base[SOURCE].clone()),
        (OTHER.to_string(), theirs[OTHER].clone()),
    ]);
    let trees = [fixture.tree(&base), fixture.tree(&ours), fixture.tree(&theirs)];
    for mode in [Detection::Default, Detection::Enabled, Detection::Disabled] {
        fixture.assert_clean(trees, mode, fixture.tree(&expected));
    }
}

#[test]
fn copying_a_file_does_not_move_edits_away_from_the_original() {
    let fixture = Fixture::new();
    let base = original();
    let mut ours = base.clone();
    ours.insert(MOVED.to_string(), base[SOURCE].clone());
    let mut theirs = base.clone();
    theirs.insert(SOURCE.to_string(), content(0).replace("line 25", "edited line 25"));
    let mut expected = theirs.clone();
    expected.insert(MOVED.to_string(), base[SOURCE].clone());
    let trees = [fixture.tree(&base), fixture.tree(&ours), fixture.tree(&theirs)];
    for mode in [Detection::Default, Detection::Enabled, Detection::Disabled] {
        fixture.assert_clean(trees, mode, fixture.tree(&expected));
    }
}

fn history_fixture(fixture: &Fixture, width: usize) -> ([Oid; 3], Oid) {
    let mut base: Files =
        (0..width).map(|file| (format!("source-{file}.txt"), content(file))).collect();
    let mut parent = None;
    for step in 0..HISTORY_COMMITS {
        base.insert("history.txt".to_string(), format!("unrelated history step {step}\n"));
        parent = Some(fixture.commit(fixture.tree(&base), parent));
    }
    let mut walk = fixture.repository.revwalk().expect("history walk");
    walk.push(parent.expect("history tip")).expect("walk start");
    let population =
        walk.try_fold(0usize, |count, oid| oid.map(|_| count + 1)).expect("history commit");
    assert_eq!(population, HISTORY_COMMITS);
    assert!(population > 0);
    let mut ours = Files::new();
    let mut theirs = base.clone();
    let mut expected = Files::new();
    for file in 0..width {
        let original = content(file);
        let renamed = original.replace("line 5\n", "ours line 5\n");
        let edited = original.replace("line 25\n", "theirs line 25\n");
        ours.insert(format!("moved-{file}.txt"), renamed.clone());
        theirs.insert(format!("source-{file}.txt"), edited);
        expected
            .insert(format!("moved-{file}.txt"), renamed.replace("line 25\n", "theirs line 25\n"));
    }
    for files in [&mut ours, &mut expected] {
        files.insert("history.txt".to_string(), base["history.txt"].clone());
    }
    let trees = [fixture.tree(&base), fixture.tree(&ours), fixture.tree(&theirs)];
    fixture.commit(trees[1], parent);
    fixture.commit(trees[2], parent);
    (trees, fixture.tree(&expected))
}

#[test]
fn bounded_history_preserves_both_edits_across_similar_renames() {
    let fixture = Fixture::new();
    let (trees, expected) = history_fixture(&fixture, WIDTHS[0]);
    for mode in [Detection::Default, Detection::Enabled] {
        fixture.assert_clean(trees, mode, expected);
    }
}

#[test]
#[ignore = "NGG-406: orchestrator-only bounded cost measurement"]
fn measure_rename_detection_cost() {
    for width in WIDTHS {
        let fixture = Fixture::new();
        let (trees, expected) = history_fixture(&fixture, width);
        for sample in 0..SAMPLES {
            let modes = [Detection::Default, Detection::Enabled, Detection::Disabled];
            for offset in 0..modes.len() {
                let mode = modes[(sample + offset) % modes.len()];
                let start = Instant::now();
                let mut index = fixture.merge(trees, mode);
                let elapsed = start.elapsed().as_nanos();
                assert!(index.iter().count() > 0);
                match mode {
                    Detection::Default | Detection::Enabled => {
                        assert!(!index.has_conflicts());
                        assert_eq!(
                            index.write_tree_to(&fixture.repository).expect("result"),
                            expected
                        );
                    }
                    Detection::Disabled => assert!(index.has_conflicts()),
                }
                println!(
                    "NGG406 width={width} history={HISTORY_COMMITS} sample={sample} mode={mode:?} merge_ns={elapsed} conflicts={}",
                    index.has_conflicts()
                );
            }
        }
    }
}
