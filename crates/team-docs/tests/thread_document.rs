use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{ProviderThread, ThreadComment, ThreadDocument, ThreadOrigin, ThreadRecord};

const FIRST_PEER: u64 = 1;
const SECOND_PEER: u64 = 2;
const PROVIDER: &str = "github";
const THREAD: &str = "PRRT_1";
const LOCAL: &str = "local-1";

fn comment(body: &str) -> ThreadComment {
    ThreadComment {
        external_id: Some("c1".to_owned()),
        author: "ada".to_owned(),
        body: body.to_owned(),
    }
}

fn provider_thread(body: &str, resolved: bool) -> ProviderThread {
    ProviderThread {
        origin: ThreadOrigin { provider: PROVIDER.to_owned(), thread_id: THREAD.to_owned() },
        path: Some("src/lib.rs".to_owned()),
        line: Some(3),
        resolved,
        comments: vec![comment(body)],
    }
}

fn local_record(body: &str) -> ThreadRecord {
    ThreadRecord {
        origin: None,
        path: Some("src/lib.rs".to_owned()),
        line: Some(5),
        resolved: false,
        comments: vec![ThreadComment {
            external_id: None,
            author: "bob".to_owned(),
            body: body.to_owned(),
        }],
    }
}

#[test]
fn provider_threads_carry_their_origin_tag() -> Result<()> {
    let document = ThreadDocument::new(FIRST_PEER)?;
    document.mirror_provider(&[provider_thread("first", false)])?;
    let threads = document.provider_threads()?;
    assert_eq!(threads.len(), 1);
    assert_eq!(
        threads[0].origin,
        Some(ThreadOrigin { provider: PROVIDER.to_owned(), thread_id: THREAD.to_owned() })
    );
    assert_eq!(threads[0].comments[0].external_id.as_deref(), Some("c1"));
    Ok(())
}

#[test]
fn provider_wins_on_conflicting_provider_owned_threads() -> Result<()> {
    let first = ThreadDocument::new(FIRST_PEER)?;
    first.mirror_provider(&[provider_thread("first", false)])?;
    let second = ThreadDocument::from_snapshot(SECOND_PEER, &first.snapshot()?)?;
    second.mirror_provider(&[provider_thread("stale", true)])?;
    first.mirror_provider(&[provider_thread("fresh", false)])?;
    first.merge(&second.all_updates()?)?;
    first.mirror_provider(&[provider_thread("fresh", false)])?;
    second.merge(&first.all_updates()?)?;
    assert_eq!(first.provider_threads()?, second.provider_threads()?);
    assert_eq!(first.provider_threads()?[0].comments[0].body, "fresh");
    Ok(())
}

#[test]
fn local_thread_posts_back_only_on_explicit_request() -> Result<()> {
    let document = ThreadDocument::new(FIRST_PEER)?;
    document.open_local(LOCAL, local_record("please rename"))?;
    assert!(document.provider_threads()?.is_empty());
    let request = document.request_post_back(LOCAL)?;
    assert_eq!(request.body, "src/lib.rs:5\n\nbob: please rename");
    assert_eq!(document.local_threads()?.len(), 1);
    document.record_posted(LOCAL, "team-thread:local-1")?;
    assert!(document.local_threads()?.is_empty());
    assert!(document.provider_threads()?.is_empty());
    assert_eq!(document.posted_local_threads()?.len(), 1);
    let unknown = document.request_post_back(LOCAL).err();
    assert!(matches!(
        unknown,
        Some(Error::TeamDocument { reason: TeamDocumentRejection::UnknownThread })
    ));
    Ok(())
}
