use agents::conflict_delivery::{
    STAGED_CONFLICT_BUNDLE_FILE_PREFIX, conflict_bundle_scratch_bytes, describe_conflict_bundle,
    guest_stdin_bytes, launch_descriptor,
};
use agents::microvm::task_protocol::MAX_INPUT_BYTES;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{ConflictAgentRefusal, Error, MicroVmRefusal};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::conflict_agent::{
    CONFLICT_AGENT_STAGES_PER_PATH, MAX_CONFLICT_AGENT_BLOB_BYTES,
    MAX_CONFLICT_AGENT_CONTENT_BYTES, MAX_CONFLICT_AGENT_METADATA_BYTES,
    MAX_CONFLICT_AGENT_PATH_BYTES, MAX_CONFLICT_AGENT_PATHS,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};

const BLOB_FILL: u8 = 0xA5;
const OLD_STDIN_LIMIT_MULTIPLE: usize = 4;
const INSTRUCTIONS: &str = "Resolve the conflict";
const BUNDLE_PATH: &str = "src/lib.rs";
const SHA256_HEX_BYTES: usize = 64;
const TIGHT_LIMIT_BYTES: usize = 1024;
const IDENTIFIER_COUNT: usize = 3;
const BRANCH_NAME: &str = "feature/conflict";
const JSON_ESCAPE_BYTES: usize = 6;
const BASE64_INPUT_BYTES: usize = 3;
const BASE64_OUTPUT_BYTES: usize = 4;
const JSON_STRUCTURE_BYTES_PER_PATH: usize = 1024;
const JSON_NODE_STRUCTURE_BYTES: usize = 1024;
const SERIALIZED_BUNDLE_CAPACITY_BYTES: usize =
    MAX_CONFLICT_AGENT_CONTENT_BYTES.div_ceil(BASE64_INPUT_BYTES) * BASE64_OUTPUT_BYTES
        + MAX_CONFLICT_AGENT_PATHS * CONFLICT_AGENT_STAGES_PER_PATH * BASE64_OUTPUT_BYTES
        + MAX_CONFLICT_AGENT_METADATA_BYTES * JSON_ESCAPE_BYTES
        + MAX_CONFLICT_AGENT_PATHS * JSON_STRUCTURE_BYTES_PER_PATH
        + JSON_NODE_STRUCTURE_BYTES;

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
fn stdin_for_a_bundle_above_the_old_limit_stays_within_the_stdin_limit() {
    let bundle = bundle(vec![BLOB_FILL; MAX_INPUT_BYTES * OLD_STDIN_LIMIT_MULTIPLE]);
    let described = describe_conflict_bundle(&bundle).expect("described bundle");
    let input =
        AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned()).expect("text"), vec![])
            .expect("input")
            .with_conflict_bundle(bundle);
    let stdin = guest_stdin_bytes(&input).expect("stdin");
    let parsed: serde_json::Value = serde_json::from_slice(&stdin).expect("stdin json");
    assert!(stdin.len() < MAX_INPUT_BYTES);
    assert_eq!(parsed["conflictBundleFile"]["sha256"], described.sha256);
    assert_eq!(parsed["conflictBundleFile"]["bytes"], described.bytes);
    assert!(
        parsed["conflictBundleFile"]["path"]
            .as_str()
            .expect("path")
            .contains(STAGED_CONFLICT_BUNDLE_FILE_PREFIX)
    );
}

#[test]
fn blob_content_is_base64_text_not_a_number_array() {
    let content = vec![BLOB_FILL; MAX_INPUT_BYTES];
    let bundle = bundle(content.clone());
    let described = describe_conflict_bundle(&bundle).expect("described bundle");
    let number_array_bytes = serde_json::to_vec(&content).expect("array").len();
    assert!(described.bytes < number_array_bytes);
    let encoded = STANDARD.encode(&content);
    assert!(described.bytes < encoded.len() + TIGHT_LIMIT_BYTES);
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
fn staged_metadata_at_the_shared_limit_is_deliverable() {
    let content = vec![BLOB_FILL; MAX_INPUT_BYTES];
    let bundle = bundle_with_metadata_bytes(content, MAX_CONFLICT_AGENT_METADATA_BYTES)
        .expect("metadata at shared limit");
    let expected = reference_serialization(&bundle);
    let described = describe_conflict_bundle(&bundle).expect("metadata at limit");
    assert_eq!(described.bytes, expected.len());
    assert_eq!(described.sha256, format!("{:x}", Sha256::digest(&expected)));
    assert!(described.bytes <= SERIALIZED_BUNDLE_CAPACITY_BYTES);
    let input =
        AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned()).expect("text"), vec![])
            .expect("input")
            .with_conflict_bundle(bundle);
    let stdin = guest_stdin_bytes(&input).expect("stdin at metadata limit");
    assert!(stdin.len() < MAX_INPUT_BYTES);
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

#[test]
fn escaped_identifiers_at_the_shared_metadata_limit_are_deliverable() {
    let operation = "operation";
    let oid = "oid";
    let stack_bytes = MAX_CONFLICT_AGENT_METADATA_BYTES
        - BRANCH_NAME.len()
        - BUNDLE_PATH.len()
        - operation.len()
        - oid.len();
    let bundle = bundle_with_identifiers(
        vec![BLOB_FILL; MAX_INPUT_BYTES],
        "\0".repeat(stack_bytes),
        operation.to_owned(),
        oid.to_owned(),
    )
    .expect("sealed escaped identifier at shared limit");
    let expected_bytes = reference_serialization(&bundle).len();
    let described = describe_conflict_bundle(&bundle).expect("escaped metadata at shared limit");
    assert_eq!(described.bytes, expected_bytes);
    assert!(described.bytes <= SERIALIZED_BUNDLE_CAPACITY_BYTES);
}

#[test]
fn sealed_identifiers_above_the_old_aggregate_cap_are_deliverable() {
    let operation_id = "operation-2074";
    let long_id = "i".repeat(MAX_CONFLICT_AGENT_PATH_BYTES - operation_id.len());
    let long_oid = "o".to_owned();
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new(long_id),
            operation_id: StackOperationId::new(operation_id.to_owned()),
            branch_name: BRANCH_NAME.to_owned(),
        },
        vec![ConflictAgentPath {
            path: BUNDLE_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: Some(ConflictBlob {
                    oid: long_oid,
                    mode: 0o100644,
                    content: vec![BLOB_FILL; MAX_INPUT_BYTES],
                }),
                ours: None,
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle");
    let identifier_bytes = bundle.node().stack_id.as_str().len()
        + bundle.node().operation_id.as_str().len()
        + bundle.paths()[0].stages.ancestor.as_ref().expect("ancestor").oid.len();
    let described = describe_conflict_bundle(&bundle).expect("described bundle");
    assert!(identifier_bytes > MAX_CONFLICT_AGENT_PATH_BYTES);
    assert_eq!(described.bytes, reference_serialization(&bundle).len());
    assert!(described.bytes > MAX_INPUT_BYTES);
}

#[test]
fn bundle_above_the_former_snapshot_limit_is_described_and_admitted() {
    const FORMER_SNAPSHOT_LIMIT_BYTES: usize = 32 * 1024 * 1024;
    let bundle = bundle(vec![BLOB_FILL; FORMER_SNAPSHOT_LIMIT_BYTES]);
    let described = describe_conflict_bundle(&bundle).expect("large descriptor");
    assert!(described.bytes > FORMER_SNAPSHOT_LIMIT_BYTES);
    let input =
        AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned()).expect("text"), vec![])
            .expect("input")
            .with_conflict_bundle(bundle);
    let stdin = guest_stdin_bytes(&input).expect("stdin");
    assert!(stdin.len() < MAX_INPUT_BYTES);
    let launched = launch_descriptor(&input, &stdin).expect("launch descriptor").expect("bundle");
    assert_eq!(launched.bytes, described.bytes);
    assert_eq!(launched.sha256, described.sha256);
}

#[test]
fn staged_bundle_limit_covers_shared_types_serialization() {
    const {
        let blob_count = MAX_CONFLICT_AGENT_PATHS * CONFLICT_AGENT_STAGES_PER_PATH;
        let encoded_content = MAX_CONFLICT_AGENT_CONTENT_BYTES.div_ceil(3) * 4 + blob_count * 4;
        let escaped_metadata = MAX_CONFLICT_AGENT_METADATA_BYTES * 6;
        let structural_bytes = MAX_CONFLICT_AGENT_PATHS * JSON_STRUCTURE_BYTES_PER_PATH;
        assert!(
            SERIALIZED_BUNDLE_CAPACITY_BYTES
                > encoded_content + escaped_metadata + structural_bytes
        );
    }
    let user_limit = agents::microvm::backend::MAX_SCRATCH_BYTES;
    let capacity = conflict_bundle_scratch_bytes(user_limit, SERIALIZED_BUNDLE_CAPACITY_BYTES)
        .expect("maximum bundle disk capacity");
    assert!(capacity > user_limit + SERIALIZED_BUNDLE_CAPACITY_BYTES as u64);
    assert!(capacity <= agents::microvm::backend::MAX_GUEST_DISK_BYTES);
    assert!(agents::microvm::overlay::ScratchQuota::new(capacity).is_ok());
    let one_byte = conflict_bundle_scratch_bytes(user_limit, 1).expect("minimum bundle");
    assert!(one_byte > user_limit);
    assert!(one_byte < capacity);
    assert!(matches!(
        conflict_bundle_scratch_bytes(u64::MAX, 1),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::DiskLimit, .. })
    ));
}

#[test]
fn blob_at_the_shared_limit_is_deliverable() {
    let bundle = bundle(vec![BLOB_FILL; MAX_CONFLICT_AGENT_BLOB_BYTES]);
    let described = describe_conflict_bundle(&bundle).expect("blob at shared limit");
    assert!(described.bytes > MAX_CONFLICT_AGENT_BLOB_BYTES);
    assert!(described.bytes <= SERIALIZED_BUNDLE_CAPACITY_BYTES);
    let input =
        AgentRunInput::new(BoundedText::new(INSTRUCTIONS.to_owned()).expect("text"), vec![])
            .expect("input")
            .with_conflict_bundle(bundle);
    let stdin = guest_stdin_bytes(&input).expect("stdin at blob limit");
    assert!(stdin.len() < MAX_INPUT_BYTES);
}
