import { ref, watch } from 'vue'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipGaps } from '@/api/ownershipGaps'
import { REVIEW_ANALYSIS_COPY, REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND, REVIEW_HOTSPOT_WINDOW_SECONDS } from '@/constants/reviewAnalysis'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryTabSlice } from '@/stores/repository'

export function useOwnershipGaps(repositoryPath: () => string | null | undefined) {
  const store = useRepositoryStore()
  const result = ref<OwnershipGaps | null>(null)
  let request = 0

  function watchedRepository(path: string): RepositoryTabSlice | null {
    if (store.repoPath === path) return { state: store, handles: store }
    for (const [tabId, state] of Object.entries(store.tabStates)) {
      if (state.repoPath !== path) continue
      const handles = store.tabHandles[tabId]
      if (handles !== undefined) return { state, handles }
    }
    return null
  }

  watch(() => {
    const path = repositoryPath()
    const watched = path === null || path === undefined ? null : watchedRepository(path)
    const unavailable = watched?.state.loadState === 'error'
      || (watched?.state.refreshState === 'error'
        && watched.state.refreshError !== null
        && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(watched.state.refreshError.code))
    return [path, watched?.state.loadState, watched?.handles.loadGeneration,
      watched?.state.loadChangeToken, watched?.state.refreshRevision,
      unavailable] as const
  }, async ([path, loadState, , , , unavailable], _previous, onCleanup) => {
    const currentRequest = ++request
    onCleanup(() => { request += 1 })
    result.value = path === null || path === undefined || unavailable
      ? { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
      : null
    if (unavailable || (loadState !== undefined && loadState !== 'ready') || path === null || path === undefined) return
    const since = Math.floor(Date.now() / REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
    try {
      const response = await getOwnershipGaps(path, since)
      if (currentRequest === request) result.value = response
    } catch {
      if (currentRequest === request) result.value = { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
    }
  }, { immediate: true })
  return result
}
