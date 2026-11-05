import { onScopeDispose, ref, shallowRef, useId, watch } from 'vue'
import type { Ref } from 'vue'
import type { IssueReference } from '@/composables/issueReferences'
import type { ProviderIssue, ProviderReferenceOutcome, ProviderRepository, RepositoryTrackerBinding, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'
import type { IssueProviderContext } from '@/composables/issueReferences'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { COMMIT_HOVER } from '@/constants/commitHover'
import { useHovercardTiming } from '@/composables/useHovercardTiming'

import { isAnchorAvailable } from '@/composables/anchorVisibility'

export interface IssueHoverScope {
  identity: string
  repoPath: string | null
  bindings: RepositoryTrackerBinding[]
  provider: IssueProviderContext | null
  repository: ProviderRepository | null
}
export type IssueHoverReference = Pick<IssueReference, 'connectionId' | 'issueId' | 'connectionIds'> & { scope?: IssueHoverScope }
export interface IssueHoverTarget { reference: IssueHoverReference; anchor: HTMLElement }
export type IssueHoverOutcome = TrackerIssueOutcome | { kind: 'provider'; connectionId: string; issueId: string; issue: ProviderIssue }
  | ({ kind: 'pullRequest'; connectionId: string; issueId: string } & Extract<ProviderReferenceOutcome, { kind: 'pullRequest' }>)
  | { kind: 'pending'; connectionId: string; issueId: string }
  | { kind: 'providerLink'; connectionId: string; issueId: string }
  | { kind: 'sourcePicker'; connectionId: string; issueId: string; sources: { issue: TrackerIssuePreview; label: string }[] }

interface PrefetchWaiter {
  signal: AbortSignal
  resume: (acquired: boolean) => void
  onAbort: () => void
}

function canShow(result: IssueHoverOutcome): boolean {
  return result.kind === 'found' || result.kind === 'provider' || result.kind === 'pullRequest'
    || result.kind === 'providerLink' || result.kind === 'sourcePicker'
}

function canCache(result: IssueHoverOutcome): boolean {
  return result.kind === 'found' || result.kind === 'provider' || result.kind === 'pullRequest'
    || result.kind === 'sourcePicker'
}

export function useIssueHovercard(context: Readonly<Ref<string>>, fetchIssue: (reference: IssueHoverReference, signal: AbortSignal, refresh: boolean) => Promise<IssueHoverOutcome>, onFailure?: (reference: IssueHoverReference, reason: unknown) => void) {
  const id = `issue-hover-${useId()}`
  const target = shallowRef<IssueHoverTarget | null>(null)
  const outcome = shallowRef<IssueHoverOutcome | null>(null)
  const loading = ref(false)
  const visible = ref(false)
  const card = shallowRef<HTMLElement | null>(null)
  let generation = 0
  let restoringFocus = false
  const timing = useHovercardTiming(ISSUE_HOVER.delayMs, ISSUE_HOVER.closeDelayMs, COMMIT_HOVER.pinAfterMs, dismiss)
  let observer: MutationObserver | null = null
  const cache = new Map<string, { outcome: IssueHoverOutcome; expires: number }>()
  const pending = new Map<string, { request: Promise<IssueHoverOutcome>; controller: AbortController }>()
  const settled = new Map<AbortController, () => void>()
  let cacheRevision = 0
  let activePrefetchLoads = 0
  const prefetchWaiters: PrefetchWaiter[] = []
  function key(reference: IssueHoverReference): string {
    return JSON.stringify([context.value, reference.scope?.identity, reference.connectionId, reference.issueId, reference.connectionIds])
  }
  function cached(reference: IssueHoverReference): IssueHoverOutcome | null {
    return cache.get(key(reference))?.outcome ?? null
  }
  function prime(reference: IssueHoverReference, result: IssueHoverOutcome, replace = false): void {
    const issue = result.kind === 'found' ? result.issue : result
    if (!canCache(result) || issue.issueId !== reference.issueId
      || issue.connectionId !== reference.connectionId && !reference.connectionIds?.includes(issue.connectionId)) return
    const identity = key(reference)
    if (!replace && (cache.get(identity)?.expires ?? 0) > Date.now()) return
    if (cache.size >= ISSUE_HOVER.cacheCapacity && !cache.has(identity)) {
      const oldest = cache.keys().next().value
      if (oldest !== undefined) cache.delete(oldest)
    }
    cache.set(identity, { outcome: result, expires: Date.now() + ISSUE_HOVER.cacheTtlMs })
  }
  function load(reference: IssueHoverReference, signal?: AbortSignal, refresh = false): Promise<IssueHoverOutcome> {
    const identity = key(reference)
    const entry = cache.get(identity)
    if (!refresh && entry !== undefined && entry.expires > Date.now()) return Promise.resolve(entry.outcome)
    const running = pending.get(identity)
    if (running !== undefined) return running.request
    const revision = cacheRevision
    const controller = new AbortController()
    const onAbort = () => {
      controller.abort()
      settled.delete(controller)
      if (pending.get(identity)?.request === request) pending.delete(identity)
    }
    const request = fetchIssue(reference, controller.signal, refresh || entry !== undefined).then(result => {
      const issue = result.kind === 'found' ? result.issue : result
      if (!controller.signal.aborted && revision === cacheRevision && (issue.connectionId === reference.connectionId || reference.connectionIds?.includes(issue.connectionId))
        && issue.issueId === reference.issueId && canCache(result)) {
        prime(reference, result, true)
      }
      return result
    }).catch((reason: unknown) => {
      if (!controller.signal.aborted && revision === cacheRevision) onFailure?.(reference, reason)
      return { kind: 'unavailable' as const, connectionId: reference.connectionId,
        issueId: reference.issueId, reason: 'network' as const }
    }).finally(() => {
      if (controller.signal.aborted) signal?.removeEventListener('abort', onAbort)
      else {
        settled.set(controller, () => signal?.removeEventListener('abort', onAbort))
        if (settled.size > ISSUE_HOVER.cacheCapacity) {
          const oldest = settled.keys().next().value
          if (oldest !== undefined) {
            settled.get(oldest)?.()
            settled.delete(oldest)
            oldest.abort()
          }
        }
      }
      if (revision === cacheRevision && pending.get(identity)?.request === request) pending.delete(identity)
    })
    pending.set(identity, { request, controller })
    signal?.addEventListener('abort', onAbort, { once: true })
    if (signal?.aborted) onAbort()
    return request
  }
  function acquirePrefetchSlot(signal: AbortSignal): Promise<boolean> {
    if (signal.aborted) return Promise.resolve(false)
    if (activePrefetchLoads < ISSUE_HOVER.prefetchConcurrency) {
      activePrefetchLoads += 1
      return Promise.resolve(true)
    }
    return new Promise(resolve => {
      const waiter: PrefetchWaiter = { signal, resume: resolve, onAbort: () => {
        const index = prefetchWaiters.indexOf(waiter)
        if (index >= 0) prefetchWaiters.splice(index, 1)
        signal.removeEventListener('abort', waiter.onAbort)
        resolve(false)
      } }
      prefetchWaiters.push(waiter)
      signal.addEventListener('abort', waiter.onAbort, { once: true })
      if (signal.aborted) waiter.onAbort()
    })
  }
  function releasePrefetchSlot(): void {
    while (prefetchWaiters.length > 0) {
      const waiter = prefetchWaiters.shift()
      if (waiter === undefined) break
      waiter.signal.removeEventListener('abort', waiter.onAbort)
      if (waiter.signal.aborted) {
        waiter.resume(false)
        continue
      }
      waiter.resume(true)
      return
    }
    activePrefetchLoads -= 1
  }
  async function prefetchOne(reference: IssueHoverReference, signal: AbortSignal): Promise<void> {
    const acquired = await acquirePrefetchSlot(signal)
    if (!acquired) return
    try {
      if (!signal.aborted) await load(reference, signal)
    } catch (reason) {
      if (!signal.aborted) onFailure?.(reference, reason)
    } finally {
      releasePrefetchSlot()
    }
  }
  function prefetch(references: readonly IssueHoverReference[], signal: AbortSignal): Promise<void> {
    if (signal.aborted) return Promise.resolve()
    const selected = references.slice(0, ISSUE_HOVER.prefetchCapacity)
    if (selected.length === 0) return Promise.resolve()
    const remaining = [...selected]
    const run = async () => {
      while (!signal.aborted) {
        const reference = remaining.shift()
        if (reference === undefined) return
        await prefetchOne(reference, signal)
      }
    }
    const work = Promise.all(Array.from({ length: Math.min(ISSUE_HOVER.prefetchConcurrency, selected.length) }, run))
    return new Promise(resolve => {
      const finish = () => { signal.removeEventListener('abort', finish); resolve() }
      signal.addEventListener('abort', finish, { once: true })
      void work.then(finish, finish)
    })
  }
  async function retry(reference: IssueHoverReference): Promise<IssueHoverOutcome | null> {
    const stale = cached(reference)
    const owner = context.value
    const active = target.value?.reference
    const selected = active !== undefined && key(active) === key(reference)
    if (selected && stale === null) loading.value = true
    try {
      const result = await load(reference, undefined, true)
      if (owner !== context.value) return null
      const identity = result.kind === 'found' ? result.issue : result
      const accepted: IssueHoverOutcome = (identity.connectionId === reference.connectionId || reference.connectionIds?.includes(identity.connectionId))
        && identity.issueId === reference.issueId ? result : { kind: 'unavailable', connectionId: reference.connectionId,
          issueId: reference.issueId, reason: 'invalidResponse' }
      if (stale !== null && (accepted.kind === 'unavailable' || accepted.kind === 'pending')) return stale
      if (selected && target.value?.reference === active) {
        outcome.value = accepted
        visible.value = canShow(accepted)
      }
      return accepted
    } finally {
      if (selected && owner === context.value && target.value?.reference === active) loading.value = false
    }
  }
  function dismiss(): void {
    generation += 1
    timing.reset()
    observer?.disconnect(); observer = null
    visible.value = false; loading.value = false; outcome.value = null; target.value = null
    document.removeEventListener('keydown', keydown)
    document.removeEventListener('scroll', scroll, true)
  }
  function close(restoreFocus = true): void {
    const anchor = target.value?.anchor
    const focused = document.activeElement
    const restore = focused !== null && card.value?.contains(focused)
    dismiss()
    if (restoreFocus && restore && anchor !== undefined && isAnchorAvailable(anchor)) {
      restoringFocus = true
      try { anchor.focus() } finally { restoringFocus = false }
    }
  }
  function keydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') close()
  }
  function scroll(event: Event): void {
    if (!(event.target instanceof Node) || !card.value?.contains(event.target)) dismiss()
  }
  function enter(reference: IssueHoverReference, anchor: HTMLElement, pointer = true): void {
    if (restoringFocus) return
    timing.cancelClose()
    const nested = card.value?.contains(anchor) === true && target.value !== null
    const stableAnchor = nested && target.value !== null ? target.value.anchor : anchor
    if (target.value !== null && key(target.value.reference) === key(reference)
      && (target.value.anchor === anchor || nested)) { if (visible.value && pointer) timing.resumePin(); return }
    if (nested) {
      generation += 1
      timing.cancelOpen()
    } else dismiss()
    if (!isAnchorAvailable(stableAnchor)) return
    const request = { reference: { connectionId: reference.connectionId, issueId: reference.issueId,
      connectionIds: reference.connectionIds, scope: reference.scope }, anchor: stableAnchor }
    target.value = request
    const preview = load(request.reference)
    const token = generation
    const owner = context.value
    const anchorText = stableAnchor.textContent
    const current = () => token === generation && context.value === owner && target.value === request && isAnchorAvailable(stableAnchor) && stableAnchor.textContent === anchorText
    document.addEventListener('keydown', keydown)
    document.addEventListener('scroll', scroll, true)
    if (!nested) observer = new MutationObserver(records => {
      const relevant = records.some(record => record.type !== 'attributes'
        || (record.target instanceof Element && record.target.contains(stableAnchor)))
      if (relevant && (!isAnchorAvailable(stableAnchor) || stableAnchor.textContent !== anchorText)) dismiss()
    })
    if (!nested) observer?.observe(document.body, { childList: true, characterData: true, subtree: true,
      attributes: true, attributeFilter: ['style', 'class', 'hidden', 'aria-hidden', 'inert'] })
    timing.scheduleOpen(async () => {
      if (!current()) { if (token === generation) dismiss(); return }
      const ready = cached(request.reference)
      if (ready !== null) {
        outcome.value = ready
        visible.value = canShow(ready)
        if (visible.value && !nested) timing.opened(stableAnchor, pointer)
      }
      if (!nested && ready === null) loading.value = true
      try {
        const result = await preview
        if (!current()) return
        if (nested && card.value?.contains(document.activeElement)) card.value.focus()
        const identity = result.kind === 'found' ? result.issue : result
        const accepted = (identity.connectionId === reference.connectionId || reference.connectionIds?.includes(identity.connectionId)) && identity.issueId === reference.issueId
          ? result : { kind: 'unavailable' as const, ...request.reference, reason: 'invalidResponse' as const }
        if (ready !== null && (accepted.kind === 'unavailable' || accepted.kind === 'pending')) return
        outcome.value = accepted
        visible.value = canShow(outcome.value)
        if (visible.value && ready === null && !nested) timing.opened(stableAnchor, pointer)
      } finally { if (current()) loading.value = false }
    })
  }
  function leave(event: MouseEvent | FocusEvent): void {
    const related = event.relatedTarget
    const focused = document.activeElement
    if (event instanceof MouseEvent && focused !== null && (target.value?.anchor.contains(focused) || card.value?.contains(focused))) return
    if (related instanceof Node && (target.value?.anchor.contains(related) || card.value?.contains(related))) return
    timing.scheduleClose()
  }
  function focusCard(event: KeyboardEvent): void {
    if (event.key === 'ArrowDown' && visible.value && card.value !== null) {
      event.preventDefault(); event.stopPropagation(); card.value.focus()
    }
  }
  function cancelPending(): void {
    for (const entry of pending.values()) entry.controller.abort()
    pending.clear()
    for (const [controller, cleanup] of settled) { cleanup(); controller.abort() }
    settled.clear()
  }
  watch(context, () => { cacheRevision += 1; cache.clear(); cancelPending(); dismiss() }, { flush: 'sync' })
  onScopeDispose(() => { cancelPending(); dismiss() })
  return { id, target, outcome, loading, visible, pinned: timing.pinned, card, enter, leave, cardEnter: timing.cancelClose, dismiss, close, focusCard, prime, prefetch, retry }
}
