import { Channel } from '@tauri-apps/api/core'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  BusChanged, BusDelivery, BusDeliveryId, BusMessage, BusPage, BusPageRequest,
  BusPrincipalId, BusSubscription, MailboxMode, SendBusMessageRequest,
} from '@/types/generated/bindings'

export class AgentBusApiError extends IpcApiError {}

export async function listBusInbox(request: BusPageRequest): Promise<BusPage> {
  return unwrapIpc(await commands.listBusInbox(request), AgentBusApiError)
}

export async function readBusMessage(deliveryId: BusDeliveryId): Promise<BusDelivery> {
  return unwrapIpc(await commands.readBusMessage(deliveryId), AgentBusApiError)
}

export async function sendBusMessage(request: SendBusMessageRequest): Promise<BusMessage> {
  return unwrapIpc(await commands.sendBusMessage(request), AgentBusApiError)
}

export async function setBusMailboxMode(principalId: BusPrincipalId, mode: MailboxMode): Promise<void> {
  unwrapIpc(await commands.setBusMailboxMode(principalId, mode), AgentBusApiError)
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
