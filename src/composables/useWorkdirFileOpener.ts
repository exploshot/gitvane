import { ref } from 'vue'
import type { Ref } from 'vue'

import { SHELL_COPY } from '@/constants/copy'
import { toIpcError } from '@/utils/ipcError'
import { commands } from '@/types/generated/bindings'
import type { IpcError, Result } from '@/types/generated/bindings'

export type WorkdirFileOpener = {
  error: Ref<IpcError | null>
  open: (repoPath: string, path: string) => Promise<void>
  reveal: (repoPath: string, path: string) => Promise<void>
}

export function useWorkdirFileOpener(): WorkdirFileOpener {
  const error = ref<IpcError | null>(null)
  const record = (result: Result<null, IpcError>): void => {
    error.value = result.status === 'error' ? result.error : null
  }
  return {
    error,
    open: async (repoPath, path) => {
      try {
        record(await commands.openWorkdirFile(repoPath, path))
      } catch (reason: unknown) {
        error.value = toIpcError(reason, SHELL_COPY.ipcFailed)
      }
    },
    reveal: async (repoPath, path) => {
      try {
        record(await commands.revealWorkdirFile(repoPath, path))
      } catch (reason: unknown) {
        error.value = toIpcError(reason, SHELL_COPY.ipcFailed)
      }
    },
  }
}
