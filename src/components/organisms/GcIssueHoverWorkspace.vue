<script setup lang="ts">
import { computed, nextTick, onMounted, onScopeDispose, provide, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { useIssueTrackerAssets } from '@/composables/useIssueTrackerAssets'
import { useIssueAvatarAssets } from '@/composables/useIssueAvatarAssets'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { REVIEW_ISSUE_REPOSITORY_CONTEXT } from '@/composables/reviewIssueRepository'
import { useIssueHovercard } from '@/composables/useIssueHovercard'
import { isAnchorAvailable } from '@/composables/anchorVisibility'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry'
import type { IssueProviderContext } from '@/composables/issueReferences'
import type { IssueHoverReference, IssueHoverTarget } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER, ISSUE_HOVER_COPY, ISSUE_PREFETCH_ROOT_SELECTOR } from '@/constants/issueHover'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { trackerConnectionHost } from '@/utils/trackerHost'
import { useProvidersStore } from '@/stores/providers'
import { useIssueHoverStore } from '@/stores/issueHover'
import { useIssueHoverScopesStore } from '@/stores/issueHoverScopes'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useWorkspaceStore } from '@/stores/workspace'
import { cancelIssueTrackerPreview } from '@/api/issuePreview'
import type { ProviderRepository, RepositoryTrackerBinding, TrackerIssueOutcome } from '@/types/generated/bindings'

const props = defineProps<{ view: string }>()
const workspace = useWorkspaceStore()
const tracker = useIssueTrackerStore()
useCredentialStoreFocusRetry(() => tracker.credentialWaiting, () => tracker.replayCredentialWaiting())
const hoverStore = useIssueHoverStore()
const issueScopes = useIssueHoverScopesStore()
const backgroundTasks = useBackgroundTasksStore()
const { bindings } = storeToRefs(tracker)
const retainedBindings = ref<{ tabId: string; repoPath: string; bindings: RepositoryTrackerBinding[] } | null>(null)
const provider = ref<IssueProviderContext | null>(null)
const providerRepository = ref<ProviderRepository | null>(null)
const reviewRepository = ref<string | null>(null)
const mappingRetry = ref(0)
let disposed = false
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
    if (tab.repoPath === null) return null
    const link = await hoverStore.resolveLink(tab.repoPath, props.view,
      () => !disposed && identity === reviewIdentity.value && tabsIdentity === repositoryTabIdentities.value
        && workspace.activeTabId === active.id,
      async () => { reviewRepository.value = null; mappingRetry.value += 1 })
    return link?.kind === 'connected' && link.connectionId === active.review.connectionId
      && link.repository.fullPath === active.review.fullPath ? tab.repoPath : null
  }))
  if (disposed || identity !== reviewIdentity.value || tabsIdentity !== repositoryTabIdentities.value
    || workspace.activeTabId !== active.id || reviewRepository.value !== null) return
  const matches = results.filter((result): result is string => result !== null)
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
let providerMapping: Promise<void> = Promise.resolve()
watch([providerPath, providerReview, reviewIdentity, mappingRetry], ([value, review]) => {
  const request = ++providerRequest
  const ownerTabId = workspace.activeTabId
  const ownerView = props.view
  const ownerReviewIdentity = reviewIdentity.value
  let retryHover: IssueHoverTarget | null = null
  const retryAvailable = () => !disposed && ownerTabId !== null
    && workspace.tabs.some(tab => tab.id === ownerTabId)
    && props.view === ownerView && reviewIdentity.value === ownerReviewIdentity
    && providerPath.value === value
  async function retryMapping(): Promise<void> {
    if (!retryAvailable() || ownerTabId === null) return
    if (hover.target.value !== null) retryHover = hover.target.value
    workspace.activateTab(ownerTabId)
    await nextTick()
    if (!retryAvailable() || workspace.activeTabId !== ownerTabId) return
    mappingRetry.value += 1
    await nextTick()
    const mapping = providerMapping
    await mapping
    if (!retryAvailable() || workspace.activeTabId !== ownerTabId || mapping !== providerMapping
      || retryHover === null) return
    const { reference, anchor } = retryHover
    if (provider.value?.connectionId !== reference.connectionId || providerRepository.value === null) return
    retryHover = null
    if (isAnchorAvailable(anchor)) hover.enter(reference, anchor, false)
  }
  provider.value = null
  providerRepository.value = null
  providerMapping = (async () => {
    if (review !== null) {
      const account = await hoverStore.ensureAccount(review.connectionId, path.value, props.view,
        () => !disposed && request === providerRequest)
      if (!account || disposed || request !== providerRequest) return
      const selectedAccount = useProvidersStore().accounts.find(item => item.connectionId === review.connectionId)
      if (selectedAccount === undefined) return
      const mapped = await hoverStore.mapRepository(review.connectionId, review.fullPath, review.remoteId,
        path.value, props.view, () => !disposed && request === providerRequest,
        retryMapping, retryAvailable)
      if (disposed || request !== providerRequest || mapped === null) return
      providerRepository.value = mapped
      provider.value = { connectionId: review.connectionId, fullPath: review.fullPath,
        kind: selectedAccount.kind }
      return
    }
    if (value === null) return
    const link = await hoverStore.resolveLink(value, props.view, () => !disposed && request === providerRequest,
      async () => { mappingRetry.value += 1 })
    if (disposed || request !== providerRequest || link?.kind !== 'connected') return
    const account = useProvidersStore().accounts.find(item => item.connectionId === link.connectionId)
    if (account === undefined) return
    const mapped = await hoverStore.mapRepository(link.connectionId, link.repository.fullPath,
      link.linkedRemoteId ?? null, value, props.view, () => !disposed && request === providerRequest,
      retryMapping, retryAvailable)
    if (disposed || request !== providerRequest || mapped === null) return
    providerRepository.value = mapped
    provider.value = { connectionId: link.connectionId, fullPath: link.repository.fullPath, kind: account.kind }
  })()
  return providerMapping
}, { immediate: true })
const context = computed(() => JSON.stringify([workspace.activeTabId, reviewIdentity.value, props.view, path.value, tracker.revision, mappingRetry.value,
  [...issueScopes.scopes.values()].map(scope => scope.identity).sort()]))
function referencePath(reference: IssueHoverReference): string | null {
  return reference.scope === undefined ? path.value : reference.scope.repoPath
}
function referenceCurrent(reference: IssueHoverReference): boolean {
  return reference.scope === undefined || [...issueScopes.scopes.values()].some(scope => scope.identity === reference.scope?.identity)
}
function referenceRepository(reference: IssueHoverReference): ProviderRepository | null {
  return reference.scope === undefined
    ? provider.value?.connectionId === reference.connectionId ? providerRepository.value : null
    : reference.scope.repository?.connectionId === reference.connectionId ? reference.scope.repository : null
}
const hover = useIssueHovercard(context, async (reference, signal, refresh) => {
  if (!referenceCurrent(reference)) return { kind: 'pending', connectionId: reference.connectionId, issueId: reference.issueId }
  const owner = context.value
  const tabId = workspace.activeTabId
  const repoPath = referencePath(reference)
  if (reference.scope === undefined && /^[#!]/.test(reference.issueId)) {
    const mapping = providerMapping
    await mapping
    if (signal.aborted || disposed || owner !== context.value || mapping !== providerMapping) {
      return { kind: 'pending', connectionId: reference.connectionId, issueId: reference.issueId }
    }
  }
  const target = referenceRepository(reference)
  const currentHover = hover.target.value
  const anchor = currentHover?.reference.connectionId === reference.connectionId
    && currentHover.reference.issueId === reference.issueId ? currentHover.anchor : undefined
  async function retryLookup(): Promise<void> {
    const result = await hover.retry(reference)
    if (result !== null && !disposed && workspace.activeTabId === tabId && referencePath(reference) === repoPath) {
      hoverStore.outcome(repoPath, owner, result, retry, props.view)
    }
  }
  async function retry(): Promise<void> {
    if (tabId === null || !workspace.tabs.some(tab => tab.id === tabId)) return
    workspace.activateTab(tabId)
    await nextTick()
    if (disposed || workspace.activeTabId !== tabId || !referenceCurrent(reference)) return
    if (reference.scope === undefined && /^[#!]/.test(reference.issueId)
      && (provider.value?.connectionId !== reference.connectionId || providerRepository.value === null)) {
      mappingRetry.value += 1
      await nextTick()
      const mapping = providerMapping
      await mapping
      if (disposed || workspace.activeTabId !== tabId || mapping !== providerMapping
        || provider.value?.connectionId !== reference.connectionId || providerRepository.value === null) return
      if (anchor !== undefined && hover.target.value === null && isAnchorAvailable(anchor)) {
        hover.enter(reference, anchor, false)
      } else await retryLookup()
      return
    }
    await retryLookup()
  }
  return hoverStore.lookup(reference, target, repoPath, signal,
    () => owner === context.value && !disposed, props.view, retry,
    () => !disposed && referenceCurrent(reference) && tabId !== null && workspace.tabs.some(tab => tab.id === tabId), refresh)
})
const content = ref<HTMLElement | null>(null)
const registeredReferences = new Map<symbol, readonly HTMLElement[]>()
const elementReferences = new Map<HTMLElement, IssueHoverReference>()
const visibleElements = new Set<HTMLElement>()
const prefetchedKeys = new Set<string>()
let visibilityObserver: IntersectionObserver | null = null
let viewportObserver: IntersectionObserver | null = null
const elementViewports = new Map<HTMLElement, HTMLElement>()
const viewports = new Map<HTMLElement, {
  observer: IntersectionObserver
  elements: Set<HTMLElement>
  intersecting: Set<HTMLElement>
  visible: boolean
}>()
let prefetchTimer: ReturnType<typeof setTimeout> | null = null
let prefetchTask: number | null = null
let activeWarmRequest: string | null = null
let prefetchAbort: AbortController | null = null
let prefetchGeneration = 0
function referenceKey(reference: IssueHoverReference): string {
  return JSON.stringify([reference.scope?.identity, reference.connectionId, reference.issueId, reference.connectionIds])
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
    const batches: { repoPath: string; connectionId: string; issueIds: string[] }[] = []
    const byRepository = new Map<string, { repoPath: string; connectionId: string; issues: Set<string> }>()
    for (const reference of references) {
      const scopedPath = referencePath(reference)
      if (scopedPath === null || reference.issueId.startsWith('#') || reference.issueId.startsWith('!')) continue
      for (const connectionId of reference.connectionIds ?? [reference.connectionId]) {
        const key = JSON.stringify([scopedPath, connectionId])
        const batch = byRepository.get(key) ?? { repoPath: scopedPath, connectionId, issues: new Set<string>() }
        batch.issues.add(reference.issueId)
        byRepository.set(key, batch)
      }
    }
    for (const { repoPath: scopedPath, connectionId, issues } of byRepository.values()) {
      const values = [...issues]
      for (let offset = 0; offset < values.length; offset += ISSUE_HOVER.batchCapacity) {
        batches.push({ repoPath: scopedPath, connectionId, issueIds: values.slice(offset, offset + ISSUE_HOVER.batchCapacity) })
      }
    }
    const task = backgroundTasks.begin({ kind: 'component-progress', repoPath,
      subject: ISSUE_HOVER_COPY.prefetch, identityKey: context.value, cancel: cancelPrefetch })
    prefetchTask = task
    backgroundTasks.setPhase(task, 'running')
    backgroundTasks.report(task, 0, batches.length + 1)
    let completed = 0
    const blockedIssues = new Set<string>()
    const warmedOutcomes = new Map<string, Map<string, TrackerIssueOutcome>>()
    for (const batch of batches) {
      if (generation !== prefetchGeneration) return
      const requestId = crypto.randomUUID()
      activeWarmRequest = requestId
      const warmed = await hoverStore.warm(batch.repoPath, batch.connectionId, batch.issueIds, requestId,
        () => generation === prefetchGeneration, props.view)
      if (activeWarmRequest === requestId) activeWarmRequest = null
      if (generation !== prefetchGeneration) return
      if (warmed === null) {
        for (const issueId of batch.issueIds) blockedIssues.add(JSON.stringify([batch.repoPath, batch.connectionId, issueId]))
      } else for (const [index, outcome] of warmed.entries()) {
        const issueId = batch.issueIds[index]
        if (issueId === undefined) continue
        const key = JSON.stringify([batch.repoPath, issueId])
        const sources = warmedOutcomes.get(key) ?? new Map<string, TrackerIssueOutcome>()
        sources.set(batch.connectionId, outcome)
        warmedOutcomes.set(key, sources)
      }
      completed += 1
      backgroundTasks.report(task, completed, batches.length + 1)
    }
    if (generation !== prefetchGeneration) return
    const readyReferences = references.filter(reference =>
      (reference.connectionIds ?? [reference.connectionId]).every(connectionId =>
        !blockedIssues.has(JSON.stringify([referencePath(reference), connectionId, reference.issueId]))))
    for (const reference of readyReferences) {
      if (reference.issueId.startsWith('#') || reference.issueId.startsWith('!')) continue
      const sources = warmedOutcomes.get(JSON.stringify([referencePath(reference), reference.issueId]))
      if (sources === undefined) continue
      const connectionIds = reference.connectionIds ?? [reference.connectionId]
      const outcomes = connectionIds.map(connectionId => sources.get(connectionId))
        .filter((outcome): outcome is TrackerIssueOutcome => outcome !== undefined)
      if (outcomes.length !== connectionIds.length) continue
      const combined = hoverStore.combineTrackerOutcomes(reference, outcomes)
      hover.prime(reference, combined)
    }
    if (readyReferences.length === 0) {
      for (const reference of references) prefetchedKeys.add(referenceKey(reference))
      backgroundTasks.abandon(task)
      prefetchTask = null
      if ([...visibleElements].some(element => {
        const reference = elementReferences.get(element)
        return reference !== undefined && !prefetchedKeys.has(referenceKey(reference))
      })) schedulePrefetch()
      return
    }
    const controller = new AbortController()
    prefetchAbort = controller
    await hover.prefetch(readyReferences.filter(reference =>
      reference.issueId.startsWith('#') || reference.issueId.startsWith('!')), controller.signal)
    if (prefetchAbort === controller) prefetchAbort = null
    if (generation !== prefetchGeneration) return
    for (const reference of references) prefetchedKeys.add(referenceKey(reference))
    if (blockedIssues.size > 0) backgroundTasks.abandon(task)
    else {
      backgroundTasks.report(task, batches.length + 1, batches.length + 1)
      backgroundTasks.settle(task)
    }
    prefetchTask = null
    if ([...visibleElements].some(element => {
      const reference = elementReferences.get(element)
      return reference !== undefined && !prefetchedKeys.has(referenceKey(reference))
    })) schedulePrefetch()
  }, ISSUE_HOVER.delayMs)
}
function setVisible(element: HTMLElement, visible: boolean): boolean {
  if (visible === visibleElements.has(element)) return false
  if (visible) visibleElements.add(element)
  else visibleElements.delete(element)
  return true
}
function observeReference(element: HTMLElement): void {
  if (content.value === null || visibilityObserver === null || viewportObserver === null) return
  const root = element.closest<HTMLElement>(ISSUE_PREFETCH_ROOT_SELECTOR)
  if (root === null || !content.value.contains(root)) {
    visibilityObserver.observe(element)
    return
  }
  let viewport = viewports.get(root)
  if (viewport === undefined) {
    const observer = new IntersectionObserver((entries, observer) => {
      const current = viewports.get(root)
      if (disposed || current?.observer !== observer) return
      let changed = false
      for (const entry of entries) {
        if (!(entry.target instanceof HTMLElement) || !current.elements.has(entry.target)) continue
        const intersecting = entry.isIntersecting && entry.intersectionRatio > 0
        if (intersecting) current.intersecting.add(entry.target)
        else current.intersecting.delete(entry.target)
        if (setVisible(entry.target, current.visible && intersecting)) changed = true
      }
      if (changed) schedulePrefetch()
    }, { root, rootMargin: `${ISSUE_HOVER.prefetchOverscanPx}px 0px` })
    viewport = { observer, elements: new Set(), intersecting: new Set(), visible: false }
    viewports.set(root, viewport)
    viewportObserver.observe(root)
  }
  elementViewports.set(element, root)
  viewport.elements.add(element)
  viewport.observer.observe(element)
}
function unobserveReference(element: HTMLElement): void {
  const root = elementViewports.get(element)
  if (root === undefined) {
    visibilityObserver?.unobserve(element)
    return
  }
  elementViewports.delete(element)
  const viewport = viewports.get(root)
  if (viewport === undefined) return
  viewport.observer.unobserve(element)
  viewport.elements.delete(element)
  viewport.intersecting.delete(element)
  if (viewport.elements.size === 0) {
    viewport.observer.disconnect()
    viewportObserver?.unobserve(root)
    viewports.delete(root)
  }
}
function register(owner: symbol, references: readonly IssueHoverReference[] | null, elements: readonly HTMLElement[] = []): void {
  let removedVisible = false
  for (const element of registeredReferences.get(owner) ?? []) {
    unobserveReference(element)
    if (visibleElements.delete(element)) removedVisible = true
    elementReferences.delete(element)
  }
  registeredReferences.delete(owner)
  if (!disposed && references !== null) {
    if (references.length !== elements.length) throw new Error('Issue preview elements do not match references')
    registeredReferences.set(owner, elements)
    for (const [index, element] of elements.entries()) {
      const reference = references[index]
      if (reference === undefined) continue
      elementReferences.set(element, reference.scope === undefined && hover.card.value?.contains(element)
        ? { ...reference, scope: hover.target.value?.reference.scope } : reference)
      observeReference(element)
    }
  }
  if (!disposed && removedVisible) schedulePrefetch()
}
onMounted(() => {
  if (content.value === null || typeof IntersectionObserver !== 'function') return
  visibilityObserver = new IntersectionObserver(entries => {
    if (disposed) return
    let changed = false
    for (const entry of entries) {
      if (!(entry.target instanceof HTMLElement) || !elementReferences.has(entry.target)
        || elementViewports.has(entry.target)) continue
      const visible = entry.isIntersecting && entry.intersectionRatio > 0
      if (setVisible(entry.target, visible)) changed = true
    }
    if (changed) schedulePrefetch()
  }, { root: content.value, rootMargin: `${ISSUE_HOVER.prefetchOverscanPx}px 0px` })
  viewportObserver = new IntersectionObserver(entries => {
    if (disposed) return
    let changed = false
    for (const entry of entries) {
      if (!(entry.target instanceof HTMLElement)) continue
      const viewport = viewports.get(entry.target)
      if (viewport === undefined) continue
      viewport.visible = entry.isIntersecting && entry.intersectionRatio > 0
      for (const element of viewport.elements) {
        if (setVisible(element, viewport.visible && viewport.intersecting.has(element))) changed = true
      }
    }
    if (changed) schedulePrefetch()
  }, { root: content.value })
  for (const element of elementReferences.keys()) observeReference(element)
})
watch(context, () => {
  cancelPrefetch()
  prefetchedKeys.clear()
  schedulePrefetch()
}, { flush: 'sync' })
onScopeDispose(() => {
  disposed = true
  providerRequest += 1
  cancelPrefetch()
  visibilityObserver?.disconnect()
  viewportObserver?.disconnect()
  for (const viewport of viewports.values()) viewport.observer.disconnect()
  viewports.clear()
  elementViewports.clear()
})
const assetContext = computed(() => JSON.stringify([context.value, hover.target.value?.reference]))
const assetPath = computed(() => hover.target.value === null ? path.value : referencePath(hover.target.value.reference))
const loadAsset = useIssueTrackerAssets(assetContext, assetPath)
const avatarIssue = computed(() => {
  const outcome = hover.outcome.value
  return outcome?.kind === 'found' ? outcome.issue : null
})
const { urls: avatarUrls, imageFailed: avatarImageFailed, imageLoaded: avatarImageLoaded } = useIssueAvatarAssets(avatarIssue,
  assetContext, loadAsset, connectionId => trackerConnectionHost(tracker.connections, connectionId))
provide(ISSUE_HOVER_CONTEXT, {
  loadAsset,
  register,
  bindings: computed(() => hover.target.value?.reference.scope?.bindings ?? hoverBindings.value),
  provider: computed(() => hover.target.value?.reference.scope === undefined ? provider.value : hover.target.value.reference.scope.provider),
  id: hover.id,
  active: reference => {
    const target = hover.target.value
    return hover.visible.value && target !== null && referenceKey(target.reference) === referenceKey(reference)
  },
  enter: (reference, anchor, pointer) => hover.enter(reference.scope === undefined && hover.card.value?.contains(anchor)
    ? { ...reference, scope: hover.target.value?.reference.scope } : reference, anchor, pointer),
  leave: hover.leave, dismiss: hover.dismiss, focusCard: hover.focusCard,
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => hover.loading.value,
  repoPath: () => path.value, subject: () => ISSUE_HOVER_COPY.loading,
  identityKey: () => JSON.stringify([context.value, hover.target.value?.reference]) })
watch(() => hover.outcome.value, outcome => {
  const selectedReference = hover.target.value?.reference
  const connectionIds = selectedReference?.connectionIds
  const scope = selectedReference?.scope
  const repoPath = selectedReference === undefined ? path.value : referencePath(selectedReference)
  const owner = context.value
  const tabId = workspace.activeTabId
  async function retry(): Promise<void> {
    if ((outcome?.kind !== 'notFound' && outcome?.kind !== 'signInRequired' && outcome?.kind !== 'unavailable')
      || tabId === null || !workspace.tabs.some(tab => tab.id === tabId)) return
    workspace.activateTab(tabId)
    await nextTick()
    if (disposed || workspace.activeTabId !== tabId || owner !== context.value) return
    const result = await hover.retry({ connectionId: outcome.connectionId, issueId: outcome.issueId, connectionIds, scope })
    if (result !== null && !disposed && workspace.activeTabId === tabId && owner === context.value) {
      hoverStore.outcome(repoPath, owner, result, retry, props.view)
    }
  }
  hoverStore.outcome(repoPath, owner, outcome,
    outcome?.kind === 'notFound' || outcome?.kind === 'signInRequired' || outcome?.kind === 'unavailable'
      ? retry : undefined, props.view)
}, { flush: 'sync' })
provide(REVIEW_ISSUE_REPOSITORY_CONTEXT, { reviewing, repositoryTabs, reviewRepository })
async function open(reference: IssueHoverReference): Promise<void> {
  const scoped = { ...reference, scope: reference.scope ?? hover.target.value?.reference.scope }
  if (!referenceCurrent(scoped)) return
  const repoPath = referencePath(scoped)
  const owner = context.value
  const repository = referenceRepository(scoped)
  const providerIssue = repository?.connectionId === reference.connectionId && /^[#!]/.test(reference.issueId)
  await hoverStore.open(scoped, providerIssue, hover.outcome.value?.kind === 'pullRequest', repository, repoPath, props.view,
    () => !disposed && owner === context.value)
}
</script>
<template>
  <div class="issue-workspace">
    <div ref="content" class="issue-workspace-content" @scroll.capture.passive="schedulePrefetch"><slot /></div>
    <GcIssueHovercard v-if="hover.visible.value && hover.target.value" :id="hover.id" :target="hover.target.value"
      :loading="hover.loading.value" :outcome="hover.outcome.value" :pinned="hover.pinned.value" :avatar-urls="avatarUrls" @avatar-error="avatarImageFailed" @avatar-load="avatarImageLoaded" @element="hover.card.value = $event"
      @enter="hover.cardEnter" @leave="hover.leave" @dismiss="hover.dismiss" @close="hover.close" @open="open" />
  </div>
</template>
<style scoped>
.issue-workspace { display: flex; height: 100%; min-height: 0; flex-direction: column; }
.issue-workspace-content { min-height: 0; flex: 1; overflow: auto; }
</style>
