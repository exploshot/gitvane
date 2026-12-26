use std::{collections::BTreeSet, fs, path::Path, process::Command};

use git_engine::{
    AbortChoice, MergeStatus, StructuralPolicy, abort_merge_recovery, amend_commit, continue_merge,
    create_commit, create_tag, discard_merge_recovery, merge_recovery_state, pull_branch,
    resume_merge, start_merge,
};
use git2::Repository;
use shared_errors::Error;
use shared_types::{
    PullPolicy, PullRequest, PullStatus, SwitchReturnStatus, TagAnnotation, TagCreateRequest,
};

use crate::commit_twin::{
    FILE, MESSAGE, OTHER, POLICY, PREPARING_PHASE_SINCE, build_twin, child, fixture, hook, request,
    resolved_operation, run_git, run_twin, signer_script, stage,
};
use crate::common::git_twin::{
    TwinRepos, apply_fixed_environment, assert_child_succeeded, assert_head_matches,
    assert_identical, assert_index_matches, assert_refs_match, assert_state_files_match,
    assert_worktree_matches, real_git, real_git_output,
};
use crate::common::git_version::{Version, running_git_version};
use crate::common::script_fixture::write_executable;
use crate::pull::Credentials;

const LOCAL: &str = "local.txt";
const STAGED: &str = "staged.txt";
const LOCAL_EDIT: &str = "local edit\n";
const AUTOSTASH: &str = "MERGE_AUTOSTASH";
const STASH: &str = "refs/stash";
const SIDE: &str = "side";
const TRACE: &str = "trace";

fn save(path: &Path, name: &str, contents: &str) {
    fs::write(path.join(name), contents).unwrap();
    run_git(path, &["add", "--", name], true);
}

fn commit_all(path: &Path, message: &str) {
    run_git(path, &["commit", "--quiet", "-m", message], true);
}

fn diverged(path: &Path, conflicts: bool, clashes: bool) {
    fixture(path);
    save(path, LOCAL, "base\n");
    commit_all(path, "base files");
    run_git(path, &["switch", "--quiet", "-c", SIDE], true);
    save(path, FILE, "side\n");
    if clashes {
        save(path, LOCAL, "side\n");
    }
    commit_all(path, "side change");
    run_git(path, &["switch", "--quiet", "main"], true);
    save(path, if conflicts { FILE } else { OTHER }, "main\n");
    commit_all(path, "main change");
}

fn stopped_merge(path: &Path, revision: &str) {
    run_git(path, &["merge", "--quiet", revision], false);
    save(path, FILE, "resolved\n");
}

fn assert_same_outcome(twin: &TwinRepos) {
    assert_refs_match(twin);
    assert_head_matches(twin);
    assert_index_matches(twin);
    assert_worktree_matches(twin);
    assert_state_files_match(twin);
}

#[derive(Clone, Copy, Debug)]
enum Finish {
    CleanMerge,
    FastForward,
    Continue,
    Commit,
}

// see NGG-4248
#[test]
fn a_finished_merge_gives_the_saved_changes_back() {
    if child() {
        return;
    }
    for finish in [Finish::CleanMerge, Finish::FastForward, Finish::Continue, Finish::Commit] {
        for clashes in [false, true] {
            let name = format!("merge-autostash-{finish:?}-{clashes}");
            let stops = matches!(finish, Finish::Continue | Finish::Commit);
            let twin = build_twin(&name, |path| {
                diverged(path, stops, clashes);
                if matches!(finish, Finish::FastForward) {
                    run_git(path, &["reset", "--quiet", "--hard", "HEAD~1"], true);
                }
                fs::write(path.join(LOCAL), LOCAL_EDIT).unwrap();
                if !clashes {
                    save(path, STAGED, "staged\n");
                }
                run_git(path, &["config", "merge.autostash", "true"], true);
                if stops {
                    stopped_merge(path, SIDE);
                    assert!(path.join(".git").join(AUTOSTASH).exists(), "{name}");
                }
            });
            let arguments: &[&str] = match finish {
                Finish::CleanMerge | Finish::FastForward => {
                    &["merge", "--quiet", "--no-edit", SIDE]
                }
                Finish::Continue => &["merge", "--continue"],
                Finish::Commit => &["commit", "--quiet", "-m", MESSAGE],
            };
            let mut told = false;
            run_twin(
                &twin,
                |path| {
                    let merged = match finish {
                        Finish::CleanMerge | Finish::FastForward => {
                            start_merge(path, SIDE, false, None, POLICY, StructuralPolicy::Disabled)
                        }
                        Finish::Continue => {
                            continue_merge(path, None, POLICY, StructuralPolicy::Disabled)
                        }
                        Finish::Commit => {
                            let written =
                                create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY)
                                    .unwrap();
                            told = written.stderr.unwrap().contains("kept in the stash");
                            return;
                        }
                    }
                    .unwrap();
                    assert!(matches!(merged.status, MergeStatus::Merged), "{name}");
                    told = merged
                        .local_changes
                        .is_some_and(|changes| matches!(changes.status, SwitchReturnStatus::Kept));
                },
                arguments,
            );
            assert_eq!(told, clashes, "{name}: only a clash is reported");
            assert_eq!(twin.gitvane.find_reference(STASH).is_ok(), clashes, "{name}");
            assert!(!twin.gitvane.path().join(AUTOSTASH).exists(), "{name}");
            let local = fs::read_to_string(twin.gitvane_path.join(LOCAL)).unwrap();
            assert!(local.contains(LOCAL_EDIT), "{name}: {local}");
            assert_same_outcome(&twin);
        }
    }
}

// see NGG-4248
#[test]
fn a_refused_commit_leaves_the_saved_changes_waiting() {
    if child() {
        return;
    }
    let twin = build_twin("merge-autostash-refused", |path| {
        diverged(path, true, false);
        fs::write(path.join(LOCAL), LOCAL_EDIT).unwrap();
        run_git(path, &["config", "merge.autostash", "true"], true);
        stopped_merge(path, SIDE);
        hook(path, "pre-commit", "#!/bin/sh\nexit 1\n");
    });
    let path = twin.gitvane_path.to_str().unwrap();
    assert!(create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).is_err());
    run_git(&twin.git_path, &["commit", "--quiet", "-m", MESSAGE], false);
    assert!(twin.gitvane.path().join(AUTOSTASH).exists());
    assert_same_outcome(&twin);
}

// see NGG-4248
#[test]
fn a_clean_merge_refused_by_a_hook_stays_open_with_the_saved_changes() {
    if child() {
        return;
    }
    for name in ["pre-merge-commit", "commit-msg"] {
        let twin = build_twin(&format!("merge-refused-{name}"), |path| {
            diverged(path, false, false);
            fs::write(path.join(LOCAL), LOCAL_EDIT).unwrap();
            run_git(path, &["config", "merge.autostash", "true"], true);
            hook(path, name, "#!/bin/sh\nexit 1\n");
        });
        let path = twin.gitvane_path.to_str().unwrap();
        assert!(start_merge(path, SIDE, false, None, POLICY, StructuralPolicy::Disabled).is_err());
        run_git(&twin.git_path, &["merge", "--quiet", "--no-edit", SIDE], false);
        assert!(twin.gitvane.path().join(AUTOSTASH).exists(), "{name}");
        assert_same_outcome(&twin);
        for repo in [&twin.gitvane, &twin.git] {
            hook(repo.workdir().unwrap(), name, "#!/bin/sh\nexit 0\n");
        }
        run_twin(&twin, |path| resume(path, false), &["merge", "--continue"]);
        assert_eq!(fs::read_to_string(twin.gitvane_path.join(LOCAL)).unwrap(), LOCAL_EDIT);
        assert_same_outcome(&twin);
    }
}

fn resume(path: &str, clashes: bool) {
    let state = merge_recovery_state(path).unwrap();
    let session = state.session().unwrap();
    let merged =
        resume_merge(path, session, &[], None, POLICY, StructuralPolicy::Disabled).unwrap();
    assert!(matches!(merged.status, MergeStatus::Merged));
    assert_eq!(merged.local_changes.is_some(), clashes);
}

// see NGG-4248
#[test]
fn a_stopped_merge_with_saved_changes_can_be_ended_from_the_app() {
    if child() {
        return;
    }
    let build = |name: &str, clashes: bool| {
        build_twin(name, |path| {
            diverged(path, true, clashes);
            fs::write(path.join(LOCAL), LOCAL_EDIT).unwrap();
            run_git(path, &["config", "merge.autostash", "true"], true);
            stopped_merge(path, SIDE);
            assert!(path.join(".git").join(AUTOSTASH).exists(), "{name}");
        })
    };
    for clashes in [false, true] {
        let twin = build(&format!("recovery-continue-{clashes}"), clashes);
        run_twin(&twin, |path| resume(path, clashes), &["merge", "--continue"]);
        assert_eq!(twin.gitvane.find_reference(STASH).is_ok(), clashes);
        assert_same_outcome(&twin);
    }
    let twin = build("recovery-abort", true);
    run_twin(
        &twin,
        |path| {
            let state = merge_recovery_state(path).unwrap();
            let ended = abort_merge_recovery(
                path,
                state.session().unwrap(),
                POLICY,
                &AbortChoice { keep_changes: true, ..AbortChoice::default() },
            )
            .unwrap();
            assert!(ended.local_changes.is_none());
            assert!(ended.discard.discard_id.is_some());
        },
        &["merge", "--abort"],
    );
    assert_eq!(fs::read_to_string(twin.gitvane_path.join(LOCAL)).unwrap(), LOCAL_EDIT);
    assert_same_outcome(&twin);

    let twin = build("recovery-discard", true);
    let path = twin.gitvane_path.to_str().unwrap();
    let state = merge_recovery_state(path).unwrap();
    let ended = discard_merge_recovery(path, state.session().unwrap(), POLICY, false, &[]).unwrap();
    run_git(&twin.git_path, &["reset", "--quiet", "--hard"], true);
    let kept = ended.local_changes.unwrap();
    assert_eq!(kept.status, SwitchReturnStatus::Kept);
    assert_eq!(kept.stash_oid, twin.gitvane.refname_to_id(STASH).unwrap().to_string());
    for path in [&twin.gitvane_path, &twin.git_path] {
        let saved = real_git_output(path, &["show", "refs/stash:local.txt"]);
        assert_eq!(saved.stdout, LOCAL_EDIT.as_bytes());
    }
}

const ENVIRONMENT_HOOK: &str = "#!/bin/sh
hook=${0##*/}
hook=${hook%.body}
[ \"$hook\" = reference-transaction ] && hook=\"$hook $1\"
line=$hook
for name in GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_IMPLICIT_WORK_TREE \
GIT_REFLOG_ACTION GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_AUTHOR_DATE GIT_EDITOR; do
    eval \"value=\\${$name-unset}\"
    line=\"$line $name=$value\"
done
printf '%s\\n' \"$line\" >> \"${0%/*}/../trace\"
";
const TRACED_HOOKS: [&str; 8] = [
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "post-rewrite",
    "pre-merge-commit",
    "post-merge",
    "reference-transaction",
];

fn trace_environment(path: &Path, git_directory: &Path) {
    let hooks = git_directory.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    for name in TRACED_HOOKS {
        write_executable(&hooks.join(name), ENVIRONMENT_HOOK);
    }
    run_git(path, &["config", "core.hooksPath", hooks.to_str().unwrap()], true);
}

fn environments(git_directory: &Path, root: &Path) -> BTreeSet<String> {
    let has_preparing = running_git_version() >= PREPARING_PHASE_SINCE;
    fs::read_to_string(git_directory.join(TRACE))
        .unwrap()
        .replace(root.canonicalize().unwrap().to_str().unwrap(), "<root>")
        .lines()
        .filter(|line| !line.starts_with("reference-transaction aborted"))
        .filter(|line| has_preparing || !line.starts_with("reference-transaction preparing"))
        .map(str::to_owned)
        .collect()
}

// see NGG-4248
#[test]
fn hooks_get_the_environment_git_gives_them() {
    if child() {
        return;
    }
    let cases: [(&str, &[&str], &[&str]); 6] = [
        ("commit", &["commit", "--quiet", "-m", MESSAGE], &["pre-commit", "post-commit"]),
        (
            "amend",
            &["commit", "--quiet", "--amend", "-m", MESSAGE],
            &["commit-msg", "post-rewrite"],
        ),
        ("linked", &["commit", "--quiet", "-m", MESSAGE], &["pre-commit", "post-commit"]),
        (
            "merge",
            &["merge", "--quiet", "--no-edit", SIDE],
            &["pre-merge-commit", "commit-msg", "post-merge"],
        ),
        ("fast-forward", &["merge", "--quiet", SIDE], &["post-merge"]),
        (
            "continue",
            &["merge", "--continue"],
            &["pre-commit", "prepare-commit-msg", "post-commit"],
        ),
    ];
    for (name, arguments, expected) in cases {
        let linked = name == "linked";
        let at = |path: &Path| if linked { path.join("linked") } else { path.to_path_buf() };
        let twin = build_twin(&format!("hook-environment-{name}"), |path| {
            match name {
                "merge" => diverged(path, false, false),
                "fast-forward" => {
                    diverged(path, false, false);
                    run_git(path, &["reset", "--quiet", "--hard", "HEAD~1"], true);
                }
                "continue" => {
                    diverged(path, true, false);
                    stopped_merge(path, SIDE);
                }
                _ => fixture(path),
            }
            if linked {
                run_git(path, &["worktree", "add", "--quiet", "--detach", "linked", "HEAD"], true);
                stage(&Repository::open(at(path)).unwrap(), "linked change\n");
            }
            trace_environment(path, &path.join(".git"));
        });
        let ours = at(&twin.gitvane_path);
        let path = ours.to_str().unwrap();
        match name {
            "merge" | "fast-forward" => {
                start_merge(path, SIDE, false, None, POLICY, StructuralPolicy::Disabled).unwrap();
            }
            "continue" => {
                continue_merge(path, None, POLICY, StructuralPolicy::Disabled).unwrap();
            }
            _ => {
                let request = request(&Repository::open(&ours).unwrap(), MESSAGE);
                let commit = if name == "amend" { amend_commit } else { create_commit };
                commit(path, &request, POLICY).unwrap();
            }
        }
        run_git(&at(&twin.git_path), arguments, true);
        let ours = environments(twin.gitvane.path(), &twin.gitvane_path);
        let theirs = environments(twin.git.path(), &twin.git_path);
        for hook in expected.iter().chain(&["reference-transaction"]) {
            assert!(theirs.iter().any(|line| line.starts_with(hook)), "{name}: git ran {hook}");
        }
        assert_eq!(ours, theirs, "{name}");
    }
}

// see NGG-4248
#[test]
fn a_fast_forward_pull_runs_post_merge() {
    if child() {
        return;
    }
    for edited in [false, true] {
        let twin = build_twin(&format!("pull-post-merge-{edited}"), |path| {
            diverged(path, false, false);
            run_git(path, &["reset", "--quiet", "--hard", "HEAD~1"], true);
            run_git(path, &["clone", "--quiet", "--bare", ".", ".git/upstream.git"], true);
            run_git(path, &["push", "--quiet", ".git/upstream.git", "side:main"], true);
            let upstream = path.join(".git/upstream.git");
            run_git(path, &["remote", "add", "origin", upstream.to_str().unwrap()], true);
            run_git(path, &["config", "branch.main.remote", "origin"], true);
            run_git(path, &["config", "branch.main.merge", "refs/heads/main"], true);
            run_git(path, &["config", "pull.ff", "only"], true);
            if edited {
                fs::write(path.join(LOCAL), LOCAL_EDIT).unwrap();
            }
            trace_environment(path, &path.join(".git"));
        });
        let request = PullRequest {
            target: None,
            expected_branch: None,
            policy: PullPolicy::FastForwardOnly,
        };
        run_twin(
            &twin,
            |path| {
                let pulled = pull_branch(
                    path,
                    &request,
                    &Credentials::default(),
                    &|| false,
                    POLICY,
                    StructuralPolicy::Disabled,
                )
                .unwrap();
                assert_eq!(pulled.status, PullStatus::FastForwarded);
            },
            &["pull"],
        );
        let merged = |repo: &Repository, root: &Path| {
            let mut lines = environments(repo.path(), root);
            lines.retain(|line| line.starts_with("post-merge "));
            lines
        };
        let theirs = merged(&twin.git, &twin.git_path);
        assert_eq!(theirs.len(), 1, "{theirs:?}");
        assert_eq!(merged(&twin.gitvane, &twin.gitvane_path), theirs);
        assert_head_matches(&twin);
        assert_worktree_matches(&twin);
    }
}

// see NGG-4248
#[test]
fn a_bare_repository_names_itself_to_its_hooks() {
    if child() {
        return;
    }
    let twin = build_twin("hook-environment-bare", |path| {
        fixture(path);
        run_git(path, &["clone", "--quiet", "--bare", ".", "bare.git"], true);
        let bare = path.join("bare.git");
        trace_environment(&bare, &bare);
    });
    let target = twin.git.refname_to_id("HEAD").unwrap().to_string();
    let ours = twin.gitvane_path.join("bare.git");
    let theirs = twin.git_path.join("bare.git");
    create_tag(ours.to_str().unwrap(), &tag_request("light", &target, None), POLICY).unwrap();
    run_git(&theirs, &["tag", "light", &target], true);
    let ours = environments(&ours, &twin.gitvane_path);
    assert!(ours.iter().any(|line| line.contains(" GIT_DIR=. ")), "{ours:?}");
    assert_eq!(ours, environments(&theirs, &twin.git_path));
}

// see NGG-4248
#[test]
fn an_empty_hooks_path_runs_no_hook() {
    if child() {
        return;
    }
    let twin = build_twin("empty-hooks-path", |path| {
        fixture(path);
        write_executable(&path.join("pre-commit"), "#!/bin/sh\nexit 1\n");
        run_git(path, &["config", "core.hooksPath", ""], true);
    });
    run_twin(
        &twin,
        |path| {
            create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
        },
        &["commit", "--quiet", "-m", MESSAGE],
    );
    assert_identical(&twin);
}

fn use_signer(path: &Path) {
    write_executable(&path.join("recording-signer"), signer_script("openpgp"));
    run_git(path, &["config", "gpg.program", "./recording-signer"], true);
    run_git(path, &["config", "user.signingkey", "fixture-key"], true);
}

// see NGG-4248
#[test]
fn a_commit_finishes_the_merge_of_an_annotated_tag() {
    if child() {
        return;
    }
    for (name, flag) in [("annotated", "-a"), ("signed", "-s")] {
        let twin = build_twin(&format!("commit-merged-tag-{name}"), |path| {
            diverged(path, true, false);
            use_signer(path);
            run_git(path, &["tag", flag, "-m", "release", "release", SIDE], true);
            stopped_merge(path, "release");
        });
        run_twin(
            &twin,
            |path| {
                create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
            },
            &["commit", "--quiet", "-m", MESSAGE],
        );
        let commit = twin.gitvane.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(commit.parent_count(), 2, "{name}");
        let signed = commit.raw_header().unwrap().contains("mergetag object ");
        assert_eq!(signed, flag == "-s", "{name}");
        assert_identical(&twin);
    }
}

// see NGG-4248
#[test]
fn continuing_a_merge_runs_the_hooks_of_a_commit() {
    if child() {
        return;
    }
    let twin = build_twin("continue-merge-hooks", |path| {
        diverged(path, true, false);
        stopped_merge(path, SIDE);
        for name in TRACED_HOOKS.into_iter().filter(|name| *name != "reference-transaction") {
            hook(path, name, &format!("#!/bin/sh\necho {name} >> .git/{TRACE}\n"));
        }
    });
    run_twin(
        &twin,
        |path| {
            continue_merge(path, None, POLICY, StructuralPolicy::Disabled).unwrap();
        },
        &["merge", "--continue"],
    );
    let trace = |repo: &Repository| fs::read_to_string(repo.path().join(TRACE)).unwrap();
    assert_eq!(trace(&twin.gitvane), "pre-commit\nprepare-commit-msg\ncommit-msg\npost-commit\n");
    assert_eq!(trace(&twin.gitvane), trace(&twin.git));
}

const HOME_IN_PROGRAM_SINCE: Version = (2, 54, 0);

// see NGG-4248
#[test]
fn signing_programs_may_start_with_the_home_directory() {
    const MARKER: &str = "GITVANE_SIGNER_HOME_TEST";
    if std::env::var_os(MARKER).is_none() {
        let home = tempfile::tempdir().unwrap();
        let test = std::thread::current().name().unwrap().to_owned();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", &test, "--nocapture"]);
        apply_fixed_environment(&mut command);
        command.env(MARKER, "1").env("HOME", home.path());
        assert_child_succeeded(&command.output().unwrap());
        return;
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    for (format, key) in [
        ("openpgp", "gpg.program"),
        ("openpgp", "gpg.openpgp.program"),
        ("x509", "gpg.x509.program"),
        ("ssh", "gpg.ssh.program"),
    ] {
        write_executable(&home.join("signer"), signer_script(format));
        let twin = build_twin(&format!("home-{key}"), |path| {
            fixture(path);
            run_git(path, &["config", "gpg.format", format], true);
            run_git(path, &["config", key, "~/signer"], true);
            run_git(path, &["config", "user.signingkey", "fixture-key"], true);
            run_git(path, &["config", "commit.gpgSign", "true"], true);
        });
        let path = twin.gitvane_path.to_str().unwrap();
        create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
        let commit = twin.gitvane.head().unwrap().peel_to_commit().unwrap();
        assert!(commit.raw_header().unwrap().contains("gpgsig "), "{key}");
        if running_git_version() >= HOME_IN_PROGRAM_SINCE {
            run_git(&twin.git_path, &["commit", "--quiet", "-m", MESSAGE], true);
            assert_identical(&twin);
        }
    }
}

fn tag_request(name: &str, target: &str, message: Option<&str>) -> TagCreateRequest {
    TagCreateRequest {
        tag_name: name.to_owned(),
        target_oid: target.to_owned(),
        annotation: message.map(|message| TagAnnotation { message: message.to_owned() }),
        sign: false,
    }
}

// see NGG-4248
#[test]
fn force_sign_annotated_signs_only_annotated_tags() {
    if child() {
        return;
    }
    for (name, message) in [("annotated", Some("annotation\n")), ("light", None)] {
        let twin = build_twin(&format!("tag-force-sign-{name}"), |path| {
            fixture(path);
            use_signer(path);
            run_git(path, &["config", "tag.forceSignAnnotated", "true"], true);
        });
        let target = twin.git.refname_to_id("HEAD").unwrap().to_string();
        let mut arguments = vec!["tag"];
        arguments.extend(message.iter().flat_map(|message| ["-m", *message]));
        arguments.extend([name, target.as_str()]);
        run_twin(
            &twin,
            |path| {
                create_tag(path, &tag_request(name, &target, message), POLICY).unwrap();
            },
            &arguments,
        );
        let reference = twin.gitvane.find_reference(&format!("refs/tags/{name}")).unwrap();
        let signed = reference
            .peel_to_tag()
            .is_ok_and(|tag| tag.message().unwrap().unwrap().contains("PGP SIGNATURE"));
        assert_eq!(signed, message.is_some(), "{name}");
        assert_identical(&twin);
    }
}

// see NGG-4248
#[test]
fn a_commit_ends_the_sequence_only_at_its_last_pick() {
    if child() {
        return;
    }
    for (name, picks, ends) in
        [("last", ["side~1", "side"], true), ("first", ["side", "side~1"], false)]
    {
        let twin = build_twin(&format!("commit-sequence-{name}"), |path| {
            fixture(path);
            commit_all(path, "base files");
            run_git(path, &["switch", "--quiet", "-c", SIDE], true);
            save(path, OTHER, "side\n");
            commit_all(path, "clean pick");
            save(path, FILE, "side\n");
            commit_all(path, "clashing pick");
            run_git(path, &["switch", "--quiet", "main"], true);
            save(path, FILE, "main\n");
            commit_all(path, "main change");
            run_git(path, &["cherry-pick", picks[0], picks[1]], false);
            save(path, FILE, "resolved\n");
            assert!(path.join(".git/sequencer").is_dir());
        });
        run_twin(
            &twin,
            |path| {
                create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
            },
            &["commit", "--quiet", "-m", MESSAGE],
        );
        assert_eq!(twin.gitvane.path().join("sequencer").exists(), !ends, "{name}");
        assert_identical(&twin);
    }
}

// see NGG-4248
#[test]
fn an_amend_keeps_an_author_without_an_email() {
    if child() {
        return;
    }
    let twin = build_twin("amend-empty-email", |path| {
        fixture(path);
        run_git(path, &["commit", "--quiet", "--author", "Nobody <>", "-m", "first"], true);
    });
    run_twin(
        &twin,
        |path| {
            amend_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
        },
        &["commit", "--quiet", "--amend", "-m", MESSAGE],
    );
    let commit = twin.gitvane.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.author().email_bytes(), b"");
    assert_identical(&twin);
}

// see NGG-4248
#[test]
fn a_held_index_lock_refuses_a_commit_before_its_hooks() {
    if child() {
        return;
    }
    for amend in [false, true] {
        let twin = build_twin(&format!("commit-index-lock-{amend}"), |path| {
            fixture(path);
            hook(path, "pre-commit", &format!("#!/bin/sh\necho ran >> .git/{TRACE}\n"));
            fs::write(path.join(".git/index.lock"), "").unwrap();
        });
        let before = twin.gitvane.refname_to_id("HEAD").unwrap();
        let path = twin.gitvane_path.to_str().unwrap();
        let commit = if amend { amend_commit } else { create_commit };
        assert!(commit(path, &request(&twin.gitvane, MESSAGE), POLICY).is_err());
        let mut arguments = vec!["commit", "--quiet", "-m", MESSAGE];
        arguments.extend(amend.then_some("--amend"));
        run_git(&twin.git_path, &arguments, false);
        assert_eq!(twin.gitvane.refname_to_id("HEAD").unwrap(), before);
        assert!(!twin.gitvane.path().join(TRACE).exists(), "no hook runs");
        assert_identical(&twin);
    }
}

// see NGG-4248
#[test]
fn an_amend_is_allowed_during_a_revert() {
    if child() {
        return;
    }
    let twin = build_twin("amend-during-revert", |path| {
        resolved_operation(path, &["revert", "--no-edit", "HEAD~1"], true);
        assert!(path.join(".git/REVERT_HEAD").exists());
    });
    run_twin(
        &twin,
        |path| {
            amend_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
        },
        &["commit", "--quiet", "--amend", "-m", MESSAGE],
    );
    assert!(!twin.gitvane.path().join("REVERT_HEAD").exists());
    assert_identical(&twin);
}

// see NGG-4248
#[test]
fn a_reference_transaction_hook_can_refuse_while_preparing() {
    if child() {
        return;
    }
    let twin = build_twin("refuse-preparing", |path| {
        fixture(path);
        hook(
            path,
            "reference-transaction",
            "#!/bin/sh\necho \"$1\" >> .git/trace\ncat >> .git/trace\ntest \"$1\" != preparing\n",
        );
    });
    let head = twin.gitvane.refname_to_id("HEAD").unwrap();
    let path = twin.gitvane_path.to_str().unwrap();
    let error = create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap_err();
    assert!(matches!(error, Error::ReferenceTransactionHookRejected { .. }), "{error:?}");
    assert_eq!(twin.gitvane.refname_to_id("HEAD").unwrap(), head);
    let ours = fs::read_to_string(twin.gitvane.path().join(TRACE)).unwrap();
    let phases: Vec<_> = ours.lines().filter(|line| !line.contains(' ')).collect();
    assert_eq!(phases, ["preparing", "aborted"]);
    assert_eq!(ours.lines().filter(|line| line.ends_with(" HEAD")).count(), phases.len());
    if running_git_version() >= PREPARING_PHASE_SINCE {
        assert!(!real_git_output(&twin.git_path, &["commit", "-m", MESSAGE]).status.success());
        assert_eq!(ours, fs::read_to_string(twin.git.path().join(TRACE)).unwrap());
        assert_eq!(
            real_git(&twin.git_path, &["rev-parse", "HEAD"]),
            twin.gitvane.refname_to_id("HEAD").unwrap().to_string()
        );
    }
}
