use std::sync::Arc;

use gitvane_core::remote_stacks::adopt_remote_stack;
use gitvane_core::stack_submission_session::CredentialWarningSink;
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const REMOTE: &str = "origin";
const TRUNK: &str = "main";
const BEHIND: &str = "arch/01-behind";
const AHEAD: &str = "arch/02-ahead";
const DIVERGED: &str = "arch/03-diverged";

fn commit_on(
    repository: &git2::Repository,
    reference: &str,
    message: &str,
    parent: Option<git2::Oid>,
) -> git2::Oid {
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    let tree =
        repository.find_tree(repository.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let parents: Vec<git2::Commit> =
        parent.map(|oid| repository.find_commit(oid).unwrap()).into_iter().collect();
    let parents: Vec<&git2::Commit> = parents.iter().collect();
    repository.commit(Some(reference), &signature, &signature, message, &tree, &parents).unwrap()
}

struct Fixture {
    _remote_directory: tempfile::TempDir,
    work_directory: tempfile::TempDir,
    data_directory: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let remote_directory = tempfile::tempdir().unwrap();
    let bare = git2::Repository::init_bare(remote_directory.path()).unwrap();
    let trunk = commit_on(&bare, "refs/heads/main", "trunk", None);
    let behind_old = commit_on(&bare, &format!("refs/heads/{BEHIND}"), "behind-old", Some(trunk));
    let ahead = commit_on(&bare, &format!("refs/heads/{AHEAD}"), "ahead", Some(behind_old));
    commit_on(&bare, &format!("refs/heads/{DIVERGED}"), "diverged-remote", Some(ahead));

    let work_directory = tempfile::tempdir().unwrap();
    let work = git2::Repository::init(work_directory.path()).unwrap();
    let mut remote = work.remote(REMOTE, remote_directory.path().to_str().unwrap()).unwrap();
    remote.fetch(&["+refs/heads/*:refs/remotes/origin/*"], None, None).unwrap();
    for (branch, oid) in [(TRUNK, trunk), (BEHIND, trunk), (AHEAD, ahead)] {
        work.reference(&format!("refs/heads/{branch}"), oid, true, "fixture").unwrap();
    }
    let local_ahead = commit_on(&work, &format!("refs/heads/{AHEAD}"), "unpushed", Some(ahead));
    assert_ne!(local_ahead, ahead);
    work.reference(&format!("refs/heads/{DIVERGED}"), trunk, true, "fixture").unwrap();
    commit_on(&work, &format!("refs/heads/{DIVERGED}"), "diverged-local", Some(trunk));
    work.set_head("refs/heads/main").unwrap();
    work.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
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

#[tokio::test(flavor = "multi_thread")]
async fn adoption_reconciles_behind_and_ahead_branches_and_refuses_diverged_ones() {
    let fixture = fixture();
    let work = git2::Repository::open(fixture.work_directory.path()).unwrap();
    let remote_behind = work.refname_to_id(&format!("refs/remotes/origin/{BEHIND}")).unwrap();
    let local_ahead = work.refname_to_id(&format!("refs/heads/{AHEAD}")).unwrap();

    let stack = adopt(&fixture, &[BEHIND, AHEAD]).await.unwrap();
    let names: Vec<&str> = stack.nodes.iter().map(|node| node.branch_name.as_str()).collect();
    assert!(names.contains(&BEHIND) && names.contains(&AHEAD), "{names:?}");
    assert_eq!(work.refname_to_id(&format!("refs/heads/{BEHIND}")).unwrap(), remote_behind);
    assert_eq!(work.refname_to_id(&format!("refs/heads/{AHEAD}")).unwrap(), local_ahead);

    match adopt(&fixture, &[DIVERGED]).await.unwrap_err() {
        Error::RemoteBranchDiverged { branch_name, ahead, behind } => {
            assert_eq!(branch_name, DIVERGED);
            assert_eq!((ahead, behind), (1, 3));
        }
        other => panic!("{other:?}"),
    }
}
