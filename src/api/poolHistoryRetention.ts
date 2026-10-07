import { commands } from '@/types/generated/bindings'
import type {
  PoolHistoryRetentionOutcome, PoolHistoryRetentionSettings,
} from '@/types/generated/bindings'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'

export class PoolHistoryRetentionApiError extends IpcApiError {}

export async function getPoolHistoryRetention(): Promise<PoolHistoryRetentionSettings> {
  return unwrapIpc(await commands.getPoolHistoryRetention(), PoolHistoryRetentionApiError)
}

export async function setPoolHistoryRetention(
  settings: PoolHistoryRetentionSettings,
): Promise<PoolHistoryRetentionOutcome> {
  return unwrapIpc(await commands.setPoolHistoryRetention(settings), PoolHistoryRetentionApiError)
}
