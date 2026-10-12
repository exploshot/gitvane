import type { ShellView } from '@/constants/shell'
import { isMacOsPlatform } from '@/composables/usePlatform'

export type KeyboardShortcutModifier = 'Mod' | 'Alt' | 'Shift'

export type KeyboardShortcutGroup = 'Workspace' | 'Repo actions' | 'Navigation' | 'Graph' | 'Diff' | 'Review' | 'Issues'

export interface KeyboardShortcut {
  readonly id: string
  readonly group: KeyboardShortcutGroup
  readonly label: string
  readonly modifiers: readonly KeyboardShortcutModifier[]
  readonly keys: readonly string[]
  readonly code?: string
  readonly shiftAgnostic?: boolean
}

export const OPEN_SETTINGS_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-open-settings', group: 'Workspace', label: 'Open Settings',
  modifiers: ['Mod'], keys: [','],
}

export const OPEN_SHORTCUTS_MODAL_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-open-shortcuts', group: 'Workspace', label: 'Show keyboard shortcuts',
  modifiers: ['Mod'], keys: ['/'],
}

export const ZOOM_IN_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-zoom-in', group: 'Workspace', label: 'Zoom in',
  modifiers: ['Mod'], keys: ['=', '+'], shiftAgnostic: true,
}

export const ZOOM_OUT_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-zoom-out', group: 'Workspace', label: 'Zoom out',
  modifiers: ['Mod'], keys: ['-'],
}

export const ZOOM_RESET_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-zoom-reset', group: 'Workspace', label: 'Reset interface zoom',
  modifiers: ['Mod'], keys: ['0'],
}

export const STAGE_SELECTED_FILE_SHORTCUT: KeyboardShortcut = {
  id: 'repo-stage-selected', group: 'Repo actions', label: 'Stage the selected file',
  modifiers: [], keys: ['+', '=', 'Add'],
}

export const UNSTAGE_SELECTED_FILE_SHORTCUT: KeyboardShortcut = {
  id: 'repo-unstage-selected', group: 'Repo actions', label: 'Unstage the selected file',
  modifiers: [], keys: ['-', 'Subtract'],
}

export const COMMIT_SHORTCUT: KeyboardShortcut = {
  id: 'repo-commit', group: 'Repo actions', label: 'Commit the staged changes',
  modifiers: ['Mod'], keys: ['Enter'],
}

export const FETCH_SHORTCUT: KeyboardShortcut = {
  id: 'repo-fetch', group: 'Repo actions', label: 'Fetch from a remote',
  modifiers: ['Mod', 'Shift'], keys: ['F'], code: 'KeyF',
}

export const PULL_SHORTCUT: KeyboardShortcut = {
  id: 'repo-pull', group: 'Repo actions', label: 'Pull the current branch',
  modifiers: ['Mod', 'Shift'], keys: ['L'], code: 'KeyL',
}

export const PUSH_SHORTCUT: KeyboardShortcut = {
  id: 'repo-push', group: 'Repo actions', label: 'Push the current branch',
  modifiers: ['Mod', 'Alt'], keys: ['P'], code: 'KeyP',
}

export const REFRESH_REPOSITORY_SHORTCUT: KeyboardShortcut = {
  id: 'repo-refresh', group: 'Repo actions', label: 'Refresh the repository',
  modifiers: ['Mod'], keys: ['r'],
}

export const OPEN_GLOBAL_SEARCH_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-open-global-search', group: 'Navigation', label: 'Open global search',
  modifiers: ['Mod'], keys: ['k'],
}

export const OPEN_COMMAND_PALETTE_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-open-command-palette', group: 'Navigation', label: 'Open command palette',
  modifiers: ['Mod', 'Shift'], keys: ['P'], code: 'KeyP',
}

export const NEW_TAB_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-new-tab', group: 'Navigation', label: 'Open a repository in a new tab',
  modifiers: ['Mod'], keys: ['t'],
}

export const CLOSE_TAB_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-close-tab', group: 'Navigation', label: 'Close the active tab',
  modifiers: ['Mod'], keys: ['w'],
}

export const SHOW_HOME_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-show-home', group: 'Navigation', label: 'Go to Home',
  modifiers: ['Alt'], keys: ['1'], code: 'Digit1',
}

export const SHOW_REPOSITORY_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-show-repository', group: 'Navigation', label: 'Go to the repository',
  modifiers: ['Alt'], keys: ['2'], code: 'Digit2',
}

export const SHOW_PULL_REQUESTS_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-show-pull-requests', group: 'Navigation', label: 'Go to Pull requests',
  modifiers: ['Alt'], keys: ['3'], code: 'Digit3',
}

export const SHOW_AGENTS_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-show-agents', group: 'Navigation', label: 'Go to Agents',
  modifiers: ['Alt'], keys: ['4'], code: 'Digit4',
}

export const COMMIT_DETAILS_SHORTCUT: KeyboardShortcut = {
  id: 'graph-commit-details', group: 'Graph', label: 'Show the commit details popover',
  modifiers: ['Alt'], keys: ['ArrowDown'],
}

export const MOVE_TAB_LEFT_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-move-tab-left', group: 'Navigation', label: 'Move the active tab left',
  modifiers: ['Alt'], keys: ['ArrowLeft'],
}

export const MOVE_TAB_RIGHT_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-move-tab-right', group: 'Navigation', label: 'Move the active tab right',
  modifiers: ['Alt'], keys: ['ArrowRight'],
}

export const DIFF_PREVIOUS_HUNK_SHORTCUT: KeyboardShortcut = {
  id: 'diff-previous-hunk', group: 'Diff', label: 'Go to the previous hunk',
  modifiers: ['Alt'], keys: ['['], code: 'BracketLeft',
}

export const DIFF_NEXT_HUNK_SHORTCUT: KeyboardShortcut = {
  id: 'diff-next-hunk', group: 'Diff', label: 'Go to the next hunk',
  modifiers: ['Alt'], keys: [']'], code: 'BracketRight',
}

export const REVIEW_MODE_FILES_SHORTCUT: KeyboardShortcut = {
  id: 'review-mode-files', group: 'Review', label: 'Show the review files',
  modifiers: [], keys: ['1'],
}

export const REVIEW_MODE_COMMENTS_SHORTCUT: KeyboardShortcut = {
  id: 'review-mode-comments', group: 'Review', label: 'Show the review comments',
  modifiers: [], keys: ['2'],
}

export const REVIEW_MODE_CONSTELLATION_SHORTCUT: KeyboardShortcut = {
  id: 'review-mode-constellation', group: 'Review', label: 'Show the review constellation',
  modifiers: [], keys: ['3'],
}

export const REVIEW_NEXT_STEP_SHORTCUT: KeyboardShortcut = {
  id: 'review-next-step', group: 'Review', label: 'Go to the next review step',
  modifiers: [], keys: ['j'],
}

export const REVIEW_PREVIOUS_STEP_SHORTCUT: KeyboardShortcut = {
  id: 'review-previous-step', group: 'Review', label: 'Go to the previous review step',
  modifiers: [], keys: ['k'],
}

export const REVIEW_NEXT_FILE_SHORTCUT: KeyboardShortcut = {
  id: 'review-next-file', group: 'Review', label: 'Go to the next reviewed file',
  modifiers: [], keys: [']'],
}

export const REVIEW_PREVIOUS_FILE_SHORTCUT: KeyboardShortcut = {
  id: 'review-previous-file', group: 'Review', label: 'Go to the previous reviewed file',
  modifiers: [], keys: ['['],
}

export const REVIEW_SHORTCUT_SHEET_SHORTCUT: KeyboardShortcut = {
  id: 'review-shortcut-sheet', group: 'Review', label: 'Show every review shortcut',
  modifiers: [], keys: ['?'],
}

export const ISSUE_START_WORK_SHORTCUT: KeyboardShortcut = {
  id: 'issues-start-work', group: 'Issues', label: 'Start work on the selected issue',
  modifiers: [], keys: ['s', 'S'],
}

export const ISSUE_OPEN_IN_PROVIDER_SHORTCUT: KeyboardShortcut = {
  id: 'issues-open-in-provider', group: 'Issues', label: 'Open the selected issue in the provider',
  modifiers: [], keys: ['o', 'O'],
}

export const KEYBOARD_SHORTCUTS: readonly KeyboardShortcut[] = [
  OPEN_SETTINGS_SHORTCUT,
  OPEN_SHORTCUTS_MODAL_SHORTCUT,
  ZOOM_IN_SHORTCUT,
  ZOOM_OUT_SHORTCUT,
  ZOOM_RESET_SHORTCUT,
  STAGE_SELECTED_FILE_SHORTCUT,
  UNSTAGE_SELECTED_FILE_SHORTCUT,
  COMMIT_SHORTCUT,
  FETCH_SHORTCUT,
  PULL_SHORTCUT,
  PUSH_SHORTCUT,
  REFRESH_REPOSITORY_SHORTCUT,
  OPEN_GLOBAL_SEARCH_SHORTCUT,
  OPEN_COMMAND_PALETTE_SHORTCUT,
  NEW_TAB_SHORTCUT,
  CLOSE_TAB_SHORTCUT,
  SHOW_HOME_SHORTCUT,
  SHOW_REPOSITORY_SHORTCUT,
  SHOW_PULL_REQUESTS_SHORTCUT,
  SHOW_AGENTS_SHORTCUT,
  MOVE_TAB_LEFT_SHORTCUT,
  MOVE_TAB_RIGHT_SHORTCUT,
  COMMIT_DETAILS_SHORTCUT,
  DIFF_PREVIOUS_HUNK_SHORTCUT,
  DIFF_NEXT_HUNK_SHORTCUT,
  REVIEW_MODE_FILES_SHORTCUT,
  REVIEW_MODE_COMMENTS_SHORTCUT,
  REVIEW_MODE_CONSTELLATION_SHORTCUT,
  REVIEW_PREVIOUS_STEP_SHORTCUT,
  REVIEW_NEXT_STEP_SHORTCUT,
  REVIEW_PREVIOUS_FILE_SHORTCUT,
  REVIEW_NEXT_FILE_SHORTCUT,
  REVIEW_SHORTCUT_SHEET_SHORTCUT,
  ISSUE_START_WORK_SHORTCUT,
  ISSUE_OPEN_IN_PROVIDER_SHORTCUT,
]

export const RESERVED_OS_CHORDS = [
  { chord: 'Mod+KeyQ', platform: 'mac', label: 'Quit application' },
  { chord: 'Mod+KeyH', platform: 'mac', label: 'Hide application' },
  { chord: 'Mod+KeyM', platform: 'mac', label: 'Minimize window' },
  { chord: 'Alt+F4', platform: 'other', label: 'Close window' },
  { chord: 'Mod+Alt+Delete', platform: 'other', label: 'System security screen' },
] as const

export const KEYBOARD_BINDING_COPY = {
  record: 'Record shortcut',
  recording: 'Press a key combination',
  reset: 'Reset',
  resetAll: 'Reset all shortcuts',
  conflict: (label: string) => `Already assigned to ${label}.`,
  reserved: (label: string) => `Reserved by the operating system: ${label}.`,
  unknown: 'Unknown shortcut binding.',
} as const

const MODIFIER_KEYS = ['Control', 'Meta', 'Alt', 'Shift'] as const
const CHORD_PARTS = ['Mod', 'Alt', 'Shift'] as const
const KEY_CODE_PATTERN = /^(?:Key[A-Z]|Digit[0-9]|Arrow(?:Up|Down|Left|Right)|F(?:[1-9]|1[0-2])|Enter|Escape|Tab|Space|Backspace|Delete|Comma|Slash|Equal|Minus|BracketLeft|BracketRight|Add|Subtract)$/
const DEFAULT_KEY_CODES: Readonly<Record<string, string>> = { ',': 'Comma', '/': 'Slash', '?': 'Slash', '+': 'Equal', '=': 'Equal', '-': 'Minus', '[': 'BracketLeft', ']': 'BracketRight' }
let activeBindings: Readonly<Record<string, string>> = {}

export function setActiveKeyboardBindings(bindings: Readonly<Record<string, string>>): void {
  mergeKeyboardBindings(bindings)
  activeBindings = bindings
}

export function activeKeyboardBinding(id: string): string | undefined {
  return activeBindings[id]
}

export function mergeKeyboardBindings(bindings: Readonly<Record<string, string>>): Readonly<Record<string, KeyboardShortcut>> {
  const ids = new Set(KEYBOARD_SHORTCUTS.map(shortcut => shortcut.id))
  const savedChords = Object.entries(bindings)
  if (savedChords.some(([id, chord]) => !ids.has(id) || !validKeyboardChord(chord)
    || reservedKeyboardChordConflict(chord) !== null)
    || new Set(savedChords.map(([, chord]) => chord)).size !== savedChords.length) {
    throw new Error(KEYBOARD_BINDING_COPY.unknown)
  }
  return Object.fromEntries(KEYBOARD_SHORTCUTS.map(shortcut => [shortcut.id, resolvedKeyboardShortcut(shortcut, bindings)]))
}

export function defaultKeyboardChord(shortcut: KeyboardShortcut): string {
  const key = shortcut.code ?? shortcut.keys[0] ?? ''
  const code = DEFAULT_KEY_CODES[key] ?? (/^[a-z]$/i.test(key) ? `Key${key.toUpperCase()}` : /^[0-9]$/.test(key) ? `Digit${key}` : key)
  return [...shortcut.modifiers, code].join('+')
}

export function validKeyboardChord(chord: string): boolean {
  const parts = chord.split('+')
  const key = parts.pop()
  if (key === undefined || !KEY_CODE_PATTERN.test(key)) return false
  return parts.every((part, index) => {
    const position = CHORD_PARTS.indexOf(part as typeof CHORD_PARTS[number])
    return position >= 0 && (index === 0 || position > CHORD_PARTS.indexOf(parts[index - 1] as typeof CHORD_PARTS[number]))
  })
}

export function chordFromKeyboardEvent(event: KeyboardEvent, isMac = isMacOsPlatform()): string | null {
  if (MODIFIER_KEYS.some(key => key === event.key)) return null
  if (isMac ? event.ctrlKey : event.metaKey) return null
  const key = KEY_CODE_PATTERN.test(event.code) ? event.code : event.key
  const chord = [(isMac ? event.metaKey : event.ctrlKey) ? 'Mod' : null, event.altKey ? 'Alt' : null, event.shiftKey ? 'Shift' : null, key]
    .filter((part): part is string => part !== null).join('+')
  return validKeyboardChord(chord) ? chord : null
}

export function keyboardBindingConflict(id: string, chord: string, bindings: Readonly<Record<string, string>>, isMac = isMacOsPlatform()): string | null {
  const reserved = reservedKeyboardChordConflict(chord, isMac)
  if (reserved !== null) return reserved
  const other = KEYBOARD_SHORTCUTS.find(shortcut => shortcut.id !== id && keyboardChordsCollide(shortcut, bindings, chord))
  return other === undefined ? null : KEYBOARD_BINDING_COPY.conflict(other.label)
}

function keyboardChordsCollide(shortcut: KeyboardShortcut, bindings: Readonly<Record<string, string>>, chord: string): boolean {
  const bound = bindings[shortcut.id] ?? defaultKeyboardChord(shortcut)
  if (bound === chord) return true
  if (shortcut.shiftAgnostic !== true || bindings[shortcut.id] !== undefined) return false
  return withoutShift(bound) === withoutShift(chord)
}

function withoutShift(chord: string): string {
  return chord.split('+').filter(part => part !== 'Shift').join('+')
}

function reservedKeyboardChordConflict(chord: string, isMac = isMacOsPlatform()): string | null {
  const reserved = RESERVED_OS_CHORDS.find(entry => entry.chord === chord && (isMac ? entry.platform === 'mac' : entry.platform === 'other'))
  return reserved === undefined ? null : KEYBOARD_BINDING_COPY.reserved(reserved.label)
}

export function resolvedKeyboardShortcut(shortcut: KeyboardShortcut, bindings: Readonly<Record<string, string>> = activeBindings): KeyboardShortcut {
  const chord = bindings[shortcut.id]
  if (chord === undefined) {
    if (Object.values(bindings).some(saved => keyboardChordsCollide(shortcut, {}, saved))) return { ...shortcut, modifiers: [], keys: [], code: undefined }
    return shortcut
  }
  if (!validKeyboardChord(chord)) throw new Error(KEYBOARD_BINDING_COPY.unknown)
  const parts = chord.split('+')
  const key = parts.pop()
  if (key === undefined) return shortcut
  return { ...shortcut, modifiers: parts as KeyboardShortcutModifier[], keys: [key], code: key, shiftAgnostic: undefined }
}

export interface ViewShortcut {
  readonly shortcut: KeyboardShortcut
  readonly view: ShellView
}

export const VIEW_SHORTCUTS: readonly ViewShortcut[] = [
  { shortcut: SHOW_HOME_SHORTCUT, view: 'home' },
  { shortcut: SHOW_REPOSITORY_SHORTCUT, view: 'repository' },
  { shortcut: SHOW_PULL_REQUESTS_SHORTCUT, view: 'pullRequests' },
  { shortcut: SHOW_AGENTS_SHORTCUT, view: 'agents' },
]

export const KEYBOARD_SHORTCUT_GROUP_ORDER: readonly KeyboardShortcutGroup[] = [
  'Workspace', 'Repo actions', 'Navigation', 'Graph', 'Diff', 'Review', 'Issues',
]

export function matchesKeyboardShortcut(event: KeyboardEvent, shortcut: KeyboardShortcut, allowEditable = false): boolean {
  shortcut = resolvedKeyboardShortcut(shortcut)
  if (!allowEditable && ignoresKeyboardShortcutTarget(event.target)) return false
  const isMac = isMacOsPlatform()
  const hasMod = isMac ? event.metaKey : event.ctrlKey
  const hasOtherMod = isMac ? event.ctrlKey : event.metaKey
  const requiresMod = shortcut.modifiers.includes('Mod')
  const requiresAlt = shortcut.modifiers.includes('Alt')
  const requiresShift = shortcut.modifiers.includes('Shift')
  const matchesKey = shortcut.code === undefined
    ? shortcut.keys.includes(event.key)
    : event.code === shortcut.code
  return hasMod === requiresMod && !hasOtherMod && event.altKey === requiresAlt
    && (shortcut.shiftAgnostic === true || event.shiftKey === requiresShift) && matchesKey
}

export function ignoresKeyboardShortcutTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false
  const editable = target.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"]')
  if (editable !== null) return true
  const menuControl = target.closest('[role="menu"], [role="menuitem"]')
  return menuControl !== null || target instanceof HTMLElement && (target.isContentEditable === true || target.contentEditable === 'true')
}

const KEY_DISPLAY_OVERRIDES: Record<string, string> = {
  ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→',
  Comma: ',', Slash: '/', Equal: '=', Minus: '-', BracketLeft: '[', BracketRight: ']',
}

export function keyboardShortcutModifierSymbol(modifier: KeyboardShortcutModifier, isMac: boolean): string {
  if (modifier === 'Mod') return isMac ? '⌘' : 'Ctrl'
  if (modifier === 'Shift') return isMac ? '⇧' : 'Shift'
  return isMac ? '⌥' : 'Alt'
}

export function keyboardShortcutKeyDisplay(key: string): string {
  return KEY_DISPLAY_OVERRIDES[key] ?? (/^Key[A-Z]$/.test(key) ? key.slice(3) : /^Digit[0-9]$/.test(key) ? key.slice(5) : key)
}

export function keyboardShortcutChord(shortcut: KeyboardShortcut, isMac: boolean): readonly string[] {
  shortcut = resolvedKeyboardShortcut(shortcut)
  return [
    ...shortcut.modifiers.map(modifier => keyboardShortcutModifierSymbol(modifier, isMac)),
    keyboardShortcutKeyDisplay(shortcut.keys[0] ?? ''),
  ]
}

export const KEYBOARD_SHORTCUTS_COPY = {
  title: 'Keyboard shortcuts',
  filterLabel: 'Filter shortcuts',
  filterPlaceholder: 'Filter shortcuts',
  noMatches: 'No shortcuts match your filter.',
  footerButtonLabel: 'Shortcuts',
} as const
