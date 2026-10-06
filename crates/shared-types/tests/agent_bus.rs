use serde_json::json;
use shared_errors::{AgentBusRejection, Error};
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusAddress, BusDelivery, BusDeliveryId, BusMcpTool, BusMcpToolRegistrar, BusMessage,
    BusMessageId, BusMessageKind, BusPage, BusPrincipalId, BusReceipt, BusThreadId,
    INBOX_ACK_TOOL_NAME, INBOX_LIST_TOOL_NAME, INBOX_READ_TOOL_NAME, MESSAGE_SEND_TOOL_NAME,
    McpInboxAckRequest, McpInboxListRequest, McpInboxReadRequest, McpMessageSendRequest,
    McpMessageSendResponse, SendBusMessageRequest,
};
use shared_types::ipc_refusal::{IpcAgentBusRefusal, IpcRefusal, refusal};

const RUN_HEX: &str = "0123456789abcdef0123456789abcdef";

struct RecordedBusTools(Vec<(&'static str, &'static str, &'static str)>);

impl BusMcpToolRegistrar for RecordedBusTools {
    fn register<
        Request: serde::de::DeserializeOwned + specta::Type,
        Response: serde::Serialize + specta::Type,
    >(
        &mut self,
        name: &'static str,
    ) {
        self.0.push((name, std::any::type_name::<Request>(), std::any::type_name::<Response>()));
    }
}

#[test]
fn mcp_tool_registry_pairs_each_name_with_its_request_and_result() {
    assert_eq!(BusMcpTool::ALL.len(), 4);
    let mut registry = RecordedBusTools(Vec::new());
    for tool in BusMcpTool::ALL {
        tool.register(&mut registry);
    }
    assert_eq!(registry.0.len(), BusMcpTool::ALL.len());
    assert_eq!(
        registry.0,
        [
            (
                INBOX_LIST_TOOL_NAME,
                std::any::type_name::<McpInboxListRequest>(),
                std::any::type_name::<BusPage>(),
            ),
            (
                INBOX_READ_TOOL_NAME,
                std::any::type_name::<McpInboxReadRequest>(),
                std::any::type_name::<BusDelivery>(),
            ),
            (
                INBOX_ACK_TOOL_NAME,
                std::any::type_name::<McpInboxAckRequest>(),
                std::any::type_name::<BusReceipt>(),
            ),
            (
                MESSAGE_SEND_TOOL_NAME,
                std::any::type_name::<McpMessageSendRequest>(),
                std::any::type_name::<McpMessageSendResponse>(),
            ),
        ]
    );
}

#[test]
fn bus_id_round_trip() {
    let run_id = AgentRunId::try_from(RUN_HEX.to_owned()).expect("NGG-46 run identity");
    let principal = BusPrincipalId("principal-1".to_owned());
    let address = BusAddress { principal_id: principal.clone(), run_id: Some(run_id) };
    assert_eq!(serde_json::to_value(&principal).expect("serialize principal"), "principal-1");
    assert_eq!(
        serde_json::from_value::<BusAddress>(json!({
            "principalId": "principal-1",
            "runId": RUN_HEX,
        }))
        .expect("deserialize address"),
        address
    );
    assert_eq!(
        serde_json::from_value::<BusThreadId>(json!("thread-1")).expect("thread id"),
        BusThreadId("thread-1".to_owned())
    );
    assert_eq!(
        serde_json::from_value::<BusMessageId>(json!("message-1")).expect("message id"),
        BusMessageId("message-1".to_owned())
    );
    assert_eq!(
        serde_json::from_value::<BusDeliveryId>(json!("delivery-1")).expect("delivery id"),
        BusDeliveryId("delivery-1".to_owned())
    );
}

#[test]
fn bus_dto_rejects_unknown_kind() {
    let request = json!({
        "threadId": "thread-1",
        "recipients": ["principal-1"],
        "kind": "unknown",
        "body": "inert text",
        "idempotencyKey": "key-1",
        "parentMessageId": null,
    });
    assert!(serde_json::from_value::<SendBusMessageRequest>(request).is_err());
    assert!(serde_json::from_value::<BusMessageKind>(json!("unknown")).is_err());
}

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
fn bus_rejection_maps_to_ipc() {
    let capacity_error = Error::AgentBus { reason: AgentBusRejection::SubscriptionCapacity };
    let capacity_refusal = refusal(&capacity_error).expect("subscription capacity refusal");
    assert_eq!(
        capacity_refusal,
        IpcRefusal::AgentBus { reason: IpcAgentBusRefusal::SubscriptionCapacity }
    );
    assert!(capacity_refusal.matches_code(capacity_error.code()));
    assert_eq!(
        serde_json::to_value(capacity_refusal).expect("serialize subscription capacity refusal"),
        json!({"kind": "agentBus", "reason": "subscriptionCapacity"})
    );
    let error = Error::AgentBus { reason: AgentBusRejection::StorageUnavailable };
    let mapped = refusal(&error).expect("bus refusal");
    assert_eq!(mapped, IpcRefusal::AgentBus { reason: IpcAgentBusRefusal::StorageUnavailable });
    assert!(mapped.matches_code(error.code()));
    assert_eq!(
        serde_json::to_value(mapped).expect("serialize refusal"),
        json!({"kind": "agentBus", "reason": "storageUnavailable"})
    );
    let network_error = Error::AgentBus { reason: AgentBusRejection::NetworkMountRefused };
    let network_refusal = refusal(&network_error).expect("network mount refusal");
    assert_eq!(
        network_refusal,
        IpcRefusal::AgentBus { reason: IpcAgentBusRefusal::NetworkMountRefused }
    );
    assert!(network_refusal.matches_code(network_error.code()));
    assert_eq!(
        serde_json::to_value(network_refusal).expect("serialize network mount refusal"),
        json!({"kind": "agentBus", "reason": "networkMountRefused"})
    );
}
