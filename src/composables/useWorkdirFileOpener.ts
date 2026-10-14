import { ref } from 'vue'
import type { Ref } from 'vue'

import { useRepositoryStore } from '@/stores/repository'
import type { IpcError } from '@/types/generated/bindings'

export type WorkdirFileOpener = {
  error: Ref<IpcError | null>
  open: (repoPath: string, path: string) => Promise<void>
  reveal: (repoPath: string, path: string) => Promise<void>
}

export function useWorkdirFileOpener(failureSubject: string | null = null): WorkdirFileOpener {
  const error = ref<IpcError | null>(null)
  const repository = useRepositoryStore()
  return {
    error,
    open: async (repoPath, path) => {
      error.value = await repository.operateWorkdirFile(repoPath, path, 'open', failureSubject)
    },
    reveal: async (repoPath, path) => {
      error.value = await repository.operateWorkdirFile(repoPath, path, 'reveal', failureSubject)
    },
  }
}
