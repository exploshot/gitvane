import { defineStore } from 'pinia'

import { commands, commandsForOwner } from '@/api/ipcCommands'
import { WORKTREE_COPY, WORKTREE_INSPECTION_MESSAGE_IDENTITY } from '@/constants/worktrees'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { WORKTREE_MISSING_ERROR_CODES } from '@/constants/repositoryRefresh'
import { isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import type { WorktreeRow } from '@/composables/useWorktrees'
import { isDiffFileSummaryArray } from '@/composables/useDiffFileStats'
import { validateDiffFiles } from '@/composables/useDiffValidation'
import { diffFilePath } from '@/composables/useDiffStats'
import { isSuperseded } from '@/utils/superseded'
import { isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { DiffTarget, IpcError } from '@/types/generated/bindings'

export const useWorktreeInspectionOperationsStore = defineStore('worktreeInspectionOperations', () => {
  const messages = useMessagesStore()
  const backgroundTasks = useBackgroundTasksStore()

  function reportFailure(repository: string | null, path: string, error: IpcError, includeMissing = false, once = false,
    retry?: { available: () => boolean; run: () => Promise<void> }): void {
    if ((!includeMissing && WORKTREE_MISSING_ERROR_CODES.has(error.code))
      || isNonFailureOperation(error) || isTransientBusy(error)) return
    const subject = WORKTREE_INSPECTION_MESSAGE_IDENTITY.subject(repository, path, error.code)
    const key = WORKTREE_INSPECTION_MESSAGE_IDENTITY.key(subject)
    if (once && messages.items.some(item => item.key === key && item.text === error.message)) return
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
      subject: path, identityKey: JSON.stringify([repository, path]) },
    error.message, null, false, error.code)
    messages.add({ key,
      identity: { kind: WORKTREE_INSPECTION_MESSAGE_IDENTITY.kind, subject },
      failure: { kind: WORKTREE_INSPECTION_MESSAGE_IDENTITY.kind, code: error.code, repository },
      severity: 'error', source: WORKTREE_COPY.heading, text: error.message,
      action: retry === undefined ? undefined : { label: WORKTREE_COPY.refresh,
        identity: JSON.stringify([repository, path]),
        disabled: () => !retry.available(), run: async () => { if (retry.available()) await retry.run() } } })
  }

  function resolveFailure(repository: string | null, path: string): void {
    const prefix = JSON.stringify([repository, path]).slice(0, -1)
    for (const message of messages.items) {
      if (message.identity.kind === WORKTREE_INSPECTION_MESSAGE_IDENTITY.kind
        && message.identity.subject.startsWith(prefix)) messages.dismiss(message.id)
    }
    backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: repository,
      subject: path, identityKey: JSON.stringify([repository, path]) })
  }

  function availablePath(repository: string | null, path: string, operationPath: string | null) {
    if (operationPath !== null) return { status: 'ok', data: operationPath } as const
    const error: IpcError = { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
    reportFailure(repository, path, error, false, true)
    return { status: 'error', error } as const
  }

  function readableRow(repository: string | null, path: string, row: WorktreeRow | undefined): IpcError | null {
    if (row !== undefined && row.state !== null && row.error === null
      && !row.state.worktree.prunable && row.state.worktree.unavailableReason == null) return null
    const error: IpcError = row?.error ?? { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
    reportFailure(repository, path, error)
    return error
  }

  async function listDiffFiles(repository: string | null, path: string, target: DiffTarget,
    owner: object, current: () => boolean) {
    try {
      const result = await retryTransientRead(() => commandsForOwner(owner).listDiffFiles(path, target, null))
      if (!current() || isSuperseded(result)) return result
      if (result.status === 'error') reportFailure(repository, path, result.error)
      else if (!isDiffFileSummaryArray(result.data)) {
        const error: IpcError = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }
        reportFailure(repository, path, error)
        return { status: 'error', error } as const
      }
      else resolveFailure(repository, path)
      return result
    } catch (reason: unknown) {
      if (current()) reportFailure(repository, path, worktreeError(reason))
      throw reason
    }
  }

  async function getDiffFile(repository: string | null, path: string, target: DiffTarget,
    filePath: string, owner: object, current: () => boolean) {
    try {
      const result = await retryTransientRead(() => commandsForOwner(owner).getDiffFile(path, target, filePath, null))
      if (current() && result.status === 'error' && !isNonFailureOperation(result.error)) {
        const failure = { ...result.error, message: WORKBENCH_COPY.fileDiffError(filePath, result.error.message) }
        reportFailure(repository, path, failure)
        return { status: 'error', error: failure } as const
      }
      if (current() && result.status === 'ok') {
        const valid = await validateDiffFiles([result.data], current)
        if (current() && (!valid || diffFilePath(result.data) !== filePath)) {
          const error: IpcError = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }
          reportFailure(repository, path, error)
          return { status: 'error', error } as const
        }
        if (current()) resolveFailure(repository, path)
      }
      return result
    } catch (reason: unknown) {
      if (current() && !isNonFailureOperation(reason)) {
        const failure = worktreeError(reason)
        reportFailure(repository, path, { ...failure, message: WORKBENCH_COPY.fileDiffError(filePath, failure.message) })
      }
      throw reason
    }
  }

  async function getWorktreeState(repository: string, operationPath: string, path: string,
    current: () => boolean, retry: () => Promise<void>) {
    const recovery = { available: current, run: retry }
    try {
      const result = await retryTransientRead(() => commands.getWorktreeState(operationPath, path))
      if (!current()) return result
      if (result.status === 'error') {
        if (WORKTREE_MISSING_ERROR_CODES.has(result.error.code)) reportFailure(repository, path, result.error, true, false, recovery)
        else reportFailure(repository, path, result.error, false, false, recovery)
      } else if (!isWorktreeState(result.data) || result.data.worktree.path !== path) {
        const error: IpcError = { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
        reportFailure(repository, path, error, true, false, recovery)
        return { status: 'error', error }
      } else resolveFailure(repository, path)
      return result
    } catch (reason: unknown) {
      if (current()) {
        const error = worktreeError(reason)
        if (WORKTREE_MISSING_ERROR_CODES.has(error.code)) reportFailure(repository, path, error, true, false, recovery)
        else reportFailure(repository, path, error, false, false, recovery)
      }
      throw reason
    }
  }

  return { availablePath, readableRow, listDiffFiles, getDiffFile, getWorktreeState }
})
