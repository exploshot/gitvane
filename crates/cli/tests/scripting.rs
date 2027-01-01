use crate::common;

use common::{gv_in, json_in};

#[test]
fn config_sets_reads_and_unsets_one_value_of_the_repository_file() {
    let fixture = common::repository();
    let key = "gitvane.scripttest";

    assert!(gv_in(&fixture.path, ["config", "set", key, "-one"]).status.success());
    let shown = gv_in(&fixture.path, ["config", "get", key]);
    assert!(shown.status.success());
    assert_eq!(shown.stdout, b"-one\n");
    let local = git2::Config::open(&fixture.repo.path().join("config")).unwrap();
    assert_eq!(local.get_string(key).unwrap(), "-one");

    assert!(gv_in(&fixture.path, ["config", "unset", key]).status.success());
    for arguments in [["config", "get", key], ["config", "unset", key]] {
        let absent = gv_in(&fixture.path, arguments);
        assert_eq!(absent.status.code(), Some(1), "{arguments:?}");
        assert!(absent.stdout.is_empty(), "{arguments:?}");
    }
}

#[test]
fn rev_parse_names_the_working_tree_and_git_directories_of_a_linked_worktree() {
    let fixture = common::repository();
    let linked = fixture.temp.path().join("linked");
    fixture.repo.worktree("linked", &linked, None).unwrap();
    let common_directory = fixture.repo.path().canonicalize().unwrap();
    let own_directory = common_directory.join("worktrees").join("linked");
    let asked = [
        (vec!["--show-toplevel"], linked.canonicalize().unwrap()),
        (vec!["--git-common-dir"], common_directory.clone()),
        (vec!["--git-path", "HEAD"], own_directory.join("HEAD")),
        (vec!["--git-path", "refs/heads"], common_directory.join("refs/heads")),
        (vec!["--git-path", "hooks/pre-push"], common_directory.join("hooks/pre-push")),
    ];

    for (arguments, expected) in asked {
        let output = gv_in(&linked, [&["rev-parse"][..], &arguments].concat());
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let shown = String::from_utf8(output.stdout).unwrap();
        assert_eq!(shown, format!("{}\n", expected.display()), "{arguments:?}");
    }
    let (code, refused) = json_in(&linked, ["rev-parse", "--git-path", "../outside"]);
    assert_eq!(code, i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT), "{refused}");
}

#[test]
fn switch_create_makes_the_branch_at_the_start_point_and_checks_it_out() {
    let fixture = common::repository();

    let output = gv_in(&fixture.path, ["switch", "-c", "made", &fixture.head.to_string()]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let head = fixture.repo.head().unwrap();
    assert_eq!(head.shorthand().unwrap(), "made");
    assert_eq!(head.target(), Some(fixture.head));
}

#[test]
fn config_set_of_a_key_that_runs_a_program_needs_the_confirmation() {
    let fixture = common::repository();
    let file = fixture.repo.path().join("config");
    let keys = [
        "alias.st",
        "browser.x.cmd",
        "browser.x.path",
        "core.askPass",
        "core.editor",
        "core.hooksPath",
        "core.sshCommand",
        "credential.https://a.b.helper",
        "filter.lfs.clean",
        "filter.x.process",
        "filter.x.smudge",
        "gc.recentObjectsHook",
        "gpg.openpgp.program",
        "gpg.program",
        "gpg.ssh.defaultKeyCommand",
        "gpg.ssh.program",
        "gpg.x509.program",
        "guitool.x.cmd",
        "hook.x.command",
        "lfs.customtransfer.x.args",
        "lfs.customtransfer.x.path",
        "lfs.extension.x.clean",
        "lfs.extension.x.smudge",
        "man.x.cmd",
        "man.x.path",
        "merge.x.driver",
    ];

    for key in keys {
        let before = std::fs::read(&file).unwrap();
        let refused = gv_in(&fixture.path, ["config", "set", key, "tool"]);
        assert_eq!(
            refused.status.code(),
            Some(i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT)),
            "{key}"
        );
        assert!(String::from_utf8_lossy(&refused.stderr).contains("--yes"), "{key}");
        assert_eq!(std::fs::read(&file).unwrap(), before, "{key}");
        assert!(gv_in(&fixture.path, ["config", "set", key, "tool", "--yes"]).status.success());
    }
}

#[test]
fn refused_switch_create_leaves_no_branch_behind() {
    let fixture = common::repository();
    let first = fixture.head.to_string();
    common::commit_path(&fixture.repo, common::TRACKED, "two\n", "second");
    std::fs::write(fixture.path.join(common::TRACKED), "local\n").unwrap();

    let output = gv_in(&fixture.path, ["switch", "-c", "made", &first]);

    assert!(!output.status.success());
    assert!(fixture.repo.find_branch("made", git2::BranchType::Local).is_err());
}

#[test]
fn switch_create_from_a_remote_tracking_branch_sets_the_upstream() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/repository.git").unwrap();
    fixture.repo.reference("refs/remotes/origin/topic", fixture.head, false, "fixture").unwrap();

    let output = gv_in(&fixture.path, ["switch", "-c", "made", "origin/topic"]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let branch = fixture.repo.find_branch("made", git2::BranchType::Local).unwrap();
    assert_eq!(branch.upstream().unwrap().name().unwrap(), "origin/topic");
}

#[test]
fn amend_without_a_message_keeps_the_old_one() {
    let fixture = common::repository();
    common::configure_committer(&fixture.repo);
    common::commit_path(&fixture.repo, common::TRACKED, "two\n", "subject\n\nbody line\n");
    std::fs::write(fixture.path.join(common::TRACKED), "three\n").unwrap();
    assert!(gv_in(&fixture.path, ["add", common::TRACKED]).status.success());

    let output = gv_in(&fixture.path, ["commit", "--amend"]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.message().unwrap(), "subject\n\nbody line\n");
    assert_eq!(head.parent_id(0).unwrap(), fixture.head);
}

#[test]
fn restore_without_the_confirmation_fails_and_changes_nothing() {
    let fixture = common::repository();
    let path = fixture.path.join(common::TRACKED);
    std::fs::write(&path, "local\n").unwrap();

    let output = gv_in(&fixture.path, ["restore", common::TRACKED]);

    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT)));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "local\n");
}

#[test]
fn ls_files_reads_pathspecs_from_the_current_directory() {
    let fixture = common::repository();
    common::commit_path(&fixture.repo, common::NESTED, "inner\n", "nested");

    let output = gv_in(&fixture.path.join("dir"), ["ls-files", "inner.txt"]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("{}\n", common::NESTED));
}

#[test]
fn ls_files_matches_pathspec_magic_or_refuses_it() {
    let fixture = common::repository();
    common::commit_path(&fixture.repo, common::NESTED, "inner\n", "nested");

    for (directory, pathspec) in [("", ":(icase)DIR/INNER.TXT"), ("dir", ":(icase)INNER.TXT")] {
        let output = gv_in(&fixture.path.join(directory), ["ls-files", "--", pathspec]);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{}\n", common::NESTED),
            "{pathspec}"
        );
    }
    for pathspec in [":(unknown)dir", ":(icase", ":@dir"] {
        let output = gv_in(&fixture.path, ["ls-files", "--", pathspec]);
        assert!(!output.status.success(), "{pathspec}");
    }
}

#[test]
fn rev_parse_peels_to_a_tree_or_a_commit() {
    let fixture = common::repository();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();

    for (revision, expected) in [("HEAD^{tree}", commit.tree_id()), ("HEAD^{commit}", commit.id())]
    {
        let output = gv_in(&fixture.path, ["rev-parse", revision]);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("{expected}\n"));
    }
}

#[test]
fn settings_unset_restores_the_default() {
    let data = tempfile::tempdir().unwrap();
    let key = "app.automaticFetch.prune";
    let settings = |arguments: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
            .env(common::GITVANE_DATA_DIR, data.path())
            .arg("settings")
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    };

    assert_eq!(settings(&["get", key]), b"false\n");
    settings(&["set", key, "true"]);
    assert_eq!(settings(&["get", key]), b"true\n");
    settings(&["unset", key]);
    assert_eq!(settings(&["get", key]), b"false\n");
}

#[test]
fn log_patch_shows_merge_patches_only_with_every_parent() {
    let fixture = common::repository();
    common::configure_committer(&fixture.repo);
    assert!(gv_in(&fixture.path, ["switch", "-c", "side"]).status.success());
    common::commit_path(&fixture.repo, "side.txt", "side\n", "side change");
    let side = fixture.repo.head().unwrap().peel_to_commit().unwrap().id();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = common::signature();
    let tree = fixture.repo.find_commit(side).unwrap().tree().unwrap();
    let parents = [&base, &fixture.repo.find_commit(side).unwrap()];
    let merge =
        fixture.repo.commit(None, &signature, &signature, "merge", &tree, &parents).unwrap();
    let revision = merge.to_string();

    let plain = gv_in(&fixture.path, ["log", "-p", "-n", "1", &revision]);
    let each = gv_in(&fixture.path, ["log", "-p", "-m", "-n", "1", &revision]);

    assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));
    assert!(!String::from_utf8(plain.stdout).unwrap().contains("diff --git"));
    assert!(each.status.success(), "{}", String::from_utf8_lossy(&each.stderr));
    assert!(String::from_utf8(each.stdout).unwrap().contains("diff --git a/side.txt"));
}

#[test]
fn diff_above_the_result_limit_is_read_file_by_file() {
    let fixture = common::repository();
    let names = ["one.txt", "two.txt", "three.txt", "four.txt"];
    for name in names {
        common::commit_path(&fixture.repo, name, "old\n", "large file");
    }
    let content = format!("{}\n", "x".repeat(100)).repeat(20_000);
    for name in names {
        std::fs::write(fixture.path.join(name), &content).unwrap();
    }
    std::fs::write(fixture.path.join("untracked.txt"), "new\n").unwrap();

    let output = gv_in(&fixture.path, ["diff"]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    for name in names.into_iter().chain(["untracked.txt"]) {
        assert!(text.contains(&format!("diff --git a/{name}")), "{name}");
    }
}

#[test]
fn ls_remote_lists_advertised_refs_matching_the_pattern() {
    let fixture = common::repository();
    let url = fixture.path.to_str().unwrap();
    fixture.repo.remote("origin", url).unwrap();
    let head = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("topic/one", &head, false).unwrap();

    let output = gv_in(&fixture.path, ["ls-remote", "origin", "one"]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let expected = format!("{}\trefs/heads/topic/one\n", fixture.head);
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

#[test]
fn autosquash_folds_fixup_and_squash_commits_into_their_targets() {
    let fixture = common::repository();
    common::configure_noninteractive(&fixture.repo);
    common::commit_path(&fixture.repo, "a.txt", "a\n", "add a");
    common::commit_path(&fixture.repo, "b.txt", "b\n", "add b");
    common::commit_path(&fixture.repo, "a.txt", "a2\n", "fixup! add a");
    common::commit_path(&fixture.repo, "b.txt", "b2\n", "squash! add b\n\nmore about b");
    let base = fixture.head.to_string();

    let output = gv_in(&fixture.path, ["rebase", "run", "--autosquash", "--yes", &base]);

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let top = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(top.message().unwrap().trim_end(), "add b\n\nmore about b");
    let below = top.parent(0).unwrap();
    assert_eq!(below.message().unwrap().trim_end(), "add a");
    assert_eq!(below.parent_id(0).unwrap(), fixture.head);
}

#[test]
fn amend_without_a_message_labels_the_undo_step_with_the_kept_subject() {
    let fixture = common::repository();
    common::configure_committer(&fixture.repo);
    common::commit_path(&fixture.repo, common::TRACKED, "two\n", "kept subject");

    assert!(gv_in(&fixture.path, ["commit", "--amend"]).status.success());
    let (code, listed) = json_in(&fixture.path, ["undo", "--list"]);

    assert_eq!(code, 0, "{listed}");
    assert!(listed.to_string().contains("kept subject"), "{listed}");
}
