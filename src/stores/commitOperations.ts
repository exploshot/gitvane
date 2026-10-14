import { defineStore } from 'pinia'

import { commands } from '@/api/ipcCommands'
import { COMMIT_ACTION_COPY } from '@/constants/commitActions'
import { REPOSITORY_COMMAND_COPY } from '@/constants/repositoryCommands'
import { isRecord } from '@/composables/validation'
import { errorMessage } from '@/utils/ipcError'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, Result } from '@/types/generated/bindings'

type CommitOperationResult = { status: 'ok' } | { status: 'error'; error: string } | { status: 'stale' }

export const useCommitOperationsStore = defineStore('commitOperations', {
  actions: {
    publishFailure(repo: string | null, message: string): CommitOperationResult {
      useMessagesStore().add({ key: `${repo}:${message}`, severity: 'error', source: COMMIT_ACTION_COPY.failed, text: message })
      return { status: 'error', error: message }
    },
    succeed(message: string): CommitOperationResult {
      useMessagesStore().add({ key: `commit-action:${message}`, severity: 'info', source: COMMIT_ACTION_COPY.outcomeTitle, text: message })
      return { status: 'ok' }
    },
    async run<T>(repo: string, operation: (repo: string) => Promise<Result<T, IpcError>>,
      succeeded: (value: T) => string, refresh: () => Promise<void>, current: () => boolean,
      refreshAfterError: boolean): Promise<CommitOperationResult> {
      let failure: CommitOperationResult | null = null
      try {
        const result = await operation(repo)
        if (!current()) return { status: 'stale' }
        if (result.status === 'error') {
          failure = this.publishFailure(repo, result.error.message)
          if (refreshAfterError && (result.error.code === 'worktree' || result.error.code === 'worktree_rollback_failed')) await refresh()
          return failure
        }
        const outcome = this.succeed(succeeded(result.data))
        await refresh()
        return outcome
      } catch (reason: unknown) {
        if (!current()) return { status: 'stale' }
        if (failure !== null) return failure
        return this.publishFailure(repo, errorMessage(reason, COMMIT_ACTION_COPY.failed))
      }
    },
    async copyPatch(repo: string, oid: string, current: () => boolean): Promise<CommitOperationResult> {
      try {
        const result = await commands.createPatchFromCommit(repo, oid)
        if (!current()) return { status: 'stale' }
        if (result.status === 'error') return this.publishFailure(repo, result.error.message)
        await navigator.clipboard.writeText(result.data)
        if (!current()) return { status: 'stale' }
        return this.succeed(COMMIT_ACTION_COPY.outcomes.patchCopied)
      } catch (reason: unknown) {
        if (!current()) return { status: 'stale' }
        return this.publishFailure(repo, errorMessage(reason, COMMIT_ACTION_COPY.failed))
      }
    },
    canCommitStaged(repo: string | null, stagedCount: number, amend: boolean): boolean {
      if (amend || stagedCount > 0) return true
      useMessagesStore().add({ key: `${repo}:commit-empty`, severity: 'error',
        source: REPOSITORY_COMMAND_COPY.commit, text: REPOSITORY_COMMAND_COPY.invalidInput })
      return false
    },
    async commit(repo: string, request: Parameters<typeof commands.createCommit>[1], amend: boolean,
      onCommitted: ((oid: string) => void) | undefined, current: () => boolean,
      validOid: (value: unknown) => value is string) {
      try {
        const result = await (amend ? commands.amendCommit(repo, request) : commands.createCommit(repo, request))
        if (result.status === 'error') {
          if (current()) this.publishFailure(repo, result.error.message)
          return result
        }
        if (!isRecord(result.data) || !validOid(result.data.commitOid)) return result
        onCommitted?.(result.data.commitOid)
        if (!current()) return result
        for (const output of [result.data.stdout, result.data.stderr]) {
          if (typeof output !== 'string') continue
          const text = output.trim()
          if (text) useMessagesStore().add({ key: `${repo}:hook:${text}`,
            severity: 'warning', source: REPOSITORY_COMMAND_COPY.commit, text })
        }
        return result
      } catch (reason: unknown) {
        if (current()) this.publishFailure(repo, errorMessage(reason, COMMIT_ACTION_COPY.failed))
        throw reason
      }
    },
  },
})
