import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { computed, ref, watch } from 'vue'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipGaps } from '@/api/ownershipGaps'
import { REVIEW_ANALYSIS_COPY, REVIEW_HOTSPOT_INDEX_POLL_MS, REVIEW_HOTSPOT_WINDOW_SECONDS } from '@/constants/reviewAnalysis'
import type { OwnershipWatchReason } from '@/constants/reviewAnalysis'
import { REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { isWatchBudgetError, watchRepositoryPath } from '@/composables/repositoryPathWatch'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { useRepositoryStore } from '@/stores/repository'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useMessagesStore } from '@/stores/messages'
import { isJobSuperseded } from '@/utils/ipcError'
import type { RepositoryTabSlice } from '@/stores/repository'

export type OwnershipFreshness = { kind: 'live' } | { kind: 'degraded'; reason: OwnershipWatchReason }

export function useOwnershipGaps(repositoryPath: () => string | null | undefined) {
  const store = useRepositoryStore()
  const result = ref<OwnershipGaps | null>(null)
  const watchRevision = ref(0)
  const pathAvailability = ref<'available' | 'unavailable' | 'sessionUnavailable'>('available')
  const pathFreshness = ref<OwnershipFreshness>({ kind: 'live' })
  const listenerUnavailable = ref(false)
  let request = 0

  watch(result, response => {
    const path = repositoryPath()
    if (path === null || path === undefined || response === null) return
    if (response.state === 'available' || response.state === 'absent') {
      useMessagesStore().dismissKey(`review-ownership:${path}`)
      return
    }
    if (response.state !== 'readError' && response.state !== 'repositoryUnavailable'
      && (response.state !== 'unavailable' || pathAvailability.value === 'available')) return
    useReviewAnalysisStore().reportOwnershipUnavailable(path, response.reason)
  }, { flush: 'sync' })

  const repositoryAvailable = computed(() => {
    const path = repositoryPath()
    if (path === null || path === undefined || pathAvailability.value !== 'available'
      || result.value?.state === 'repositoryUnavailable') return false
    const watched = watchedRepository(path)
    if (watched === null) return true
    const unavailable = watched.state.loadState === 'error'
      || (watched.state.refreshState === 'error'
        && watched.state.refreshError !== null
        && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(watched.state.refreshError.code))
    return watched.state.loadState === 'ready' && !unavailable
  })

  const repositoryRevision = computed(() => {
    const path = repositoryPath()
    const watched = path === null || path === undefined ? null : watchedRepository(path)
    return [watched?.handles.loadGeneration, watched?.state.loadChangeToken,
      watched?.state.refreshRevision, watchRevision.value] as const
  })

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
    pathAvailability.value = 'available'
    pathFreshness.value = { kind: 'live' }
    listenerUnavailable.value = false
    if (path === null || path === undefined || (hasTab && !isRemoteRepository(path))) return
    const stop = watchRepositoryPath(path, change => {
      if (change.kind === 'unavailable' || change.kind === 'sessionUnavailable') {
        pathAvailability.value = change.kind
        pathFreshness.value = { kind: 'degraded', reason: 'unavailable' }
        listenerUnavailable.value = change.kind === 'unavailable'
      } else if (change.kind === 'degraded') {
        pathFreshness.value = change
        watchRevision.value += 1
      } else if (change.kind === 'listening') {
        pathFreshness.value = { kind: 'live' }
        listenerUnavailable.value = false
      } else {
        pathAvailability.value = 'available'
        pathFreshness.value = { kind: 'live' }
        listenerUnavailable.value = false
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
      unavailable, watched === null, pathAvailability.value, listenerUnavailable.value,
      watchRevision.value] as const
  }, async ([path, loadState, , , , tabUnavailable, standalone, pathUnavailable, listenerFailed], previous, onCleanup) => {
    const currentRequest = ++request
    let timer: ReturnType<typeof setTimeout> | null = null
    onCleanup(() => {
      request += 1
      if (timer !== null) clearTimeout(timer)
    })
    const unavailable = tabUnavailable || pathUnavailable !== 'available'
    const recoveredPath = previous !== undefined && previous[0] === path && previous[7] === 'unavailable'
      && pathUnavailable === 'available' && standalone
      && result.value !== null && result.value.state !== 'repositoryUnavailable'
      && result.value.state !== 'readError'
    const preserveTypedFailure = unavailable && path === previous?.[0]
      && (result.value?.state === 'repositoryUnavailable' || result.value?.state === 'readError')
    const preserveAbsent = !unavailable && path === previous?.[0] && loadState === previous?.[1]
      && result.value?.state === 'absent'
    if (!preserveTypedFailure && !recoveredPath && !preserveAbsent) result.value = path === null || path === undefined || unavailable
      ? { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
      : null
    if (path === null || path === undefined || tabUnavailable || (loadState !== undefined && loadState !== 'ready')) return
    const recoveringPath = pathUnavailable === 'unavailable' && !tabUnavailable
    if (unavailable && !recoveringPath) return
    const readPath = path
    const since = Math.floor(Date.now() / MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
    async function read(): Promise<void> {
      try {
        const response = await getOwnershipGaps(readPath, since)
        if (currentRequest !== request) return
        if (recoveringPath && response.state !== 'repositoryUnavailable' && response.state !== 'readError') {
          pathAvailability.value = 'available'
        }
        result.value = response
        const delay = response.state === 'indexBuilding' || response.state === 'snapshotReplaced'
          ? REVIEW_HOTSPOT_INDEX_POLL_MS
          : standalone || recoveringPath || listenerFailed || response.state === 'readError'
            ? REPOSITORY_REFRESH.intervalMs : null
        if (delay !== null) timer = setTimeout(() => { timer = null; void read() }, delay)
      } catch (reason) {
        if (isJobSuperseded(reason)) {
          if (currentRequest === request) timer = setTimeout(() => { timer = null; void read() }, REPOSITORY_REFRESH.intervalMs)
          return
        }
        if (currentRequest === request) {
          result.value = { state: 'readError', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
          timer = setTimeout(() => { timer = null; void read() }, REPOSITORY_REFRESH.intervalMs)
        }
      }
    }
    if (recoveredPath || recoveringPath) {
      const delay = recoveredPath && (result.value?.state === 'indexBuilding' || result.value?.state === 'snapshotReplaced')
        ? REVIEW_HOTSPOT_INDEX_POLL_MS : REPOSITORY_REFRESH.intervalMs
      timer = setTimeout(() => { timer = null; void read() }, delay)
    } else await read()
  }, { immediate: true })
  const freshness = computed<OwnershipFreshness>(() => {
    const path = repositoryPath()
    const watched = path === null || path === undefined ? null : watchedRepository(path)
    if (pathFreshness.value.kind === 'degraded') return pathFreshness.value
    return watched?.state.watchStatus.kind === 'polling'
      ? { kind: 'degraded', reason: isWatchBudgetError(watched.state.watchStatus.message) ? 'budget' : 'unavailable' }
      : { kind: 'live' }
  })
  return { result, freshness, repositoryAvailable, repositoryRevision }
}
