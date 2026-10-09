import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type { RepositoryPrInsightsState } from '@/types/generated/bindings'

export async function getRepositoryPrInsights(repoPath: string): Promise<RepositoryPrInsightsState> {
  try {
    return unwrapIpc(await commands.getRepositoryPrInsights(repoPath))
  } catch (error) {
    if (error instanceof IpcApiError) throw error
    if (typeof error === 'object' && error !== null && 'code' in error && 'message' in error) throw error
    return { kind: 'unavailable', reason: 'remoteSession' }
  }
}
