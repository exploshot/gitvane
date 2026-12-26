#![cfg(unix)]

use std::{ffi::OsString, fs, os::unix::ffi::OsStringExt, path::Path, process::Command};

use git_engine::{
    GitEnvironmentPolicy, StructuralPolicy, abort_cherry_pick, abort_merge, abort_native_rebase,
    abort_revert, cherry_pick_commits, continue_cherry_pick, continue_native_rebase,
    continue_native_rebase_with_message, revert_commit, revert_no_commit, run_native_rebase,
    skip_native_rebase, start_merge, waiting_rebase_step,
};
use shared_errors::Error;
use shared_types::{RebaseStepMessage, RevertRequest};

use crate::common::git_twin::{
    TwinRepos, apply_fixed_environment, assert_child_succeeded, assert_head_matches,
    assert_reflog_matches, real_git, real_git_output,
};
use crate::common::script_fixture::write_executable;
use crate::rebase_twin::{
    assert_all_cases_succeeded, assert_complete_snapshot, assert_replayed_merges_match,
    assert_results_match, commit_file, prepare_repository,
};

const CHILD: &str = "GITVANE_REBASE_FINDINGS_CASE";
const TEST: &str = "rebase_findings_twin::rebase_findings_match_stock_git";
type Case = (&'static str, fn(&TwinRepos));
const CASES: &[Case] = &[
    ("binary-differs", |twin| changed_on_both_sides(twin, b"a\0one", b"a\0two", None)),
    ("binary-equal", |twin| changed_on_both_sides(twin, b"a\0one", b"a\0one", None)),
    ("undiffed-differs", |twin| {
        changed_on_both_sides(twin, b"one\n", b"two\n", Some("payload -diff\n"))
    }),
    ("whitespace-only", |twin| changed_on_both_sides(twin, b"a b\n", b"a  b\n", None)),
    ("merges-diverged", |twin| merges_diverged(twin, false)),
    ("merges-paused", |twin| merges_diverged(twin, true)),
    ("merges-started-by-git", merges_started_by_git),
    ("abort-untracked", |twin| reset_over_untracked(twin, "--abort", "gone", false)),
    ("abort-untracked-folder", |twin| reset_over_untracked(twin, "--abort", "gone/kept", false)),
    ("abort-ignored", |twin| reset_over_untracked(twin, "--abort", "gone", true)),
    ("skip-untracked", |twin| reset_over_untracked(twin, "--skip", "other", false)),
    ("todo-reset-untracked", todo_reset_over_untracked),
    ("pick-abort-untracked-folder", pick_abort_over_untracked_folder),
    ("finish-interrupted", finish_interrupted),
    ("latin1-author-kept", |twin| latin1_author(twin, true)),
    ("latin1-author-to-utf8", |twin| latin1_author(twin, false)),
    ("moved-stacked-branch", moved_stacked_branch),
    ("hook-refuses", |twin| hook_refuses(twin, "topic", false)),
    ("hook-refuses-git-continues", |twin| hook_refuses(twin, "topic", true)),
    ("hook-refuses-merge", |twin| hook_refuses(twin, "Merge", false)),
    ("stale-fixup-messages", stale_fixup_messages),
    ("signoff", signoff_is_applied),
    ("reword-next", |twin| {
        reworded(twin, "main~2", "break\nreword main~1\npick main\n", "main~1", false)
    }),
    ("reword-stopped", |twin| {
        reworded(twin, "upstream", "reword main~1\npick main\n", "main~1", true)
    }),
    ("edit-then-reword", message_for_an_edit_stop_is_not_carried_on),
    ("reword-then-conflict", conflict_after_a_reword_takes_no_message),
    ("break-takes-no-message", |twin| {
        no_step_is_waiting(twin, |path| {
            assert!(start_interactive(path, "main~2", "pick main~1\nbreak\npick main\n"));
        })
    }),
    ("apply-takes-no-message", |twin| {
        no_step_is_waiting(twin, |path| {
            assert!(!git_rebase(path, &["--apply"]));
            resolve(path, "file");
        })
    }),
    ("committer-date", committer_date_follows_author_date),
    ("ignore-date", author_date_is_the_present),
    ("empty-kept", empty_commit_is_kept),
    ("update-refs-linear", update_refs_linear),
    ("apply-rewritten", apply_rewritten),
    ("apply-signoff", apply_signoff_is_applied),
    ("notes-every-ref", |twin| notes_follow(twin, &[("notes.rewriteRef", "refs/notes/*")], 4, 4)),
    ("notes-one-ref", |twin| {
        notes_follow(twin, &[("notes.rewriteRef", "refs/notes/commits")], 4, 2)
    }),
    ("notes-switched-off", |twin| {
        let off = ("notes.rewrite.rebase", "false");
        notes_follow(twin, &[("notes.rewriteRef", "refs/notes/*"), off], 2, 2)
    }),
    ("notes-other-switch-off", |twin| {
        let off = ("notes.rewrite.amend", "false");
        notes_follow(twin, &[("notes.rewriteRef", "refs/notes/*"), off], 4, 4)
    }),
    ("notes-outside", |twin| notes_follow(twin, &[("notes.rewriteRef", "commits")], 2, 2)),
    ("notes-of-the-caller", notes_named_by_the_caller),
    ("notes-concatenate", |twin| notes_combine(twin, "concatenate", "second\n\nfirst")),
    ("notes-overwrite", |twin| notes_combine(twin, "Overwrite", "first")),
    ("notes-ignore", |twin| notes_combine(twin, "ignore", "second")),
    ("notes-sorted", |twin| notes_combine(twin, "cat_sort_uniq", "first\nsecond")),
    ("notes-unknown-mode", |twin| notes_combine(twin, "bogus", "second")),
    ("no-stage-rebase", |twin| conflict_without_stages(twin, "rebase", false)),
    ("no-stage-rebase-and-conflict", |twin| conflict_without_stages(twin, "rebase", true)),
    ("no-stage-pick", |twin| conflict_without_stages(twin, "cherry-pick", false)),
    ("no-stage-pick-and-conflict", |twin| conflict_without_stages(twin, "cherry-pick", true)),
    ("no-stage-revert", |twin| conflict_without_stages(twin, "revert", false)),
    ("no-stage-revert-and-conflict", |twin| conflict_without_stages(twin, "revert", true)),
    ("ignored-pick-abort", |twin| abort_over_ignored(twin, "cherry-pick", "gone")),
    ("ignored-pick-abort-folder", |twin| abort_over_ignored(twin, "cherry-pick", "gone/kept")),
    ("ignored-revert-abort", |twin| abort_over_ignored(twin, "revert", "gone")),
    ("ignored-merge-abort", |twin| abort_over_ignored(twin, "merge", "gone")),
    ("continue-hook-environment", continue_hook_environment),
    ("merge-step-untracked-redo", merge_step_untracked_redo),
    ("exec-appended-pick", exec_appended_pick_is_not_dropped),
    ("edit-stop-merge-refuses-amend", edit_stop_merge_refuses_amend),
    ("cherry-pick-hook-keeps-merge-message", cherry_pick_hook_refusal_keeps_merge_message),
    ("fixup-chain-rewrites-every-source", fixup_chain_rewrites_every_source),
    ("edit-stop-extra-staged-refuses", edit_stop_extra_staged_change_refuses_continue),
    ("fold-redo-does-not-double", fold_redo_does_not_double_the_message),
    ("detached-abort-before-any-pick", detached_abort_discards_a_dirty_tree_before_any_pick),
    ("reset-keeps-assume-unchanged", reset_keeps_assume_unchanged_edit),
    ("exec-shortens-todo", exec_shortens_todo_without_panicking),
    ("filtered-merge-abort", |twin| filtered_abort(twin, "merge")),
    ("filtered-cherry-pick-abort", |twin| filtered_abort(twin, "cherry-pick")),
    ("filtered-rebase-abort", |twin| filtered_abort(twin, "rebase")),
    ("sparse-merge", |twin| sparse_outside_change(twin, "merge")),
    ("sparse-cherry-pick", |twin| sparse_outside_change(twin, "cherry-pick")),
    ("sparse-revert", |twin| sparse_outside_change(twin, "revert")),
    ("sparse-rebase", |twin| sparse_outside_change(twin, "rebase")),
];

#[test]
fn rebase_findings_match_stock_git() {
    let Ok(case) = std::env::var(CHILD) else {
        let labels: Vec<String> = CASES.iter().map(|(name, _)| name.to_string()).collect();
        assert_all_cases_succeeded(CHILD, TEST, &labels, &[], 73);
        return;
    };
    let (_, run) = CASES.iter().find(|(name, _)| *name == case).expect("known case");
    run(&TwinRepos::init(&format!("rebase-findings-{case}")));
}

fn both(twin: &TwinRepos, act: impl Fn(&Path)) {
    act(&twin.gitvane_path);
    act(&twin.git_path);
}

fn start(path: &Path) -> Result<shared_types::RebaseExecution, Error> {
    run_native_rebase(
        path.to_str().expect("utf-8 path"),
        &real_git(path, &["rev-parse", "upstream"]),
        &real_git(path, &["rev-parse", "HEAD"]),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
}

fn resume(path: &Path) -> Result<shared_types::CommitOutcome, Error> {
    continue_native_rebase(
        path.to_str().expect("utf-8 path"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
    )
}

fn git_succeeds(path: &Path, args: &[&str]) -> bool {
    real_git_output(path, args).status.success()
}

fn git_rebase(path: &Path, options: &[&str]) -> bool {
    let upstream = real_git(path, &["rev-parse", "upstream"]);
    let mut args = vec!["rebase"];
    args.extend(options);
    args.push(&upstream);
    git_succeeds(path, &args)
}

fn rebase_in_progress(path: &Path) -> bool {
    path.join(".git/rebase-merge").is_dir() || path.join(".git/rebase-apply").is_dir()
}

fn resolve(path: &Path, name: &str) {
    fs::write(path.join(name), "resolved\n").expect("resolve conflict");
    real_git(path, &["add", "--", name]);
}

fn on_upstream(path: &Path, act: impl Fn(&Path)) {
    real_git(path, &["checkout", "-q", "upstream"]);
    act(path);
    real_git(path, &["checkout", "-q", "main"]);
}

fn conflicting_history(path: &Path) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "upstream"]);
    commit_file(path, "file", "topic\n", "topic");
    commit_file(path, "gone", "gone\n", "gone");
    on_upstream(path, |path| commit_file(path, "file", "upstream\n", "upstream"));
}

fn start_interactive(path: &Path, base: &str, todo: &str) -> bool {
    let editor = path.join(".git/todo-editor");
    write_executable(&editor, "#!/bin/sh\nprintf '%s' \"$GITVANE_TEST_TODO\" > \"$1\"\n");
    let mut command = Command::new("git");
    command.arg("-C").arg(path).args(["rebase", "-i", base]);
    apply_fixed_environment(&mut command);
    command.env("GIT_SEQUENCE_EDITOR", &editor).env("GITVANE_TEST_TODO", todo);
    command.output().expect("git rebase -i").status.success()
}

fn named(path: &Path, revision: &str) -> RebaseStepMessage {
    let commit = real_git(path, &["rev-parse", revision]);
    RebaseStepMessage { commit, message: "reworded\n".to_owned() }
}

fn send(path: &Path, step: &RebaseStepMessage) -> Result<shared_types::CommitOutcome, Error> {
    continue_native_rebase_with_message(
        path.to_str().expect("utf-8 path"),
        GitEnvironmentPolicy::HonourCaller,
        StructuralPolicy::Disabled,
        Some(step),
    )
}

fn waiting(path: &Path) -> Option<String> {
    waiting_rebase_step(path.to_str().expect("utf-8 path"))
        .expect("waiting step")
        .map(|step| step.commit)
}

fn git_continues_with_editor(path: &Path) -> bool {
    let editor = path.join(".git/message-editor");
    write_executable(&editor, "#!/bin/sh\nprintf 'reworded\\n' > \"$1\"\n");
    let mut command = Command::new("git");
    command.arg("-C").arg(path).args(["rebase", "--continue"]);
    apply_fixed_environment(&mut command);
    command.env("GIT_EDITOR", &editor);
    command.output().expect("git rebase --continue").status.success()
}

fn reworded(twin: &TwinRepos, base: &str, todo: &str, step: &str, conflicts: bool) {
    both(twin, |path| {
        conflicting_history(path);
        assert_eq!(start_interactive(path, base, todo), !conflicts);
        if conflicts {
            resolve(path, "file");
        }
    });
    let message = named(&twin.gitvane_path, step);
    assert_eq!(waiting(&twin.gitvane_path), Some(message.commit.clone()));
    assert!(resume(&twin.gitvane_path).is_err());
    send(&twin.gitvane_path, &message).expect("continue with the new message");
    assert!(git_continues_with_editor(&twin.git_path));
    assert_results_match(twin);
}

fn message_for_an_edit_stop_is_not_carried_on(twin: &TwinRepos) {
    both(twin, |path| {
        conflicting_history(path);
        assert!(start_interactive(path, "main~2", "edit main~1\nreword main\n"));
    });
    let next = named(&twin.gitvane_path, "main");
    assert_eq!(waiting(&twin.gitvane_path), Some(next.commit.clone()));
    assert!(send(&twin.gitvane_path, &named(&twin.gitvane_path, "main~1")).is_err());
    send(&twin.gitvane_path, &next).expect("reword the next step");
    assert!(git_continues_with_editor(&twin.git_path));
    assert_results_match(twin);
}

fn conflict_after_a_reword_takes_no_message(twin: &TwinRepos) {
    both(twin, |path| {
        conflicting_history(path);
        assert!(start_interactive(path, "upstream", "break\nreword main\npick main~1\n"));
    });
    let first = named(&twin.gitvane_path, "main");
    assert!(send(&twin.gitvane_path, &first).is_err());
    assert!(!git_continues_with_editor(&twin.git_path));
    both(twin, |path| resolve(path, "file"));
    assert_eq!(waiting(&twin.gitvane_path), None);
    assert!(send(&twin.gitvane_path, &first).is_err());
    resume(&twin.gitvane_path).expect("continue the conflicted pick");
    real_git(&twin.git_path, &["rebase", "--continue"]);
    assert_results_match(twin);
}

fn no_step_is_waiting(twin: &TwinRepos, stop: fn(&Path)) {
    both(twin, |path| {
        conflicting_history(path);
        stop(path);
    });
    assert_eq!(waiting(&twin.gitvane_path), None);
    assert!(send(&twin.gitvane_path, &named(&twin.gitvane_path, "main")).is_err());
    resume(&twin.gitvane_path).expect("continue without a message");
    real_git(&twin.git_path, &["rebase", "--continue"]);
    assert_results_match(twin);
}

fn changed_on_both_sides(twin: &TwinRepos, ours: &[u8], theirs: &[u8], attributes: Option<&str>) {
    both(twin, |path| {
        prepare_repository(path);
        if let Some(attributes) = attributes {
            commit_file(path, ".gitattributes", attributes, "attributes");
        }
        let commit = |content: &[u8], message: &str| {
            fs::write(path.join("payload"), content).expect("write payload");
            real_git(path, &["add", "payload"]);
            real_git(path, &["commit", "-qm", message]);
        };
        let base: &[u8] = if ours.contains(&0) { b"old\0payload" } else { b"a line\n" };
        commit(base, "base");
        real_git(path, &["branch", "upstream"]);
        commit(ours, "topic change");
        on_upstream(path, |_| commit(theirs, "upstream change"));
    });
    let finished = git_rebase(&twin.git_path, &[]);
    assert_eq!(start(&twin.gitvane_path).is_ok(), finished);
    assert_eq!(rebase_in_progress(&twin.gitvane_path), !finished);
    assert_results_match(twin);
}

fn merged_history(path: &Path, conflict: bool) {
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    commit_file(path, "other", "other\n", "other");
    real_git(path, &["branch", "upstream"]);
    commit_file(path, "shared", "shared\n", "shared");
    real_git(path, &["checkout", "-qb", "side"]);
    real_git(path, &["rm", "-q", "other"]);
    real_git(path, &["commit", "-qm", "drop other"]);
    commit_file(path, "file", "side\n", "side change");
    real_git(path, &["checkout", "-q", "main"]);
    commit_file(path, "main", "main\n", "main change");
    real_git(path, &["merge", "-q", "--no-ff", "-m", "Merge branch 'side'", "side"]);
    commit_file(path, "last", "last\n", "last");
    let name = if conflict { "file" } else { "elsewhere" };
    on_upstream(path, |path| commit_file(path, name, "upstream\n", "upstream"));
    real_git(path, &["config", "rebase.rebaseMerges", "true"]);
}

fn merges_diverged(twin: &TwinRepos, conflict: bool) {
    both(twin, |path| merged_history(path, conflict));
    let finished = git_rebase(&twin.git_path, &["--rebase-merges"]);
    assert_eq!(finished, !conflict);
    let result = start(&twin.gitvane_path);
    assert_eq!(result.is_ok(), finished, "{result:?}");
    if conflict {
        assert_replayed_merges_match(twin);
        both(twin, |path| resolve(path, "file"));
        real_git(&twin.git_path, &["rebase", "--continue"]);
        real_git(&twin.gitvane_path, &["rebase", "--continue"]);
    }
    let base = real_git(&twin.gitvane_path, &["merge-base", "main", "upstream"]);
    assert_eq!(base, real_git(&twin.gitvane_path, &["rev-parse", "upstream"]));
    assert_replayed_merges_match(twin);
}

fn merges_started_by_git(twin: &TwinRepos) {
    both(twin, |path| {
        merged_history(path, true);
        real_git(path, &["config", "core.commentChar", ";"]);
        assert!(!git_rebase(path, &["--rebase-merges"]));
        let todo = fs::read_to_string(path.join(".git/rebase-merge/git-rebase-todo"))
            .expect("todo of the paused rebase");
        assert!(todo.contains("reset branch-point # shared"), "{todo}");
        resolve(path, "file");
    });
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("continue a rebase with merges started by git");
    assert_replayed_merges_match(twin);
}

fn reset_over_untracked(twin: &TwinRepos, flag: &str, blocker: &str, ignored: bool) {
    both(twin, |path| {
        conflicting_history(path);
        on_upstream(path, |path| commit_file(path, "other", "tracked\n", "other upstream"));
        assert!(!git_rebase(path, &[]));
        if flag == "--skip" {
            real_git(path, &["rm", "-q", "--cached", "other"]);
        }
        let blocker = path.join(blocker);
        fs::create_dir_all(blocker.parent().expect("blocker folder")).expect("blocker folder");
        fs::write(blocker, "precious\n").expect("write blocker");
        if ignored {
            fs::create_dir_all(path.join(".git/info")).expect("info folder");
            fs::write(path.join(".git/info/exclude"), "gone\n").expect("exclude");
        }
    });
    let ours = twin.gitvane_path.as_path();
    let result = if flag == "--skip" {
        skip_native_rebase(
            ours.to_str().expect("utf-8 path"),
            GitEnvironmentPolicy::HonourCaller,
            StructuralPolicy::Disabled,
        )
        .map(drop)
    } else {
        abort_native_rebase(ours.to_str().expect("utf-8 path"), GitEnvironmentPolicy::HonourCaller)
            .map(drop)
    };
    assert_eq!(git_succeeds(&twin.git_path, &["rebase", flag]), ignored);
    assert_eq!(result.is_ok(), ignored, "{result:?}");
    assert_eq!(rebase_in_progress(ours), !ignored);
    let expected = if ignored { "gone\n" } else { "precious\n" };
    assert_eq!(fs::read_to_string(ours.join(blocker)).expect("blocker"), expected);
    assert_results_match(twin);
}

fn todo_reset_over_untracked(twin: &TwinRepos) {
    both(twin, |path| {
        merged_history(path, true);
        assert!(!git_rebase(path, &["--rebase-merges"]));
        resolve(path, "file");
        fs::write(path.join("other"), "precious\n").expect("write untracked file");
    });
    assert!(!git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert!(resume(&twin.gitvane_path).is_err());
    let other = twin.gitvane_path.join("other");
    assert_eq!(fs::read_to_string(&other).expect("untracked file"), "precious\n");
    assert_head_matches(twin);
    both(twin, |path| fs::remove_file(path.join("other")).expect("move the file away"));
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("the reset is repeated");
    assert_results_match(twin);
}

fn pick_abort_over_untracked_folder(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        commit_file(path, "gone", "gone\n", "gone");
        real_git(path, &["checkout", "-qb", "topic"]);
        real_git(path, &["rm", "-q", "gone"]);
        commit_file(path, "file", "topic\n", "topic");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "file", "main\n", "main");
        assert!(!git_succeeds(path, &["cherry-pick", "topic"]));
        fs::create_dir(path.join("gone")).expect("folder in the way");
        fs::write(path.join("gone/kept"), "precious\n").expect("untracked file");
    });
    assert!(!git_succeeds(&twin.git_path, &["cherry-pick", "--abort"]));
    let path = twin.gitvane_path.to_str().expect("utf-8 path");
    assert!(abort_cherry_pick(path, GitEnvironmentPolicy::HonourCaller).is_err());
    assert!(twin.gitvane_path.join(".git/CHERRY_PICK_HEAD").exists());
    assert_results_match(twin);
}

fn finish_interrupted(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        commit_file(path, "file", "topic\n", "topic");
        let topic = real_git(path, &["rev-parse", "HEAD"]);
        assert!(start_interactive(path, "HEAD~1", &format!("pick {topic}\nbreak\n")));
        real_git(path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    });
    let topic = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("the finish phase is repeated");
    assert_eq!(real_git(&twin.gitvane_path, &["rev-parse", "main"]), topic);
    assert!(!rebase_in_progress(&twin.gitvane_path));
    assert_results_match(twin);
}

fn latin1_author(twin: &TwinRepos, keep_encoding: bool) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        real_git(path, &["config", "i18n.commitEncoding", "ISO-8859-1"]);
        for (name, message) in [("file", b"caf\xe9".to_vec()), ("clean", b"th\xe9".to_vec())] {
            fs::write(path.join(name), "topic\n").expect("write topic");
            real_git(path, &["add", name]);
            let mut commit = Command::new("git");
            commit.arg("-C").arg(path).args(["commit", "-q", "--author"]);
            commit.arg(OsString::from_vec(b"J\xf6rg <joerg@example.test>".to_vec()));
            commit.arg("-m").arg(OsString::from_vec(message));
            apply_fixed_environment(&mut commit);
            assert!(commit.status().expect("commit in Latin-1").success());
        }
        if !keep_encoding {
            real_git(path, &["config", "--unset", "i18n.commitEncoding"]);
        }
        on_upstream(path, |path| commit_file(path, "file", "upstream\n", "upstream"));
    });
    assert!(!git_rebase(&twin.git_path, &[]));
    assert!(start(&twin.gitvane_path).is_err());
    assert_results_match(twin);
    let script = |path: &Path| {
        fs::read(path.join(".git/rebase-merge/author-script")).expect("author-script")
    };
    assert_eq!(script(&twin.gitvane_path), script(&twin.git_path));
    both(twin, |path| resolve(path, "file"));
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("the own author-script is readable");
    assert_results_match(twin);
}

fn moved_stacked_branch(twin: &TwinRepos) {
    both(twin, |path| {
        conflicting_history(path);
        for name in ["deleted", "good", "moved"] {
            real_git(path, &["branch", name, "main~1"]);
        }
        real_git(path, &["config", "rebase.updateRefs", "true"]);
        assert!(!git_rebase(path, &[]));
        real_git(path, &["update-ref", "refs/heads/moved", "upstream"]);
        real_git(path, &["update-ref", "-d", "refs/heads/deleted"]);
        resolve(path, "file");
    });
    real_git_output(&twin.git_path, &["rebase", "--continue"]);
    let error = resume(&twin.gitvane_path).expect_err("unmoved branches are reported").to_string();
    assert!(error.contains("refs/heads/moved") && error.contains("refs/heads/deleted"), "{error}");
    assert!(!error.contains("refs/heads/good"), "{error}");
    assert!(!rebase_in_progress(&twin.gitvane_path));
    assert_results_match(twin);
}

fn hook_refuses(twin: &TwinRepos, subject: &str, git_continues: bool) {
    both(twin, |path| merged_history(path, false));
    if subject != "Merge" {
        both(twin, |path| {
            real_git(path, &["config", "--unset", "rebase.rebaseMerges"]);
            real_git(path, &["reset", "-q", "--hard", "main~2"]);
            commit_file(path, "topic", "topic\n", "topic");
        });
    }
    let ours = twin.gitvane_path.as_path();
    let hooks = ours.join(".git/refusing-hooks");
    fs::create_dir(&hooks).expect("hook folder");
    write_executable(
        &hooks.join("prepare-commit-msg"),
        &format!("#!/bin/sh\n[ ! -f .git/refuse ] || ! grep -q '^{subject}' \"$1\"\n"),
    );
    real_git(ours, &["config", "core.hooksPath", hooks.to_str().expect("utf-8 path")]);
    fs::write(ours.join(".git/refuse"), "").expect("refuse marker");
    let refused = start(ours);
    assert!(refused.is_err() && rebase_in_progress(ours), "{refused:?}");
    assert!(resume(ours).is_err());
    fs::remove_file(ours.join(".git/refuse")).expect("remove marker");
    if git_continues {
        real_git(ours, &["rebase", "--continue"]);
    } else {
        resume(ours).expect("the refused commit is written on continue");
    }
    let options: &[&str] = if subject == "Merge" { &["--rebase-merges"] } else { &[] };
    assert!(git_rebase(&twin.git_path, options));
    assert_results_match(twin);
}

fn stale_fixup_messages(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "x", "base\n", "base x");
        commit_file(path, "y", "base\n", "base y");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "a", "a\n", "A");
        commit_file(path, "x", "topic\n", "B");
        commit_file(path, "y", "topic\n", "C");
        on_upstream(path, |path| {
            commit_file(path, "x", "upstream\n", "upstream x");
            commit_file(path, "y", "upstream\n", "upstream y");
        });
        let [a, b, c] =
            ["main~2", "main~1", "main"].map(|name| real_git(path, &["rev-parse", name]));
        let todo = format!("pick {a}\nsquash {b}\npick {c}\n");
        assert!(!start_interactive(path, "upstream", &todo));
        assert!(path.join(".git/rebase-merge/message-squash").exists());
        resolve(path, "x");
    });
    assert!(!git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert!(matches!(resume(&twin.gitvane_path), Err(Error::RebaseConflict { .. })));
    for name in ["message-squash", "message-fixup", "current-fixups"] {
        assert!(!twin.gitvane_path.join(".git/rebase-merge").join(name).exists(), "{name}");
    }
    both(twin, |path| {
        resolve(path, "y");
        real_git(path, &["rebase", "--continue"]);
    });
    assert_eq!(real_git(&twin.gitvane_path, &["log", "-1", "--format=%s"]), "C");
    assert_results_match(twin);
}

fn continued_with_option(twin: &TwinRepos, options: &[&str]) {
    both(twin, |path| {
        conflicting_history(path);
        assert!(!git_rebase(path, options));
        resolve(path, "file");
    });
    resume(&twin.gitvane_path).expect("continue a rebase git started with this option");
    real_git(&twin.git_path, &["rebase", "--continue"]);
}

fn signoff_is_applied(twin: &TwinRepos) {
    continued_with_option(twin, &["--signoff"]);
    assert_results_match(twin);
}

fn committer_date_follows_author_date(twin: &TwinRepos) {
    continued_with_option(twin, &["--committer-date-is-author-date"]);
    assert_results_match(twin);
}

fn author_date_is_the_present(twin: &TwinRepos) {
    continued_with_option(twin, &["--ignore-date"]);
    let dates = |revision| real_git(&twin.gitvane_path, &["log", "-1", "--format=%at", revision]);
    for (new, old) in [("HEAD", "ORIG_HEAD"), ("HEAD~1", "ORIG_HEAD~1")] {
        assert_ne!(dates(new), dates(old));
    }
}

fn empty_commit_is_kept(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "topic\n", "topic");
        commit_file(path, "same", "same\n", "becomes empty");
        on_upstream(path, |path| {
            fs::write(path.join("same"), "same\n").expect("write same");
            real_git(path, &["add", "same"]);
            commit_file(path, "file", "upstream\n", "upstream");
        });
        assert!(!git_rebase(path, &["--empty=keep"]));
        resolve(path, "file");
    });
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("continue and keep the empty commit");
    assert_eq!(real_git(&twin.gitvane_path, &["log", "-1", "--format=%s"]), "becomes empty");
    assert_results_match(twin);
}

fn update_refs_linear(twin: &TwinRepos) {
    both(twin, |path| {
        merged_history(path, false);
        real_git(path, &["config", "--unset", "rebase.rebaseMerges"]);
        real_git(path, &["config", "rebase.updateRefs", "true"]);
        real_git(path, &["branch", "at-merge", "main~1"]);
        real_git(path, &["branch", "first", "main~2"]);
        real_git(path, &["branch", "second", "main~2"]);
    });
    let merge = real_git(&twin.git_path, &["rev-parse", "at-merge"]);
    assert!(git_rebase(&twin.git_path, &[]));
    start(&twin.gitvane_path).expect("linear rebase with stacked branches");
    assert_eq!(real_git(&twin.gitvane_path, &["rev-parse", "at-merge"]), merge);
    assert_complete_snapshot(twin);
}

fn apply_rewritten(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "first", "first\n", "first");
        commit_file(path, "file", "topic\n", "topic");
        on_upstream(path, |path| commit_file(path, "file", "upstream\n", "upstream"));
        let hooks = path.join(".git/recording-hooks");
        fs::create_dir(&hooks).expect("hook folder");
        write_executable(&hooks.join("post-rewrite"), "#!/bin/sh\ncat > .git/rewritten-record\n");
        real_git(path, &["config", "core.hooksPath", hooks.to_str().expect("utf-8 path")]);
        assert!(!git_rebase(path, &["--apply"]));
        resolve(path, "file");
    });
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("continue an apply rebase");
    let record = |path: &Path| {
        fs::read_to_string(path.join(".git/rewritten-record")).expect("post-rewrite input")
    };
    assert_eq!(record(&twin.git_path).lines().count(), 2);
    assert_eq!(record(&twin.gitvane_path), record(&twin.git_path));
}

fn apply_signoff_is_applied(twin: &TwinRepos) {
    continued_with_option(twin, &["--apply", "--signoff"]);
    assert_results_match(twin);
}

fn assert_notes_match(twin: &TwinRepos, commits: usize, other: usize) {
    assert_results_match(twin);
    for (reference, expected) in [("commits", commits), ("other", other)] {
        let listed = real_git(&twin.gitvane_path, &["notes", "--ref", reference, "list"]);
        assert_eq!(listed.lines().count(), expected, "{reference}: {listed}");
        assert_reflog_matches(twin, &format!("refs/notes/{reference}"));
    }
}

fn noted_history(path: &Path, settings: &[(&str, &str)]) {
    conflicting_history(path);
    for (commit, note) in [("main~1", "second"), ("main", "first")] {
        real_git(path, &["notes", "add", "-m", note, commit]);
        real_git(path, &["notes", "--ref", "other", "add", "-m", note, commit]);
    }
    for (name, value) in settings {
        real_git(path, &["config", name, value]);
    }
}

fn notes_follow(twin: &TwinRepos, settings: &[(&str, &str)], commits: usize, other: usize) {
    both(twin, |path| noted_history(path, settings));
    assert!(!git_rebase(&twin.git_path, &[]));
    assert!(matches!(start(&twin.gitvane_path), Err(Error::RebaseConflict { .. })));
    both(twin, |path| resolve(path, "file"));
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("continue a rebase of commits with notes");
    assert_notes_match(twin, commits, other);
}

fn notes_named_by_the_caller(twin: &TwinRepos) {
    const REFERENCES: &str = "GIT_NOTES_REWRITE_REF";
    if std::env::var_os(REFERENCES).is_some() {
        return notes_follow(twin, &[("notes.rewriteRef", "refs/notes/commits")], 2, 4);
    }
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.args(["--exact", TEST, "--nocapture"]).env(CHILD, "notes-of-the-caller");
    apply_fixed_environment(&mut command);
    command.env(REFERENCES, "refs/notes/other:refs/notes/absent");
    assert_child_succeeded(&command.output().expect("child with its own notes refs"));
}

fn notes_combine(twin: &TwinRepos, mode: &str, expected: &str) {
    both(twin, |path| {
        noted_history(path, &[("notes.rewriteRef", "refs/notes/*"), ("notes.rewriteMode", mode)]);
        let [topic, gone] = ["main~1", "main"].map(|name| real_git(path, &["rev-parse", name]));
        assert!(!start_interactive(path, "upstream", &format!("pick {topic}\nfixup {gone}\n")));
        resolve(path, "file");
    });
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("continue into the fixup");
    assert_eq!(real_git(&twin.gitvane_path, &["notes", "show", "main"]), expected);
    assert_notes_match(twin, 3, 3);
}

fn conflict_without_stages(twin: &TwinRepos, operation: &str, with_stages: bool) {
    let commit = |path: &Path, message: &str| {
        if with_stages {
            fs::write(path.join("shared"), format!("{message}\n")).expect("write shared");
        }
        real_git(path, &["add", "-A"]);
        real_git(path, &["commit", "-qm", message]);
    };
    both(twin, |path| {
        prepare_repository(path);
        fs::create_dir(path.join("d")).expect("folder");
        for name in ["one", "two"] {
            let lines: Vec<String> = (0..20).map(|line| format!("{name} {line}\n")).collect();
            fs::write(path.join("d").join(name), lines.concat()).expect("write file");
        }
        let added = path.join("d/new");
        if operation == "revert" {
            fs::write(&added, "new\n").expect("write new file");
        }
        commit(path, "base");
        real_git(path, &["branch", "upstream"]);
        if operation == "revert" {
            fs::remove_file(&added).expect("remove the file");
        } else {
            fs::write(&added, "new\n").expect("write new file");
        }
        commit(path, "change");
        if operation != "revert" {
            real_git(path, &["checkout", "-q", "upstream"]);
        }
        for (name, folder) in [("one", "e"), ("two", "g")] {
            fs::create_dir(path.join(folder)).expect("new folder");
            real_git(path, &["mv", &format!("d/{name}"), &format!("{folder}/{name}")]);
        }
        commit(path, "split");
        if operation == "rebase" {
            real_git(path, &["checkout", "-q", "main"]);
        }
    });
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    let change = |name: &str| real_git(&twin.git_path, &["rev-parse", name]);
    let stopped = match operation {
        "rebase" => {
            assert!(!git_rebase(&twin.git_path, &[]));
            let Err(Error::RebaseConflict { paths, .. }) = start(&twin.gitvane_path) else {
                panic!("the rebase must stop");
            };
            paths
        }
        "cherry-pick" => {
            let commit = change("main");
            assert!(!git_succeeds(&twin.git_path, &["cherry-pick", &commit]));
            let outcome = cherry_pick_commits(ours, &[commit], GitEnvironmentPolicy::HonourCaller)
                .expect("the pick stops with an outcome");
            let conflict = outcome.conflict.expect("the pick must stop");
            let listed = conflict.strip_prefix("conflict in: ").expect("conflict detail");
            let message = |path: &Path| fs::read(path.join(".git/MERGE_MSG")).expect("MERGE_MSG");
            assert_eq!(message(&twin.gitvane_path), message(&twin.git_path));
            listed.split(", ").filter(|path| !path.is_empty()).map(str::to_owned).collect()
        }
        _ => {
            let commit = change("main~1");
            assert!(!git_succeeds(&twin.git_path, &["revert", "--no-commit", &commit]));
            let request = RevertRequest { commit_oid: commit, mainline_parent_index: None };
            let policy = GitEnvironmentPolicy::HonourCaller;
            let Err(Error::RevertConflict { paths, .. }) = revert_no_commit(ours, &request, policy)
            else {
                panic!("the revert must stop");
            };
            paths
        }
    };
    let unmerged = real_git(&twin.git_path, &["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(stopped, unmerged.lines().collect::<Vec<_>>());
    assert_eq!(stopped.len(), usize::from(with_stages));
    assert!(twin.gitvane_path.join("d/new").is_file());
    assert_results_match(twin);
}

fn abort_over_ignored(twin: &TwinRepos, operation: &str, blocker: &str) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "gone", "gone\n", "gone");
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["checkout", "-qb", "topic"]);
        commit_file(path, "file", "topic\n", "topic");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "file", "main\n", "main");
        commit_file(path, "file", "again\n", "again");
        let change = if operation == "revert" { "main~1" } else { "topic" };
        assert!(!git_succeeds(path, &[operation, change]));
        real_git(path, &["rm", "-q", "--cached", "gone"]);
        fs::remove_file(path.join("gone")).expect("make room");
        let blocker = path.join(blocker);
        fs::create_dir_all(blocker.parent().expect("blocker folder")).expect("blocker folder");
        fs::write(blocker, "ignored\n").expect("ignored file in the way");
        fs::create_dir_all(path.join(".git/info")).expect("info folder");
        fs::write(path.join(".git/info/exclude"), "gone\n").expect("exclude");
    });
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    let policy = GitEnvironmentPolicy::HonourCaller;
    let aborted = match operation {
        "cherry-pick" => abort_cherry_pick(ours, policy).map(drop),
        "revert" => abort_revert(ours, policy).map(drop),
        _ => abort_merge(ours, policy).map(drop),
    };
    real_git(&twin.git_path, &[operation, "--abort"]);
    aborted.expect("an ignored file does not stop the abort");
    let restored = fs::read_to_string(twin.gitvane_path.join("gone")).expect("restored file");
    assert_eq!(restored, "gone\n");
    assert_results_match(twin);
}

fn continue_hook_environment(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        fs::write(path.join("file"), "topic\n").expect("write topic");
        let author = "--author=Other <other@example.test>";
        real_git(path, &["commit", "-qam", "topic", author, "--date=@1700000000 +0200"]);
        commit_file(path, "last", "last\n", "last");
        on_upstream(path, |path| commit_file(path, "file", "upstream\n", "upstream"));
        assert!(!git_rebase(path, &[]));
        resolve(path, "file");
        let hooks = path.join(".git/recording-hooks");
        fs::create_dir(&hooks).expect("hook folder");
        for name in ["prepare-commit-msg", "post-commit"] {
            let values = "$GIT_AUTHOR_NAME|$GIT_AUTHOR_EMAIL|$GIT_AUTHOR_DATE|$GIT_REFLOG_ACTION";
            write_executable(
                &hooks.join(name),
                &format!("#!/bin/sh\necho \"{name}|{values}\" >> .git/hook-record\n"),
            );
        }
        real_git(path, &["config", "core.hooksPath", hooks.to_str().expect("utf-8 path")]);
    });
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("continue with recording hooks");
    let record = |path: &Path| {
        let text = fs::read_to_string(path.join(".git/hook-record")).expect("hook record");
        text.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let (ours, git) = (record(&twin.gitvane_path), record(&twin.git_path));
    assert_eq!((ours.len(), git.len()), (4, 4), "{ours:?} {git:?}");
    assert_eq!(ours[..2], git[..2]);
    let expected = "|Other|other@example.test|@1700000000 +0200|rebase (continue)";
    assert!(ours[..2].iter().all(|line| line.ends_with(expected)), "{ours:?}");
    assert!(
        ours[2..].iter().all(|line| !line.contains("Other") && line.ends_with('|')),
        "{ours:?}"
    );
    assert_results_match(twin);
}

// NGG-4248 review C H1: a merge step that fails between writing its state
// and finishing the worktree switch must redo the merge on continue, not
// silently commit HEAD's own tree as a false merge of the side branch.
fn merge_step_untracked_redo(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "mainwork\n", "mainwork");
        real_git(path, &["checkout", "-qb", "side", "upstream"]);
        commit_file(path, "newfile", "sidecontent\n", "sidework");
        real_git(path, &["checkout", "-q", "main"]);
        real_git(path, &["merge", "-q", "--no-ff", "side", "-m", "Merge side"]);
        on_upstream(path, |path| commit_file(path, "file", "upstream-change\n", "upstream"));
    });
    let [mainwork, sidework, merge_oid] =
        ["main~1", "side", "main"].map(|name| real_git(&twin.git_path, &["rev-parse", name]));
    let todo = format!(
        "label onto\nreset onto\npick {mainwork}\nlabel mainwork-new\nreset onto\n\
         pick {sidework}\nlabel side-new\nreset mainwork-new\nbreak\nmerge -C {merge_oid} side-new\n"
    );
    both(twin, |path| assert!(!start_interactive(path, "upstream", &todo)));
    both(twin, |path| resolve(path, "file"));
    assert!(git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    resume(&twin.gitvane_path).expect("paused at break before the merge step");
    assert!(!twin.gitvane_path.join("newfile").exists());
    both(twin, |path| fs::write(path.join("newfile"), "blocker\n").expect("untracked blocker"));
    assert!(!git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert!(resume(&twin.gitvane_path).is_err(), "the untracked file must block the merge step");
    assert!(!git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert!(resume(&twin.gitvane_path).is_err(), "continuing must redo the merge, not skip it");
    both(twin, |path| fs::remove_file(path.join("newfile")).expect("remove the blocker"));
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("the merge step is redone once the blocker is gone");
    assert!(!rebase_in_progress(&twin.gitvane_path));
    assert_eq!(
        fs::read(twin.gitvane_path.join("newfile")).expect("side's file must survive the redo"),
        b"sidecontent\n"
    );
    assert_replayed_merges_match(twin);
}

// NGG-4248 review C M1: an exec script that appends to the todo must not be
// silently dropped by a stale, pre-step copy of the todo bytes.
fn exec_appended_pick_is_not_dropped(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "topic\n", "topic");
        real_git(path, &["checkout", "-qb", "sidework", "upstream"]);
        commit_file(path, "extra", "extra\n", "extra-not-in-todo");
        real_git(path, &["checkout", "-q", "main"]);
    });
    let topic = real_git(&twin.git_path, &["rev-parse", "main"]);
    let extra = real_git(&twin.git_path, &["rev-parse", "sidework"]);
    let todo = format!(
        "pick {topic}\nbreak\nexec sh -c 'echo \"pick {extra}\" >> .git/rebase-merge/git-rebase-todo'\n"
    );
    both(twin, |path| assert!(start_interactive(path, "upstream", &todo)));
    real_git(&twin.git_path, &["rebase", "--continue"]);
    resume(&twin.gitvane_path).expect("the exec-appended pick is not dropped");
    assert!(!rebase_in_progress(&twin.gitvane_path));
    assert_results_match(twin);
}

// NGG-4248 review C M2: a merge started by hand during an edit stop must
// refuse continue rather than silently amend away its second parent.
fn edit_stop_merge_refuses_amend(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "topic\n", "topic");
        real_git(path, &["checkout", "-qb", "other", "upstream"]);
        commit_file(path, "file", "other\n", "other");
        real_git(path, &["checkout", "-q", "main"]);
    });
    let topic = real_git(&twin.git_path, &["rev-parse", "main"]);
    let other = real_git(&twin.git_path, &["rev-parse", "other"]);
    let todo = format!("edit {topic}\n");
    both(twin, |path| assert!(start_interactive(path, "upstream", &todo)));
    both(twin, |path| {
        assert!(!git_succeeds(path, &["merge", "--no-edit", &other]));
        resolve(path, "file");
    });
    assert!(!git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert!(resume(&twin.gitvane_path).is_err());
    assert_eq!(real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]), topic);
    assert!(twin.gitvane_path.join(".git/MERGE_HEAD").exists());
    assert_results_match(twin);
}

// NGG-4248 review C M3: a hook refusal on a clean pick must still leave
// MERGE_MSG so a later continue can finish the commit (cherry_pick.rs:97).
fn cherry_pick_hook_refusal_keeps_merge_message(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        commit_file(path, "topic", "topic\n", "topic");
    });
    let topic = real_git(&twin.git_path, &["rev-parse", "main"]);
    both(twin, |path| {
        real_git(path, &["checkout", "-q", "main~1"]);
        let hooks = path.join(".git/refusing-hooks");
        fs::create_dir(&hooks).expect("hook folder");
        write_executable(
            &hooks.join("prepare-commit-msg"),
            "#!/bin/sh\n[ ! -f .git/refuse ] || exit 1\n",
        );
        real_git(path, &["config", "core.hooksPath", hooks.to_str().expect("utf-8 path")]);
        fs::write(path.join(".git/refuse"), "").expect("refuse marker");
    });
    assert!(!git_succeeds(&twin.git_path, &["cherry-pick", &topic]));
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    let policy = GitEnvironmentPolicy::HonourCaller;
    assert!(cherry_pick_commits(ours, std::slice::from_ref(&topic), policy).is_err());
    assert!(twin.gitvane_path.join(".git/CHERRY_PICK_HEAD").exists());
    assert_eq!(
        fs::read(twin.gitvane_path.join(".git/MERGE_MSG")).expect("gitvane MERGE_MSG"),
        fs::read(twin.git_path.join(".git/MERGE_MSG")).expect("git MERGE_MSG"),
    );
    both(twin, |path| fs::remove_file(path.join(".git/refuse")).expect("remove marker"));
    real_git(&twin.git_path, &["cherry-pick", "--continue"]);
    continue_cherry_pick(ours, policy).expect("MERGE_MSG lets the commit finish");
    assert_results_match(twin);
}

// NGG-4248 review C M4: a chain of fixups must rewrite every source commit
// to the final oid, not silently drop a sibling sharing the same target.
fn fixup_chain_rewrites_every_source(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "a", "a\n", "A");
        commit_file(path, "x", "x\n", "X");
        commit_file(path, "y", "y\n", "Y");
        let hooks = path.join(".git/recording-hooks");
        fs::create_dir(&hooks).expect("hook folder");
        write_executable(&hooks.join("post-rewrite"), "#!/bin/sh\ncat > .git/rewritten-record\n");
        real_git(path, &["config", "core.hooksPath", hooks.to_str().expect("utf-8 path")]);
    });
    let [a, x, y] =
        ["main~2", "main~1", "main"].map(|name| real_git(&twin.git_path, &["rev-parse", name]));
    let todo = format!("pick {a}\nfixup {x}\nfixup {y}\n");
    both(twin, |path| assert!(start_interactive(path, "upstream", &todo)));
    let record = |path: &Path| -> Vec<String> {
        let mut lines: Vec<String> = fs::read_to_string(path.join(".git/rewritten-record"))
            .expect("post-rewrite input")
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    };
    let (ours, git) = (record(&twin.gitvane_path), record(&twin.git_path));
    assert_eq!(ours.len(), 3, "{ours:?}");
    assert_eq!(ours, git);
    let final_oids: std::collections::BTreeSet<&str> =
        ours.iter().map(|line| line.split_whitespace().nth(1).expect("target oid")).collect();
    assert_eq!(final_oids.len(), 1, "every source must land on the same final commit: {ours:?}");
    assert_results_match(twin);
}

// NGG-4248 review C L3: once the user's own commit moves HEAD past the
// recorded edit stop, further staged changes must refuse continue rather
// than restamp them with the stale saved author and message.
fn edit_stop_extra_staged_change_refuses_continue(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "topic\n", "topic");
    });
    let topic = real_git(&twin.git_path, &["rev-parse", "main"]);
    let todo = format!("edit {topic}\n");
    both(twin, |path| assert!(start_interactive(path, "upstream", &todo)));
    both(twin, |path| {
        commit_file(path, "extra", "extra\n", "own extra commit");
        fs::write(path.join("more"), "more\n").expect("write extra file");
        real_git(path, &["add", "more"]);
    });
    assert!(!git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert!(resume(&twin.gitvane_path).is_err());
    assert_results_match(twin);
}

// NGG-4248 review C L4: redoing a squash that was already folded in must be
// a no-op, not a second concatenation of the replayed message.
fn fold_redo_does_not_double_the_message(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        commit_file(path, "other", "obase\n", "other base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "first\n", "first");
        commit_file(path, "other", "second\n", "second");
        on_upstream(path, |path| commit_file(path, "file", "upstream\n", "upstream"));
    });
    let [first, second] =
        ["main~1", "main"].map(|name| real_git(&twin.git_path, &["rev-parse", name]));
    let todo = format!("pick {first}\nsquash {second}\nbreak\n");
    both(twin, |path| assert!(!start_interactive(path, "upstream", &todo)));
    both(twin, |path| resolve(path, "file"));
    assert!(git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    resume(&twin.gitvane_path).expect("the pick, squash and break land cleanly");
    assert!(rebase_in_progress(&twin.gitvane_path));
    let expected = real_git(&twin.gitvane_path, &["log", "-1", "--format=%B"]);
    let todo_path = twin.gitvane_path.join(".git/rebase-merge/git-rebase-todo");
    let mut replayed = fs::read(&todo_path).expect("paused todo");
    let mut reinserted = format!("squash {second}\n").into_bytes();
    reinserted.append(&mut replayed);
    fs::write(&todo_path, reinserted).expect("reinsert the already-applied squash");
    resume(&twin.gitvane_path).expect("the redo is a no-op, not a second fold");
    assert!(git_succeeds(&twin.git_path, &["rebase", "--continue"]));
    assert_eq!(real_git(&twin.gitvane_path, &["log", "-1", "--format=%B"]), expected);
    assert!(!rebase_in_progress(&twin.gitvane_path));
    assert_results_match(twin);
}

// NGG-4248 review C L5: a dirty tree left before any pick ever ran must not
// block an abort back to the original, unmoved HEAD.
fn detached_abort_discards_a_dirty_tree_before_any_pick(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "topic\n", "topic");
        let topic = real_git(path, &["rev-parse", "HEAD"]);
        real_git(path, &["checkout", "-q", "--detach", &topic]);
    });
    let topic = real_git(&twin.git_path, &["rev-parse", "HEAD"]);
    both(twin, |path| {
        let editor = path.join(".git/todo-editor");
        write_executable(&editor, "#!/bin/sh\nprintf 'break\\n' > \"$1\"\n");
        let mut command = Command::new("git");
        command.arg("-C").arg(path).args(["rebase", "-i", "--onto", &topic, "upstream"]);
        apply_fixed_environment(&mut command);
        command.env("GIT_SEQUENCE_EDITOR", &editor);
        assert!(command.output().expect("git rebase -i").status.success());
        fs::write(path.join("file"), "dirty\n").expect("dirty the tree");
    });
    assert_eq!(real_git(&twin.git_path, &["rev-parse", "HEAD"]), topic);
    real_git(&twin.git_path, &["rebase", "--abort"]);
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    abort_native_rebase(ours, GitEnvironmentPolicy::HonourCaller)
        .expect("a dirty tree before any pick must not block the abort");
    assert!(!rebase_in_progress(&twin.gitvane_path));
    assert_eq!(real_git(&twin.gitvane_path, &["rev-parse", "HEAD"]), topic);
    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("file")).expect("restored file"),
        "topic\n"
    );
    assert_results_match(twin);
}

// NGG-4248 F2: a sequencer "reset" step inside a rebase with merges must
// keep an assume-unchanged edit the way git does, not restore it from the
// commit the reset lands on.
fn reset_keeps_assume_unchanged_edit(twin: &TwinRepos) {
    both(twin, |path| {
        prepare_repository(path);
        commit_file(path, "marked", "committed\n", "base");
        real_git(path, &["branch", "upstream"]);
        real_git(path, &["checkout", "-qb", "side"]);
        commit_file(path, "side", "side\n", "side");
        real_git(path, &["checkout", "-q", "main"]);
        commit_file(path, "main", "main\n", "main change");
        real_git(path, &["merge", "-q", "--no-ff", "-m", "Merge branch 'side'", "side"]);
        on_upstream(path, |path| commit_file(path, "elsewhere", "upstream\n", "upstream"));
        real_git(path, &["config", "rebase.rebaseMerges", "true"]);
        real_git(path, &["update-index", "--assume-unchanged", "marked"]);
        fs::write(path.join("marked"), "hidden edit\n").expect("hide a local edit");
    });
    assert!(git_rebase(&twin.git_path, &["--rebase-merges"]), "a clean merge replay");
    let result = start(&twin.gitvane_path);
    assert!(result.is_ok(), "{result:?}");
    assert!(!rebase_in_progress(&twin.gitvane_path));
    let expected = fs::read_to_string(twin.git_path.join("marked")).expect("git's marked contents");
    assert_eq!(expected, "hidden edit\n");
    assert_eq!(
        fs::read_to_string(twin.gitvane_path.join("marked")).expect("GitVane's marked contents"),
        expected
    );
}

// NGG-4248 F7: an exec script that shortens git-rebase-todo below the
// length of its own line and exits non-zero must fail cleanly, not panic.
fn exec_shortens_todo_without_panicking(twin: &TwinRepos) {
    let path = &twin.gitvane_path;
    prepare_repository(path);
    commit_file(path, "file", "base\n", "base");
    real_git(path, &["branch", "upstream"]);
    commit_file(path, "file", "topic\n", "topic");
    let topic = real_git(path, &["rev-parse", "main"]);
    let todo = format!(
        "pick {topic}\nbreak\nexec sh -c 'printf \"\" > .git/rebase-merge/git-rebase-todo; exit 1'\n"
    );
    assert!(start_interactive(path, "upstream", &todo), "git pauses cleanly at break");
    let error = resume(path).expect_err("a todo shortened mid-exec must not panic");
    assert!(matches!(error, Error::Git { .. }), "{error:?}");
}

// see NGG-4248
fn filtered_abort(twin: &TwinRepos, operation: &str) {
    both(twin, |path| {
        prepare_repository(path);
        real_git(path, &["config", "filter.x.smudge", "sed s/^P:/R:/"]);
        real_git(path, &["config", "filter.x.clean", "sed s/^R:/P:/"]);
        real_git(path, &["config", "filter.x.required", "true"]);
        commit_file(path, ".gitattributes", "*.bin filter=x\n", "attributes");
        commit_file(path, "a.bin", "R:1\n", "filtered");
        commit_file(path, "file", "base\n", "base");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "file", "main\n", "main change");
        on_upstream(path, |path| {
            fs::write(path.join("a.bin"), "R:2\n").expect("filtered change");
            real_git(path, &["add", "a.bin"]);
            commit_file(path, "file", "upstream\n", "upstream");
        });
        fs::write(path.join("a.bin"), "R:1\n").expect("same content, newer time");
    });
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    let policy = GitEnvironmentPolicy::HonourCaller;
    assert!(!git_succeeds(&twin.git_path, &[operation, "upstream"]));
    match operation {
        "merge" => {
            start_merge(ours, "upstream", false, None, policy, StructuralPolicy::Disabled)
                .expect("a stopped merge");
        }
        "cherry-pick" => {
            let upstream = real_git(&twin.gitvane_path, &["rev-parse", "upstream"]);
            cherry_pick_commits(ours, &[upstream], policy).expect("a stopped cherry-pick");
        }
        _ => {
            let stopped = start(&twin.gitvane_path);
            assert!(matches!(stopped, Err(Error::RebaseConflict { .. })), "{stopped:?}");
        }
    }
    both(twin, |path| {
        assert_eq!(fs::read_to_string(path.join("a.bin")).expect("filtered file"), "R:2\n");
    });
    real_git(&twin.git_path, &[operation, "--abort"]);
    match operation {
        "merge" => abort_merge(ours, policy).map(drop),
        "cherry-pick" => abort_cherry_pick(ours, policy).map(drop),
        _ => abort_native_rebase(ours, policy).map(drop),
    }
    .expect("abort with a filtered file");
    both(twin, |path| {
        assert_eq!(fs::read_to_string(path.join("a.bin")).expect("filtered file"), "R:1\n");
        assert_eq!(real_git(path, &["status", "--porcelain"]), "");
    });
    assert_results_match(twin);
}

// see NGG-4248
fn sparse_outside_change(twin: &TwinRepos, operation: &str) {
    both(twin, |path| {
        prepare_repository(path);
        for folder in ["in", "d"] {
            fs::create_dir(path.join(folder)).expect("folder");
        }
        commit_file(path, "in/i", "in\n", "inside");
        commit_file(path, "d/kept", "kept\n", "outside");
        commit_file(path, "d/z", "one\n", "outside, changed later");
        real_git(path, &["branch", "upstream"]);
        commit_file(path, "in/main", "main\n", "main change");
        on_upstream(path, |path| {
            fs::write(path.join("d/z"), "two\n").expect("change outside the cone");
            real_git(path, &["add", "d/z"]);
            commit_file(path, "in/i", "upstream\n", "upstream");
        });
        if operation == "revert" {
            real_git(path, &["checkout", "-q", "-B", "main", "upstream"]);
        }
        real_git(path, &["sparse-checkout", "set", "--cone", "in"]);
        assert!(!path.join("d").exists());
    });
    let ours = twin.gitvane_path.to_str().expect("utf-8 path");
    let policy = GitEnvironmentPolicy::HonourCaller;
    let upstream = real_git(&twin.gitvane_path, &["rev-parse", "upstream"]);
    let arguments: &[&str] = match operation {
        "revert" => &["revert", "--no-edit", "upstream"],
        "merge" => &["merge", "--no-edit", "upstream"],
        _ => &[operation, "upstream"],
    };
    assert!(git_succeeds(&twin.git_path, arguments));
    match operation {
        "merge" => {
            start_merge(ours, "upstream", false, None, policy, StructuralPolicy::Disabled).map(drop)
        }
        "cherry-pick" => cherry_pick_commits(ours, &[upstream], policy).map(drop),
        "revert" => {
            let request = RevertRequest { commit_oid: upstream, mainline_parent_index: None };
            revert_commit(ours, &request, policy).map(drop)
        }
        _ => start(&twin.gitvane_path).map(drop),
    }
    .expect("a change outside the cone");
    both(twin, |path| assert!(!path.join("d").exists()));
    assert_results_match(twin);
}
