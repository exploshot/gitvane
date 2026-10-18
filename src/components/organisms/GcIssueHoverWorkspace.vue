<script setup lang="ts">
import { computed, nextTick, onMounted, onScopeDispose, provide, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { useIssueTrackerAssets } from '@/composables/useIssueTrackerAssets'
import { useIssueAvatarAssets } from '@/composables/useIssueAvatarAssets'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { useIssueHovercard } from '@/composables/useIssueHovercard'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import type { IssueProviderContext } from '@/composables/issueReferences'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import { REPOSITORY_ISSUES_COPY, TRACKER_HOVER_LOOKUP_CONCURRENCY } from '@/constants/repositoryIssues'
import { ISSUE_HOVER, ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/api/ipcCommands'
import { cancelIssueTrackerPreview, getIssueTrackerPreview, warmIssueTrackerPreviews } from '@/api/issuePreview'
import type { ProviderRepository, RepositoryTrackerBinding, TrackerIssuePreview } from '@/types/generated/bindings'

const props = defineProps<{ view: string }>()
const workspace = useWorkspaceStore()
const tracker = useIssueTrackerStore()
const messages = useMessagesStore()
const backgroundTasks = useBackgroundTasksStore()
const { bindings } = storeToRefs(tracker)
const retainedBindings = ref<{ tabId: string; repoPath: string; bindings: RepositoryTrackerBinding[] } | null>(null)
const provider = ref<IssueProviderContext | null>(null)
const providerRepository = ref<ProviderRepository | null>(null)
const reviewRepository = ref<string | null>(null)
const mappingRetry = ref(0)
let disposed = false
type IssueSource = 'provider' | 'tracker'
type IssueSourceOperation = 'link' | 'mapping' | 'hover' | 'warm' | 'open'
async function retryMapping(): Promise<void> { mappingRetry.value += 1 }
async function retryReviewMapping(): Promise<void> {
  reviewRepository.value = null
  await retryMapping()
}
async function retryBusyRead<T>(read: () => Promise<T>, failure: (value: T) => unknown): Promise<T> {
  for (let attempt = 1; ; attempt += 1) {
    let value: T
    try {
      value = await read()
    } catch (reason: unknown) {
      if (!isTransientBusy(reason) || attempt >= ISSUE_HOVER.busyMaxAttempts) throw reason
      await new Promise<void>(resolve => setTimeout(resolve, ISSUE_HOVER.delayMs))
      continue
    }
    if (!isTransientBusy(failure(value)) || attempt >= ISSUE_HOVER.busyMaxAttempts) return value
    await new Promise<void>(resolve => setTimeout(resolve, ISSUE_HOVER.delayMs))
  }
}
function sourceKey(source: IssueSource, connectionId: string, operation: IssueSourceOperation, subject: string): string {
  return `issue-source:${JSON.stringify([source, props.view === 'review' && operation === 'mapping' ? reviewIdentity.value : path.value,
    connectionId, operation, subject])}`
}
function dismissSource(source: IssueSource, connectionId: string, operation: IssueSourceOperation, subject: string): void {
  if (disposed) return
  messages.dismissKey(sourceKey(source, connectionId, operation, subject))
}
function sourceFailure(source: IssueSource, connectionId: string, detail: string, operation: IssueSourceOperation,
  subject: string, retry: () => Promise<void>, reason?: unknown, exhaustedBusy = false): void {
  if (disposed) return
  if (isNonFailureOperation(reason) || (isTransientBusy(reason) && !exhaustedBusy)) return
  if (source === 'provider' && props.view === 'repository') return
  const key = sourceKey(source, connectionId, operation, subject)
  const ownerView = props.view
  const ownerReview = reviewIdentity.value
  const ownerPath = path.value
  const ownerTab = () => workspace.tabs.find(tab => ownerView === 'review'
    ? tab.kind === 'review' && JSON.stringify([tab.review, tab.localReview]) === ownerReview
    : tab.kind === 'repository' && tab.available && tab.repoPath === ownerPath)
  messages.add({ key, severity: 'error', source: REPOSITORY_ISSUES_COPY.title,
    failure: { kind: source === 'provider' ? 'issues' : 'tracker-issues',
    code: ipcErrorCode(reason), provider: source === 'tracker' ? connectionId : null, repository: path.value },
    text: source === 'provider' ? REPOSITORY_ISSUES_COPY.loadFailed : REPOSITORY_ISSUES_COPY.trackerFailed, detail,
    action: { label: REPOSITORY_ISSUES_COPY.retryDetail,
      disabled: () => ownerTab() === undefined,
      run: async () => {
        const tab = ownerTab()
        if (tab === undefined) return
        const changed = workspace.activeTabId !== tab.id
        if (changed && !workspace.activateTab(tab.id)) return
        await nextTick()
        if (changed && (operation === 'link' || operation === 'mapping')) return
        await retry()
      } } }, { toast: false })
}
function providerMappingFailure(error: unknown, connectionId: string, subject: string): void {
  if (classifyProviderRepositoryError(error) === 'error') {
    sourceFailure('provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable, 'mapping', subject,
      retryMapping, error, isTransientBusy(error))
  }
}
const repositoryTabs = computed(() => workspace.tabs.filter(tab => tab.kind === 'repository' && tab.available))
const repositoryTabIdentities = computed(() => repositoryTabs.value.map(tab => ({ id: tab.id, repoPath: tab.repoPath })))
const reviewing = computed(() => props.view === 'review' && workspace.activeTab?.kind === 'review')
const providerReview = computed(() => reviewing.value && workspace.activeTab?.kind === 'review'
  && workspace.activeTab.reviewSource === 'provider' ? workspace.activeTab.review : null)
const reviewIdentity = computed(() => workspace.activeTab?.kind === 'review'
  ? JSON.stringify([workspace.activeTab.review, workspace.activeTab.localReview]) : null)
watch(() => [workspace.activeTabId, props.view, reviewIdentity.value], () => { reviewRepository.value = null }, { flush: 'sync' })
watch(repositoryTabIdentities, (current, previous) => {
  if (reviewRepository.value === null) return
  const selected = previous.find(tab => tab.repoPath === reviewRepository.value)
  if (selected === undefined) return
  reviewRepository.value = current.find(tab => tab.id === selected.id)?.repoPath ?? null
}, { flush: 'sync' })
watch(() => [workspace.activeTabId, props.view, reviewIdentity.value, repositoryTabIdentities.value, mappingRetry.value], async () => {
  const active = workspace.activeTab
  if (props.view !== 'review' || active?.kind !== 'review') return
  if (active.reviewSource === 'local') { reviewRepository.value = active.repoPath; return }
  if (reviewRepository.value !== null) return
  const identity = reviewIdentity.value
  const tabsIdentity = repositoryTabIdentities.value
  const results = await Promise.all(repositoryTabs.value.map(async tab => {
    const repoPath = tab.repoPath
    if (repoPath === null) return { path: null, failed: false, reason: null }
    try {
      const link = await retryBusyRead(() => resolveRepositoryIssueProviderLink(repoPath),
        value => value.kind === 'error' ? value : null)
      if (link.kind === 'error') return { path: null, failed: true, reason: link }
      return {
        path: link.kind === 'connected' && link.connectionId === active.review.connectionId
          && link.repository.fullPath === active.review.fullPath ? repoPath : null,
        failed: false,
        reason: null,
      }
    } catch (reason: unknown) { return { path: null, failed: true, reason } }
  }))
  if (disposed || identity !== reviewIdentity.value || tabsIdentity !== repositoryTabIdentities.value
    || workspace.activeTabId !== active.id || reviewRepository.value !== null) return
  const failure = results.find(result => result.failed && !isNonFailureOperation(result.reason))
  if (failure !== undefined) sourceFailure('provider', active.review.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable,
    'mapping', active.review.fullPath, retryReviewMapping, failure.reason, isTransientBusy(failure.reason))
  else if (results.every(result => !result.failed)) dismissSource('provider', active.review.connectionId, 'mapping', active.review.fullPath)
  const matches = results.map(result => result.path).filter((path): path is string => path !== null)
  if (matches.length === 1) reviewRepository.value = matches[0]
}, { immediate: true })
const path = computed(() => {
  if (reviewing.value) {
    const selected = repositoryTabs.value.find(tab => tab.repoPath === reviewRepository.value)
    return selected?.repoPath ?? null
  }
  return props.view === 'repository' && workspace.activeTab?.kind === 'repository' && workspace.activeTab.available ? workspace.activeTab.repoPath : null
})
watch(() => [workspace.activeTabId, props.view], () => { retainedBindings.value = null }, { flush: 'sync' })
watch([bindings, () => tracker.loading, path], ([value, loading, repoPath]) => {
  const active = workspace.activeTab
  if (props.view !== 'repository' || active?.kind !== 'repository' || !active.available || repoPath === null
    || tracker.repoPath !== repoPath || loading) return
  retainedBindings.value = value.length > 0 ? { tabId: active.id, repoPath, bindings: value } : null
}, { flush: 'sync' })
const hoverBindings = computed(() => {
  if (path.value !== null) return bindings.value
  const active = workspace.activeTab
  const retained = retainedBindings.value
  return props.view === 'repository' && active?.kind === 'repository' && !active.available && retained !== null
    && active.id === retained.tabId && active.repoPath === retained.repoPath ? retained.bindings : []
})
const providerPath = computed(() => providerReview.value === null ? path.value : null)
watch(path, value => tracker.setRepository(value), { immediate: true, flush: 'sync' })
let providerRequest = 0
watch([providerPath, providerReview, reviewIdentity, mappingRetry], async ([value, review]) => {
  const request = ++providerRequest
  provider.value = null
  providerRepository.value = null
  if (review !== null) {
    try {
      await bootstrapProviderAccounts()
      if (request !== providerRequest) return
      const account = useProvidersStore().accounts.find(item => item.connectionId === review.connectionId)
      if (account === undefined) return
      const mapped = await retryBusyRead(() => commands.mapProviderRepository(review.connectionId, review.fullPath),
        value => value.status === 'error' ? value.error : null)
      if (request !== providerRequest) return
      if (mapped.status === 'error') {
        providerMappingFailure(mapped.error, review.connectionId, review.fullPath)
        return
      }
      if (mapped.data.remoteId !== review.remoteId) return
      if (mapped.data.connectionId !== review.connectionId || mapped.data.fullPath !== review.fullPath) {
        sourceFailure('provider', review.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable, 'mapping', review.fullPath, retryMapping)
        return
      }
      providerRepository.value = mapped.data
      provider.value = { connectionId: review.connectionId, fullPath: review.fullPath }
      dismissSource('provider', review.connectionId, 'mapping', review.fullPath)
    } catch (error: unknown) {
      if (request === providerRequest) providerMappingFailure(error, review.connectionId, review.fullPath)
    }
    return
  }
  if (value === null) return
  let mapping: { connectionId: string; fullPath: string } | null = null
  try {
    const link = await retryBusyRead(() => resolveRepositoryIssueProviderLink(value),
      result => result.kind === 'error' ? result : null)
    if (request !== providerRequest) return
    if (link.kind === 'error') {
      sourceFailure('provider', 'provider', REPOSITORY_ISSUES_COPY.providerUnavailable, 'link', value,
        retryMapping, link, isTransientBusy(link))
      return
    }
    if (link.kind !== 'connected') return
    dismissSource('provider', 'provider', 'link', value)
    const account = useProvidersStore().accounts.find(item => item.connectionId === link.connectionId)
    if (account === undefined) return
    mapping = { connectionId: link.connectionId, fullPath: link.repository.fullPath }
    const mapped = await retryBusyRead(() => commands.mapProviderRepository(link.connectionId, link.repository.fullPath),
      result => result.status === 'error' ? result.error : null)
    if (request !== providerRequest) return
    if (mapped.status === 'error') {
      providerMappingFailure(mapped.error, link.connectionId, link.repository.fullPath)
      return
    }
    if (link.linkedRemoteId !== undefined && mapped.data.remoteId !== link.linkedRemoteId) return
    if (mapped.data.connectionId !== link.connectionId || mapped.data.fullPath !== link.repository.fullPath) {
      sourceFailure('provider', link.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable, 'mapping', link.repository.fullPath, retryMapping)
      return
    }
    providerRepository.value = mapped.data
    provider.value = { connectionId: link.connectionId, fullPath: link.repository.fullPath }
    dismissSource('provider', link.connectionId, 'mapping', link.repository.fullPath)
  } catch (error: unknown) {
    if (request === providerRequest) {
      if (mapping === null) {
        if (classifyProviderRepositoryError(error) === 'error') {
          sourceFailure('provider', 'provider', REPOSITORY_ISSUES_COPY.providerUnavailable, 'link', value,
            retryMapping, error, isTransientBusy(error))
        }
      } else providerMappingFailure(error, mapping.connectionId, mapping.fullPath)
    }
  }
}, { immediate: true })
const context = computed(() => JSON.stringify([workspace.activeTabId, reviewIdentity.value, props.view, path.value, tracker.revision, provider.value]))
const hoverBusyAttempts = new Map<string, number>()
const warmBusyAttempts = new Map<string, number>()
const hover = useIssueHovercard(context, async (reference, signal) => {
  const owner = context.value
  const reportFailure = (source: 'provider' | 'tracker', connectionId: string, detail: string,
    reason?: unknown, exhaustedBusy = false): void => {
    if (!signal.aborted && owner === context.value) sourceFailure(source, connectionId, detail, 'hover', reference.issueId,
      () => { hoverBusyAttempts.delete(referenceKey(reference)); return hover.retry(reference) }, reason, exhaustedBusy)
  }
  if (reference.issueId.startsWith('#')) {
    const target = provider.value?.connectionId === reference.connectionId ? providerRepository.value : null
    if (target === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
    const number = Number(reference.issueId.slice(1))
    if (!Number.isSafeInteger(number) || number < 1) {
      reportFailure('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
      return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
    }
    const result = await useProvidersStore().getIssue(target, number).then(value => value,
      (reason: unknown) => ({ status: 'error' as const, error: reason }))
    if (result.status === 'error') {
      reportFailure('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable,
        result.error, isTransientBusy(result.error))
      return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
    }
    if (result.data.number !== number) {
      reportFailure('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
      return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
    }
    if (!signal.aborted && owner === context.value) dismissSource('provider', reference.connectionId, 'hover', reference.issueId)
    return { kind: 'provider', ...reference, issue: result.data }
  }
  const repoPath = path.value
  if (repoPath === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
  const connectionIds = reference.connectionIds ?? [reference.connectionId]
  const results: PromiseSettledResult<Awaited<ReturnType<typeof getIssueTrackerPreview>>>[] = []
  for (let offset = 0; offset < connectionIds.length; offset += TRACKER_HOVER_LOOKUP_CONCURRENCY) {
    if (signal.aborted) break
    const batch = connectionIds.slice(offset, offset + TRACKER_HOVER_LOOKUP_CONCURRENCY)
    results.push(...await Promise.allSettled(batch.map(connectionId =>
      getIssueTrackerPreview(repoPath, connectionId, reference.issueId, signal))))
  }
  const hits: TrackerIssuePreview[] = []
  let failed = false
  let busy: { connectionId: string; reason: unknown } | null = null
  for (const [index, result] of results.entries()) {
    const connectionId = connectionIds[index]
    if (connectionId === undefined) continue
    if (result.status === 'rejected') {
      failed = true
      if (isTransientBusy(result.reason)) busy = { connectionId, reason: result.reason }
      else reportFailure('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable, result.reason)
      continue
    }
    const outcome = result.value.data
    const identity = outcome.kind === 'found' ? outcome.issue : outcome
    if (identity.connectionId !== connectionId || identity.issueId !== reference.issueId) {
      reportFailure('tracker', connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
      failed = true
    } else if (outcome.kind === 'found') {
      hits.push(outcome.issue)
      if (!signal.aborted && owner === context.value) dismissSource('tracker', connectionId, 'hover', reference.issueId)
    }
    else if (outcome.kind === 'unavailable' || outcome.kind === 'signInRequired') {
      failed = true
      reportFailure('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
    }
    else if (!signal.aborted && owner === context.value) dismissSource('tracker', connectionId, 'hover', reference.issueId)
  }
  if (!signal.aborted && owner === context.value) {
    const key = referenceKey(reference)
    if (busy === null) {
      if (!failed) hoverBusyAttempts.delete(key)
    } else {
      const attempts = (hoverBusyAttempts.get(key) ?? 0) + 1
      hoverBusyAttempts.set(key, attempts)
      if (attempts >= ISSUE_HOVER.busyMaxAttempts) {
        reportFailure('tracker', busy.connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable, busy.reason, true)
      } else {
        const active = hover.target.value?.reference
        if (active?.connectionId === reference.connectionId && active.issueId === reference.issueId) scheduleHoverRetry(reference, owner)
        else schedulePrefetch()
      }
    }
  }
  const [hit] = hits
  if (hits.length === 1 && hit !== undefined) return { kind: 'found', issue: hit }
  if (hits.length > 1) return { kind: 'sourcePicker', ...reference, sources: hits.map(issue => ({ issue,
    label: `${tracker.connections.find(connection => connection.connectionId === issue.connectionId)?.label ?? issue.connectionId} · ${issue.connectionId}` })) }
  return failed ? { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' } : { kind: 'notFound', ...reference }
}, (reference, reason) => sourceFailure(reference.issueId.startsWith('#') ? 'provider' : 'tracker', reference.connectionId,
  reference.issueId.startsWith('#') ? REPOSITORY_ISSUES_COPY.providerUnavailable : REPOSITORY_ISSUES_COPY.connectionUnavailable,
  'hover', reference.issueId, () => { hoverBusyAttempts.delete(referenceKey(reference)); return hover.retry(reference) }, reason))
const content = ref<HTMLElement | null>(null)
const registeredReferences = new Map<symbol, readonly HTMLElement[]>()
const elementReferences = new Map<HTMLElement, IssueHoverReference>()
const visibleElements = new Set<HTMLElement>()
const prefetchedKeys = new Set<string>()
async function retryWarm(repoPath: string, connectionId: string, issueIds: string[]): Promise<void> {
  const subject = JSON.stringify(issueIds)
  const key = JSON.stringify([connectionId, issueIds])
  const owner = context.value
  const task = backgroundTasks.begin({ kind: 'component-progress', repoPath,
    subject: ISSUE_HOVER_COPY.prefetch, identityKey: sourceKey('tracker', connectionId, 'warm', subject) })
  backgroundTasks.setPhase(task, 'running')
  backgroundTasks.report(task, 0, 1)
  try {
    await warmIssueTrackerPreviews(repoPath, connectionId, issueIds, crypto.randomUUID())
    if (owner === context.value) warmBusyAttempts.delete(key)
    if (owner === context.value) dismissSource('tracker', connectionId, 'warm', subject)
    backgroundTasks.report(task, 1, 1)
    backgroundTasks.settle(task)
  } catch (reason: unknown) {
    backgroundTasks.abandon(task)
    if (owner === context.value) sourceFailure('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable,
      'warm', subject, () => retryWarm(repoPath, connectionId, issueIds), reason, isTransientBusy(reason))
  }
}
let visibilityObserver: IntersectionObserver | null = null
let prefetchTimer: ReturnType<typeof setTimeout> | null = null
let prefetchTask: number | null = null
let activeWarmRequest: string | null = null
let prefetchAbort: AbortController | null = null
let hoverRetryTimer: ReturnType<typeof setTimeout> | null = null
let prefetchGeneration = 0
function scheduleHoverRetry(reference: IssueHoverReference, owner: string): void {
  if (hoverRetryTimer !== null) clearTimeout(hoverRetryTimer)
  hoverRetryTimer = setTimeout(() => {
    hoverRetryTimer = null
    const active = hover.target.value?.reference
    if (owner !== context.value || !hover.visible.value || active?.connectionId !== reference.connectionId
      || active.issueId !== reference.issueId) return
    void hover.retry(reference)
  }, ISSUE_HOVER.delayMs)
}
function referenceKey(reference: IssueHoverReference): string {
  return JSON.stringify([reference.connectionId, reference.issueId, reference.connectionIds])
}
function cancelPrefetch(): void {
  prefetchGeneration += 1
  prefetchAbort?.abort()
  prefetchAbort = null
  if (prefetchTimer !== null) clearTimeout(prefetchTimer)
  prefetchTimer = null
  if (activeWarmRequest !== null) {
    void cancelIssueTrackerPreview(activeWarmRequest).catch(() => undefined)
    activeWarmRequest = null
  }
  if (prefetchTask !== null) backgroundTasks.abandon(prefetchTask)
  prefetchTask = null
}
function schedulePrefetch(): void {
  if (disposed) return
  cancelPrefetch()
  const generation = prefetchGeneration
  prefetchTimer = setTimeout(async () => {
    prefetchTimer = null
    if (disposed) return
    const unique = new Map<string, IssueHoverReference>()
    for (const element of visibleElements) {
      const reference = elementReferences.get(element)
      if (reference === undefined) continue
      const key = referenceKey(reference)
      if (!prefetchedKeys.has(key)) unique.set(key, reference)
    }
    const references = [...unique.values()].slice(0, ISSUE_HOVER.prefetchCapacity)
    if (references.length === 0) return
    const repoPath = path.value
    const batches: { connectionId: string; issueIds: string[] }[] = []
    if (repoPath !== null) {
      const byConnection = new Map<string, Set<string>>()
      for (const reference of references) {
        if (reference.issueId.startsWith('#')) continue
        for (const connectionId of reference.connectionIds ?? [reference.connectionId]) {
          const issues = byConnection.get(connectionId) ?? new Set<string>()
          issues.add(reference.issueId)
          byConnection.set(connectionId, issues)
        }
      }
      for (const [connectionId, issueIds] of byConnection) {
        const values = [...issueIds]
        for (let offset = 0; offset < values.length; offset += ISSUE_HOVER.batchCapacity) {
          batches.push({ connectionId, issueIds: values.slice(offset, offset + ISSUE_HOVER.batchCapacity) })
        }
      }
    }
    const task = backgroundTasks.begin({ kind: 'component-progress', repoPath,
      subject: ISSUE_HOVER_COPY.prefetch, identityKey: context.value, cancel: cancelPrefetch })
    prefetchTask = task
    backgroundTasks.setPhase(task, 'running')
    backgroundTasks.report(task, 0, batches.length + 1)
    let completed = 0
    const blockedIssues = new Set<string>()
    for (const batch of batches) {
      if (generation !== prefetchGeneration || repoPath === null) return
      const batchKey = JSON.stringify([batch.connectionId, batch.issueIds])
      if ((warmBusyAttempts.get(batchKey) ?? 0) >= ISSUE_HOVER.busyMaxAttempts) {
        for (const issueId of batch.issueIds) blockedIssues.add(JSON.stringify([batch.connectionId, issueId]))
        completed += 1
        backgroundTasks.report(task, completed, batches.length + 1)
        continue
      }
      const requestId = crypto.randomUUID()
      activeWarmRequest = requestId
      try {
        await warmIssueTrackerPreviews(repoPath, batch.connectionId, batch.issueIds, requestId)
        if (generation === prefetchGeneration) warmBusyAttempts.delete(batchKey)
        if (generation === prefetchGeneration) dismissSource('tracker', batch.connectionId, 'warm', JSON.stringify(batch.issueIds))
      } catch (reason: unknown) {
        if (generation === prefetchGeneration && (isNonFailureOperation(reason) || isTransientBusy(reason))) {
          if (isTransientBusy(reason)) {
            const attempts = (warmBusyAttempts.get(batchKey) ?? 0) + 1
            warmBusyAttempts.set(batchKey, attempts)
            if (attempts >= ISSUE_HOVER.busyMaxAttempts) {
              for (const issueId of batch.issueIds) blockedIssues.add(JSON.stringify([batch.connectionId, issueId]))
              sourceFailure('tracker', batch.connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable,
                'warm', JSON.stringify(batch.issueIds), () => retryWarm(repoPath, batch.connectionId, batch.issueIds), reason, true)
            } else {
              backgroundTasks.abandon(task)
              prefetchTask = null
              activeWarmRequest = null
              schedulePrefetch()
              return
            }
          } else {
            backgroundTasks.abandon(task)
            prefetchTask = null
            return
          }
        } else if (generation === prefetchGeneration) sourceFailure('tracker', batch.connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable,
          'warm', JSON.stringify(batch.issueIds), () => retryWarm(repoPath, batch.connectionId, batch.issueIds), reason)
      } finally {
        if (activeWarmRequest === requestId) activeWarmRequest = null
      }
      if (generation !== prefetchGeneration) return
      completed += 1
      backgroundTasks.report(task, completed, batches.length + 1)
    }
    if (generation !== prefetchGeneration) return
    const readyReferences = references.filter(reference =>
      (reference.connectionIds ?? [reference.connectionId]).every(connectionId =>
        !blockedIssues.has(JSON.stringify([connectionId, reference.issueId]))))
    if (readyReferences.length === 0) {
      backgroundTasks.abandon(task)
      prefetchTask = null
      return
    }
    const controller = new AbortController()
    prefetchAbort = controller
    await hover.prefetch(readyReferences, controller.signal)
    if (prefetchAbort === controller) prefetchAbort = null
    if (generation !== prefetchGeneration) return
    for (const reference of readyReferences) prefetchedKeys.add(referenceKey(reference))
    if (blockedIssues.size > 0) backgroundTasks.abandon(task)
    else {
      backgroundTasks.report(task, batches.length + 1, batches.length + 1)
      backgroundTasks.settle(task)
    }
    prefetchTask = null
  }, ISSUE_HOVER.delayMs)
}
function register(owner: symbol, references: readonly IssueHoverReference[] | null, elements: readonly HTMLElement[] = []): void {
  for (const element of registeredReferences.get(owner) ?? []) {
    visibilityObserver?.unobserve(element)
    visibleElements.delete(element)
    elementReferences.delete(element)
  }
  registeredReferences.delete(owner)
  if (!disposed && references !== null) {
    if (references.length !== elements.length) throw new Error('Issue preview elements do not match references')
    registeredReferences.set(owner, elements)
    for (const [index, element] of elements.entries()) {
      const reference = references[index]
      if (reference === undefined) continue
      elementReferences.set(element, reference)
      visibilityObserver?.observe(element)
    }
  }
  if (!disposed) schedulePrefetch()
}
onMounted(() => {
  if (content.value === null || typeof IntersectionObserver !== 'function') return
  visibilityObserver = new IntersectionObserver(entries => {
    let changed = false
    for (const entry of entries) {
      if (!(entry.target instanceof HTMLElement) || !elementReferences.has(entry.target)) continue
      const visible = entry.isIntersecting && entry.intersectionRatio > 0
      if (visible === visibleElements.has(entry.target)) continue
      if (visible) visibleElements.add(entry.target)
      else visibleElements.delete(entry.target)
      changed = true
    }
    if (changed) schedulePrefetch()
  }, { root: content.value })
  for (const element of elementReferences.keys()) visibilityObserver.observe(element)
})
watch(context, () => {
  cancelPrefetch()
  if (hoverRetryTimer !== null) clearTimeout(hoverRetryTimer)
  hoverRetryTimer = null
  hoverBusyAttempts.clear()
  warmBusyAttempts.clear()
  prefetchedKeys.clear()
  schedulePrefetch()
}, { flush: 'sync' })
onScopeDispose(() => {
  disposed = true
  providerRequest += 1
  cancelPrefetch()
  if (hoverRetryTimer !== null) clearTimeout(hoverRetryTimer)
  visibilityObserver?.disconnect()
})
const assetContext = computed(() => JSON.stringify([context.value, hover.target.value?.reference]))
const loadAsset = useIssueTrackerAssets(assetContext, path)
const avatarIssue = computed(() => {
  const outcome = hover.outcome.value
  return outcome?.kind === 'found' ? outcome.issue : null
})
const { urls: avatarUrls, imageFailed: avatarImageFailed } = useIssueAvatarAssets(avatarIssue, assetContext, loadAsset)
provide(ISSUE_HOVER_CONTEXT, {
  loadAsset,
  register,
  bindings: hoverBindings, provider, id: hover.id,
  active: reference => {
    const target = hover.target.value
    return hover.visible.value && target !== null && target.reference.connectionId === reference.connectionId && target.reference.issueId === reference.issueId
  },
  enter: hover.enter, leave: hover.leave, dismiss: hover.dismiss, focusCard: hover.focusCard,
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => hover.loading.value,
  repoPath: () => path.value, subject: () => ISSUE_HOVER_COPY.loading,
  identityKey: () => JSON.stringify([context.value, hover.target.value?.reference]) })
backgroundTasks.observeNotices(() => hover.outcome.value, outcome => {
  if (outcome?.kind !== 'notFound' && outcome?.kind !== 'signInRequired') return []
  return [{ kind: 'warning', start: { kind: 'component-progress', repoPath: path.value,
    subject: ISSUE_HOVER_COPY.loading, identityKey: JSON.stringify([context.value, outcome.connectionId, outcome.issueId]) },
  message: outcome.kind === 'notFound' ? ISSUE_HOVER_COPY.notFound : ISSUE_HOVER_COPY.signInRequired }]
})
provide(REVIEW_ISSUE_REPOSITORY_CONTEXT, { reviewing, repositoryTabs, reviewRepository })
async function open(reference: IssueHoverReference): Promise<void> {
  const repoPath = path.value
  const owner = context.value
  try {
    if (provider.value?.connectionId === reference.connectionId && reference.issueId.startsWith('#')) {
      const target = providerRepository.value
      if (target === null) return
      const number = Number(reference.issueId.slice(1))
      if (!Number.isSafeInteger(number) || number < 1) return
      const result = await commands.openProviderIssueInBrowser(target, number)
      if (owner === context.value && result.status === 'error') sourceFailure('provider', reference.connectionId,
        REPOSITORY_ISSUES_COPY.providerUnavailable, 'open', reference.issueId, () => open(reference), result.error)
      else if (owner === context.value) dismissSource('provider', reference.connectionId, 'open', reference.issueId)
      return
    }
    if (repoPath === null) return
    const result = await commands.openIssueTrackerIssue(repoPath, reference.connectionId, reference.issueId)
    if (owner === context.value && result.status === 'error') sourceFailure('tracker', reference.connectionId,
      REPOSITORY_ISSUES_COPY.connectionUnavailable, 'open', reference.issueId, () => open(reference), result.error)
    else if (owner === context.value) dismissSource('tracker', reference.connectionId, 'open', reference.issueId)
  } catch (reason: unknown) { if (owner === context.value) sourceFailure(reference.issueId.startsWith('#') ? 'provider' : 'tracker', reference.connectionId,
    reference.issueId.startsWith('#') ? REPOSITORY_ISSUES_COPY.providerUnavailable : REPOSITORY_ISSUES_COPY.connectionUnavailable,
    'open', reference.issueId, () => open(reference), reason) }
}
</script>
<template>
  <div class="issue-workspace">
    <div ref="content" class="issue-workspace-content"><slot /></div>
    <GcIssueHovercard v-if="hover.visible.value && hover.target.value" :id="hover.id" :target="hover.target.value"
      :loading="hover.loading.value" :outcome="hover.outcome.value" :pinned="hover.pinned.value" :avatar-urls="avatarUrls" @avatar-error="avatarImageFailed" @element="hover.card.value = $event"
      @enter="hover.cardEnter" @leave="hover.leave" @dismiss="hover.dismiss" @close="hover.close" @open="open" />
  </div>
</template>
<style scoped>
.issue-workspace { display: flex; height: 100%; min-height: 0; flex-direction: column; }
.issue-workspace-content { min-height: 0; flex: 1; overflow: auto; }
</style>
