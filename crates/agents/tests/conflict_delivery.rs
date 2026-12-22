use agents::conflict_delivery::describe_conflict_bundle;
use agents::microvm::task_protocol::MAX_INPUT_BYTES;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::conflict_agent::{
    MAX_CONFLICT_AGENT_BLOB_BYTES, MAX_CONFLICT_AGENT_METADATA_BYTES,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const BLOB_FILL: u8 = 0xA5;
const OLD_STDIN_LIMIT_MULTIPLE: usize = 4;
const BUNDLE_PATH: &str = "src/lib.rs";
const SHA256_HEX_BYTES: usize = 64;
const IDENTIFIER_COUNT: usize = 3;
const BRANCH_NAME: &str = "feature/conflict";

fn bundle_result(content: Vec<u8>) -> shared_errors::Result<ConflictAgentBundle> {
    bundle_with_identifiers(
        content,
        "stack-2074".to_owned(),
        "operation-2074".to_owned(),
        "ancestor".to_owned(),
    )
}

fn bundle_with_identifiers(
    content: Vec<u8>,
    stack_id: String,
    operation_id: String,
    oid: String,
) -> shared_errors::Result<ConflictAgentBundle> {
    ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new(stack_id),
            operation_id: StackOperationId::new(operation_id),
            branch_name: BRANCH_NAME.to_owned(),
        },
        vec![ConflictAgentPath {
            path: BUNDLE_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: Some(ConflictBlob { oid, mode: 0o100644, content }),
                ours: None,
                theirs: None,
            },
        }],
    )
}

fn bundle(content: Vec<u8>) -> ConflictAgentBundle {
    bundle_result(content).expect("sealed bundle")
}

#[derive(Serialize)]
struct ReferenceBlob<'a> {
    oid: &'a str,
    mode: u32,
    content: String,
}

#[derive(Serialize)]
struct ReferenceStages<'a> {
    ancestor: Option<ReferenceBlob<'a>>,
    ours: Option<ReferenceBlob<'a>>,
    theirs: Option<ReferenceBlob<'a>>,
}

#[derive(Serialize)]
struct ReferencePath<'a> {
    path: &'a str,
    stages: ReferenceStages<'a>,
}

#[derive(Serialize)]
struct ReferenceBundle<'a> {
    node: &'a ConflictAgentNodeIdentity,
    paths: Vec<ReferencePath<'a>>,
}

fn reference_serialization(bundle: &ConflictAgentBundle) -> Vec<u8> {
    fn stage(blob: &Option<ConflictBlob>) -> Option<ReferenceBlob<'_>> {
        blob.as_ref().map(|blob| ReferenceBlob {
            oid: &blob.oid,
            mode: blob.mode,
            content: STANDARD.encode(&blob.content),
        })
    }

    let paths: Vec<_> = bundle
        .paths()
        .iter()
        .map(|entry| ReferencePath {
            path: &entry.path,
            stages: ReferenceStages {
                ancestor: stage(&entry.stages.ancestor),
                ours: stage(&entry.stages.ours),
                theirs: stage(&entry.stages.theirs),
            },
        })
        .collect();
    serde_json::to_vec(&ReferenceBundle { node: bundle.node(), paths })
        .expect("reference serialization")
}

fn bundle_with_metadata_bytes(
    content: Vec<u8>,
    metadata_bytes: usize,
) -> shared_errors::Result<ConflictAgentBundle> {
    let identifier_bytes = metadata_bytes - BRANCH_NAME.len() - BUNDLE_PATH.len();
    let per_identifier_bytes = identifier_bytes / IDENTIFIER_COUNT;
    bundle_with_identifiers(
        content,
        "s".repeat(per_identifier_bytes),
        "p".repeat(per_identifier_bytes),
        "o".repeat(identifier_bytes - per_identifier_bytes * (IDENTIFIER_COUNT - 1)),
    )
}

fn assert_metadata_refusal(error: Error, size: usize, limit: usize) {
    assert!(matches!(
        error,
        Error::ConflictAgentRefused {
            reason: ConflictAgentRefusal::MetadataTooLarge { input_bytes, limit_bytes },
        } if input_bytes == size && limit_bytes == limit
    ));
    let message = error.to_string();
    assert!(message.contains(&size.to_string()));
    assert!(message.contains(&limit.to_string()));
}

#[test]
fn bundle_above_the_old_stdin_limit_is_described_by_size_and_digest() {
    let bundle = bundle(vec![BLOB_FILL; MAX_INPUT_BYTES * OLD_STDIN_LIMIT_MULTIPLE]);
    let described = describe_conflict_bundle(&bundle).expect("described bundle");
    let expected = reference_serialization(&bundle);
    assert!(described.bytes > MAX_INPUT_BYTES);
    assert_eq!(described.bytes, expected.len());
    assert_eq!(described.sha256, format!("{:x}", Sha256::digest(&expected)));
    assert_eq!(described.sha256.len(), SHA256_HEX_BYTES);
}

#[test]
fn blob_seal_refusal_names_the_limit_and_actual_size() {
    let limit = MAX_CONFLICT_AGENT_BLOB_BYTES;
    let size = limit + 1;
    let error = bundle_result(vec![BLOB_FILL; size]).expect_err("blob limit");
    assert!(matches!(
        error,
        Error::ConflictAgentRefused {
            reason: ConflictAgentRefusal::BlobTooLarge { input_bytes, limit_bytes },
        } if input_bytes == size && limit_bytes == limit
    ));
    let message = error.to_string();
    assert!(message.contains(&size.to_string()));
    assert!(message.contains(&limit.to_string()));
}

#[test]
fn metadata_seal_refusal_names_the_limit_and_actual_size() {
    let limit = MAX_CONFLICT_AGENT_METADATA_BYTES;
    let size = limit + 1;
    assert_metadata_refusal(
        bundle_with_metadata_bytes(vec![BLOB_FILL; MAX_INPUT_BYTES], size)
            .expect_err("shared metadata limit"),
        size,
        limit,
    );
}
