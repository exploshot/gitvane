import { afterEach, expect, it, vi } from 'vitest'
import { effectScope, h, nextTick, ref, vShow, withDirectives } from 'vue'
import { flushPromises, mount } from '@vue/test-utils'
import { useIssueHovercard } from '@/composables/useIssueHovercard'
import type { IssueHoverOutcome, IssueHoverReference } from '@/composables/useIssueHovercard'
import type { IssueReference } from '@/composables/issueReferences'
import type { TrackerIssueOutcome } from '@/types/generated/bindings'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { COMMIT_HOVER } from '@/constants/commitHover'

const reference = { connectionId: 'tracker', issueId: 'NGG-21' }
const missing: TrackerIssueOutcome = { kind: 'notFound', ...reference }
const cardEnterAfterMs = COMMIT_HOVER.pinAfterMs / 3
const cleanups: Array<() => void> = []
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); vi.useRealTimers(); document.body.innerHTML = '' })
function fixture(fetchIssue: (reference: IssueHoverReference, signal: AbortSignal) => Promise<IssueHoverOutcome>
  = vi.fn(async (): Promise<IssueHoverOutcome> => ({ kind: 'providerLink', ...reference }))) {
  vi.useFakeTimers()
  const context = ref('repo|connection-generation-1')
  const scope = effectScope()
  const hover = scope.run(() => useIssueHovercard(context, fetchIssue))!
  cleanups.push(() => scope.stop())
  const anchor = document.createElement('button')
  document.body.append(anchor)
  return { hover, context, anchor, fetchIssue }
}
it('starts requests on pointer entry while delaying the card', async () => {
  const { hover, anchor, fetchIssue } = fixture()
  hover.enter(reference, anchor)
  expect(fetchIssue).toHaveBeenCalledTimes(1)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs - 1)
  expect(hover.visible.value).toBe(false)
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(false)
  hover.enter(reference, anchor)
  hover.leave(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(false)
  expect(fetchIssue).toHaveBeenCalledTimes(2)
})
it('opens a prefetched card without a loading state', async () => {
  const result: IssueHoverOutcome = { kind: 'sourcePicker', ...reference, sources: [] }
  const fetchIssue = vi.fn(async () => result)
  const { hover, anchor } = fixture(fetchIssue)
  await hover.prefetch([reference], new AbortController().signal)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(true)
  expect(hover.loading.value).toBe(false)
  expect(hover.outcome.value).toEqual(result)
  expect(fetchIssue).toHaveBeenCalledTimes(1)
})
it('keeps a hovered preview alive when its background prefetch is cancelled', async () => {
  const result: IssueHoverOutcome = { kind: 'sourcePicker', ...reference, sources: [] }
  let finish!: (outcome: IssueHoverOutcome) => void
  const fetchIssue = vi.fn((_target: IssueHoverReference, signal: AbortSignal) => {
    return new Promise<IssueHoverOutcome>(resolve => {
      finish = resolve
      expect(signal.aborted).toBe(false)
    })
  })
  const { hover, anchor } = fixture(fetchIssue)
  const controller = new AbortController()
  const warming = hover.prefetch([reference], controller.signal)
  await flushPromises()
  hover.enter(reference, anchor)
  expect(fetchIssue).toHaveBeenCalledTimes(1)
  controller.abort()
  await warming
  expect(fetchIssue.mock.calls[0]?.[1].aborted).toBe(false)
  finish(result)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(true)
  expect(hover.loading.value).toBe(false)
  expect(hover.outcome.value).toEqual(result)
})
it('limits simultaneous prefetch lookups and drains the visible references', async () => {
  const references = Array.from({ length: ISSUE_HOVER.prefetchConcurrency * 2 + 1 }, (_, index) => ({
    connectionId: 'github', issueId: `#${index + 1}`,
  }))
  expect(references).toHaveLength(5)
  const releases: Array<() => void> = []
  let active = 0
  let peak = 0
  const fetchIssue = vi.fn((target: IssueHoverReference) => new Promise<IssueHoverOutcome>(resolve => {
    active += 1
    peak = Math.max(peak, active)
    releases.push(() => { active -= 1; resolve({ kind: 'providerLink', ...target }) })
  }))
  const { hover } = fixture(fetchIssue)
  const task = hover.prefetch(references, new AbortController().signal)
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency)
  while (releases.length > 0) {
    for (const release of releases.splice(0)) release()
    await flushPromises()
  }
  await task
  expect(fetchIssue).toHaveBeenCalledTimes(references.length)
  expect(peak).toBeLessThanOrEqual(ISSUE_HOVER.prefetchConcurrency)
})
it('holds prefetch slots until cancelled provider reads settle', async () => {
  const references = Array.from({ length: ISSUE_HOVER.prefetchConcurrency + 1 }, (_, index) => ({
    connectionId: 'github', issueId: `#${index + 1}`,
  }))
  expect(references).toHaveLength(3)
  const releases: Array<() => void> = []
  let active = 0
  let peak = 0
  const fetchIssue = vi.fn((target: IssueHoverReference) => new Promise<IssueHoverOutcome>(resolve => {
    active += 1
    peak = Math.max(peak, active)
    releases.push(() => { active -= 1; resolve({ kind: 'providerLink', ...target }) })
  }))
  const { hover } = fixture(fetchIssue)
  const controller = new AbortController()
  const cancelled = hover.prefetch(references, controller.signal)
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency)
  controller.abort()
  await cancelled
  const replacement = hover.prefetch([{ connectionId: 'github', issueId: `#${references.length + 1}` }], new AbortController().signal)
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency)
  const releaseFirst = releases.shift()
  if (releaseFirst === undefined) throw new Error('Missing provider release')
  releaseFirst()
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency + 1)
  for (const release of releases.splice(0)) release()
  await replacement
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency + 1)
  expect(peak).toBeLessThanOrEqual(ISSUE_HOVER.prefetchConcurrency)
  expect(active).toBe(0)
})
it('keeps repeated scroll cancellations within the live provider request cap', async () => {
  const releases: Array<() => void> = []
  let active = 0
  let peak = 0
  const fetchIssue = vi.fn((target: IssueHoverReference) => new Promise<IssueHoverOutcome>(resolve => {
    active += 1
    peak = Math.max(peak, active)
    releases.push(() => { active -= 1; resolve({ kind: 'providerLink', ...target }) })
  }))
  const { hover } = fixture(fetchIssue)
  const cancelledBatches = ISSUE_HOVER.prefetchConcurrency + 1
  for (let index = 0; index < cancelledBatches; index += 1) {
    const controller = new AbortController()
    const request = hover.prefetch([{ connectionId: 'github', issueId: `#${index + 1}` }], controller.signal)
    await flushPromises()
    controller.abort()
    await request
  }
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency)
  const replacement = hover.prefetch([{ connectionId: 'github', issueId: `#${cancelledBatches + 1}` }], new AbortController().signal)
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency)
  const releaseFirst = releases.shift()
  if (releaseFirst === undefined) throw new Error('Missing provider release')
  releaseFirst()
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(ISSUE_HOVER.prefetchConcurrency + 1)
  for (const release of releases.splice(0)) release()
  await replacement
  expect(peak).toBeLessThanOrEqual(ISSUE_HOVER.prefetchConcurrency)
  expect(active).toBe(0)
})
it('uses a free prefetch slot while a canceled lookup is still settling', async () => {
  let finishFirst!: (outcome: IssueHoverOutcome) => void
  const fetchIssue = vi.fn(async (target: IssueHoverReference): Promise<IssueHoverOutcome> => ({ kind: 'sourcePicker', ...target, sources: [] }))
  fetchIssue.mockReturnValueOnce(new Promise<IssueHoverOutcome>(resolve => { finishFirst = resolve }))
  const { hover } = fixture(fetchIssue)
  const controller = new AbortController()
  const cancelled = hover.prefetch([reference], controller.signal)
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(1)
  controller.abort()
  await cancelled
  const replacement = hover.prefetch([reference], new AbortController().signal)
  await flushPromises()
  expect(fetchIssue).toHaveBeenCalledTimes(2)
  await replacement
  finishFirst({ kind: 'notFound', ...reference })
  await flushPromises()
  await hover.prefetch([reference], new AbortController().signal)
  expect(fetchIssue).toHaveBeenCalledTimes(2)
})
it('keeps an expired card visible while its refresh is pending', async () => {
  const result: IssueHoverOutcome = { kind: 'sourcePicker', ...reference, sources: [] }
  let finish!: (value: IssueHoverOutcome) => void
  const fetchIssue = vi.fn()
    .mockResolvedValueOnce(result)
    .mockImplementationOnce(() => new Promise<IssueHoverOutcome>(resolve => { finish = resolve }))
  const { hover, anchor } = fixture(fetchIssue)
  await hover.prefetch([reference], new AbortController().signal)
  vi.setSystemTime(Date.now() + ISSUE_HOVER.cacheTtlMs + 1)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.outcome.value).toEqual(result)
  expect(hover.loading.value).toBe(false)
  expect(fetchIssue).toHaveBeenCalledTimes(2)
  finish(result)
  await Promise.resolve()
})
it('keeps an expired card visible when refresh fails', async () => {
  const result: IssueHoverOutcome = { kind: 'sourcePicker', ...reference, sources: [] }
  const fetchIssue = vi.fn()
    .mockResolvedValueOnce(result)
    .mockResolvedValueOnce({ kind: 'unavailable', ...reference, reason: 'network' })
  const { hover, anchor } = fixture(fetchIssue)
  await hover.prefetch([reference], new AbortController().signal)
  vi.setSystemTime(Date.now() + ISSUE_HOVER.cacheTtlMs + 1)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(true)
  expect(hover.loading.value).toBe(false)
  expect(hover.outcome.value).toEqual(result)
  expect(fetchIssue).toHaveBeenCalledTimes(2)
  expect(fetchIssue).toHaveBeenLastCalledWith(reference, expect.any(AbortSignal), true)
})
it('retains the cached card after an explicit retry fails', async () => {
  const result: IssueHoverOutcome = { kind: 'sourcePicker', ...reference, sources: [] }
  const fetchIssue = vi.fn()
    .mockResolvedValueOnce(result)
    .mockResolvedValueOnce({ kind: 'unavailable', ...reference, reason: 'network' })
  const { hover, anchor } = fixture(fetchIssue)
  await hover.prefetch([reference], new AbortController().signal)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(true)
  expect(await hover.retry(reference)).toEqual(result)
  expect(hover.outcome.value).toEqual(result)
  expect(hover.loading.value).toBe(false)
  expect(fetchIssue).toHaveBeenCalledTimes(2)
  expect(fetchIssue).toHaveBeenLastCalledWith(reference, expect.any(AbortSignal), true)
})
it.each(['network', 'invalidResponse'] as const)('preserves a %s refusal when retrying a tokenized reference', async reason => {
  const tokenized: IssueReference = { ...reference, kind: 'tracker', repository: null, start: 0, end: reference.issueId.length }
  const fetchIssue = vi.fn<() => Promise<IssueHoverOutcome>>()
  if (reason === 'network') fetchIssue.mockRejectedValueOnce(new Error('Preview unavailable'))
  else fetchIssue.mockResolvedValueOnce({ kind: 'notFound', connectionId: reference.connectionId, issueId: 'NGG-22' })
  const { hover } = fixture(fetchIssue)
  expect(await hover.retry(tokenized)).toEqual({ kind: 'unavailable', ...reference, reason })
  expect(fetchIssue).toHaveBeenCalledTimes(1)
})
it.each([
  { kind: 'notFound', ...reference },
  { kind: 'signInRequired', ...reference },
] as const)('evicts the cached card when a retry answers $kind', async miss => {
  const found: IssueHoverOutcome = { kind: 'found', issue: {
    connectionId: reference.connectionId, issueId: reference.issueId, summary: 'Cached summary',
    project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open',
    priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null,
    reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null,
    estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null } }
  let finish!: (value: IssueHoverOutcome) => void
  const fetchIssue = vi.fn()
    .mockResolvedValueOnce(found)
    .mockResolvedValueOnce(miss)
    .mockImplementationOnce(() => new Promise<IssueHoverOutcome>(resolve => { finish = resolve }))
  const { hover, anchor } = fixture(fetchIssue)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.outcome.value).toEqual(found)
  expect(hover.visible.value).toBe(true)
  expect(await hover.retry(reference)).toEqual(miss)
  expect(hover.outcome.value).toEqual(miss)
  expect(hover.visible.value).toBe(false)
  hover.dismiss()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(fetchIssue).toHaveBeenCalledTimes(3)
  expect(fetchIssue).toHaveBeenLastCalledWith(expect.objectContaining(reference), expect.any(AbortSignal), false)
  expect(hover.outcome.value).toBeNull()
  expect(hover.visible.value).toBe(false)
  expect(hover.loading.value).toBe(true)
  finish(miss)
  await flushPromises()
  expect(hover.outcome.value).toEqual(miss)
  expect(hover.visible.value).toBe(false)
  expect(hover.loading.value).toBe(false)
})
it('aborts thirty two completed stale requests when the context changes', async () => {
  const staleRefreshCount = 32
  const signals: AbortSignal[] = []
  const fetchIssue = vi.fn(async (target: IssueHoverReference, signal: AbortSignal): Promise<IssueHoverOutcome> => {
    signals.push(signal)
    return { kind: 'sourcePicker', ...target, sources: [] }
  })
  const { hover, context } = fixture(fetchIssue)
  const references = Array.from({ length: staleRefreshCount }, (_, index) => ({
    connectionId: 'tracker', issueId: `NGG-${index + 1}`, 
  }))
  expect(references.length).toBeGreaterThan(1)
  for (let offset = 0; offset < references.length; offset += ISSUE_HOVER.prefetchCapacity) {
    await hover.prefetch(references.slice(offset, offset + ISSUE_HOVER.prefetchCapacity), new AbortController().signal)
  }
  expect(signals.length).toBeGreaterThan(1)
  expect(signals).toHaveLength(references.length)
  context.value = 'repo|connection-generation-2'
  expect(signals.every(signal => signal.aborted)).toBe(true)
})
it('keeps the combined trigger/card hover region and supports keyboard card focus', async () => {
  const { hover, anchor } = fixture()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  const card = document.createElement('section'); card.tabIndex = -1; document.body.append(card); hover.card.value = card
  hover.leave(new MouseEvent('mouseleave', { relatedTarget: card }))
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.closeDelayMs)
  expect(hover.visible.value).toBe(true)
  hover.focusCard(new KeyboardEvent('keydown', { key: 'ArrowDown' }))
  expect(document.activeElement).toBe(card)
  card.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  expect(hover.visible.value).toBe(false)
  expect(document.activeElement).toBe(anchor)
})
it('does not reopen after an outside dismissal restores no trigger focus', async () => {
  const { hover, anchor, fetchIssue } = fixture()
  anchor.addEventListener('focus', () => hover.enter(reference, anchor, false))
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  const card = document.createElement('section')
  card.tabIndex = -1
  document.body.append(card)
  hover.card.value = card
  card.focus()
  hover.close(false)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(false)
  expect(fetchIssue).toHaveBeenCalledTimes(1)
})
it('shares the three-second pin timer and preserves a pinned issue after leave', async () => {
  const { hover, anchor } = fixture()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(true)
  const card = document.createElement('section')
  document.body.append(card)
  hover.card.value = card
  await vi.advanceTimersByTimeAsync(cardEnterAfterMs)
  hover.leave(new MouseEvent('mouseleave', { relatedTarget: card }))
  hover.cardEnter()
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.pinAfterMs - cardEnterAfterMs - 1)
  expect(hover.pinned.value).toBe(false)
  await vi.advanceTimersByTimeAsync(1)
  expect(hover.pinned.value).toBe(true)
  hover.leave(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.closeDelayMs)
  expect(hover.visible.value).toBe(true)
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  expect(hover.visible.value).toBe(false)
})
it('does not pin an issue opened by keyboard focus', async () => {
  const { hover, anchor } = fixture()
  hover.enter(reference, anchor, false)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs + COMMIT_HOVER.pinAfterMs)
  expect(hover.visible.value).toBe(true)
  expect(hover.pinned.value).toBe(false)
})
it('opens linked issues from inside the card without removing their anchor', async () => {
  const fetchIssue = vi.fn(async (target: { connectionId: string; issueId: string }): Promise<IssueHoverOutcome> =>
    target.issueId === reference.issueId ? { kind: 'providerLink', ...target } : { kind: 'notFound', ...target })
  const { hover, anchor } = fixture(fetchIssue)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  const card = document.createElement('section')
  card.tabIndex = -1
  const linked = document.createElement('button')
  linked.textContent = 'NGG-22'
  card.append(linked); document.body.append(card); hover.card.value = card
  linked.focus()
  hover.enter({ connectionId: 'tracker', issueId: 'NGG-22' }, linked)
  expect(hover.visible.value).toBe(true)
  expect(hover.loading.value).toBe(false)
  expect(linked.isConnected).toBe(true)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(fetchIssue).toHaveBeenLastCalledWith({ connectionId: 'tracker', issueId: 'NGG-22', connectionIds: undefined }, expect.any(AbortSignal), false)
  expect(hover.outcome.value).toEqual({ kind: 'notFound', connectionId: 'tracker', issueId: 'NGG-22' })
  expect(hover.visible.value).toBe(false)
  expect(hover.target.value?.anchor).toBe(anchor)
  expect(document.activeElement).toBe(card)
})
it.each([
  { kind: 'notFound', ...reference },
  { kind: 'signInRequired', ...reference },
  { kind: 'unavailable', ...reference, reason: 'network' as const },
] as const)('does not open a header-only card for %s', async outcome => {
  const { hover, anchor } = fixture(vi.fn(async () => outcome))
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.outcome.value).toEqual(outcome)
  expect(hover.visible.value).toBe(false)
})
it('returns a recovered retry after the failed hover is dismissed', async () => {
  const recovered: IssueHoverOutcome = { kind: 'providerLink', ...reference }
  const fetchIssue = vi.fn().mockResolvedValueOnce(missing).mockResolvedValueOnce(recovered)
  const { hover, anchor } = fixture(fetchIssue)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.outcome.value).toEqual(missing)
  hover.dismiss()
  expect(hover.target.value).toBeNull()
  expect(await hover.retry(reference)).toEqual(recovered)
  expect(fetchIssue).toHaveBeenCalledTimes(2)
  expect(hover.outcome.value).toBeNull()
  expect(hover.visible.value).toBe(false)
})
it('keeps a pending lookup out of the card until a body is ready', async () => {
  let finish!: (value: IssueHoverOutcome) => void
  const { hover, anchor } = fixture(vi.fn(() => new Promise<IssueHoverOutcome>(resolve => { finish = resolve })))
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(false)
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.pinAfterMs)
  expect(hover.pinned.value).toBe(false)
  finish({ kind: 'providerLink', ...reference })
  await flushPromises()
  expect(hover.visible.value).toBe(true)
})
it('never publishes late results after repository or credential generation changes', async () => {
  let complete!: (value: TrackerIssueOutcome) => void
  const fetchIssue = vi.fn(() => new Promise<TrackerIssueOutcome>(resolve => { complete = resolve }))
  const { hover, anchor, context } = fixture(fetchIssue)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.loading.value).toBe(true)
  context.value = 'other-repo|connection-generation-2'
  complete(missing)
  await Promise.resolve()
  expect(hover.target.value).toBeNull()
  expect(hover.outcome.value).toBeNull()
  expect(hover.visible.value).toBe(false)
})
it('dismisses removed anchors and scrolling outside the card', async () => {
  const { hover, anchor } = fixture()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  anchor.remove()
  await Promise.resolve()
  expect(hover.visible.value).toBe(false)
  document.body.append(anchor)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  document.dispatchEvent(new Event('scroll'))
  expect(hover.visible.value).toBe(false)
})
it('rejects a mismatched issue identity instead of showing a different issue', async () => {
  const { hover, anchor } = fixture(vi.fn(async (): Promise<TrackerIssueOutcome> => ({ kind: 'notFound', connectionId: 'other', issueId: 'NGG-21' })))
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.outcome.value).toEqual({ kind: 'unavailable', ...reference, reason: 'invalidResponse' })
})

it('dismisses a recycled anchor whose visible reference changes', async () => {
  const { hover, anchor } = fixture()
  anchor.textContent = 'NGG-21'
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  anchor.textContent = 'NGG-99'
  await Promise.resolve()
  expect(hover.target.value).toBeNull()
  expect(hover.visible.value).toBe(false)
})

it('restores anchor focus on explicit user close without doing so on context invalidation', async () => {
  const { hover, anchor, context } = fixture()
  anchor.addEventListener('focus', () => hover.enter(reference, anchor, false))
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  const card = document.createElement('section')
  const close = document.createElement('button')
  card.append(close); document.body.append(card); hover.card.value = card
  close.focus()
  hover.close()
  expect(document.activeElement).toBe(anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.target.value).toBeNull()
  expect(hover.visible.value).toBe(false)
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  close.focus()
  context.value = 'different-repository'
  expect(document.activeElement).toBe(close)
})


it('dismisses a connected Vue v-show anchor and refuses its late result', async () => {
  let complete!: (value: TrackerIssueOutcome) => void
  const fetchIssue = vi.fn(() => new Promise<TrackerIssueOutcome>(resolve => { complete = resolve }))
  const { hover } = fixture(fetchIssue)
  const shown = ref(true)
  const wrapper = mount({ render: () => withDirectives(h('section', [h('button', 'NGG-21')]), [[vShow, shown.value]]) }, { attachTo: document.body })
  cleanups.push(() => wrapper.unmount())
  const anchor = wrapper.get('button').element
  anchor.focus()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(false)
  expect(hover.loading.value).toBe(true)
  shown.value = false
  await nextTick(); await Promise.resolve()
  expect(anchor.isConnected).toBe(true)
  expect(hover.visible.value).toBe(false)
  expect(hover.target.value).toBeNull()
  complete(missing); await Promise.resolve()
  expect(hover.outcome.value).toBeNull()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(fetchIssue).toHaveBeenCalledTimes(1)
})

it.each([
  ['hidden', ''], ['inert', ''], ['aria-hidden', 'true'],
  ['style', 'visibility: hidden'], ['style', 'display: none'],
  ['class', 'hidden-issue-surface'],
])('cancels the pending hover when an ancestor gains %s=%s', async (attribute, value) => {
  const { hover, anchor, fetchIssue } = fixture()
  const style = document.createElement('style')
  style.textContent = '.hidden-issue-surface { display: none }'
  document.head.append(style); cleanups.push(() => style.remove())
  const surface = document.createElement('section')
  document.body.append(surface); surface.append(anchor)
  hover.enter(reference, anchor)
  surface.setAttribute(attribute, value)
  await Promise.resolve()
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(anchor.isConnected).toBe(true)
  expect(fetchIssue).toHaveBeenCalledTimes(1)
  expect(hover.visible.value).toBe(false)
  expect(hover.outcome.value).toBeNull()
  expect(hover.target.value).toBeNull()
})

it('keeps an active hover during unrelated card positioning and visible ancestor changes', async () => {
  const { hover, anchor } = fixture()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  const card = document.createElement('section')
  document.body.append(card); hover.card.value = card
  card.style.left = '100px'; card.style.top = '200px'
  anchor.className = 'selected'
  await Promise.resolve()
  expect(hover.visible.value).toBe(true)
  expect(hover.outcome.value).toEqual({ kind: 'providerLink', ...reference })
})
