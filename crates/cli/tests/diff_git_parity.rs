use crate::common;

use common::{assert_success, gv_in, json_in, AUTHOR, EMAIL, TRACKED};
use std::path::Path;
use std::process::{Command, Output};

const OTHER: &str = "nested/other.txt";
const DIRECTORY: &str = "nested";
const RENAMED: &str = "tracked_renamed.txt";
const RENAME_BASE: &str = "line1\nline2\nline3\nextra line\n";
const RENAME_EDITED: &str = "line1\nline2\nline3\nextra line\nfeature line\n";

fn stock_diff(repository: &Path, args: &[&str]) -> Output {
    Command::new("git").arg("-C").arg(repository).arg("diff").args(args).output().unwrap()
}

#[test]
fn patch_with_multiple_paths_matches_stock_git() {
    const FIRST: &str = "first.txt";
    const SECOND: &str = "second.txt";
    const OTHER: &str = "other.txt";

    let fixture = common::repository();
    let mut index = fixture.repo.index().unwrap();
    for path in [FIRST, SECOND, OTHER] {
        std::fs::write(fixture.path.join(path), "before\n").unwrap();
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[&parent]).unwrap();
    for path in [FIRST, SECOND, OTHER] {
        std::fs::write(fixture.path.join(path), "after\n").unwrap();
    }

    let stock = stock_diff(&fixture.path, &["--", SECOND, FIRST]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    assert_eq!(stock_text.matches("diff --git ").count(), 2);
    let human = gv_in(&fixture.path, ["diff", "--", SECOND, FIRST]);
    assert_eq!(human.status.code(), stock.status.code());
    let text = String::from_utf8(human.stdout).unwrap();
    let stock_headers: Vec<_> =
        stock_text.lines().filter(|line| line.starts_with("diff --git ")).collect();
    let headers: Vec<_> = text.lines().filter(|line| line.starts_with("diff --git ")).collect();
    assert_eq!(headers, stock_headers);
    assert!(text.contains("+after"), "{text}");
    assert!(!text.contains(OTHER), "{text}");

    let (exit, reply) = json_in(&fixture.path, ["diff", "--", SECOND, FIRST]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["newPath"], FIRST);
    assert_eq!(files[1]["newPath"], SECOND);

    let stock = stock_diff(&fixture.path, &["--", FIRST, FIRST, SECOND]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    let human = gv_in(&fixture.path, ["diff", "--", FIRST, FIRST, SECOND]);
    assert_eq!(human.status.code(), stock.status.code());
    let text = String::from_utf8(human.stdout).unwrap();
    let stock_headers: Vec<_> =
        stock_text.lines().filter(|line| line.starts_with("diff --git ")).collect();
    let headers: Vec<_> = text.lines().filter(|line| line.starts_with("diff --git ")).collect();
    assert_eq!(stock_headers.len(), 2);
    assert_eq!(headers, stock_headers);
}

#[test]
fn patch_with_repository_root_and_file_matches_stock_git() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();

    let stock = stock_diff(&fixture.path, &["--", ".", TRACKED]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    assert!(stock_text.contains(&format!("diff --git a/{TRACKED} b/{TRACKED}")));

    let human = gv_in(&fixture.path, ["diff", "--", ".", TRACKED]);
    assert_eq!(human.status.code(), stock.status.code());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("diff --git a/{TRACKED} b/{TRACKED}")), "{text}");
    assert_eq!(text.matches("diff --git ").count(), 1);

    let (exit, reply) = json_in(&fixture.path, ["diff", "--", ".", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn patch_with_repository_root_and_file_prints_nothing_when_clean() {
    let fixture = common::repository();
    let stock = stock_diff(&fixture.path, &["--", ".", TRACKED]);
    assert_eq!(stock.status.code(), Some(0));
    assert!(stock.stdout.is_empty());

    let human = gv_in(&fixture.path, ["diff", "--", ".", TRACKED]);
    assert_eq!(human.status.code(), stock.status.code());
    assert_eq!(human.stdout, stock.stdout);

    let (exit, reply) = json_in(&fixture.path, ["diff", "--", ".", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    assert!(reply["result"]["data"].as_array().unwrap().is_empty());
}

#[test]
fn patch_with_repository_root_and_file_omits_untracked_files() {
    const UNTRACKED: &str = "untracked.txt";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();

    let stock = stock_diff(&fixture.path, &["--", ".", TRACKED]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    assert_eq!(stock_text.matches("diff --git ").count(), 1);

    let human = gv_in(&fixture.path, ["diff", "--", ".", TRACKED]);
    assert_eq!(human.status.code(), stock.status.code());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("diff --git a/{TRACKED} b/{TRACKED}")), "{text}");
    assert!(!text.contains(UNTRACKED), "{text}");
    assert_eq!(text.matches("diff --git ").count(), 1);

    let (exit, reply) = json_in(&fixture.path, ["diff", "--", ".", TRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn patch_with_tracked_and_explicit_untracked_file_omits_untracked_file() {
    const UNTRACKED: &str = "untracked.txt";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    std::fs::write(fixture.path.join(UNTRACKED), "new\n").unwrap();

    let stock = stock_diff(&fixture.path, &["--", TRACKED, UNTRACKED]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    assert_eq!(stock_text.matches("diff --git ").count(), 1);

    let human = gv_in(&fixture.path, ["diff", "--", TRACKED, UNTRACKED]);
    assert_eq!(human.status.code(), stock.status.code());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(&format!("diff --git a/{TRACKED} b/{TRACKED}")), "{text}");
    assert!(!text.contains(UNTRACKED), "{text}");
    assert_eq!(text.matches("diff --git ").count(), 1);

    let (exit, reply) = json_in(&fixture.path, ["diff", "--", TRACKED, UNTRACKED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], TRACKED);
}

#[test]
fn patch_with_unchanged_paths_prints_nothing() {
    const OTHER: &str = "other.txt";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(OTHER), "unchanged\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(OTHER)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[&parent]).unwrap();
    assert_eq!(index.len(), 2);

    let stock = stock_diff(&fixture.path, &["--", TRACKED, OTHER]);
    assert_eq!(stock.status.code(), Some(0));
    assert!(stock.stdout.is_empty());

    let human = gv_in(&fixture.path, ["diff", "--", TRACKED, OTHER]);
    assert_eq!(human.status.code(), stock.status.code());
    assert!(human.stdout.is_empty(), "{}", String::from_utf8_lossy(&human.stdout));

    let (exit, reply) = json_in(&fixture.path, ["diff", "--", TRACKED, OTHER]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    assert!(reply["result"]["data"].as_array().unwrap().is_empty());
}

#[test]
fn directory_patch_includes_all_descendants_and_excludes_siblings() {
    const DIRECTORY_PATH: &str = "nested/";
    const FIRST: &str = "nested/first.txt";
    const SECOND: &str = "nested/deeper/second.txt";
    const SIBLING: &str = "nested-sibling.txt";
    const UNTRACKED: &str = "nested/untracked.txt";

    let fixture = common::repository();
    std::fs::create_dir_all(fixture.path.join("nested/deeper")).unwrap();
    for path in [FIRST, SECOND, SIBLING] {
        std::fs::write(fixture.path.join(path), "base\n").unwrap();
    }
    let mut index = fixture.repo.index().unwrap();
    for path in [FIRST, SECOND, SIBLING] {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[&parent]).unwrap();
    for path in [FIRST, SECOND, SIBLING] {
        std::fs::write(fixture.path.join(path), "changed\n").unwrap();
    }
    std::fs::write(fixture.path.join(UNTRACKED), "untracked\n").unwrap();

    let stock = stock_diff(&fixture.path, &["--", DIRECTORY_PATH]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    assert_eq!(stock_text.matches("diff --git ").count(), 2);
    let human = gv_in(&fixture.path, ["diff", DIRECTORY_PATH]);
    assert_eq!(human.status.code(), stock.status.code());
    let text = String::from_utf8(human.stdout).unwrap();
    for path in [FIRST, SECOND] {
        assert!(stock_text.contains(&format!("diff --git a/{path} b/{path}")));
        assert!(text.contains(&format!("diff --git a/{path} b/{path}")), "{text}");
    }
    assert_eq!(text.matches("diff --git ").count(), 2);
    assert!(!text.contains(SIBLING));
    assert!(!text.contains(UNTRACKED));

    let (exit, reply) = json_in(&fixture.path, ["diff", DIRECTORY_PATH]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), 2);

    let (hunk_exit, hunk_reply) = json_in(&fixture.path, ["diff", "--hunks", DIRECTORY_PATH]);
    assert_eq!(hunk_exit, 0);
    assert_success(&hunk_reply, "diff", "diffHunks");
    let hunks = hunk_reply["result"]["data"].as_array().unwrap();
    assert_eq!(hunks.len(), 2);
    for path in [FIRST, SECOND] {
        assert!(hunks.iter().any(|entry| entry["path"] == path));
    }
}

#[test]
fn directory_patch_keeps_a_rename_across_its_boundary() {
    const SOURCE: &str = "nested/source.txt";
    const DESTINATION: &str = "moved/source.txt";

    let fixture = common::repository();
    std::fs::create_dir_all(fixture.path.join("nested")).unwrap();
    std::fs::create_dir_all(fixture.path.join("moved")).unwrap();
    std::fs::write(fixture.path.join(SOURCE), RENAME_BASE).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(SOURCE)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let old = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "source", &tree, &[&parent])
        .unwrap();
    drop(tree);
    std::fs::rename(fixture.path.join(SOURCE), fixture.path.join(DESTINATION)).unwrap();
    std::fs::write(fixture.path.join(DESTINATION), RENAME_EDITED).unwrap();
    index.remove_path(Path::new(SOURCE)).unwrap();
    index.add_path(Path::new(DESTINATION)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(old).unwrap();
    let new = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "destination", &tree, &[&parent])
        .unwrap();
    let range = format!("{old}..{new}");

    for directory in ["nested/", "moved/"] {
        let (exit, reply) = json_in(&fixture.path, ["diff", "--range", &range, directory]);
        assert_eq!(exit, 0);
        assert_success(&reply, "diff", "diff");
        let files = reply["result"]["data"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["status"], "renamed");
        assert_eq!(files[0]["oldPath"], SOURCE);
        assert_eq!(files[0]["newPath"], DESTINATION);
        let text =
            String::from_utf8(gv_in(&fixture.path, ["diff", "--range", &range, directory]).stdout)
                .unwrap();
        assert!(text.contains("+feature line"), "{text}");

        let (exit, reply) =
            json_in(&fixture.path, ["diff", "--hunks", "--range", &range, directory]);
        assert_eq!(exit, 0);
        assert_success(&reply, "diff", "diffHunks");
        assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn trailing_slash_excludes_a_deleted_file_replaced_by_an_untracked_directory() {
    const COLLISION: &str = "collision";
    const CHILD: &str = "collision/child.txt";
    const DIRECTORY_PATH: &str = "collision/";

    let fixture = common::repository();
    std::fs::write(fixture.path.join(COLLISION), "tracked file\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(COLLISION)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "collision", &tree, &[&parent])
        .unwrap();
    std::fs::remove_file(fixture.path.join(COLLISION)).unwrap();
    std::fs::create_dir(fixture.path.join(COLLISION)).unwrap();
    std::fs::write(fixture.path.join(CHILD), "untracked\n").unwrap();

    let stock = stock_diff(&fixture.path, &["--", DIRECTORY_PATH]);
    assert_eq!(stock.status.code(), Some(0));
    assert!(stock.stdout.is_empty());
    for args in [vec!["diff", DIRECTORY_PATH], vec!["diff", "--hunks", DIRECTORY_PATH]] {
        let human = gv_in(&fixture.path, args);
        assert_eq!(human.status.code(), stock.status.code());
        assert!(human.stdout.is_empty(), "{}", String::from_utf8_lossy(&human.stdout));
    }
    let (exit, reply) = json_in(&fixture.path, ["diff", DIRECTORY_PATH]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diff");
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 0);
    let (exit, reply) = json_in(&fixture.path, ["diff", "--hunks", DIRECTORY_PATH]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffHunks");
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 0);
}

#[test]
fn exact_file_patch_and_hunks_do_not_read_an_unrelated_missing_blob() {
    const SELECTED: &str = "selected.txt";
    const UNRELATED: &str = "unrelated.txt";
    const OBJECT_PREFIX_LENGTH: usize = 2;

    let fixture = common::repository();
    for (path, body) in [(SELECTED, "selected old\n"), (UNRELATED, "unrelated old\n")] {
        std::fs::write(fixture.path.join(path), body).unwrap();
    }
    let mut index = fixture.repo.index().unwrap();
    for path in [SELECTED, UNRELATED] {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "two files", &tree, &[&parent])
        .unwrap();
    let unrelated_oid = tree.get_path(Path::new(UNRELATED)).unwrap().id().to_string();
    let (object_dir, object_file) = unrelated_oid.split_at(OBJECT_PREFIX_LENGTH);
    let object = fixture.repo.path().join("objects").join(object_dir).join(object_file);
    assert!(object.is_file());
    std::fs::write(fixture.path.join(SELECTED), "selected new\n").unwrap();
    std::fs::write(fixture.path.join(UNRELATED), "unrelated new\n").unwrap();
    std::fs::remove_file(object).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["diff", SELECTED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFile");
    assert_eq!(reply["result"]["data"]["newPath"], SELECTED);
    let (exit, reply) = json_in(&fixture.path, ["diff", "--hunks", SELECTED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffHunks");
    let hunks = reply["result"]["data"].as_array().unwrap();
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0]["path"], SELECTED);
}

#[test]
fn positional_hunk_range_matches_two_revisions_and_explicit_range() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let new = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "changed", &tree, &[&parent])
        .unwrap();
    let old = fixture.head.to_string();
    let new = new.to_string();
    let range = format!("{old}..{new}");

    let (range_exit, range_reply) = json_in(&fixture.path, ["diff", "--hunks", &range]);
    let (pair_exit, pair_reply) = json_in(&fixture.path, ["diff", "--hunks", &old, &new]);
    let (explicit_exit, explicit_reply) =
        json_in(&fixture.path, ["diff", "--hunks", "--range", &range]);
    assert_eq!(range_exit, 0);
    assert_eq!(pair_exit, range_exit);
    assert_eq!(explicit_exit, range_exit);
    assert_success(&range_reply, "diff", "diffHunks");
    let entries = range_reply["result"]["data"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(pair_reply["result"], range_reply["result"]);
    assert_eq!(explicit_reply["result"], range_reply["result"]);
}

#[test]
fn range_rename_matches_git_status_and_keeps_only_the_edit() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(TRACKED), RENAME_BASE).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let old = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "rename base", &tree, &[&parent])
        .unwrap();
    drop(tree);
    std::fs::rename(fixture.path.join(TRACKED), fixture.path.join(RENAMED)).unwrap();
    std::fs::write(fixture.path.join(RENAMED), RENAME_EDITED).unwrap();
    index.remove_path(Path::new(TRACKED)).unwrap();
    index.add_path(Path::new(RENAMED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(old).unwrap();
    let new = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "rename edit", &tree, &[&parent])
        .unwrap();
    let range = format!("{old}..{new}");

    let stock = stock_diff(&fixture.path, &["--name-status", &range]);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    let entries: Vec<_> = stock_text.lines().collect();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].starts_with('R'));
    assert!(entries[0].contains(TRACKED));
    assert!(entries[0].contains(RENAMED));

    let human = gv_in(&fixture.path, ["diff", "--range", &range]);
    assert_eq!(human.status.code(), stock.status.code());
    let human_text = String::from_utf8(human.stdout).unwrap();
    assert_eq!(human_text.matches("diff --git ").count(), entries.len());
    assert!(human_text.contains("+feature line\n"));
    assert!(!human_text.contains("-line1\n"));

    let (exit, reply) = json_in(&fixture.path, ["diff", "--range", &range]);
    assert_eq!(exit, stock.status.code().unwrap());
    assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), entries.len());
    assert_eq!(files[0]["status"], "renamed");
    assert_eq!(files[0]["oldPath"], TRACKED);
    assert_eq!(files[0]["newPath"], RENAMED);
}

fn expected_paths(repository: &Path, selector: &[&str]) -> Vec<String> {
    let mut args = selector.to_vec();
    args.push("--name-only");
    let output = stock_diff(repository, &args);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    let paths: Vec<_> = text.lines().map(str::to_owned).collect();
    assert!(!paths.is_empty());
    paths
}

fn assert_stat_parity(repository: &Path, selector: &[&str]) {
    let paths = expected_paths(repository, selector);
    let mut args = selector.to_vec();
    args.push("--stat");
    let stock = stock_diff(repository, &args);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    let mut numstat_args = selector.to_vec();
    numstat_args.push("--numstat");
    let numstat = stock_diff(repository, &numstat_args);
    assert_eq!(numstat.status.code(), Some(0));
    let numstat_text = String::from_utf8(numstat.stdout).unwrap();
    let counts: Vec<_> = numstat_text
        .lines()
        .map(|line| {
            let columns: Vec<_> = line.split('\t').collect();
            assert_eq!(columns.len(), 3);
            (columns[2], columns[0].parse::<u64>().unwrap(), columns[1].parse::<u64>().unwrap())
        })
        .collect();
    assert_eq!(counts.len(), paths.len());
    let mut gv_args = vec!["diff", "--stat"];
    gv_args.extend_from_slice(selector);
    let human = gv_in(repository, &gv_args);
    assert_eq!(human.status.code(), stock.status.code());
    let human_text = String::from_utf8(human.stdout).unwrap();
    assert_eq!(human_text, stock_text);
    let (exit, reply) = json_in(repository, &gv_args);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    let stats = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), paths.len());
    for (path, (count_path, added, deleted)) in paths.into_iter().zip(counts) {
        assert_eq!(path, count_path);
        assert!(stock_text.contains(&path), "{stock_text}");
        assert!(human_text.contains(&path), "{human_text}");
        let entry = stats.iter().find(|entry| entry["path"] == path).unwrap();
        assert_eq!(entry["additions"], added);
        assert_eq!(entry["deletions"], deleted);
    }
}

fn assert_name_parity(repository: &Path, selector: &[&str], path: &str) {
    let mut stock_args = selector.to_vec();
    stock_args.extend(["--name-only", "--", path]);
    let stock = stock_diff(repository, &stock_args);
    assert_eq!(stock.status.code(), Some(0));
    let stock_text = String::from_utf8(stock.stdout).unwrap();
    let expected: Vec<_> = stock_text.lines().collect();
    assert!(!expected.is_empty());
    let mut gv_args = vec!["diff", "--name-only"];
    gv_args.extend_from_slice(selector);
    gv_args.extend(["--", path]);
    let human = gv_in(repository, &gv_args);
    assert_eq!(human.status.code(), stock.status.code());
    assert_eq!(String::from_utf8(human.stdout).unwrap(), stock_text);
    let (exit, reply) = json_in(repository, &gv_args);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().unwrap();
    assert_eq!(files.len(), expected.len());
    for (file, path) in files.iter().zip(expected) {
        assert_eq!(file["newPath"], path);
    }
}

fn assert_unfiltered_name_parity(repository: &Path, selector: &[&str]) {
    let paths = expected_paths(repository, selector);
    let mut stock_args = selector.to_vec();
    stock_args.push("--name-only");
    let stock = stock_diff(repository, &stock_args);
    assert_eq!(stock.status.code(), Some(0));
    let mut gv_args = vec!["diff", "--name-only"];
    gv_args.extend_from_slice(selector);
    let human = gv_in(repository, &gv_args);
    assert_eq!(human.status.code(), stock.status.code());
    assert_eq!(human.stdout, stock.stdout);
    let (exit, reply) = json_in(repository, &gv_args);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffFiles");
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), paths.len());
}

#[test]
fn working_tree_cached_and_range_diff_modes_match_stock_git() {
    let fixture = common::repository();
    std::fs::create_dir_all(fixture.path.join(DIRECTORY)).unwrap();
    std::fs::write(fixture.path.join(OTHER), "base\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(OTHER)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let first = fixture.repo.find_commit(fixture.head).unwrap();
    let second = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&first])
        .unwrap();
    std::fs::write(fixture.path.join(TRACKED), "working\n").unwrap();
    std::fs::write(fixture.path.join(OTHER), "staged\n").unwrap();
    index.add_path(Path::new(OTHER)).unwrap();
    index.write().unwrap();

    assert_stat_parity(&fixture.path, &[]);
    assert_unfiltered_name_parity(&fixture.path, &[]);
    assert_name_parity(&fixture.path, &[], TRACKED);
    assert_stat_parity(&fixture.path, &["--cached"]);
    assert_unfiltered_name_parity(&fixture.path, &["--cached"]);
    assert_name_parity(&fixture.path, &["--cached"], OTHER);
    let range = format!("{}..{second}", fixture.head);
    assert_stat_parity(&fixture.path, &[&range]);
    assert_unfiltered_name_parity(&fixture.path, &[&range]);
    assert_name_parity(&fixture.path, &[&range], OTHER);
    assert_name_parity(&fixture.path, &[&range], DIRECTORY);
    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat", &range, "--", DIRECTORY]);
    assert_eq!(exit, 0);
    assert_success(&reply, "diff", "diffStats");
    let stats = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0]["path"], OTHER);
}

#[test]
fn untracked_files_are_omitted_from_stat_and_name_only() {
    let fixture = common::repository();
    assert_eq!(fixture.repo.index().unwrap().len(), 1);
    std::fs::write(fixture.path.join("untracked.txt"), "new\n").unwrap();
    for mode in ["--stat", "--name-only"] {
        let stock = stock_diff(&fixture.path, &[mode]);
        assert_eq!(stock.status.code(), Some(0));
        assert!(stock.stdout.is_empty());
        let human = gv_in(&fixture.path, ["diff", mode]);
        assert_eq!(human.status.code(), stock.status.code());
        assert_eq!(human.stdout, stock.stdout);
        let (exit, reply) = json_in(&fixture.path, ["diff", mode]);
        assert_eq!(exit, 0);
        assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 0);
        let stock_path = stock_diff(&fixture.path, &[mode, "--", "untracked.txt"]);
        assert_eq!(stock_path.status.code(), Some(0));
        let human_path = gv_in(&fixture.path, ["diff", mode, "--", "untracked.txt"]);
        assert_eq!(human_path.status.code(), stock_path.status.code());
        assert_eq!(human_path.stdout, stock_path.stdout);
        let (path_exit, path_reply) = json_in(&fixture.path, ["diff", mode, "--", "untracked.txt"]);
        assert_eq!(path_exit, 0);
        assert_eq!(path_reply["result"]["data"].as_array().unwrap().len(), 0);
    }
    std::fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    assert_stat_parity(&fixture.path, &[]);
    assert_unfiltered_name_parity(&fixture.path, &[]);
}

#[test]
fn binary_stat_reports_old_and_new_bytes_like_stock_git() {
    const BINARY_BODY: &[u8] = b"\0new payload";
    let fixture = common::repository();
    let old_bytes = std::fs::metadata(fixture.path.join(TRACKED)).unwrap().len();
    std::fs::write(fixture.path.join(TRACKED), BINARY_BODY).unwrap();
    for selector in [None, Some("--cached")] {
        if selector.is_some() {
            let mut index = fixture.repo.index().unwrap();
            index.add_path(Path::new(TRACKED)).unwrap();
            index.write().unwrap();
        }
        let args: Vec<_> = selector.into_iter().chain(std::iter::once("--stat")).collect();
        let stock = stock_diff(&fixture.path, &args);
        assert_eq!(stock.status.code(), Some(0));
        let stock_text = String::from_utf8(stock.stdout).unwrap();
        assert!(stock_text.contains(&format!("Bin {old_bytes} -> {} bytes", BINARY_BODY.len())));
        let mut gv_args = vec!["diff", "--stat"];
        gv_args.extend(selector);
        let human = gv_in(&fixture.path, &gv_args);
        assert_eq!(human.status.code(), stock.status.code());
        assert_eq!(String::from_utf8(human.stdout).unwrap(), stock_text);
        let (exit, reply) = json_in(&fixture.path, &gv_args);
        assert_eq!(exit, 0);
        assert_success(&reply, "diff", "diffStats");
        let stats = reply["result"]["data"].as_array().unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0]["path"], TRACKED);
        assert_eq!(stats[0]["binary"], true);
        assert_eq!(stats[0]["oldBytes"], old_bytes);
        assert_eq!(stats[0]["newBytes"].as_u64(), Some(BINARY_BODY.len() as u64));
    }
}

#[test]
fn attributes_binary_stat_reports_nonempty_bytes_like_stock_git() {
    const BINARY_PATH: &str = "payload.dat";
    const OLD_BODY: &[u8] = b"original binary payload\n";
    const NEW_BODY: &[u8] = b"replacement payload with more bytes\n";
    let fixture = common::repository();
    std::fs::write(fixture.path.join(".gitattributes"), "*.dat binary\n").unwrap();
    std::fs::write(fixture.path.join(BINARY_PATH), OLD_BODY).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(".gitattributes")).unwrap();
    index.add_path(Path::new(BINARY_PATH)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "binary attributes", &tree, &[&parent])
        .unwrap();
    std::fs::write(fixture.path.join(BINARY_PATH), NEW_BODY).unwrap();

    for selector in [None, Some("--cached")] {
        if selector.is_some() {
            index.add_path(Path::new(BINARY_PATH)).unwrap();
            index.write().unwrap();
        }
        let args: Vec<_> = selector.into_iter().chain(std::iter::once("--stat")).collect();
        let stock = stock_diff(&fixture.path, &args);
        assert_eq!(stock.status.code(), Some(0));
        let stock_text = String::from_utf8(stock.stdout).unwrap();
        assert!(stock_text.contains(&format!(
            "Bin {} -> {} bytes",
            OLD_BODY.len(),
            NEW_BODY.len()
        )));
        let mut gv_args = vec!["diff", "--stat"];
        gv_args.extend(selector);
        let human = gv_in(&fixture.path, &gv_args);
        assert_eq!(human.status.code(), stock.status.code());
        assert_eq!(String::from_utf8(human.stdout).unwrap(), stock_text);
        let (exit, reply) = json_in(&fixture.path, &gv_args);
        assert_eq!(exit, 0);
        assert_success(&reply, "diff", "diffStats");
        let stats = reply["result"]["data"].as_array().unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0]["path"], BINARY_PATH);
        assert_eq!(stats[0]["binary"], true);
        assert_eq!(stats[0]["oldBytes"].as_u64(), Some(OLD_BODY.len() as u64));
        assert_eq!(stats[0]["newBytes"].as_u64(), Some(NEW_BODY.len() as u64));
    }
}

#[test]
fn double_dot_path_after_separator_is_a_literal_path() {
    const DOUBLE_DOT_PATH: &str = "a..b.txt";
    let fixture = common::repository();
    std::fs::write(fixture.path.join(DOUBLE_DOT_PATH), "base\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(DOUBLE_DOT_PATH)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "double dot", &tree, &[&parent])
        .unwrap();
    std::fs::write(fixture.path.join(DOUBLE_DOT_PATH), "changed\n").unwrap();
    assert_name_parity(&fixture.path, &[], DOUBLE_DOT_PATH);
    let stock = stock_diff(&fixture.path, &["--stat", "--", DOUBLE_DOT_PATH]);
    assert_eq!(stock.status.code(), Some(0));
    let human = gv_in(&fixture.path, ["diff", "--stat", "--", DOUBLE_DOT_PATH]);
    assert_eq!(human.status.code(), stock.status.code());
    assert_eq!(human.stdout, stock.stdout);
    let (exit, reply) = json_in(&fixture.path, ["diff", "--stat", "--", DOUBLE_DOT_PATH]);
    assert_eq!(exit, 0);
    assert_eq!(reply["result"]["data"].as_array().unwrap().len(), 1);
}
