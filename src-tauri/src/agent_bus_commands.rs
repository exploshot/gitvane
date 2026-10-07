use crate::error::IpcError;
use shared_errors::{AgentBusRejection, Error};
use shared_types::AgentRunId;
use shared_types::agent_bus::{
    BusChanged, BusConversationPage, BusDelivery, BusDeliveryId, BusMailbox, BusMessage, BusPage,
    BusPageRequest, BusPrincipalId, BusReceipt, BusReviewBridge, BusSubscription, MailboxMode,
    SendBusMessageRequest,
};
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_runs::RunServices;

const BUS_RETENTION_SHUTDOWN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

pub struct BusRetentionTask {
    handle: tauri::async_runtime::JoinHandle<()>,
    stop: tokio::sync::watch::Sender<bool>,
}

impl BusRetentionTask {
    pub fn new(
        handle: tauri::async_runtime::JoinHandle<()>,
        stop: tokio::sync::watch::Sender<bool>,
    ) -> Self {
        Self { handle, stop }
    }

    pub async fn stop(mut self) {
        if let Err(error) = self.stop.send(true) {
            eprintln!("agent bus retention cancellation failed: {error}");
        }
        match tokio::time::timeout(BUS_RETENTION_SHUTDOWN_DEADLINE, &mut self.handle).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("agent bus retention task failed: {error}"),
            Err(error) => {
                eprintln!("agent bus retention shutdown timed out: {error}");
                self.handle.abort();
            }
        }
    }
}

fn denied<T>() -> Result<T, IpcError> {
    Err(Error::AgentBus { reason: AgentBusRejection::GrantDenied }.into())
}

fn gui_principal(
    state: &BusService,
    requested: &BusPrincipalId,
) -> Result<BusPrincipalId, IpcError> {
    let human = state.gui_human()?;
    if &human != requested {
        return denied();
    }
    Ok(human)
}

#[tauri::command]
#[specta::specta]
pub async fn get_gui_bus_principal(
    state: State<'_, BusService>,
) -> Result<BusPrincipalId, IpcError> {
    Ok(state.gui_human()?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_bus_mailbox_mode(state: State<'_, BusService>) -> Result<MailboxMode, IpcError> {
    Ok(state.gui_mailbox_mode().await?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_bus_mailboxes(
    run_id: AgentRunId,
    state: State<'_, BusService>,
    runs: State<'_, Arc<RunServices>>,
) -> Result<Vec<BusMailbox>, IpcError> {
    Ok(runs.get_run_bus_mailboxes(state.inner().clone(), run_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn set_agent_bus_mailbox_mode(
    run_id: AgentRunId,
    principal_id: BusPrincipalId,
    mode: MailboxMode,
    state: State<'_, BusService>,
    runs: State<'_, Arc<RunServices>>,
) -> Result<(), IpcError> {
    Ok(runs.set_run_bus_mailbox_mode(state.inner().clone(), run_id, principal_id, mode).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn list_agent_bus_held_deliveries(
    run_id: AgentRunId,
    request: BusPageRequest,
    state: State<'_, BusService>,
    runs: State<'_, Arc<RunServices>>,
) -> Result<BusPage, IpcError> {
    Ok(runs.held_run_bus_page(&state, run_id, request).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn release_agent_bus_held_delivery(
    run_id: AgentRunId,
    principal_id: BusPrincipalId,
    delivery_id: BusDeliveryId,
    state: State<'_, BusService>,
    runs: State<'_, Arc<RunServices>>,
) -> Result<(), IpcError> {
    let released = runs
        .release_held_run_bus_delivery(state.inner().clone(), run_id, principal_id, delivery_id)
        .await?;
    if released {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference }.into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn bridge_review_bus_comment(
    review_ref: String,
    comment_id: String,
    body: String,
    state: State<'_, BusService>,
) -> Result<BusReviewBridge, IpcError> {
    Ok(state.bridge_review_comment(review_ref, comment_id, body).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn send_bus_message(
    request: SendBusMessageRequest,
    state: State<'_, BusService>,
) -> Result<BusMessage, IpcError> {
    Ok(state.send_gui(request).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn list_bus_inbox(
    request: BusPageRequest,
    state: State<'_, BusService>,
) -> Result<BusConversationPage, IpcError> {
    Ok(state.gui_conversation_page(request).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn read_bus_message(
    delivery_id: BusDeliveryId,
    state: State<'_, BusService>,
) -> Result<BusDelivery, IpcError> {
    Ok(state.read_gui_delivery(delivery_id).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn acknowledge_bus_delivery(
    delivery_id: BusDeliveryId,
    claim_generation: u64,
    state: State<'_, BusService>,
) -> Result<BusReceipt, IpcError> {
    Ok(state.ack_gui_delivery(delivery_id, claim_generation).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn set_bus_mailbox_mode(
    principal_id: BusPrincipalId,
    mode: MailboxMode,
    state: State<'_, BusService>,
) -> Result<(), IpcError> {
    let human = gui_principal(&state, &principal_id)?;
    Ok(state.set_mailbox_mode_by_human(human, principal_id, mode).await?)
}

#[tauri::command]
#[specta::specta]
pub async fn release_held_bus_delivery(
    delivery_id: BusDeliveryId,
    state: State<'_, BusService>,
) -> Result<(), IpcError> {
    let released = state.release_held_by_human(state.gui_human()?, delivery_id).await?;
    if released {
        Ok(())
    } else {
        Err(Error::AgentBus { reason: AgentBusRejection::InvalidReference }.into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn subscribe_bus_changes(
    recipient: BusPrincipalId,
    after_seq: i64,
    output: Channel<BusChanged>,
    state: State<'_, BusService>,
) -> Result<BusSubscription, IpcError> {
    let recipient = gui_principal(&state, &recipient)?;
    let (subscription, mut changes, mut stopped) =
        state.subscribe_recipient(recipient, after_seq)?;
    let service = state.inner().clone();
    let subscription_id = subscription.subscription_id;
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                changed = changes.changed() => {
                    if changed.is_err() || output.send(BusChanged { revision: *changes.borrow_and_update() }).is_err() {
                        break;
                    }
                }
                changed = stopped.changed() => {
                    if changed.is_err() || *stopped.borrow_and_update() {
                        break;
                    }
                }
            }
        }
        if let Err(error) = service.finish_subscription(subscription_id) {
            eprintln!("agent bus subscription cleanup unavailable: {error}");
        }
    });
    Ok(subscription)
}

#[tauri::command]
#[specta::specta]
pub async fn unsubscribe_bus_changes(
    subscription_id: u64,
    state: State<'_, BusService>,
) -> Result<(), IpcError> {
    state.unsubscribe(subscription_id)?;
    Ok(())
}
