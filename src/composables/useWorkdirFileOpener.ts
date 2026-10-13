import { ref } from 'vue'
import type { Ref } from 'vue'

import { SHELL_COPY } from '@/constants/copy'
import { toIpcError } from '@/utils/ipcError'
import { commands } from '@/api/ipcCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { IpcError, Result } from '@/types/generated/bindings'

export type WorkdirFileOpener = {
  error: Ref<IpcError | null>
  open: (repoPath: string, path: string) => Promise<void>
  reveal: (repoPath: string, path: string) => Promise<void>
}

export function useWorkdirFileOpener(failureSubject: string | null = null): WorkdirFileOpener {
  const error = ref<IpcError | null>(null)
  const report = (repoPath: string, path: string): void => {
    if (failureSubject !== null && error.value !== null) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath,
        subject: failureSubject, identityKey: path }, error.value.message, null, true, error.value.code)
    }
  }
  const record = (result: Result<null, IpcError>, repoPath: string, path: string): void => {
    error.value = result.status === 'error' ? result.error : null
    report(repoPath, path)
  }
  return {
    error,
    open: async (repoPath, path) => {
      try {
        record(await commands.openWorkdirFile(repoPath, path), repoPath, path)
      } catch (reason: unknown) {
        error.value = toIpcError(reason, SHELL_COPY.ipcFailed)
        report(repoPath, path)
      }
    },
    reveal: async (repoPath, path) => {
      try {
        record(await commands.revealWorkdirFile(repoPath, path), repoPath, path)
      } catch (reason: unknown) {
        error.value = toIpcError(reason, SHELL_COPY.ipcFailed)
        report(repoPath, path)
      }
    },
  }
}
