use git_engine::{
    CredentialRequest, CredentialSource, FetchRequest, GitCredential, GitEnvironmentPolicy,
    branch_push_target, fetch_remote, list_remotes, prepare_pull_request_branch,
};
use git2::{Repository, RepositoryInitOptions, Signature};
use shared_errors::{Error, Result};
use shared_types::{PullRequestBranchRequest, PullRequestHeadSource};

const POLICY: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;
const MAIN_REF: &str = "refs/heads/main";
const PULL_REF: &str = "refs/pull/1/head";
const FETCHED_REF: &str = "refs/gitvane/checkout/1";

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential { host: request.remote().host().to_string(), username: None })
    }
}

fn commit(repository: &Repository, parents: &[git2::Oid], message: &str) -> git2::Oid {
    let signature = Signature::now("Fork fixture", "fork@example.test").unwrap();
    let tree = repository.treebuilder(None).unwrap().write().unwrap();
    let parents: Vec<_> =
        parents.iter().map(|parent| repository.find_commit(*parent).unwrap()).collect();
    repository
        .commit(
            None,
            &signature,
            &signature,
            message,
            &repository.find_tree(tree).unwrap(),
            &parents.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn repository(path: &std::path::Path) -> (Repository, git2::Oid) {
    let mut options = RepositoryInitOptions::new();
    options.initial_head(MAIN_REF).unwrap();
    let repository = Repository::init_opts(path, &options).unwrap();
    let head = commit(&repository, &[], "base");
    repository.reference(MAIN_REF, head, true, "fixture").unwrap();
    (repository, head)
}

fn request(head_oid: git2::Oid, head: PullRequestHeadSource) -> PullRequestBranchRequest {
    PullRequestBranchRequest {
        number: 1,
        branch_name: "main".to_owned(),
        head_oid: head_oid.to_string(),
        head,
    }
}

fn fork(owner: &str, directory: &std::path::Path) -> PullRequestHeadSource {
    PullRequestHeadSource::Fork {
        base_remote: None,
        base_path: "owner/project".to_owned(),
        path: format!("{owner}/project"),
        url: format!("file://{}", directory.join("fork.git").display()),
        branch: "main".to_owned(),
    }
}

fn push_target(path: &str, branch: &str) -> Result<(String, String)> {
    let target = branch_push_target(path, Some(branch), None, POLICY)?;
    Ok((target.remote_name, target.destination_branch))
}

#[test]
fn a_fork_gets_a_limited_remote_that_never_becomes_the_default() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("local");
    let (local, head) = repository(&path);
    local.remote("upstream", "file:///nowhere/base.git").unwrap();
    local.branch("work", &local.find_commit(head).unwrap(), false).unwrap();
    let path = path.to_str().unwrap();

    prepare_pull_request_branch(path, &request(head, fork("Origin", directory.path()))).unwrap();

    let config = local.config().unwrap().snapshot().unwrap();
    assert_eq!(
        config.get_str("remote.fork-origin-project.fetch").unwrap(),
        "+refs/heads/main:refs/remotes/fork-origin-project/main"
    );
    assert_eq!(config.get_str("remote.fork-origin-project.tagopt").unwrap(), "--no-tags");
    assert!(config.get_bool("remote.fork-origin-project.skipfetchall").unwrap());
    let added = list_remotes(path).unwrap();
    assert!(
        added.iter().any(|remote| remote.name == "fork-origin-project" && remote.for_pull_request)
    );
    assert_eq!(push_target(path, "work").unwrap().0, "upstream");
}

#[test]
fn a_persons_branch_is_not_moved_to_the_fork_and_the_push_goes_to_the_fork() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("local");
    let (local, head) = repository(&path);
    local.remote("origin", "file:///nowhere/base.git").unwrap();
    let mut config = local.config().unwrap();
    for (key, value) in [
        ("branch.main.remote", "origin"),
        ("branch.main.merge", MAIN_REF),
        ("remote.pushDefault", "origin"),
    ] {
        config.set_str(key, value).unwrap();
    }
    let path = path.to_str().unwrap();
    let source = fork("ada", directory.path());

    let first = prepare_pull_request_branch(path, &request(head, source.clone())).unwrap();
    let advanced = commit(&local, &[head], "more");
    let again = prepare_pull_request_branch(path, &request(advanced, source)).unwrap();

    assert_eq!(first.branch_name, "1-main");
    assert_eq!(again.branch_name, "1-main");
    assert_eq!(local.refname_to_id("refs/heads/1-main").unwrap(), advanced);
    assert_eq!(
        local.config().unwrap().snapshot().unwrap().get_str("branch.main.remote").unwrap(),
        "origin"
    );
    assert_eq!(
        push_target(path, "1-main").unwrap(),
        ("fork-ada-project".to_owned(), MAIN_REF.to_owned())
    );
}

#[test]
fn a_branch_whose_source_is_unknown_is_not_pushed_to_the_default_remote() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("local");
    let (local, head) = repository(&path);
    local.remote("origin", "file:///nowhere/base.git").unwrap();
    let path = path.to_str().unwrap();
    let request = PullRequestBranchRequest {
        branch_name: "pr/1".to_owned(),
        ..request(head, PullRequestHeadSource::Unknown {})
    };

    prepare_pull_request_branch(path, &request).unwrap();

    assert!(push_target(path, "pr/1").is_err());
}

#[test]
fn a_pull_request_ref_is_fetched_from_an_address_without_a_remote_for_it() {
    let directory = tempfile::tempdir().unwrap();
    let (base, head) = repository(&directory.path().join("base"));
    base.reference(PULL_REF, head, true, "fixture").unwrap();
    let path = directory.path().join("local");
    let (local, _) = repository(&path);
    let request = FetchRequest {
        remote_name: format!("file://{}", base.workdir().unwrap().display()),
        refspecs: vec![format!("+{PULL_REF}:{FETCHED_REF}")],
        prune: false,
        download_tags: false,
    };

    fetch_remote(path.to_str().unwrap(), &request, &NoCredentials, POLICY).unwrap();

    assert_eq!(local.refname_to_id(FETCHED_REF).unwrap(), head);
    assert!(local.remotes().unwrap().is_empty());
}
