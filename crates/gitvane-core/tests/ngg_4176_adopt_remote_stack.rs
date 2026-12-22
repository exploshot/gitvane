use std::path::Path;
use std::sync::Arc;

use gitvane_core::remote_stacks::{adopt_remote_stack, checkout_remote_tip};
use gitvane_core::stack_submission_session::CredentialWarningSink;
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const REMOTE: &str = "origin";
const TRUNK: &str = "main";
const FIRST: &str = "arch/01-plugin-runtime";
const SECOND: &str = "arch/02-scopes";
const ABSENT: &str = "arch/03-deleted";

struct Fixture {
    _remote_directory: tempfile::TempDir,
    work_directory: tempfile::TempDir,
    data_directory: tempfile::TempDir,
}

fn commit_on(repository: &git2::Repository, branch: &str, parent: Option<git2::Oid>) -> git2::Oid {
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    let tree =
        repository.find_tree(repository.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let parents: Vec<git2::Commit> =
        parent.map(|oid| repository.find_commit(oid).unwrap()).into_iter().collect();
    let parents: Vec<&git2::Commit> = parents.iter().collect();
    repository
        .commit(
            Some(&format!("refs/heads/{branch}")),
            &signature,
            &signature,
            branch,
            &tree,
            &parents,
        )
        .unwrap()
}

fn fixture() -> Fixture {
    let remote_directory = tempfile::tempdir().unwrap();
    let bare = git2::Repository::init_bare(remote_directory.path()).unwrap();
    let trunk = commit_on(&bare, TRUNK, None);
    let first = commit_on(&bare, FIRST, Some(trunk));
    commit_on(&bare, SECOND, Some(first));

    let work_directory = tempfile::tempdir().unwrap();
    let work = git2::Repository::init(work_directory.path()).unwrap();
    let mut remote = work.remote(REMOTE, remote_directory.path().to_str().unwrap()).unwrap();
    remote.fetch(&["+refs/heads/main:refs/remotes/origin/main"], None, None).unwrap();
    let fetched = work.refname_to_id("refs/remotes/origin/main").unwrap();
    work.branch(TRUNK, &work.find_commit(fetched).unwrap(), true).unwrap();
    work.set_head("refs/heads/main").unwrap();
    work.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    assert!(work.refname_to_id(&format!("refs/remotes/origin/{FIRST}")).is_err());
    Fixture {
        _remote_directory: remote_directory,
        work_directory,
        data_directory: tempfile::tempdir().unwrap(),
    }
}

async fn adopt(fixture: &Fixture, branches: &[&str]) -> shared_errors::Result<shared_types::Stack> {
    let store = Arc::new(store::open_app_sql_store(fixture.data_directory.path()).unwrap());
    let session = DashboardSession::open(
        store,
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .unwrap();
    let path = fixture.work_directory.path().to_path_buf();
    session.open_repository(path.clone()).await.unwrap();
    let sink: CredentialWarningSink = Arc::new(|_| {});
    adopt_remote_stack(
        &session,
        path,
        REMOTE.to_owned(),
        branches.iter().map(|branch| (*branch).to_owned()).collect(),
        sink,
    )
    .await
}

fn local_branch_exists(path: &Path, branch: &str) -> bool {
    git2::Repository::open(path).unwrap().refname_to_id(&format!("refs/heads/{branch}")).is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_only_branches_are_fetched_before_the_stack_is_adopted() {
    let fixture = fixture();
    let stack = adopt(&fixture, &[FIRST, SECOND]).await.unwrap();
    let names: Vec<&str> = stack.nodes.iter().map(|node| node.branch_name.as_str()).collect();
    assert!(names.contains(&FIRST) && names.contains(&SECOND), "{names:?}");
    assert!(local_branch_exists(fixture.work_directory.path(), FIRST));
    assert!(local_branch_exists(fixture.work_directory.path(), SECOND));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_missing_on_the_remote_fails_typed_and_names_it() {
    let fixture = fixture();
    let error = adopt(&fixture, &[FIRST, ABSENT]).await.unwrap_err();
    match error {
        Error::RemoteBranchUnavailable { branch_name, remote_name } => {
            assert_eq!(branch_name, ABSENT);
            assert_eq!(remote_name, REMOTE);
        }
        other => panic!("{other:?}"),
    }
    assert!(!local_branch_exists(fixture.work_directory.path(), FIRST));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_tracking_ref_for_a_branch_deleted_on_the_remote_fails_typed() {
    let fixture = fixture();
    let work = git2::Repository::open(fixture.work_directory.path()).unwrap();
    let trunk = work.refname_to_id(&format!("refs/remotes/{REMOTE}/{TRUNK}")).unwrap();
    work.reference(&format!("refs/remotes/{REMOTE}/{ABSENT}"), trunk, true, "stale").unwrap();
    let error = adopt(&fixture, &[FIRST, ABSENT]).await.unwrap_err();
    match error {
        Error::RemoteBranchUnavailable { branch_name, remote_name } => {
            assert_eq!(branch_name, ABSENT);
            assert_eq!(remote_name, REMOTE);
        }
        other => panic!("{other:?}"),
    }
    assert!(!local_branch_exists(fixture.work_directory.path(), ABSENT));
}

#[tokio::test(flavor = "multi_thread")]
async fn checking_out_the_tip_of_a_never_fetched_remote_chain_lands_on_the_remote_commit() {
    let fixture = fixture();
    let store = Arc::new(store::open_app_sql_store(fixture.data_directory.path()).unwrap());
    let session = DashboardSession::open(
        store,
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .unwrap();
    let path = fixture.work_directory.path().to_path_buf();
    session.open_repository(path.clone()).await.unwrap();
    let sink: CredentialWarningSink = Arc::new(|_| {});
    checkout_remote_tip(&session, path, REMOTE.to_owned(), SECOND.to_owned(), sink).await.unwrap();
    let remote = git2::Repository::open(fixture._remote_directory.path()).unwrap();
    let expected = remote.refname_to_id(&format!("refs/heads/{SECOND}")).unwrap();
    let work = git2::Repository::open(fixture.work_directory.path()).unwrap();
    assert_eq!(work.head().unwrap().peel_to_commit().unwrap().id(), expected);
    assert_eq!(work.head().unwrap().shorthand().unwrap(), SECOND);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_lease_refuses_adoption_before_any_tracking_ref_is_dropped() {
    let fixture = fixture();
    let work = git2::Repository::open(fixture.work_directory.path()).unwrap();
    let trunk = work.refname_to_id(&format!("refs/remotes/{REMOTE}/{TRUNK}")).unwrap();
    let stale = format!("refs/remotes/{REMOTE}/{ABSENT}");
    work.reference(&stale, trunk, true, "stale").unwrap();
    let store = Arc::new(store::open_app_sql_store(fixture.data_directory.path()).unwrap());
    let session = DashboardSession::open(
        store,
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .unwrap();
    let path = fixture.work_directory.path().to_path_buf();
    session.open_repository(path.clone()).await.unwrap();
    let sink: CredentialWarningSink = Arc::new(|_| {});
    let refused = session
        .with_repository_lease(path.clone(), || {
            adopt_remote_stack(
                &session,
                path.clone(),
                REMOTE.to_owned(),
                vec![ABSENT.to_owned()],
                sink,
            )
        })
        .await;
    assert!(refused.is_err());
    assert_eq!(work.refname_to_id(&stale).unwrap(), trunk);
}
