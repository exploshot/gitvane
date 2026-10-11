import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { defineComponent, h } from 'vue'

import { handleReviewKeyboardEvent, isReviewKeyboardTargetEditable, isReviewKeyboardTargetInteractive, useReviewKeyboard } from '@/composables/useReviewKeyboard'
import type { ReviewKeyboardHandlers } from '@/composables/useReviewKeyboard'
import { REVIEW_SHORTCUTS } from '@/constants/reviewShortcuts'
import { setActiveKeyboardBindings } from '@/constants/keyboardShortcuts'
import { isMacOsPlatform } from '@/composables/usePlatform'
import type { ReviewShortcut, ReviewShortcutId } from '@/constants/reviewShortcuts'
import type { ReviewMode } from '@/constants/reviewAnalysis'

interface RecordedCall {
  handler: string
  mode: ReviewMode | null
}

afterEach(() => setActiveKeyboardBindings({}))

it('uses a custom review binding and releases its old key', () => {
  setActiveKeyboardBindings({ 'review-mode-files': 'Mod+KeyY' })
  const state = recorder()
  const custom = new KeyboardEvent('keydown', { key: 'y', code: 'KeyY', metaKey: isMacOsPlatform(), ctrlKey: !isMacOsPlatform() })
  expect(handleReviewKeyboardEvent(custom, state.handlers)).toBe(true)
  expect(state.calls[0]).toEqual({ handler: 'setMode', mode: 'files' })
  expect(handleReviewKeyboardEvent(new KeyboardEvent('keydown', { key: '1' }), state.handlers)).toBe(false)
})

interface Recorder {
  calls: RecordedCall[]
  handlers: ReviewKeyboardHandlers
}

function recorder(overrides: Partial<ReviewKeyboardHandlers> = {}): Recorder {
  const calls: RecordedCall[] = []
  const record = (handler: string) => () => { calls.push({ handler, mode: null }) }
  return {
    calls,
    handlers: {
      setMode: (mode: ReviewMode) => { calls.push({ handler: 'setMode', mode }) },
      showComments: record('showComments'),
      nextStep: record('nextStep'),
      previousStep: record('previousStep'),
      nextFile: record('nextFile'),
      previousFile: record('previousFile'),
      nextStack: record('nextStack'),
      previousStack: record('previousStack'),
      toggleExpandNode: record('toggleExpandNode'),
      commentOnLine: record('commentOnLine'),
      zoomIn: record('zoomIn'),
      zoomOut: record('zoomOut'),
      zoomToFit: record('zoomToFit'),
      toggleDetailPane: record('toggleDetailPane'),
      maximizeDetailPane: record('maximizeDetailPane'),
      openShortcutSheet: record('openShortcutSheet'),
      closePaneOrComposer: record('closePaneOrComposer'),
      ...overrides,
    },
  }
}

function press(key: string, target?: EventTarget): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
  if (target !== undefined) Object.defineProperty(event, 'target', { value: target })
  return event
}

const EXPECTED_HANDLER: Record<ReviewShortcutId, string> = {
  modeFiles: 'setMode',
  modeComments: 'showComments',
  modeConstellation: 'setMode',
  nextNode: 'nextStep',
  previousNode: 'previousStep',
  nextSibling: 'nextFile',
  previousSibling: 'previousFile',
  nextFile: 'nextFile',
  previousFile: 'previousFile',
  nextStack: 'nextStack',
  previousStack: 'previousStack',
  toggleExpandNode: 'toggleExpandNode',
  closePaneOrComposer: 'closePaneOrComposer',
  commentOnLine: 'commentOnLine',
  zoomIn: 'zoomIn',
  zoomOut: 'zoomOut',
  zoomToFit: 'zoomToFit',
  toggleDetailPane: 'toggleDetailPane',
  maximizeDetailPane: 'maximizeDetailPane',
  openShortcutSheet: 'openShortcutSheet',
  nextHunk: 'nextStep',
  previousHunk: 'previousStep',
}

const boundShortcuts: readonly ReviewShortcut[] = REVIEW_SHORTCUTS.filter((shortcut) => shortcut.keys.length > 0)
const ESCAPE_SHORTCUT = REVIEW_SHORTCUTS.find((shortcut) => shortcut.id === 'closePaneOrComposer')

describe('handleReviewKeyboardEvent', () => {
  it('routes every bound review shortcut to exactly one handler', () => {
    expect(boundShortcuts.length).toBeGreaterThan(15)
    for (const shortcut of boundShortcuts) {
      for (const key of shortcut.keys) {
        const spy = recorder()
        expect(handleReviewKeyboardEvent(press(key), spy.handlers)).toBe(true)
        expect(spy.calls.map((call) => call.handler)).toEqual([EXPECTED_HANDLER[shortcut.id]])
      }
    }
  })

  it('switches mode on the view shortcuts', () => {
    const spy = recorder()
    for (const id of ['modeFiles', 'modeConstellation'] as const) {
      const shortcut = REVIEW_SHORTCUTS.find((candidate) => candidate.id === id)
      expect(shortcut).toBeDefined()
      handleReviewKeyboardEvent(press(shortcut?.keys[0] ?? ''), spy.handlers)
    }
    expect(spy.calls.map((call) => call.mode)).toEqual(['files', 'constellation'])
  })

  it('routes constellation density keys without switching review modes', () => {
    const densities: string[] = []
    const spy = recorder({ constellationActive: () => true, setDensity: density => densities.push(density) })
    for (const key of ['1', '2', '3']) expect(handleReviewKeyboardEvent(press(key), spy.handlers)).toBe(true)
    expect(densities).toEqual(['0.1x', '1x', '10x'])
    expect(spy.calls).toHaveLength(0)
  })

  it('marks read with either case of M in the constellation', () => {
    let marked = 0
    const spy = recorder({ constellationActive: () => true, markRead: () => { marked += 1 } })
    for (const key of ['m', 'M']) expect(handleReviewKeyboardEvent(press(key), spy.handlers)).toBe(true)
    expect(marked).toBe(2)
    expect(spy.calls).toHaveLength(0)
  })

  it('reaches the constellation navigation handlers', () => {
    const navigation = boundShortcuts.filter((shortcut) => shortcut.group === 'navigation')
    expect(navigation.length).toBeGreaterThan(4)
    const spy = recorder()
    for (const shortcut of navigation) handleReviewKeyboardEvent(press(shortcut.keys[0] ?? ''), spy.handlers)
    expect(spy.calls).toHaveLength(navigation.length)
    expect(spy.calls.some((call) => call.handler === 'nextStack')).toBe(true)
  })

  it('reaches the diff and pane handlers', () => {
    const diff = boundShortcuts.filter((shortcut) => shortcut.group === 'diff')
    expect(diff.length).toBeGreaterThan(3)
    const spy = recorder()
    for (const shortcut of diff) handleReviewKeyboardEvent(press(shortcut.keys[0] ?? ''), spy.handlers)
    expect(spy.calls.map((call) => call.handler).sort()).toEqual(
      diff.map((shortcut) => EXPECTED_HANDLER[shortcut.id]).sort(),
    )
  })

  it('suppresses every binding except Escape while a composer is open', () => {
    expect(ESCAPE_SHORTCUT).toBeDefined()
    const suppressed = boundShortcuts.filter((shortcut) => shortcut.id !== 'closePaneOrComposer')
    expect(suppressed.length).toBeGreaterThan(14)
    const spy = recorder({ composerOpen: () => true })
    for (const shortcut of suppressed) {
      expect(handleReviewKeyboardEvent(press(shortcut.keys[0] ?? ''), spy.handlers)).toBe(false)
    }
    expect(spy.calls).toHaveLength(0)
    expect(handleReviewKeyboardEvent(press(ESCAPE_SHORTCUT?.keys[0] ?? ''), spy.handlers)).toBe(true)
    expect(spy.calls.map((call) => call.handler)).toEqual(['closePaneOrComposer'])
  })

  it('ignores a review key pressed with a command modifier', () => {
    const shortcut = boundShortcuts[0]
    expect(shortcut).toBeDefined()
    const spy = recorder()
    const event = new KeyboardEvent('keydown', { key: shortcut?.keys[0] ?? '', metaKey: true, cancelable: true })
    expect(handleReviewKeyboardEvent(event, spy.handlers)).toBe(false)
    expect(spy.calls).toHaveLength(0)
  })

  it('ignores keys typed into an editable target', () => {
    const textarea = document.createElement('textarea')
    const contentEditable = document.createElement('div')
    contentEditable.setAttribute('contenteditable', 'true')
    Object.defineProperty(contentEditable, 'isContentEditable', { value: true })
    expect(isReviewKeyboardTargetEditable(textarea)).toBe(true)
    expect(isReviewKeyboardTargetEditable(contentEditable)).toBe(true)
    expect(boundShortcuts.length).toBeGreaterThan(0)
    const spy = recorder()
    for (const shortcut of boundShortcuts) {
      expect(handleReviewKeyboardEvent(press(shortcut.keys[0] ?? '', textarea), spy.handlers)).toBe(false)
      expect(handleReviewKeyboardEvent(press(shortcut.keys[0] ?? '', contentEditable), spy.handlers)).toBe(false)
    }
    expect(spy.calls).toHaveLength(0)
  })

  it('leaves Enter on a focused button to its native action', () => {
    const spy = recorder()
    const host = defineComponent({
      setup() {
        useReviewKeyboard(spy.handlers)
        return () => h('button', { type: 'button' }, [h('span', 'Action')])
      },
    })
    const wrapper = mount(host, { attachTo: document.body })
    try {
      const button = wrapper.find('button').element
      const label = wrapper.find('span').element
      button.focus()
      expect(document.activeElement).toBe(button)
      expect(isReviewKeyboardTargetInteractive(button)).toBe(true)
      expect(isReviewKeyboardTargetInteractive(label)).toBe(true)
      const buttonEvent = press('Enter')
      button.dispatchEvent(buttonEvent)
      expect(buttonEvent.defaultPrevented).toBe(false)
      const labelEvent = press('Enter')
      label.dispatchEvent(labelEvent)
      expect(labelEvent.defaultPrevented).toBe(false)
      expect(spy.calls).toHaveLength(0)
    } finally {
      wrapper.unmount()
    }
  })

  it('stands down when the surface reports itself disabled', () => {
    const spy = recorder({ enabled: () => false })
    let handled = 0
    for (const shortcut of boundShortcuts) {
      if (handleReviewKeyboardEvent(press(shortcut.keys[0] ?? ''), spy.handlers)) handled += 1
    }
    expect(boundShortcuts.length).toBeGreaterThan(0)
    expect(handled).toBe(0)
    expect(spy.calls).toHaveLength(0)
  })

  it('leaves non-review keys alone', () => {
    const reviewKeys = new Set(boundShortcuts.flatMap((shortcut) => shortcut.keys))
    expect(reviewKeys.has('q')).toBe(false)
    const spy = recorder()
    expect(handleReviewKeyboardEvent(press('q'), spy.handlers)).toBe(false)
    expect(spy.calls).toHaveLength(0)
  })
})

describe('useReviewKeyboard', () => {
  it('listens while mounted and stops once unmounted', async () => {
    const spy = recorder()
    const host = defineComponent({
      setup() {
        useReviewKeyboard(spy.handlers)
        return () => h('div')
      },
    })
    const wrapper = mount(host)
    await wrapper.vm.$nextTick()
    const first = boundShortcuts[0]
    expect(first).toBeDefined()
    window.dispatchEvent(press(first?.keys[0] ?? ''))
    expect(spy.calls).toHaveLength(1)
    wrapper.unmount()
    window.dispatchEvent(press(first?.keys[0] ?? ''))
    expect(spy.calls).toHaveLength(1)
  })
})
