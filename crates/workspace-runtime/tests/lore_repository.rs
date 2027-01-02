#[path = "../../engine/lore/tests/fixture/mod.rs"]
pub mod fixture;

use std::sync::Arc;

use engine_lore_wire::LoreServer;
use fixture::Fixture;
use shared_errors::{DiscardRejection, Error, ForeignRepositoryKind, LoreRefusal};
use shared_types::{DiffTarget, GraphPageRequest};
use workspace_runtime::graph_rows::GraphRows;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lore::LoreRepository;
use workspace_runtime::lore_missing::LoreServers;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

#[tokio::test]
async fn a_lore_repository_is_read_and_is_no_git_repository() {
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
            engine_git::GitEnvironmentPolicy::ScrubInherited,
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

    let missing = read(ReadOperation::Status {}).await.unwrap_err();
    assert!(matches!(missing, Error::Lore { refusal: LoreRefusal::HelperNotInstalled, .. }));
    std::fs::write(path.join("a.txt"), "two\n").unwrap();
    let working = ReadOperation::DiffPath {
        target: DiffTarget::WorkdirToIndex,
        path: "a.txt".to_owned(),
        ignore_whitespace: false,
    };
    let ReadResult::DiffPath(files) = read(working).await.unwrap() else {
        panic!("not a working file diff");
    };
    let lines: Vec<&str> =
        files[0].hunks[0].lines.iter().map(|line| line.content.as_str()).collect();
    assert_eq!(lines, ["one\n", "two\n"]);

    assert!(matches!(
        scope.admit(&path),
        Err(Error::UnsupportedRepository { kind: ForeignRepositoryKind::Lore, .. })
    ));
}

#[test]
fn a_merge_keeps_its_lanes_across_history_pages() {
    let mut fixture = Fixture::new();
    let base = fixture.revision(1, [0; 32], &[]);
    let main = fixture.revision(2, base, &[]);
    let side = fixture.revision(3, base, &[]);
    let metadata = fixture.metadata(b"merge");
    let merge = fixture.merged(4, [main, side], [0; 32], metadata);
    fixture.commit(&merge);
    let lore = LoreRepository::at(&fixture.root().canonicalize().unwrap()).unwrap();
    let mut rows = GraphRows::starting_at(0);
    let mut cursor = None;
    let mut rail_ends = Vec::new();

    for _ in 0..2 {
        let request = GraphPageRequest { seed_filter: None, pinned_sha: None, cursor, limit: 2 };
        let operation = ReadOperation::GraphPage { request };
        let ReadResult::GraphPage(page) = lore.read(&operation, &|| Ok(())).unwrap() else {
            panic!("not a history page");
        };
        cursor = page.next_cursor.clone();
        rail_ends.extend(page.opening_rails.iter().flatten().copied());
        rows.append(page, 10).unwrap();
    }

    assert!(cursor.is_none());
    assert!(!rail_ends.is_empty());
    assert!(rail_ends.iter().all(|end| (2..=4).contains(end)), "{rail_ends:?}");
    let shown: Vec<&str> = rows.nodes().iter().map(|node| node.summary.as_str()).collect();
    assert_eq!(shown, ["merge", "revision 3", "revision 2", "revision 1"]);
    assert_eq!(rows.nodes()[0].parents.len(), 2);
    assert_eq!(rows.lane_count(), 2);
    assert_ne!(rows.lane_of(1), rows.lane_of(2));
}

#[tokio::test]
async fn a_write_names_the_missing_helper_and_a_discard_asks_first() {
    let mut fixture = Fixture::new();
    let revision = fixture.revision(1, [0; 32], &[("a.txt", b"one\n".as_slice())]);
    fixture.commit(&revision);
    let path = fixture.root().canonicalize().unwrap();
    let lore = LoreRepository::at(&path).unwrap();
    let private = tempfile::tempdir().unwrap();
    let write = |operation| lore.write(operation, private.path(), &|| false).unwrap_err();

    let missing = write(MutationOperation::StageFile { path: "a.txt".to_owned() });
    assert!(matches!(
        missing,
        Error::Lore { refusal: LoreRefusal::HelperNotInstalled, detail } if detail.contains("gitvane-lore")
    ));
    let discard = |confirm_without_backup| MutationOperation::RestorePaths {
        paths: vec!["a.txt".to_owned()],
        confirm_without_backup,
        confirmed_unsaved_paths: Vec::new(),
    };
    assert!(matches!(
        write(discard(false)),
        Error::Discard { reason: DiscardRejection::SaveRequired { paths, .. } } if paths == ["a.txt"]
    ));
    assert!(matches!(
        write(discard(true)),
        Error::Lore { refusal: LoreRefusal::HelperNotInstalled, .. }
    ));
    assert!(matches!(
        write(MutationOperation::DeleteDiscard { id: "one".to_owned() }),
        Error::UnsupportedRepository { kind: ForeignRepositoryKind::Lore, .. }
    ));
}

#[test]
fn content_that_is_not_here_is_asked_from_the_server_of_the_repository() {
    let mut fixture = Fixture::new();
    let revision = fixture.revision(1, [0; 32], &[("a.txt", b"one\n".as_slice())]);
    fixture.commit(&revision);
    let path = fixture.root().canonicalize().unwrap();
    let lore = LoreRepository::at(&path).unwrap();
    let private = tempfile::tempdir().unwrap();
    let target = DiffTarget::EmptyTreeToTree { new_sha: "ab".repeat(32) };
    let operation = ReadOperation::Diff { target };
    let read = |servers: Option<&LoreServers>| match lore.read_or_load(
        &operation,
        private.path(),
        servers,
        &|| Ok(()),
    ) {
        Err(Error::Lore { refusal, .. }) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let unconfirmed: LoreServers = Arc::new(|_: &LoreRepository| {
        Err(Error::Lore { refusal: LoreRefusal::HostNotConfirmed, detail: "host".to_owned() })
    });
    let confirmed: LoreServers = Arc::new(|_: &LoreRepository| {
        Ok(LoreServer { url: "lore://127.0.0.1:1".to_owned(), confirmed: Vec::new(), token: None })
    });

    assert_eq!(read(None), LoreRefusal::NotOnThisComputer);
    assert_eq!(read(Some(&unconfirmed)), LoreRefusal::HostNotConfirmed);
    assert_eq!(read(Some(&confirmed)), LoreRefusal::HelperNotInstalled);
}

#[test]
fn only_scrolling_asks_the_server_for_older_history() {
    let mut fixture = Fixture::new();
    let revision = fixture.revision(2, [9; 32], &[]);
    fixture.commit(&revision);
    let lore = LoreRepository::at(&fixture.root().canonicalize().unwrap()).unwrap();
    let private = tempfile::tempdir().unwrap();
    let asked: LoreServers = Arc::new(|_: &LoreRepository| {
        Err(Error::Lore { refusal: LoreRefusal::HostNotConfirmed, detail: "host".to_owned() })
    });
    let page = |cursor| {
        let request = GraphPageRequest { seed_filter: None, pinned_sha: None, cursor, limit: 1 };
        let operation = ReadOperation::GraphPage { request };
        lore.read_or_load(&operation, private.path(), Some(&asked), &|| Ok(()))
    };

    let Ok(ReadResult::GraphPage(first)) = page(None) else { panic!("not a history page") };
    let refused = page(first.next_cursor.clone());

    assert!(first.next_cursor.is_some());
    assert!(matches!(refused, Err(Error::Lore { refusal: LoreRefusal::HostNotConfirmed, .. })));
}
