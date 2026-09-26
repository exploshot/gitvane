import { ref, toRef } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { useShellStore } from '@/stores/shell'
import { commands } from '@/types/generated/bindings'

export function useOpenRepository() {
  const { openPath } = useRepositoryNavigation()
  const opening = toRef(useShellStore(), 'repositoryPickerOpen')
  const error = ref<string | null>(null)

  async function openRepository(expectedPath?: string): Promise<void> {
    if (opening.value) return
    opening.value = true
    error.value = null

    try {
      const result = await commands.openRepository()
      if (result.status === 'error') {
        error.value = result.error.message
        return
      }
      const endpoint = result.data
      if (endpoint === null) return
      if (endpoint.kind !== 'local' || endpoint.path.length === 0) {
        error.value = REPOSITORY_COPY.invalidSelection
        return
      }
      const selectedPath = canonicalRepositoryPath(endpoint.path)
      if (expectedPath !== undefined && selectedPath !== canonicalRepositoryPath(expectedPath)) {
        error.value = REPOSITORY_COPY.grantPathMismatch
        return
      }
      await openPath(expectedPath === undefined ? endpoint.path : expectedPath)
    } catch (reason: unknown) {
      error.value = errorMessage(reason, REPOSITORY_COPY.pickerFailed)
    } finally {
      opening.value = false
    }
  }

  return { openRepository, opening, error }
}
