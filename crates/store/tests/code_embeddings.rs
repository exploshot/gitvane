use std::ffi::OsStr;
use std::path::Path;

use shared_errors::Error;
use store::{
    CodeChunk, CodeEmbedding, CodeIndexNamespace, CodeIndexStore, CodePostings, CodeSegment,
    EmbeddingModel,
};

fn model(id: &str) -> EmbeddingModel {
    EmbeddingModel {
        id: id.to_owned(),
        revision: "1".to_owned(),
        dimensions: 3,
        quantisation: "f16".to_owned(),
        chunker: 1,
    }
}

fn embedding(model: &EmbeddingModel) -> CodeEmbedding {
    CodeEmbedding {
        model: model.clone(),
        blob_oid: "blob".to_owned(),
        chunk: 0,
        vector: vec![1.0, 0.5, -2.0],
    }
}

fn indexed(directory: &Path) -> (CodeIndexStore, CodeIndexNamespace) {
    let store = CodeIndexStore::open(directory).unwrap();
    let namespace = CodeIndexNamespace::for_repository(OsStr::new("repository"));
    let segment = CodeSegment {
        blobs: vec!["blob".to_owned()],
        chunks: vec![CodeChunk { blob: 0, first_line: 1, last_line: 1, terms: 1 }],
    };
    store.append(namespace, &segment, CodePostings::new(), &[], 1).unwrap();
    (store, namespace)
}

#[test]
fn vectors_round_trip_only_under_their_own_model() {
    let directory = tempfile::tempdir().unwrap();
    let (store, namespace) = indexed(directory.path());
    let (first, other) = (model("first"), model("other"));
    store.put_embeddings(namespace, &first, &[embedding(&first)], 2).unwrap();

    assert_eq!(store.embeddings(namespace, &first, "blob").unwrap(), vec![embedding(&first)]);
    assert!(store.embeddings(namespace, &other, "blob").unwrap().is_empty());
    assert!(matches!(
        embedding(&first).similarity(&other, &[1.0, 0.0, 0.0]),
        Err(Error::CodeEmbeddingMismatch)
    ));
}

#[test]
fn a_third_model_evicts_the_least_recently_used_one() {
    let directory = tempfile::tempdir().unwrap();
    let (store, namespace) = indexed(directory.path());
    let models = [model("first"), model("second"), model("third")];
    for (now, held) in (2..).zip(&models) {
        store.put_embeddings(namespace, held, &[embedding(held)], now).unwrap();
    }

    let resident: Vec<bool> = models
        .iter()
        .map(|held| !store.embeddings(namespace, held, "blob").unwrap().is_empty())
        .collect();
    assert_eq!(resident, vec![false, true, true]);
}
