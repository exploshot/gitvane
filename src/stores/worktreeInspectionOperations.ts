import { defineStore } from 'pinia'
import { watch } from 'vue'

import { commands, commandsForOwner } from '@/api/ipcCommands'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { WORKTREE_MISSING_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { DiffTarget, IpcError } from '@/types/generated/bindings'

interface InspectionFailureState {
  repository: string | null
  path: string | null
  error: IpcError | null
  loading: boolean
}

export const useWorktreeInspectionOperationsStore = defineStore('worktreeInspectionOperations', () => {
  const messages = useMessagesStore()
  const backgroundTasks = useBackgroundTasksStore()

  function observeFailure(source: () => InspectionFailureState): () => void {
    return watch(source, ({ repository, path, error, loading }) => {
      if (error === null || path === null || loading || WORKTREE_MISSING_ERROR_CODES.has(error.code)) return
      reportFailure(repository, path, error)
    }, { flush: 'sync' })
  }

  function reportFailure(repository: string | null, path: string, error: IpcError): void {
    const subject = JSON.stringify([repository, path, error.code])
    messages.add({ key: `worktree-inspection:${subject}`,
      identity: { kind: 'worktree-inspection', subject },
      failure: { kind: 'worktree-inspection', code: error.code, repository },
      severity: 'error', source: WORKTREE_COPY.heading, text: error.message })
  }

  function failDeferredState(repository: string, path: string, error: IpcError): void {
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
      subject: path, identityKey: JSON.stringify([repository, path]) },
    error.message, null, false, error.code)
    reportFailure(repository, path, error)
  }

  function listDiffFiles(path: string, target: DiffTarget, owner: object) {
    return commandsForOwner(owner).listDiffFiles(path, target, null)
  }

  function getDiffFile(path: string, target: DiffTarget, filePath: string, owner: object) {
    return commandsForOwner(owner).getDiffFile(path, target, filePath, null)
  }

  async function getWorktreeState(repository: string, operationPath: string, path: string,
    current: () => boolean) {
    const result = await commands.getWorktreeState(operationPath, path)
    if (current() && result.status === 'error' && WORKTREE_MISSING_ERROR_CODES.has(result.error.code)) {
      failDeferredState(repository, path, result.error)
    }
    return result
  }

  return { observeFailure, listDiffFiles, getDiffFile, getWorktreeState }
})
