import { ref, watch } from 'vue'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipGaps } from '@/api/ownershipGaps'
import { REVIEW_ANALYSIS_COPY, REVIEW_HOTSPOT_INDEX_POLL_MS, REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND, REVIEW_HOTSPOT_WINDOW_SECONDS } from '@/constants/reviewAnalysis'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { watchRepositoryPath } from '@/composables/repositoryPathWatch'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryTabSlice } from '@/stores/repository'

export function useOwnershipGaps(repositoryPath: () => string | null | undefined) {
  const store = useRepositoryStore()
  const result = ref<OwnershipGaps | null>(null)
  const watchRevision = ref(0)
  const watchUnavailable = ref(false)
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
    return [path, path === null || path === undefined ? null : watchedRepository(path) !== null] as const
  }, ([path, hasTab], _previous, onCleanup) => {
    watchUnavailable.value = false
    if (path === null || path === undefined || hasTab) return
    const stop = watchRepositoryPath(path, change => {
      if (change === 'unavailable') watchUnavailable.value = true
      else {
        watchUnavailable.value = false
        watchRevision.value += 1
      }
    })
    onCleanup(stop)
  }, { immediate: true })

  watch(() => {
    const path = repositoryPath()
    const watched = path === null || path === undefined ? null : watchedRepository(path)
    const unavailable = watched?.state.loadState === 'error'
      || (watched?.state.refreshState === 'error'
        && watched.state.refreshError !== null
        && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(watched.state.refreshError.code))
    return [path, watched?.state.loadState, watched?.handles.loadGeneration,
      watched?.state.loadChangeToken, watched?.state.refreshRevision,
      unavailable, watchUnavailable.value, watchRevision.value] as const
  }, async ([path, loadState, , , , tabUnavailable, pathUnavailable], _previous, onCleanup) => {
    const currentRequest = ++request
    let timer: ReturnType<typeof setTimeout> | null = null
    onCleanup(() => {
      request += 1
      if (timer !== null) clearTimeout(timer)
    })
    const unavailable = tabUnavailable || pathUnavailable
    result.value = path === null || path === undefined || unavailable
      ? { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
      : null
    if (unavailable || (loadState !== undefined && loadState !== 'ready') || path === null || path === undefined) return
    const since = Math.floor(Date.now() / REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
    async function read(): Promise<void> {
      try {
        const response = await getOwnershipGaps(path, since)
        if (currentRequest !== request) return
        result.value = response
        if (response.state === 'indexBuilding' || response.state === 'snapshotReplaced') {
          timer = setTimeout(() => { timer = null; void read() }, REVIEW_HOTSPOT_INDEX_POLL_MS)
        }
      } catch {
        if (currentRequest === request) result.value = { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
      }
    }
    await read()
  }, { immediate: true })
  return result
}
