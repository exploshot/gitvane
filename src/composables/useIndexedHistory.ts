import { computed, onScopeDispose, ref, shallowRef, watch, type Ref } from 'vue'

import { errorMessage, ipcErrorCode, isJobCancelled, isJobSuperseded, isTransientBusy, refChangeRecaptureDelayMs, refChangeRecaptureExhausted } from '@/utils/ipcError'
import { isRepositoryChangeCode } from '@/utils/transientErrors'
import { REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { INDEX_BACKGROUND_MIN_NEW_COMMITS, INDEX_COPY, INDEX_FAILURE_MAX_ATTEMPTS, INDEX_RETRY_MULTIPLIER, INDEX_STATUS_RETRIES, INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS, INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS } from '@/constants/indexedHistory'
import { isCommitNodeArray } from '@/stores/repository'
import { isGraphPageRef } from '@/composables/graphPageRefs'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import type { BackgroundFailureId, BackgroundTaskId } from '@/stores/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import { IpcApiError } from '@/api/ipcResult'
import type { CommitNode, GraphLayoutRow, GraphPageRef, GraphSeedFilter, IpcError } from '@/types/generated/bindings'
import type { IndexedHistoryError } from '@/types/indexedHistory'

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
export function anchoredPhysicalScroll(physical: number, previousCount: number, previousViewport: number, count: number, viewport: number): number {
  const anchor = logicalScroll(physical, previousCount, previousViewport)
  return physicalScroll(anchor, count, viewport)
}
export function pruneIndexCache(cache: Map<number, CommitNode>, center: number, visibleCount = 60, onEvict?: (node: CommitNode) => void): void {
  for (const key of cache.keys()) {
    if (key < Math.max(0, center - INDEX_PREFETCH) || key >= center + visibleCount + INDEX_PREFETCH) {
      const node = cache.get(key)
      if (node !== undefined) onEvict?.(node)
      cache.delete(key)
    }
  }
  if (cache.size <= INDEX_CACHE_LIMIT) return
  const farthest = [...cache.keys()].sort((a, b) => Math.abs(b - center) - Math.abs(a - center))
  for (const key of farthest.slice(0, cache.size - INDEX_CACHE_LIMIT)) {
    const node = cache.get(key)
    if (node !== undefined) onEvict?.(node)
    cache.delete(key)
  }
}

export function useIndexedHistory(path: Ref<string | null>, context: Ref<string>, filter: Ref<GraphSeedFilter | null>, pinnedSha: Ref<string | null> = ref(null)) {
  const tasks = useBackgroundTasksStore()
  const messages = useMessagesStore()
  const rangeOwner = Symbol()
  const historyOwner = Symbol()
  let progressPath: string | null = null
  let progressFilter: string | null = null
  let progressTask: BackgroundTaskId | null = null
  let progressFailure: BackgroundFailureId | null = null
  let previousCompleteCount: number | null = null
  const nodes = shallowRef(new Map<number, CommitNode>())
  const nodesBySha = new Map<string, CommitNode>()
  const layout = shallowRef(new Map<number, GraphLayoutRow>())
  const retiredNodes = shallowRef(new Map<number, CommitNode>())
  const retiredLayout = shallowRef(new Map<number, GraphLayoutRow>())
  const indexedCount = ref(0)
  const totalCount = ref<number | null>(null)
  const isComplete = ref(false)
  const snapshot = ref<string | null>(null)
  const refs = shallowRef<GraphPageRef[]>([])
  const statusError = ref<string | null>(null)
  const rangeError = ref<string | null>(null)
  const statusIpcError = ref<IndexedHistoryError | null>(null)
  const rangeIpcError = ref<IndexedHistoryError | null>(null)
  const layoutPending = ref(false)
  const error = computed(() => rangeError.value ?? statusError.value)
  const ipcError = computed(() => rangeError.value !== null ? rangeIpcError.value : statusIpcError.value)
  let statusFailures = 0
  let transientStatusAttempts = 0
  let recaptureStatus = false
  let refChangeAttempts = 0
  const transientRangeAttempts = new Map<string, number>()
  const interruptedRangeAttempts = new Map<string, number>()
  let rangeFailures = 0
  let transientRangeKey: string | null = null
  let forcedRangeKey: string | null = null
  let transientRangeExhausted = false
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let rangeTimer: ReturnType<typeof setTimeout> | null = null
  let frame: number | null = null
  let desired = { first: 0, count: 60 }
  let busy = false
  let disposed = false

  function releaseProgress(): void {
    if (progressTask !== null) tasks.abandon(progressTask)
    progressTask = null
    progressFailure = null
  }
  function syncRangeError(): void {
    const failed = progressPath === null ? undefined : messages.indexedRangeFailures(progressPath)[0]
    rangeError.value = failed?.message ?? null
    rangeIpcError.value = failed?.ipc ?? null
  }
  function trackProgress(repo: string, indexed: number, total: number | null, complete: boolean): void {
    if (rangeError.value !== null || statusError.value !== null) return
    if (progressFailure !== null) tasks.dismiss(progressFailure)
    progressFailure = null
    useMessagesStore().dismissOperation('indexing', repo, null, null)
    if (progressTask === null && complete) return
    if (progressTask === null && total === null && previousCompleteCount !== null) return
    if (progressTask === null && previousCompleteCount !== null && total !== null
      && Math.abs(total - previousCompleteCount) < INDEX_BACKGROUND_MIN_NEW_COMMITS) return
    progressTask ??= tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'indexing', repoPath: repo })
    tasks.setPhase(progressTask, 'running')
    tasks.report(progressTask, indexed, total)
    if (!complete) return
    tasks.settle(progressTask)
    progressTask = null
  }
  function failProgress(message: string, code?: string, exhaustedTransient = false): void {
    const repo = progressPath
    if (repo === null) return
    const retryOwner = code === REPOSITORY_SESSION_ERROR_CODE ? null : {
      available: () => messages.canRetryIndexedHistory(repo),
      run: () => messages.retryIndexedHistory(repo),
    }
    if (progressFailure !== null) {
      progressFailure = tasks.recordFailure({ kind: 'indexing', repoPath: repo }, message, retryOwner, true, code,
        true, undefined, exhaustedTransient)
      return
    }
    if (progressTask === null && progressPath !== null) {
      progressTask = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'indexing', repoPath: progressPath })
    }
    if (progressTask === null) return
    progressFailure = tasks.fail(progressTask, message, retryOwner, true, code, false, undefined, exhaustedTransient)
    progressTask = null
  }
  function reportStartupFailure(failure: IpcError): void {
    const repo = path.value
    if (repo === null || snapshot.value !== null) return
    if (isTransientBusy(failure) || isJobCancelled(failure) || isJobSuperseded(failure)
      || isRepositoryChangeCode(failure.code)) {
      if (!refChangeRecaptureExhausted(refChangeAttempts)) queueProgress()
      return
    }
    statusError.value = failure.message
    statusIpcError.value = failure
    if (progressPath !== repo) {
      progressFailure = tasks.recordFailure({ kind: 'indexing', repoPath: repo }, failure.message,
        failure.code === REPOSITORY_SESSION_ERROR_CODE ? null : {
          available: () => messages.canRetryIndexedHistory(repo),
          run: () => messages.retryIndexedHistory(repo),
        }, true, failure.code)
      return
    }
    failProgress(failure.message, failure.code)
  }
  function queueProgress(): void {
    if (progressTask !== null || path.value === null) return
    progressTask = tasks.begin({ phase: 'queued', kind: 'indexing', repoPath: path.value })
  }
  function retire(): void {
    if (nodes.value.size === 0) return
    retiredNodes.value = nodes.value
    retiredLayout.value = layout.value
  }
  function clearRetired(): void {
    if (retiredNodes.value.size === 0) return
    retiredNodes.value = new Map()
    retiredLayout.value = new Map()
  }

  function missingRange(): { first: number; count: number } | null {
    if (forcedRangeKey !== null && progressPath !== null) {
      const failed = messages.indexedRangeFailure(progressPath, forcedRangeKey)
      if (failed === undefined) forcedRangeKey = null
      else if (failed.first + failed.count <= indexedCount.value) return { first: failed.first, count: failed.count }
    }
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
  function retryRange(rangeKey: string): void {
    queueProgress()
    const attempts = Math.min((transientRangeAttempts.get(rangeKey) ?? 0) + 1,
      INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS)
    transientRangeAttempts.set(rangeKey, attempts)
    const delay = attempts >= INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS
      ? INDEX_RECOVERY_MS : INDEX_POLL_MS * INDEX_RETRY_MULTIPLIER ** (attempts - 1)
    rangeTimer ??= setTimeout(() => { rangeTimer = null; schedule() }, delay)
  }
  function retryInterruptedRange(rangeKey: string): void {
    queueProgress()
    const attempts = Math.min((interruptedRangeAttempts.get(rangeKey) ?? 0) + 1, INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS)
    interruptedRangeAttempts.set(rangeKey, attempts)
    const delay = attempts >= INDEX_TRANSIENT_RANGE_MAX_ATTEMPTS
      ? INDEX_RECOVERY_MS : INDEX_POLL_MS * INDEX_RETRY_MULTIPLIER ** (attempts - 1)
    rangeTimer ??= setTimeout(() => { rangeTimer = null; schedule() }, delay)
  }
  function recaptureChangedStatus(owned: number, code: string | undefined, failure: IndexedHistoryError | null): void {
    if ((recaptureStatus && timer !== null) || refChangeRecaptureExhausted(refChangeAttempts)) return
    snapshot.value = null
    recaptureStatus = true
    if (timer !== null) clearTimeout(timer)
    timer = null
    if (statusFailures >= INDEX_FAILURE_MAX_ATTEMPTS) return
    refChangeAttempts += 1
    if (refChangeRecaptureExhausted(refChangeAttempts)) {
      if (rangeTimer !== null) clearTimeout(rangeTimer)
      rangeTimer = null
      statusIpcError.value = failure
      statusError.value = INDEX_COPY.recaptureExhausted
      failProgress(INDEX_COPY.recaptureExhausted, code, true)
      if (progressTask !== null) tasks.abandon(progressTask)
      progressTask = null
      return
    }
    queueProgress()
    const delay = Math.max(statusFailures > INDEX_STATUS_RETRIES ? INDEX_RECOVERY_MS : 0,
      refChangeRecaptureDelayMs(refChangeAttempts))
    timer = setTimeout(() => { timer = null; void status(owned, true) }, delay)
  }
  function retryFailedRange(rangeKey: string): void {
    const failed = progressPath === null ? undefined : messages.indexedRangeFailure(progressPath, rangeKey)
    if (failed === undefined) return
    desired = { first: failed.first, count: failed.count }
    failed.attempts = 0
    forcedRangeKey = rangeKey
    transientRangeKey = rangeKey
    rangeFailures = 0
    transientRangeAttempts.delete(rangeKey)
    interruptedRangeAttempts.delete(rangeKey)
    transientRangeExhausted = false
    schedule()
  }
  function failRange(rangeKey: string, first: number, count: number, message: string, ipc: IndexedHistoryError | null, code?: string, exhausted = false): void {
    layoutPending.value = false
    if (progressPath === null || snapshot.value === null) return
    const repo = progressPath
    const previous = messages.indexedRangeFailure(repo, rangeKey)
    rangeFailures = exhausted ? Math.max(rangeFailures + 1, INDEX_FAILURE_MAX_ATTEMPTS) : rangeFailures + 1
    rangeError.value = message
    rangeIpcError.value = ipc
    if (exhausted || rangeFailures >= INDEX_FAILURE_MAX_ATTEMPTS) {
      transientRangeExhausted = true
      if (forcedRangeKey === rangeKey) forcedRangeKey = null
      if (progressTask !== null) tasks.abandon(progressTask)
      progressTask = null
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'indexing', repoPath: repo,
        identityKey: rangeKey })
      const failureId = tasks.fail(task, message, {
        available: () => messages.canRetryIndexedRange(repo, rangeKey),
        run: () => messages.retryIndexedRange(repo, rangeKey),
      }, true, code)
      messages.rememberIndexedRangeFailure({ repo, key: rangeKey, snapshot: snapshot.value, first: previous?.first ?? first,
        count: previous?.count ?? count, message, ipc,
        attempts: rangeFailures, failureId })
    }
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
    const retained = messages.indexedRangeFailures(repo).find(failed => failed.first === first && failed.count === count)
    if (retained !== undefined && retained.snapshot !== token) {
      retained.snapshot = token
      retained.attempts = 0
      transientRangeAttempts.delete(retained.key)
      interruptedRangeAttempts.delete(retained.key)
    }
    const rangeKey = retained?.key ?? JSON.stringify([token, first, count, pinnedSha.value])
    if (transientRangeKey !== rangeKey) {
      transientRangeKey = rangeKey
      rangeFailures = messages.indexedRangeFailure(repo, rangeKey)?.attempts ?? 0
      transientRangeExhausted = rangeFailures >= INDEX_FAILURE_MAX_ATTEMPTS
    }
    if (transientRangeExhausted) return
    const requestedIndexCount = indexedCount.value
    busy = true
    try {
      const result = await commands.getCommitRange(repo, { snapshot: token, start: first, count, pinnedSha: pinnedSha.value })
      if (disposed || owned !== generation || token !== snapshot.value) return
      if (result.status === 'error') {
        if (isRepositoryChangeCode(result.error.code)) {
          recaptureChangedStatus(owned, result.error.code, result.error)
          return
        }
        if (isTransientBusy(result.error)) {
          retryRange(rangeKey)
          return
        }
        if (isJobCancelled(result.error) || isJobSuperseded(result.error)) {
          retryInterruptedRange(rangeKey)
          return
        }
        failRange(rangeKey, first, count, errorMessage(result.error, INDEX_COPY.rangeUnavailable), result.error, result.error.code)
        return
      }
      const range = result.data
      if (range.snapshot !== token || range.start !== first || (range.nodes.length === 0 && !range.layoutPending) || range.nodes.length > count || !isCommitNodeArray(range.nodes)
        || !Array.isArray(range.layout) || range.layout.length !== range.nodes.length
        || range.layout.some((row, offset) => row.sha !== range.nodes[offset]?.sha || !Number.isSafeInteger(row.lane) || row.lane < 0 || !Array.isArray(row.edges))) {
        failRange(rangeKey, first, count, INDEX_COPY.invalidRange, null)
        return
      }
      const settled = layoutPending.value && !range.layoutPending
      const next = settled ? new Map<number, CommitNode>() : new Map(nodes.value)
      const nextLayout = settled ? new Map<number, GraphLayoutRow>() : new Map(layout.value)
      if (settled) nodesBySha.clear()
      range.nodes.forEach((node, offset) => {
        const position = first + offset
        const previous = next.get(position)
        if (previous !== undefined && previous.sha !== node.sha) nodesBySha.delete(previous.sha)
        next.set(position, node)
        nodesBySha.set(node.sha, node)
      })
      range.layout.forEach((row, offset) => nextLayout.set(first + offset, row))
      pruneIndexCache(next, desired.first, desired.count, node => nodesBySha.delete(node.sha))
      for (const key of nextLayout.keys()) if (!next.has(key)) nextLayout.delete(key)
      nodes.value = next
      layout.value = nextLayout
      progressed = range.nodes.length > 0
      if (progressed && !range.layoutPending) clearRetired()
      if (progressed && !range.layoutPending && isComplete.value && progressTask !== null) {
        tasks.settle(progressTask)
        progressTask = null
      }
      layoutPending.value = range.layoutPending || (pinnedSha.value !== null && indexedCount.value > requestedIndexCount)
      const completeRange = !layoutPending.value && range.nodes.length === count
        && Array.from({ length: count }, (_, offset) => first + offset)
          .every(position => nodes.value.has(position) && layout.value.has(position))
      if (completeRange) {
        refChangeAttempts = 0
        transientRangeAttempts.delete(rangeKey)
        interruptedRangeAttempts.delete(rangeKey)
        rangeFailures = 0
      }
      for (const failed of messages.indexedRangeFailures(repo)) {
        if (failed.key !== rangeKey || failed.first !== first || failed.count !== count
          || !completeRange) continue
        if (failed.failureId !== null) tasks.dismiss(failed.failureId)
        messages.dismissOperation('indexing', repo, null, failed.key)
        messages.resolveIndexedRangeFailure(repo, failed.key)
        if (forcedRangeKey === failed.key) forcedRangeKey = null
      }
      syncRangeError()
    } catch (reason: unknown) {
      if (owned !== generation || token !== snapshot.value) return
      const code = ipcErrorCode(reason)
      if (isRepositoryChangeCode(code)) {
        recaptureChangedStatus(owned, code, reason instanceof IpcApiError ? reason.ipcError : null)
      } else if (code !== undefined && isTransientBusy(reason)) {
        retryRange(rangeKey)
      } else if (isJobSuperseded(reason) || isJobCancelled(reason)) {
        retryInterruptedRange(rangeKey)
      } else {
        failRange(rangeKey, first, count, errorMessage(reason, INDEX_COPY.rangeUnavailable), reason instanceof IpcApiError ? reason.ipcError : null, ipcErrorCode(reason))
      }
    } finally {
      if (owned === generation) {
        busy = false
        if ((layoutPending.value || forcedRangeKey !== null) && rangeTimer === null) rangeTimer = setTimeout(() => { rangeTimer = null; schedule() }, INDEX_LAYOUT_POLL_MS)
        else if (rangeError.value !== null && !transientRangeExhausted && rangeTimer === null) rangeTimer = setTimeout(() => { rangeTimer = null; schedule() }, INDEX_RECOVERY_MS)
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
    if (disposed || owned !== generation) return
    if (statusFailures >= INDEX_FAILURE_MAX_ATTEMPTS) return
    const recover = statusFailures > INDEX_STATUS_RETRIES
    const retryFailed = recaptureStatus || recover
    const delay = recover ? INDEX_RECOVERY_MS : INDEX_POLL_MS * INDEX_RETRY_MULTIPLIER ** (statusFailures - 1)
    timer = setTimeout(() => { timer = null; void status(owned, retryFailed) }, delay)
  }
  function retryTransientStatus(owned: number): void {
    if (statusFailures >= INDEX_FAILURE_MAX_ATTEMPTS) return
    queueProgress()
    transientStatusAttempts = Math.min(transientStatusAttempts + 1, INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS)
    const recover = statusFailures > INDEX_STATUS_RETRIES
    const retryFailed = recaptureStatus || recover
    const delay = transientStatusAttempts >= INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS
      ? INDEX_RECOVERY_MS : Math.max(recover ? INDEX_RECOVERY_MS : 0,
        INDEX_POLL_MS * INDEX_RETRY_MULTIPLIER ** (transientStatusAttempts - 1))
    timer = setTimeout(() => { timer = null; void status(owned, retryFailed) }, delay)
  }
  function retryCancelledStatus(owned: number): void {
    if (statusFailures >= INDEX_FAILURE_MAX_ATTEMPTS) return
    queueProgress()
    timer = setTimeout(() => { timer = null; void status(owned, recaptureStatus) }, INDEX_RECOVERY_MS)
  }
  async function status(owned: number, retryFailed = false): Promise<void> {
    const repo = path.value
    if (repo === null || disposed) return
    const recaptureAttempt = refChangeAttempts
    try {
      const token = retryFailed ? null : snapshot.value
      const result = token === null
        ? await commands.getCommitIndexStatus(repo, filter.value, retryFailed)
        : await commands.getCommitIndexProgress(repo, token)
      if (owned !== generation || disposed || recaptureAttempt !== refChangeAttempts) return
      if (result.status === 'error') {
        if (isRepositoryChangeCode(result.error.code)) {
          recaptureChangedStatus(owned, result.error.code, result.error)
          return
        }
        if (isTransientBusy(result.error)) {
          retryTransientStatus(owned)
          return
        }
        if (isJobSuperseded(result.error) || isJobCancelled(result.error)) {
          retryCancelledStatus(owned)
          return
        }
        statusIpcError.value = result.error
        const message = errorMessage(result.error, INDEX_COPY.indexUnavailable)
        statusError.value = message
        failProgress(message, result.error.code)
        statusFailures += 1
        retryStatus(owned)
        return
      }
      const value = result.data
      if (token !== null && value.snapshot !== token || !Number.isSafeInteger(value.indexedCount) || value.indexedCount < 0 || typeof value.snapshot !== 'string' || typeof value.isComplete !== 'boolean'
        || !Array.isArray(value.refs) || !value.refs.every(isGraphPageRef)
        || new Set(value.refs.map(ref => ref.fullName)).size !== value.refs.length
        || value.refs.filter(ref => ref.isHead).length > 1
        || token !== null && JSON.stringify(refs.value) !== JSON.stringify(value.refs)
        || (value.totalCount !== null && (!Number.isSafeInteger(value.totalCount) || value.totalCount < value.indexedCount
          || (value.isComplete && value.totalCount !== value.indexedCount)))) {
        if (owned !== generation || disposed) return
        statusIpcError.value = null
        statusError.value = INDEX_COPY.invalidStatus
        failProgress(INDEX_COPY.invalidStatus)
        return
      }
      if (owned !== generation || disposed) return
      statusFailures = 0
      transientStatusAttempts = 0
      recaptureStatus = false
      if (value.indexedCount === 0 && value.isComplete) refChangeAttempts = 0
      statusError.value = null
      statusIpcError.value = null
      if (progressFailure !== null) tasks.dismiss(progressFailure)
      progressFailure = null
      useMessagesStore().dismissOperation('indexing', repo, null, null)
      if (snapshot.value !== null && snapshot.value !== value.snapshot) {
        transientRangeKey = null
      }
      syncRangeError()
      if (snapshot.value !== value.snapshot || (value.isComplete && !isComplete.value)) {
        retire()
        nodesBySha.clear(); nodes.value = new Map(); layout.value = new Map()
        layoutPending.value = false
      } else if (pinnedSha.value !== null && value.indexedCount > indexedCount.value) {
        layoutPending.value = true
      }
      snapshot.value = value.snapshot
      refs.value = value.refs
      totalCount.value = value.totalCount
      indexedCount.value = value.indexedCount
      isComplete.value = value.isComplete
      if (value.isComplete) previousCompleteCount = value.indexedCount
      trackProgress(repo, value.indexedCount, value.totalCount, value.isComplete)
      schedule()
      if (!value.isComplete) timer = setTimeout(() => { timer = null; void status(owned) }, INDEX_POLL_MS)
    } catch (reason: unknown) {
      if (owned !== generation || disposed || recaptureAttempt !== refChangeAttempts) return
      if (isRepositoryChangeCode(ipcErrorCode(reason))) {
        recaptureChangedStatus(owned, ipcErrorCode(reason), reason instanceof IpcApiError ? reason.ipcError : null)
      } else if (isTransientBusy(reason)) {
        retryTransientStatus(owned)
      } else if (isJobSuperseded(reason) || isJobCancelled(reason)) {
        retryCancelledStatus(owned)
      } else {
        statusIpcError.value = reason instanceof IpcApiError ? reason.ipcError : null
        const message = errorMessage(reason, INDEX_COPY.indexUnavailable)
        statusError.value = message
        failProgress(message, ipcErrorCode(reason))
        statusFailures += 1
        retryStatus(owned)
      }
    }
  }
  function reset(retryFailed: boolean, preserveRecapture = false): void {
    const filterKey = JSON.stringify(filter.value)
    const sameUnit = progressPath === path.value && progressFilter === filterKey
    if (!retryFailed && sameUnit && transientStatusAttempts >= INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS) return
    if ((!retryFailed || preserveRecapture) && sameUnit && refChangeRecaptureExhausted(refChangeAttempts)) return
    generation += 1
    if (progressPath !== null) {
      messages.unregisterIndexedRangeRetry(progressPath, rangeOwner)
      messages.unregisterIndexedHistoryRetry(progressPath, historyOwner)
    }
    if (progressPath !== path.value || progressFilter !== filterKey) previousCompleteCount = null
    else if (isComplete.value) previousCompleteCount = indexedCount.value
    releaseProgress()
    if (progressPath === path.value) retire()
    else clearRetired()
    progressPath = path.value
    if (progressPath !== null) {
      messages.registerIndexedRangeRetry(progressPath, rangeOwner, retryFailedRange)
      messages.registerIndexedHistoryRetry(progressPath, historyOwner, retry)
    }
    progressFilter = filterKey
    if (rangeTimer !== null) clearTimeout(rangeTimer)
    rangeTimer = null
    if (timer !== null) clearTimeout(timer)
    if (frame !== null) cancelAnimationFrame(frame)
    timer = null; frame = null; busy = false
    forcedRangeKey = null
    nodesBySha.clear(); nodes.value = new Map(); layout.value = new Map(); snapshot.value = null; refs.value = []; indexedCount.value = 0; totalCount.value = null; isComplete.value = false; statusError.value = null; rangeError.value = null; statusIpcError.value = null; layoutPending.value = false; statusFailures = 0; rangeFailures = 0; transientRangeKey = null; transientRangeExhausted = false
    recaptureStatus = false
    if ((retryFailed && !preserveRecapture) || !sameUnit) {
      transientStatusAttempts = 0
      refChangeAttempts = 0
    }
    if (!sameUnit) {
      transientRangeAttempts.clear()
      interruptedRangeAttempts.clear()
    }
    syncRangeError()
    desired = { first: 0, count: 60 }
    if (path.value !== null && previousCompleteCount === null) {
      progressTask = tasks.begin({ phase: 'queued', kind: 'indexing', repoPath: path.value })
    }
    void status(generation, retryFailed)
  }
  function restart(): void { reset(false) }
  function retry(code?: string): void {
    if (isRepositoryChangeCode(code)) {
      recaptureChangedStatus(generation, code, null)
      return
    }
    reset(true, code !== undefined)
  }
  watch([path, context, () => JSON.stringify(filter.value), pinnedSha], restart, { immediate: true })
  onScopeDispose(() => {
    disposed = true; generation += 1
    if (progressPath !== null) {
      messages.unregisterIndexedRangeRetry(progressPath, rangeOwner)
      messages.unregisterIndexedHistoryRetry(progressPath, historyOwner)
    }
    releaseProgress()
    if (rangeTimer !== null) clearTimeout(rangeTimer)
    rangeTimer = null
    if (timer !== null) clearTimeout(timer)
    if (frame !== null) cancelAnimationFrame(frame)
  })
  return { nodes, nodesBySha, layout, retiredNodes, retiredLayout, indexedCount, totalCount, isComplete, snapshot, refs, error, ipcError, layoutPending, request, restart, retry, reportStartupFailure }
}
