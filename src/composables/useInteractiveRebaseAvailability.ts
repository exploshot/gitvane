import { ref, type Ref } from 'vue'

import { commands } from '@/types/generated/bindings'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH } from '@/constants/graph'
import { useRepositoryStore } from '@/stores/repository'
import { errorMessage } from '@/utils/ipcError'

const { unavailable } = CONTEXT_MENU_COPY

export function currentHeadOid(repository: ReturnType<typeof useRepositoryStore>): string {
  return repository.currentBranch?.targetSha ?? repository.status?.headSha ?? ''
}

export function useInteractiveRebaseAvailability(sha: Ref<string>) {
  const repository = useRepositoryStore()
  const reason = ref<string | null>(unavailable.rebaseChecking)
  let token = 0

  async function check(): Promise<void> {
    const owned = ++token
    const path = repository.repoPath
    if (path === null) { reason.value = unavailable.rebaseRequiresRepository; return }
    const head = currentHeadOid(repository)
    if (head === '') { reason.value = unavailable.rebaseRequiresHead; return }
    const upstream = sha.value
    reason.value = unavailable.rebaseChecking
    try {
      const result = await commands.getRebaseAvailability(path, upstream, head)
      if (owned !== token) return
      if (result.status === 'error') {
        reason.value = result.error.message.length > 0 ? result.error.message : unavailable.rebaseCheckFailed
        return
      }
      if (result.data.kind === 'available') {
        reason.value = null
      } else if (result.data.kind === 'blockedByMergeCommit') {
        reason.value = unavailable.rebaseRangeContainsMerge(
          result.data.mergeOid.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH),
        )
      } else {
        reason.value = unavailable.rebaseAvailabilityUnknown
      }
    } catch (cause: unknown) {
      if (owned !== token) return
      reason.value = errorMessage(cause, unavailable.rebaseCheckFailed)
    }
  }

  function close(): void {
    token += 1
    reason.value = unavailable.rebaseChecking
  }

  return { reason, check, close }
}
