import { computed, onScopeDispose, ref, shallowRef, watch, type Ref } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { INDEX_COPY, INDEX_RETRY_MULTIPLIER, INDEX_STATUS_RETRIES } from '@/constants/indexedHistory'
import { isCommitNodeArray } from '@/stores/repository'
import { useHistoryProgressStore } from '@/stores/historyProgress'
import { commands } from '@/types/generated/bindings'
import type { CommitNode, GraphLayoutRow, GraphSeedFilter } from '@/types/generated/bindings'

export const INDEX_CACHE_LIMIT = 5000
export const INDEX_PREFETCH = 500
export const INDEX_RANGE_LIMIT = 1024
export const INDEX_RECOVERY_MS = 30_000
export const INDEX_POLL_MS = 300
export const INDEX_LAYOUT_POLL_MS = 100
export const INDEX_TRACK_LIMIT = 4_000_000
export const INDEX_ROW_HEIGHT = COMMIT_ROW_HEIGHT_PX

export function logicalScroll(physical: number, count: number, viewport: number): number {
  const logical = Math.max(0, count * INDEX_ROW_HEIGHT - viewport)
  const track = Math.max(0, Math.min(count * INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT) - viewport)
  return track === 0 ? 0 : Math.min(logical, Math.max(0, physical) / track * logical)
}
export function physicalScroll(logical: number, count: number, viewport: number): number {
  const extent = Math.max(0, count * INDEX_ROW_HEIGHT - viewport)
  const track = Math.max(0, Math.min(count * INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT) - viewport)
  return extent === 0 ? 0 : Math.min(track, Math.max(0, logical) / extent * track)
}
export function useIndexedScrollAnchor(count: Ref<number>, viewport: Ref<number>, scroll: Ref<number>, container: Ref<HTMLElement | null>): void {
  watch([count, viewport], ([next, height], [previous, previousHeight]) => {
    if (previous === 0 || (next <= previous && height === previousHeight)) return
    const anchor = logicalScroll(scroll.value, previous, previousHeight)
    scroll.value = physicalScroll(anchor, next, height)
    if (container.value !== null) container.value.scrollTop = scroll.value
  }, { flush: 'sync' })
}
export function pruneIndexCache(cache: Map<number, CommitNode>, center: number, visibleCount = 60): void {
  for (const key of cache.keys()) {
    if (key < Math.max(0, center - INDEX_PREFETCH) || key >= center + visibleCount + INDEX_PREFETCH) cache.delete(key)
  }
  if (cache.size <= INDEX_CACHE_LIMIT) return
  const farthest = [...cache.keys()].sort((a, b) => Math.abs(b - center) - Math.abs(a - center))
  for (const key of farthest.slice(0, cache.size - INDEX_CACHE_LIMIT)) cache.delete(key)
}

export function useIndexedHistory(path: Ref<string | null>, context: Ref<string>, filter: Ref<GraphSeedFilter | null>, pinnedSha: Ref<string | null> = ref(null)) {
  const progress = useHistoryProgressStore()
  const progressOwner = Symbol('history-index')
  let progressPath: string | null = null
  const nodes = shallowRef(new Map<number, CommitNode>())
  const layout = shallowRef(new Map<number, GraphLayoutRow>())
  const indexedCount = ref(0)
  const totalCount = ref<number | null>(null)
  const isComplete = ref(false)
  const snapshot = ref<string | null>(null)
  const statusError = ref<string | null>(null)
  const rangeError = ref<string | null>(null)
  const layoutPending = ref(false)
  const error = computed(() => rangeError.value ?? statusError.value)
  let statusFailures = 0
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let rangeTimer: ReturnType<typeof setTimeout> | null = null
  let frame: number | null = null
  let desired = { first: 0, count: 60 }
  let busy = false
  let disposed = false

  function missingRange(): { first: number; count: number } | null {
    const visibleEnd = Math.min(indexedCount.value, desired.first + desired.count)
    if (layoutPending.value && visibleEnd > desired.first) {
      return { first: desired.first, count: visibleEnd - desired.first }
    }
    const intervals: [number, number][] = [
      [desired.first, visibleEnd],
      [Math.max(0, desired.first - INDEX_PREFETCH), Math.min(desired.first, indexedCount.value)],
      [visibleEnd, Math.min(indexedCount.value, visibleEnd + INDEX_PREFETCH)],
    ]
    for (const [start, end] of intervals) {
      let first = start
      while (first < end && nodes.value.has(first)) first += 1
      if (first >= end) continue
      let last = first + 1
      while (last < end && last - first < INDEX_RANGE_LIMIT && !nodes.value.has(last)) last += 1
      return { first, count: last - first }
    }
    return null
  }
  async function fetchRange(): Promise<void> {
    if (busy || path.value === null || snapshot.value === null || indexedCount.value === 0) return
    const missing = missingRange()
    if (missing === null) return
    const { first, count } = missing
    const viewportFirst = desired.first
    const viewportCount = desired.count
    let progressed = false
    const owned = generation
    const token = snapshot.value
    const repo = path.value
    const requestedIndexCount = indexedCount.value
    busy = true
    try {
      const result = await commands.getCommitRange(repo, token, first, count, pinnedSha.value)
      if (disposed || owned !== generation || token !== snapshot.value) return
      if (result.status === 'error') { layoutPending.value = false; rangeError.value = result.error.message; return }
      const range = result.data
      if (range.snapshot !== token || range.start !== first || (range.nodes.length === 0 && !range.layoutPending) || range.nodes.length > count || !isCommitNodeArray(range.nodes)
        || !Array.isArray(range.layout) || range.layout.length !== range.nodes.length
        || range.layout.some((row, offset) => row.sha !== range.nodes[offset]?.sha || !Number.isSafeInteger(row.lane) || row.lane < 0 || !Array.isArray(row.edges))) {
        rangeError.value = INDEX_COPY.invalidRange; return
      }
      const settled = layoutPending.value && !range.layoutPending
      const next = settled ? new Map<number, CommitNode>() : new Map(nodes.value)
      const nextLayout = settled ? new Map<number, GraphLayoutRow>() : new Map(layout.value)
      range.nodes.forEach((node, offset) => next.set(first + offset, node))
      range.layout.forEach((row, offset) => nextLayout.set(first + offset, row))
      pruneIndexCache(next, desired.first, desired.count)
      for (const key of nextLayout.keys()) if (!next.has(key)) nextLayout.delete(key)
      nodes.value = next
      layout.value = nextLayout
      progressed = range.nodes.length > 0
      layoutPending.value = range.layoutPending || (pinnedSha.value !== null && indexedCount.value > requestedIndexCount)
      rangeError.value = null
    } catch (reason: unknown) {
      if (owned === generation) { layoutPending.value = false; rangeError.value = errorMessage(reason, INDEX_COPY.rangeUnavailable) }
    } finally {
      if (owned === generation) {
        busy = false
        if (rangeError.value !== null && rangeTimer === null) rangeTimer = setTimeout(() => { rangeTimer = null; schedule() }, INDEX_RECOVERY_MS)
        else if (layoutPending.value && rangeTimer === null) rangeTimer = setTimeout(() => { rangeTimer = null; schedule() }, INDEX_LAYOUT_POLL_MS)
        if (token !== snapshot.value || desired.first !== viewportFirst || desired.count !== viewportCount
          || (progressed && !layoutPending.value && missingRange() !== null)) schedule()
      }
    }
  }
  function schedule(): void {
    if (frame !== null || disposed) return
    frame = requestAnimationFrame(() => { frame = null; void fetchRange() })
  }
  function request(first: number, count: number): void {
    desired = { first: Math.max(0, first), count }
    schedule()
  }
  function retryStatus(owned: number): void {
    if (progressPath !== null) progress.fail(progressPath, progressOwner)
    statusFailures += 1
    if (disposed || owned !== generation) return
    const recover = statusFailures > INDEX_STATUS_RETRIES
    const delay = recover ? INDEX_RECOVERY_MS : INDEX_POLL_MS * INDEX_RETRY_MULTIPLIER ** (statusFailures - 1)
    timer = setTimeout(() => { timer = null; void status(owned, recover) }, delay)
  }
  async function status(owned: number, retryFailed = false): Promise<void> {
    const repo = path.value
    if (repo === null || disposed) return
    try {
      const token = retryFailed ? null : snapshot.value
      const result = token === null
        ? await commands.getCommitIndexStatus(repo, filter.value, retryFailed)
        : await commands.getCommitIndexProgress(repo, token)
      if (owned !== generation || disposed) return
      if (result.status === 'error') { statusError.value = result.error.message; retryStatus(owned); return }
      const value = result.data
      if (token !== null && value.snapshot !== token || !Number.isSafeInteger(value.indexedCount) || value.indexedCount < 0 || typeof value.snapshot !== 'string' || typeof value.isComplete !== 'boolean'
        || (value.totalCount !== null && (!Number.isSafeInteger(value.totalCount) || value.totalCount < value.indexedCount
          || (value.isComplete && value.totalCount !== value.indexedCount)))) {
        statusError.value = INDEX_COPY.invalidStatus
        if (progressPath !== null) progress.fail(progressPath, progressOwner)
        return
      }
      statusFailures = 0
      statusError.value = null
      if (snapshot.value !== value.snapshot || (value.isComplete && !isComplete.value)) {
        nodes.value = new Map(); layout.value = new Map()
        layoutPending.value = false
      } else if (pinnedSha.value !== null && value.indexedCount > indexedCount.value) {
        layoutPending.value = true
      }
      snapshot.value = value.snapshot
      totalCount.value = value.totalCount
      indexedCount.value = value.indexedCount
      isComplete.value = value.isComplete
      progress.update(repo, progressOwner, value.indexedCount, value.totalCount, value.isComplete)
      schedule()
      if (!value.isComplete) timer = setTimeout(() => { timer = null; void status(owned) }, INDEX_POLL_MS)
    } catch (reason: unknown) {
      if (owned === generation) { statusError.value = errorMessage(reason, INDEX_COPY.indexUnavailable); retryStatus(owned) }
    }
  }
  function reset(retryFailed: boolean): void {
    generation += 1
    if (progressPath !== null) progress.release(progressPath, progressOwner)
    progressPath = path.value
    if (progressPath !== null) progress.claim(progressPath, progressOwner)
    if (rangeTimer !== null) clearTimeout(rangeTimer)
    rangeTimer = null
    if (timer !== null) clearTimeout(timer)
    if (frame !== null) cancelAnimationFrame(frame)
    timer = null; frame = null; busy = false
    nodes.value = new Map(); layout.value = new Map(); snapshot.value = null; indexedCount.value = 0; totalCount.value = null; isComplete.value = false; statusError.value = null; rangeError.value = null; layoutPending.value = false; statusFailures = 0
    desired = { first: 0, count: 60 }
    void status(generation, retryFailed)
  }
  function restart(): void { reset(false) }
  function retry(): void { reset(true) }
  watch([path, context, () => JSON.stringify(filter.value), pinnedSha], restart, { immediate: true })
  onScopeDispose(() => {
    disposed = true; generation += 1
    if (progressPath !== null) progress.release(progressPath, progressOwner)
    if (rangeTimer !== null) clearTimeout(rangeTimer)
    rangeTimer = null
    if (timer !== null) clearTimeout(timer)
    if (frame !== null) cancelAnimationFrame(frame)
  })
  return { nodes, layout, indexedCount, totalCount, isComplete, snapshot, error, layoutPending, request, restart, retry }
}
