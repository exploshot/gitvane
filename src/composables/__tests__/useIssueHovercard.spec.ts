import { afterEach, expect, it, vi } from 'vitest'
import { effectScope, h, nextTick, ref, vShow, withDirectives } from 'vue'
import { mount } from '@vue/test-utils'
import { useIssueHovercard } from '@/composables/useIssueHovercard'
import type { TrackerIssueOutcome } from '@/types/generated/bindings'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { COMMIT_HOVER } from '@/constants/commitHover'

const reference = { connectionId: 'tracker', issueId: 'NGG-21' }
const missing: TrackerIssueOutcome = { kind: 'notFound', ...reference }
const cardEnterAfterMs = COMMIT_HOVER.pinAfterMs / 3
const cleanups: Array<() => void> = []
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); vi.useRealTimers(); document.body.innerHTML = '' })
function fixture(fetchIssue = vi.fn(async (): Promise<TrackerIssueOutcome> => missing)) {
  vi.useFakeTimers()
  const context = ref('repo|connection-generation-1')
  const scope = effectScope()
  const hover = scope.run(() => useIssueHovercard(context, fetchIssue))!
  cleanups.push(() => scope.stop())
  const anchor = document.createElement('button')
  document.body.append(anchor)
  return { hover, context, anchor, fetchIssue }
}
it('delays requests and cancels before opening on leave or Escape', async () => {
  const { hover, anchor, fetchIssue } = fixture()
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs - 1)
  expect(fetchIssue).not.toHaveBeenCalled()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(fetchIssue).not.toHaveBeenCalled()
  hover.enter(reference, anchor)
  hover.leave(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  expect(hover.visible.value).toBe(false)
  expect(fetchIssue).not.toHaveBeenCalled()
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
  const fetchIssue = vi.fn(async (target: { connectionId: string; issueId: string }): Promise<TrackerIssueOutcome> => ({ kind: 'notFound', ...target }))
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
  expect(fetchIssue).toHaveBeenLastCalledWith({ connectionId: 'tracker', issueId: 'NGG-22', connectionIds: undefined })
  expect(hover.outcome.value).toEqual({ kind: 'notFound', connectionId: 'tracker', issueId: 'NGG-22' })
  expect(hover.target.value?.anchor).toBe(anchor)
  expect(document.activeElement).toBe(card)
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
  hover.enter(reference, anchor)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  const card = document.createElement('section')
  const close = document.createElement('button')
  card.append(close); document.body.append(card); hover.card.value = card
  close.focus()
  hover.close()
  expect(document.activeElement).toBe(anchor)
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
  expect(hover.visible.value).toBe(true)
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
  expect(fetchIssue).not.toHaveBeenCalled()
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
  expect(hover.outcome.value).toEqual(missing)
})
