use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use git_engine::{GitEnvironmentPolicy, SystemIndexLockWait};
use git2::Repository;

use crate::status_matches_git::{Setup, TABLE_FLOOR, git, seed, table, write};

const WORKERS: usize = 8;
const NO_GIT_CHILD: &str = "GITVANE_STAGING_WITHOUT_GIT";
const NO_GIT_TEST: &str = "staging_matches_git::staging_and_worktree_creation_need_no_git_program";
const REQUESTS: [(&[&str], bool); 16] = [
    (&["."], false),
    (&["."], true),
    (&["dir"], false),
    (&["dir/"], true),
    (&["*.txt"], false),
    (&[":(glob)*.txt"], false),
    (&[":(icase)A.TXT"], false),
    (&[":!b.txt"], false),
    (&["b.txt"], false),
    (&["dir/one.txt", "a.txt"], false),
    (&["dir", "missing.txt"], false),
    (&["dir/*"], false),
    (&["di*", "dir/one.txt"], false),
    (&["dir/tw*"], false),
    (&[":!dir/*"], false),
    (&["module/*"], false),
];

fn stage(root: &Path, pathspecs: &[&str], force: bool) -> Result<(), shared_errors::Error> {
    let pathspecs: Vec<_> = pathspecs.iter().map(|spec| (*spec).to_owned()).collect();
    git_engine::stage_pathspec_with_retry(
        root.to_str().unwrap(),
        &pathspecs,
        force,
        &mut SystemIndexLockWait,
        || Ok(()),
    )
    .map(|_| ())
}

fn index_of(root: &Path) -> String {
    test_support::git(root, &["ls-files", "--stage"])
}

fn copy(from: &Path, to: &Path) {
    let copied = Command::new("cp").arg("-Rp").arg(from).arg(to).status().unwrap();
    assert!(copied.success());
}

fn compare(name: &str, setup: Setup) -> usize {
    let directory = tempfile::tempdir().unwrap();
    let prepared = directory.path().join("prepared");
    fs::create_dir(&prepared).unwrap();
    seed(&prepared);
    setup(&prepared);
    for (number, (pathspecs, force)) in REQUESTS.into_iter().enumerate() {
        let own = directory.path().join(format!("own-{number}"));
        let stock = directory.path().join(format!("stock-{number}"));
        copy(&prepared, &own);
        copy(&prepared, &stock);
        let before = index_of(&own);
        let staged = stage(&own, pathspecs, force);
        let output = test_support::isolated_git_command(&stock)
            .args(if force { &["add", "--force", "--"][..] } else { &["add", "--"][..] })
            .args(pathspecs)
            .output()
            .unwrap();
        let context = format!("{name}: {pathspecs:?} force={force}");
        assert_eq!(
            staged.is_ok(),
            output.status.success(),
            "{context}: {staged:?}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = if staged.is_ok() { index_of(&stock) } else { before };
        assert_eq!(index_of(&own), expected, "{context}");
    }
    REQUESTS.len()
}

#[test]
fn staging_gives_the_index_git_add_gives() {
    let table = table();
    assert!(table.len() >= TABLE_FLOOR);
    let compared: usize = std::thread::scope(|scope| {
        let workers: Vec<_> = table
            .chunks(table.len().div_ceil(WORKERS))
            .map(|rows| {
                scope.spawn(move || {
                    rows.iter().map(|(name, setup)| compare(name, *setup)).sum::<usize>()
                })
            })
            .collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).sum()
    });
    assert_eq!(compared, table.len() * REQUESTS.len());
}

#[test]
fn a_file_outside_the_sparse_checkout_is_not_staged_as_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    git(root, &["config", "core.sparseCheckout", "true"]);
    write(root, ".git/info/sparse-checkout", "/*\n!/dir/\n");
    git(root, &["read-tree", "-mu", "HEAD"]);
    let before = index_of(root);
    for path in ["dir/one.txt", "dir"] {
        assert!(!root.join(path).exists());
        assert!(git_engine::stage_file(root.to_str().unwrap(), path).is_err(), "{path}");
        assert_eq!(index_of(root), before, "{path}");
    }
    fs::remove_file(root.join("b.txt")).unwrap();
    git_engine::stage_file(root.to_str().unwrap(), "b.txt").unwrap();
    assert!(!index_of(root).contains("b.txt"));
}

#[test]
fn intent_to_add_gives_the_index_git_gives() {
    let directory = tempfile::tempdir().unwrap();
    let own = directory.path().join("own");
    let stock = directory.path().join("stock");
    fs::create_dir(&own).unwrap();
    seed(&own);
    write(&own, "planned.txt", "planned\n");
    write(&own, "folder/deep.txt", "deep\n");
    symlink("a.txt", own.join("second-link")).unwrap();
    write(&own, "dir/planned.txt", "planned\n");
    write(&own, "dir/two.txt", "edited\n");
    fs::remove_file(own.join("dir/one.txt")).unwrap();
    copy(&own, &stock);
    let paths = ["planned.txt", "folder", "second-link", "dir"];
    let marked = git_engine::intent_to_add_paths_with_retry(
        own.to_str().unwrap(),
        &paths.map(str::to_owned),
        &mut SystemIndexLockWait,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(marked, ["dir/planned.txt", "folder/deep.txt", "planned.txt", "second-link"]);
    git(&stock, &["add", "--intent-to-add", "--", "planned.txt", "folder", "second-link", "dir"]);
    assert_eq!(index_of(&own), index_of(&stock));
    let status = |root: &Path| test_support::git(root, &["status", "--porcelain=v2"]);
    assert_eq!(status(&own), status(&stock));
}

#[test]
fn staging_an_lfs_file_stores_its_object_without_git_lfs() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    git(root, &["config", "filter.lfs.clean", "git-lfs clean -- %f"]);
    git(root, &["config", "filter.lfs.process", "git-lfs filter-process"]);
    git(root, &["config", "filter.lfs.required", "true"]);
    write(root, ".gitattributes", "*.bin filter=lfs -text\n");
    write(root, "large.bin", "large content\n");
    stage(root, &["large.bin", ".gitattributes"], false).unwrap();
    let repo = Repository::open(root).unwrap();
    let entry = repo.index().unwrap().get_path(Path::new("large.bin"), 0).unwrap();
    let oid = "ca27f3a1fa46b52b9b770c0f09ec44d48b0f6a1e6b0c8955b8ac1976b6d6c3cb";
    assert_eq!(
        std::str::from_utf8(repo.find_blob(entry.id).unwrap().content()).unwrap(),
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 14\n")
    );
    let object = root.join(format!(".git/lfs/objects/{}/{}/{oid}", &oid[..2], &oid[2..4]));
    assert_eq!(fs::read_to_string(object).unwrap(), "large content\n");
    let commit = test_support::commit_index(&repo, "large", &test_support::test_signature());
    let created = add_worktree(root, "large-tree");
    assert_eq!(repo.head().unwrap().target(), Some(commit));
    assert_eq!(fs::read_to_string(created.join("large.bin")).unwrap(), "large content\n");
}

fn add_worktree(root: &Path, name: &str) -> std::path::PathBuf {
    git_engine::add_worktree_from_start(
        root.to_str().unwrap(),
        name,
        name,
        name,
        "HEAD",
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    root.join(name)
}

#[test]
fn encoded_files_come_back_byte_for_byte() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    let wide: Vec<u8> = "wide \u{e9}\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
    write(root, ".gitattributes", "wide.txt text working-tree-encoding=UTF-16LE\n");
    fs::write(root.join("wide.txt"), &wide).unwrap();
    stage(root, &["."], false).unwrap();
    let repo = Repository::open(root).unwrap();
    let entry = repo.index().unwrap().get_path(Path::new("wide.txt"), 0).unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), "wide \u{e9}\n".as_bytes());
    test_support::commit_index(&repo, "wide", &test_support::test_signature());
    assert_eq!(fs::read(add_worktree(root, "wide-tree").join("wide.txt")).unwrap(), wide);
}

#[test]
fn an_unknown_encoding_refuses_the_worktree_and_the_staging() {
    for attribute in ["working-tree-encoding=no-such-encoding", "working-tree-encoding"] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        seed(root);
        write(root, "wide.txt", "wide\n");
        git(root, &["add", "-A"]);
        write(root, ".gitattributes", &format!("wide.txt text {attribute}\n"));
        let repo = Repository::open(root).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(".gitattributes")).unwrap();
        index.write().unwrap();
        test_support::commit_index(&repo, "wide", &test_support::test_signature());
        let refused = git_engine::add_worktree_from_start(
            root.to_str().unwrap(),
            "refused",
            "refused",
            "refused",
            "HEAD",
            GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err();
        assert!(refused.to_string().contains("wide.txt"), "{refused}");
        assert!(!root.join("refused").exists());
        write(root, "wide.txt", "changed\n");
        let before = index_of(root);
        assert!(stage(root, &["wide.txt"], false).is_err());
        assert_eq!(index_of(root), before);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_file_name_that_is_not_utf8_is_filtered_like_every_other() {
    use std::os::unix::ffi::OsStrExt;
    let name = Path::new(std::ffi::OsStr::from_bytes(b"caf\xe9.up"));
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    git(root, &["config", "filter.upper.clean", "tr A-Z a-z"]);
    git(root, &["config", "filter.upper.smudge", "tr a-z A-Z"]);
    write(root, ".gitattributes", "*.up filter=upper\n");
    fs::write(root.join(name), "HELLO\n").unwrap();
    stage(root, &["."], false).unwrap();
    let repo = Repository::open(root).unwrap();
    let entry = repo.index().unwrap().get_path(name, 0).unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"hello\n");
    test_support::commit_index(&repo, "named", &test_support::test_signature());
    assert_eq!(fs::read(add_worktree(root, "named-tree").join(name)).unwrap(), b"HELLO\n");
}

#[test]
fn staging_and_worktree_creation_need_no_git_program() {
    if let Some(root) = std::env::var_os(NO_GIT_CHILD) {
        let root = Path::new(&root);
        assert_eq!(Command::new("git").output().unwrap_err().kind(), std::io::ErrorKind::NotFound);
        let created = add_worktree(root, "created");
        assert_eq!(fs::read_to_string(created.join("b.txt")).unwrap(), "second\n");
        assert_eq!(fs::read_link(created.join("link")).unwrap(), Path::new("a.txt"));
        stage(&created, &["."], false).unwrap();
        stage(root, &["b.txt", "loose.txt"], false).unwrap();
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    seed(root);
    write(root, "b.txt", "changed\n");
    write(root, "loose.txt", "loose\n");
    let programs = tempfile::tempdir().unwrap();
    symlink("/bin/sh", programs.path().join("sh")).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NO_GIT_TEST])
        .env(NO_GIT_CHILD, root)
        .env("PATH", programs.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    assert_eq!(
        test_support::git(root, &["diff", "--cached", "--name-status"]).trim(),
        "M\tb.txt\nA\tloose.txt"
    );
    let created = root.join("created");
    assert_eq!(test_support::git(&created, &["status", "--porcelain"]).trim(), "");
}
