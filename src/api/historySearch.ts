import { commands } from '@/api/ipcCommands'
import type { Superseded } from '@/utils/superseded'
import type { HistorySearchOutcome, HistorySearchRequest, IpcError, JobId, Result } from '@/types/generated/bindings'

export function searchHistory(repoPath: string, request: HistorySearchRequest, job: JobId): Promise<Result<HistorySearchOutcome, IpcError> | Superseded> {
  return commands.searchHistory(repoPath, request, job)
}
