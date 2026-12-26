use loro::{ExportMode, LoroDoc, VersionVector};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{DiffSide, MAX_TEAM_DOCUMENT_BYTES, ReviewAnchor};
use team_docs::{
    DeviceKey, KeyVault, MAX_COMMENT_BODY_BYTES, MAX_COMMENTS_PER_THREAD, MAX_PROGRAMME_RECORDS,
    MAX_PROGRAMME_TEXT_BYTES, MAX_PROVIDER_THREAD_BYTES, MAX_REVIEW_THREADS, MultiplanDocument,
    ProviderThread, ReadMarksDocument, ReplicaDocument, ReviewThreadDocument, SignedUpdate,
    ThreadAnchor, ThreadComment, ThreadDocument, ThreadOrigin, ThreadRecord,
};

const LOCAL_PEER: u64 = 1;
const REMOTE_PEER: u64 = 9;
const SEPARATOR: char = '\u{1f}';
const POSITION_ONE: &str = "00000000000000000001";
const OVERSIZE_CHUNK_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHUNKS: usize = 8;
const OVERSIZE_THREAD_BODY_BYTES: usize = 65_537;
const SEALED_DOCUMENT: &str = "read-marks-verification";

#[derive(Default)]
struct MemoryVault(std::cell::RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

fn join(parts: &[&str]) -> String {
    parts.join(&SEPARATOR.to_string())
}

fn remote_of(snapshot: &[u8]) -> Result<LoroDoc> {
    let remote = LoroDoc::new();
    remote.set_peer_id(REMOTE_PEER).map_err(|_| Error::Validation { reason: "peer".to_owned() })?;
    remote.import(snapshot).map_err(|_| Error::Validation { reason: "import".to_owned() })?;
    Ok(remote)
}

fn update_of(remote: &LoroDoc) -> Result<Vec<u8>> {
    remote.commit();
    remote
        .export(ExportMode::all_updates())
        .map_err(|_| Error::Validation { reason: "export".to_owned() })
}

fn delta_since(remote: &LoroDoc, known: &VersionVector) -> Result<Vec<u8>> {
    remote.commit();
    remote
        .export(ExportMode::updates(known))
        .map_err(|_| Error::Validation { reason: "export".to_owned() })
}

fn anchor_text() -> Result<String> {
    ThreadAnchor::kept(ReviewAnchor {
        file_path: "src/a.rs".to_owned(),
        side: DiffSide::New,
        line_start: 1,
        line_end: 1,
        base_oid: "b".to_owned(),
        head_oid: "h".to_owned(),
        context_hash: String::new(),
        target_hash: String::new(),
    })
    .encode()
}

fn refused_with(result: Result<()>, expected: TeamDocumentRejection) {
    match result {
        Err(Error::TeamDocument { reason }) => assert_eq!(reason, expected),
        other => panic!("expected {expected:?}, got {other:?}"),
    }
}

fn insert(remote: &LoroDoc, container: &str, key: &str) -> Result<()> {
    remote
        .get_map(container)
        .insert(key, true)
        .map_err(|_| Error::Validation { reason: "insert".to_owned() })?;
    Ok(())
}

fn comment_update(local: &ReviewThreadDocument, body: &str, comments: usize) -> Result<Vec<u8>> {
    let remote = remote_of(&local.snapshot()?)?;
    for index in 0..comments {
        insert(&remote, "comments", &join(&["t1", &format!("c{index}"), "ann", body]))?;
    }
    update_of(&remote)
}

#[test]
fn undeclared_root_container_is_refused_and_document_unchanged() -> Result<()> {
    let local = ReadMarksDocument::new(LOCAL_PEER)?;
    let before = local.snapshot()?;
    let remote = remote_of(&before)?;
    insert(&remote, "rogue", "k")?;
    refused_with(local.merge(&update_of(&remote)?), TeamDocumentRejection::UndeclaredContainer);
    assert_eq!(local.snapshot()?, before);
    Ok(())
}

#[test]
fn non_boolean_value_is_refused_and_document_unchanged() -> Result<()> {
    let local = ReadMarksDocument::new(LOCAL_PEER)?;
    let before = local.snapshot()?;
    let remote = remote_of(&before)?;
    remote
        .get_map("marks")
        .insert(&join(&["r", "p", POSITION_ONE]), "not-a-flag")
        .map_err(|_| Error::Validation { reason: "insert".to_owned() })?;
    refused_with(local.merge(&update_of(&remote)?), TeamDocumentRejection::MalformedRecord);
    assert_eq!(local.snapshot()?, before);
    Ok(())
}

#[test]
fn valid_remote_update_still_merges() -> Result<()> {
    let local = ReadMarksDocument::new(LOCAL_PEER)?;
    let remote = remote_of(&local.snapshot()?)?;
    insert(&remote, "marks", &join(&["r", "p", POSITION_ONE]))?;
    local.merge(&update_of(&remote)?)?;
    assert_eq!(local.read_position("r", "p")?, Some(1));
    Ok(())
}

#[test]
fn remote_thread_count_past_the_limit_is_refused() -> Result<()> {
    let local = ReviewThreadDocument::new(LOCAL_PEER)?;
    let before = local.snapshot()?;
    let anchor = anchor_text()?;
    let build = |count: usize| -> Result<Vec<u8>> {
        let remote = remote_of(&before)?;
        for index in 0..count {
            insert(&remote, "threads", &join(&[&format!("t{index:03}"), &anchor]))?;
        }
        update_of(&remote)
    };
    refused_with(local.merge(&build(MAX_REVIEW_THREADS + 1)?), TeamDocumentRejection::ThreadLimit);
    assert_eq!(local.snapshot()?, before);
    local.merge(&build(MAX_REVIEW_THREADS)?)?;
    assert_eq!(local.threads()?.len(), MAX_REVIEW_THREADS);
    Ok(())
}

#[test]
fn remote_comment_count_past_the_limit_is_refused() -> Result<()> {
    let local = ReviewThreadDocument::new(LOCAL_PEER)?;
    local.open_thread("t1", &ThreadAnchor::parse(&anchor_text()?)?)?;
    let before = local.snapshot()?;
    refused_with(
        local.merge(&comment_update(&local, "x", MAX_COMMENTS_PER_THREAD + 1)?),
        TeamDocumentRejection::CommentLimit,
    );
    assert_eq!(local.snapshot()?, before);
    local.merge(&comment_update(&local, "x", MAX_COMMENTS_PER_THREAD)?)?;
    let threads = local.threads()?;
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].comments.len(), MAX_COMMENTS_PER_THREAD);
    Ok(())
}

#[test]
fn remote_comment_body_one_byte_over_is_refused_and_exact_is_accepted() -> Result<()> {
    let local = ReviewThreadDocument::new(LOCAL_PEER)?;
    local.open_thread("t1", &ThreadAnchor::parse(&anchor_text()?)?)?;
    let before = local.snapshot()?;
    let over = "b".repeat(MAX_COMMENT_BODY_BYTES + 1);
    refused_with(
        local.merge(&comment_update(&local, &over, 1)?),
        TeamDocumentRejection::BodyTooLarge,
    );
    assert_eq!(local.snapshot()?, before);
    let exact = "b".repeat(MAX_COMMENT_BODY_BYTES);
    local.merge(&comment_update(&local, &exact, 1)?)?;
    let threads = local.threads()?;
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].comments.len(), 1);
    assert_eq!(threads[0].comments[0].body, exact);
    Ok(())
}

fn noise(length: usize, seed: u64) -> String {
    let mut state = seed;
    (0..length)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            char::from(b'!' + ((state >> 33) % 94) as u8)
        })
        .collect()
}

#[test]
fn update_that_takes_the_snapshot_over_the_cap_is_refused() -> Result<()> {
    let local = ReadMarksDocument::new(LOCAL_PEER)?;
    let mut accepted = 0usize;
    let mut refusal = None;
    for chunk in 0..MAX_CHUNKS {
        let before = local.snapshot()?;
        let remote = remote_of(&before)?;
        let known = remote.oplog_vv();
        let reader = noise(OVERSIZE_CHUNK_BYTES, chunk as u64 + 1);
        insert(&remote, "marks", &join(&[&reader, "p", POSITION_ONE]))?;
        let update = delta_since(&remote, &known)?;
        assert!(update.len() <= MAX_TEAM_DOCUMENT_BYTES);
        match local.merge(&update) {
            Ok(()) => accepted += 1,
            Err(error) => {
                assert_eq!(local.snapshot()?, before);
                refusal = Some(error);
                break;
            }
        }
    }
    assert!(accepted >= 1);
    refused_with(
        Err(refusal.ok_or_else(|| Error::Validation { reason: "never refused".to_owned() })?),
        TeamDocumentRejection::TooLarge,
    );
    assert!(local.snapshot()?.len() <= MAX_TEAM_DOCUMENT_BYTES);
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;
    SignedUpdate::seal(&key, SEALED_DOCUMENT, &local.snapshot()?)?;
    Ok(())
}

#[test]
fn oversize_thread_value_is_refused_and_document_unchanged() -> Result<()> {
    let local = ThreadDocument::new(LOCAL_PEER)?;
    let before = local.snapshot()?;
    let record = ThreadRecord {
        origin: None,
        path: Some("src/a.rs".to_owned()),
        line: Some(1),
        resolved: false,
        comments: vec![ThreadComment {
            external_id: None,
            author: "ann".to_owned(),
            body: "b".repeat(OVERSIZE_THREAD_BODY_BYTES),
        }],
    };
    let encoded = serde_json::to_string(&record)
        .map_err(|_| Error::Validation { reason: "encode".to_owned() })?;
    let remote = remote_of(&before)?;
    remote
        .get_map("local_threads")
        .insert("t1", encoded)
        .map_err(|_| Error::Validation { reason: "insert".to_owned() })?;
    refused_with(local.merge(&update_of(&remote)?), TeamDocumentRejection::ThreadTooLarge);
    assert_eq!(local.snapshot()?, before);
    Ok(())
}

#[test]
fn oversize_provider_thread_is_refused_and_document_unchanged() -> Result<()> {
    let local = ThreadDocument::new(LOCAL_PEER)?;
    let before = local.snapshot()?;
    let record = ThreadRecord {
        origin: Some(ThreadOrigin { provider: "github".to_owned(), thread_id: "t1".to_owned() }),
        path: Some("src/a.rs".to_owned()),
        line: Some(1),
        resolved: false,
        comments: vec![ThreadComment {
            external_id: None,
            author: "ann".to_owned(),
            body: "b".repeat(MAX_PROVIDER_THREAD_BYTES),
        }],
    };
    let encoded = serde_json::to_string(&record)
        .map_err(|_| Error::Validation { reason: "encode".to_owned() })?;
    let remote = remote_of(&before)?;
    remote
        .get_map("provider_threads")
        .insert("github:t1", encoded)
        .map_err(|_| Error::Validation { reason: "insert".to_owned() })?;
    let update = update_of(&remote)?;
    for _ in 0..2 {
        refused_with(local.merge(&update), TeamDocumentRejection::ThreadTooLarge);
        assert_eq!(local.snapshot()?, before);
    }
    Ok(())
}

#[test]
fn over_cap_stored_document_opens_and_heals_on_the_next_mirror() -> Result<()> {
    let origin = ThreadOrigin { provider: "github".to_owned(), thread_id: "t1".to_owned() };
    let comment =
        |body: String| ThreadComment { external_id: None, author: "ann".to_owned(), body };
    let record = ThreadRecord {
        origin: Some(origin.clone()),
        path: Some("src/a.rs".to_owned()),
        line: Some(1),
        resolved: false,
        comments: vec![comment("b".repeat(MAX_PROVIDER_THREAD_BYTES))],
    };
    let encoded = serde_json::to_string(&record)
        .map_err(|_| Error::Validation { reason: "encode".to_owned() })?;
    let remote = remote_of(&ThreadDocument::new(LOCAL_PEER)?.snapshot()?)?;
    remote
        .get_map("provider_threads")
        .insert("github:t1", encoded)
        .map_err(|_| Error::Validation { reason: "insert".to_owned() })?;
    let stored = ThreadDocument::new(LOCAL_PEER)?;
    stored.merge_stored(&update_of(&remote)?)?;
    stored.mirror_provider(&[ProviderThread {
        origin,
        path: record.path,
        line: record.line,
        resolved: false,
        comments: vec![comment("short".to_owned())],
    }])?;
    let peer = ThreadDocument::new(REMOTE_PEER + 1)?;
    peer.merge(&stored.snapshot()?)?;
    assert_eq!(peer.provider_threads()?[0].comments[0].body, "short");
    Ok(())
}

#[test]
fn update_with_missing_dependencies_is_refused_and_document_unchanged() -> Result<()> {
    let local = ReadMarksDocument::new(LOCAL_PEER)?;
    let before = local.snapshot()?;
    let remote = remote_of(&before)?;
    insert(&remote, "marks", &join(&["ann", "p", POSITION_ONE]))?;
    remote.commit();
    let known = remote.oplog_vv();
    insert(&remote, "marks", &join(&["bob", "p", POSITION_ONE]))?;
    let update = delta_since(&remote, &known)?;
    refused_with(local.merge(&update), TeamDocumentRejection::OutdatedUpdate);
    assert_eq!(local.snapshot()?, before);
    Ok(())
}

#[test]
fn oversize_provider_thread_is_skipped_and_the_rest_is_mirrored() -> Result<()> {
    let thread = |thread_id: &str, body: String| ProviderThread {
        origin: ThreadOrigin { provider: "github".to_owned(), thread_id: thread_id.to_owned() },
        path: Some("src/a.rs".to_owned()),
        line: Some(1),
        resolved: false,
        comments: vec![ThreadComment { external_id: None, author: "ann".to_owned(), body }],
    };
    let large = thread("large", "b".repeat(MAX_PROVIDER_THREAD_BYTES));
    let document = ThreadDocument::new(LOCAL_PEER)?;
    let mirror = document.mirror_provider(&[large.clone(), thread("small", "ok".to_owned())])?;
    assert_eq!(mirror.skipped, vec![large.origin]);
    let kept = document.provider_threads()?;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].comments[0].body, "ok");
    Ok(())
}

#[test]
fn oversized_or_malformed_programme_is_refused_and_document_unchanged() -> Result<()> {
    let local = MultiplanDocument::named("multiplan-one", LOCAL_PEER)?;
    let before = local.snapshot()?;
    let vault = MemoryVault::default();
    let author = DeviceKey::load_or_create_marked(&vault)?.0.device_id().to_hex();
    let group =
        |id: usize, label: &str| format!(r#"{{"id":"g{id}","label":"{label}","order":{id}}}"#);
    let build = |container: &str, author: &str, records: &[String]| -> Result<Vec<u8>> {
        let remote = remote_of(&before)?;
        for record in records {
            insert(&remote, container, &join(&[author, POSITION_ONE, "00", record]))?;
        }
        update_of(&remote)
    };
    let many: Vec<String> = (0..=MAX_PROGRAMME_RECORDS).map(|id| group(id, "x")).collect();
    let long = [group(0, &"x".repeat(MAX_PROGRAMME_TEXT_BYTES + 1))];
    let edge = [r#"{"from":"p","to":"p","kind":"merge-first"}"#.to_owned()];
    let cases: [(&str, &str, &[String], TeamDocumentRejection); 5] = [
        ("groups", &author, &many, TeamDocumentRejection::TooLarge),
        ("groups", &author, &long, TeamDocumentRejection::TooLarge),
        ("groups", &author, &["{}".to_owned()], TeamDocumentRejection::MalformedRecord),
        ("groups", &author, &[group(0, "")], TeamDocumentRejection::MalformedRecord),
        ("dependencies", &author, &edge, TeamDocumentRejection::SelfEdge),
    ];
    for (container, author, records, reason) in cases {
        refused_with(local.merge(&build(container, author, records)?), reason);
    }
    assert!(local.merge(&build("groups", "someone", &[group(0, "x")])?).is_err());
    let unsigned = local.merge(&build("groups", &author, &many[1..])?);
    refused_with(unsigned, TeamDocumentRejection::SignatureInvalid);
    assert_eq!(local.snapshot()?, before);
    Ok(())
}

#[test]
fn malformed_graph_content_is_refused_without_changing_live_document() -> Result<()> {
    for (container, key, reason) in [
        ("nodes", "", TeamDocumentRejection::InvalidIdentifier { identifier: "".to_owned() }),
        (
            "nodes",
            "a->b",
            TeamDocumentRejection::InvalidIdentifier { identifier: "a->b".to_owned() },
        ),
        ("edges", "a->a", TeamDocumentRejection::SelfEdge),
        (
            "edges",
            "a->b->c",
            TeamDocumentRejection::InvalidIdentifier { identifier: "b->c".to_owned() },
        ),
        ("edges", "a", TeamDocumentRejection::MalformedEdge),
    ] {
        let local = team_docs::GraphDocument::new(LOCAL_PEER)?;
        local.add_node("a")?;
        local.add_node("b")?;
        assert_eq!(local.nodes().len(), 2);
        let before = local.snapshot()?;
        let remote = remote_of(&before)?;
        insert(&remote, container, key)?;
        refused_with(local.merge(&update_of(&remote)?), reason);
        assert_eq!(local.snapshot()?, before);
    }
    Ok(())
}

#[test]
fn locally_grown_snapshot_over_the_cap_is_refused() -> Result<()> {
    let local = team_docs::GraphDocument::new(LOCAL_PEER)?;
    let mut state = 1_u64;
    let identifier: String = (0..MAX_TEAM_DOCUMENT_BYTES * 2)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            char::from(b'a' + (state % 26) as u8)
        })
        .collect();
    local.add_node(&identifier)?;
    refused_with(local.all_updates().map(|_| ()), TeamDocumentRejection::TooLarge);
    assert!(matches!(
        local.snapshot(),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge })
    ));
    Ok(())
}

#[test]
fn total_comment_related_records_are_bounded_including_orphans() -> Result<()> {
    let limit = MAX_REVIEW_THREADS * MAX_COMMENTS_PER_THREAD;
    for container in ["comments", "comment_meta", "resolved"] {
        let local = ReviewThreadDocument::new(LOCAL_PEER)?;
        let before = local.snapshot()?;
        let remote = remote_of(&before)?;
        for index in 0..limit {
            let thread = format!("orphan{index:05}");
            let key = match container {
                "comments" => join(&[&thread, "c", "ann", "body"]),
                "comment_meta" => {
                    join(&[&thread, "c", r#"{"createdAt":1,"kind":{"kind":"human"}}"#])
                }
                "resolved" => thread,
                _ => unreachable!(),
            };
            insert(&remote, container, &key)?;
        }
        let exact = update_of(&remote)?;
        local.merge(&exact)?;
        assert_eq!(local.record_count(), limit);
        let before_refusal = local.snapshot()?;
        let key = match container {
            "comments" => join(&["overflow", "c", "ann", "body"]),
            "comment_meta" => {
                join(&["overflow", "c", r#"{"createdAt":1,"kind":{"kind":"human"}}"#])
            }
            "resolved" => "overflow".to_owned(),
            _ => unreachable!(),
        };
        insert(&remote, container, &key)?;
        let oversized = update_of(&remote)?;
        refused_with(local.merge(&oversized), TeamDocumentRejection::CommentLimit);
        assert_eq!(local.snapshot()?, before_refusal);
        let stored = ReviewThreadDocument::from_snapshot(LOCAL_PEER + 1, &oversized)?;
        assert_eq!(stored.record_count(), limit + 1);
        let replica: &dyn ReplicaDocument = &ReviewThreadDocument::new(LOCAL_PEER + 2)?;
        replica.merge_stored(&oversized)?;
        assert_eq!(replica.record_count(), limit + 1);
        local.open_thread("active", &ThreadAnchor::parse(&anchor_text()?)?)?;
        let before_local = local.snapshot()?;
        let meta =
            team_docs::CommentMeta { created_at: 1, kind: shared_types::LocalReviewAuthor::Human };
        let result = if container == "resolved" {
            local.set_resolved("active", true)
        } else {
            local.add_comment("active", "reply", "ann", "body", &meta)
        };
        refused_with(result, TeamDocumentRejection::CommentLimit);
        assert_eq!(local.snapshot()?, before_local);
        refused_with(
            local.import_thread(&team_docs::ReviewThread {
                id: "imported".to_owned(),
                anchors: vec![ThreadAnchor::parse(&anchor_text()?)?],
                resolved: true,
                comments: vec![team_docs::ReviewThreadComment {
                    id: "c".to_owned(),
                    author: "ann".to_owned(),
                    body: "body".to_owned(),
                    meta: Some(meta),
                }],
            }),
            TeamDocumentRejection::CommentLimit,
        );
        assert_eq!(local.snapshot()?, before_local);
    }
    Ok(())
}

#[test]
fn pruning_concurrent_with_commenting_preserves_orphans_and_converges() -> Result<()> {
    let first = ReviewThreadDocument::new(LOCAL_PEER)?;
    first.open_thread("t1", &ThreadAnchor::parse(&anchor_text()?)?)?;
    let second = ReviewThreadDocument::from_snapshot(REMOTE_PEER, &first.snapshot()?)?;
    assert_eq!(first.prune_thread_anchors("t1", |_| Ok(true))?, 1);
    second.add_comment(
        "t1",
        "c1",
        "ann",
        "body",
        &team_docs::CommentMeta { created_at: 1, kind: shared_types::LocalReviewAuthor::Human },
    )?;
    first.merge(&second.all_updates()?)?;
    second.merge(&first.all_updates()?)?;
    assert_eq!(first.record_count(), 2);
    assert_eq!(second.record_count(), 2);
    assert_eq!(first.threads()?.len(), 0);
    assert_eq!(second.threads()?.len(), 0);
    Ok(())
}

#[test]
fn local_update_payload_over_the_cap_is_refused_and_stored_snapshot_stays_usable() -> Result<()> {
    let local = ReadMarksDocument::new(LOCAL_PEER)?;
    local.mark_read("ann", "p", 1)?;
    let stored = local.snapshot()?;
    local.mark_read(&noise(MAX_TEAM_DOCUMENT_BYTES * 2, 1), "p", 1)?;
    refused_with(local.all_updates().map(|_| ()), TeamDocumentRejection::TooLarge);
    let restored = ReadMarksDocument::from_snapshot(LOCAL_PEER + 1, &stored)?;
    assert_eq!(restored.read_position("ann", "p")?, Some(1));
    restored.mark_read("ann", "p", 2)?;
    assert_eq!(restored.read_position("ann", "p")?, Some(2));
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;
    SignedUpdate::seal(&key, SEALED_DOCUMENT, &restored.snapshot()?)?;
    Ok(())
}

#[test]
fn a_thread_whose_place_cannot_be_read_is_still_listed() -> Result<()> {
    let local = ReviewThreadDocument::new(LOCAL_PEER)?;
    local.open_thread("t0", &ThreadAnchor::parse(&anchor_text()?)?)?;
    let remote = remote_of(&local.snapshot()?)?;
    insert(&remote, "threads", &join(&["t1", "{broken"]))?;
    local.merge(&update_of(&remote)?)?;

    let threads = local.threads()?;

    assert_eq!(threads.len(), 2);
    let unreadable: Vec<_> = threads
        .iter()
        .filter(|thread| thread.anchors.iter().any(ThreadAnchor::is_unreadable))
        .map(|thread| thread.id.as_str())
        .collect();
    assert_eq!(unreadable, ["t1"]);
    Ok(())
}
