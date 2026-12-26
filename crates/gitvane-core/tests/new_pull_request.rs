use std::path::Path;
use std::sync::Arc;

use gitvane_core::cli_provider::LinkedAccount;
use gitvane_core::guarded_pull_request::{PreparedPullRequest, PullRequestProposal};
use gitvane_core::new_pull_request::{
    may_have_been_created, pull_request_template, pull_request_template_choices,
};
use gitvane_core::repository_provider_links::{
    published_snapshot, snapshot_remote_branch_review_at,
};
use providers::contract::auth::ApiToken;
use shared_errors::{DispatchPhase, Error};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};

fn commit(repository: &git2::Repository, files: &[(&str, &str)]) -> String {
    let root = repository.workdir().expect("workdir").to_path_buf();
    let mut index = repository.index().expect("index");
    for (path, text) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        std::fs::write(&file, text).expect("write");
        index.add_path(Path::new(path)).expect("add");
    }
    let tree = repository.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let author = git2::Signature::now("author", "author@example.com").expect("signature");
    repository
        .commit(Some("HEAD"), &author, &author, "templates", &tree, &[])
        .expect("commit")
        .to_string()
}

#[test]
fn the_template_is_the_one_of_the_provider_read_from_the_commit_as_plain_text() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let base = commit(
        &repository,
        &[
            (".github/pull_request_template.md", "github\u{202e} text\n"),
            (".gitlab/merge_request_templates/Default.md", "gitlab text\n"),
        ],
    );
    std::fs::write(directory.path().join(".github/pull_request_template.md"), "edited")
        .expect("edit");
    let path = directory.path().to_str().expect("utf8");

    let template = |kind| pull_request_template(path, &base, kind).expect("template");

    assert_eq!(template(ProviderKind::GitHub).as_deref(), Some("github text\n"));
    assert_eq!(template(ProviderKind::GitLab).as_deref(), Some("gitlab text\n"));
    assert_eq!(template(ProviderKind::Forgejo).as_deref(), Some("github text\n"));
}

#[test]
fn every_template_of_the_template_folder_is_a_choice() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let base = commit(
        &repository,
        &[
            (".github/PULL_REQUEST_TEMPLATE/bug.md", "bug\u{202e} text\n"),
            (".github/PULL_REQUEST_TEMPLATE/feature.md", "feature text\n"),
            (".github/PULL_REQUEST_TEMPLATE/notes.txt", "not a template\n"),
        ],
    );
    let path = directory.path().to_str().expect("utf8");

    let choices = pull_request_template_choices(path, &base, ProviderKind::GitHub).expect("list");

    let found: Vec<_> =
        choices.iter().map(|choice| (choice.name.as_str(), choice.body.as_str())).collect();
    assert_eq!(found, [("bug", "bug text\n"), ("feature", "feature text\n")]);
}

#[test]
fn only_an_unanswered_request_may_have_created_a_pull_request() {
    let answered = |status_code| Error::ProviderResponse {
        provider: "github".to_owned(),
        status_code,
        detail: String::new(),
    };
    let sent = |error: Error| error.with_dispatch_phase(DispatchPhase::PostSend);

    assert!(may_have_been_created(&sent(answered(502))));
    assert!(!may_have_been_created(&sent(answered(422))));
    assert!(!may_have_been_created(&Error::ProviderAccountNotConnected));
}

#[test]
fn a_branch_that_was_never_pushed_is_said_to_need_a_push() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    commit(&repository, &[("file", "text")]);
    repository.remote("origin", "https://github.com/owner/name.git").expect("remote");
    let missing = "refs/remotes/origin/feature";

    let outcome = snapshot_remote_branch_review_at(repository.path(), missing.to_owned());
    let refused = published_snapshot(outcome.expect("outcome"), missing).expect_err("refused");

    assert!(
        matches!(&refused, shared_errors::Error::BranchNotPushed { remote, branch } if remote == "origin" && branch == "feature"),
        "{refused}"
    );
}

fn linked_account() -> LinkedAccount {
    let web_origin = "https://github.com:443".to_owned();
    LinkedAccount {
        profile: ProviderProfile {
            account: ProviderAccount {
                connection_id: "github|https://api.github.com:443|1".to_owned(),
                kind: ProviderKind::GitHub,
                deployment: ProviderDeployment::Cloud,
                account_id: "1".to_owned(),
                login: "author".to_owned(),
                api_origin: "https://api.github.com:443".to_owned(),
                web_origin: web_origin.clone(),
                server_version: None,
            },
            token_kind: ProviderTokenKind::PersonalAccess,
            proxy: None,
            trusted_root_pem: None,
            oauth: None,
        },
        account: ProviderAccountRecord {
            id: RecordId::generate().expect("record id"),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").expect("host"),
            origin: web_origin,
            remote_account_id: "1".to_owned(),
            credential_reference: CredentialReference::parse("keychain:credential-1")
                .expect("reference"),
            login: None,
        },
        full_path: "group/project".to_owned(),
        linked_remote_id: None,
    }
}

#[tokio::test]
async fn a_shallow_clone_that_lacks_commits_of_the_branch_still_gets_a_description() {
    let (root, checkout) = test_support::shallow_merge_clone();
    let url = "https://github.com/group/project.git";
    test_support::git(&checkout, &["remote", "set-url", "origin", url]);
    let data = root.path().join("data");
    std::fs::create_dir(&data).expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(&data).expect("SQL store"));
    let proposal = PullRequestProposal {
        head_branch: "feature".to_owned(),
        head_oid: test_support::git(&checkout, &["rev-parse", "origin/feature"]),
        base_branch: Some("main".to_owned()),
        stack_parent: None,
        remote_name: None,
        title: "Feature".to_owned(),
        body: String::new(),
        draft: false,
    };
    let git_directory = std::fs::canonicalize(checkout.join(".git")).expect("git directory");
    let token = ApiToken::new("fixture-token").expect("token");
    let mut prepared = PreparedPullRequest::prepare(
        &sql,
        linked_account(),
        Some(token),
        git_directory,
        None,
        proposal,
    )
    .await
    .expect("prepared");

    prepared.describe_from_repository(&checkout, None).await.expect("description");

    assert!(prepared.creation().body.is_empty(), "{}", prepared.creation().body);
}
