use crate::common;

use common::{assert_failure, assert_success, gv_in, json_in};
use std::{collections::BTreeMap, path::Path, process::Command, time::SystemTime};

const INTEGRATION_BASE_CONFIG: &str = "gitvane.integrationBase";

#[cfg(unix)]
const SCRIPT_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/body-shim.sh");

#[cfg(unix)]
#[test]
fn worktree_add_honors_command_scope_hooks_like_git() {
    let fixture = common::repository();
    let hooks = fixture.temp.path().join("caller-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    let mut body = hook.as_os_str().to_os_string();
    body.push(".body");
    std::fs::write(
        body,
        "#!/bin/sh\nprintf '%s\\n' \"$GIT_CONFIG_COUNT\" >> \"$GITVANE_HOOK_TRACE\"\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(SCRIPT_SHIM, &hook).unwrap();
    let trace = fixture.temp.path().join("hook-trace");
    let stock_path = fixture.temp.path().join("stock-linked");
    let stock = Command::new("git")
        .args(["worktree", "add", "-b", "stock-linked"])
        .arg(&stock_path)
        .current_dir(&fixture.path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", &hooks)
        .env("GITVANE_HOOK_TRACE", &trace)
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    assert_eq!(std::fs::read_to_string(&trace).unwrap(), "1\n");
    let gv = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["worktree", "add", "gv-linked", "--repo"])
        .arg(&fixture.path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", &hooks)
        .env("GITVANE_HOOK_TRACE", &trace)
        .output()
        .unwrap();
    assert!(gv.status.success(), "{}", String::from_utf8_lossy(&gv.stderr));
    assert_eq!(std::fs::read_to_string(trace).unwrap(), "1\n1\n");
}

fn configure_integration_base(repo: &git2::Repository) {
    let head = repo.head().expect("integration branch must resolve");
    repo.config()
        .expect("repository config must load")
        .set_str(INTEGRATION_BASE_CONFIG, head.name().expect("integration branch must be named"))
        .expect("integration base must be configured");
}

fn file_states(root: &Path) -> BTreeMap<std::path::PathBuf, (Vec<u8>, SystemTime)> {
    let mut states = BTreeMap::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            states.extend(file_states(&path));
        } else {
            let metadata = path.metadata().unwrap();
            states
                .insert(path.clone(), (std::fs::read(path).unwrap(), metadata.modified().unwrap()));
        }
    }
    states
}

#[test]
fn standalone_binary_lists_real_linked_worktree_without_changing_repository() {
    let temp = tempfile::tempdir().unwrap();
    let main_path = temp.path().join("main repository");
    let repo = git2::Repository::init(&main_path).unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("CLI fixture", "cli@example.invalid").unwrap();
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let commit = repo.find_commit(oid).unwrap();
    let branch = repo.branch("linked", &commit, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked_path = temp.path().join("linked repository");
    repo.worktree("linked", &linked_path, Some(&options)).unwrap();
    let expected_population = repo.worktrees().unwrap().len() + 1;
    assert!(expected_population > 1);
    let before = file_states(temp.path());
    assert!(!before.is_empty());
    let output = gv_in(&main_path, ["worktree", "list", "--json"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_success(&reply, "worktree.list", "worktrees");
    let worktrees = reply["result"]["data"].as_array().unwrap();
    assert_eq!(worktrees.len(), expected_population);
    for path in [&main_path, &linked_path] {
        let canonical = path.canonicalize().unwrap();
        let item =
            worktrees.iter().find(|item| item["path"] == canonical.to_str().unwrap()).unwrap();
        assert_eq!(item["headOid"], oid.to_string());
    }
    assert_eq!(file_states(temp.path()), before);
    assert_eq!(repo.head().unwrap().target(), Some(oid));
}

#[test]
fn worktree_add_from_a_linked_worktree_of_a_bare_repository_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let bare_path = temp.path().join("bare.git");
    let repo = git2::Repository::init_bare(&bare_path).unwrap();
    let tree_oid = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("CLI fixture", "cli@example.invalid").unwrap();
    let oid = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "fixture", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let commit = repo.find_commit(oid).unwrap();
    let branch = repo.branch("linked", &commit, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked_path = temp.path().join("linked");
    repo.worktree("linked", &linked_path, Some(&options)).unwrap();
    drop(branch);
    drop(commit);
    drop(tree);

    let (exit, reply) = json_in(&linked_path, ["worktree", "add", "second", "main"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert_eq!(data["worktree"]["headOid"], oid.to_string());
    assert_eq!(data["worktree"]["branchName"], "main");

    assert!(repo.find_worktree("second").is_ok());
}

#[test]
fn human_table_and_json_describe_the_same_repository() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["worktree", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(human.stderr.is_empty());
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.starts_with("Worktrees\nBRANCH"));
    let (exit, reply) = json_in(&fixture.path, ["worktree", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.list", "worktrees");
    let rows = reply["result"]["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    for row in rows {
        assert!(human.contains(row["path"].as_str().unwrap()));
    }
    assert_eq!(human.lines().count(), rows.len() + 2);
}

#[test]
fn worktree_add_creates_a_linked_worktree_with_a_derived_branch() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "wt-add"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktree");
    let data = &reply["result"]["data"];
    assert_eq!(data["isCurrent"], false);
    assert_eq!(data["worktree"]["branchName"], "wt-add");
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("wt-add").is_ok());
    let branch = repo.find_branch("wt-add", git2::BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
}

#[test]
fn worktree_add_from_subdirectory_matches_git_path_placement() {
    let fixture = common::repository();
    let nested = fixture.path.join("nested");
    std::fs::create_dir(&nested).unwrap();
    let stock = Command::new("git")
        .current_dir(&nested)
        .args(["worktree", "add", "../stock-linked"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let (exit, reply) = json_in(&nested, ["worktree", "add", "../gv-linked"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add", "addWorktree");
    assert!(fixture.path.join("stock-linked").is_dir());
    assert!(fixture.path.join("gv-linked").is_dir());
}

#[test]
fn worktree_add_with_explicit_branch_and_name_uses_them() {
    let fixture = common::repository();
    let (exit, reply) = json_in(
        &fixture.path,
        ["worktree", "add", "wt-custom", "--branch", "custom-branch", "--name", "custom-name"],
    );
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktree");
    assert_eq!(reply["result"]["data"]["worktree"]["branchName"], "custom-branch");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("custom-name").is_ok());
    assert!(repo.find_branch("custom-branch", git2::BranchType::Local).is_ok());
}

#[test]
fn worktree_add_bare_start_point_at_a_commit_detaches_head_like_stock_git() {
    let fixture = common::repository();
    let commit = fixture.head.to_string();

    let stock_path = fixture.temp.path().join("stock-detached");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), &commit])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_repo = git2::Repository::open(&stock_path).unwrap();
    assert!(stock_repo.head_detached().unwrap());
    assert_eq!(stock_repo.head().unwrap().target(), Some(fixture.head));

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-detached", &commit]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert!(data["worktree"]["branchName"].is_null());
    assert_eq!(data["worktree"]["headOid"], commit);
    assert_eq!(data["isCurrent"], false);

    let worktree_path = data["worktree"]["path"].as_str().unwrap();
    let worktree_repo = git2::Repository::open(worktree_path).unwrap();
    assert!(worktree_repo.head_detached().unwrap());
    assert_eq!(worktree_repo.head().unwrap().target(), Some(fixture.head));

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("gv-detached").is_ok());
    let local_branch_population = repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(local_branch_population >= 1);
    assert!(repo.branches(Some(git2::BranchType::Local)).unwrap().all(|entry| {
        let (branch, _) = entry.unwrap();
        !branch.name().unwrap().unwrap().starts_with("gv-worktree-detach/")
    }));
}

#[test]
fn worktree_add_detached_uses_the_commit_oid_and_repository_root() {
    let fixture = common::repository();
    let original = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = original.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let later =
        fixture.repo.commit(None, &signature, &signature, "later", &tree, &[&original]).unwrap();
    let oid = fixture.head.to_string();
    fixture.repo.branch(&oid, &fixture.repo.find_commit(later).unwrap(), false).unwrap();
    let nested = fixture.path.join("nested");
    std::fs::create_dir(&nested).unwrap();

    let (exit, reply) = json_in(
        &nested,
        ["worktree", "add-detached", "detached-checkout", &oid, "--name", "detached-admin"],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add-detached", "addDetachedWorktree");
    let data = &reply["result"]["data"];
    assert_eq!(data["worktree"]["path"], fixture.path.join("detached-checkout").to_str().unwrap());
    assert_eq!(data["worktree"]["headOid"], oid);
    assert!(data["worktree"]["branchName"].is_null());
    assert_eq!(data["isCurrent"], false);
    let linked = git2::Repository::open(fixture.path.join("detached-checkout")).unwrap();
    assert!(linked.head_detached().unwrap());
    assert_eq!(linked.head().unwrap().target(), Some(fixture.head));
    assert!(fixture.repo.find_worktree("detached-admin").is_ok());
    let oid_branch = fixture.repo.find_branch(&oid, git2::BranchType::Local).unwrap();
    assert_eq!(oid_branch.get().target(), Some(later));
}

#[test]
fn worktree_add_detached_refuses_revisions_that_are_not_full_commit_oids() {
    const ABBREVIATION_LENGTH: usize = 8;
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    for revision in ["HEAD", &oid[..ABBREVIATION_LENGTH]] {
        let (exit, reply) = json_in(
            &fixture.path,
            ["worktree", "add-detached", "refused-revision", revision, "--name", "refused"],
        );
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
        assert!(reply["message"].as_str().unwrap().contains("commit OID"));
        assert!(!fixture.path.join("refused-revision").exists());
    }
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 0);
}

#[test]
fn worktree_add_detached_accepts_an_absolute_path_outside_the_repository() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let outside = fixture.temp.path().canonicalize().unwrap().join("outside-detached");
    assert!(outside.is_absolute());
    assert!(!outside.starts_with(&fixture.path));
    assert!(!outside.exists());

    let (exit, reply) = json_in(
        &fixture.path,
        ["worktree", "add-detached", outside.to_str().unwrap(), &oid, "--name", "outside-admin"],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add-detached", "addDetachedWorktree");
    let data = &reply["result"]["data"];
    assert_eq!(data["worktree"]["path"], outside.to_str().unwrap());
    assert_eq!(data["worktree"]["headOid"], oid);
    assert!(data["worktree"]["branchName"].is_null());
    assert_eq!(data["isCurrent"], false);
    let linked = git2::Repository::open(&outside).unwrap();
    assert!(linked.head_detached().unwrap());
    assert_eq!(linked.head().unwrap().target(), Some(fixture.head));
    assert_eq!(
        std::fs::read(outside.join(common::TRACKED)).unwrap(),
        std::fs::read(fixture.path.join(common::TRACKED)).unwrap()
    );
    assert_eq!(fixture.repo.find_worktree("outside-admin").unwrap().path(), outside);
}

#[test]
fn worktree_add_detached_refuses_paths_inside_repository_metadata() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let gitdir_target = fixture.repo.path().join("metadata-target");
    let refs = fixture.repo.path().join("refs");
    let before = file_states(&refs);
    assert!(!before.is_empty());
    for path in [
        gitdir_target.to_str().unwrap(),
        "../repository/.git/metadata-target",
        ".git/metadata-target",
    ] {
        let (exit, reply) =
            json_in(&fixture.path, ["worktree", "add-detached", path, &oid, "--name", "refused"]);
        assert_eq!(exit, 1, "{reply}");
        assert_failure(&reply, "worktree", "internal");
        assert!(reply["message"].as_str().unwrap().contains("repository metadata"), "{reply}");
        assert!(!gitdir_target.exists());
        assert_eq!(file_states(&refs), before);
        assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.head));
        assert!(!fixture.repo.path().join("worktrees").join("refused").exists());
    }
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 0);
}

#[test]
fn worktree_add_detached_refuses_an_occupied_path_and_duplicate_name() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let occupied = fixture.temp.path().canonicalize().unwrap().join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    std::fs::write(occupied.join("existing"), "keep").unwrap();
    let (exit, reply) = json_in(
        &fixture.path,
        ["worktree", "add-detached", occupied.to_str().unwrap(), &oid, "--name", "detached-admin"],
    );
    assert_eq!(exit, 1, "{reply}");
    assert_failure(&reply, "worktree", "internal");
    assert!(reply["message"].as_str().unwrap().contains("not an empty directory"));
    assert_eq!(std::fs::read_to_string(occupied.join("existing")).unwrap(), "keep");
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 0);

    let (exit, added) = json_in(
        &fixture.path,
        ["worktree", "add-detached", "first-detached", &oid, "--name", "detached-admin"],
    );
    assert_eq!(exit, 0, "{added}");
    let (exit, reply) = json_in(
        &fixture.path,
        ["worktree", "add-detached", "second-detached", &oid, "--name", "detached-admin"],
    );
    assert_eq!(exit, 1, "{reply}");
    assert_failure(&reply, "worktree", "internal");
    assert!(reply["message"].as_str().unwrap().contains("worktree name already exists"));
    assert!(!fixture.path.join("second-detached").exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);
}

#[test]
fn worktree_add_bare_start_point_at_a_tag_detaches_head_like_stock_git() {
    let fixture = common::repository();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.tag_lightweight("v-stock", commit.as_object(), false).unwrap();
    fixture.repo.tag_lightweight("v-gv", commit.as_object(), false).unwrap();
    drop(commit);

    let stock_path = fixture.temp.path().join("stock-tag-detached");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), "v-stock"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_repo = git2::Repository::open(&stock_path).unwrap();
    assert!(stock_repo.head_detached().unwrap());
    assert_eq!(stock_repo.head().unwrap().target(), Some(fixture.head));

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-tag-detached", "v-gv"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert!(data["worktree"]["branchName"].is_null());
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let worktree_path = data["worktree"]["path"].as_str().unwrap();
    let worktree_repo = git2::Repository::open(worktree_path).unwrap();
    assert!(worktree_repo.head_detached().unwrap());
    assert_eq!(worktree_repo.head().unwrap().target(), Some(fixture.head));
}

#[test]
fn worktree_add_bare_start_point_of_explicit_head_detaches_like_stock_git() {
    let fixture = common::repository();

    let stock_path = fixture.temp.path().join("stock-explicit-head");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), "HEAD"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_repo = git2::Repository::open(&stock_path).unwrap();
    assert!(stock_repo.head_detached().unwrap());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-explicit-head", "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert!(data["worktree"]["branchName"].is_null());
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let worktree_path = data["worktree"]["path"].as_str().unwrap();
    let worktree_repo = git2::Repository::open(worktree_path).unwrap();
    assert!(worktree_repo.head_detached().unwrap());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_branch("gv-explicit-head", git2::BranchType::Local).is_err());
}

#[test]
fn worktree_add_bare_start_point_matching_a_unique_remote_tracking_branch_checks_it_out_like_stock_git()
 {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/repository.git").unwrap();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.reference("refs/remotes/origin/feature-stock", commit.id(), false, "").unwrap();
    fixture.repo.reference("refs/remotes/origin/feature-gv", commit.id(), false, "").unwrap();
    drop(commit);

    let stock_path = fixture.temp.path().join("stock-tracking");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), "feature-stock"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_repo = git2::Repository::open(&stock_path).unwrap();
    assert!(!stock_repo.head_detached().unwrap());
    assert_eq!(stock_repo.head().unwrap().shorthand().unwrap(), "feature-stock");

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-tracking", "feature-gv"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert_eq!(data["worktree"]["branchName"], "feature-gv");
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let worktree_path = data["worktree"]["path"].as_str().unwrap();
    let worktree_repo = git2::Repository::open(worktree_path).unwrap();
    assert!(!worktree_repo.head_detached().unwrap());
    assert_eq!(worktree_repo.head().unwrap().shorthand().unwrap(), "feature-gv");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let branch = repo.find_branch("feature-gv", git2::BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
    let upstream = branch.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), "refs/remotes/origin/feature-gv");
}

#[test]
fn worktree_add_bare_start_point_prefers_a_tag_over_a_same_named_remote_tracking_branch_like_stock_git()
 {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/repository.git").unwrap();
    let tag_target = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.tag_lightweight("v2", tag_target.as_object(), false).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let tree = tag_target.tree().unwrap();
    let other_oid = fixture
        .repo
        .commit(None, &signature, &signature, "other tip", &tree, &[&tag_target])
        .unwrap();
    assert_ne!(other_oid, fixture.head);
    fixture.repo.reference("refs/remotes/origin/v2", other_oid, false, "").unwrap();
    drop(tag_target);
    drop(tree);

    let stock_path = fixture.temp.path().join("stock-tag-precedence");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), "v2"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_repo = git2::Repository::open(&stock_path).unwrap();
    assert!(stock_repo.head_detached().unwrap());
    assert_eq!(stock_repo.head().unwrap().target(), Some(fixture.head));

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-tag-precedence", "v2"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert!(data["worktree"]["branchName"].is_null());
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let worktree_path = data["worktree"]["path"].as_str().unwrap();
    let worktree_repo = git2::Repository::open(worktree_path).unwrap();
    assert!(worktree_repo.head_detached().unwrap());
    assert_eq!(worktree_repo.head().unwrap().target(), Some(fixture.head));

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_branch("v2", git2::BranchType::Local).is_err());
}

#[test]
fn worktree_add_bare_start_point_ambiguous_across_remotes_honours_checkout_default_remote() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/origin.git").unwrap();
    fixture.repo.remote("upstream", "https://example.invalid/upstream.git").unwrap();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.reference("refs/remotes/origin/feature", commit.id(), false, "").unwrap();
    fixture.repo.reference("refs/remotes/upstream/feature", commit.id(), false, "").unwrap();
    drop(commit);
    fixture.repo.config().unwrap().set_str("checkout.defaultRemote", "origin").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-default-remote", "feature"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert_eq!(data["worktree"]["branchName"], "feature");
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let branch = repo.find_branch("feature", git2::BranchType::Local).unwrap();
    let upstream = branch.upstream().unwrap();
    assert_eq!(upstream.get().name().unwrap(), "refs/remotes/origin/feature");
}

#[test]
fn worktree_add_bare_start_point_ambiguous_across_remotes_without_default_remote_fails_like_stock_git()
 {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/origin.git").unwrap();
    fixture.repo.remote("upstream", "https://example.invalid/upstream.git").unwrap();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.reference("refs/remotes/origin/feature", commit.id(), false, "").unwrap();
    fixture.repo.reference("refs/remotes/upstream/feature", commit.id(), false, "").unwrap();
    drop(commit);

    let stock_path = fixture.temp.path().join("stock-ambiguous");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), "feature"])
        .output()
        .unwrap();
    assert!(!stock.status.success());
    assert!(!stock_path.exists());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-ambiguous", "feature"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure", "{reply}");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_branch("feature", git2::BranchType::Local).is_err());
}

#[test]
fn worktree_add_bare_start_point_naming_a_branch_checks_it_out_like_stock_git() {
    let fixture = common::repository();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("feature-stock", &commit, false).unwrap();
    fixture.repo.branch("feature-gv", &commit, false).unwrap();
    drop(commit);

    let stock_path = fixture.temp.path().join("stock-checkout");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), "feature-stock"])
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_repo = git2::Repository::open(&stock_path).unwrap();
    assert!(!stock_repo.head_detached().unwrap());
    assert_eq!(stock_repo.head().unwrap().shorthand().unwrap(), "feature-stock");

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-checkout", "feature-gv"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.add", "addWorktreeAtRevision");
    let data = &reply["result"]["data"];
    assert_eq!(data["worktree"]["branchName"], "feature-gv");
    assert_eq!(data["worktree"]["headOid"], fixture.head.to_string());

    let worktree_path = data["worktree"]["path"].as_str().unwrap();
    let worktree_repo = git2::Repository::open(worktree_path).unwrap();
    assert!(!worktree_repo.head_detached().unwrap());
    assert_eq!(worktree_repo.head().unwrap().shorthand().unwrap(), "feature-gv");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("gv-checkout").is_ok());
    let branch = repo.find_branch("feature-gv", git2::BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
}

#[test]
fn worktree_add_bare_start_point_naming_a_branch_checked_out_elsewhere_is_refused_like_stock_git() {
    let fixture = common::repository();
    let current_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();

    let stock_path = fixture.temp.path().join("stock-conflict");
    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "add", stock_path.to_str().unwrap(), &current_branch])
        .output()
        .unwrap();
    assert!(!stock.status.success());
    assert!(!stock_path.exists());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "add", "gv-conflict", &current_branch]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "worktree_branch_checked_out", "refused");

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("gv-conflict").is_err());
}

#[test]
fn worktree_remove_deletes_the_administrative_files_and_directory() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-remove"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    assert!(Path::new(&path).exists());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.remove", "removeWorktree");
    assert!(!Path::new(&path).exists());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("wt-remove").is_err());
    assert!(repo.find_branch("wt-remove", git2::BranchType::Local).is_ok());
}

#[test]
fn worktree_remove_with_branch_also_deletes_the_created_branch() {
    let fixture = common::repository();
    configure_integration_base(&fixture.repo);
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-rb"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path, "--with-branch"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.remove", "removeWorktreeWithBranch");
    assert!(!Path::new(&path).exists());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("wt-rb").is_err());
    assert!(repo.find_branch("wt-rb", git2::BranchType::Local).is_err());
}

#[test]
fn worktree_remove_human_output_confirms_path_and_optional_branch() {
    let fixture = common::repository();
    configure_integration_base(&fixture.repo);
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-confirm"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_owned();
    let worktree_population =
        git2::Repository::open(&fixture.path).unwrap().worktrees().unwrap().len();
    assert!(worktree_population >= 1);
    let output = gv_in(&fixture.path, ["worktree", "remove", &path, "--with-branch"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("Removed worktree {path} and branch wt-confirm\n")
    );

    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-confirm-only"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_owned();
    let output = gv_in(&fixture.path, ["worktree", "remove", &path]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("Removed worktree {path}\n"));
}

#[test]
fn worktree_prune_removes_administrative_files_for_a_missing_directory() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-prune"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    std::fs::remove_dir_all(&path).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["worktree", "prune"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    let pruned = reply["result"]["data"]["prunedRegistrations"].as_array().unwrap();
    let expected_population = 1;
    assert_eq!(pruned.len(), expected_population);
    assert_eq!(pruned[0]["path"], path);
    assert_eq!(reply["result"]["data"]["unrecoveredStagedPaths"], serde_json::json!([]));

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_worktree("wt-prune").is_err());
}

#[cfg(unix)]
#[test]
fn worktree_prune_recovers_recorded_contents_and_reports_unrecorded_staging() {
    const STAGING_PREFIX: &str = "gitvane-worktree-removal-";
    const STAGED_FILE: &str = "artifact";

    let fixture = common::repository();
    let staging_dir = staged_recorded_cli_removal(&fixture, "wt-recorded-contents");
    let staged_contents = staging_dir.join(STAGED_FILE);
    std::fs::create_dir(&staged_contents).unwrap();
    std::fs::write(staged_contents.join(STAGED_FILE), b"fixture").unwrap();
    let legacy = fixture.temp.path().join(format!("{STAGING_PREFIX}legacy"));
    std::fs::create_dir(&legacy).unwrap();
    std::fs::write(legacy.join(STAGED_FILE), b"legacy").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["worktree", "prune"]);

    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    let data = &reply["result"]["data"];
    assert_eq!(data["prunedRegistrations"], serde_json::json!([]));
    assert_eq!(data["recoveredStagedPaths"], serde_json::json!([staging_dir]));
    assert_eq!(data["unrecoveredStagedPaths"], serde_json::json!([legacy]));
    let outcomes = data["stagedPathOutcomes"].as_array().unwrap();
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.contains(&serde_json::json!({
        "path": legacy,
        "status": "requiresAttention"
    })));
    assert!(outcomes.contains(&serde_json::json!({
        "path": staging_dir,
        "status": "completed"
    })));
    assert!(legacy.join(STAGED_FILE).exists());
    assert!(!staging_dir.exists());

    let output = gv_in(&fixture.path, ["worktree", "prune"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let human = String::from_utf8(output.stdout).unwrap();
    assert!(human.contains(&format!("Staging path requires attention {}", legacy.display())));
    assert!(!human.contains(&format!("Staging path requires attention {}", staging_dir.display())));
    assert!(legacy.join(STAGED_FILE).exists());
    assert!(!staging_dir.exists());
}

#[cfg(unix)]
#[test]
fn worktree_prune_reports_unreadable_record_path_in_json_and_human_output() {
    use std::os::unix::fs::PermissionsExt;

    const RECOVERY_DIRECTORY: &str = "gitvane-worktree-removal-recovery";
    const RECORD_PREFIX: &str = "gitvane-worktree-removal-";
    const UNREADABLE_MODE: u32 = 0o000;

    let fixture = common::repository();
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let recovery = repo.commondir().join(RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(format!("{RECORD_PREFIX}unreadable"));
    std::fs::write(&marker, b"unreadable record").unwrap();
    std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(UNREADABLE_MODE)).unwrap();
    assert!(std::fs::File::open(&marker).is_err());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "prune"]);

    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    assert_eq!(reply["result"]["data"]["unrecoveredStagedPaths"], serde_json::json!([marker]));
    assert!(marker.exists());

    let output = gv_in(&fixture.path, ["worktree", "prune"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let human = String::from_utf8(output.stdout).unwrap();
    assert!(human.contains(&format!("Staging path requires attention {}", marker.display())));
    assert!(marker.exists());
}

#[cfg(unix)]
fn staged_recorded_cli_removal(fixture: &common::Fixture, name: &str) -> std::path::PathBuf {
    use std::os::unix::fs::MetadataExt;

    const CHECKOUT_STAGING_PREFIX: &str = "gitvane-worktree-removal-";
    const ADMIN_STAGING_PREFIX: &str = "gitvane-worktree-admin-removal-";
    const RECOVERY_ROOT: &str = "gitvane-worktree-removal-recovery";
    const RECORD_VERSION: u8 = 1;

    let (_, added) = json_in(&fixture.path, ["worktree", "add", name]);
    let checkout =
        std::path::PathBuf::from(added["result"]["data"]["worktree"]["path"].as_str().unwrap());
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let common = repo.commondir().canonicalize().unwrap();
    let admin = common.join("worktrees").join(name);
    let root = checkout.parent().unwrap();
    let staging =
        tempfile::Builder::new().prefix(CHECKOUT_STAGING_PREFIX).tempdir_in(root).unwrap().keep();
    let admin_temp =
        tempfile::Builder::new().prefix(ADMIN_STAGING_PREFIX).tempdir_in(&common).unwrap();
    let staged_admin = admin_temp.path().to_path_buf();
    admin_temp.close().unwrap();
    let identity = |path: &Path| {
        let metadata = std::fs::symlink_metadata(path).unwrap();
        serde_json::json!({"device": metadata.dev(), "inode": metadata.ino()})
    };
    let record = serde_json::json!({
        "version": RECORD_VERSION,
        "checkout": checkout,
        "staging": staging,
        "admin": admin,
        "staged_admin": staged_admin,
        "checkout_identity": identity(&checkout),
        "staging_identity": identity(&staging),
        "admin_identity": identity(&admin),
    });
    let recovery = common.join(RECOVERY_ROOT);
    std::fs::create_dir_all(&recovery).unwrap();
    std::fs::write(
        recovery.join(staging.file_name().unwrap()),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    std::fs::rename(&checkout, staging.join("checkout")).unwrap();
    std::fs::write(staging.join(".DS_Store"), b"finder").unwrap();
    std::fs::rename(&admin, &staged_admin).unwrap();
    staging
}

#[cfg(unix)]
#[test]
fn worktree_prune_json_reports_repository_recorded_recovery() {
    let fixture = common::repository();
    let staging = staged_recorded_cli_removal(&fixture, "wt-recorded-json");

    let (exit, reply) = json_in(&fixture.path, ["worktree", "prune"]);

    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    let data = &reply["result"]["data"];
    assert_eq!(data["recoveredStagedPaths"], serde_json::json!([staging]));
    assert_eq!(data["unrecoveredStagedPaths"], serde_json::json!([]));
    assert_eq!(
        data["stagedPathOutcomes"],
        serde_json::json!([{"path": staging, "status": "completed"}])
    );
    assert!(!staging.exists());
}

#[cfg(unix)]
#[test]
fn worktree_prune_human_output_names_repository_recorded_recovery() {
    let fixture = common::repository();
    let staging = staged_recorded_cli_removal(&fixture, "wt-recorded-human");

    let output = gv_in(&fixture.path, ["worktree", "prune"]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let human = String::from_utf8(output.stdout).unwrap();
    assert!(human.contains(&format!("Completed staged removal {}", staging.display())));
    assert!(!staging.exists());
}

#[test]
fn worktree_prune_reports_untrusted_marker_outside_known_checkout_parents() {
    const RECOVERY_DIRECTORY: &str = "gitvane-worktree-removal-recovery";
    const STAGING_DIRECTORY: &str = "gitvane-worktree-removal-staging";
    const MARKER_NAME: &str = "gitvane-worktree-removal-foreign";
    const PROVENANCE_FILE: &str = "provenance";

    let fixture = common::repository();
    let outside = tempfile::tempdir().unwrap();
    let stage = outside.path().join(STAGING_DIRECTORY).join(MARKER_NAME);
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join(PROVENANCE_FILE), MARKER_NAME).unwrap();
    let recovery = fixture.repo.commondir().join(RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(MARKER_NAME);
    std::fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": outside.path(),
            "original_checkout": outside.path().join("checkout"),
            "admin": fixture.repo.commondir().join("worktrees").join("missing"),
            "staging_directory": stage,
            "token": MARKER_NAME,
        }))
        .unwrap(),
    )
    .unwrap();

    let (exit, reply) = json_in(&fixture.path, ["worktree", "prune"]);

    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    assert_eq!(reply["result"]["data"]["unrecoveredStagedPaths"], serde_json::json!([marker]));
    assert!(stage.is_dir());
    assert!(marker.is_file());

    let output = gv_in(&fixture.path, ["worktree", "prune"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains(&format!("Staging path requires attention {}", marker.display()))
    );
}

#[test]
fn worktree_lock_and_unlock_round_trip_through_git2_lock_state() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-lock"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();

    let (exit, reply) =
        json_in(&fixture.path, ["worktree", "lock", &path, "--reason", "maintenance"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.lock", "worktreeLock");
    assert_eq!(reply["result"]["data"]["worktree"]["locked"], true);
    assert_eq!(reply["result"]["data"]["worktree"]["lockReason"], "maintenance");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let worktree = repo.find_worktree("wt-lock").unwrap();
    assert!(matches!(worktree.is_locked().unwrap(), git2::WorktreeLockStatus::Locked(_)));

    let expected_population = repo.worktrees().unwrap().len() + 1;
    assert!(expected_population > 1);
    let (exit, listed) = json_in(&fixture.path, ["worktree", "list"]);
    assert_eq!(exit, 0);
    assert_success(&listed, "worktree.list", "worktrees");
    let rows = listed["result"]["data"].as_array().unwrap();
    assert_eq!(rows.len(), expected_population);
    let linked = rows.iter().find(|row| row["path"] == path).unwrap();
    assert_eq!(linked["locked"], true);
    assert_eq!(linked["lockReason"], "maintenance");
    let human = gv_in(&fixture.path, ["worktree", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8(human.stdout).unwrap().contains("locked: maintenance"));

    let (exit, reply) = json_in(&fixture.path, ["worktree", "unlock", &path]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.unlock", "worktreeLock");
    assert_eq!(reply["result"]["data"]["worktree"]["locked"], false);
    assert!(reply["result"]["data"]["worktree"]["lockReason"].is_null());
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let worktree = repo.find_worktree("wt-lock").unwrap();
    assert_eq!(worktree.is_locked().unwrap(), git2::WorktreeLockStatus::Unlocked);
}

#[test]
fn worktree_list_strips_control_characters_from_untrusted_lock_reason_in_human_output() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-untrusted-lock"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap();
    let repo = git2::Repository::open(&fixture.path).unwrap();
    repo.find_worktree("wt-untrusted-lock").unwrap().lock(Some("review\n\u{001b}hold")).unwrap();

    let expected_population = repo.worktrees().unwrap().len() + 1;
    assert!(expected_population > 1);
    let (exit, listed) = json_in(&fixture.path, ["worktree", "list"]);
    assert_eq!(exit, 0);
    let rows = listed["result"]["data"].as_array().unwrap();
    assert_eq!(rows.len(), expected_population);
    let linked = rows.iter().find(|row| row["path"] == path).unwrap();
    assert_eq!(linked["lockReason"], "review\n\u{001b}hold");

    let human = gv_in(&fixture.path, ["worktree", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains("locked: reviewhold"));
    assert!(!human.contains('\u{001b}'));
    assert_eq!(human.lines().count(), expected_population + 2);
}

#[test]
fn worktree_remove_of_an_unregistered_path_is_a_worktree_failure() {
    let fixture = common::repository();
    let bogus = fixture.path.join("never-added");
    std::fs::create_dir(&bogus).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", bogus.to_str().unwrap()]);
    assert_eq!(exit, 3, "{reply}");
    assert_failure(&reply, "worktree_not_a_working_tree", "not_found");
    assert_eq!(reply["message"], format!("'{}' is not a working tree", bogus.to_str().unwrap()));
}

#[test]
fn worktree_remove_rejects_a_dirty_worktree_without_force_and_matches_git() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-dirty"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    std::fs::write(Path::new(&path).join("untracked.txt"), "dirty\n").unwrap();

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path]);
    assert_eq!(exit, 4, "{reply}");
    assert_failure(&reply, "worktree_remove_dirty", "refused");
    let expected_message =
        format!("'{path}' contains 0 modified and 1 untracked paths, use --force to delete it");
    // see NGG-1968
    assert_eq!(reply["message"], expected_message);
    assert!(Path::new(&path).exists());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove-registration", &path]);
    assert_ne!(exit, 0);
    assert_failure(&reply, "worktree", "internal");
    assert!(Path::new(&path).exists());

    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "remove", &path])
        .output()
        .unwrap();
    assert!(!stock.status.success());
    let stock_message = String::from_utf8(stock.stderr).unwrap();
    let stock_expected_message =
        format!("'{path}' contains modified or untracked files, use --force to delete it");
    assert!(stock_message.contains(&stock_expected_message), "{stock_message}");
    assert!(Path::new(&path).exists());

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path, "--force"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "worktree.remove", "removeWorktree");
    assert!(!Path::new(&path).exists());
}

#[cfg(unix)]
#[test]
fn worktree_remove_registration_preserves_a_permission_denied_checkout() {
    use std::os::unix::fs::PermissionsExt;

    const INACCESSIBLE_DIRECTORY_MODE: u32 = 0o000;
    const READABLE_DIRECTORY_MODE: u32 = 0o755;

    let fixture = common::repository();
    let parent = fixture.temp.path().join("denied-parent");
    std::fs::create_dir(&parent).unwrap();
    let checkout = parent.join("denied-linked");
    let path = checkout.to_str().unwrap();
    let (exit, added) = json_in(&fixture.path, ["worktree", "add", path]);
    assert_eq!(exit, 0, "{added}");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let expected_population = repo.worktrees().unwrap().len() + 1;
    assert!(expected_population > 1);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(INACCESSIBLE_DIRECTORY_MODE))
        .unwrap();

    let (exit, listed) = json_in(&fixture.path, ["worktree", "list"]);
    assert_eq!(exit, 0, "{listed}");
    let rows = listed["result"]["data"].as_array().unwrap();
    assert_eq!(rows.len(), expected_population);
    let denied = rows.iter().find(|row| row["path"] == path).unwrap();
    assert_eq!(denied["unavailableReason"], "permissionDenied");

    let (exit, removed) = json_in(&fixture.path, ["worktree", "remove-registration", path]);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(READABLE_DIRECTORY_MODE))
        .unwrap();
    assert_eq!(exit, 0, "{removed}");
    assert_success(&removed, "worktree.remove-registration", "removeWorktree");
    assert!(checkout.is_dir());
    assert_eq!(repo.worktrees().unwrap().len() + 1, expected_population - 1);
}

#[test]
fn worktree_remove_force_still_refuses_a_locked_worktree_matching_git() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-locked"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    let (exit, locked) = json_in(&fixture.path, ["worktree", "lock", &path, "--reason", "keep"]);
    assert_eq!(exit, 0, "{locked}");

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path, "--force"]);
    assert_eq!(exit, 4, "{reply}");
    assert_failure(&reply, "worktree_remove_locked", "refused");
    assert!(Path::new(&path).exists());

    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "remove", "--force", &path])
        .output()
        .unwrap();
    assert!(!stock.status.success(), "a single --force must not override a git lock either");
    assert!(Path::new(&path).exists());

    let (exit, unlocked) = json_in(&fixture.path, ["worktree", "unlock", &path]);
    assert_eq!(exit, 0, "{unlocked}");
    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path, "--force"]);
    assert_eq!(exit, 0, "{reply}");
    assert!(!Path::new(&path).exists());
}

#[test]
fn worktree_remove_double_force_overrides_a_locked_worktree_like_git() {
    let fixture = common::repository();
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-locked-double"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    let (exit, locked) = json_in(&fixture.path, ["worktree", "lock", &path, "--reason", "keep"]);
    assert_eq!(exit, 0, "{locked}");

    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "remove", "-f", "-f", &path])
        .output()
        .unwrap();
    assert!(stock.status.success(), "git's own -f -f must override a lock");
    assert!(!Path::new(&path).exists());

    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-locked-double-gv"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    let (exit, locked) = json_in(&fixture.path, ["worktree", "lock", &path, "--reason", "keep"]);
    assert_eq!(exit, 0, "{locked}");

    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", &path, "--force", "--force"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.remove", "removeWorktree");
    assert!(!Path::new(&path).exists());
}

#[test]
fn worktree_remove_force_with_branch_removes_a_dirty_worktree() {
    let fixture = common::repository();
    configure_integration_base(&fixture.repo);
    let (_, added) = json_in(&fixture.path, ["worktree", "add", "wt-dirty-with-branch"]);
    let path = added["result"]["data"]["worktree"]["path"].as_str().unwrap().to_string();
    std::fs::write(Path::new(&path).join("untracked.txt"), "dirty\n").unwrap();

    let (exit, refused) = json_in(&fixture.path, ["worktree", "remove", &path, "--with-branch"]);
    assert_eq!(exit, 1, "{refused}");
    assert!(Path::new(&path).exists());

    let (exit, reply) =
        json_in(&fixture.path, ["worktree", "remove", &path, "--with-branch", "--force"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.remove", "removeWorktreeWithBranch");
    assert!(!Path::new(&path).exists());
}

#[test]
fn worktree_lock_unlock_and_remove_with_branch_resolve_relative_paths_against_the_current_directory()
 {
    let fixture = common::repository();
    configure_integration_base(&fixture.repo);
    let canonical_temp = fixture.temp.path().canonicalize().unwrap();
    let worktree_path = canonical_temp.join("wt-l1-sibling");
    let worktree_text = worktree_path.to_str().unwrap();
    let (exit, added) =
        json_in(&fixture.path, ["worktree", "add", worktree_text, "--branch", "wt-l1-sibling"]);
    assert_eq!(exit, 0, "{added}");

    let invocation_dir = fixture.path.join("nested");
    std::fs::create_dir(&invocation_dir).unwrap();
    let relative_argument = "../../wt-l1-sibling";

    let (exit, locked) =
        json_in(&invocation_dir, ["worktree", "lock", relative_argument, "--reason", "l1"]);
    assert_eq!(exit, 0, "{locked}");
    assert_success(&locked, "worktree.lock", "worktreeLock");
    assert_eq!(locked["result"]["data"]["worktree"]["path"], worktree_text);

    let (exit, unlocked) = json_in(&invocation_dir, ["worktree", "unlock", relative_argument]);
    assert_eq!(exit, 0, "{unlocked}");
    assert_success(&unlocked, "worktree.unlock", "worktreeLock");
    assert_eq!(unlocked["result"]["data"]["worktree"]["path"], worktree_text);

    let (exit, removed) =
        json_in(&invocation_dir, ["worktree", "remove", relative_argument, "--with-branch"]);
    assert_eq!(exit, 0, "{removed}");
    assert_success(&removed, "worktree.remove", "removeWorktreeWithBranch");
    assert!(!worktree_path.exists());
    assert!(fixture.repo.find_branch("wt-l1-sibling", git2::BranchType::Local).is_err());
}

#[test]
fn worktree_remove_resolves_a_relative_nonexistent_path_against_the_current_directory() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["worktree", "remove", "../does-not-exist"]);
    assert_eq!(exit, 3, "{reply}");
    assert_failure(&reply, "worktree_not_a_working_tree", "not_found");
    assert_eq!(reply["message"], "'../does-not-exist' is not a working tree");

    let stock = Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["worktree", "remove", "../does-not-exist"])
        .output()
        .unwrap();
    assert!(!stock.status.success());
    let stock_message = String::from_utf8(stock.stderr).unwrap();
    assert!(stock_message.contains("'../does-not-exist' is not a working tree"), "{stock_message}");
}

#[test]
fn worktree_add_accepts_absolute_and_parent_relative_sibling_targets() {
    let fixture = common::repository();
    configure_integration_base(&fixture.repo);
    let canonical_temp = fixture.temp.path().canonicalize().unwrap();
    let absolute = canonical_temp.join("absolute-linked");
    std::fs::create_dir(&absolute).unwrap();
    let absolute_text = absolute.to_str().unwrap();
    let (exit, added) =
        json_in(&fixture.path, ["worktree", "add", absolute_text, "--branch", "absolute-linked"]);
    assert_eq!(exit, 0, "{added}");
    assert_success(&added, "worktree.add", "addWorktree");
    assert_eq!(added["result"]["data"]["worktree"]["path"], absolute_text);
    let (exit, added) = json_in(
        &fixture.path,
        ["worktree", "add", "../relative-linked", "--branch", "relative-linked"],
    );
    assert_eq!(exit, 0, "{added}");
    assert_success(&added, "worktree.add", "addWorktree");
    assert_eq!(
        added["result"]["data"]["worktree"]["path"],
        canonical_temp.join("relative-linked").to_str().unwrap()
    );
    let (exit, state) = json_in(&fixture.path, ["worktree", "lock", "../relative-linked"]);
    assert_eq!(exit, 0, "{state}");
    assert_success(&state, "worktree.lock", "worktreeLock");
    let (exit, state) = json_in(&fixture.path, ["worktree", "unlock", "../relative-linked"]);
    assert_eq!(exit, 0, "{state}");
    let (exit, state) =
        json_in(&fixture.path, ["worktree", "remove", "../relative-linked", "--with-branch"]);
    assert_eq!(exit, 0, "{state}");
    assert_success(&state, "worktree.remove", "removeWorktreeWithBranch");
    let listed = fixture.repo.worktrees().unwrap();
    let expected_population = [absolute, canonical_temp.join("relative-linked")]
        .iter()
        .filter(|path| path.exists())
        .count();
    assert!(expected_population >= 1);
    assert_eq!(listed.len(), expected_population);
}

#[test]
fn worktree_add_new_branch_from_revision_uses_that_commit() {
    const ABBREVIATION_LENGTH: usize = 8;
    let fixture = common::repository();
    let tree = fixture.repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let advanced = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "advance", &tree, &[&parent])
        .unwrap();
    assert_ne!(advanced, fixture.head);
    let abbreviation = fixture.head.to_string();
    let (exit, added) = json_in(
        &fixture.path,
        [
            "worktree",
            "add",
            "../from-base",
            "-b",
            "from-base",
            &abbreviation[..ABBREVIATION_LENGTH],
        ],
    );
    assert_eq!(exit, 0, "{added}");
    assert_success(&added, "worktree.add", "addWorktreeFromStart");
    assert_eq!(added["result"]["data"]["worktree"]["headOid"], fixture.head.to_string());
    assert_eq!(
        fixture.repo.find_branch("from-base", git2::BranchType::Local).unwrap().get().target(),
        Some(fixture.head)
    );
}

#[test]
fn worktree_add_rejects_nonempty_target_and_repository_gitdir() {
    let fixture = common::repository();
    let occupied = fixture.temp.path().join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    std::fs::write(occupied.join("existing"), "keep").unwrap();
    let (exit, _) = json_in(&fixture.path, ["worktree", "add", occupied.to_str().unwrap()]);
    assert_ne!(exit, 0);
    let gitdir_target = fixture.repo.path().join("nested");
    let (exit, _) = json_in(&fixture.path, ["worktree", "add", gitdir_target.to_str().unwrap()]);
    assert_ne!(exit, 0);
    assert_eq!(std::fs::read_to_string(occupied.join("existing")).unwrap(), "keep");
    let branch_population = fixture.repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(branch_population > 0);
    assert!(fixture.repo.worktrees().unwrap().is_empty());
}

#[test]
fn worktree_add_with_new_branch_succeeds_during_an_in_progress_merge_in_the_current_worktree() {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(".git").join("MERGE_HEAD"), format!("{}\n", fixture.head))
        .unwrap();
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Merge);

    let start = fixture.head.to_string();
    let (exit, reply) = json_in(
        &fixture.path,
        ["worktree", "add", "gv-merge-new-branch", "-b", "merge-new-branch", &start],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "worktree.add", "addWorktreeFromStart");
    assert_eq!(reply["result"]["data"]["worktree"]["branchName"], "merge-new-branch");
    assert_eq!(reply["result"]["data"]["worktree"]["headOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.state(), git2::RepositoryState::Merge);
    let branch = repo.find_branch("merge-new-branch", git2::BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
}
