use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use git_engine::{
    CredentialRequest, CredentialSource, DeleteRemoteBranchRequest, GitCredential,
    GitEnvironmentPolicy, RepositoryCredentials, SshTransport, StructuralPolicy,
    SubmissionLeasePushOutcome,
};
use shared_errors::Error;
use shared_types::{
    BundleCreateRequest, CheckoutRequest, DiffTarget, HistorySearchMode, HistorySearchRequest,
    MissingContents, PushRequest, ResetMode, ResetRequest, StackSubmissionAction,
    StackSubmissionLayer, StackSubmissionRemoteTip,
};
use test_support::{git, git_command};

use crate::common::script_fixture;

type Operation = fn(&Path) -> Result<(), Error>;

const FILTERS: [&str; 2] = ["blob:none", "tree:0"];
const UNKNOWN_OID: &str = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
const POLICY: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;
const BASE: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
const MAIN: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\nEIGHT\n";
const FEATURE: &str = "ONE\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
const MERGED: &str = "ONE\ntwo\nthree\nfour\nfive\nsix\nseven\nEIGHT\n";
const ISOLATED: &str = "GITVANE_PARTIAL_CLONE_ISOLATED";
const SSH_TEST: &str =
    "partial_clone_fetch::a_smart_server_sends_the_wanted_blobs_and_no_excluded_ones";

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = Self { root };
        let source = fixture.source();
        std::fs::create_dir_all(source.join("docs/deep")).unwrap();
        git(&source, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.test"),
            ("commit.gpgsign", "false"),
            ("uploadpack.allowFilter", "true"),
            ("uploadpack.allowAnySHA1InWant", "true"),
        ] {
            git(&source, &["config", key, value]);
        }
        fixture.commit("shared.txt", BASE);
        fixture.commit("docs/deep/guide.txt", "guide\n");
        git(&source, &["switch", "-qc", "feature"]);
        fixture.commit("shared.txt", FEATURE);
        fixture.commit("docs/deep/feature.txt", "feature\n");
        git(&source, &["switch", "-q", "main"]);
        fixture.commit("shared.txt", MAIN);
        fixture.commit("docs/deep/guide.txt", "guide for main\n");
        fixture
    }

    fn source(&self) -> PathBuf {
        self.root.path().join("source")
    }

    fn commit(&self, path: &str, content: &str) {
        let source = self.source();
        std::fs::write(source.join(path), content).unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-qm", path]);
    }

    fn clone_with(&self, arguments: &[&str]) -> PathBuf {
        let target = self.root.path().join("clone");
        let url = format!("file://{}", self.source().display());
        let mut command = vec!["clone", "-q"];
        command.extend(arguments);
        command.extend([url.as_str(), target.to_str().unwrap()]);
        git(self.root.path(), &command);
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.test"),
            ("commit.gpgsign", "false"),
        ] {
            git(&target, &["config", key, value]);
        }
        git(&target, &["branch", "-q", "feature", "origin/feature"]);
        target
    }

    fn partial(&self, filter: &str) -> PathBuf {
        let clone = self.clone_with(&[&format!("--filter={filter}")]);
        assert!(!missing(&clone).is_empty(), "{filter} left nothing out");
        clone
    }

    fn disconnect(&self) {
        std::fs::rename(self.source(), self.root.path().join("moved")).unwrap();
    }
}

fn offline(path: &Path, arguments: &[&str]) -> String {
    let output = git_command(path).env("GIT_NO_LAZY_FETCH", "1").args(arguments).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn missing(path: &Path) -> Vec<String> {
    offline(path, &["rev-list", "--objects", "--missing=print", "--all"])
        .lines()
        .filter_map(|line| line.strip_prefix('?').map(str::to_owned))
        .collect()
}

fn packs(path: &Path) -> BTreeMap<String, Vec<String>> {
    let mut packs = BTreeMap::<String, Vec<String>>::new();
    for entry in std::fs::read_dir(path.join(".git/objects/pack")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let (stem, extension) = name.split_once('.').unwrap();
        packs.entry(stem.to_owned()).or_default().push(extension.to_owned());
    }
    packs
}

fn state(path: &Path) -> Vec<String> {
    vec![
        offline(path, &["symbolic-ref", "HEAD"]),
        offline(path, &["for-each-ref"]),
        offline(path, &["status", "--porcelain=v2"]),
        offline(path, &["ls-files", "--stage"]),
        std::fs::read_to_string(path.join("shared.txt")).unwrap(),
        format!("{}", path.join(".git/MERGE_HEAD").exists()),
        format!("{}", path.join(".git/rebase-merge").exists()),
        format!("{:?}", packs(path)),
    ]
}

fn assert_sound(path: &Path) {
    offline(path, &["fsck"]);
    offline(path, &["rev-list", "--missing=error", "HEAD"]);
    let packs = packs(path);
    assert!(!packs.is_empty());
    for (name, extensions) in packs {
        if extensions.iter().any(|extension| extension == "promisor") {
            assert!(extensions.iter().any(|extension| extension == "pack"), "{name}");
            assert!(extensions.iter().any(|extension| extension == "idx"), "{name}");
        }
    }
    let left = std::fs::read_dir(path.join(".git/objects"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    assert!(left.iter().any(|name| name == "pack"));
    assert!(!left.iter().any(|name| name.starts_with("tmp_")), "{left:?}");
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn switch(path: &Path, target: &str) -> Result<(), Error> {
    git_engine::checkout_branch(text(path), &CheckoutRequest { target: target.to_owned() }, POLICY)
        .map(|_| ())
}

fn merge(path: &Path) -> Result<(), Error> {
    git_engine::start_merge(text(path), "feature", true, None, POLICY, StructuralPolicy::Disabled)
        .map(|_| ())
}

fn rebase(path: &Path) -> Result<(), Error> {
    let upstream = offline(path, &["rev-parse", "feature"]);
    let head = offline(path, &["rev-parse", "HEAD"]);
    git_engine::run_native_rebase(
        text(path),
        upstream.trim(),
        head.trim(),
        POLICY,
        StructuralPolicy::Disabled,
    )
    .map(|_| ())
}

fn reset(path: &Path, target: &str) -> Result<(), Error> {
    git_engine::reset_branch(
        text(path),
        &ResetRequest {
            branch_name: "main".to_owned(),
            target_oid: target.to_owned(),
            target_expression: None,
            mode: ResetMode::Hard,
            expected_oid: None,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        POLICY,
    )
    .map(|_| ())
}

fn assert_unsupplied(error: &Error) {
    assert!(
        matches!(
            error,
            Error::PartialCloneObjectMissing { oid, remote, detail }
                if oid.len() == UNKNOWN_OID.len() && remote == "origin" && !detail.is_empty()
        ),
        "{error:?}"
    );
}

#[test]
fn a_switch_fetches_the_missing_objects() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        let before = packs(&clone).len();
        switch(&clone, "feature").unwrap();
        assert!(packs(&clone).len() > before, "{filter}");
        assert_eq!(std::fs::read_to_string(clone.join("shared.txt")).unwrap(), FEATURE);
        assert!(clone.join("docs/deep/feature.txt").is_file());
        assert_eq!(offline(&clone, &["status", "--porcelain"]), "");
        assert_sound(&clone);
    }
}

#[test]
fn a_merge_fetches_the_missing_objects() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        merge(&clone).unwrap();
        assert_eq!(std::fs::read_to_string(clone.join("shared.txt")).unwrap(), MERGED);
        assert_eq!(offline(&clone, &["rev-list", "--parents", "-1", "HEAD"]).split(' ').count(), 3);
        assert_sound(&clone);
    }
}

#[test]
fn a_rebase_fetches_the_missing_objects() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        rebase(&clone).unwrap();
        assert_eq!(std::fs::read_to_string(clone.join("shared.txt")).unwrap(), MERGED);
        offline(&clone, &["merge-base", "--is-ancestor", "feature", "HEAD"]);
        assert_sound(&clone);
    }
}

#[test]
fn a_bundle_of_a_partial_clone_is_complete() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        let file = fixture.root.path().join("all.bundle");
        git_engine::bundle_create(
            text(&clone),
            &BundleCreateRequest { file: text(&file).to_owned(), revisions: Vec::new(), all: true },
            POLICY,
        )
        .unwrap();
        let restored = fixture.root.path().join("restored");
        git(fixture.root.path(), &["clone", "-q", text(&file), text(&restored)]);
        offline(&restored, &["fsck", "--full"]);
        assert!(missing(&restored).is_empty(), "{filter}");
        assert_sound(&clone);
    }
}

#[test]
fn an_unreachable_remote_leaves_everything_unchanged() {
    let operations: [(&str, Operation); 4] = [
        ("switch", |path| switch(path, "feature")),
        ("merge", merge),
        ("rebase", rebase),
        ("reset", |path| {
            let target = offline(path, &["rev-parse", "feature"]);
            reset(path, target.trim())
        }),
    ];
    for filter in FILTERS {
        for (name, operation) in operations {
            let fixture = Fixture::new();
            let clone = fixture.partial(filter);
            fixture.disconnect();
            let before = state(&clone);
            let error = operation(&clone).expect_err(name);
            assert_unsupplied(&error);
            assert_eq!(state(&clone), before, "{name} {filter}");
            assert_sound(&clone);
        }
    }
}

#[test]
fn an_object_the_remote_lacks_is_named_with_the_remote() {
    let fixture = Fixture::new();
    let clone = fixture.partial("blob:none");
    let error = reset(&clone, UNKNOWN_OID).unwrap_err();
    assert_unsupplied(&error);
    assert!(error.to_string().contains(UNKNOWN_OID), "{error}");
}

#[test]
fn a_complete_clone_does_not_ask_the_remote() {
    let fixture = Fixture::new();
    let clone = fixture.clone_with(&[]);
    assert!(missing(&clone).is_empty());
    let error = reset(&clone, UNKNOWN_OID).unwrap_err();
    assert!(!matches!(error, Error::PartialCloneObjectMissing { .. }), "{error:?}");
    fixture.disconnect();
    let before = packs(&clone);
    switch(&clone, "feature").unwrap();
    switch(&clone, "main").unwrap();
    merge(&clone).unwrap();
    assert_eq!(packs(&clone), before);
    assert_eq!(std::fs::read_to_string(clone.join("shared.txt")).unwrap(), MERGED);
}

#[test]
fn a_diff_reads_only_what_is_local() {
    let fixture = Fixture::new();
    let clone = fixture.partial("blob:none");
    let target = DiffTarget::TreeToTree {
        old_sha: offline(&clone, &["rev-parse", "main"]).trim().to_owned(),
        new_sha: offline(&clone, &["rev-parse", "feature"]).trim().to_owned(),
    };
    let before = packs(&clone);
    git_engine::get_diff(text(&clone), &target).unwrap_err();
    assert_eq!(packs(&clone), before);
    switch(&clone, "feature").unwrap();
    fixture.disconnect();
    let files = git_engine::get_diff(text(&clone), &target).unwrap();
    assert_eq!(files.len(), 3);
}

fn fetch_contents(path: &Path, contents: &MissingContents) -> Result<u32, Error> {
    git_engine::fetch_missing_contents(text(path), contents, &UserConfigSsh, &|| false, POLICY)
}

#[test]
fn the_contents_of_a_commit_are_fetched_when_asked() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        let revision = offline(&clone, &["rev-parse", "feature"]).trim().to_owned();
        let parent = offline(&clone, &["rev-parse", "feature^"]).trim().to_owned();
        let target = DiffTarget::TreeToTree { old_sha: parent, new_sha: revision.clone() };
        git_engine::get_diff(text(&clone), &target).unwrap_err();
        let before = packs(&clone).len();
        let contents = MissingContents::Commit { revision };
        assert!(fetch_contents(&clone, &contents).unwrap() > 0, "{filter}");
        if filter == "blob:none" {
            assert_eq!(packs(&clone).len(), before + 1);
        }
        assert_eq!(fetch_contents(&clone, &contents).unwrap(), 0);
        fixture.disconnect();
        assert_eq!(git_engine::get_diff(text(&clone), &target).unwrap().len(), 1);
        assert_sound(&clone);
    }
}

#[test]
fn every_version_of_a_file_is_fetched_for_blame_and_history() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        let contents = MissingContents::History {
            revision: "main".to_owned(),
            path: Some("shared.txt".to_owned()),
        };
        assert!(fetch_contents(&clone, &contents).unwrap() > 0, "{filter}");
        fixture.disconnect();
        let history =
            git_engine::file_history(text(&clone), "shared.txt", Some("main"), &|| Ok(())).unwrap();
        assert_eq!(history.len(), 2, "{filter}");
        let blame =
            git_engine::file_blame(text(&clone), "shared.txt", Some("main"), &|| Ok(())).unwrap();
        assert_eq!(blame.lines.len(), MAIN.lines().count());
        assert_sound(&clone);
    }
}

#[test]
fn contents_that_cannot_be_fetched_are_named() {
    let fixture = Fixture::new();
    let clone = fixture.partial("blob:none");
    fixture.disconnect();
    let contents = MissingContents::Commit { revision: "origin/feature".to_owned() };
    assert_unsupplied(&fetch_contents(&clone, &contents).unwrap_err());
}

#[test]
fn a_treeless_clone_pushes_a_new_branch() {
    let fixture = Fixture::new();
    git(&fixture.source(), &["tag", "-a", "-m", "tree", "tree-tag", "HEAD^{tree}"]);
    let clone = fixture.partial("tree:0");
    let target = fixture.root.path().join("push.git");
    git(fixture.root.path(), &["clone", "-q", "--bare", text(&fixture.source()), text(&target)]);
    git(&clone, &["remote", "set-url", "--push", "origin", text(&target)]);
    git(&clone, &["switch", "-qc", "work"]);
    std::fs::write(clone.join("new.txt"), "new\n").unwrap();
    git(&clone, &["add", "new.txt"]);
    git(&clone, &["commit", "-qm", "new"]);
    let request = PushRequest {
        remote_name: "origin".to_owned(),
        branch_name: "work".to_owned(),
        lfs_allowed: Vec::new(),
    };
    git_engine::push_branch(text(&clone), &request, &UserConfigSsh, POLICY).unwrap();
    assert_eq!(git(&target, &["rev-parse", "work"]), git(&clone, &["rev-parse", "work"]));
}

#[test]
fn a_fork_that_is_behind_gets_what_the_clone_never_had() {
    for filter in FILTERS {
        let fixture = Fixture::new();
        let fork = fixture.root.path().join("fork.git");
        git(fixture.root.path(), &["clone", "-q", "--bare", text(&fixture.source()), text(&fork)]);
        fixture.commit("docs/deep/guide.txt", "second guide\n");
        fixture.commit("docs/deep/guide.txt", "third guide\n");
        let clone = fixture.partial(filter);
        git(&clone, &["remote", "set-url", "--push", "origin", text(&fork)]);
        let held_back = if filter == "tree:0" { "^{tree}" } else { ":docs/deep/guide.txt" };
        let between = git(&fixture.source(), &["rev-parse", &format!("main~1{held_back}")]);
        assert!(missing(&clone).contains(&between), "{filter}");
        let request = PushRequest {
            remote_name: "origin".to_owned(),
            branch_name: "main".to_owned(),
            lfs_allowed: Vec::new(),
        };
        git_engine::push_branch(text(&clone), &request, &UserConfigSsh, POLICY).unwrap();
        assert_eq!(git(&fork, &["rev-parse", "main"]), git(&clone, &["rev-parse", "main"]));
        offline(&fork, &["fsck"]);
    }
}

#[test]
fn a_push_that_lacks_a_file_names_it() {
    let fixture = Fixture::new();
    let fork = fixture.root.path().join("fork.git");
    git(fixture.root.path(), &["clone", "-q", "--bare", text(&fixture.source()), text(&fork)]);
    fixture.commit("docs/deep/guide.txt", "second guide\n");
    fixture.commit("docs/deep/guide.txt", "third guide\n");
    let clone = fixture.partial("blob:none");
    git(&clone, &["remote", "set-url", "--push", "origin", text(&fork)]);
    fixture.disconnect();
    let request = PushRequest {
        remote_name: "origin".to_owned(),
        branch_name: "main".to_owned(),
        lfs_allowed: Vec::new(),
    };
    let error =
        git_engine::push_branch(text(&clone), &request, &UserConfigSsh, POLICY).unwrap_err();
    assert!(
        matches!(&error, Error::PushContentMissing { path, .. } if path == "docs/deep/guide.txt"),
        "{error:?}"
    );
}

#[test]
fn a_treeless_clone_deletes_a_remote_branch() {
    let fixture = Fixture::new();
    let clone = fixture.partial("tree:0");
    let target = fixture.root.path().join("push.git");
    git(fixture.root.path(), &["clone", "-q", "--bare", text(&fixture.source()), text(&target)]);
    git(&clone, &["remote", "set-url", "--push", "origin", text(&target)]);
    let request = DeleteRemoteBranchRequest {
        remote_name: "origin".to_owned(),
        branch_name: "feature".to_owned(),
        expected_remote_oid: None,
    };
    let before = packs(&clone);
    git_engine::delete_remote_branch(text(&clone), &request, &UserConfigSsh, POLICY).unwrap();
    assert_eq!(packs(&clone), before);
    assert!(git(&target, &["for-each-ref", "refs/heads/feature"]).is_empty());
}

#[test]
fn a_treeless_clone_submits_a_stack_layer() {
    let fixture = Fixture::new();
    let clone = fixture.partial("tree:0");
    let target = fixture.root.path().join("push.git");
    git(fixture.root.path(), &["clone", "-q", "--bare", text(&fixture.source()), text(&target)]);
    let ssh = script_fixture::write_executable(
        &fixture.root.path().join("ssh-local"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n*receive-pack*) exec git receive-pack '{}' ;;\n\
             *) exec git upload-pack '{}' ;;\nesac\n",
            target.display(),
            fixture.source().display()
        ),
    );
    git(&clone, &["config", "core.sshCommand", text(&ssh)]);
    git(&clone, &["remote", "set-url", "origin", "git@example.test:repository.git"]);
    git(&clone, &["switch", "-qc", "work"]);
    std::fs::write(clone.join("new.txt"), "new\n").unwrap();
    git(&clone, &["add", "new.txt"]);
    git(&clone, &["commit", "-qm", "new"]);
    let unread = git(&fixture.source(), &["rev-parse", "feature^{tree}"]);
    assert!(missing(&clone).contains(&unread));
    let layer = StackSubmissionLayer {
        branch_name: "work".to_owned(),
        tip_oid: git(&clone, &["rev-parse", "work"]),
        provider_binding: None,
    };
    let outcome = git_engine::lease_push_submission_layer(
        text(&clone),
        "origin",
        &layer,
        &StackSubmissionRemoteTip::Absent,
        &UserConfigSsh,
        &[],
    )
    .unwrap();
    assert_eq!(outcome, SubmissionLeasePushOutcome::Pushed);
    assert_eq!(git(&target, &["rev-parse", "work"]), layer.tip_oid);
}

#[test]
fn a_treeless_clone_scans_a_stack_layer_it_never_read() {
    let fixture = Fixture::new();
    let clone = fixture.partial("tree:0");
    let target = fixture.root.path().join("push.git");
    git(fixture.root.path(), &["init", "-q", "--bare", text(&target)]);
    git(&clone, &["remote", "add", "target", text(&target)]);
    let unread = git(&fixture.source(), &["rev-parse", "feature^{tree}"]);
    assert!(missing(&clone).contains(&unread));
    let action = StackSubmissionAction::LeasePush {
        layer: StackSubmissionLayer {
            branch_name: "feature".to_owned(),
            tip_oid: git(&clone, &["rev-parse", "feature"]),
            provider_binding: None,
        },
        lease_fence: StackSubmissionRemoteTip::Absent,
    };
    let unchecked =
        git_engine::upload_submission_content(text(&clone), "target", &[action], &[]).unwrap();
    assert!(unchecked.is_none());
    assert!(!missing(&clone).contains(&unread));
}

#[test]
fn a_history_search_counts_what_it_could_not_read_and_reads_it_after_a_fetch() {
    let request = HistorySearchRequest {
        mode: HistorySearchMode::Occurrences,
        pattern: "ONE".to_owned(),
        path: None,
    };
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        git(&clone, &["switch", "-q", "feature"]);
        git(&clone, &["switch", "-q", "main"]);
        let before = git_engine::search_history(text(&clone), &request, |_, _| Ok(())).unwrap();
        assert!(before.unread > 0, "{filter}");
        let contents = MissingContents::History { revision: "HEAD".to_owned(), path: None };
        git_engine::fetch_missing_contents(
            text(&clone),
            &contents,
            &UserConfigSsh,
            &|| false,
            POLICY,
        )
        .unwrap();
        let after = git_engine::search_history(text(&clone), &request, |_, _| Ok(())).unwrap();
        assert_eq!(after.unread, 0, "{filter}");
    }
}

struct UserConfigSsh;

impl RepositoryCredentials for UserConfigSsh {
    fn for_repository(&self, _: &Path, _: Arc<AtomicBool>) -> Arc<dyn CredentialSource> {
        Arc::new(Self)
    }
}

impl CredentialSource for UserConfigSsh {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential, Error> {
        panic!("SSH transport called the libgit2 credential callback")
    }

    fn ssh_transport(&self, _: &CredentialRequest) -> Result<SshTransport, Error> {
        Ok(SshTransport::UserConfig)
    }
}

#[test]
fn a_smart_server_sends_the_wanted_blobs_and_no_excluded_ones() {
    if std::env::var_os(ISOLATED).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", SSH_TEST, "--nocapture"])
            .env(ISOLATED, "1")
            .env_remove("GIT_SSH_COMMAND")
            .env_remove("GIT_SSH")
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{report}{}", String::from_utf8_lossy(&output.stderr));
        assert!(report.contains("running 1 test"), "{report}");
        return;
    }
    git_engine::configure_promisor_credentials(Arc::new(UserConfigSsh)).unwrap();
    for filter in FILTERS {
        let fixture = Fixture::new();
        let clone = fixture.partial(filter);
        git(&clone, &["sparse-checkout", "set", "--no-cone", "/shared.txt"]);
        let ssh = script_fixture::write_executable(
            &fixture.root.path().join("ssh-local"),
            &format!("#!/bin/sh\nexec git upload-pack '{}'\n", fixture.source().display()),
        );
        git(&clone, &["config", "core.sshCommand", text(&ssh)]);
        git(&clone, &["remote", "set-url", "origin", "git@example.test:repository.git"]);
        let excluded = git(&fixture.source(), &["rev-parse", "feature:docs/deep/feature.txt"]);
        switch(&clone, "feature").unwrap();
        assert_eq!(std::fs::read_to_string(clone.join("shared.txt")).unwrap(), FEATURE);
        assert!(!clone.join("docs/deep/feature.txt").exists());
        assert!(missing(&clone).contains(&excluded), "{filter}");
        assert_sound(&clone);
    }
}
