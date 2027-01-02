mod server;

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::net::{TcpListener, UdpSocket};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine_lore::{
    LoreComparison, LoreFileAction, LoreLink, LoreStagedFile, MAX_HISTORY_REVISIONS, changed_files,
    compare_staged, file_at, file_changes, file_contents, history,
};
use engine_lore_helper::{require_known_links, require_no_git, require_no_git_inside};
use engine_lore_wire::{
    LoreAction, LoreCall, LoreHelper, LoreOutcome, LoreRequest, LoreServer, LoreToken,
    LoreWorkingTree, environment,
};
use lore::interface::{LoreArray, LoreGlobalArgs, LoreString};
use shared_errors::{Error, LoreRefusal, Result};
use tempfile::TempDir;

const HELPER: &str = env!("CARGO_BIN_EXE_gitvane-lore");
const DEADLINE: Duration = Duration::from_secs(60);
const CALL_LIMIT: Duration = Duration::from_secs(300);
const SCHEME: &str = "lore://";
const GRACE: Duration = Duration::from_secs(15);
const AUTHOR: &str = "Ada <ada@example.com>";
const LARGE_BYTES: usize = 700_000;
const LOCK_FILE: &str = "lock";
const UNKNOWN_VERSION: u32 = 99;
const FULL_PACK_BYTES: u64 = 3 * 1024 * 1024 * 1024;
const CROWDED_GROUP: u8 = 0x5a;
const CROWDED_FILES: usize = 1_050;
const LIBRARY_TEST: &str = "a_library_call_runs_here";
const LIBRARY_CALL: &str = "GITVANE_LORE_TEST_CALL";
const LIBRARY_ROOT: &str = "GITVANE_LORE_TEST_ROOT";
const CREATE_SIDE: &str = "create side";
const SWITCH_TO_MAIN: &str = "switch to main";
const MERGE_SIDE: &str = "merge side";
const MARK_MOVED: &str = "mark moved";
const LIBRARY_SERVER: &str = "GITVANE_LORE_TEST_SERVER";
const LIBRARY_TOKEN: &str = "GITVANE_LORE_TEST_TOKEN";
const CREATE_ON_SERVER: &str = "create on server";
const ADD_LINK: &str = "add link";
const COMMIT_OFTEN: &str = "commit often";
const OLDER_REVISIONS: usize = 300;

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
        self.reach(call, None)
    }

    fn reach(&self, call: LoreCall, server: Option<LoreServer>) -> Result<LoreOutcome> {
        self.watched(call, server, &|| false, (DEADLINE, GRACE))
    }

    fn watched(
        &self,
        call: LoreCall,
        server: Option<LoreServer>,
        stop: &dyn Fn() -> bool,
        (deadline, grace): (Duration, Duration),
    ) -> Result<LoreOutcome> {
        let helper = LoreHelper {
            program: Path::new(HELPER),
            private: self.private.path(),
            deadline,
            limit: CALL_LIMIT,
            grace,
        };
        let root = self.root().canonicalize().unwrap();
        let started = Instant::now();
        let name = format!("{call:.40?}");
        let request = match server {
            Some(server) => LoreRequest::reaching(root, call, server),
            None => LoreRequest::new(root, call),
        };
        let outcome = helper.run(&request, stop);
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

    fn unstage(&self, paths: &[&str]) -> Result<LoreOutcome> {
        self.call(LoreCall::Unstage { paths: paths.iter().map(PathBuf::from).collect() })
    }

    fn discard(&self, paths: &[&str]) -> Result<LoreOutcome> {
        self.call(LoreCall::Discard { paths: paths.iter().map(PathBuf::from).collect() })
    }

    fn status(&self) -> LoreWorkingTree {
        match self.call(LoreCall::Status).unwrap() {
            LoreOutcome::Status(tree) => tree,
            other => panic!("expected a status, got {other:?}"),
        }
    }

    fn changes(&self) -> Vec<(String, LoreAction, bool)> {
        let files = self.status().entries.into_iter().filter(|entry| !entry.folder);
        let mut found: Vec<_> =
            files.map(|entry| (entry.path, entry.action, entry.staged)).collect();
        found.sort_by(|left, right| left.0.cmp(&right.0));
        found
    }

    fn content(&self, path: &str) -> Option<Vec<u8>> {
        let path = self.root().join(path);
        path.exists().then(|| std::fs::read(path).unwrap())
    }

    fn store_files(&self, folder: &str, prefix: &str) -> Vec<PathBuf> {
        let folder = self.root().join(".lore/immutable/index").join(folder);
        self.bytes()
            .into_keys()
            .filter(|path| path.starts_with(&folder))
            .filter(|path| path.strip_prefix(&folder).unwrap().to_str().unwrap().contains(prefix))
            .collect()
    }

    fn merged(&self) -> [String; 2] {
        self.write("base.txt", b"base\n");
        self.committed(&["base.txt"], "base");
        self.library(CREATE_SIDE);
        self.write("early.txt", b"early\n");
        self.committed(&["early.txt"], "early");
        self.write("side.txt", b"side\n");
        let side = self.committed(&["side.txt"], "side").0;
        self.library(SWITCH_TO_MAIN);
        assert_eq!(self.content("side.txt"), None);
        self.write("main.txt", b"main\n");
        let main = self.committed(&["main.txt"], "main").0;
        self.library(MERGE_SIDE);
        [main, side]
    }

    fn library(&self, call: &str) {
        self.library_at(call, "", "");
    }

    fn library_at(&self, call: &str, url: &str, token: &str) {
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", LIBRARY_TEST, "--nocapture"])
            .envs(environment(self.private.path()))
            .env(LIBRARY_CALL, call)
            .env(LIBRARY_SERVER, url)
            .env(LIBRARY_TOKEN, token)
            .env(LIBRARY_ROOT, self.root().canonicalize().unwrap())
            .status()
            .unwrap();
        assert!(ran.success(), "{call}");
    }

    fn commit(&self, message: &str) -> Result<LoreOutcome> {
        self.call(LoreCall::Commit { message: message.to_owned(), author: AUTHOR.to_owned() })
    }

    fn committed(&self, paths: &[&str], message: &str) -> (String, u64) {
        assert_eq!(self.stage(paths).unwrap(), LoreOutcome::Changed);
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

struct Outside {
    folder: TempDir,
}

impl Outside {
    const FILES: [&str; 2] = ["file", "other"];
    const CONTENT: &[u8] = b"outside\n";

    fn create() -> Self {
        let outside = Self { folder: TempDir::new().unwrap() };
        for name in Self::FILES {
            std::fs::write(outside.folder.path().join(name), Self::CONTENT).unwrap();
        }
        outside
    }

    fn linked_into(workspace: &Workspace) -> Self {
        let outside = Self::create();
        workspace.write("folder/file", b"folder\n");
        workspace.write("single", b"single\n");
        workspace.committed(&["folder/file", "single"], "a folder and a file");
        outside.replace(workspace);
        outside
    }

    fn replace(&self, workspace: &Workspace) {
        let root = workspace.root();
        std::fs::remove_dir_all(root.join("folder")).unwrap();
        std::fs::remove_file(root.join("single")).unwrap();
        symlink(self.folder.path(), root.join("folder")).unwrap();
        symlink(self.folder.path().join("file"), root.join("single")).unwrap();
    }

    fn assert_untouched(&self) {
        for name in Self::FILES {
            assert_eq!(std::fs::read(self.folder.path().join(name)).unwrap(), Self::CONTENT);
        }
        assert_eq!(std::fs::read_dir(self.folder.path()).unwrap().count(), Self::FILES.len());
    }
}

const THROUGH_LINKS: [&str; 4] = ["folder", "folder/file", "folder/other", "single"];
const SPELLED_OTHERWISE: [&str; 4] = ["FOLDER", "Folder/FILE", "FOLDER/other", "SINGLE"];
const MANY_FILES: usize = 70;

#[test]
fn a_discard_never_follows_a_link_out_of_the_repository() {
    let workspace = Workspace::create();
    let outside = Outside::linked_into(&workspace);
    for path in THROUGH_LINKS.into_iter().chain(SPELLED_OTHERWISE) {
        let discarded = workspace.discard(&[path]);
        outside.assert_untouched();
        assert_eq!(refusal(discarded), LoreRefusal::LinkInPath, "{path}");
    }
}

#[test]
fn a_discard_never_moves_a_file_back_through_a_link() {
    let workspace = Workspace::create();
    for path in ["folder/gone", "single"] {
        workspace.write(path, b"gone\n");
    }
    workspace.committed(&["folder/gone", "single"], "a file that moves");
    std::fs::rename(workspace.root().join("folder/gone"), workspace.root().join("moved")).unwrap();
    workspace.library(MARK_MOVED);
    let outside = Outside::create();
    outside.replace(&workspace);
    let discarded = workspace.discard(&["moved"]);
    outside.assert_untouched();
    assert_eq!(workspace.content("moved").as_deref(), Some(b"gone\n".as_slice()));
    assert_eq!(refusal(discarded), LoreRefusal::LinkInPath);
}

#[test]
fn a_commit_never_reads_a_staged_file_through_a_link() {
    let workspace = Workspace::create();
    for path in ["folder/file", "single"] {
        workspace.write(path, b"staged\n");
    }
    workspace.stage(&["folder/file", "single"]).unwrap();
    let revisions = || history(workspace.root(), None, 10, &|| Ok(())).unwrap().revisions;
    let before = revisions();
    let outside = Outside::create();
    outside.replace(&workspace);
    assert_eq!(refusal(workspace.commit("through a link")), LoreRefusal::LinkInPath);
    assert_eq!(revisions(), before);
}

#[test]
fn many_files_are_discarded_at_once() {
    let workspace = Workspace::create();
    let names: Vec<String> = (0..MANY_FILES).map(|number| format!("{number}.txt")).collect();
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    paths.iter().for_each(|path| workspace.write(path, b"one\n"));
    workspace.committed(&paths, "many files");
    paths.iter().for_each(|path| workspace.write(path, b"another\n"));
    assert_eq!(workspace.changes().len(), MANY_FILES);
    workspace.discard(&paths).unwrap();
    assert_eq!(workspace.changes(), []);
}

#[test]
fn foreign_content_behind_a_link_is_never_staged() {
    let workspace = Workspace::create();
    let outside = Outside::linked_into(&workspace);
    for path in THROUGH_LINKS {
        assert_eq!(refusal(workspace.stage(&[path])), LoreRefusal::LinkInPath, "{path}");
    }
    assert_eq!(refusal(workspace.unstage(&["folder/file"])), LoreRefusal::LinkInPath);
    workspace.write("own", b"own\n");
    workspace.stage(&[""]).unwrap();
    let staged = file_changes(workspace.root(), LoreComparison::Staged, &|| Ok(())).unwrap();
    let held: Vec<_> =
        staged.files.into_iter().filter_map(|change| change.contents.unwrap().after).collect();
    assert_eq!(held, [b"own\n"]);
    outside.assert_untouched();
}

fn refusal<Outcome: std::fmt::Debug>(outcome: Result<Outcome>) -> LoreRefusal {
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
    for outside in ["../one.txt", "/etc/hosts"] {
        assert_eq!(refusal(workspace.stage(&[outside])), LoreRefusal::PathRefused);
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

#[test]
fn a_name_the_library_reads_as_another_path_is_refused() {
    let workspace = Workspace::create();
    workspace.write("a/b", b"one\n");
    workspace.committed(&["a/b"], "one");
    workspace.write("a/b", b"another\n");
    for name in ["a\\b", ".lore/config.toml", "a/.URC", "a/b.", "a/b ", "a/b:", "a/b::$DATA"] {
        for outcome in [workspace.discard(&[name]), workspace.stage(&[name])] {
            assert_eq!(refusal(outcome), LoreRefusal::PathRefused, "{name}");
        }
    }
    assert_eq!(workspace.content("a/b").as_deref(), Some(b"another\n".as_slice()));
    assert_eq!(workspace.changes(), [entry("a/b", LoreAction::Modified, false)]);
}

#[test]
fn an_empty_path_stages_the_whole_tree() {
    let workspace = Workspace::create();
    workspace.write("one.txt", b"one\n");
    workspace.write("folder/two.txt", b"two\n");
    workspace.stage(&[""]).unwrap();
    let staged = [
        entry("folder/two.txt", LoreAction::Added, true),
        entry("one.txt", LoreAction::Added, true),
    ];
    assert_eq!(workspace.changes(), staged);
}

fn entry(path: &str, action: LoreAction, staged: bool) -> (String, LoreAction, bool) {
    (path.to_owned(), action, staged)
}

#[test]
fn the_working_tree_is_read_without_a_write() {
    let workspace = Workspace::create();
    workspace.write("changed.txt", b"one\n");
    workspace.write("gone.txt", b"gone\n");
    workspace.committed(&["changed.txt", "gone.txt"], "two files");
    assert_eq!(workspace.changes(), []);
    workspace.write("changed.txt", b"another\n");
    workspace.write("folder/new.txt", b"new\n");
    workspace.write(".loreignore", b"*.log\n");
    workspace.write("ignored.log", b"log\n");
    std::fs::remove_file(workspace.root().join("gone.txt")).unwrap();
    let before = workspace.bytes();
    let expected = [
        entry(".loreignore", LoreAction::Added, false),
        entry("changed.txt", LoreAction::Modified, false),
        entry("folder/new.txt", LoreAction::Added, false),
        entry("gone.txt", LoreAction::Deleted, false),
    ];
    assert_eq!(workspace.changes(), expected);
    assert_eq!(workspace.status().branch.as_deref(), Some("main"));
    assert!(workspace.bytes() == before, "looking at the working tree wrote something");
}

#[test]
fn unstaging_keeps_the_file_and_discarding_touches_only_the_named_ones() {
    let workspace = Workspace::create();
    workspace.write("changed.txt", b"one\n");
    workspace.write("gone.txt", b"gone\n");
    workspace.committed(&["changed.txt", "gone.txt"], "two files");
    workspace.write("changed.txt", b"another\n");
    workspace.write("new.txt", b"new\n");
    workspace.write("kept.txt", b"kept\n");
    std::fs::remove_file(workspace.root().join("gone.txt")).unwrap();
    workspace.stage(&["changed.txt", "gone.txt", "new.txt"]).unwrap();
    let staged = [
        entry("changed.txt", LoreAction::Modified, true),
        entry("gone.txt", LoreAction::Deleted, true),
        entry("kept.txt", LoreAction::Added, false),
        entry("new.txt", LoreAction::Added, true),
    ];
    assert_eq!(workspace.changes(), staged);

    workspace.write("changed.txt", b"once more\n");
    assert_eq!(refusal(workspace.discard(&["changed.txt"])), LoreRefusal::Failed);
    assert_eq!(workspace.content("changed.txt").as_deref(), Some(b"once more\n".as_slice()));

    workspace.unstage(&["changed.txt", "gone.txt", "new.txt"]).unwrap();
    assert!(workspace.changes().iter().all(|(_, _, staged)| !staged));
    assert_eq!(workspace.changes().len(), staged.len());
    assert_eq!(workspace.content("changed.txt").as_deref(), Some(b"once more\n".as_slice()));
    assert_eq!(workspace.content("new.txt").as_deref(), Some(b"new\n".as_slice()));
    assert_eq!(workspace.content("gone.txt"), None);

    std::fs::create_dir(workspace.root().join("folder")).unwrap();
    assert_eq!(refusal(workspace.discard(&["folder"])), LoreRefusal::Failed);
    workspace.discard(&["changed.txt", "gone.txt", "new.txt"]).unwrap();
    assert_eq!(workspace.content("changed.txt").as_deref(), Some(b"one\n".as_slice()));
    assert_eq!(workspace.content("gone.txt").as_deref(), Some(b"gone\n".as_slice()));
    assert_eq!(workspace.content("new.txt"), None);
    assert_eq!(workspace.changes(), [entry("kept.txt", LoreAction::Added, false)]);
}

#[test]
fn our_reader_knows_what_is_staged_and_what_changed_afterwards() {
    let workspace = Workspace::create();
    let mut large = vec![7_u8; LARGE_BYTES];
    for path in ["changed.bin", "gone.txt", "kept.txt", "left.txt"] {
        workspace.write(path, path.as_bytes());
    }
    workspace.committed(&["changed.bin", "gone.txt", "kept.txt", "left.txt"], "four files");
    workspace.write("changed.bin", &large);
    workspace.write("left.txt", b"left, not staged\n");
    workspace.write("new.txt", b"new\n");
    workspace.write("other.txt", b"other, not staged\n");
    std::fs::remove_file(workspace.root().join("gone.txt")).unwrap();
    workspace.stage(&["changed.bin", "gone.txt", "new.txt"]).unwrap();

    let staged = file_changes(workspace.root(), LoreComparison::Staged, &|| Ok(())).unwrap();
    let shown: Vec<_> =
        staged.files.iter().map(|change| (change.file.path.as_str(), change.file.action)).collect();
    let expected = [
        ("changed.bin", LoreFileAction::Modified),
        ("gone.txt", LoreFileAction::Deleted),
        ("new.txt", LoreFileAction::Added),
    ];
    assert_eq!(shown, expected);
    let first = staged.files[0].contents.as_ref().unwrap();
    assert_eq!(first.before.as_deref(), Some(b"changed.bin".as_slice()));
    assert!(first.after.as_ref() == Some(&large));

    let paths = expected.map(|(path, _)| path.to_owned());
    let compared = || compare_staged(workspace.root(), &paths, &|| Ok(())).unwrap();
    assert_eq!(compared().into_values().collect::<Vec<_>>(), [LoreStagedFile::AsStaged; 3]);
    large[LARGE_BYTES - 1] = 8;
    workspace.write("changed.bin", &large);
    workspace.write("gone.txt", b"back\n");
    std::fs::remove_file(workspace.root().join("new.txt")).unwrap();
    let later = [LoreStagedFile::AsStaged, LoreStagedFile::Back, LoreStagedFile::Gone];
    assert_eq!(compared().into_values().collect::<Vec<_>>(), later);
    let listed = file_changes(workspace.root(), LoreComparison::Staged, &|| Ok(())).unwrap();
    let listed: Vec<_> = listed.files.iter().map(|change| change.file.path.as_str()).collect();
    assert_eq!(listed, ["changed.bin", "gone.txt"]);
    let staged = LoreComparison::Staged;
    let now = file_contents(workspace.root(), staged, "changed.bin", &|| Ok(())).unwrap();
    assert!(now.after.as_ref() == Some(&large));

    let left = ["kept.txt", "left.txt", "other.txt"].map(str::to_owned);
    let working =
        file_changes(workspace.root(), LoreComparison::Working(&left), &|| Ok(())).unwrap();
    let before: Vec<_> = working
        .files
        .iter()
        .map(|change| (change.file.action, change.contents.as_ref().unwrap().before.is_some()))
        .collect();
    let expected = [
        (LoreFileAction::Modified, true),
        (LoreFileAction::Modified, true),
        (LoreFileAction::Added, false),
    ];
    assert_eq!(before, expected);

    let revision = match workspace.commit("what is on disk").unwrap() {
        LoreOutcome::Committed { revision, .. } => revision,
        other => panic!("expected a commit, got {other:?}"),
    };
    let committed = file_at(workspace.root(), &revision, "changed.bin", &|| Ok(())).unwrap();
    assert!(committed == large, "a commit takes the file as it is on disk");
}

#[test]
fn our_reader_follows_a_store_that_spread_over_more_buckets() {
    let workspace = Workspace::create();
    let crowded: Vec<String> = (0..)
        .map(|number: u32| format!("entry {number}\n"))
        .filter(|text| blake3::hash(text.as_bytes()).as_bytes()[0] == CROWDED_GROUP)
        .take(CROWDED_FILES)
        .collect();
    for (number, text) in crowded.iter().enumerate() {
        workspace.write(&format!("many/{number:04}.txt"), text.as_bytes());
    }
    let (revision, _) = workspace.committed(&["many"], "many files");
    let buckets = workspace.store_files(&format!("{CROWDED_GROUP:02x}"), "index_");
    assert!(buckets.len() > 1, "the group kept one bucket");
    let shown = file_changes(workspace.root(), &revision, &|| Ok(())).unwrap();
    assert_eq!(shown.files.len(), CROWDED_FILES);
    for (change, text) in shown.files.into_iter().zip(&crowded) {
        assert_eq!(change.contents.unwrap().after.as_deref(), Some(text.as_bytes()));
    }
    workspace.write("one.txt", b"one\n");
    workspace.committed(&["one.txt"], "one more");
    let read = history(workspace.root(), None, 2, &|| Ok(())).unwrap();
    assert_eq!(read.revisions[1].id, revision);
}

#[test]
fn our_reader_follows_a_store_with_several_pack_files() {
    let workspace = Workspace::create();
    workspace.write("one.txt", b"one\n");
    let first = workspace.committed(&["one.txt"], "one").0;
    let packs = workspace.store_files("", "pack/1");
    assert!(!packs.is_empty());
    for pack in packs {
        let pack = std::fs::File::options().write(true).open(pack).unwrap();
        pack.set_len(FULL_PACK_BYTES).unwrap();
    }
    for number in 0..40 {
        workspace.write(&format!("more/{number}.txt"), format!("more {number}\n").as_bytes());
    }
    let second = workspace.committed(&["more"], "more").0;
    let index = workspace.root().join(".lore/immutable/index");
    let groups = std::fs::read_dir(index).unwrap().map(|group| group.unwrap().path());
    assert!(groups.filter(|group| group.join("pack/2").exists()).count() > 0);
    let read = history(workspace.root(), None, 2, &|| Ok(())).unwrap();
    let shown: Vec<_> = read.revisions.iter().map(|found| found.id.as_str()).collect();
    assert_eq!(shown, [second.as_str(), first.as_str()]);
    for number in 0..40 {
        let path = format!("more/{number}.txt");
        let held = file_at(workspace.root(), &second, &path, &|| Ok(())).unwrap();
        assert_eq!(held, format!("more {number}\n").as_bytes());
    }
    assert_eq!(file_at(workspace.root(), &second, "one.txt", &|| Ok(())).unwrap(), b"one\n");
}

#[test]
fn our_reader_shows_a_merge_with_both_parents() {
    let workspace = Workspace::create();
    let [main, side] = workspace.merged();
    let read = history(workspace.root(), None, 10, &|| Ok(())).unwrap();
    let merge = &read.revisions[0];
    assert_eq!(merge.parents, [main.clone(), side.clone()]);
    assert_eq!(merge.message.as_deref(), Some(MERGE_SIDE));
    for parent in [&main, &side] {
        assert!(read.revisions.iter().any(|found| found.id == *parent));
    }
    let changes = changed_files(workspace.root(), &merge.id, &|| Ok(())).unwrap();
    let paths: Vec<_> =
        changes.files.iter().map(|file| (file.path.as_str(), file.action)).collect();
    let added = LoreFileAction::Added;
    assert_eq!(paths, [("early.txt", added), ("side.txt", added)]);
}

#[test]
fn a_library_call_runs_here() {
    let Ok(call) = std::env::var(LIBRARY_CALL) else { return };
    let root = PathBuf::from(std::env::var_os(LIBRARY_ROOT).unwrap());
    let [url, token] = [LIBRARY_SERVER, LIBRARY_TOKEN].map(|name| std::env::var(name).unwrap());
    let globals = LoreGlobalArgs {
        repository_path: root.as_path().into(),
        working_directory: root.as_path().into(),
        identity: AUTHOR.to_owned().into(),
        identity_token: token.into(),
        offline: url.is_empty().into(),
        no_gc: 1,
        sync_data: 1,
        ..Default::default()
    };
    let runtime = lore::runtime();
    let status = match call.as_str() {
        CREATE_SIDE => {
            let args = lore::branch::LoreBranchCreateArgs {
                branch: "side".to_owned().into(),
                category: LoreString::default(),
                id: LoreString::default(),
                scope: LoreString::default(),
            };
            runtime.block_on(lore::branch::create(globals, args, None))
        }
        SWITCH_TO_MAIN => {
            let args = lore::branch::LoreBranchSwitchArgs {
                branch: "main".to_owned().into(),
                revision: LoreString::default(),
                reset: 0,
                bare: 0,
            };
            runtime.block_on(lore::branch::switch(globals, args, None))
        }
        MERGE_SIDE => {
            let args = lore::branch::LoreBranchMergeStartArgs {
                branch: "side".to_owned().into(),
                message: MERGE_SIDE.to_owned().into(),
                no_commit: 0,
                link: LoreString::default(),
                ignore_links: 0,
                inherit_metadata: LoreArray::from_vec(Vec::new()),
                link_paths: LoreArray::from_vec(Vec::new()),
                link_messages: LoreArray::from_vec(Vec::new()),
            };
            runtime.block_on(lore::branch::merge_start(globals, args, None))
        }
        MARK_MOVED => {
            let args = lore::file::LoreFileDirtyMoveArgs {
                from_path: root.join("folder/gone").into(),
                to_path: root.join("moved").into(),
            };
            runtime.block_on(lore::file::dirty_move(globals, args, None))
        }
        CREATE_ON_SERVER => {
            let args = lore::repository::LoreRepositoryCreateArgs {
                repository_url: url.into(),
                description: LoreString::default(),
                id: LoreString::default(),
                vfs: lore::repository::LoreVfsType::None,
                use_shared_store: lore::interface::LoreSharedStoreMode::Disabled,
                shared_store_path: LoreString::default(),
            };
            runtime.block_on(lore::repository::create(globals, args, None))
        }
        ADD_LINK => {
            let args = lore::link::LoreLinkAddArgs {
                link: url.into(),
                link_path: root.join("linked").into(),
                source_path: "/".to_owned().into(),
                pin: LoreString::default(),
                disable_branching: 1,
            };
            runtime.block_on(lore::link::add(globals, args, None))
        }
        COMMIT_OFTEN => runtime.block_on(async {
            let globals = LoreGlobalArgs { sync_data: 0, ..globals };
            let note = root.join("note.txt");
            for number in 0..MAX_HISTORY_REVISIONS + OLDER_REVISIONS {
                std::fs::write(&note, format!("{number}\n")).unwrap();
                let args = lore::file::LoreFileStageArgs {
                    paths: LoreArray::from_vec(vec![note.as_path().into()]),
                    case_change: 0,
                    scan: 1,
                };
                assert_eq!(lore::file::stage(globals.clone(), args, None).await, 0);
                let args = lore::revision::LoreRevisionCommitArgs {
                    message: number.to_string().into(),
                    ..Default::default()
                };
                assert_eq!(lore::revision::commit(globals.clone(), args, None).await, 0);
            }
            0
        }),
        other => panic!("unknown call {other}"),
    };
    assert_eq!(status, 0);
    assert_eq!(lore::shutdown(), lore::ShutdownOutcome::Ended);
}

struct Listener {
    stream: TcpListener,
    packets: UdpSocket,
}

impl Listener {
    fn start() -> Self {
        let stream = TcpListener::bind("127.0.0.1:0").unwrap();
        let packets = UdpSocket::bind(stream.local_addr().unwrap()).unwrap();
        stream.set_nonblocking(true).unwrap();
        packets.set_nonblocking(true).unwrap();
        Self { stream, packets }
    }

    fn url(&self) -> String {
        format!("{SCHEME}{}", self.host())
    }

    fn host(&self) -> String {
        self.stream.local_addr().unwrap().to_string()
    }

    fn assert_untouched(&self, case: &str) {
        let connected = self.stream.accept().unwrap_err().kind();
        let sent = self.packets.recv(&mut [0]).unwrap_err().kind();
        assert_eq!((connected, sent), (ErrorKind::WouldBlock, ErrorKind::WouldBlock), "{case}");
    }
}

const PLANTED: &str = concat!(
    "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
    ".eyJpc3MiOiJsb3JlIiwic3ViIjoicGxhbnRlZCIsImV4cCI6NDEwMjQ0NDgwMCwiYXVkIjpbImxvcmUiXX0",
    ".cGxhbnRlZA"
);

fn known(url: &str, confirmed: &str) -> Option<LoreServer> {
    Some(LoreServer {
        url: url.to_owned(),
        confirmed: vec![confirmed.to_owned()],
        token: Some(LoreToken::parse(PLANTED).unwrap()),
    })
}

fn name_server(workspace: &Workspace, url: &str) {
    let config = workspace.root().join(".lore/config.toml");
    let text = match std::fs::read_to_string(&config) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => panic!("{error}"),
    };
    let others: Vec<_> = text.lines().filter(|line| !line.starts_with("remote_url")).collect();
    std::fs::write(config, format!("remote_url = \"{url}\"\n{}\n", others.join("\n"))).unwrap();
}

#[test]
fn no_server_is_asked_before_it_is_confirmed_and_named_by_the_repository() {
    let workspace = Workspace::create();
    let listener = Listener::start();
    let reach = |call| refusal(workspace.reach(call, known(&listener.url(), &listener.host())));
    assert_eq!(reach(LoreCall::Fetch), LoreRefusal::NoServer);
    name_server(&workspace, "lore://lore.example.invalid");
    assert_eq!(reach(LoreCall::Push), LoreRefusal::HostNotConfirmed);
    name_server(&workspace, &listener.url());
    for call in [LoreCall::Fetch, LoreCall::Pull, LoreCall::Push] {
        assert_eq!(refusal(workspace.call(call.clone())), LoreRefusal::NoServer);
        let unknown = workspace.reach(call, known(&listener.url(), "other.example.com"));
        assert_eq!(refusal(unknown), LoreRefusal::HostNotConfirmed);
    }
    workspace.write("one.txt", b"one");
    workspace.committed(&["one.txt"], "first");
    workspace.status();
    listener.assert_untouched("work on this computer");
}

#[test]
fn an_unreachable_server_changes_nothing_and_no_answer_holds_the_token() {
    let workspace = Workspace::create();
    workspace.write("one.txt", b"one");
    let (revision, _) = workspace.committed(&["one.txt"], "first");
    workspace.write("one.txt", b"changed");
    let gone = Listener::start().url();
    name_server(&workspace, &gone);
    for call in [LoreCall::Fetch, LoreCall::Pull, LoreCall::Push] {
        match workspace.reach(call, known(&gone, gone.trim_start_matches(SCHEME))) {
            Err(Error::Lore { refusal: LoreRefusal::ServerUnreachable, detail }) => {
                assert!(!detail.contains(PLANTED), "{detail}");
            }
            other => panic!("expected no server, got {other:?}"),
        }
    }
    assert_eq!(workspace.content("one.txt").unwrap(), b"changed");
    let head = history(workspace.root(), None, 1, &|| Ok(())).unwrap().head;
    assert_eq!(head.as_ref(), Some(&revision));
}

#[test]
fn a_clone_takes_no_full_folder_and_leaves_nothing_behind() {
    let parent = TempDir::new().unwrap();
    let private = TempDir::new().unwrap();
    let gone = Listener::start().url();
    let helper = LoreHelper {
        program: Path::new(HELPER),
        private: private.path(),
        deadline: DEADLINE,
        limit: DEADLINE,
        grace: GRACE,
    };
    let clone = |name: &str| {
        let parent = parent.path().canonicalize().unwrap();
        let (root, waiting) = (parent.join(name), parent.join("waiting"));
        let call = LoreCall::Clone { repository: "sample".to_owned(), waiting };
        let server = known(&gone, gone.trim_start_matches(SCHEME)).unwrap();
        refusal(helper.run(&LoreRequest::reaching(root, call, server), &|| false))
    };
    std::fs::create_dir(parent.path().join("waiting")).unwrap();
    std::fs::create_dir(parent.path().join("full")).unwrap();
    std::fs::write(parent.path().join("full/mine.txt"), b"mine").unwrap();
    assert_eq!(clone("full"), LoreRefusal::FolderTaken);
    assert_eq!(clone("new"), LoreRefusal::ServerUnreachable);
    let names = |folder: &Path| -> Vec<_> {
        std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name()).collect()
    };
    let mut left = names(parent.path());
    left.sort();
    assert_eq!(left, ["full", "waiting"]);
    assert!(names(&parent.path().join("waiting")).is_empty());
}

const GIT_PATHS: [&str; 7] = [
    ".git/hooks/x",
    "sub/.GIT/config",
    "sub/.git",
    "git~1/config",
    ".git. /config",
    ".g\u{200c}it/config",
    ".git::$INDEX_ALLOCATION/config",
];
const OTHER_PATHS: [&str; 3] = [".gitignore", "git/hooks/x", "sub/my.git/config"];

#[test]
fn a_pull_that_brings_a_git_directory_is_refused() {
    let plan = |path| require_no_git(OTHER_PATHS.into_iter().chain([path]).map(Path::new));
    for path in GIT_PATHS {
        match plan(path) {
            Err(Error::Lore { refusal: LoreRefusal::PathRefused, detail }) => {
                assert_eq!(detail, path);
            }
            other => panic!("expected a refusal of {path}, got {other:?}"),
        }
    }
    plan("src/main.rs").unwrap();
}

#[test]
fn a_pull_that_adds_or_changes_a_linked_repository_is_refused() {
    let link = |path: &str| LoreLink {
        path: path.to_owned(),
        repository: [1; 16],
        revision: [2; 32],
        folder: 0,
    };
    let before = BTreeSet::from([link("one"), link("two")]);
    require_known_links(&before, &before).unwrap();
    require_known_links(&before, &BTreeSet::from([link("one")])).unwrap();
    for changed in [
        link("new"),
        LoreLink { repository: [3; 16], ..link("two") },
        LoreLink { revision: [3; 32], ..link("two") },
        LoreLink { folder: 3, ..link("two") },
    ] {
        let path = changed.path.clone();
        let arriving = BTreeSet::from([link("one"), link("two"), changed]);
        match require_known_links(&before, &arriving) {
            Err(Error::Lore { refusal: LoreRefusal::LinkedRepositoryArrives, detail }) => {
                assert_eq!(detail, path);
            }
            other => panic!("expected a refusal of {path}, got {other:?}"),
        }
    }
}

#[test]
fn a_clone_that_holds_a_git_directory_is_refused() {
    for path in [".git/hooks/x", "sub/.GIT/config"] {
        let workspace = Workspace::create();
        OTHER_PATHS.into_iter().for_each(|other| workspace.write(other, b"fine"));
        require_no_git_inside(workspace.root()).unwrap();
        workspace.write(path, b"planted");
        let refused = require_no_git_inside(workspace.root()).unwrap_err();
        assert!(
            matches!(&refused, Error::Lore { refusal: LoreRefusal::PathRefused, .. }),
            "{refused:?}"
        );
    }
}
