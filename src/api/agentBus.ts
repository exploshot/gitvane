import { Channel } from '@tauri-apps/api/core'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { AGENT_BUS_RECENT_SEQUENCE } from '@/constants/agentBus'
import { commands } from '@/types/generated/bindings'
import type {
  AgentRunId, BusChanged, BusConversationPage, BusDeliveryId, BusMailbox, BusMessage, BusPage, BusPageRequest,
  BusPrincipalId, BusReviewBridge, BusSubscription, MailboxMode, SendBusMessageRequest,
} from '@/types/generated/bindings'

export class AgentBusApiError extends IpcApiError {}

export async function getGuiBusPrincipal(): Promise<BusPrincipalId> {
  return unwrapIpc(await commands.getGuiBusPrincipal(), AgentBusApiError)
}

export async function getBusMailboxMode(): Promise<MailboxMode> {
  return unwrapIpc(await commands.getBusMailboxMode(), AgentBusApiError)
}

export async function getAgentBusMailboxes(runId: AgentRunId): Promise<BusMailbox[]> {
  return unwrapIpc(await commands.getAgentBusMailboxes(runId), AgentBusApiError)
}

export async function setAgentBusMailboxMode(runId: AgentRunId, principalId: BusPrincipalId, mode: MailboxMode): Promise<void> {
  unwrapIpc(await commands.setAgentBusMailboxMode(runId, principalId, mode), AgentBusApiError)
}

export async function listAgentBusHeldDeliveries(runId: AgentRunId, request: BusPageRequest): Promise<BusPage> {
  return unwrapIpc(await commands.listAgentBusHeldDeliveries(runId, request), AgentBusApiError)
}

export async function releaseAgentBusHeldDelivery(runId: AgentRunId, principalId: BusPrincipalId, deliveryId: BusDeliveryId): Promise<void> {
  unwrapIpc(await commands.releaseAgentBusHeldDelivery(runId, principalId, deliveryId), AgentBusApiError)
}

export async function bridgeReviewBusComment(reviewRef: string, commentId: string, body: string): Promise<BusReviewBridge> {
  return unwrapIpc(await commands.bridgeReviewBusComment(reviewRef, commentId, body), AgentBusApiError)
}

export async function listBusInbox(request: BusPageRequest): Promise<BusConversationPage> {
  return unwrapIpc(await commands.listBusInbox(request), AgentBusApiError)
}

export async function listRecentBusInbox(recipient: BusPrincipalId, limit: number): Promise<BusConversationPage> {
  return listBusInbox({ recipient, afterSeq: AGENT_BUS_RECENT_SEQUENCE, limit })
}

export async function sendBusMessage(request: SendBusMessageRequest): Promise<BusMessage> {
  return unwrapIpc(await commands.sendBusMessage(request), AgentBusApiError)
}

export async function setBusMailboxMode(principalId: BusPrincipalId, mode: MailboxMode): Promise<void> {
  unwrapIpc(await commands.setBusMailboxMode(principalId, mode), AgentBusApiError)
}

export async function releaseHeldBusDelivery(deliveryId: BusDeliveryId): Promise<void> {
  unwrapIpc(await commands.releaseHeldBusDelivery(deliveryId), AgentBusApiError)
}

export async function subscribeBusChanges(
  recipient: BusPrincipalId,
  afterSeq: number,
  onChange: (event: BusChanged) => void,
): Promise<() => Promise<void>> {
  const channel = new Channel<BusChanged>()
  let active = true
  channel.onmessage = event => { if (active) onChange(event) }
  const subscription: BusSubscription = unwrapIpc(
    await commands.subscribeBusChanges(recipient, afterSeq, channel), AgentBusApiError,
  )
  return async () => {
    if (!active) return
    active = false
    unwrapIpc(await commands.unsubscribeBusChanges(subscription.subscriptionId), AgentBusApiError)
  }
}
