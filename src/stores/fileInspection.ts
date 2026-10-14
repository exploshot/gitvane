import { defineStore } from 'pinia'

import { commands, commandsForOwner } from '@/api/ipcCommands'
import { FILE_INSPECTION_COPY as COPY } from '@/constants/fileInspection'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage, isSchedulerSaturated } from '@/utils/ipcError'
import { isSuperseded } from '@/utils/superseded'
import type { DiffFile, DiffTarget, FileBlame, FileHistoryEntry, IpcError, Result } from '@/types/generated/bindings'

type ReadResult<T> = { kind: 'ready'; data: T } | { kind: 'failed'; message: string } | { kind: 'superseded' }
type CommandResult<T> = Result<T, IpcError> | { status: 'superseded' }
const TASK_KIND = 'component-progress'

export interface FileInspectionRead<T> {
  result: Promise<ReadResult<T>>
  cancel: () => void
}

export const useFileInspectionStore = defineStore('fileInspection', () => {
  const tasks = useBackgroundTasksStore()
  const diffCommands = commandsForOwner({})
  let sequence = 0

  function read<T>(repoPath: string | null, path: string | null, revision: string | null,
    subject: string, operation: (repo: string, file: string, sha: string) => Promise<CommandResult<T>>): FileInspectionRead<T> {
    if (repoPath === null || path === null || revision === null) {
      tasks.recordFailure({ kind: TASK_KIND, repoPath,
        subject: COPY.unavailable, identityKey: path }, COPY.unavailable, null)
      return { result: Promise.resolve({ kind: 'failed', message: COPY.unavailable }), cancel: () => {} }
    }
    const id = tasks.begin({ kind: TASK_KIND, repoPath, subject,
      identityKey: JSON.stringify([path, revision, subject, ++sequence]) })
    let cancelled = false
    const cancel = (): void => {
      if (cancelled) return
      cancelled = true
      tasks.abandon(id)
    }
    const result = (async (): Promise<ReadResult<T>> => {
      try {
        const response = await operation(repoPath, path, revision)
        if (cancelled) return { kind: 'superseded' }
        if (isSuperseded(response)) { cancel(); return { kind: 'superseded' } }
        if (response.status === 'error') {
          if (isSchedulerSaturated(response.error)) { cancel(); return { kind: 'superseded' } }
          tasks.fail(id, response.error.message, null)
          return { kind: 'failed', message: response.error.message }
        }
        tasks.settle(id)
        return { kind: 'ready', data: response.data }
      } catch (reason: unknown) {
        if (cancelled) return { kind: 'superseded' }
        if (isSchedulerSaturated(reason)) { cancel(); return { kind: 'superseded' } }
        const message = errorMessage(reason, COPY.unavailable)
        tasks.fail(id, message, null)
        return { kind: 'failed', message }
      }
    })()
    return { result, cancel }
  }

  function readHistory(repoPath: string | null, path: string | null,
    revision: string | null): FileInspectionRead<FileHistoryEntry[]> {
    return read(repoPath, path, revision, COPY.historyTask,
      (repo, file, sha) => commands.getFileHistory(repo, file, sha))
  }

  function readBlame(repoPath: string | null, path: string | null,
    revision: string | null): FileInspectionRead<FileBlame> {
    return read(repoPath, path, revision, COPY.blameTask,
      (repo, file, sha) => commands.getFileBlame(repo, file, sha))
  }

  function readDiff(repoPath: string | null, path: string, revision: string,
    target: DiffTarget): FileInspectionRead<DiffFile> {
    return read(repoPath, path, revision, COPY.diffTask,
      (repo, file) => diffCommands.getDiffFile(repo, target, file, null))
  }

  return { readHistory, readBlame, readDiff }
})
