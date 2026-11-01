use agents::conflict_delivery::{
    MAX_STAGED_CONFLICT_BUNDLE_BYTES, MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES,
    STAGED_CONFLICT_BUNDLE_FILE_PREFIX, describe_conflict_bundle, guest_stdin_bytes,
};
use agents::microvm::task_protocol::MAX_INPUT_BYTES;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::conflict_agent::{
    CONFLICT_AGENT_STAGES_PER_PATH, MAX_CONFLICT_AGENT_BLOB_BYTES,
    MAX_CONFLICT_AGENT_METADATA_BYTES, MAX_CONFLICT_AGENT_PATH_BYTES, MAX_CONFLICT_AGENT_PATHS,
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
const JSON_CONTROL_ESCAPE_BYTES: usize = 6;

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

fn reference_serialization(bundle: &ConflictAgentBundle) -> Vec<u8> {
    let paths: Vec<_> = bundle
        .paths()
        .iter()
        .map(|entry| {
            let stage = |blob: &Option<ConflictBlob>| {
                blob.as_ref().map_or(serde_json::Value::Null, |blob| {
                    serde_json::json!({
                        "oid": blob.oid,
                        "mode": blob.mode,
                        "content": STANDARD.encode(&blob.content),
                    })
                })
            };
            serde_json::json!({
                "path": entry.path,
                "stages": {
                    "ancestor": stage(&entry.stages.ancestor),
                    "ours": stage(&entry.stages.ours),
                    "theirs": stage(&entry.stages.theirs),
                },
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "node": bundle.node(),
        "paths": paths,
    }))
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
    assert!(described.bytes <= MAX_STAGED_CONFLICT_BUNDLE_BYTES);
    assert_eq!(described.bytes, expected.len());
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
fn largest_shared_type_blob_is_described_without_a_staging_refusal() {
    let overhead = describe_conflict_bundle(&bundle(Vec::new())).expect("empty content").bytes;
    let content = vec![BLOB_FILL; MAX_CONFLICT_AGENT_BLOB_BYTES];
    let bundle = bundle(content);
    let described = describe_conflict_bundle(&bundle).expect("described bundle");
    assert_eq!(described.bytes, MAX_CONFLICT_AGENT_BLOB_BYTES.div_ceil(3) * 4 + overhead);
    assert!(described.bytes > MAX_CONFLICT_AGENT_BLOB_BYTES);
}

#[test]
fn staged_limit_includes_padding_for_every_allowed_blob() {
    const {
        let blob_count = MAX_CONFLICT_AGENT_PATHS * CONFLICT_AGENT_STAGES_PER_PATH;
        let per_blob_encoded_bytes = MAX_CONFLICT_AGENT_BLOB_BYTES.div_ceil(3) * 4;
        assert!(
            MAX_STAGED_CONFLICT_BUNDLE_BYTES
                == blob_count * per_blob_encoded_bytes + MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES
        );
        assert!(
            MAX_STAGED_CONFLICT_BUNDLE_BYTES - MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES
                > (blob_count * MAX_CONFLICT_AGENT_BLOB_BYTES).div_ceil(3) * 4
        );
    }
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
    assert!(described.bytes <= MAX_STAGED_CONFLICT_BUNDLE_BYTES);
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
    let expected = reference_serialization(&bundle);
    let described = describe_conflict_bundle(&bundle).expect("escaped metadata delivered");
    assert!(described.bytes > MAX_CONFLICT_AGENT_METADATA_BYTES);
    assert_eq!(described.bytes, expected.len());
    assert_eq!(described.sha256, format!("{:x}", Sha256::digest(&expected)));
    assert!(described.bytes <= MAX_STAGED_CONFLICT_BUNDLE_BYTES);
}

#[test]
fn staged_metadata_ceiling_covers_every_path_and_stage_frame() {
    let paths: Vec<_> = (0..MAX_CONFLICT_AGENT_PATHS)
        .map(|index| ConflictAgentPath {
            path: format!("path-{index}"),
            stages: ConflictAgentStages {
                ancestor: Some(ConflictBlob {
                    oid: String::new(),
                    mode: u32::MAX,
                    content: Vec::new(),
                }),
                ours: Some(ConflictBlob {
                    oid: String::new(),
                    mode: u32::MAX,
                    content: Vec::new(),
                }),
                theirs: Some(ConflictBlob {
                    oid: String::new(),
                    mode: u32::MAX,
                    content: Vec::new(),
                }),
            },
        })
        .collect();
    let path_bytes: usize = paths.iter().map(|entry| entry.path.len()).sum();
    let stack_bytes = MAX_CONFLICT_AGENT_METADATA_BYTES - BRANCH_NAME.len() - path_bytes;
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("\0".repeat(stack_bytes)),
            operation_id: StackOperationId::new(String::new()),
            branch_name: BRANCH_NAME.to_owned(),
        },
        paths,
    )
    .expect("maximum populated metadata");
    assert_eq!(bundle.paths().len(), MAX_CONFLICT_AGENT_PATHS);
    let populated_stages = bundle
        .paths()
        .iter()
        .flat_map(|entry| [&entry.stages.ancestor, &entry.stages.ours, &entry.stages.theirs])
        .flatten()
        .count();
    assert_eq!(populated_stages, MAX_CONFLICT_AGENT_PATHS * CONFLICT_AGENT_STAGES_PER_PATH);
    let expected = reference_serialization(&bundle);
    let frame_bytes =
        expected.len() - stack_bytes * JSON_CONTROL_ESCAPE_BYTES - BRANCH_NAME.len() - path_bytes;
    assert_eq!(
        MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES,
        MAX_CONFLICT_AGENT_METADATA_BYTES * JSON_CONTROL_ESCAPE_BYTES + frame_bytes,
    );
    let described = describe_conflict_bundle(&bundle).expect("maximum frames delivered");
    assert_eq!(described.bytes, expected.len());
    assert!(described.bytes <= MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES);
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
