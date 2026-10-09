import { commands } from '@/types/generated/bindings'
import type { RepositoryPrInsightsState } from '@/types/generated/bindings'

export async function getRepositoryPrInsights(repoPath: string): Promise<RepositoryPrInsightsState> {
  try {
    return await commands.getRepositoryPrInsights(repoPath)
  } catch {
    return { kind: 'unavailable', reason: 'remoteSession' }
  }
}
