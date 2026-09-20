import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { defineComponent, h } from 'vue'

import { handleReviewKeyboardEvent, isReviewKeyboardTargetEditable, useReviewKeyboard } from '@/composables/useReviewKeyboard'
import type { ReviewKeyboardHandlers } from '@/composables/useReviewKeyboard'
import { KEYBOARD_SHORTCUTS } from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut } from '@/constants/keyboardShortcuts'
import type { ReviewMode } from '@/constants/reviewAnalysis'

interface RecordedCall {
  handler: string
  mode: ReviewMode | null
}

interface Recorder {
  calls: RecordedCall[]
  handlers: ReviewKeyboardHandlers
}

function recorder(enabled?: () => boolean): Recorder {
  const calls: RecordedCall[] = []
  const record = (handler: string): void => { calls.push({ handler, mode: null }) }
  return {
    calls,
    handlers: {
      setMode: (mode: ReviewMode) => { calls.push({ handler: 'setMode', mode }) },
      nextStep: () => record('nextStep'),
      previousStep: () => record('previousStep'),
      nextFile: () => record('nextFile'),
      previousFile: () => record('previousFile'),
      enabled,
    },
  }
}

function press(shortcut: KeyboardShortcut, target?: EventTarget): KeyboardEvent {
  const key = shortcut.keys[0]
  if (key === undefined) throw new Error(`Shortcut ${shortcut.id} declares no key`)
  const event = new KeyboardEvent('keydown', {
    key,
    metaKey: shortcut.modifiers.includes('Mod'),
    altKey: shortcut.modifiers.includes('Alt'),
    bubbles: true,
    cancelable: true,
  })
  if (target !== undefined) Object.defineProperty(event, 'target', { value: target })
  return event
}

const reviewShortcuts = KEYBOARD_SHORTCUTS.filter((shortcut) => shortcut.group === 'Review')

describe('handleReviewKeyboardEvent', () => {
  it('routes every registered Review shortcut to exactly one handler', () => {
    expect(reviewShortcuts.length).toBeGreaterThan(0)
    const handled: number[] = []
    for (const shortcut of reviewShortcuts) {
      const spy = recorder()
      expect(handleReviewKeyboardEvent(press(shortcut), spy.handlers)).toBe(true)
      handled.push(spy.calls.length)
    }
    expect(handled).toHaveLength(reviewShortcuts.length)
    expect(handled.every((count) => count === 1)).toBe(true)
  })

  it('switches mode on the mode shortcuts', () => {
    const spy = recorder()
    const modeShortcuts = reviewShortcuts.filter((shortcut) => shortcut.id.startsWith('review-mode-'))
    expect(modeShortcuts.length).toBeGreaterThan(1)
    for (const shortcut of modeShortcuts) handleReviewKeyboardEvent(press(shortcut), spy.handlers)
    expect(spy.calls.map((call) => call.mode)).toEqual(['files', 'constellation'])
  })

  it('ignores a modifier-less shortcut pressed with a command modifier', () => {
    const plain = reviewShortcuts.find((shortcut) => shortcut.modifiers.length === 0)
    expect(plain).toBeDefined()
    if (plain === undefined) return
    const spy = recorder()
    const event = new KeyboardEvent('keydown', { key: plain.keys[0] ?? '', metaKey: true, cancelable: true })
    expect(handleReviewKeyboardEvent(event, spy.handlers)).toBe(false)
    expect(spy.calls).toHaveLength(0)
  })

  it('ignores keys typed into an editable target', () => {
    const textarea = document.createElement('textarea')
    const plain = reviewShortcuts.find((shortcut) => shortcut.modifiers.length === 0)
    expect(plain).toBeDefined()
    if (plain === undefined) return
    expect(isReviewKeyboardTargetEditable(textarea)).toBe(true)
    const spy = recorder()
    expect(handleReviewKeyboardEvent(press(plain, textarea), spy.handlers)).toBe(false)
    expect(spy.calls).toHaveLength(0)
  })

  it('stands down when the surface reports itself disabled', () => {
    const spy = recorder(() => false)
    let handled = 0
    for (const shortcut of reviewShortcuts) {
      if (handleReviewKeyboardEvent(press(shortcut), spy.handlers)) handled += 1
    }
    expect(reviewShortcuts.length).toBeGreaterThan(0)
    expect(handled).toBe(0)
    expect(spy.calls).toHaveLength(0)
  })

  it('leaves non-review keys alone', () => {
    const reviewKeys = new Set(reviewShortcuts.flatMap((shortcut) => shortcut.keys))
    expect(reviewKeys.has('q')).toBe(false)
    const spy = recorder()
    expect(handleReviewKeyboardEvent(new KeyboardEvent('keydown', { key: 'q' }), spy.handlers)).toBe(false)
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
    const first = reviewShortcuts[0]
    expect(first).toBeDefined()
    if (first === undefined) return
    window.dispatchEvent(press(first))
    expect(spy.calls).toHaveLength(1)
    wrapper.unmount()
    window.dispatchEvent(press(first))
    expect(spy.calls).toHaveLength(1)
  })
})
