import { ref, watch } from 'vue'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipGaps } from '@/api/ownershipGaps'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_HOTSPOT_INDEX_POLL_MS,
  REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND,
  REVIEW_HOTSPOT_WINDOW_SECONDS,
} from '@/constants/reviewAnalysis'

export function useOwnershipGaps(repositoryPath: () => string | null | undefined) {
  const result = ref<OwnershipGaps | null>(null)
  let request = 0
  watch(repositoryPath, async (path, _previous, onCleanup) => {
    const currentRequest = ++request
    let timer: ReturnType<typeof setTimeout> | null = null
    onCleanup(() => {
      request += 1
      if (timer !== null) clearTimeout(timer)
    })
    result.value = path === null || path === undefined
      ? { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.ownersUnavailable }
      : null
    if (path === null || path === undefined) return
    const since = Math.floor(Date.now() / REVIEW_HOTSPOT_MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
    async function readOwners(): Promise<void> {
      const response = await getOwnershipGaps(path, since)
      if (currentRequest !== request) return
      result.value = response
      if (response.state === 'indexBuilding' || response.state === 'snapshotReplaced') {
        timer = setTimeout(() => { timer = null; void readOwners() }, REVIEW_HOTSPOT_INDEX_POLL_MS)
      }
    }
    await readOwners()
  }, { immediate: true })
  return result
}
