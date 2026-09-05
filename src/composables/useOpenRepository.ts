import { open } from '@tauri-apps/plugin-dialog'
import { ref, toRef } from 'vue'

import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useShellStore } from '@/stores/shell'

export function useOpenRepository() {
  const repository = useRepositoryStore()
  const { openPath } = useRepositoryNavigation()
  const opening = toRef(useShellStore(), 'repositoryPickerOpen')
  const error = ref<string | null>(null)

  async function openRepository(): Promise<void> {
    if (opening.value || repository.loadState === 'loading' || repository.branchCheckoutPending) return
    opening.value = true
    error.value = null

    try {
      const path = await open({ directory: true, multiple: false })
      if (path === null) return
      if (typeof path !== 'string' || path.length === 0) {
        error.value = REPOSITORY_COPY.invalidSelection
        return
      }
      await openPath(path)
    } catch (reason: unknown) {
      error.value = reason instanceof Error ? reason.message : REPOSITORY_COPY.pickerFailed
    } finally {
      opening.value = false
    }
  }

  return { openRepository, opening, error }
}
