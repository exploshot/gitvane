use git_engine::{
    CredentialRequest, CredentialSource, FetchRequest, GitCredential, GitEnvironmentPolicy,
    fetch_remote, publish_push_target, track_fork_branch,
};
use git2::{Repository, RepositoryInitOptions, Signature};
use shared_errors::{Error, Result};
use shared_types::ForkTrackingRequest;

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

fn repository(path: &std::path::Path) -> (Repository, git2::Oid) {
    let mut options = RepositoryInitOptions::new();
    options.initial_head(MAIN_REF);
    let repository = Repository::init_opts(path, &options).unwrap();
    let signature = Signature::now("Fork fixture", "fork@example.test").unwrap();
    let tree = repository.treebuilder(None).unwrap().write().unwrap();
    let head = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "base",
            &repository.find_tree(tree).unwrap(),
            &[],
        )
        .unwrap();
    (repository, head)
}

#[test]
fn a_push_after_tracking_a_fork_goes_to_the_fork_and_not_to_the_base_remote() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("local");
    let (local, head) = repository(&path);
    let fork_url = format!("file://{}", directory.path().join("fork.git").display());
    local.remote("origin", "file:///nowhere/base.git").unwrap();
    local.config().unwrap().set_str("remote.pushDefault", "origin").unwrap();
    let path = path.to_str().unwrap();

    let remote = track_fork_branch(
        path,
        &ForkTrackingRequest {
            branch_name: "main".to_owned(),
            base_remote: None,
            base_path: "owner/project".to_owned(),
            fork_path: "ada/project".to_owned(),
            fork_url: fork_url.clone(),
            head_branch: "main".to_owned(),
            head_oid: head.to_string(),
        },
    )
    .unwrap();

    assert_eq!(remote, "ada");
    assert_eq!(local.find_remote("ada").unwrap().url().unwrap(), fork_url);
    let target = publish_push_target(path, None, POLICY).unwrap();
    assert_eq!(target.remote_name, "ada");
    assert_eq!(target.destination_branch, MAIN_REF);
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
