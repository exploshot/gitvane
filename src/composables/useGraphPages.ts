import { computed, markRaw, onScopeDispose, ref, shallowRef, watch } from 'vue'

import { errorMessage, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { appendPendingEdge } from '@/composables/graphPendingEdges'
import { graphSeedFilterFor } from '@/composables/graphSeedFilter'
import { graphPinFor } from '@/composables/graphPin'
import { graphPageRefsBySha, isGraphPageRef } from '@/composables/graphPageRefs'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { GRAPH_PAGES } from '@/constants/graphPages'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useSettingsStore } from '@/stores/settings'
import { useMessagesStore } from '@/stores/messages'
import { isGraphLayout, useRepositoryStore } from '@/stores/repository'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { BranchRef, GraphCursor, GraphPage, GraphPageRef, GraphRefsPage, IpcError, JobId, Result } from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const object = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null
const token = (value: unknown): value is string => typeof value === 'string' && value.length > 0 && value.length <= GRAPH_PAGES.tokenLimit
const oid = (value: unknown): value is string => typeof value === 'string' && /^[a-f0-9]{40}$/i.test(value)
const EMPTY_GRAPH_SELECTION = JSON.stringify([null, null, null])
const CANCELLATION_OPERATION = 'cancel'
type PageRetry = { available: () => boolean; run: () => Promise<boolean> }
const pageRetryOwners = new WeakMap<ReturnType<typeof useMessagesStore>, Map<string, Map<symbol, PageRetry>>>()
function pageRetry(messages: ReturnType<typeof useMessagesStore>, path: string): PageRetry | null {
  const owners = pageRetryOwners.get(messages)?.get(path)
  return owners === undefined ? null : [...owners.values()].reverse().find(owner => owner.available()) ?? null
}
function unregisterPageRetry(messages: ReturnType<typeof useMessagesStore>, path: string, owner: symbol): void {
  const paths = pageRetryOwners.get(messages)
  const owners = paths?.get(path)
  owners?.delete(owner)
  if (owners?.size === 0) paths?.delete(path)
}
const signature = (value: unknown): boolean => object(value) && typeof value.name === 'string' && typeof value.email === 'string'
  && typeof value.timestamp === 'number' && Number.isSafeInteger(value.timestamp)
  && typeof value.offsetMinutes === 'number' && Number.isSafeInteger(value.offsetMinutes)
export function isGraphPage(value: unknown): value is GraphPage {
  if (!object(value) || !token(value.snapshotId) || typeof value.hasMore !== 'boolean' || !Array.isArray(value.nodes)
    || value.nodes.length > useSettingsStore().settings.performance.graphPageSize || value.hasMore && value.nodes.length === 0) return false
  if (!Array.isArray(value.refs) || !value.refs.every(isGraphPageRef)) return false
  const refs = value.refs as GraphPageRef[]
  if (new Set(refs.map(ref => ref.fullName)).size !== refs.length || refs.filter(ref => ref.isHead).length > 1) return false
  if (value.truncation !== null && value.truncation !== 'nodeBudgetExhausted' && value.truncation !== 'responseSizeBudgetExhausted') return false
  if (value.hasMore !== (value.nextCursor !== null)) return false
  if (value.nextCursor !== null && (!object(value.nextCursor) || value.nextCursor.snapshotId !== value.snapshotId || !token(value.nextCursor.position))) return false
  if (!Array.isArray(value.openingRails) || value.openingRails.some(rail => rail !== null && (!Number.isSafeInteger(rail) || rail < 0))) return false
  return isGraphLayout(value.layout, value.nodes) && value.nodes.every(node => object(node) && oid(node.sha) && Array.isArray(node.parents) && node.parents.every(oid)
    && signature(node.author) && signature(node.committer) && typeof node.summary === 'string' && (node.body === null || typeof node.body === 'string'))
}

export function isGraphRefsPage(value: unknown): value is GraphRefsPage {
  if (!object(value) || !token(value.snapshotId) || !Array.isArray(value.refs)
    || !value.refs.every(isGraphPageRef)) return false
  const refs = value.refs as GraphPageRef[]
  return typeof value.totalRefs === 'number' && Number.isSafeInteger(value.totalRefs) && value.totalRefs >= 0 && value.totalRefs <= GRAPH_PAGES.maxRefs
    && (value.nextOffset === null || typeof value.nextOffset === 'number'
      && Number.isSafeInteger(value.nextOffset) && value.nextOffset >= 0)
    && new Set(refs.map(ref => ref.fullName)).size === refs.length
    && refs.filter(ref => ref.isHead).length <= 1
}

export function useGraphPages() {
  const repository = useRepositoryStore()
  const readCommands = commandsForOwner({})
  const busy = ref(false)
  const error = ref<string | null>(null)
  const initialized = ref(false)
  const more = ref(true)
  const truncated = ref(false)
  const cursor = shallowRef<GraphCursor | null>(null)
  const refsBySha = shallowRef<Map<string, BranchRef[]> | null>(null)
  let snapshot: string | null = null
  let snapshotRefs: GraphPageRef[] | null = null
  let generation = 0
  let disposed = false
  const queryKey = `history-pages-${crypto.randomUUID()}`
  const activeJob = shallowRef<JobId | null>(null)
  let pendingEdges = new Map<string, number[]>()
  let ownedGraph = repository.commitGraph
  const messages = useMessagesStore()
  const failureKey = (path: string | null) => `history-pages:${JSON.stringify(path)}`
  const cancellationFailureKey = (context: string, job: JobId) =>
    JSON.stringify([context, CANCELLATION_OPERATION, job.queryKey, job.sequence])
  function reportFailure(message: string, context: string, path: string | null, retry?: () => Promise<void>,
    messageKey = failureKey(path)): void {
    error.value = message
    messages.add({ key: messageKey, severity: 'error',
      source: GRAPH_PAGES.errorSource, text: message,
      action: { label: GRAPH_PAGES.retry,
        disabled: () => retry === undefined ? path === null || pageRetry(messages, path) === null
          : disposed || context !== scope() || busy.value || repository.repoPath === null || repository.loadState !== 'ready',
        run: async () => {
          if (retry !== undefined) await retry()
          else if (path !== null) await pageRetry(messages, path)?.run()
        } } })
  }
  const pinnedSha = () => {
    const pinned = graphPinFor(repository.repoPath)
    return pinned === null ? null : repository.branches.find(branch => branch.fullName === pinned)?.targetSha ?? null
  }
  const scope = () => JSON.stringify([repository.activeTabId, repository.activeTabEpoch, repository.repoPath,
    repository.loadGeneration, graphSeedFilterFor(repository.repoPath), graphPinFor(repository.repoPath), pinnedSha()])
  useBackgroundStatusTask({ kind: 'component-progress', active: () => busy.value,
    repoPath: () => repository.repoPath, subject: () => GRAPH_PAGES.loading,
    identityKey: () => failureKey(repository.repoPath), job: () => activeJob.value, publishMessage: false,
    failure: () => error.value })
  let ownedScope = scope()

  async function requestCancellation(job: JobId, context: string, cancellation: number): Promise<void> {
    const available = () => !disposed && context === scope()
    const current = () => available() && cancellation === generation
    const retry = () => requestCancellation(job, context, generation)
    const messageKey = cancellationFailureKey(context, job)
    const source = { kind: 'component-progress' as const, repoPath: repository.repoPath,
      subject: GRAPH_PAGES.loading, identityKey: messageKey }
    const failed = (message: string, code?: string) => {
      reportFailure(message, context, repository.repoPath, retry, messageKey)
      useBackgroundTasksStore().recordFailure(source, message, {
        available, run: () => { void retry() },
      }, false, code, false, messageKey)
    }
    const resolved = () => {
      error.value = null
      useBackgroundTasksStore().resolveFailure(source)
      useMessagesStore().dismissKey(messageKey)
    }
    try {
      const result = await commands.cancelJob({ job, reason: 'requestedByUser' })
      if (!current()) return
      if (result.status === 'error' && result.error.code !== 'job_not_found'
        && !isNonFailureOperation(result.error)) failed(result.error.message, result.error.code)
      else resolved()
    } catch (reason: unknown) {
      if (!current()) return
      if (isNonFailureOperation(reason)) resolved()
      else failed(errorMessage(reason, GRAPH_PAGES.cancelFailed))
    }
  }
  async function stop(report: boolean): Promise<void> {
    const job = activeJob.value
    const cancellation = ++generation
    const context = scope()
    busy.value = false
    activeJob.value = null
    if (job === null) return
    if (report) await requestCancellation(job, context, cancellation)
    else {
      try { await commands.cancelJob({ job, reason: 'requestedByUser' }) }
      catch { return }
    }
  }
  function cancel(): Promise<void> { return stop(true) }
  function reset(): void {
    void stop(false)
    initialized.value = false; more.value = true; truncated.value = false
    cursor.value = null; snapshot = null; snapshotRefs = null; refsBySha.value = null; error.value = null
    pendingEdges = new Map()
    ownedGraph = repository.commitGraph; ownedScope = scope()
  }
  watch(() => [scope(), repository.commitGraph] as const,
    ([context, graph]) => {
      if (context !== ownedScope || graph !== ownedGraph) reset()
    }, { flush: 'sync' })
  watch(() => repository.graphRefreshRevision, () => {
    if (scope() === ownedScope && (initialized.value || busy.value)) reset()
  }, { flush: 'sync' })

  async function readPage<T>(read: (job: JobId) => Promise<Result<T, IpcError>>, current: () => boolean): Promise<Result<T, IpcError> | null> {
    for (let attempt = 1; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      const job = await issueJobId(queryKey)
      if (!current()) return null
      activeJob.value = job
      try {
        const result = await read(job)
        if (!current()) return null
        if (result.status !== 'error' || !isTransientBusy(result.error) || attempt === TRANSIENT_READ_RETRY.attempts) return result
      } catch (reason: unknown) {
        if (!current() || !isTransientBusy(reason) || attempt === TRANSIENT_READ_RETRY.attempts) throw reason
      } finally {
        if (activeJob.value === job) activeJob.value = null
      }
      await new Promise<void>(resolve => setTimeout(resolve,
        TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1)))
      if (!current()) return null
    }
    return null
  }

  async function loadMore(target: string | null = null): Promise<boolean> {
    if (disposed || busy.value || repository.repoPath === null || repository.loadState !== 'ready') return false
    if (target !== null && !oid(target)) { error.value = GRAPH_PAGES.invalid; return false }
    if (target !== null && repository.commitGraph.some(node => node.sha === target)) return true
    if (initialized.value && !more.value) {
      if (target !== null) error.value = truncated.value ? GRAPH_PAGES.unavailable : GRAPH_PAGES.missing
      return target === null
    }
    const path = repository.repoPath
    const context = scope()
    const run = ++generation
    const current = () => !disposed && run === generation && context === scope() && repository.loadState === 'ready'
    busy.value = true; error.value = null
    const oldCount = repository.commitGraph.length
    try {
      const performance = useSettingsStore().settings.performance
      while (current()) {
        const previous = initialized.value ? repository.commitGraph : []
        if (previous.length >= performance.graphNodeLimit) {
          more.value = false
          truncated.value = true
          if (target !== null) error.value = GRAPH_PAGES.unavailable
          return target === null
        }
        const requestedCursor = cursor.value
        const result = await readPage(job => readCommands.getCommitGraphPage(path, { cursor: requestedCursor,
          limit: Math.min(performance.graphPageSize, performance.graphNodeLimit - previous.length),
          seedFilter: graphSeedFilterFor(path), pinnedSha: pinnedSha() }, job), current)
        if (!current() || result === null) return false
        if (isSuperseded(result)) return false
        if (result.status === 'error') {
          if (!isNonFailureOperation(result.error)) reportFailure(result.error.message, context, path)
          return false
        }
        const page = result.data
        if (!isGraphPage(page) || snapshot !== null && snapshot !== page.snapshotId
          || requestedCursor !== null && page.nextCursor?.position === requestedCursor.position) throw new Error(GRAPH_PAGES.invalid)
        let pageRefs = snapshotRefs
        if (isRemoteRepository(path)) {
          if (pageRefs !== null && JSON.stringify(pageRefs) !== JSON.stringify(page.refs)) throw new Error(GRAPH_PAGES.invalid)
          pageRefs = page.refs
        } else {
          if (page.refs.length !== 0) throw new Error(GRAPH_PAGES.invalid)
        }
        if (pageRefs === null) {
          const refs: GraphPageRef[] = []
          const names = new Set<string>()
          let offset: number | null = 0
          let totalRefs: number | null = null
          while (offset !== null && current()) {
            const requestedOffset: number = offset
            const refsResult = await readPage(job => readCommands.getCommitGraphRefsPage(path,
              { snapshotId: page.snapshotId, offset: requestedOffset }, job), current)
            if (!current() || refsResult === null) return false
            if (isSuperseded(refsResult)) return false
            if (refsResult.status === 'error') {
              if (!isNonFailureOperation(refsResult.error)) reportFailure(refsResult.error.message, context, path)
              return false
            }
            const refsPage = refsResult.data
            if (!isGraphRefsPage(refsPage) || refsPage.snapshotId !== page.snapshotId
              || totalRefs !== null && totalRefs !== refsPage.totalRefs
              || refsPage.nextOffset !== null && (refsPage.refs.length === 0 || refsPage.nextOffset !== requestedOffset + refsPage.refs.length)
              || refs.some(ref => ref.isHead) && refsPage.refs.some(ref => ref.isHead)) throw new Error(GRAPH_PAGES.invalid)
            totalRefs = refsPage.totalRefs
            for (const entry of refsPage.refs) {
              if (names.has(entry.fullName)) throw new Error(GRAPH_PAGES.invalid)
              names.add(entry.fullName)
              refs.push(entry)
            }
            offset = refsPage.nextOffset
          }
          if (!current()) return false
          if (refs.length !== totalRefs) throw new Error(GRAPH_PAGES.invalid)
          pageRefs = refs
        }
        const previousLayout = initialized.value ? repository.commitGraphLayout : []
        if (previous.length + page.nodes.length > performance.graphNodeLimit) throw new Error(GRAPH_PAGES.invalid)
        const ids = new Set(previous.map(node => node.sha))
        for (const node of page.nodes) {
          if (ids.has(node.sha)) throw new Error(GRAPH_PAGES.invalid)
          ids.add(node.sha)
        }
        snapshotRefs = pageRefs
        snapshot = page.snapshotId; cursor.value = page.nextCursor
        more.value = page.hasMore; truncated.value = page.truncation !== null
        const layout = previousLayout.concat(page.layout.map((row, index) => ({ ...row, row: previous.length + index })))
        const nextPending = new Map(pendingEdges)
        page.nodes.forEach((node, index) => {
          const row = layout[previous.length + index]!
          node.parents.forEach(parent => {
            if (row.edges.some(edge => edge.parentSha === parent)) return
            appendPendingEdge(nextPending, parent, previous.length + index)
          })
        })
        page.nodes.forEach((node, index) => {
          const parentRow = previous.length + index
          const parentLane = layout[parentRow]!.lane
          for (const childRow of nextPending.get(node.sha) ?? []) {
            const child = layout[childRow]!
            layout[childRow] = { ...child, edges: [...child.edges, { parentSha: node.sha, parentLane, parentRow }] }
          }
          nextPending.delete(node.sha)
        })
        pendingEdges = nextPending
        ownedGraph = markRaw(previous.concat(page.nodes))
        refsBySha.value = graphPageRefsBySha(pageRefs, repository.branches)
        repository.commitGraph = ownedGraph
        repository.commitGraphLayout = markRaw(layout)
        initialized.value = true
        messages.dismissKey(failureKey(path))
        if (target !== null && ids.has(target)) return true
        if (repository.commitGraph.length >= performance.graphNodeLimit && page.hasMore) {
          more.value = false
          truncated.value = true
          if (target !== null) error.value = GRAPH_PAGES.unavailable
          return target === null
        }
        if (!page.hasMore) {
          if (target !== null) error.value = truncated.value ? GRAPH_PAGES.unavailable : GRAPH_PAGES.missing
          return target === null
        }
        if (target === null && repository.commitGraph.length > oldCount) return true
        await new Promise<void>(resolve => setTimeout(resolve, GRAPH_PAGES.yieldDelayMs))
      }
      return false
    } catch (reason: unknown) {
      if (current() && !isNonFailureOperation(reason)) {
        const message = errorMessage(reason, GRAPH_PAGES.invalid)
        reportFailure(message, context, path)
      }
      return false
    } finally {
      if (run === generation) { busy.value = false; activeJob.value = null }
    }
  }
  watch(() => JSON.stringify([graphSeedFilterFor(repository.repoPath), graphPinFor(repository.repoPath), pinnedSha()]), (selection, previous) => {
    if ((previous === undefined && selection === EMPTY_GRAPH_SELECTION) || selection === previous) return
    reset()
    ownedGraph = markRaw([])
    repository.commitGraph = ownedGraph
    repository.commitGraphLayout = markRaw([])
    void loadMore()
  }, { flush: 'post', immediate: true })
  function restart(): Promise<boolean> { reset(); return loadMore() }
  const retryOwner = Symbol()
  let registeredPath: string | null = null
  watch(() => repository.repoPath, path => {
    if (registeredPath !== null) unregisterPageRetry(messages, registeredPath, retryOwner)
    registeredPath = path
    if (path === null) return
    let paths = pageRetryOwners.get(messages)
    if (paths === undefined) { paths = new Map(); pageRetryOwners.set(messages, paths) }
    let owners = paths.get(path)
    if (owners === undefined) { owners = new Map(); paths.set(path, owners) }
    owners.set(retryOwner, { available: () => !disposed && repository.repoPath === path && !busy.value
      && repository.loadState === 'ready', run: () => loadMore() })
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    disposed = true
    if (registeredPath !== null) unregisterPageRetry(messages, registeredPath, retryOwner)
    void stop(false)
  })
  return { busy, error, initialized, more, truncated, refsBySha, loadMore, cancel, restart,
    message: computed(() => busy.value ? GRAPH_PAGES.loading : !initialized.value ? null : more.value ? null : truncated.value ? GRAPH_PAGES.limited : GRAPH_PAGES.complete) }
}
