import { computed, onScopeDispose, ref, watch } from 'vue'
import type { Ref } from 'vue'

import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'
import type { ContextTargetState } from '@/types/generated/bindings'

export function useContextTargetState(
  targetOid: Ref<string>, branchName: Ref<string | null>, repositoryKey: Ref<string | null>,
) {
  const repository = useRepositoryStore()
  const state = ref<ContextTargetState | null>(null)
  const unavailable = ref<string | null>(null)
  let generation = 0

  function clear(): void {
    generation += 1
    state.value = null
    unavailable.value = null
  }

  watch([targetOid, branchName, repositoryKey, () => repository.repoPath, () => repository.loadGeneration], () => {
    clear()
    unavailable.value = CONTEXT_MENU_COPY.unavailable.targetChanged
  })
  onScopeDispose(clear)

  async function inspect(): Promise<void> {
    const path = repository.repoPath
    if (path === null || (repositoryKey.value !== null && repositoryKey.value !== path)) {
      clear()
      unavailable.value = CONTEXT_MENU_COPY.unavailable.targetUnavailable
      return
    }
    const attempt = ++generation
    state.value = null
    unavailable.value = null
    try {
      const result = await commands.inspectContextTarget(path, targetOid.value, branchName.value)
      if (attempt !== generation) return
      if (result.status === 'error') unavailable.value = CONTEXT_MENU_COPY.unavailable.targetUnavailable
      else state.value = result.data
    } catch {
      if (attempt === generation) unavailable.value = CONTEXT_MENU_COPY.unavailable.targetUnavailable
    }
  }

  const reason = computed(() => unavailable.value ?? (state.value === null
    ? CONTEXT_MENU_COPY.unavailable.targetInspecting : null))
  const rewriteReason = computed(() => reason.value ?? (!state.value?.rewriteReachable
    ? CONTEXT_MENU_COPY.unavailable.rewriteOutsideHead
    : !state.value.hasParent ? CONTEXT_MENU_COPY.unavailable.rewriteRoot : null))
  const interactiveRebaseReason = computed(() => reason.value ?? (!state.value?.interactiveRebaseRange
    ? CONTEXT_MENU_COPY.unavailable.interactiveRebaseEmptyRange
    : state.value.replayBlocked ? CONTEXT_MENU_COPY.unavailable.interactiveRebaseMerge : null))
  const moveDownReason = computed(() => rewriteReason.value ?? (!state.value?.hasOlderNeighbor
    ? CONTEXT_MENU_COPY.unavailable.moveWithoutOlderNeighbor : null))

  return { state, reason, rewriteReason, interactiveRebaseReason, moveDownReason, inspect, clear }
}
