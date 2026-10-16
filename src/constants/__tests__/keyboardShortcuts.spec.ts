import { afterEach, describe, expect, it, vi } from 'vitest'

import {
  KEYBOARD_SHORTCUT_GROUP_ORDER,
  KEYBOARD_SHORTCUTS,
  chordFromKeyboardEvent,
  keyboardBindingConflict,
  mergeKeyboardBindings,
  resolvedKeyboardShortcut,
  keyboardShortcutChord,
  ignoresKeyboardShortcutTarget,
  matchesKeyboardShortcut,
  PUSH_SHORTCUT,
  ZOOM_IN_SHORTCUT,
  ZOOM_OUT_SHORTCUT,
  ZOOM_RESET_SHORTCUT,
  VIEW_SHORTCUTS,
} from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut, KeyboardShortcutGroup } from '@/constants/keyboardShortcuts'
import { isMacOsPlatform } from '@/composables/usePlatform'

const MINIMUM_SHORTCUT_POPULATION = 30
const MINIMUM_SHORTCUT_GROUP_POPULATION = 4
const GLOBAL_EQUIVALENT_GROUPS: readonly KeyboardShortcutGroup[] = ['Workspace', 'Repo actions', 'Navigation', 'Graph']

function chordKey(shortcut: KeyboardShortcut): string {
  return [...shortcut.modifiers].sort().join('+') + '::' + [...shortcut.keys].sort().join('+')
}

function keydown(init: KeyboardEventInit): KeyboardEvent {
  return new KeyboardEvent('keydown', init)
}

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllEnvs() })

describe('KEYBOARD_SHORTCUTS registry', () => {
  it('merges a binding and rejects unknown shortcuts and reserved chords', () => {
    const bindings = { 'repo-fetch': 'Mod+Alt+KeyY' }
    const merged = mergeKeyboardBindings(bindings)
    expect(merged['repo-fetch']).toEqual(resolvedKeyboardShortcut(KEYBOARD_SHORTCUTS.find(shortcut => shortcut.id === 'repo-fetch')!, bindings))
    expect(() => mergeKeyboardBindings({ unknown: 'Mod+KeyY' })).toThrow()
    expect(keyboardBindingConflict('repo-fetch', 'Mod+KeyQ', {}, true)).toContain('Reserved')
    expect(keyboardBindingConflict('repo-pull', 'Mod+Alt+KeyY', bindings, true)).toContain('Already assigned')
  })
  it('keeps saved bindings that collide with new zoom defaults and unbinds the zoom default', () => {
    const bindings = { 'repo-stage-selected': 'Mod+Equal' }
    const merged = mergeKeyboardBindings(bindings)
    expect(merged['repo-stage-selected']?.keys).toEqual(['Equal'])
    expect(merged['workspace-zoom-in']?.keys).toEqual([])
  })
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

  it('matches Mod to Cmd on macOS and Ctrl elsewhere', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'workspace-open-shortcuts')
    expect(shortcut).toBeDefined()
    vi.stubEnv('TAURI_ENV_PLATFORM', 'darwin')
    expect(matchesKeyboardShortcut(keydown({ key: '/', metaKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '/', ctrlKey: true }), shortcut!)).toBe(false)
    vi.stubEnv('TAURI_ENV_PLATFORM', 'linux')
    expect(matchesKeyboardShortcut(keydown({ key: '/', ctrlKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '/', metaKey: true }), shortcut!)).toBe(false)
    expect(matchesKeyboardShortcut(keydown({ key: '/' }), shortcut!)).toBe(false)
  })

  it('uses the Tauri platform for glyphs and Mod matching when the user agent claims Macintosh', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'workspace-open-shortcuts')
    expect(shortcut).toBeDefined()
    vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Mozilla/5.0 (Macintosh; Intel Mac OS X)')
    Object.defineProperty(navigator, 'userAgentData', { value: { platform: 'macOS' }, configurable: true })
    try {
      vi.stubEnv('TAURI_ENV_PLATFORM', 'linux')
      expect(keyboardShortcutChord(shortcut!, isMacOsPlatform())).toEqual(['Ctrl', '/'])
      expect(matchesKeyboardShortcut(keydown({ key: '/', ctrlKey: true }), shortcut!)).toBe(true)
      expect(matchesKeyboardShortcut(keydown({ key: '/', metaKey: true }), shortcut!)).toBe(false)
      expect(chordFromKeyboardEvent(keydown({ key: 'k', code: 'KeyK', ctrlKey: true }))).toBe('Mod+KeyK')
      expect(chordFromKeyboardEvent(keydown({ key: 'k', code: 'KeyK', metaKey: true }))).toBeNull()

      vi.stubEnv('TAURI_ENV_PLATFORM', 'darwin')
      expect(keyboardShortcutChord(shortcut!, isMacOsPlatform())).toEqual(['⌘', '/'])
      expect(matchesKeyboardShortcut(keydown({ key: '/', metaKey: true }), shortcut!)).toBe(true)
      expect(matchesKeyboardShortcut(keydown({ key: '/', ctrlKey: true }), shortcut!)).toBe(false)
      expect(chordFromKeyboardEvent(keydown({ key: 'k', code: 'KeyK', metaKey: true }))).toBe('Mod+KeyK')
      expect(chordFromKeyboardEvent(keydown({ key: 'k', code: 'KeyK', ctrlKey: true }))).toBeNull()
    } finally {
      Reflect.deleteProperty(navigator, 'userAgentData')
    }
  })

  it('lists zoom chords and matches Cmd or Ctrl equals, minus, and zero', () => {
    for (const shortcut of [ZOOM_IN_SHORTCUT, ZOOM_OUT_SHORTCUT, ZOOM_RESET_SHORTCUT]) {
      expect(KEYBOARD_SHORTCUTS).toContain(shortcut)
      expect(shortcut.group).toBe('Workspace')
    }
    for (const [platform, modifier] of [['darwin', 'metaKey'], ['linux', 'ctrlKey']] as const) {
      vi.stubEnv('TAURI_ENV_PLATFORM', platform)
      for (const [shortcut, key] of [[ZOOM_IN_SHORTCUT, '='], [ZOOM_OUT_SHORTCUT, '-'], [ZOOM_RESET_SHORTCUT, '0']] as const) {
        expect(matchesKeyboardShortcut(keydown({ key, [modifier]: true }), shortcut, true)).toBe(true)
        expect(matchesKeyboardShortcut(keydown({ key }), shortcut, true)).toBe(false)
      }
    }
  })

  it('matches zoom in when the layout needs Shift for equals or plus', () => {
    const layouts = [{ key: '=', shiftKey: true }, { key: '+', shiftKey: true }, { key: '+', shiftKey: false }] as const
    let cases = 0
    for (const [platform, modifier] of [['darwin', 'metaKey'], ['linux', 'ctrlKey']] as const) {
      vi.stubEnv('TAURI_ENV_PLATFORM', platform)
      for (const layout of layouts) {
        expect(matchesKeyboardShortcut(keydown({ ...layout, [modifier]: true }), ZOOM_IN_SHORTCUT, true)).toBe(true)
        cases += 1
      }
      expect(matchesKeyboardShortcut(keydown({ key: '-', shiftKey: true, [modifier]: true }), ZOOM_OUT_SHORTCUT, true)).toBe(false)
    }
    expect(cases).toBe(layouts.length * 2)
  })

  it('refuses a Shift chord that the Shift-agnostic zoom in default already answers', () => {
    expect(keyboardBindingConflict('repo-stage-selected', 'Mod+Shift+Equal', {}, true)).toContain(ZOOM_IN_SHORTCUT.label)
    expect(keyboardBindingConflict('repo-stage-selected', 'Mod+Shift+Equal', { 'workspace-zoom-in': 'Mod+Alt+Equal' }, true)).toBeNull()
  })

  it('unbinds the Shift-agnostic zoom in default when a saved binding claims its Shift chord', () => {
    const merged = mergeKeyboardBindings({ 'repo-stage-selected': 'Mod+Shift+Equal' })
    expect(merged['workspace-zoom-in']?.keys).toEqual([])
    expect(merged['repo-stage-selected']?.modifiers).toEqual(['Mod', 'Shift'])
  })

  it('requires the exact Shift state once zoom in is rebound', () => {
    const rebound = resolvedKeyboardShortcut(ZOOM_IN_SHORTCUT, { 'workspace-zoom-in': 'Mod+Shift+Equal' })
    expect(rebound.shiftAgnostic).toBeUndefined()
    expect(rebound.modifiers).toEqual(['Mod', 'Shift'])
  })

  it('ignores shortcut events from editors and menu controls', () => {
    const targets: HTMLElement[] = [
      document.createElement('input'), document.createElement('textarea'), document.createElement('select'),
    ]
    const contenteditable = document.createElement('div')
    contenteditable.contentEditable = 'true'
    targets.push(contenteditable)
    const menu = document.createElement('div')
    menu.setAttribute('role', 'menu')
    const menuitem = document.createElement('button')
    menuitem.setAttribute('role', 'menuitem')
    menu.append(menuitem)
    targets.push(menu, menuitem)
    expect(targets.length).toBeGreaterThan(4)
    vi.stubEnv('TAURI_ENV_PLATFORM', 'linux')
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'navigation-close-tab')
    expect(shortcut).toBeDefined()
    for (const target of targets) {
      const event = keydown({ key: 'w', ctrlKey: true })
      target.dispatchEvent(event)
      expect(ignoresKeyboardShortcutTarget(target)).toBe(true)
      expect(matchesKeyboardShortcut(event, shortcut!)).toBe(false)
    }
  })

  it('keeps the Push binding clear of the Linux Unicode input chord', () => {
    vi.stubEnv('TAURI_ENV_PLATFORM', 'linux')
    expect(matchesKeyboardShortcut(keydown({ key: 'u', code: 'KeyU', ctrlKey: true, shiftKey: true }), PUSH_SHORTCUT)).toBe(false)
    expect(matchesKeyboardShortcut(keydown({ key: 'p', code: 'KeyP', ctrlKey: true, altKey: true }), PUSH_SHORTCUT)).toBe(true)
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
    vi.stubEnv('TAURI_ENV_PLATFORM', 'darwin')
    expect(matchesKeyboardShortcut(keydown({ key: 'k', metaKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'k', ctrlKey: true }), shortcut!)).toBe(false)
    vi.stubEnv('TAURI_ENV_PLATFORM', 'linux')
    expect(matchesKeyboardShortcut(keydown({ key: 'k', ctrlKey: true }), shortcut!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'k' }), shortcut!)).toBe(false)
  })

  it('renders the platform-appropriate modifier symbol for the chord', () => {
    const shortcut = KEYBOARD_SHORTCUTS.find(item => item.id === 'workspace-open-shortcuts')
    expect(shortcut).toBeDefined()
    expect(keyboardShortcutChord(shortcut!, true)).toEqual(['⌘', '/'])
    expect(keyboardShortcutChord(shortcut!, false)).toEqual(['Ctrl', '/'])
  })

  it('lists every bound action the audit found missing, including the previously undocumented keys', () => {
    const ids = KEYBOARD_SHORTCUTS.map(shortcut => shortcut.id)
    const required = [
      'repo-commit', 'repo-fetch', 'repo-pull', 'repo-push', 'repo-refresh',
      'navigation-new-tab', 'navigation-close-tab', 'navigation-show-home', 'navigation-show-repository',
      'navigation-show-pull-requests', 'navigation-show-agents', 'graph-commit-details',
      'review-mode-files', 'review-mode-comments', 'review-mode-constellation',
      'issues-start-work', 'issues-open-in-provider',
    ]
    expect(required.length).toBeGreaterThan(0)
    expect(ids.filter(id => required.includes(id))).toHaveLength(required.length)
  })

  it('maps each view shortcut to a distinct view and a registered shortcut', () => {
    expect(VIEW_SHORTCUTS.length).toBeGreaterThanOrEqual(4)
    expect(new Set(VIEW_SHORTCUTS.map(entry => entry.view)).size).toBe(VIEW_SHORTCUTS.length)
    for (const entry of VIEW_SHORTCUTS) expect(KEYBOARD_SHORTCUTS).toContain(entry.shortcut)
  })

  it('requires shift for a Shift shortcut and matches by physical key code', () => {
    vi.stubEnv('TAURI_ENV_PLATFORM', 'darwin')
    const fetch = KEYBOARD_SHORTCUTS.find(item => item.id === 'repo-fetch')
    expect(fetch).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: 'F', code: 'KeyF', metaKey: true, shiftKey: true }), fetch!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'f', code: 'KeyF', metaKey: true }), fetch!)).toBe(false)
    expect(keyboardShortcutChord(fetch!, true)).toEqual(['⌘', '⇧', 'F'])
    expect(keyboardShortcutChord(fetch!, false)).toEqual(['Ctrl', 'Shift', 'F'])
  })

  it('matches Mod+Enter for commit and not a bare Enter', () => {
    vi.stubEnv('TAURI_ENV_PLATFORM', 'darwin')
    const commit = KEYBOARD_SHORTCUTS.find(item => item.id === 'repo-commit')
    expect(commit).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: 'Enter', metaKey: true }), commit!)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: 'Enter' }), commit!)).toBe(false)
  })

  it('matches the Alt view shortcuts by digit code even when Option rewrites the key', () => {
    const pullRequests = VIEW_SHORTCUTS.find(entry => entry.view === 'pullRequests')
    expect(pullRequests).toBeDefined()
    expect(matchesKeyboardShortcut(keydown({ key: '£', code: 'Digit3', altKey: true }), pullRequests!.shortcut)).toBe(true)
    expect(matchesKeyboardShortcut(keydown({ key: '3', code: 'Digit3' }), pullRequests!.shortcut)).toBe(false)
  })

  it('allows a scoped commit chord in an editor while keeping global shortcuts blocked there', () => {
    vi.stubEnv('TAURI_ENV_PLATFORM', 'darwin')
    const editor = document.createElement('textarea')
    const event = keydown({ key: 'Enter', metaKey: true })
    editor.dispatchEvent(event)
    const commit = KEYBOARD_SHORTCUTS.find(item => item.id === 'repo-commit')
    expect(commit).toBeDefined()
    expect(matchesKeyboardShortcut(event, commit!)).toBe(false)
    expect(matchesKeyboardShortcut(event, commit!, true)).toBe(true)
  })
})
