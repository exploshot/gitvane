import { commands } from '@/types/generated/bindings'
import type { PoolHistoryRetentionSettings } from '@/types/generated/bindings'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'

export class PoolHistoryRetentionApiError extends IpcApiError {}

export async function getPoolHistoryRetention(): Promise<PoolHistoryRetentionSettings> {
  return unwrapIpc(await commands.getPoolHistoryRetention(), PoolHistoryRetentionApiError)
}

export async function setPoolHistoryRetention(
  settings: PoolHistoryRetentionSettings,
): Promise<PoolHistoryRetentionSettings> {
  return unwrapIpc(await commands.setPoolHistoryRetention(JSON.stringify(settings)), PoolHistoryRetentionApiError)
}
