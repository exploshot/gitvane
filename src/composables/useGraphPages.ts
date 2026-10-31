import { computed, markRaw, onScopeDispose, ref, shallowRef, triggerRef, watch } from 'vue'

import { abandonedWait, errorMessage, ipcErrorCode, isNonFailureOperation, retryTransientRead, toIpcError } from '@/utils/ipcError'
import { isRepositoryChangeCode } from '@/utils/transientErrors'
import { appendPendingEdge } from '@/composables/graphPendingEdges'
import { graphSeedFilterFor } from '@/composables/graphSeedFilter'
import { graphPinFor } from '@/composables/graphPin'
import { graphPageRefsBySha, isGraphPageRef } from '@/composables/graphPageRefs'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { GRAPH_PAGES } from '@/constants/graphPages'
import { IPC_GRAPH_CURSOR_ERROR_CODE } from '@/constants/ipcContract'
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
const GRAPH_PAGE_FAILURE_KIND = 'history-pages'
type PageRetry = { available: () => boolean; run: (context: string, page: number) => Promise<boolean> }
const pageRetryOwners = shallowRef(new WeakMap<ReturnType<typeof useMessagesStore>, Map<string, Map<symbol, PageRetry>>>())
function pageRetry(messages: ReturnType<typeof useMessagesStore>, path: string): PageRetry | null {
  const owners = pageRetryOwners.value.get(messages)?.get(path)
  return owners === undefined ? null : [...owners.values()].reverse().find(owner => owner.available()) ?? null
}
function unregisterPageRetry(messages: ReturnType<typeof useMessagesStore>, path: string, owner: symbol): void {
  const scopes = pageRetryOwners.value.get(messages)
  const owners = scopes?.get(path)
  if (owners?.delete(owner)) triggerRef(pageRetryOwners)
  if (owners?.size !== 0) return
  scopes?.delete(path)
  for (const item of messages.items) {
    if (item.failure?.kind === GRAPH_PAGE_FAILURE_KIND && item.failure.repository === path && item.action !== undefined) {
      messages.retireAction(item.id, item.action)
    }
  }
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
  let loadedPages = 0
  let failedPage = 0
  let generation = 0
  let disposed = false
  let snapshotRetryTimer: ReturnType<typeof setTimeout> | null = null
  const queryKey = `history-pages-${crypto.randomUUID()}`
  const activeJob = shallowRef<JobId | null>(null)
  let pendingEdges = new Map<string, number[]>()
  let ownedGraph = repository.commitGraph
  const messages = useMessagesStore()
  const backgroundTasks = useBackgroundTasksStore()
  const failureKey = (context: string) => `${GRAPH_PAGE_FAILURE_KIND}:${context}`
  const cancellationFailureKey = (context: string, job: JobId) =>
    JSON.stringify([context, CANCELLATION_OPERATION, job.queryKey, job.sequence])
  function reportFailure(message: string, context: string, code?: string): void {
    error.value = message
    failedPage = loadedPages + 1
    const retryPage = failedPage
    const path = repository.repoPath
    messages.add({ key: failureKey(context), failure: { kind: GRAPH_PAGE_FAILURE_KIND, code, repository: path }, severity: 'error',
      source: GRAPH_PAGES.errorSource, text: message,
      action: { label: GRAPH_PAGES.retry, identity: failureKey(context),
        disabled: () => path === null || pageRetry(messages, path) === null,
        run: async () => {
          if (path === null) return
          const owner = pageRetry(messages, path)
          if (owner === null || !await owner.run(context, retryPage)) return
          messages.dismissKey(failureKey(context))
          backgroundTasks.resolveFailure({ kind: 'component-progress', repoPath: path,
            subject: GRAPH_PAGES.loading, identityKey: failureKey(context) })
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
    identityKey: () => failureKey(scope()), job: () => activeJob.value,
    retryJob: () => { void restart() }, publishMessage: false,
    failure: () => error.value })
  let ownedScope = scope()

  async function requestCancellation(job: JobId, context: string, cancellation: number): Promise<void> {
    const current = () => !disposed && context === scope() && cancellation === generation
    const messageKey = cancellationFailureKey(context, job)
    const source = { kind: 'component-progress' as const, repoPath: repository.repoPath,
      subject: GRAPH_PAGES.loading, identityKey: messageKey }
    const retrying = ref(false)
    const available = () => !retrying.value
    const failed = (message: string, updateError: boolean, code?: string) => {
      if (updateError) error.value = message
      messages.add({ key: messageKey, severity: 'error', source: GRAPH_PAGES.errorSource,
        text: message, action: { label: GRAPH_PAGES.retry, identity: messageKey,
          disabled: () => !available(), run: retry } }, { replace: true })
      backgroundTasks.recordFailure(source, message, {
        available, run: () => { void retry() },
      }, false, code, false, messageKey)
    }
    const resolved = (updateError: boolean) => {
      if (updateError) error.value = null
      backgroundTasks.resolveFailure(source)
      messages.dismissKey(messageKey)
    }
    async function execute(accepted: () => boolean, updateError: boolean): Promise<void> {
      try {
        const result = await commands.cancelJob({ job, reason: 'requestedByUser' })
        if (!accepted()) return
        if (result.status === 'error' && result.error.code !== 'job_not_found'
          && !isNonFailureOperation(result.error)) failed(result.error.message, updateError, result.error.code)
        else resolved(updateError)
      } catch (reason: unknown) {
        if (!accepted()) return
        if (isNonFailureOperation(reason)) resolved(updateError)
        else failed(errorMessage(reason, GRAPH_PAGES.cancelFailed), updateError)
      }
    }
    async function retry(): Promise<void> {
      if (retrying.value) return
      retrying.value = true
      try { await execute(() => true, false) }
      finally { retrying.value = false }
    }
    await execute(current, true)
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
    if (snapshotRetryTimer !== null) clearTimeout(snapshotRetryTimer)
    snapshotRetryTimer = null
    initialized.value = false; more.value = true; truncated.value = false
    cursor.value = null; snapshot = null; snapshotRefs = null; refsBySha.value = null; error.value = null
    loadedPages = 0
    if (ownedScope !== scope()) failedPage = 0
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

  const refRace = (code: string, cursorBound: boolean) => isRepositoryChangeCode(code)
    || cursorBound && code === IPC_GRAPH_CURSOR_ERROR_CODE

  async function readPage<T>(read: (job: JobId) => Promise<Result<T, IpcError>>, current: () => boolean): Promise<Result<T, IpcError> | null> {
    const result = await retryTransientRead(async (): Promise<Result<T, IpcError>> => {
      const job = await issueJobId(queryKey)
      if (!current()) return abandonedWait<T>()
      activeJob.value = job
      try { return await read(job) }
      catch (reason: unknown) {
        if (isRepositoryChangeCode(ipcErrorCode(reason))) return { status: 'error', error: toIpcError(reason, GRAPH_PAGES.invalid) }
        throw reason
      } finally {
        if (activeJob.value === job) activeJob.value = null
      }
    }, { wait: current, retryRepositoryChange: false })
    return current() ? result : null
  }

  async function loadMore(target: string | null = null, minimumPage: number | null = null): Promise<boolean> {
    if (disposed || busy.value || repository.repoPath === null || repository.loadState !== 'ready') return false
    if (snapshotRetryTimer !== null) clearTimeout(snapshotRetryTimer)
    snapshotRetryTimer = null
    if (target !== null && !oid(target)) { error.value = GRAPH_PAGES.invalid; return false }
    if (target !== null && repository.commitGraph.some(node => node.sha === target)) return true
    const reachedMinimumPage = () => minimumPage === null || loadedPages >= minimumPage
    if (initialized.value && !more.value) {
      if (target !== null) error.value = truncated.value ? GRAPH_PAGES.unavailable : GRAPH_PAGES.missing
      return target === null && reachedMinimumPage()
    }
    const path = repository.repoPath
    const context = scope()
    const requiredPage = Math.max(minimumPage ?? loadedPages + 1, failedPage)
    const run = ++generation
    const current = () => !disposed && run === generation && context === scope() && repository.loadState === 'ready'
    let snapshotRestarts = 0
    const restartMovedSnapshot = () => {
      snapshotRestarts += 1
      initialized.value = false; more.value = true; truncated.value = false
      cursor.value = null; snapshot = null; snapshotRefs = null
      loadedPages = 0; pendingEdges = new Map()
      if (snapshotRestarts > GRAPH_PAGES.snapshotRestartLimit) {
        snapshotRetryTimer = setTimeout(() => {
          snapshotRetryTimer = null
          if (current()) void loadMore(target, minimumPage)
        }, GRAPH_PAGES.snapshotRetryMs)
        return false
      }
      return current()
    }
    busy.value = true; error.value = null
    try {
      const performance = useSettingsStore().settings.performance
      paging: while (current()) {
        const previous = initialized.value ? repository.commitGraph : []
        if (previous.length >= performance.graphNodeLimit) {
          more.value = false
          truncated.value = true
          if (target !== null) error.value = GRAPH_PAGES.unavailable
          return target === null && reachedMinimumPage()
        }
        const requestedCursor = cursor.value
        const result = await readPage(job => readCommands.getCommitGraphPage(path, { cursor: requestedCursor,
          limit: Math.min(performance.graphPageSize, performance.graphNodeLimit - previous.length),
          seedFilter: graphSeedFilterFor(path), pinnedSha: pinnedSha() }, job), current)
        if (!current() || result === null) return false
        if (isSuperseded(result)) return false
        if (result.status === 'error') {
          if (refRace(result.error.code, requestedCursor !== null)) {
            if (!restartMovedSnapshot()) return false
            continue
          }
          if (!isNonFailureOperation(result.error)) reportFailure(result.error.message, context, result.error.code)
          return false
        }
        const page = result.data
        if (!isGraphPage(page) || page.nodes.length > performance.graphNodeLimit
          || requestedCursor !== null && page.nextCursor?.position === requestedCursor.position) throw new Error(GRAPH_PAGES.invalid)
        if (snapshot !== null && snapshot !== page.snapshotId) {
          if (!restartMovedSnapshot()) return false
          continue
        }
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
              if (refRace(refsResult.error.code, true)) {
                if (!restartMovedSnapshot()) return false
                continue paging
              }
              if (!isNonFailureOperation(refsResult.error)) reportFailure(refsResult.error.message, context, refsResult.error.code)
              return false
            }
            const refsPage = refsResult.data
            if (!isGraphRefsPage(refsPage)) throw new Error(GRAPH_PAGES.invalid)
            if (refsPage.snapshotId !== page.snapshotId) {
              if (!restartMovedSnapshot()) return false
              continue paging
            }
            if (totalRefs !== null && totalRefs !== refsPage.totalRefs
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
        loadedPages += 1
        if (loadedPages >= failedPage && failedPage > 0) {
          failedPage = 0
          messages.dismissKey(failureKey(context))
        }
        if (target !== null && ids.has(target)) return true
        if (repository.commitGraph.length >= performance.graphNodeLimit && page.hasMore) {
          more.value = false
          truncated.value = true
          if (target !== null) error.value = GRAPH_PAGES.unavailable
          return target === null && reachedMinimumPage()
        }
        if (!page.hasMore) {
          if (target !== null) error.value = truncated.value ? GRAPH_PAGES.unavailable : GRAPH_PAGES.missing
          return target === null && reachedMinimumPage()
        }
        if (target === null && loadedPages >= requiredPage) return true
        await new Promise<void>(resolve => setTimeout(resolve, GRAPH_PAGES.yieldDelayMs))
      }
      return false
    } catch (reason: unknown) {
      if (current() && !isNonFailureOperation(reason)) {
        const message = errorMessage(reason, GRAPH_PAGES.invalid)
        reportFailure(message, context, ipcErrorCode(reason))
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
  function restartThroughPage(page: number): Promise<boolean> { reset(); return loadMore(null, page) }
  const retryOwner = Symbol()
  let registeredPath: string | null = null
  watch(scope, context => {
    const nextPath = repository.repoPath
    if (registeredPath !== null && registeredPath !== nextPath) unregisterPageRetry(messages, registeredPath, retryOwner)
    registeredPath = nextPath
    if (registeredPath === null) return
    let scopes = pageRetryOwners.value.get(messages)
    if (scopes === undefined) { scopes = new Map(); pageRetryOwners.value.set(messages, scopes) }
    let owners = scopes.get(registeredPath)
    if (owners === undefined) { owners = new Map(); scopes.set(registeredPath, owners) }
    owners.set(retryOwner, { available: () => !disposed && scope() === context && !busy.value
      && repository.loadState === 'ready', run: (failedContext, page) => failedContext === context
        ? loadMore(null, page) : restartThroughPage(page) })
    triggerRef(pageRetryOwners)
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    disposed = true
    if (snapshotRetryTimer !== null) clearTimeout(snapshotRetryTimer)
    if (registeredPath !== null) unregisterPageRetry(messages, registeredPath, retryOwner)
    void stop(false)
  })
  return { busy, error, initialized, more, truncated, refsBySha, loadMore, cancel, restart,
    message: computed(() => busy.value ? GRAPH_PAGES.loading : !initialized.value ? null : more.value ? null : truncated.value ? GRAPH_PAGES.limited : GRAPH_PAGES.complete) }
}
