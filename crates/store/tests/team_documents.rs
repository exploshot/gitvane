use crate::sql_support::{open_store, scratch};

const KIND: &str = "threads";
const DOCUMENT: &str = "doc1";
const FIRST: &[u8] = b"first";
const SECOND: &[u8] = b"second";

#[tokio::test]
async fn merge_reads_prior_bytes_and_lists_documents() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first = store
        .merge_team_document(KIND.to_owned(), DOCUMENT.to_owned(), |held| {
            assert!(held.is_none());
            Ok(FIRST.to_vec())
        })
        .await
        .expect("first merge");
    assert_eq!(first, FIRST);
    store
        .merge_team_document(KIND.to_owned(), DOCUMENT.to_owned(), |held| {
            assert_eq!(held, Some(FIRST));
            Ok(SECOND.to_vec())
        })
        .await
        .expect("second merge");
    let stored = store.get_team_document(KIND.to_owned(), DOCUMENT.to_owned()).await.expect("get");
    assert_eq!(stored.as_deref(), Some(SECOND));
    let listed = store.list_team_documents(KIND.to_owned()).await.expect("list");
    assert_eq!(listed, vec![DOCUMENT.to_owned()]);
}
