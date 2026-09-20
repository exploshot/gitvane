export type KeyboardShortcutModifier = 'Mod' | 'Alt'

export type KeyboardShortcutGroup = 'Workspace' | 'Repo actions' | 'Navigation' | 'Graph' | 'Diff' | 'Review'

export interface KeyboardShortcut {
  readonly id: string
  readonly group: KeyboardShortcutGroup
  readonly label: string
  readonly modifiers: readonly KeyboardShortcutModifier[]
  readonly keys: readonly string[]
}

export const OPEN_SETTINGS_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-open-settings', group: 'Workspace', label: 'Open Settings',
  modifiers: ['Mod'], keys: [','],
}

export const OPEN_SHORTCUTS_MODAL_SHORTCUT: KeyboardShortcut = {
  id: 'workspace-open-shortcuts', group: 'Workspace', label: 'Show keyboard shortcuts',
  modifiers: ['Mod'], keys: ['/'],
}

export const STAGE_SELECTED_FILE_SHORTCUT: KeyboardShortcut = {
  id: 'repo-stage-selected', group: 'Repo actions', label: 'Stage the selected file',
  modifiers: [], keys: ['+', '=', 'Add'],
}

export const UNSTAGE_SELECTED_FILE_SHORTCUT: KeyboardShortcut = {
  id: 'repo-unstage-selected', group: 'Repo actions', label: 'Unstage the selected file',
  modifiers: [], keys: ['-', 'Subtract'],
}

export const OPEN_GLOBAL_SEARCH_SHORTCUT: KeyboardShortcut = {
  id: 'navigation-open-global-search', group: 'Navigation', label: 'Open global search',
  modifiers: ['Mod'], keys: ['k'],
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
  modifiers: [], keys: ['['],
}

export const DIFF_NEXT_HUNK_SHORTCUT: KeyboardShortcut = {
  id: 'diff-next-hunk', group: 'Diff', label: 'Go to the next hunk',
  modifiers: [], keys: [']'],
}

export const REVIEW_MODE_FILES_SHORTCUT: KeyboardShortcut = {
  id: 'review-mode-files', group: 'Review', label: 'Show the review files',
  modifiers: [], keys: ['1'],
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

export const KEYBOARD_SHORTCUTS: readonly KeyboardShortcut[] = [
  OPEN_SETTINGS_SHORTCUT,
  OPEN_SHORTCUTS_MODAL_SHORTCUT,
  STAGE_SELECTED_FILE_SHORTCUT,
  UNSTAGE_SELECTED_FILE_SHORTCUT,
  OPEN_GLOBAL_SEARCH_SHORTCUT,
  MOVE_TAB_LEFT_SHORTCUT,
  MOVE_TAB_RIGHT_SHORTCUT,
  DIFF_PREVIOUS_HUNK_SHORTCUT,
  DIFF_NEXT_HUNK_SHORTCUT,
  REVIEW_MODE_FILES_SHORTCUT,
  REVIEW_MODE_CONSTELLATION_SHORTCUT,
  REVIEW_PREVIOUS_STEP_SHORTCUT,
  REVIEW_NEXT_STEP_SHORTCUT,
  REVIEW_PREVIOUS_FILE_SHORTCUT,
  REVIEW_NEXT_FILE_SHORTCUT,
  REVIEW_SHORTCUT_SHEET_SHORTCUT,
]

export const KEYBOARD_SHORTCUT_GROUP_ORDER: readonly KeyboardShortcutGroup[] = [
  'Workspace', 'Repo actions', 'Navigation', 'Graph', 'Diff', 'Review',
]

function hasRequiredModifier(event: KeyboardEvent, modifier: KeyboardShortcutModifier): boolean {
  return modifier === 'Mod' ? event.metaKey || event.ctrlKey : event.altKey
}

export function matchesKeyboardShortcut(event: KeyboardEvent, shortcut: KeyboardShortcut): boolean {
  return shortcut.modifiers.every(modifier => hasRequiredModifier(event, modifier)) && shortcut.keys.includes(event.key)
}

const KEY_DISPLAY_OVERRIDES: Record<string, string> = {
  ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→',
}

export function keyboardShortcutModifierSymbol(modifier: KeyboardShortcutModifier, isMac: boolean): string {
  if (modifier === 'Mod') return isMac ? '⌘' : 'Ctrl'
  return isMac ? '⌥' : 'Alt'
}

export function keyboardShortcutKeyDisplay(key: string): string {
  return KEY_DISPLAY_OVERRIDES[key] ?? key
}

export function keyboardShortcutChord(shortcut: KeyboardShortcut, isMac: boolean): readonly string[] {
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
