import { ref, type Ref } from 'vue'

import { commands } from '@/api/ipcCommands'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { shortOid } from '@/constants/oid'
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
          shortOid(result.data.mergeOid, 'compact'),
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
