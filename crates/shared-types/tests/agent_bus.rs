use serde_json::json;
use shared_types::agent_bus::{
    BusDeliveryId, BusMcpTool, BusPrincipalId, INBOX_ACK_TOOL_NAME, INBOX_LIST_TOOL_NAME,
    INBOX_READ_TOOL_NAME, MESSAGE_SEND_TOOL_NAME, McpInboxAckRequest, McpInboxListRequest,
    McpInboxReadRequest, McpMessageSendRequest,
};
use shared_types::agent_runtime::BoundedText;

#[test]
fn mcp_tool_shapes_use_implicit_sender_and_inbox() {
    let names =
        [INBOX_LIST_TOOL_NAME, INBOX_READ_TOOL_NAME, INBOX_ACK_TOOL_NAME, MESSAGE_SEND_TOOL_NAME];
    assert_eq!(names.len(), 4);
    assert_eq!(names, ["inbox_list", "inbox_read", "inbox_ack", "message_send"]);
    let list = serde_json::from_value::<McpInboxListRequest>(json!({"after_seq": 0, "limit": 4}))
        .expect("list input");
    assert_eq!(list.limit, 4);
    let read = serde_json::from_value::<McpInboxReadRequest>(json!({
        "delivery_id": "delivery-1",
    }))
    .expect("read input");
    assert_eq!(read.delivery_id, BusDeliveryId("delivery-1".to_owned()));
    let ack = serde_json::from_value::<McpInboxAckRequest>(json!({
        "delivery_id": "delivery-1",
        "claim_generation": 2,
    }))
    .expect("ack input");
    assert_eq!(ack.claim_generation, 2);
    let send = serde_json::from_value::<McpMessageSendRequest>(json!({
        "thread_id": "thread-1",
        "recipients": ["principal-1"],
        "kind": "note",
        "body": "inert text",
        "idempotency_key": "key-1",
        "parent_message_id": null,
    }))
    .expect("send input");
    assert_eq!(send.recipients, vec![BusPrincipalId("principal-1".to_owned())]);
    assert!(
        serde_json::from_value::<McpInboxListRequest>(json!({
            "after_seq": 0, "limit": 4, "recipient": "other",
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<McpInboxReadRequest>(json!({
            "delivery_id": "delivery-1", "recipient": "other",
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<McpInboxAckRequest>(json!({
            "delivery_id": "delivery-1", "claim_generation": 2, "sender": "other",
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<McpMessageSendRequest>(json!({
            "thread_id": "thread-1",
            "recipients": ["principal-1"],
            "kind": "note",
            "body": "inert text",
            "idempotency_key": "key-1",
            "parent_message_id": null,
            "sender": "other",
        }))
        .is_err()
    );
}

#[test]
fn wake_prompt_passes_the_run_text_check() {
    let prompt = BusMcpTool::wake_prompt();
    assert!(BusMcpTool::ALL.len() >= 4);
    assert!(BusMcpTool::ALL.iter().all(|tool| prompt.contains(tool.name())));
    BoundedText::new(prompt).expect("wake prompt is accepted as run text");
}
