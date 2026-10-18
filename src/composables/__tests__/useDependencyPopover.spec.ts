import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, ref } from 'vue'
import { flushPromises } from '@vue/test-utils'
import { useDependencyPopover } from '@/composables/useDependencyPopover'
import { DEPENDENCY_POPOVER } from '@/constants/dependencyPopover'
import type { DecorationSpan } from '@/constants/dependencyInsights'
import type { DependencyIdentity, DependencyInsight } from '@/types/generated/bindings'

const identity: DependencyIdentity = { ecosystem: 'npm', name: 'example', aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' }
const insight: DependencyInsight = {
  identity, declared: { raw: '^1.0.0', span: null, kind: 'caret' },
  resolved: { version: '1.0.0', span: null, lockfilePath: 'pnpm-lock.yaml' }, resolutionState: 'resolved', unsupportedReason: null, failureReason: null,
  findings: [], releases: { state: 'offline', latestWithinConstraint: null, latestStableOverall: null, majorUpgrade: false },
  provenance: { source: 'osvBulkExport', bundleRevisionSha256: null, fetchedAtMillis: null, freshness: 'absent' }, status: 'offline',
}
const decoration: DecorationSpan = { identity, version: '1.0.0', content: 'example', lineByteStart: 0, span: { byteStart: 0, byteEnd: 7, line: 1, column: 1 } }
const cleanups: Array<() => void> = []
beforeEach(() => { setActivePinia(createPinia()) })
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup()
  vi.useRealTimers()
  document.body.innerHTML = ''
})
function fixture(fetchInsight = vi.fn(async (): Promise<DependencyInsight> => insight)) {
  vi.useFakeTimers()
  const context = ref('repo|head|file')
  const scope = effectScope()
  const popover = scope.run(() => useDependencyPopover(context, fetchInsight))!
  cleanups.push(() => scope.stop())
  const anchor = document.createElement('button')
  anchor.textContent = identity.name
  const card = document.createElement('section')
  card.tabIndex = -1
  document.body.append(anchor, card)
  popover.card.value = card
  return { popover, context, anchor, card, fetchInsight }
}

it('hover_opens_after_the_delay_and_pointer_gap_keeps_it_open', async () => {
  const { popover, anchor, fetchInsight } = fixture()
  popover.interact({ decoration, anchor, event: new MouseEvent('mouseenter') })
  await vi.advanceTimersByTimeAsync(DEPENDENCY_POPOVER.delayMs - 1)
  expect(popover.visible.value).toBe(false)
  expect(fetchInsight).not.toHaveBeenCalled()
  await vi.advanceTimersByTimeAsync(1)
  expect(popover.visible.value).toBe(true)
  popover.leave(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(DEPENDENCY_POPOVER.closeDelayMs - 1)
  popover.cardEnter()
  await vi.advanceTimersByTimeAsync(DEPENDENCY_POPOVER.closeDelayMs)
  expect(popover.visible.value).toBe(true)
  expect(fetchInsight).toHaveBeenCalledTimes(1)
  popover.leave(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(DEPENDENCY_POPOVER.closeDelayMs)
  expect(popover.visible.value).toBe(false)
})

it('click_pins_and_outside_click_dismisses', async () => {
  const { popover, anchor, card } = fixture()
  popover.interact({ decoration, anchor, event: new MouseEvent('click') })
  expect(popover.pinned.value).toBe(true)
  expect(popover.visible.value).toBe(true)
  popover.leave(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(DEPENDENCY_POPOVER.closeDelayMs)
  card.click()
  expect(popover.visible.value).toBe(true)
  document.body.click()
  expect(popover.pinned.value).toBe(false)
  expect(popover.visible.value).toBe(false)
})

it('escape_restores_focus_to_the_anchor', () => {
  const { popover, anchor, card } = fixture()
  popover.pin(identity, anchor, '1.0.0')
  card.focus()
  card.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  expect(popover.visible.value).toBe(false)
  expect(popover.pinned.value).toBe(false)
  expect(document.activeElement).toBe(anchor)
})

it('keyboard_enter_opens_and_arrowdown_moves_into_the_card', () => {
  const { popover, anchor, card } = fixture()
  anchor.focus()
  const enter = new KeyboardEvent('keydown', { key: 'Enter', cancelable: true })
  popover.interact({ decoration, anchor, event: enter })
  expect(enter.defaultPrevented).toBe(true)
  expect(popover.visible.value).toBe(true)
  popover.interact({ decoration, anchor, event: new KeyboardEvent('keydown', { key: 'ArrowDown' }) })
  expect(document.activeElement).toBe(card)
  const tab = new KeyboardEvent('keydown', { key: 'Tab', cancelable: true, bubbles: true })
  card.dispatchEvent(tab)
  expect(tab.defaultPrevented).toBe(false)
})

it('unpinned_popover_dismisses_when_its_anchor_unmounts', async () => {
  let resolve!: (value: DependencyInsight) => void
  const { popover, anchor } = fixture(vi.fn(() => new Promise<DependencyInsight>(done => { resolve = done })))
  popover.enter(identity, anchor, '1.0.0')
  await vi.advanceTimersByTimeAsync(DEPENDENCY_POPOVER.delayMs)
  expect(popover.loading.value).toBe(true)
  anchor.remove()
  await Promise.resolve()
  expect(popover.visible.value).toBe(false)
  resolve(insight)
  await Promise.resolve()
  expect(popover.insight.value).toBeNull()
  expect(popover.target.value).toBeNull()
})

it('pinned_card_keeps_its_package_identity_when_the_row_recycles', async () => {
  let resolve!: (value: DependencyInsight) => void
  const { popover, anchor, context, fetchInsight } = fixture(vi.fn(() => new Promise<DependencyInsight>(done => { resolve = done })))
  const original = { ...identity }
  popover.pin(original, anchor, '1.0.0')
  original.name = 'mutated-input'
  anchor.textContent = 'recycled-package'
  popover.enter({ ...identity, name: 'recycled-package' }, anchor, '1.0.0')
  await Promise.resolve()
  resolve(insight)
  await flushPromises()
  expect(popover.target.value?.identity).toEqual(identity)
  expect(popover.insight.value?.identity).toEqual(identity)
  expect(fetchInsight).toHaveBeenCalledTimes(1)
  anchor.remove()
  await Promise.resolve()
  expect(popover.visible.value).toBe(true)
  context.value = 'another-revision'
  expect(popover.target.value).toBeNull()
  expect(popover.insight.value).toBeNull()
  document.body.append(anchor)
  popover.pin(identity, anchor, '1.0.0')
  context.value = 'superseding-revision'
  resolve(insight)
  await flushPromises()
  expect(popover.insight.value).toBeNull()
  expect(popover.target.value).toBeNull()
  popover.pin(identity, anchor, '1.0.0')
  resolve({ ...insight, identity: { ...identity, name: 'wrong-response' } })
  await flushPromises()
  expect(popover.failure.value).toBe('invalid')
  expect(popover.insight.value).toBeNull()
})
