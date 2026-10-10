import { commands } from '@/types/generated/bindings'
import type { HistorySearchOutcome, HistorySearchRequest, IpcError, JobId, Result } from '@/types/generated/bindings'

export function searchHistory(repoPath: string, request: HistorySearchRequest, job: JobId): Promise<Result<HistorySearchOutcome, IpcError>> {
  return commands.searchHistory(repoPath, request, job)
}
