use std::{fs, path::Path, process::Command};

use git_engine::{GitEnvironmentPolicy, amend_commit, create_commit};
use git2::{Repository, Signature, Time};
use shared_errors::{CommitCause, Error};
use shared_types::{CommitRequest, Signature as RequestSignature};

use crate::common::git_twin::{
    TwinRepos, apply_fixed_environment, assert_child_succeeded, assert_identical, real_git_output,
    spawn_gitvane_child,
};
use crate::common::git_version::{Version, running_git_version};

pub(crate) fn child() -> bool {
    const MARKER: &str = "GITVANE_COMMIT_TWIN_TEST";
    let thread = std::thread::current();
    let test = thread.name().unwrap();
    if let Ok(selected) = std::env::var(MARKER) {
        assert_eq!(selected, test);
        return false;
    }
    assert_child_succeeded(&spawn_gitvane_child(MARKER, test, test));
    true
}

pub(crate) fn build_twin(name: &str, build: impl Fn(&Path)) -> TwinRepos {
    let mut twin = TwinRepos::init(name);
    build(&twin.gitvane_path);
    build(&twin.git_path);
    twin.gitvane = Repository::open(&twin.gitvane_path).unwrap();
    twin.git = Repository::open(&twin.git_path).unwrap();
    twin
}

pub(crate) fn run_twin(twin: &TwinRepos, ours: impl FnOnce(&str), arguments: &[&str]) {
    ours(twin.gitvane_path.to_str().unwrap());
    let output = git(twin.git_path.to_str().unwrap(), arguments);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

pub(crate) const POLICY: GitEnvironmentPolicy = GitEnvironmentPolicy::HonourCaller;
pub(crate) const FILE: &str = "tracked.txt";
pub(crate) const PREPARING_PHASE_SINCE: Version = (2, 54, 0);
pub(crate) const MESSAGE: &str = "record staged change";
const DATE: i64 = 1_700_000_000;

pub(crate) fn fixture(path: &Path) {
    let repo = Repository::init(path).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "Fixture").unwrap();
    config.set_str("user.email", "fixture@example.test").unwrap();
    config.set_bool("commit.gpgSign", false).unwrap();
    config.set_bool("tag.gpgSign", false).unwrap();
    config.set_i64("gc.auto", 0).unwrap();
    config.set_bool("core.logAllRefUpdates", true).unwrap();
    config.set_str("core.hooksPath", ".git/hooks").unwrap();
    stage(&repo, "base\n");
    let tree = repo.find_tree(repo.index().unwrap().write_tree().unwrap()).unwrap();
    let signature = Signature::new("Fixture", "fixture@example.test", &Time::new(DATE, 0)).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
    stage(&repo, "changed\n");
}

pub(crate) fn stage(repo: &Repository, contents: &str) {
    fs::write(repo.workdir().unwrap().join(FILE), contents).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
}

pub(crate) fn request(repo: &Repository, message: &str) -> CommitRequest {
    let author = repo.author_from_env().unwrap();
    CommitRequest {
        message: message.to_owned(),
        author: RequestSignature {
            name: author.name().unwrap().to_owned(),
            email: author.email().unwrap().to_owned(),
            timestamp: author.when().seconds(),
            offset_minutes: author.when().offset_minutes(),
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    }
}

fn commit_case(name: &str, build: impl Fn(&Path), amend: bool, message: &str) {
    let twin = build_twin(name, build);
    let before = twin.git.refname_to_id("HEAD").ok();
    let mut args = vec!["commit", "--quiet", "-m", message];
    if amend {
        args.push("--amend");
    }
    run_twin(
        &twin,
        |path| {
            let repo = Repository::open(path).unwrap();
            let input = request(&repo, message);
            let written = if amend {
                amend_commit(path, &input, POLICY)
            } else {
                create_commit(path, &input, POLICY)
            };
            written.unwrap();
        },
        &args,
    );
    assert_ne!(before, Some(twin.git.refname_to_id("HEAD").unwrap()));
    assert_identical(&twin);
}

pub(crate) fn hook(path: &Path, name: &str, body: &str) {
    crate::common::script_fixture::write_executable(&path.join(".git/hooks").join(name), body);
}

#[test]
fn plain() {
    if child() {
        return;
    }
    commit_case("commit-plain", fixture, false, MESSAGE);
}

#[test]
fn initial() {
    if child() {
        return;
    }
    commit_case(
        "commit-initial",
        |path| {
            fixture(path);
            Repository::open(path)
                .unwrap()
                .find_reference("refs/heads/main")
                .unwrap()
                .delete()
                .unwrap();
            let repo = Repository::open(path).unwrap();
            repo.reflog_delete("HEAD").unwrap();
        },
        false,
        MESSAGE,
    );
}

#[test]
fn amend() {
    if child() {
        return;
    }
    commit_case("commit-amend", fixture, true, MESSAGE);
}

#[test]
fn amend_after_a_move_outside_the_log() {
    if child() {
        return;
    }
    commit_case(
        "commit-amend-moved",
        |path| {
            fixture(path);
            let repo = Repository::open(path).unwrap();
            let old = repo.head().unwrap().peel_to_commit().unwrap();
            let signature =
                Signature::new("Fixture", "fixture@example.test", &Time::new(DATE, 0)).unwrap();
            let tree = old.tree().unwrap();
            let moved =
                repo.commit(None, &signature, &signature, "moved\n", &tree, &[&old]).unwrap();
            fs::write(path.join(".git/refs/heads/main"), format!("{moved}\n")).unwrap();
        },
        true,
        MESSAGE,
    );
}

#[test]
fn amend_keeps_author_and_extra_headers() {
    if child() {
        return;
    }
    commit_case(
        "commit-amend-headers",
        |path| {
            fixture(path);
            let repo = Repository::open(path).unwrap();
            let old = repo.head().unwrap().peel_to_commit().unwrap();
            let raw = repo.odb().unwrap().read(old.id()).unwrap().data().to_vec();
            let split = raw.windows(2).position(|bytes| bytes == b"\n\n").unwrap();
            let mut bytes = raw[..split].to_vec();
            bytes.extend_from_slice(b"\nfixture-header first\n continuation\n\n");
            bytes.extend_from_slice(&raw[split + 2..]);
            let oid = repo.odb().unwrap().write(git2::ObjectType::Commit, &bytes).unwrap();
            fs::write(path.join(".git/refs/heads/main"), format!("{oid}\n")).unwrap();
            let signature =
                Signature::new("Fixture", "fixture@example.test", &Time::new(DATE, 0)).unwrap();
            for name in ["HEAD", "refs/heads/main"] {
                let mut log = repo.reflog(name).unwrap();
                log.append(oid, &signature, Some("fixture headers")).unwrap();
                log.write().unwrap();
            }
        },
        true,
        MESSAGE,
    );
}

#[test]
fn no_verify_still_runs_prepare() {
    if child() {
        return;
    }
    let twin = build_twin("commit-no-verify", |path| {
        fixture(path);
        hook(path, "pre-commit", "#!/bin/sh\nexit 39\n");
        hook(path, "commit-msg", "#!/bin/sh\nexit 40\n");
        hook(path, "prepare-commit-msg", "#!/bin/sh\nprintf 'prepared\\n' > \"$1\"\n");
    });
    let before = twin.git.refname_to_id("HEAD").unwrap();
    run_twin(
        &twin,
        |path| {
            let repo = Repository::open(path).unwrap();
            let mut input = request(&repo, MESSAGE);
            input.no_verify = true;
            create_commit(path, &input, POLICY).unwrap();
        },
        &["commit", "--quiet", "--no-verify", "-m", MESSAGE],
    );
    assert_ne!(before, twin.git.refname_to_id("HEAD").unwrap());
    assert_identical(&twin);
}

#[test]
fn pre_commit_changes_the_index() {
    if child() {
        return;
    }
    commit_case(
        "commit-pre-index",
        |path| {
            fixture(path);
            hook(
                path,
                "pre-commit",
                "#!/bin/sh\nprintf 'from hook\\n' > tracked.txt\ngit add -- tracked.txt\n",
            );
        },
        false,
        MESSAGE,
    );
}

#[test]
fn commit_msg_rewrites_the_text() {
    if child() {
        return;
    }
    commit_case(
        "commit-msg-rewrite",
        |path| {
            fixture(path);
            hook(
                path,
                "commit-msg",
                "#!/bin/sh\nprintf 'rewritten\\n\\nSigned-off-by: Fixture <fixture@example.test>\\n' > \"$1\"\n",
            );
        },
        false,
        MESSAGE,
    );
}

#[test]
fn each_hook_refusing() {
    if child() {
        return;
    }
    for name in ["pre-commit", "prepare-commit-msg", "commit-msg"] {
        let twin = build_twin(&format!("commit-refuse-{name}"), |path| {
            fixture(path);
            hook(path, name, "#!/bin/sh\nprintf 'refused\\n' >&2\nexit 37\n");
        });
        let before = twin.git.refname_to_id("HEAD").unwrap();
        let repo = Repository::open(twin.gitvane_path.to_str().unwrap()).unwrap();
        let error =
            create_commit(twin.gitvane_path.to_str().unwrap(), &request(&repo, MESSAGE), POLICY)
                .unwrap_err();
        assert!(matches!(error, Error::Commit { cause: CommitCause::HookRejected, .. }));
        assert!(error.to_string().contains(&format!("{name} hook exited with status 37:")));
        let output = git(twin.git_path.to_str().unwrap(), &["commit", "--quiet", "-m", MESSAGE]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("refused"));
        assert_eq!(before, twin.git.refname_to_id("HEAD").unwrap());
        assert_eq!(before, twin.gitvane.refname_to_id("HEAD").unwrap());
        assert_identical(&twin);
    }
}

#[test]
fn post_commit_refusal_keeps_the_commit() {
    if child() {
        return;
    }
    commit_case(
        "commit-post-refusal",
        |path| {
            fixture(path);
            hook(path, "post-commit", "#!/bin/sh\nexit 37\n");
        },
        false,
        MESSAGE,
    );
}

#[test]
fn clean_up_modes() {
    if child() {
        return;
    }
    for mode in ["default", "strip", "whitespace", "verbatim", "scissors"] {
        commit_case(
            &format!("commit-cleanup-{mode}"),
            |path| {
                fixture(path);
                Repository::open(path)
                    .unwrap()
                    .config()
                    .unwrap()
                    .set_str("commit.cleanup", mode)
                    .unwrap();
            },
            false,
            "\n  subject  \n\n\n# comment\n\nbody \t\n# ------------------------ >8 ------------------------\nafter\n",
        );
    }
}

#[test]
fn comment_char_auto() {
    if child() {
        return;
    }
    commit_case(
        "commit-comment-auto",
        |path| {
            fixture(path);
            let repo = Repository::open(path).unwrap();
            repo.config().unwrap().set_str("commit.cleanup", "strip").unwrap();
            repo.config().unwrap().set_str("core.commentChar", "auto").unwrap();
        },
        false,
        "# retained\n; retained too\n\nbody\n",
    );
}

#[test]
fn latin1_encoding_header() {
    if child() {
        return;
    }
    commit_case(
        "commit-latin1",
        |path| {
            fixture(path);
            Repository::open(path)
                .unwrap()
                .config()
                .unwrap()
                .set_str("i18n.commitEncoding", "ISO-8859-1")
                .unwrap();
            hook(path, "commit-msg", "#!/bin/sh\nprintf 'caf\\351\\n' > \"$1\"\n");
        },
        false,
        MESSAGE,
    );
}

#[test]
fn identity_with_crud() {
    if child() {
        return;
    }
    commit_case(
        "commit-identity-crud",
        |path| {
            fixture(path);
            Repository::open(path)
                .unwrap()
                .config()
                .unwrap()
                .set_str("committer.name", ",. Fixture ;:")
                .unwrap();
            Repository::open(path)
                .unwrap()
                .config()
                .unwrap()
                .set_str("committer.email", ";fixture@example.test,")
                .unwrap();
        },
        false,
        MESSAGE,
    );
}

pub(crate) fn signer_script(format: &str) -> &'static str {
    if format == "ssh" {
        "#!/bin/sh\nfor argument do payload=$argument; done\nprintf '%s\\n' '-----BEGIN SSH SIGNATURE-----' 'fixture' '-----END SSH SIGNATURE-----' > \"$payload.sig\"\n"
    } else {
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '-----BEGIN PGP SIGNATURE-----' 'fixture' '-----END PGP SIGNATURE-----'\nprintf '[GNUPG:] SIG_CREATED D 1 10 00 1700000000 fixture\\n' >&2\n"
    }
}

#[test]
fn signed_openpgp_x509_ssh() {
    if child() {
        return;
    }
    for format in ["openpgp", "x509", "ssh"] {
        commit_case(
            &format!("commit-sign-{format}"),
            |path| {
                fixture(path);
                let signer = path.join("recording-signer");
                crate::common::script_fixture::write_executable(&signer, signer_script(format));
                let repo = Repository::open(path).unwrap();
                let mut config = repo.config().unwrap();
                config.set_str("gpg.format", format).unwrap();
                config.set_str(&format!("gpg.{format}.program"), "./recording-signer").unwrap();
                config.set_str("user.signingkey", "fixture-key").unwrap();
                config.set_bool("commit.gpgSign", true).unwrap();
            },
            false,
            MESSAGE,
        );
    }
}

#[test]
fn sha256_repository() {
    if child() {
        return;
    }
    commit_case(
        "commit-sha256",
        |path| {
            fs::remove_dir_all(path.join(".git")).unwrap();
            let mut options = git2::RepositoryInitOptions::new();
            options.object_format(git2::ObjectFormat::Sha256);
            Repository::init_opts(path, &options).unwrap();
            fixture(path);
        },
        false,
        MESSAGE,
    );
}

#[test]
fn reference_transaction_input() {
    if child() {
        return;
    }
    commit_case(
        "commit-reference-hook",
        |path| {
            fixture(path);
            hook(
                path,
                "reference-transaction",
                if running_git_version() >= PREPARING_PHASE_SINCE {
                    "#!/bin/sh\nprintf '%s\\n' \"$1\" >> reference-record\ncat >> reference-record\n"
                } else {
                    "#!/bin/sh\ninput=$(grep ' refs/heads/') || exit 0\n[ \"$1\" = preparing ] || printf '%s\\n%s\\n' \"$1\" \"$input\" >> reference-record\n"
                },
            );
        },
        false,
        MESSAGE,
    );
}

#[test]
fn intent_to_add_is_left_out() {
    if child() {
        return;
    }
    commit_case(
        "commit-intent-to-add",
        |path| {
            fixture(path);
            fs::write(path.join("intent.txt"), "intent\n").unwrap();
            assert!(
                git(path.to_str().unwrap(), &["add", "--intent-to-add", "--", "intent.txt"])
                    .status
                    .success()
            );
        },
        false,
        MESSAGE,
    );
}

#[test]
fn detached_head() {
    if child() {
        return;
    }
    commit_case(
        "commit-detached",
        |path| {
            fixture(path);
            let repo = Repository::open(path).unwrap();
            repo.set_head_detached(repo.refname_to_id("HEAD").unwrap()).unwrap();
        },
        false,
        MESSAGE,
    );
}

#[test]
fn commit_during_paused_rebase_keeps_the_session() {
    if child() {
        return;
    }
    commit_case(
        "commit-paused-rebase",
        |path| {
            fixture(path);
            let directory = path.join(".git/rebase-merge");
            fs::create_dir(&directory).unwrap();
            fs::write(directory.join("git-rebase-todo"), "break\n").unwrap();
            fs::write(directory.join("head-name"), "refs/heads/main\n").unwrap();
            fs::write(directory.join("message"), "paused\n").unwrap();
        },
        false,
        MESSAGE,
    );
}

#[test]
fn changed_head_is_never_overwritten() {
    if child() {
        return;
    }
    let twin = build_twin("commit-head-race", |path| {
        fixture(path);
        let repo = Repository::open(path).unwrap();
        let old = repo.head().unwrap().peel_to_commit().unwrap();
        let signature = Signature::new("Racer", "racer@example.test", &Time::new(DATE, 0)).unwrap();
        let other = repo
            .commit(None, &signature, &signature, "raced", &old.tree().unwrap(), &[&old])
            .unwrap();
        repo.reference("refs/heads/raced", other, false, "fixture race").unwrap();
        hook(path, "commit-msg", &format!("#!/bin/sh\ngit update-ref refs/heads/main {other}\n"));
    });
    let repo = Repository::open(twin.gitvane_path.to_str().unwrap()).unwrap();
    let raced = repo.refname_to_id("refs/heads/raced").unwrap();
    let result =
        create_commit(twin.gitvane_path.to_str().unwrap(), &request(&repo, MESSAGE), POLICY);
    assert!(matches!(result, Err(Error::RefOldValueMismatch { .. })));
    assert_eq!(repo.refname_to_id("HEAD").unwrap(), raced);
    let output = git(twin.git_path.to_str().unwrap(), &["commit", "--quiet", "-m", MESSAGE]);
    assert!(!output.status.success());
    assert_eq!(twin.git.refname_to_id("HEAD").unwrap(), raced);
}

fn git(path: &str, arguments: &[&str]) -> std::process::Output {
    real_git_output(Path::new(path), arguments)
}

#[test]
fn amend_post_rewrite_receives_old_and_new() {
    if child() {
        return;
    }
    commit_case(
        "commit-post-rewrite",
        |path| {
            fixture(path);
            hook(
                path,
                "post-rewrite",
                "#!/bin/sh\nprintf '%s\\n' \"$1\" > rewrite-record\ncat >> rewrite-record\n",
            );
        },
        true,
        MESSAGE,
    );
}

#[test]
fn amend_copies_configured_notes() {
    if child() {
        return;
    }
    commit_case(
        "commit-amend-notes",
        |path| {
            fixture(path);
            let repo = Repository::open(path).unwrap();
            let signature =
                Signature::new("Fixture", "fixture@example.test", &Time::new(DATE, 0)).unwrap();
            repo.note(
                &signature,
                &signature,
                Some("refs/notes/commits"),
                repo.refname_to_id("HEAD").unwrap(),
                "preserved note\n",
                false,
            )
            .unwrap();
            let notes = repo.refname_to_id("refs/notes/commits").unwrap();
            let mut reflog = repo.reflog("refs/notes/commits").unwrap();
            reflog.remove(0, false).unwrap();
            reflog.append(notes, &signature, None).unwrap();
            reflog.write().unwrap();
            repo.config().unwrap().set_str("notes.rewriteRef", "refs/notes/*").unwrap();
        },
        true,
        MESSAGE,
    );
}

#[test]
fn tags_light_annotated_and_signed() {
    if child() {
        return;
    }
    for (name, message, sign) in [
        ("light", None, false),
        ("annotated", Some("annotation\n\nbody\n"), false),
        ("signed", Some("signed annotation\n"), true),
    ] {
        let twin = build_twin(&format!("tag-{name}"), |path| {
            fixture(path);
            let signer = path.join("recording-signer");
            crate::common::script_fixture::write_executable(&signer, signer_script("openpgp"));
            let repo = Repository::open(path).unwrap();
            repo.config().unwrap().set_str("gpg.program", "./recording-signer").unwrap();
            repo.config().unwrap().set_str("user.signingkey", "fixture-key").unwrap();
        });
        let target = twin.git.refname_to_id("HEAD").unwrap().to_string();
        let mut arguments = vec!["tag"];
        if sign {
            arguments.push("-s");
        }
        if let Some(message) = message {
            arguments.extend(["-m", message]);
        }
        arguments.extend(["--", name, &target]);
        run_twin(
            &twin,
            |path| {
                let request = shared_types::TagCreateRequest {
                    tag_name: name.to_owned(),
                    target_oid: target.clone(),
                    annotation: message
                        .map(|message| shared_types::TagAnnotation { message: message.to_owned() }),
                    sign,
                };
                git_engine::create_tag(path, &request, POLICY).unwrap();
            },
            &arguments,
        );
        assert!(twin.git.find_reference(&format!("refs/tags/{name}")).is_ok());
        assert_identical(&twin);
    }
}

#[test]
fn tag_exists_is_not_overwritten() {
    if child() {
        return;
    }
    let twin = build_twin("tag-exists", |path| {
        fixture(path);
        let repo = Repository::open(path).unwrap();
        repo.reference(
            "refs/tags/existing",
            repo.refname_to_id("HEAD").unwrap(),
            false,
            "fixture tag",
        )
        .unwrap();
    });
    let before = twin.gitvane.refname_to_id("refs/tags/existing").unwrap();
    let target = twin.gitvane.refname_to_id("HEAD").unwrap().to_string();
    let request = shared_types::TagCreateRequest {
        tag_name: "existing".to_owned(),
        target_oid: target.clone(),
        annotation: None,
        sign: false,
    };
    assert!(matches!(
        git_engine::create_tag(twin.gitvane_path.to_str().unwrap(), &request, POLICY),
        Err(Error::TagExists { .. })
    ));
    let output = git(twin.git_path.to_str().unwrap(), &["tag", "--", "existing", &target]);
    assert!(!output.status.success());
    assert_eq!(before, twin.gitvane.refname_to_id("refs/tags/existing").unwrap());
    assert_identical(&twin);
}

#[test]
fn tag_reference_hook_refuses() {
    if child() {
        return;
    }
    let twin = build_twin("tag-hook-refuses", |path| {
        fixture(path);
        hook(path, "reference-transaction", "#!/bin/sh\ntest \"$1\" != prepared\n");
    });
    let target = twin.gitvane.refname_to_id("HEAD").unwrap().to_string();
    let request = shared_types::TagCreateRequest {
        tag_name: "refused".to_owned(),
        target_oid: target.clone(),
        annotation: None,
        sign: false,
    };
    assert!(matches!(
        git_engine::create_tag(twin.gitvane_path.to_str().unwrap(), &request, POLICY),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    assert!(
        !git(twin.git_path.to_str().unwrap(), &["tag", "--", "refused", &target]).status.success()
    );
    assert_eq!(
        twin.gitvane.find_reference("refs/tags/refused").err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
    assert_identical(&twin);
}

fn remote_fixture(path: &Path) {
    fixture(path);
    let repo = Repository::open(path).unwrap();
    repo.remote("origin", "https://example.test/team/repo.git").unwrap();
    let oid = repo.refname_to_id("HEAD").unwrap();
    repo.reference("refs/remotes/origin/main", oid, false, "fixture remote").unwrap();
    repo.reference_symbolic(
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        false,
        "fixture remote head",
    )
    .unwrap();
    repo.config().unwrap().set_str("branch.main.remote", "origin").unwrap();
    repo.config().unwrap().set_str("branch.main.merge", "refs/heads/main").unwrap();
}

#[test]
fn remote_remove() {
    if child() {
        return;
    }
    let twin = build_twin("remote-remove", remote_fixture);
    run_twin(
        &twin,
        |path| assert_eq!(git_engine::remove_remote(path, "origin", POLICY).unwrap().exit_code, 0),
        &["remote", "remove", "--", "origin"],
    );
    assert!(twin.git.find_remote("origin").is_err());
    assert_identical(&twin);
}

#[test]
fn remote_rename_moves_reflogs() {
    if child() {
        return;
    }
    let twin = build_twin("remote-rename", remote_fixture);
    run_twin(
        &twin,
        |path| {
            assert_eq!(
                git_engine::rename_remote(path, "origin", "upstream", POLICY).unwrap().exit_code,
                0
            )
        },
        &["remote", "rename", "--", "origin", "upstream"],
    );
    assert!(twin.git.find_remote("upstream").is_ok());
    assert!(twin.git.reference_has_log("refs/remotes/upstream/main").unwrap());
    assert_identical(&twin);
}

#[test]
fn rename_with_push_remote_and_default() {
    if child() {
        return;
    }
    let twin = build_twin("remote-push-config", |path| {
        remote_fixture(path);
        let repo = Repository::open(path).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("branch.main.pushRemote", "origin").unwrap();
        config.set_str("remote.pushDefault", "origin").unwrap();
        config.set_str("branch.another.remote", "origin").unwrap();
    });
    run_twin(
        &twin,
        |path| {
            assert_eq!(
                git_engine::rename_remote(path, "origin", "upstream", POLICY).unwrap().exit_code,
                0
            )
        },
        &["remote", "rename", "--", "origin", "upstream"],
    );
    assert!(twin.git.find_remote("upstream").is_ok());
    assert_identical(&twin);
}

#[test]
fn missing_name_exit_2_and_duplicate_exit_3() {
    if child() {
        return;
    }
    let twin = build_twin("remote-missing", |path| {
        remote_fixture(path);
        Repository::open(path)
            .unwrap()
            .remote("other", "https://other.example.test/repo.git")
            .unwrap();
    });
    for (old, new) in [("absent", None), ("absent", Some("renamed")), ("origin", Some("other"))] {
        let outcome = match new {
            Some(new) => {
                git_engine::rename_remote(twin.gitvane_path.to_str().unwrap(), old, new, POLICY)
            }
            None => git_engine::remove_remote(twin.gitvane_path.to_str().unwrap(), old, POLICY),
        }
        .unwrap();
        let arguments = match new {
            Some(new) => vec!["remote", "rename", "--", old, new],
            None => vec!["remote", "remove", "--", old],
        };
        let stock = git(twin.git_path.to_str().unwrap(), &arguments);
        assert!(!stock.status.success());
        assert_eq!(i32::from(outcome.exit_code), stock.status.code().unwrap());
        assert_eq!(outcome.stdout.as_bytes(), stock.stdout);
        assert_eq!(outcome.stderr.as_bytes(), stock.stderr);
    }
    assert_identical(&twin);
}

#[test]
fn remote_reference_hook_refusal_keeps_configuration() {
    if child() {
        return;
    }
    let twin = build_twin("remote-hook-refusal", |path| {
        remote_fixture(path);
        hook(path, "reference-transaction", "#!/bin/sh\ntest \"$1\" != prepared\n");
    });
    let before = fs::read(twin.gitvane.commondir().join("config")).unwrap();
    assert!(matches!(
        git_engine::rename_remote(
            twin.gitvane_path.to_str().unwrap(),
            "origin",
            "upstream",
            POLICY
        ),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    assert_eq!(before, fs::read(twin.gitvane.commondir().join("config")).unwrap());
    assert!(twin.gitvane.find_reference("refs/remotes/origin/main").is_ok());
    assert!(twin.gitvane.find_reference("refs/remotes/upstream/main").is_err());
    assert!(!twin.gitvane.commondir().join("config.lock").exists());
}

#[test]
fn urls_instead_of() {
    if child() {
        return;
    }
    use git_engine::RemoteIntent;
    for (name, push, explicit) in
        [("fetch", false, false), ("push", true, false), ("explicit-push", true, true)]
    {
        let twin = build_twin(&format!("remote-url-{name}"), |path| {
            remote_fixture(path);
            let repo = Repository::open(path).unwrap();
            let mut config = repo.config().unwrap();
            config.set_str("remote.origin.url", "alias:team/repo.git").unwrap();
            config.set_str("url.https://short.example.test/.insteadOf", "alias:").unwrap();
            config.set_str("url.https://long.example.test/.insteadOf", "alias:team/").unwrap();
            config.set_str("url.https://push.example.test/.pushInsteadOf", "alias:").unwrap();
            if explicit {
                config.set_str("remote.origin.pushurl", "alias:team/explicit.git").unwrap();
            }
        });
        let mut arguments = vec!["remote", "get-url", "--all"];
        if push {
            arguments.push("--push");
        }
        arguments.extend(["--", "origin"]);
        let stock = git(twin.git_path.to_str().unwrap(), &arguments);
        assert!(stock.status.success());
        let urls = String::from_utf8(stock.stdout).unwrap();
        assert!(!urls.is_empty());
        let lines: Vec<_> = urls.lines().collect();
        assert_eq!(lines.len(), 1);
        let identity = git_engine::configured_remote_credential_identity(
            twin.gitvane_path.to_str().unwrap(),
            "origin",
            if push { RemoteIntent::Push } else { RemoteIntent::Fetch },
            POLICY,
        )
        .unwrap();
        assert_eq!(identity, git_engine::remote_credential_identity(lines[0]).unwrap());
        if !push {
            let endpoint = git_engine::lfs_endpoint_source(
                twin.gitvane_path.to_str().unwrap(),
                "origin",
                POLICY,
                None,
            )
            .unwrap();
            assert_eq!(endpoint.url(), format!("{}/info/lfs", lines[0]));
        }
    }
}

#[test]
fn blob_config_ignores_includes_and_replace_refs() {
    if child() {
        return;
    }
    let twin = build_twin("remote-blob-no-includes", |path| {
        remote_fixture(path);
        let repo = Repository::open(path).unwrap();
        let hostile = path.join("hostile.cfg");
        fs::write(&hostile, "[lfs]\nurl = https://hostile.example.test/stolen\n").unwrap();
        let contents = format!(
            "[lfs]\nurl = https://example.test/safe\n[include]\npath = {}\n",
            hostile.display()
        );
        fs::write(path.join(".lfsconfig"), contents).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(".lfsconfig")).unwrap();
        index.write().unwrap();
        let blob = index.get_path(Path::new(".lfsconfig"), 0).unwrap().id;
        let replacement =
            repo.blob(b"[lfs]\nurl = https://hostile.example.test/replaced\n").unwrap();
        repo.reference(&format!("refs/replace/{blob}"), replacement, false, "fixture replace")
            .unwrap();
        let old = repo.head().unwrap().peel_to_commit().unwrap();
        let signature =
            Signature::new("Fixture", "fixture@example.test", &Time::new(DATE, 0)).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        repo.commit(Some("HEAD"), &signature, &signature, "lfs config", &tree, &[&old]).unwrap();
    });
    let tree = twin.git.head().unwrap().peel_to_tree().unwrap();
    let blob = tree.get_path(Path::new(".lfsconfig")).unwrap().id().to_string();
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&twin.git_path)
        .args(["config", "--blob", &blob, "--no-includes", "--get", "lfs.url"])
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    apply_fixed_environment(&mut command);
    let output = command.output().unwrap();
    assert!(output.status.success());
    assert!(!output.stdout.is_empty());
    let endpoint = git_engine::lfs_endpoint_source(
        twin.gitvane_path.to_str().unwrap(),
        "origin",
        POLICY,
        Some("example.test"),
    )
    .unwrap();
    assert_eq!(endpoint.url(), String::from_utf8(output.stdout).unwrap().trim_end());
}

#[test]
fn linked_worktree() {
    if child() {
        return;
    }
    let twin = build_twin("commit-linked-worktree", |path| {
        fixture(path);
        assert!(
            git(path.to_str().unwrap(), &["worktree", "add", "--detach", "--", "linked", "HEAD"])
                .status
                .success()
        );
        let repo = Repository::open(path.join("linked")).unwrap();
        stage(&repo, "linked change\n");
    });
    let before =
        Repository::open(twin.git_path.join("linked")).unwrap().refname_to_id("HEAD").unwrap();
    run_twin(
        &twin,
        |path| {
            let path = Path::new(path).join("linked");
            let repo = Repository::open(&path).unwrap();
            create_commit(path.to_str().unwrap(), &request(&repo, MESSAGE), POLICY).unwrap();
        },
        &["-C", "linked", "commit", "--quiet", "-m", MESSAGE],
    );
    let after =
        Repository::open(twin.git_path.join("linked")).unwrap().refname_to_id("HEAD").unwrap();
    assert_ne!(before, after);
    assert_identical(&twin);
}

#[test]
fn hook_switching_to_another_branch_at_the_same_commit_is_refused() {
    if child() {
        return;
    }
    let twin = build_twin("commit-symbolic-head-race", |path| {
        fixture(path);
        let repo = Repository::open(path).unwrap();
        repo.reference(
            "refs/heads/other",
            repo.refname_to_id("HEAD").unwrap(),
            false,
            "fixture other",
        )
        .unwrap();
        hook(path, "commit-msg", "#!/bin/sh\ngit symbolic-ref HEAD refs/heads/other\n");
    });
    let repo = Repository::open(twin.gitvane_path.to_str().unwrap()).unwrap();
    let before = repo.refname_to_id("HEAD").unwrap();
    assert!(matches!(
        create_commit(twin.gitvane_path.to_str().unwrap(), &request(&repo, MESSAGE), POLICY),
        Err(Error::Commit { .. })
    ));
    assert_eq!(repo.refname_to_id("refs/heads/main").unwrap(), before);
    assert_eq!(repo.refname_to_id("refs/heads/other").unwrap(), before);
    assert_eq!(
        repo.find_reference("HEAD").unwrap().symbolic_target().unwrap(),
        Some("refs/heads/other")
    );
}

const TRACE: &str = "trace";
const CONFIG_HOOKS_SINCE: (u32, u32) = (2, 54);
const FILE_HOOK: &str = "#!/bin/sh\necho file >> .git/trace\n";

fn git_runs_config_hooks(path: &Path) -> bool {
    let output = git(path.to_str().unwrap(), &["version"]);
    let text = String::from_utf8(output.stdout).unwrap();
    let mut numbers = text
        .trim_start_matches("git version ")
        .split('.')
        .map(|part| part.split_whitespace().next().unwrap().parse::<u32>());
    let version = (numbers.next().unwrap().unwrap(), numbers.next().unwrap().unwrap());
    version >= CONFIG_HOOKS_SINCE
}

fn append_config(path: &Path, text: &str) {
    let config = path.join(".git/config");
    let mut bytes = fs::read(&config).unwrap();
    bytes.extend_from_slice(text.as_bytes());
    fs::write(config, bytes).unwrap();
}

struct ConfigHookCase {
    name: &'static str,
    config: &'static str,
    file: bool,
    commits: bool,
    trace: &'static str,
}

const CONFIG_HOOK_CASES: [ConfigHookCase; 11] = [
    ConfigHookCase {
        name: "event-order-and-file-last",
        config: "[hook \"b\"]\nevent = pre-commit\ncommand = \"echo b >> .git/trace; :\"\n\
                 [hook \"a\"]\nevent = pre-commit\ncommand = \"echo a >> .git/trace; :\"\n",
        file: true,
        commits: true,
        trace: "b\na\nfile\n",
    },
    ConfigHookCase {
        name: "repeated-event-moves-last",
        config: "[hook \"a\"]\nevent = pre-commit\ncommand = \"echo a >> .git/trace; :\"\n\
                 [hook \"b\"]\nevent = pre-commit\ncommand = \"echo b >> .git/trace; :\"\n\
                 [hook \"a\"]\nevent = pre-commit\n",
        file: false,
        commits: true,
        trace: "b\na\n",
    },
    ConfigHookCase {
        name: "empty-event-resets",
        config: "[hook \"a\"]\nevent = pre-commit\nevent =\nevent = commit-msg\n\
                 command = \"echo a >> .git/trace; :\"\n",
        file: true,
        commits: true,
        trace: "file\na\n",
    },
    ConfigHookCase {
        name: "disabled",
        config: "[hook \"a\"]\nevent = pre-commit\ncommand = \"exit 1; :\"\nenabled = false\n",
        file: true,
        commits: true,
        trace: "file\n",
    },
    ConfigHookCase {
        name: "invalid-enabled-keeps-the-last-valid-value",
        config: "[hook \"a\"]\nevent = pre-commit\ncommand = \"exit 1; :\"\nenabled = false\n\
                 enabled = perhaps\n",
        file: true,
        commits: true,
        trace: "file\n",
    },
    ConfigHookCase {
        name: "last-command-wins",
        config: "[hook \"a\"]\nevent = pre-commit\ncommand = \"exit 1; :\"\n\
                 command = \"echo last >> .git/trace; :\"\n",
        file: false,
        commits: true,
        trace: "last\n",
    },
    ConfigHookCase {
        name: "name-is-not-an-event",
        config: "[hook \"pre-commit\"]\ncommand = \"exit 1; :\"\n",
        file: true,
        commits: true,
        trace: "file\n",
    },
    ConfigHookCase {
        name: "every-hook-runs-after-a-refusal",
        config: "[hook \"a\"]\nevent = pre-commit\ncommand = \"echo a >> .git/trace; exit 3\"\n\
                 [hook \"b\"]\nevent = pre-commit\ncommand = \"echo b >> .git/trace; :\"\n",
        file: true,
        commits: false,
        trace: "a\nb\nfile\n",
    },
    ConfigHookCase {
        name: "event-without-a-command",
        config: "[hook \"a\"]\nevent = my-own\n",
        file: true,
        commits: false,
        trace: "",
    },
    ConfigHookCase {
        name: "message-file-argument",
        config: "[hook \"a\"]\nevent = commit-msg\n\
                 command = \"sh -c 'cat \\\"$1\\\" >> .git/trace' message\"\n",
        file: false,
        commits: true,
        trace: "record staged change\n",
    },
    ConfigHookCase {
        name: "one-hook-for-two-events",
        config: "[hook \"a.b\"]\nevent = pre-commit\nevent = post-commit\n\
                 command = \"echo twice >> .git/trace; :\"\n",
        file: false,
        commits: true,
        trace: "twice\ntwice\n",
    },
];

// see NGG-4248
#[test]
fn hooks_from_the_configuration_run_like_git() {
    if child() {
        return;
    }
    let mut failures = Vec::new();
    for case in &CONFIG_HOOK_CASES {
        let twin = build_twin(&format!("commit-config-hook-{}", case.name), |path| {
            fixture(path);
            append_config(path, case.config);
            if case.file {
                hook(path, "pre-commit", FILE_HOOK);
            }
        });
        let path = twin.gitvane_path.to_str().unwrap();
        let committed = create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).is_ok();
        let trace = |repo: &Repository| match fs::read_to_string(repo.path().join(TRACE)) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("{error}"),
        };
        let ours = (committed, trace(&twin.gitvane));
        if ours != (case.commits, case.trace.to_owned()) {
            failures.push(format!("{}: GitVane {ours:?}", case.name));
        }
        if git_runs_config_hooks(&twin.git_path) {
            let output =
                git(twin.git_path.to_str().unwrap(), &["commit", "--quiet", "-m", MESSAGE]);
            let theirs = (output.status.success(), trace(&twin.git));
            if ours != theirs {
                failures.push(format!("{}: GitVane {ours:?}, git {theirs:?}", case.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// see NGG-4248
#[test]
fn a_configured_reference_transaction_hook_can_refuse_a_commit() {
    if child() {
        return;
    }
    let twin = build_twin("commit-config-reference-transaction", |path| {
        fixture(path);
        append_config(
            path,
            "[hook \"guard\"]\nevent = reference-transaction\n\
             command = \"sh -c 'cat >> .git/trace; test \\\"$1\\\" != prepared' guard\"\n",
        );
    });
    let before = twin.gitvane.refname_to_id("HEAD").unwrap();
    let path = twin.gitvane_path.to_str().unwrap();
    let error = create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap_err();
    assert!(matches!(error, Error::ReferenceTransactionHookRejected { .. }), "{error:?}");
    assert_eq!(twin.gitvane.refname_to_id("HEAD").unwrap(), before);
    let trace = fs::read_to_string(twin.gitvane.path().join(TRACE)).unwrap();
    assert!(trace.contains("refs/heads/main"), "{trace}");
}

pub(crate) const OTHER: &str = "other.txt";
const PICKED_AUTHOR: &str = "Picked Person <picked@example.test>";
const PICKED_DATE: &str = "2020-02-03T04:05:06+0230";

pub(crate) fn run_git(path: &Path, arguments: &[&str], succeeds: bool) {
    let output = git(path.to_str().unwrap(), arguments);
    assert_eq!(output.status.success(), succeeds, "{arguments:?}: {output:?}");
}

pub(crate) fn resolved_operation(path: &Path, start: &[&str], conflicts: bool) {
    fixture(path);
    let commit = |contents: &str, arguments: &[&str]| {
        fs::write(path.join(OTHER), contents).unwrap();
        run_git(path, &["add", OTHER], true);
        run_git(path, &[&["commit", "--quiet", "-m", contents][..], arguments].concat(), true);
    };
    commit("first\n", &[]);
    run_git(path, &["switch", "--quiet", "-c", "side"], true);
    commit("picked\n", &["--author", PICKED_AUTHOR, "--date", PICKED_DATE]);
    run_git(path, &["switch", "--quiet", "main"], true);
    if conflicts {
        commit("second\n", &[]);
        commit("third\n", &[]);
    }
    run_git(path, start, !conflicts);
    if conflicts {
        fs::write(path.join(OTHER), "resolved\n").unwrap();
        run_git(path, &["add", OTHER], true);
    }
}

// see NGG-4248
#[test]
fn an_amend_during_an_operation_keeps_the_operation() {
    if child() {
        return;
    }
    let cases: [(&str, &[&str], bool, &str, bool); 3] = [
        (
            "merge",
            &["merge", "--quiet", "--no-ff", "--no-commit", "side"],
            false,
            "MERGE_HEAD",
            true,
        ),
        ("cherry-pick", &["cherry-pick", "side"], true, "CHERRY_PICK_HEAD", true),
        ("rebase", &["rebase", "--quiet", "side"], true, "rebase-merge", false),
    ];
    for (name, start, conflicts, state, git_refuses) in cases {
        let twin = build_twin(&format!("commit-amend-during-{name}"), |path| {
            resolved_operation(path, start, conflicts);
        });
        assert_identical(&twin);
        let path = twin.gitvane_path.to_str().unwrap();
        let error = amend_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap_err();
        assert!(
            error.to_string().contains(&format!("in the middle of a {name}")),
            "{name}: {error}"
        );
        assert!(twin.gitvane.path().join(state).exists(), "{name}: {state} must stay");
        if git_refuses {
            run_git(&twin.git_path, &["commit", "--amend", "--quiet", "-m", MESSAGE], false);
        }
        assert_identical(&twin);
    }
}

// see NGG-4248
#[test]
fn a_commit_during_a_pick_or_revert_has_the_author_git_gives_it() {
    if child() {
        return;
    }
    let cases: [(&str, &[&str], &str); 2] = [
        ("cherry-pick", &["cherry-pick", "side"], "Picked Person"),
        ("revert", &["revert", "--no-edit", "HEAD~1"], crate::common::git_twin::AUTHOR_NAME),
    ];
    for (name, start, author) in cases {
        let twin = build_twin(&format!("commit-during-{name}"), |path| {
            resolved_operation(path, start, true);
        });
        run_twin(
            &twin,
            |path| {
                create_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).unwrap();
            },
            &["commit", "--quiet", "-m", MESSAGE],
        );
        let commit = twin.gitvane.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(commit.author().name().unwrap(), author, "{name}");
        assert_identical(&twin);
    }
}

// see NGG-4248
#[test]
fn an_amend_that_would_empty_the_commit_is_refused() {
    if child() {
        return;
    }
    let twin = build_twin("commit-amend-empty", |path| {
        fixture(path);
        run_git(path, &["commit", "--quiet", "-m", "changed"], true);
        stage(&Repository::open(path).unwrap(), "base\n");
    });
    let before = twin.gitvane.refname_to_id("HEAD").unwrap();
    let path = twin.gitvane_path.to_str().unwrap();
    assert!(amend_commit(path, &request(&twin.gitvane, MESSAGE), POLICY).is_err());
    run_git(&twin.git_path, &["commit", "--amend", "--quiet", "-m", MESSAGE], false);
    assert_eq!(twin.gitvane.refname_to_id("HEAD").unwrap(), before);
    assert_identical(&twin);
}
