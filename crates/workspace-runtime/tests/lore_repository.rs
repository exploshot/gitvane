#[path = "../../lore-engine/tests/fixture/mod.rs"]
mod fixture;

use std::sync::Arc;

use fixture::Fixture;
use shared_errors::{Error, ForeignRepositoryKind};
use shared_types::{DiffTarget, GraphPageRequest};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

#[tokio::test]
async fn a_lore_repository_is_read_and_refuses_writes() {
    let mut fixture = Fixture::new();
    let revision = fixture.revision(1, [0; 32], &[("a.txt", b"one\n".as_slice())]);
    fixture.commit(&revision);
    let path = fixture.root().canonicalize().unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let read = |operation| {
        execute_read(
            Arc::clone(&scope),
            &scheduler,
            ReadServices::default(),
            path.clone(),
            operation,
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    };

    let request = GraphPageRequest { seed_filter: None, pinned_sha: None, cursor: None, limit: 10 };
    let ReadResult::GraphPage(page) = read(ReadOperation::GraphPage { request }).await.unwrap()
    else {
        panic!("not a history page");
    };
    assert_eq!(page.nodes.len(), 1);
    assert_eq!(page.nodes[0].summary, "revision 1");

    let target = DiffTarget::EmptyTreeToTree { new_sha: page.nodes[0].sha.clone() };
    let ReadResult::DiffFile(file) =
        read(ReadOperation::DiffFile { target, path: "a.txt".to_owned() }).await.unwrap()
    else {
        panic!("not a file diff");
    };
    assert_eq!(file.hunks.len(), 1);
    assert_eq!(file.hunks[0].lines[0].content, "one\n");

    assert!(matches!(
        scope.admit(&path),
        Err(Error::UnsupportedRepository { kind: ForeignRepositoryKind::Lore, .. })
    ));
}
