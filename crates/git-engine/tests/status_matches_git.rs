use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::{Duration, Instant};

use git_engine::get_repository_status;
use git2::{IndexEntry, IndexEntryExtendedFlag, Repository};
use shared_types::WorkingTreeStatus;

type Row = (String, String, Option<String>);
pub(crate) type Setup = fn(&Path);

pub(crate) const TABLE_FLOOR: usize = 40;
const LONG_TEXT_LINES: usize = 60;
const NO_GIT_CHILD: &str = "GITVANE_STATUS_WITHOUT_GIT";
const LARGE_REPOSITORY: &str = "GITVANE_STATUS_REPOSITORY";
const LARGE_FILE_COUNT: usize = 100_000;
const FILES_PER_DIRECTORY: usize = 200;
const LARGE_RUNS: usize = 5;
const SETTLE: Duration = Duration::from_secs(4);
const ALLOWED_SLOWDOWN: f64 = 1.25;

pub(crate) fn git(root: &Path, args: &[&str]) {
    let output = test_support::isolated_git_command(root)
        .args(["-c", "protocol.file.allow=always", "-c", "commit.gpgSign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn conflicting_git(root: &Path, args: &[&str]) {
    let output = test_support::isolated_git_command(root).args(args).output().unwrap();
    assert!(!output.status.success(), "{args:?} was expected to stop on a conflict");
}

pub(crate) fn write(root: &Path, path: &str, content: &str) {
    test_support::write_file(root, path, content);
}

fn long_text(changed: usize) -> String {
    (0..LONG_TEXT_LINES)
        .map(|line| {
            if line < changed {
                format!("changed line {line}\n")
            } else {
                format!("line number {line} stays as it is\n")
            }
        })
        .collect()
}

pub(crate) fn seed(root: &Path) {
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Status fixture"]);
    git(root, &["config", "user.email", "status@example.test"]);
    write(root, "a.txt", &long_text(0));
    write(root, "b.txt", "second\n");
    write(root, "empty.txt", "");
    write(root, "dir/one.txt", "one\n");
    write(root, "dir/two.txt", "two\n");
    write(root, "dir-near.txt", "sorts between a directory and its files\n");
    write(root, "run.sh", "#!/bin/sh\n");
    symlink("a.txt", root.join("link")).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "seed"]);
}

fn conflict(root: &Path) {
    write(root, "gone.txt", "to be deleted on one side\n");
    write(root, "kept.txt", "to be deleted on the other side\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["checkout", "-q", "-b", "side"]);
    write(root, "b.txt", "side\n");
    write(root, "added.txt", "side\n");
    write(root, "gone.txt", "changed on the side\n");
    git(root, &["rm", "-q", "kept.txt"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "side"]);
    git(root, &["checkout", "-q", "main"]);
    write(root, "b.txt", "main\n");
    write(root, "added.txt", "main\n");
    write(root, "kept.txt", "changed on main\n");
    git(root, &["rm", "-q", "gone.txt"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "main"]);
    conflicting_git(root, &["merge", "side"]);
}

fn with_submodule(root: &Path) {
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    seed(&source);
    git(root, &["submodule", "--quiet", "add", "./source", "module"]);
    fs::remove_dir_all(&source).unwrap();
    git(root, &["commit", "-q", "-m", "submodule"]);
}

fn drift_times(root: &Path) {
    for name in ["a.txt", "b.txt", "dir/one.txt"] {
        let file = fs::File::options().write(true).open(root.join(name)).unwrap();
        file.set_modified(file.metadata().unwrap().modified().unwrap() - Duration::from_secs(90))
            .unwrap();
    }
}

fn holds(root: &Path, signature: &[u8]) -> bool {
    let index = fs::read(root.join(".git/index")).unwrap();
    index.windows(signature.len()).any(|bytes| bytes == signature)
}

fn split_index(root: &Path) {
    git(root, &["config", "splitIndex.maxPercentChange", "100"]);
    git(root, &["config", "core.ignoreCase", "false"]);
    git(root, &["update-index", "--split-index"]);
    write(root, "b.txt", "replaced\n");
    write(root, "new.txt", "added\n");
    fs::remove_file(root.join("dir/one.txt")).unwrap();
    git(root, &["add", "-A"]);
    write(root, "a.txt", &long_text(3));
    assert!(holds(root, b"link\0"));
}

pub(crate) fn table() -> Vec<(&'static str, Setup)> {
    vec![
        ("clean", |_| {}),
        ("edited", |root| write(root, "a.txt", &long_text(3))),
        ("same size edit", |root| write(root, "b.txt", "SECOND\n")),
        ("emptied", |root| write(root, "b.txt", "")),
        ("stale times", drift_times),
        ("staged and edited", |root| {
            write(root, "b.txt", "staged\n");
            git(root, &["add", "b.txt"]);
            write(root, "b.txt", "edited again\n");
        }),
        ("added", |root| {
            write(root, "new/file.txt", "new\n");
            git(root, &["add", "-A"]);
        }),
        ("added then deleted", |root| {
            write(root, "new.txt", "new\n");
            git(root, &["add", "-A"]);
            fs::remove_file(root.join("new.txt")).unwrap();
        }),
        ("deleted", |root| fs::remove_file(root.join("b.txt")).unwrap()),
        ("staged deletion kept on disk", |root| git(root, &["rm", "-q", "--cached", "b.txt"])),
        ("directory deleted", |root| fs::remove_dir_all(root.join("dir")).unwrap()),
        ("directory became a file", |root| {
            fs::remove_dir_all(root.join("dir")).unwrap();
            write(root, "dir", "file\n");
        }),
        ("directory became a link", |root| {
            fs::rename(root.join("dir"), root.join("moved")).unwrap();
            symlink("moved", root.join("dir")).unwrap();
        }),
        ("file became a directory", |root| {
            fs::remove_file(root.join("b.txt")).unwrap();
            write(root, "b.txt/inside.txt", "inside\n");
        }),
        ("file staged as a directory", |root| {
            fs::remove_file(root.join("b.txt")).unwrap();
            write(root, "b.txt/inside.txt", "inside\n");
            git(root, &["add", "-A"]);
        }),
        ("file became a link", |root| {
            fs::remove_file(root.join("b.txt")).unwrap();
            symlink("a.txt", root.join("b.txt")).unwrap();
        }),
        ("staged type change", |root| {
            fs::remove_file(root.join("link")).unwrap();
            write(root, "link", "file\n");
            git(root, &["add", "-A"]);
        }),
        ("link points elsewhere", |root| {
            fs::remove_file(root.join("link")).unwrap();
            symlink("b.txt", root.join("link")).unwrap();
        }),
        ("made executable", |root| {
            fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        }),
        ("mode ignored", |root| {
            git(root, &["config", "core.fileMode", "false"]);
            fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        }),
        ("staged mode", |root| git(root, &["update-index", "--chmod=+x", "run.sh"])),
        ("renamed", |root| git(root, &["mv", "a.txt", "renamed.txt"])),
        ("renamed and edited", |root| {
            git(root, &["mv", "a.txt", "dir/a.txt"]);
            write(root, "dir/a.txt", &long_text(6));
            git(root, &["add", "-A"]);
            write(root, "dir/a.txt", &long_text(9));
        }),
        ("rewritten beyond a rename", |root| {
            git(root, &["mv", "a.txt", "other.txt"]);
            write(root, "other.txt", &long_text(LONG_TEXT_LINES));
            git(root, &["add", "-A"]);
        }),
        ("identical files renamed", |root| {
            write(root, "x/same.txt", "same\n");
            write(root, "y/same.txt", "same\n");
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "same"]);
            git(root, &["mv", "x/same.txt", "z.txt"]);
            fs::create_dir(root.join("w")).unwrap();
            git(root, &["mv", "y/same.txt", "w/same.txt"]);
        }),
        ("rename limit", |root| {
            git(root, &["config", "status.renameLimit", "1"]);
            write(root, "second.txt", &long_text(20));
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "second"]);
            git(root, &["mv", "a.txt", "p.txt"]);
            git(root, &["mv", "second.txt", "q.txt"]);
            write(root, "p.txt", &long_text(2));
            write(root, "q.txt", &long_text(22));
            git(root, &["add", "-A"]);
        }),
        ("copied", |root| {
            fs::copy(root.join("a.txt"), root.join("copy.txt")).unwrap();
            git(root, &["add", "-A"]);
        }),
        ("intent to add", |root| {
            write(root, "planned.txt", "planned\n");
            git(root, &["add", "--intent-to-add", "planned.txt"]);
        }),
        ("intent to add deleted", |root| {
            write(root, "planned.txt", "planned\n");
            git(root, &["add", "--intent-to-add", "planned.txt"]);
            fs::remove_file(root.join("planned.txt")).unwrap();
        }),
        ("rename through intent to add", |root| {
            fs::rename(root.join("a.txt"), root.join("moved.txt")).unwrap();
            git(root, &["add", "--intent-to-add", "moved.txt"]);
        }),
        ("untracked", |root| {
            write(root, "loose.txt", "loose\n");
            write(root, "folder/deep/file.txt", "deep\n");
            write(root, "dir/three.txt", "three\n");
            fs::create_dir_all(root.join("hollow/inner")).unwrap();
        }),
        ("untracked all", |root| {
            git(root, &["config", "status.showUntrackedFiles", "all"]);
            write(root, "folder/deep/file.txt", "deep\n");
        }),
        ("untracked none", |root| {
            git(root, &["config", "status.showUntrackedFiles", "no"]);
            write(root, "loose.txt", "loose\n");
        }),
        ("ignored", |root| {
            write(
                root,
                ".gitignore",
                "*.log\n!keep.log\n/build\nout/\ndeep/**/cache\n[xy]?.tmp\n# comment\n\\#literal\nspace \nfoo/*\n!foo/bar\n",
            );
            write(root, "dir/.gitignore", "!special.log\nlocal\n");
            for path in [
                "a.log",
                "keep.log",
                "build/x",
                "dir/build",
                "out/x",
                "dir/out",
                "deep/a/b/cache",
                "deep/cache/x",
                "deep/a/other",
                "x1.tmp",
                "z1.tmp",
                "#literal",
                "space",
                "foo/baz",
                "foo/bar/x",
                "dir/special.log",
                "dir/plain.log",
                "dir/local",
                "local",
                "only/hidden.log",
            ] {
                write(root, path, "content\n");
            }
        }),
        ("ignored in a tracked directory", |root| {
            write(root, ".gitignore", "dir/\n");
            write(root, "dir/three.txt", "three\n");
            write(root, "dir/one.txt", "changed\n");
        }),
        ("repository and user excludes", |root| {
            write(root, ".git/info/exclude", "from-info\n!from-user\n");
            write(root, ".git/user-excludes", "from-user\nboth\n");
            git(
                root,
                &["config", "core.excludesFile", root.join(".git/user-excludes").to_str().unwrap()],
            );
            for path in ["from-info", "from-user", "both"] {
                write(root, path, "content\n");
            }
        }),
        ("nested repository", |root| {
            fs::create_dir(root.join("nested")).unwrap();
            seed(&root.join("nested"));
            fs::create_dir(root.join("not-a-repository")).unwrap();
            write(root, "not-a-repository/.git/broken", "broken\n");
            write(root, "not-a-repository/file", "file\n");
        }),
        ("linked worktree inside", |root| {
            git(root, &["worktree", "add", "-q", "trees/other", "-b", "other"]);
        }),
        ("conflicts", conflict),
        ("unborn", |root| {
            git(root, &["checkout", "-q", "--orphan", "fresh"]);
        }),
        ("no index", |root| fs::remove_file(root.join(".git/index")).unwrap()),
        ("split index", split_index),
        ("sparse index", |root| {
            write(root, "other/three.txt", "three\n");
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "other"]);
            git(root, &["sparse-checkout", "init", "--cone", "--sparse-index"]);
            git(root, &["sparse-checkout", "set", "other"]);
            write(root, "a.txt", &long_text(3));
            write(root, "other/four.txt", "four\n");
            assert!(holds(root, b"sdir"));
        }),
        ("sparse checkout", |root| {
            git(root, &["config", "core.sparseCheckout", "true"]);
            write(root, ".git/info/sparse-checkout", "/*\n!/dir/\n");
            git(root, &["read-tree", "-mu", "HEAD"]);
            write(root, "dir/one.txt", "present again\n");
        }),
        ("skipped without sparse checkout", |root| {
            git(root, &["update-index", "--skip-worktree", "b.txt"]);
            write(root, "b.txt", "unseen\n");
        }),
        ("assumed unchanged", |root| {
            git(root, &["update-index", "--assume-unchanged", "b.txt"]);
            write(root, "b.txt", "unseen\n");
        }),
        ("compressed index", |root| {
            git(root, &["update-index", "--index-version=4"]);
            write(root, "dir/two.txt", "changed\n");
        }),
        ("clean submodule", with_submodule),
        ("submodule with an edit", |root| {
            with_submodule(root);
            write(root, "module/a.txt", "changed\n");
        }),
        ("submodule with a new file", |root| {
            with_submodule(root);
            write(root, "module/new.txt", "new\n");
        }),
        ("submodule with an ignored new file", |root| {
            with_submodule(root);
            git(root, &["config", "submodule.module.ignore", "untracked"]);
            write(root, "module/new.txt", "new\n");
        }),
        ("submodule ignored as dirty", |root| {
            with_submodule(root);
            git(root, &["config", "diff.ignoreSubmodules", "dirty"]);
            write(root, "module/a.txt", "changed\n");
        }),
        ("submodule moved", |root| {
            with_submodule(root);
            git(
                &root.join("module"),
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=f@example.test",
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    "moved",
                ],
            );
        }),
        ("submodule deleted", |root| {
            with_submodule(root);
            fs::remove_dir_all(root.join("module")).unwrap();
        }),
        ("submodule emptied", |root| {
            with_submodule(root);
            fs::remove_dir_all(root.join("module")).unwrap();
            fs::create_dir(root.join("module")).unwrap();
        }),
        ("line endings", |root| {
            write(root, ".gitattributes", "*.txt text eol=crlf\n");
            write(root, "b.txt", "second\r\n");
        }),
        ("ident", |root| {
            write(root, ".gitattributes", "b.txt ident\n");
            write(root, "b.txt", "$Id: something $\n");
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "ident"]);
            write(root, "b.txt", "$Id: other $\n");
        }),
        ("working tree encoding", |root| {
            write(root, ".gitattributes", "wide.txt text working-tree-encoding=UTF-16LE\n");
            let wide: Vec<u8> = "wide\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
            fs::write(root.join("wide.txt"), &wide).unwrap();
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "wide"]);
            drift_times(root);
            let file = fs::File::options().write(true).open(root.join("wide.txt")).unwrap();
            file.set_modified(std::time::SystemTime::now() - Duration::from_secs(90)).unwrap();
        }),
        ("clean filter", |root| {
            git(root, &["config", "filter.upper.clean", "tr a-z A-Z"]);
            write(root, ".gitattributes", "*.up filter=upper\n");
            write(root, "same.up", "hello\n");
            write(root, "other.up", "world\n");
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "filtered"]);
            write(root, "same.up", "HELLO\n");
            write(root, "other.up", "WORDS\n");
        }),
        ("failing optional filter", |root| {
            git(root, &["config", "filter.broken.clean", "false"]);
            write(root, ".gitattributes", "b.txt filter=broken\n");
            drift_times(root);
        }),
    ]
}

fn letter(status: WorkingTreeStatus) -> char {
    match status {
        WorkingTreeStatus::Unmodified => '.',
        WorkingTreeStatus::Modified => 'M',
        WorkingTreeStatus::Added => 'A',
        WorkingTreeStatus::Deleted => 'D',
        WorkingTreeStatus::Renamed => 'R',
        WorkingTreeStatus::Copied => 'C',
        WorkingTreeStatus::Untracked => '?',
        WorkingTreeStatus::Ignored => '!',
        WorkingTreeStatus::Conflicted => 'U',
        WorkingTreeStatus::TypeChanged => 'T',
    }
}

fn reported(root: &Path) -> Vec<Row> {
    get_repository_status(root.to_str().unwrap())
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| {
            let code = [letter(entry.index_status), letter(entry.worktree_status)];
            (code.iter().collect(), entry.path, entry.orig_path)
        })
        .collect()
}

fn stock(root: &Path) -> Vec<Row> {
    let output = test_support::isolated_git_command(root)
        .args(["--no-optional-locks", "status", "--porcelain=v2", "-z", "--renames"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    let mut records = text.split_terminator('\0');
    let mut rows = Vec::new();
    while let Some(record) = records.next() {
        let code = |fields: &[&str]| fields[1].to_owned();
        rows.push(match &record[..1] {
            "1" => {
                let fields: Vec<_> = record.splitn(9, ' ').collect();
                (code(&fields), fields[8].to_owned(), None)
            }
            "2" => {
                let fields: Vec<_> = record.splitn(10, ' ').collect();
                (code(&fields), fields[9].to_owned(), Some(records.next().unwrap().to_owned()))
            }
            "u" => {
                let fields: Vec<_> = record.splitn(11, ' ').collect();
                (code(&fields), fields[10].to_owned(), None)
            }
            "?" => (".?".to_owned(), record[2..].to_owned(), None),
            _ => panic!("unexpected record {record}"),
        });
    }
    rows
}

fn compare_table() {
    let table = table();
    assert!(table.len() >= TABLE_FLOOR);
    let mut different = Vec::new();
    let mut with_entries = 0;
    for (name, setup) in &table {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        seed(&root);
        setup(&root);
        let index = fs::read(root.join(".git/index")).ok();
        let ours = reported(&root);
        let again = reported(&root);
        assert_eq!(fs::read(root.join(".git/index")).ok(), index, "{name}: the index was written");
        let expected = stock(&root);
        with_entries += usize::from(!expected.is_empty());
        if ours != expected || again != expected {
            different
                .push(format!("{name}\n  git: {expected:?}\n  own: {ours:?}\n  then: {again:?}"));
        }
    }
    assert!(with_entries * 2 > table.len());
    assert!(different.is_empty(), "{}", different.join("\n"));
}

#[test]
fn every_kind_of_change_reads_as_stock_git_reports_it() {
    test_support::isolate_ambient_git_config();
    compare_table();
}

#[test]
fn a_required_filter_that_fails_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    git(root, &["config", "filter.broken.clean", "false"]);
    git(root, &["config", "filter.broken.required", "true"]);
    write(root, ".gitattributes", "b.txt filter=broken\n");
    drift_times(root);
    assert!(get_repository_status(root.to_str().unwrap()).is_err());
}

#[test]
fn an_unchanged_filtered_file_is_filtered_once() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    git(root, &["config", "filter.counted.clean", "echo run >> .git/filter-runs; cat"]);
    write(root, ".git/info/attributes", "b.txt filter=counted\n");
    drift_times(root);
    std::thread::sleep(SETTLE);
    for _ in 0..3 {
        assert!(reported(root).is_empty());
    }
    let runs = fs::read_to_string(root.join(".git/filter-runs")).unwrap();
    assert_eq!(runs.lines().count(), 1);
}

#[test]
fn a_file_changed_after_its_times_were_remembered_is_reported() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    drift_times(root);
    std::thread::sleep(SETTLE);
    assert!(reported(root).is_empty());
    write(root, "b.txt", "SECOND\n");
    assert_eq!(reported(root), [(".M".to_owned(), "b.txt".to_owned(), None)]);
}

#[test]
fn a_git_lfs_file_needs_no_git_lfs_program() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    let content = "large content\n";
    let pointer = "version https://git-lfs.github.com/spec/v1\n\
                   oid sha256:4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393\n\
                   size 14\n";
    let repo = Repository::open(root).unwrap();
    for (key, value) in [
        ("filter.lfs.clean", "git-lfs clean -- %f"),
        ("filter.lfs.process", "git-lfs filter-process"),
        ("filter.lfs.required", "true"),
    ] {
        repo.config().unwrap().set_str(key, value).unwrap();
    }
    write(root, ".git/info/attributes", "*.bin filter=lfs -text\n");
    write(root, "large.bin", content);
    write(root, "pointer.bin", pointer);
    let entry = |path: &str, blob: &str| IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100_644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: repo.blob(blob.as_bytes()).unwrap(),
        flags: 0,
        flags_extended: IndexEntryExtendedFlag::empty().bits(),
        path: path.as_bytes().to_vec(),
    };
    let mut index = repo.index().unwrap();
    index.add(&entry("large.bin", &own_pointer(content))).unwrap();
    index.add(&entry("pointer.bin", pointer)).unwrap();
    index.write().unwrap();
    let rows = reported(root);
    assert_eq!(
        rows,
        [
            ("A.".to_owned(), "large.bin".to_owned(), None),
            ("A.".to_owned(), "pointer.bin".to_owned(), None),
        ]
    );
    assert!(!root.join(".git/lfs").exists());
}

fn own_pointer(content: &str) -> String {
    use sha2::Digest;
    format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{:x}\nsize {}\n",
        sha2::Sha256::digest(content),
        content.len()
    )
}

#[test]
fn status_needs_no_git_program() {
    if let Some(root) = std::env::var_os(NO_GIT_CHILD) {
        assert_eq!(
            std::process::Command::new("git").output().unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(
            reported(Path::new(&root)),
            [
                (".M".to_owned(), "a.txt".to_owned(), None),
                ("A.".to_owned(), "added.txt".to_owned(), None),
                (".?".to_owned(), "loose.txt".to_owned(), None),
            ]
        );
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    write(root, "added.txt", "added\n");
    git(root, &["add", "added.txt"]);
    write(root, "a.txt", "changed\n");
    write(root, "loose.txt", "loose\n");
    let programs = tempfile::tempdir().unwrap();
    symlink("/bin/sh", programs.path().join("sh")).unwrap();
    let output = test_support::test_process(&test_support::this_test())
        .env(NO_GIT_CHILD, root)
        .env("PATH", programs.path())
        .output()
        .unwrap();
    test_support::assert_one_test_ran(&output);
}

fn fastest(mut run: impl FnMut()) -> Duration {
    (0..LARGE_RUNS)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
#[ignore = "measures a checkout with 100,000 files, run by hand with --nocapture"]
fn status_of_a_large_checkout_is_as_fast_as_git() {
    let created = tempfile::tempdir().unwrap();
    let configured = std::env::var_os(LARGE_REPOSITORY);
    let root = match &configured {
        Some(root) => Path::new(root),
        None => {
            let root = created.path();
            git(root, &["init", "-q", "-b", "main"]);
            git(root, &["config", "user.name", "Status fixture"]);
            git(root, &["config", "user.email", "status@example.test"]);
            for file in 0..LARGE_FILE_COUNT {
                let directory = file / FILES_PER_DIRECTORY;
                write(
                    root,
                    &format!("group-{}/directory-{directory}/file-{file}.txt", directory % 10),
                    &format!("content of file {file}\n"),
                );
            }
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "large"]);
            std::thread::sleep(SETTLE);
            root
        }
    };
    git(root, &["update-index", "-q", "--refresh"]);
    let expected = stock(root);
    assert_eq!(reported(root), expected);
    let own_only = fastest(|| assert_eq!(reported(root).len(), expected.len()));
    let stock_only = fastest(|| assert_eq!(stock(root).len(), expected.len()));
    println!("own {own_only:?}, git {stock_only:?}, entries {}", expected.len());
    assert!(own_only.as_secs_f64() <= stock_only.as_secs_f64() * ALLOWED_SLOWDOWN);
}

#[test]
fn a_repository_without_commits_is_on_its_branch_and_not_detached() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    repository.set_head("refs/heads/unborn-branch").unwrap();
    let status = get_repository_status(directory.path().to_str().unwrap()).unwrap();
    assert_eq!(status.head.as_deref(), Some("unborn-branch"));
    assert_eq!(status.head_sha, None);
    assert!(!status.detached);
}
