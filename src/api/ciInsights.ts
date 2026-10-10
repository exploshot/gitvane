import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type { CiInsights, ProviderRepository } from '@/types/generated/bindings'

export class CiInsightsApiError extends IpcApiError {}

export async function getCiInsights(repository: ProviderRepository, number: number): Promise<CiInsights> {
  return unwrapIpc(await commands.getCiInsights(repository, number), CiInsightsApiError)
}
