use std::ffi::OsStr;
use std::path::Path;

use serde_json::json;
use store::engine::{CODE_INDEX_MANIFESTS, DEFAULT_COMMIT_LIMITS, Engine, RecordKey, WriteSet};
use store::{
    CODE_INDEX_BUDGET_BYTES, CODE_INDEX_FILE_NAME, CodeChunk, CodeIndexNamespace, CodeIndexStore,
    CodePostings, CodeSegment,
};

const TERM: &str = "walnut";
const WRITERS: [&str; 2] = ["left", "right"];
const SEGMENTS_PER_WRITER: usize = 4;
const LATER_MS: i64 = 24 * 60 * 60 * 1000;

fn repository(name: &str) -> CodeIndexNamespace {
    CodeIndexNamespace::for_repository(OsStr::new(name))
}

fn append(store: &CodeIndexStore, namespace: CodeIndexNamespace, blob: &str, now_ms: i64) {
    let segment = CodeSegment {
        blobs: vec![blob.to_owned()],
        chunks: vec![CodeChunk { blob: 0, first_line: 1, last_line: 1, terms: 1 }],
    };
    let postings = CodePostings::from([(TERM.to_owned(), vec![(0, 1)])]);
    store.append(namespace, &segment, postings, &[], now_ms).unwrap();
}

fn claim_bytes_for_every_repository(directory: &Path, bytes: u64) -> usize {
    let engine =
        Engine::open_rebuildable(&directory.join(CODE_INDEX_FILE_NAME), DEFAULT_COMMIT_LIMITS)
            .unwrap();
    let manifest =
        serde_json::from_value(json!({ "segments": [{ "id": 1, "blobs": 1, "bytes": bytes }] }))
            .unwrap();
    let keys = engine.snapshot().unwrap().keys_in_prefix(&CODE_INDEX_MANIFESTS, &RecordKey::new());
    let keys = keys.unwrap();
    let mut writes = WriteSet::new();
    for key in &keys {
        writes.put(&CODE_INDEX_MANIFESTS, key, &manifest).unwrap();
    }
    engine.submit(writes).unwrap().wait().unwrap();
    engine.close().unwrap();
    keys.len()
}

#[test]
fn segments_of_two_writers_survive_and_merge_into_one() {
    let directory = tempfile::tempdir().unwrap();
    let namespace = repository("shared");
    std::thread::scope(|scope| {
        for writer in WRITERS {
            let path = directory.path();
            scope.spawn(move || {
                let store = CodeIndexStore::open(path).unwrap();
                for segment in 0..SEGMENTS_PER_WRITER {
                    append(&store, namespace, &format!("{writer}-{segment}"), 1);
                }
            });
        }
    });
    let expected = WRITERS.len() * SEGMENTS_PER_WRITER;
    let store = CodeIndexStore::open(directory.path()).unwrap();
    let ids: Vec<u64> =
        store.view(namespace).unwrap().segments().iter().map(|entry| entry.id).collect();
    assert_eq!(ids.len(), expected);

    store.merge(namespace, &ids, 1).unwrap();
    let view = store.view(namespace).unwrap();
    assert_eq!(view.segments().len(), 1);
    let merged = view.segments()[0].id;
    let segment = view.segment(merged).unwrap();
    let named: std::collections::BTreeSet<&str> = view
        .postings(merged, TERM)
        .unwrap()
        .iter()
        .map(|(chunk, _)| segment.chunks[*chunk as usize].blob as usize)
        .map(|blob| segment.blobs[blob].as_str())
        .collect();
    assert_eq!(named.len(), expected);

    store.merge(namespace, &ids, 1).unwrap();
    assert_eq!(store.view(namespace).unwrap().version(), view.version());
}

#[test]
fn the_repository_unused_for_longest_is_evicted_over_budget() {
    let directory = tempfile::tempdir().unwrap();
    let (searched, forgotten, new) =
        (repository("searched"), repository("forgotten"), repository("new"));
    let store = CodeIndexStore::open(directory.path()).unwrap();
    append(&store, searched, "a", 1);
    append(&store, forgotten, "b", 2);
    store.record_use(searched, LATER_MS).unwrap();
    drop(store);
    assert_eq!(
        claim_bytes_for_every_repository(directory.path(), CODE_INDEX_BUDGET_BYTES / 10 * 6),
        2
    );

    let store = CodeIndexStore::open(directory.path()).unwrap();
    assert!(!store.view(searched).unwrap().has_room());
    append(&store, new, "c", LATER_MS);
    assert_eq!(store.view(searched).unwrap().segments().len(), 1);
    assert!(store.view(forgotten).unwrap().segments().is_empty());
    assert_eq!(store.view(new).unwrap().segments().len(), 1);
}
