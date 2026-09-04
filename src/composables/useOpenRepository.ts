import { open } from '@tauri-apps/plugin-dialog'
import { ref } from 'vue'

import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

const REPOSITORY_VIEW = 'repository'

export function useOpenRepository() {
  const repository = useRepositoryStore()
  const shell = useShellStore()
  const opening = ref(false)
  const error = ref<string | null>(null)

  async function openRepository(): Promise<void> {
    if (opening.value) return
    opening.value = true
    error.value = null

    try {
      const path = await open({ directory: true, multiple: false })
      if (path === null) return
      if (typeof path !== 'string' || path.length === 0) {
        error.value = REPOSITORY_COPY.invalidSelection
        return
      }
      await repository.loadRepository(path)
      shell.setActiveView(REPOSITORY_VIEW)
    } catch (reason: unknown) {
      error.value = reason instanceof Error ? reason.message : REPOSITORY_COPY.pickerFailed
    } finally {
      opening.value = false
    }
  }

  return { openRepository, opening, error }
}
