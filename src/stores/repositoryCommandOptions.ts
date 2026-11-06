import { defineStore } from 'pinia'
import { ref } from 'vue'

import { commands } from '@/api/ipcCommands'
import { isRecord } from '@/composables/validation'
import { REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMMAND_OPTIONS_TASK_IDENTITY as identity } from '@/constants/repositoryCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { IpcError, RepositoryCommandOptions } from '@/types/generated/bindings'
import { isNonFailureOperation, isTransientBusy, retryTransientRead, toIpcError } from '@/utils/ipcError'

const PULL_POLICIES: readonly unknown[] = ['fastForwardOnly', 'merge', 'rebase']

function nullableString(value: unknown): value is string | null {
  return value === null || typeof value === 'string'
}

export function isRepositoryCommandOptions(value: unknown): value is RepositoryCommandOptions {
  return isRecord(value) && nullableString(value.fetchRemote) && typeof value.fetchPrune === 'boolean'
    && typeof value.fetchTags === 'boolean' && PULL_POLICIES.includes(value.pullPolicy)
    && nullableString(value.pushRemote)
}

export const useRepositoryCommandOptionsStore = defineStore('repositoryCommandOptions', () => {
  const byPath = ref<Record<string, RepositoryCommandOptions>>({})

  async function load(path: string, current: () => boolean): Promise<RepositoryCommandOptions | null> {
    const cached = byPath.value[path]
    if (cached !== undefined) return cached
    const tasks = useBackgroundTasksStore()
    const task = tasks.begin({ kind: 'component-progress', phase: 'running', repoPath: path,
      subject: copy.loadingOptions, identityKey: identity.read })
    let failure: IpcError | null = null
    try {
      const result = await retryTransientRead(() => commands.getRepositoryCommandOptions(path))
      if (!current()) { tasks.abandon(task); return null }
      if (result.status === 'ok' && isRepositoryCommandOptions(result.data)) {
        byPath.value[path] = result.data
        tasks.settle(task)
        return result.data
      }
      failure = result.status === 'error' ? result.error : { code: 'ipc', message: copy.optionsLoadFailed }
    } catch (reason: unknown) {
      if (!current()) { tasks.abandon(task); return null }
      failure = toIpcError(reason, copy.optionsLoadFailed)
    }
    if (!isNonFailureOperation(failure) && !isTransientBusy(failure)) {
      tasks.fail(task, copy.optionsLoadFailed, { available: current, run: () => { void load(path, current) } }, true, failure.code)
    } else tasks.abandon(task)
    return null
  }

  async function save(path: string, options: RepositoryCommandOptions, current: () => boolean,
    retry: () => void): Promise<boolean> {
    const key = { kind: 'component-progress' as const, repoPath: path, subject: copy.optionsSaveFailed, identityKey: identity.write }
    let failure: IpcError | null = null
    try {
      const result = await commands.setRepositoryCommandOptions(path, options)
      if (!current()) return false
      if (result.status === 'ok' && isRepositoryCommandOptions(result.data)) {
        byPath.value[path] = result.data
        useBackgroundTasksStore().resolveFailure(key)
        return true
      }
      failure = result.status === 'error' ? result.error : { code: 'ipc', message: copy.optionsSaveFailed }
    } catch (reason: unknown) {
      if (!current()) return false
      failure = toIpcError(reason, copy.optionsSaveFailed)
    }
    if (!isNonFailureOperation(failure) && !isTransientBusy(failure)) {
      useBackgroundTasksStore().recordFailure(key, copy.optionsSaveFailed, { available: current, run: retry }, true, failure.code)
    }
    return false
  }

  return { byPath, load, save }
})
