use ngg::agent_bus_commands;
use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{AgentBusRejection, Error};
use shared_types::agent_bus::{
    BusDeliveryId, BusMessageKind, BusPageRequest, BusPrincipalId, BusThreadId, MailboxMode,
    SendBusMessageRequest,
};
use tauri::Manager;
use tauri::ipc::Channel;
use workspace_runtime::agent_bus::BusService;

fn assert_unavailable<T>(result: Result<T, IpcError>) {
    let error = match result {
        Ok(_) => panic!("bus command accepted before runtime exists"),
        Err(error) => error,
    };
    assert_eq!(error.code, IpcErrorCode::AgentBusStorageUnavailable);
    assert!(error.refusal.expect("typed refusal").matches_code("agent_bus_storage_unavailable"));
}

#[test]
fn bus_rejection_maps_to_ipc() {
    use AgentBusRejection as Reason;
    let cases = [
        (Reason::UnknownPrincipal, IpcErrorCode::AgentBusUnknownPrincipal),
        (Reason::UnknownThread, IpcErrorCode::AgentBusUnknownThread),
        (Reason::GrantDenied, IpcErrorCode::AgentBusGrantDenied),
        (Reason::MailboxRefused, IpcErrorCode::AgentBusMailboxRefused),
        (Reason::MailboxHeld, IpcErrorCode::AgentBusMailboxHeld),
        (Reason::QueueFull, IpcErrorCode::AgentBusQueueFull),
        (Reason::DuplicateKeyConflict, IpcErrorCode::AgentBusDuplicateKeyConflict),
        (Reason::BodyTooLarge, IpcErrorCode::AgentBusBodyTooLarge),
        (Reason::InvalidBody, IpcErrorCode::AgentBusInvalidBody),
        (Reason::InvalidReference, IpcErrorCode::AgentBusInvalidReference),
        (Reason::RateLimited, IpcErrorCode::AgentBusRateLimited),
        (Reason::HopLimit, IpcErrorCode::AgentBusHopLimit),
        (Reason::LeaseLost, IpcErrorCode::AgentBusLeaseLost),
        (Reason::ClaimExpired, IpcErrorCode::AgentBusClaimExpired),
        (Reason::ClockRegression, IpcErrorCode::AgentBusClockRegression),
        (Reason::CursorExpired, IpcErrorCode::AgentBusCursorExpired),
        (Reason::StorageUnavailable, IpcErrorCode::AgentBusStorageUnavailable),
        (Reason::NetworkMountRefused, IpcErrorCode::AgentBusNetworkMountRefused),
        (Reason::GuiOwnerBusy, IpcErrorCode::AgentBusGuiOwnerBusy),
    ];
    let mapped =
        shared_errors::ERROR_CODES.iter().filter(|code| code.starts_with("agent_bus_")).count();
    assert!(!cases.is_empty());
    assert!(mapped > 0);
    assert_eq!(cases.len(), mapped);
    for (reason, expected) in cases {
        let source = Error::AgentBus { reason };
        let code = source.code();
        let ipc = IpcError::from(source);
        assert_eq!(ipc.code, expected);
        assert_eq!(serde_json::to_value(ipc.code).expect("serialize code").as_str(), Some(code));
        assert!(ipc.refusal.expect("typed bus refusal").matches_code(code));
    }
}

#[tokio::test]
async fn registered_bus_commands_refuse_until_runtime_exists() {
    let app = tauri::test::mock_app();
    assert!(app.manage(BusService::default()));
    let state = app.state::<BusService>();
    let principal = BusPrincipalId("principal-1".to_owned());
    let delivery_id = BusDeliveryId("delivery-1".to_owned());
    assert_unavailable(
        agent_bus_commands::send_bus_message(
            SendBusMessageRequest {
                thread_id: BusThreadId("thread-1".to_owned()),
                recipients: vec![principal.clone()],
                kind: BusMessageKind::Note,
                body: "inert text".to_owned(),
                idempotency_key: "key-1".to_owned(),
                parent_message_id: None,
            },
            state.clone(),
        )
        .await,
    );
    assert_unavailable(
        agent_bus_commands::list_bus_inbox(
            BusPageRequest { recipient: principal.clone(), after_seq: 0, limit: 1 },
            state.clone(),
        )
        .await,
    );
    assert_unavailable(
        agent_bus_commands::read_bus_message(delivery_id.clone(), state.clone()).await,
    );
    assert_unavailable(
        agent_bus_commands::acknowledge_bus_delivery(delivery_id.clone(), 1, state.clone()).await,
    );
    assert_unavailable(
        agent_bus_commands::set_bus_mailbox_mode(
            principal.clone(),
            MailboxMode::Hold,
            state.clone(),
        )
        .await,
    );
    assert_unavailable(
        agent_bus_commands::release_held_bus_delivery(delivery_id, state.clone()).await,
    );
    let channel = Channel::new(|_| Ok(()));
    assert_unavailable(
        agent_bus_commands::subscribe_bus_changes(principal, 0, channel, state.clone()).await,
    );
    assert_unavailable(agent_bus_commands::unsubscribe_bus_changes(1, state).await);
}
