import { defineStore } from 'pinia'

import { commands, commandsForOwner } from '@/api/ipcCommands'
import { FILE_INSPECTION_COPY as COPY } from '@/constants/fileInspection'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy, transientRetryDelayMs } from '@/utils/ipcError'
import { isSuperseded } from '@/utils/superseded'
import type { DiffFile, DiffTarget, FileBlame, FileHistoryEntry, IpcError, JobId, Result } from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'

type ReadResult<T> = { kind: 'ready'; data: T } | { kind: 'failed'; message: string } | { kind: 'superseded' }
type CommandResult<T> = Result<T, IpcError> | { status: 'superseded' }
const TASK_KIND = 'component-progress'

export interface FileInspectionRead<T> {
  result: Promise<ReadResult<T>>
  cancel: () => void
  onRetry: (available: () => boolean, resume: (read: FileInspectionRead<T>) => void) => void
}

export const useFileInspectionStore = defineStore('fileInspection', () => {
  const tasks = useBackgroundTasksStore()
  const diffCommands = commandsForOwner({})
  const blameCommands = commandsForOwner({})
  const blameQueryKey = `file-blame-${crypto.randomUUID()}`
  let sequence = 0

  function read<T>(repoPath: string | null, path: string | null, revision: string | null,
    subject: string, operation: (repo: string, file: string, sha: string,
      submitJob: (job: JobId) => boolean) => Promise<CommandResult<T>>,
    retryIdentity?: string): FileInspectionRead<T> {
    if (repoPath === null || path === null || revision === null) {
      tasks.recordFailure({ kind: TASK_KIND, repoPath,
        subject: COPY.unavailable, identityKey: path }, COPY.unavailable, null)
      return { result: Promise.resolve({ kind: 'failed', message: COPY.unavailable }), cancel: () => {}, onRetry: () => {} }
    }
    const identityKey = retryIdentity ?? JSON.stringify([path, revision, subject, ++sequence])
    const id = tasks.begin({ kind: TASK_KIND, repoPath, subject, identityKey })
    let cancelled = false
    let activeJob: JobId | null = null
    let retryAvailable: (() => boolean) | null = null
    let resume: ((read: FileInspectionRead<T>) => void) | null = null
    const cancel = (): void => {
      if (cancelled) return
      cancelled = true
      if (activeJob !== null) void commands.cancelJob({ job: activeJob, reason: 'requestedByUser' }).catch(() => undefined)
      tasks.abandon(id)
    }
    const submitJob = (job: JobId): boolean => {
      if (cancelled) return false
      activeJob = job
      tasks.submitted(id, job, () => retry.run())
      return true
    }
    const retry = { available: () => !cancelled && (retryAvailable?.() ?? true),
      run: () => {
        if (!retry.available()) return
        const next = read(repoPath, path, revision, subject, operation, identityKey)
        if (resume === null) void next.result
        else resume(next)
      } }
    const invoke = async (): Promise<CommandResult<T>> => {
      for (let attempt = 1; ; attempt++) {
        if (cancelled) return { status: 'superseded' }
        tasks.setPhase(id, 'running')
        try {
          const response = await operation(repoPath, path, revision, submitJob)
          activeJob = null
          if (cancelled || response.status !== 'error' || !isTransientBusy(response.error)) return response
          tasks.fail(id, response.error.message, null, true, ipcErrorCode(response.error))
        } catch (reason: unknown) {
          activeJob = null
          if (cancelled || !isTransientBusy(reason)) throw reason
          tasks.fail(id, errorMessage(reason, COPY.unavailable), null, true, ipcErrorCode(reason))
        }
        await new Promise<void>(resolve => setTimeout(resolve, transientRetryDelayMs(attempt)))
      }
    }
    const result = (async (): Promise<ReadResult<T>> => {
      try {
        const response = await invoke()
        if (cancelled) return { kind: 'superseded' }
        if (isSuperseded(response)) { cancel(); return { kind: 'superseded' } }
        if (response.status === 'error') {
          if (isNonFailureOperation(response.error)) { cancel(); return { kind: 'superseded' } }
          tasks.fail(id, response.error.message, retry, true, ipcErrorCode(response.error),
            false, undefined, isTransientBusy(response.error))
          return { kind: 'failed', message: response.error.message }
        }
        tasks.settle(id)
        return { kind: 'ready', data: response.data }
      } catch (reason: unknown) {
        activeJob = null
        if (cancelled) return { kind: 'superseded' }
        if (isNonFailureOperation(reason)) { cancel(); return { kind: 'superseded' } }
        const message = errorMessage(reason, COPY.unavailable)
        tasks.fail(id, message, retry, true, ipcErrorCode(reason),
          false, undefined, isTransientBusy(reason))
        return { kind: 'failed', message }
      }
    })()
    return { result, cancel, onRetry: (available, handler) => { retryAvailable = available; resume = handler } }
  }

  function readHistory(repoPath: string | null, path: string | null,
    revision: string | null): FileInspectionRead<FileHistoryEntry[]> {
    return read(repoPath, path, revision, COPY.historyTask,
      (repo, file, sha) => commands.getFileHistory(repo, file, sha))
  }

  function readBlame(repoPath: string | null, path: string | null,
    revision: string | null): FileInspectionRead<FileBlame> {
    return read(repoPath, path, revision, COPY.blameTask,
      async (repo, file, sha, submitJob) => {
        const job = await issueJobId(blameQueryKey)
        if (!submitJob(job)) return { status: 'superseded' }
        return blameCommands.getFileBlame(repo, file, sha, job)
      })
  }

  function readDiff(repoPath: string | null, path: string, revision: string,
    target: DiffTarget): FileInspectionRead<DiffFile> {
    return read(repoPath, path, revision, COPY.diffTask,
      (repo, file) => diffCommands.getDiffFile(repo, target, file, null))
  }

  return { readHistory, readBlame, readDiff }
})
