use agents::conflict_delivery::{
    BASE_STAGED_CONFLICT_BUNDLE_BYTES, MAX_STAGED_CONFLICT_BUNDLE_BYTES,
    STAGED_CONFLICT_BUNDLE_FILE_PREFIX, describe_conflict_bundle, describe_conflict_bundle_within,
    guest_stdin_bytes,
};
use agents::microvm::task_protocol::MAX_INPUT_BYTES;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::conflict_agent::{
    CONFLICT_AGENT_STAGES_PER_PATH, MAX_CONFLICT_AGENT_BLOB_BYTES,
    MAX_CONFLICT_AGENT_CONTENT_BYTES, MAX_CONFLICT_AGENT_PATH_BYTES, MAX_CONFLICT_AGENT_PATHS,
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

fn bundle(content: Vec<u8>) -> ConflictAgentBundle {
    ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new("stack-2074".to_owned()),
            operation_id: StackOperationId::new("operation-2074".to_owned()),
            branch_name: "feature/conflict".to_owned(),
        },
        vec![ConflictAgentPath {
            path: BUNDLE_PATH.to_owned(),
            stages: ConflictAgentStages {
                ancestor: Some(ConflictBlob {
                    oid: "ancestor".to_owned(),
                    mode: 0o100644,
                    content,
                }),
                ours: None,
                theirs: None,
            },
        }],
    )
    .expect("sealed bundle")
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

#[test]
fn bundle_above_the_old_stdin_limit_is_described_by_size_and_digest() {
    let bundle = bundle(vec![BLOB_FILL; MAX_INPUT_BYTES * OLD_STDIN_LIMIT_MULTIPLE]);
    let described = describe_conflict_bundle(&bundle).expect("described bundle");
    let expected = reference_serialization(&bundle);
    assert!(described.bytes > MAX_INPUT_BYTES);
    assert!(described.bytes <= BASE_STAGED_CONFLICT_BUNDLE_BYTES);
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
fn bundle_above_the_limit_is_refused_with_limit_and_size() {
    let bundle = bundle(vec![BLOB_FILL; MAX_INPUT_BYTES]);
    let size = describe_conflict_bundle(&bundle).expect("described bundle").bytes;
    let limit = size - 1;
    let error = describe_conflict_bundle_within(&bundle, limit).expect_err("refused bundle");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge { input_bytes, limit_bytes },
        } if input_bytes == size && limit_bytes == limit
    ));
    let message = error.to_string();
    assert!(message.contains(&size.to_string()));
    assert!(message.contains(&limit.to_string()));
    assert!(describe_conflict_bundle_within(&bundle, size).is_ok());
}

#[test]
fn staged_bundle_limit_is_derived_from_the_shared_types_bundle_limits() {
    assert_eq!(
        MAX_CONFLICT_AGENT_CONTENT_BYTES,
        MAX_CONFLICT_AGENT_PATHS * CONFLICT_AGENT_STAGES_PER_PATH * MAX_CONFLICT_AGENT_BLOB_BYTES
    );
    const {
        assert!(BASE_STAGED_CONFLICT_BUNDLE_BYTES > MAX_CONFLICT_AGENT_CONTENT_BYTES);
        assert!(BASE_STAGED_CONFLICT_BUNDLE_BYTES > MAX_INPUT_BYTES);
    }
}

#[test]
fn oversized_sealed_identifiers_are_refused_by_the_production_limit() {
    let operation_id = "operation-2074";
    let long_id = "i".repeat(MAX_CONFLICT_AGENT_PATH_BYTES - operation_id.len());
    let long_oid = "o".to_owned();
    let bundle = ConflictAgentBundle::seal(
        ConflictAgentNodeIdentity {
            stack_id: StackId::new(long_id),
            operation_id: StackOperationId::new(operation_id.to_owned()),
            branch_name: "feature/conflict".to_owned(),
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
    let error = describe_conflict_bundle(&bundle).expect_err("oversized metadata");
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge { input_bytes, limit_bytes },
        } if input_bytes == MAX_CONFLICT_AGENT_PATH_BYTES + 1
            && limit_bytes == MAX_CONFLICT_AGENT_PATH_BYTES
    ));
    const {
        assert!(MAX_STAGED_CONFLICT_BUNDLE_BYTES > BASE_STAGED_CONFLICT_BUNDLE_BYTES);
    }
}
