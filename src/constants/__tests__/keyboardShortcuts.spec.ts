import { describe, expect, it } from 'vitest'

import {
  KEYBOARD_SHORTCUT_GROUP_ORDER,
  KEYBOARD_SHORTCUTS,
  keyboardShortcutChord,
  matchesKeyboardShortcut,
} from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut, KeyboardShortcutGroup } from '@/constants/keyboardShortcuts'

const MINIMUM_SHORTCUT_POPULATION = 9
const MINIMUM_SHORTCUT_GROUP_POPULATION = 4
const GLOBAL_EQUIVALENT_GROUPS: readonly KeyboardShortcutGroup[] = ['Workspace', 'Repo actions', 'Navigation', 'Graph']

function chordKey(shortcut: KeyboardShortcut): string {
  return [...shortcut.modifiers].sort().join('+') + '::' + [...shortcut.keys].sort().join('+')
}

function keydown(init: KeyboardEventInit): KeyboardEvent {
  return new KeyboardEvent('keydown', init)
}

describe('KEYBOARD_SHORTCUTS registry', () => {
  it('has at least the currently known population of real shortcuts', () => {
    expect(KEYBOARD_SHORTCUTS.length).toBeGreaterThanOrEqual(MINIMUM_SHORTCUT_POPULATION)
  })

  it('has no duplicate ids', () => {
    const ids = KEYBOARD_SHORTCUTS.map(shortcut => shortcut.id)
    expect(new Set(ids).size).toBe(ids.length)
  })

  it('has no duplicate key combinations within a group', () => {
    const groups = new Set(KEYBOARD_SHORTCUTS.map(shortcut => shortcut.group))
    expect(groups.size).toBeGreaterThanOrEqual(MINIMUM_SHORTCUT_GROUP_POPULATION)
    for (const group of groups) {
      expect(KEYBOARD_SHORTCUT_GROUP_ORDER).toContain(group)
      const chords = KEYBOARD_SHORTCUTS.filter(shortcut => shortcut.group === group).map(chordKey)
      expect(chords.length).toBeGreaterThan(0)
      expect(new Set(chords).size).toBe(chords.length)
    }
  })

  it('keeps every unmodified global-equivalent chord out of the review and diff groups', () => {
    const unmodifiedGlobals = KEYBOARD_SHORTCUTS
      .filter(shortcut => GLOBAL_EQUIVALENT_GROUPS.includes(shortcut.group) && shortcut.modifiers.length === 0)
      .flatMap(shortcut => shortcut.keys)
    const scopedKeys = KEYBOARD_SHORTCUTS
      .filter(shortcut => !GLOBAL_EQUIVALENT_GROUPS.includes(shortcut.group))
      .flatMap(shortcut => shortcut.keys)
    expect(unmodifiedGlobals.length).toBeGreaterThan(0)
    expect(scopedKeys.length).toBeGreaterThan(0)
    expect(unmodifiedGlobals.filter(key => scopedKeys.includes(key))).toEqual([])
  })

  it('assigns every shortcut a group present in the display order', () => {
    for (const shortcut of KEYBOARD_SHORTCUTS) {
      expect(KEYBOARD_SHORTCUT_GROUP_ORDER).toContain(shortcut.group)
    }
  })

  it('matches the platform Mod modifier against both metaKey and ctrlKey', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'workspace-open-shortcuts')
    expect(shortcut).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: '/', metaKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '/', ctrlKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '/' }), shortcut!)).toBe(false)
  })

  it('matches an Alt-modified shortcut only with altKey held', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'navigation-move-tab-left')
    expect(shortcut).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: 'ArrowLeft', altKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'ArrowLeft' }), shortcut!)).toBe(false)
  })

  it('matches any of the multiple key aliases for an unmodified shortcut', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'repo-stage-selected')
    expect(shortcut).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: '+' }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '=' }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'Add' }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '-' }), shortcut!)).toBe(false)
  })

  it('matches the global search shortcut on Mod+K from any surface', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'navigation-open-global-search')
    expect(shortcut).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: 'k', metaKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'k', ctrlKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'k' }), shortcut!)).toBe(false)
  })

  it('renders the platform-appropriate modifier symbol for the chord', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'workspace-open-shortcuts')
    expect(shortcut).toBeDefined()
    expect(keyboardShortcutChord(shortcut!, true)).toEqual(['⌘', '/'])
    expect(keyboardShortcutChord(shortcut!, false)).toEqual(['Ctrl', '/'])
  })
})
