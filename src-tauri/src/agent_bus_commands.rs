use crate::error::IpcError;
use shared_errors::{AgentBusRejection, Error};
use shared_types::agent_bus::{
    BusChanged, BusDelivery, BusDeliveryId, BusMessage, BusPage, BusPageRequest, BusPrincipalId,
    BusReceipt, BusSubscription, MailboxMode, SendBusMessageRequest,
};
use tauri::State;
use tauri::ipc::Channel;
use workspace_runtime::agent_bus::BusService;

fn unavailable<T>() -> Result<T, IpcError> {
    Err(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable }.into())
}

#[tauri::command]
#[specta::specta]
pub async fn send_bus_message(
    request: SendBusMessageRequest,
    state: State<'_, BusService>,
) -> Result<BusMessage, IpcError> {
    let _ = (request, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn list_bus_inbox(
    request: BusPageRequest,
    state: State<'_, BusService>,
) -> Result<BusPage, IpcError> {
    let _ = (request, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn read_bus_message(
    delivery_id: BusDeliveryId,
    state: State<'_, BusService>,
) -> Result<BusDelivery, IpcError> {
    let _ = (delivery_id, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn acknowledge_bus_delivery(
    delivery_id: BusDeliveryId,
    claim_generation: u64,
    state: State<'_, BusService>,
) -> Result<BusReceipt, IpcError> {
    let _ = (delivery_id, claim_generation, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn set_bus_mailbox_mode(
    principal_id: BusPrincipalId,
    mode: MailboxMode,
    state: State<'_, BusService>,
) -> Result<(), IpcError> {
    let _ = (principal_id, mode, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn release_held_bus_delivery(
    delivery_id: BusDeliveryId,
    state: State<'_, BusService>,
) -> Result<(), IpcError> {
    let _ = (delivery_id, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn subscribe_bus_changes(
    recipient: BusPrincipalId,
    after_seq: i64,
    output: Channel<BusChanged>,
    state: State<'_, BusService>,
) -> Result<BusSubscription, IpcError> {
    let _ = (recipient, after_seq, output, state);
    unavailable()
}

#[tauri::command]
#[specta::specta]
pub async fn unsubscribe_bus_changes(
    subscription_id: u64,
    state: State<'_, BusService>,
) -> Result<(), IpcError> {
    let _ = (subscription_id, state);
    unavailable()
}
