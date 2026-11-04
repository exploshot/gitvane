use agents::conflict_delivery::{describe_conflict_bundle, guest_stdin_bytes, launch_descriptor};
use agents::microvm::task_protocol::MAX_INPUT_BYTES;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use shared_types::agent_runtime::{AgentRunInput, BoundedText};
use shared_types::conflict_agent::MAX_CONFLICT_AGENT_BLOB_BYTES;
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
    assert_eq!(parsed["conflictBundleFile"]["path"], described.path);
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
    assert_eq!(launch_descriptor(&input, &stdin).expect("launch descriptor"), Some(described));
}

#[test]
fn blob_at_the_shared_types_limit_can_be_delivered() {
    let bundle = bundle(vec![BLOB_FILL; MAX_CONFLICT_AGENT_BLOB_BYTES]);
    let described = describe_conflict_bundle(&bundle).expect("shared limit accepted");
    assert!(described.bytes > MAX_CONFLICT_AGENT_BLOB_BYTES);
    assert_eq!(described.sha256.len(), SHA256_HEX_BYTES);
}
