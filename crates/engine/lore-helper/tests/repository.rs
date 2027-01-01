use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine_lore_wire::{LoreCall, LoreHelper, LoreOutcome, LoreRequest};
use engine_lore::{LoreFileAction, changed_files, file_contents, history};
use shared_errors::{Error, LoreRefusal, Result};
use tempfile::TempDir;

const HELPER: &str = env!("CARGO_BIN_EXE_gitvane-lore");
const DEADLINE: Duration = Duration::from_secs(60);
const GRACE: Duration = Duration::from_secs(15);
const AUTHOR: &str = "Ada <ada@example.com>";
const LARGE_BYTES: usize = 700_000;
const LOCK_FILE: &str = "lock";
const UNKNOWN_VERSION: u32 = 99;

struct Workspace {
    folder: TempDir,
    private: TempDir,
}

impl Workspace {
    fn create() -> Self {
        let workspace = Self { folder: TempDir::new().unwrap(), private: TempDir::new().unwrap() };
        let created = workspace.call(LoreCall::Create { name: "sample".to_owned() });
        assert_eq!(created.unwrap(), LoreOutcome::Created);
        workspace
    }

    fn root(&self) -> &Path {
        self.folder.path()
    }

    fn call(&self, call: LoreCall) -> Result<LoreOutcome> {
        let helper = LoreHelper {
            program: Path::new(HELPER),
            private: self.private.path(),
            deadline: DEADLINE,
            grace: GRACE,
        };
        let root = self.root().canonicalize().unwrap();
        let started = Instant::now();
        let name = format!("{call:.40?}");
        let outcome = helper.run(&LoreRequest::new(root, call), &|| false);
        println!("{} ms {name}", started.elapsed().as_millis());
        outcome
    }

    fn write(&self, path: &str, content: &[u8]) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn stage(&self, paths: &[&str]) -> Result<LoreOutcome> {
        self.call(LoreCall::Stage { paths: paths.iter().map(PathBuf::from).collect() })
    }

    fn commit(&self, message: &str) -> Result<LoreOutcome> {
        self.call(LoreCall::Commit { message: message.to_owned(), author: AUTHOR.to_owned() })
    }

    fn committed(&self, paths: &[&str], message: &str) -> (String, u64) {
        assert_eq!(self.stage(paths).unwrap(), LoreOutcome::Staged);
        match self.commit(message).unwrap() {
            LoreOutcome::Committed { revision, number } => (revision, number),
            other => panic!("expected a commit, got {other:?}"),
        }
    }

    fn bytes(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.root().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    found.insert(path.clone(), std::fs::read(path).unwrap());
                }
            }
        }
        found
    }
}

fn refusal(outcome: Result<LoreOutcome>) -> LoreRefusal {
    match outcome {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn our_reader_shows_what_the_library_committed() {
    let workspace = Workspace::create();
    let large: Vec<u8> = (0..LARGE_BYTES).map(|at| (at * at / 7) as u8).collect();
    workspace.write("keep.txt", b"first\n");
    workspace.write("folder/large.bin", &large);
    let first = workspace.committed(&["keep.txt", "folder/large.bin"], "add two files");
    workspace.write("keep.txt", b"second\n");
    workspace.write("folder/new.txt", b"new\n");
    std::fs::remove_file(workspace.root().join("folder/large.bin")).unwrap();
    let paths = ["keep.txt", "folder/new.txt", "folder/large.bin"];
    let second = workspace.committed(&paths, "change, add, delete\n\nwith a body");

    let read = history(workspace.root(), None, 10, &|| Ok(())).unwrap();
    assert!(read.awaited.is_empty());
    let shown: Vec<_> =
        read.revisions.iter().map(|found| (found.id.clone(), found.number)).collect();
    assert_eq!(shown[..2], [second.clone(), first.clone()]);
    assert_eq!(read.revisions[0].parents[0], first.0);
    let messages: Vec<_> = read.revisions.iter().map(|found| found.message.as_deref()).collect();
    assert_eq!(messages[..2], [Some("change, add, delete\n\nwith a body"), Some("add two files")]);
    assert!(read.revisions[..2].iter().all(|found| found.author.as_deref() == Some(AUTHOR)));
    assert!(read.revisions[..2].iter().all(|found| found.created_millis.is_some()));

    let changes = changed_files(workspace.root(), &second.0, &|| Ok(())).unwrap();
    let actions: Vec<_> =
        changes.files.iter().map(|file| (file.path.as_str(), file.action)).collect();
    let expected = [
        ("folder/large.bin", LoreFileAction::Deleted),
        ("folder/new.txt", LoreFileAction::Added),
        ("keep.txt", LoreFileAction::Modified),
    ];
    assert_eq!(actions, expected);
    let kept = file_contents(workspace.root(), &second.0, "keep.txt", &|| Ok(())).unwrap();
    assert_eq!(kept.before.as_deref(), Some(b"first\n".as_slice()));
    assert_eq!(kept.after.as_deref(), Some(b"second\n".as_slice()));
    let gone = file_contents(workspace.root(), &second.0, "folder/large.bin", &|| Ok(())).unwrap();
    assert!(gone.before == Some(large) && gone.after.is_none());
    assert_eq!(refusal(workspace.commit("nothing")), LoreRefusal::NothingStaged);
}

#[test]
fn an_unknown_or_damaged_store_is_refused_and_stays_as_it_is() {
    let workspace = Workspace::create();
    workspace.write("one.txt", b"one\n");
    workspace.committed(&["one.txt"], "one");
    workspace.write("one.txt", b"two\n");
    let control = workspace.root().join(".lore");
    let bucket = |store: &str| {
        let index = control.join(store).join("index");
        let mut found: Vec<PathBuf> = workspace
            .bytes()
            .into_keys()
            .filter(|path| path.starts_with(&index))
            .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with("index_"))
            .collect();
        found.sort();
        found.remove(0)
    };
    let places = [control.join("mutable/version"), bucket("mutable"), bucket("immutable")];
    for path in &places {
        let original = std::fs::read(path).unwrap();
        let mut changed = original.clone();
        changed[..4].copy_from_slice(&UNKNOWN_VERSION.to_le_bytes());
        let cut = original[..original.len() / 2].to_vec();
        let cases = [
            (changed, &[LoreRefusal::UnknownFormat][..]),
            (cut, &[LoreRefusal::UnknownFormat, LoreRefusal::Unreadable][..]),
        ];
        for (content, refusals) in cases {
            std::fs::write(path, content).unwrap();
            let before = workspace.bytes();
            assert!(before.len() > places.len());
            for outcome in [workspace.stage(&["one.txt"]), workspace.commit("two")] {
                let refused = refusal(outcome);
                assert!(refusals.contains(&refused), "{refused:?} for {}", path.display());
            }
            assert!(workspace.bytes() == before, "{} led to a write", path.display());
        }
        std::fs::write(path, original).unwrap();
    }
    workspace.committed(&["one.txt"], "two");
}

#[test]
fn a_store_in_use_is_refused_at_once_and_a_path_outside_never_reaches_the_library() {
    let workspace = Workspace::create();
    workspace.write("one.txt", b"one\n");
    for outside in ["../one.txt", "/etc/hosts", ""] {
        assert_eq!(refusal(workspace.stage(&[outside])), LoreRefusal::Failed);
    }
    let held: Vec<std::fs::File> = workspace
        .bytes()
        .into_keys()
        .filter(|path| path.file_name().is_some_and(|name| name == LOCK_FILE))
        .map(|path| std::fs::File::open(path).unwrap())
        .collect();
    assert!(!held.is_empty());
    held.iter().for_each(|lock| lock.lock().unwrap());
    let started = Instant::now();
    assert_eq!(refusal(workspace.stage(&["one.txt"])), LoreRefusal::InUse);
    assert!(started.elapsed() < DEADLINE / 4);
    drop(held);
    workspace.committed(&["one.txt"], "one");
}
