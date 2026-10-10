import { unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type { RepositoryPrInsightsState } from '@/types/generated/bindings'

export async function getRepositoryPrInsights(repoPath: string): Promise<RepositoryPrInsightsState> {
  return unwrapIpc(await commands.getRepositoryPrInsights(repoPath))
}
