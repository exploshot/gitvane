#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::RebaseAction;
use tempfile::TempDir;

const HOOK_MODE: u32 = 0o755;
const HOOKS_CONFIG: &str = "core.hooksPath";
const HOOKS_DIRECTORY: &str = "hooks-custom";
const RELATIVE_HOOKS_DIRECTORY: &str = ".git/hooks-custom";
const USER_NAME_CONFIG: &str = "user.name";
const USER_EMAIL_CONFIG: &str = "user.email";
const USER_NAME: &str = "Hook fixture";
const USER_EMAIL: &str = "hooks@example.test";
const PRE_REBASE: &str = "pre-rebase";
const POST_REWRITE: &str = "post-rewrite";

struct Fixture {
    directory: TempDir,
    repository: Repository,
    upstream: Oid,
    original: Vec<Oid>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        let base = commit(&repository, "base", "base.txt", "base\n");
        let first = commit(&repository, "first", "first.txt", "first\n");
        let second = commit(&repository, "second", "second.txt", "second\n");
        let source_branch = repository.head().unwrap().name().unwrap().to_owned();
        repository.reference("refs/heads/upstream", base, false, "fixture").unwrap();
        repository.set_head("refs/heads/upstream").unwrap();
        repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
        let upstream = commit(&repository, "upstream", "upstream.txt", "upstream\n");
        repository.set_head(&source_branch).unwrap();
        repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
        let hooks = repository.path().join(HOOKS_DIRECTORY);
        fs::create_dir(&hooks).unwrap();
        repository.config().unwrap().set_str(HOOKS_CONFIG, hooks.to_str().unwrap()).unwrap();
        repository.config().unwrap().set_str(USER_NAME_CONFIG, USER_NAME).unwrap();
        repository.config().unwrap().set_str(USER_EMAIL_CONFIG, USER_EMAIL).unwrap();
        Self { directory, repository, upstream, original: vec![first, second] }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn plan(&self) -> shared_types::RebasePlan {
        git_engine::build_rebase_plan(
            self.path(),
            &self.upstream.to_string(),
            &self.original[1].to_string(),
        )
        .unwrap()
    }

    fn hook(&self, name: &str, script: &str) {
        let path = self.repository.path().join(HOOKS_DIRECTORY).join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(HOOK_MODE)).unwrap();
    }
}

fn commit(repository: &Repository, message: &str, path: &str, contents: &str) -> Oid {
    fs::write(repository.workdir().unwrap().join(path), contents).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
    let signature = Signature::now(USER_NAME, USER_EMAIL).unwrap();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

#[test]
fn pre_rebase_receives_upstream_and_can_refuse_without_mutating_source() {
    let fixture = Fixture::new();
    let observed = fixture.repository.path().join("pre-observed");
    fixture.hook(
        PRE_REBASE,
        &format!("printf '%s\\n' \"$#\" \"$1\" \"$GIT_DIR\" > '{}'\nexit 1", observed.display()),
    );
    let head = fixture.repository.head().unwrap().target().unwrap();
    let result = git_engine::execute_rebase_plan(fixture.path(), fixture.plan());
    assert!(matches!(result, Err(Error::Rebase { .. })));
    assert_eq!(fixture.repository.head().unwrap().target(), Some(head));
    let lines = fs::read_to_string(observed).unwrap();
    let fields: Vec<_> = lines.lines().collect();
    assert_eq!(fields[0], "1");
    assert_eq!(fields[1], fixture.upstream.to_string());
    assert_eq!(Path::new(fields[2]), fixture.repository.path());
}

#[test]
fn post_rewrite_receives_rebase_mapping_and_its_exit_does_not_fail_rebase() {
    let fixture = Fixture::new();
    let observed = fixture.repository.path().join("post-observed");
    fixture.hook(
        POST_REWRITE,
        &format!(
            "printf '%s\\n' \"$1\" > '{}'\ncat >> '{}'\nexit 1",
            observed.display(),
            observed.display()
        ),
    );
    let execution = git_engine::execute_rebase_plan(fixture.path(), fixture.plan()).unwrap();
    assert!(execution.pause.is_none());
    let lines = fs::read_to_string(observed).unwrap();
    let records: Vec<_> = lines.lines().collect();
    assert_eq!(records.len(), fixture.original.len() + 1);
    assert_eq!(records[0], "rebase");
    for (index, old) in fixture.original.iter().enumerate() {
        let pair: Vec<_> = records[index + 1].split(' ').collect();
        assert_eq!(pair.len(), 2);
        assert_eq!(pair[0], old.to_string());
        assert_ne!(pair[1], old.to_string());
        assert!(fixture.repository.find_commit(Oid::from_str(pair[1]).unwrap()).is_ok());
    }
}

#[test]
fn relative_hooks_path_runs_hooks_and_squash_maps_both_commits_to_final_oid() {
    let fixture = Fixture::new();
    fixture.repository.config().unwrap().set_str(HOOKS_CONFIG, RELATIVE_HOOKS_DIRECTORY).unwrap();
    let pre_observed = fixture.repository.path().join("relative-pre");
    let post_observed = fixture.repository.path().join("relative-post");
    fixture.hook(PRE_REBASE, &format!("printf '%s' \"$1\" > '{}'", pre_observed.display()));
    fixture.hook(POST_REWRITE, &format!("cat > '{}'", post_observed.display()));
    let mut plan = fixture.plan();
    plan.steps[1].action = RebaseAction::Squash;
    let execution = git_engine::execute_rebase_plan(fixture.path(), plan).unwrap();
    assert!(execution.pause.is_none());
    assert_eq!(fs::read_to_string(pre_observed).unwrap(), fixture.upstream.to_string());
    let observed = fs::read_to_string(post_observed).unwrap();
    let mappings: Vec<Vec<_>> = observed.lines().map(|line| line.split(' ').collect()).collect();
    assert_eq!(mappings.len(), fixture.original.len());
    assert_eq!(mappings[0][0], fixture.original[0].to_string());
    assert_eq!(mappings[1][0], fixture.original[1].to_string());
    assert_eq!(mappings[0][1], mappings[1][1]);
    assert_eq!(mappings[1][1], execution.sequencer_head_oid);
}
