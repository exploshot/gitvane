use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use git_engine::{
    MAX_NAMED_STATUS_PATHS, RepositoryWatchImpact, get_repository_status,
    repository_watch_relevance, status_of_named_paths,
};

use crate::status_matches_git::{Setup, git, seed, write};

struct Case {
    name: &'static str,
    before: Setup,
    change: Setup,
    paths: &'static [&'static str],
    merged: bool,
}

fn nothing(_: &Path) {}

fn untracked_file(root: &Path) {
    write(root, "dir/new.txt", "new\n");
}

fn edit_tracked(root: &Path) {
    write(root, "b.txt", "edited\n");
}

fn staged_then_edited(root: &Path) {
    edit_tracked(root);
    git(root, &["add", "b.txt"]);
}

fn staged_rename(root: &Path) {
    git(root, &["mv", "a.txt", "renamed.txt"]);
}

fn gitlink(root: &Path) {
    let head = git2::Repository::open(root).unwrap().head().unwrap().target().unwrap();
    let link = format!("160000,{head},module");
    git(root, &["update-index", "--add", "--cacheinfo", &link]);
    write(root, "module/inner.txt", "inner\n");
}

fn skipped_entry(root: &Path) {
    git(root, &["update-index", "--skip-worktree", "b.txt"]);
}

fn ignoring_case(root: &Path) {
    git(root, &["config", "core.ignoreCase", "true"]);
}

fn nested_repository(root: &Path) {
    write(root, "nested/inner.txt", "one\n");
    git(&root.join("nested"), &["init", "-q"]);
}

fn cases() -> Vec<Case> {
    let case = |name, before, change, paths, merged| Case { name, before, change, paths, merged };
    vec![
        case("edit", nothing, edit_tracked, &["b.txt"], true),
        case(
            "edit between others",
            |root| write(root, "dir-near.txt", "changed\n"),
            |root| write(root, "dir/one.txt", "changed\n"),
            &["dir/one.txt"],
            true,
        ),
        case(
            "delete",
            nothing,
            |root| fs::remove_file(root.join("b.txt")).unwrap(),
            &["b.txt"],
            true,
        ),
        case(
            "staged and edited",
            staged_then_edited,
            |root| write(root, "b.txt", "x\n"),
            &["b.txt"],
            true,
        ),
        case(
            "edit of a staged rename",
            staged_rename,
            |root| write(root, "renamed.txt", "more\n"),
            &["renamed.txt"],
            true,
        ),
        case("passing temporary file", nothing, nothing, &["b.txt.tmp"], true),
        case(
            "edit of an untracked file",
            untracked_file,
            |root| write(root, "dir/new.txt", "newer\n"),
            &["dir/new.txt"],
            true,
        ),
        case(
            "removed untracked file",
            untracked_file,
            |root| fs::remove_file(root.join("dir/new.txt")).unwrap(),
            &["dir/new.txt"],
            true,
        ),
        case(
            "edit inside a nested repository",
            nested_repository,
            |root| write(root, "nested/inner.txt", "two\n"),
            &["nested/inner.txt"],
            false,
        ),
        case("new file", nothing, untracked_file, &["dir/new.txt"], false),
        case(
            "file became a folder",
            nothing,
            |root| {
                fs::remove_file(root.join("b.txt")).unwrap();
                write(root, "b.txt/inner", "inner\n");
            },
            &["b.txt"],
            false,
        ),
        case(
            "file renamed",
            nothing,
            |root| fs::rename(root.join("b.txt"), root.join("c.txt")).unwrap(),
            &["b.txt", "c.txt"],
            false,
        ),
        case(
            "ignore rules",
            untracked_file,
            |root| write(root, ".gitignore", "new.txt\n"),
            &[".gitignore"],
            false,
        ),
        case(
            "case only rename",
            ignoring_case,
            |root| fs::rename(root.join("b.txt"), root.join("B.txt")).unwrap(),
            &["B.txt", "b.txt"],
            false,
        ),
        case("sparse entry", skipped_entry, edit_tracked, &["b.txt"], false),
        case("beside a submodule", gitlink, edit_tracked, &["b.txt"], false),
        case(
            "intent to add",
            |root| {
                untracked_file(root);
                git(root, &["add", "-N", "dir/new.txt"]);
            },
            edit_tracked,
            &["b.txt"],
            false,
        ),
    ]
}

fn named(paths: &[&str]) -> BTreeSet<PathBuf> {
    paths.iter().map(PathBuf::from).collect()
}

#[test]
fn named_paths_give_the_list_of_the_full_walk() {
    let mut compared = 0;
    for case in cases() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        seed(root);
        (case.before)(root);
        let path = root.to_str().unwrap();
        let previous = get_repository_status(path).unwrap();
        (case.change)(root);
        let merged = status_of_named_paths(path, &previous, &named(case.paths)).unwrap();
        assert_eq!(merged.is_some(), case.merged, "{}", case.name);
        let full = get_repository_status(path).unwrap();
        if let Some(merged) = merged {
            assert_eq!(format!("{merged:?}"), format!("{full:?}"), "{}", case.name);
            compared += 1;
        }
    }
    assert_eq!(compared, cases().iter().filter(|case| case.merged).count());
    assert!(compared > 0);
}

#[test]
fn more_paths_than_the_limit_take_the_full_walk() {
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    let path = root.path().to_str().unwrap();
    let previous = get_repository_status(path).unwrap();
    let paths = (0..=MAX_NAMED_STATUS_PATHS).map(|number| PathBuf::from(format!("f{number}")));
    let merged = status_of_named_paths(path, &previous, &paths.collect()).unwrap();
    assert!(merged.is_none());
}

#[test]
fn index_branch_rule_and_overflow_changes_forget_the_named_paths() {
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    write(root.path(), "dir/.gitignore", "*\n");
    let root = root.path().canonicalize().unwrap();
    let relevance = repository_watch_relevance(root.to_str().unwrap()).unwrap();
    let impact = |path: &str| relevance.impact(&[root.join(path)]).unwrap();
    assert!(impact("b.txt").named_paths().is_some());
    let full = [".git/index", ".git/HEAD", ".git/refs/heads/other", "dir/.gitignore"];
    let walks = full.map(&impact).into_iter().chain([RepositoryWatchImpact::everything()]);
    for (number, walk) in walks.enumerate() {
        assert!(!walk.is_none(), "{number}");
        let mut merged = impact("b.txt");
        merged.merge(walk);
        assert!(merged.named_paths().is_none(), "{number}");
    }
}

#[test]
fn an_edited_rule_file_outside_the_tree_takes_the_full_walk() {
    let outside = tempfile::tempdir().unwrap();
    let excludes = outside.path().join("excludes");
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    fs::write(&excludes, "").unwrap();
    git(root.path(), &["config", "core.excludesFile", excludes.to_str().unwrap()]);
    let path = root.path().to_str().unwrap();
    for file in [excludes.clone(), root.path().join(".git/info/attributes")] {
        let previous = get_repository_status(path).unwrap();
        let paths = named(&["b.txt"]);
        assert!(status_of_named_paths(path, &previous, &paths).unwrap().is_some());
        fs::write(&file, "*.env\n").unwrap();
        assert!(status_of_named_paths(path, &previous, &paths).unwrap().is_none());
    }
}
