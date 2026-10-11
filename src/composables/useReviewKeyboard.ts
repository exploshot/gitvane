import { onBeforeUnmount, onMounted } from 'vue'

import { REVIEW_SHORTCUTS } from '@/constants/reviewShortcuts'
import { REVIEW_MODE_FILES_SHORTCUT, REVIEW_MODE_COMMENTS_SHORTCUT, REVIEW_MODE_CONSTELLATION_SHORTCUT, REVIEW_NEXT_STEP_SHORTCUT, REVIEW_PREVIOUS_STEP_SHORTCUT, REVIEW_NEXT_FILE_SHORTCUT, REVIEW_PREVIOUS_FILE_SHORTCUT, REVIEW_SHORTCUT_SHEET_SHORTCUT, activeKeyboardBinding, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut } from '@/constants/keyboardShortcuts'
import type { ReviewShortcutId } from '@/constants/reviewShortcuts'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import type { ReviewDensity } from '@/types/generated/bindings'

export interface ReviewKeyboardHandlers {
  setMode: (mode: ReviewMode) => void
  showComments: () => void
  nextStep: () => void
  previousStep: () => void
  nextFile: () => void
  previousFile: () => void
  nextStack: () => void
  previousStack: () => void
  toggleExpandNode: () => void
  commentOnLine: () => void
  zoomIn: () => void
  zoomOut: () => void
  zoomToFit: () => void
  toggleDetailPane: () => void
  maximizeDetailPane: () => void
  openShortcutSheet: () => void
  closePaneOrComposer: () => void
  constellationActive?: () => boolean
  setDensity?: (density: ReviewDensity) => void
  markRead?: () => void
  enabled?: () => boolean
  composerOpen?: (target: EventTarget | null) => boolean
}

const REVIEW_SHORTCUT_ACTIONS: Record<ReviewShortcutId, (handlers: ReviewKeyboardHandlers) => void> = {
  modeFiles: (handlers) => handlers.setMode('files'),
  modeComments: (handlers) => handlers.showComments(),
  modeConstellation: (handlers) => handlers.setMode('constellation'),
  nextNode: (handlers) => handlers.nextStep(),
  previousNode: (handlers) => handlers.previousStep(),
  nextSibling: (handlers) => handlers.nextFile(),
  previousSibling: (handlers) => handlers.previousFile(),
  nextFile: (handlers) => handlers.nextFile(),
  previousFile: (handlers) => handlers.previousFile(),
  nextStack: (handlers) => handlers.nextStack(),
  previousStack: (handlers) => handlers.previousStack(),
  toggleExpandNode: (handlers) => handlers.toggleExpandNode(),
  closePaneOrComposer: (handlers) => handlers.closePaneOrComposer(),
  commentOnLine: (handlers) => handlers.commentOnLine(),
  zoomIn: (handlers) => handlers.zoomIn(),
  zoomOut: (handlers) => handlers.zoomOut(),
  zoomToFit: (handlers) => handlers.zoomToFit(),
  toggleDetailPane: (handlers) => handlers.toggleDetailPane(),
  maximizeDetailPane: (handlers) => handlers.maximizeDetailPane(),
  openShortcutSheet: (handlers) => handlers.openShortcutSheet(),
  nextHunk: (handlers) => handlers.nextStep(),
  previousHunk: (handlers) => handlers.previousStep(),
}

const REVIEW_CONSTELLATION_DENSITY_SHORTCUTS: Partial<Record<ReviewShortcutId, ReviewDensity>> = {
  modeFiles: '0.1x',
  modeComments: '1x',
  modeConstellation: '10x',
}

export const REVIEW_COMPOSER_ESCAPE_ID: ReviewShortcutId = 'closePaneOrComposer'

const REVIEW_BINDING_SHORTCUTS: Partial<Record<ReviewShortcutId, KeyboardShortcut>> = {
  modeFiles: REVIEW_MODE_FILES_SHORTCUT, modeComments: REVIEW_MODE_COMMENTS_SHORTCUT,
  modeConstellation: REVIEW_MODE_CONSTELLATION_SHORTCUT, nextNode: REVIEW_NEXT_STEP_SHORTCUT,
  previousNode: REVIEW_PREVIOUS_STEP_SHORTCUT, nextFile: REVIEW_NEXT_FILE_SHORTCUT,
  previousFile: REVIEW_PREVIOUS_FILE_SHORTCUT, openShortcutSheet: REVIEW_SHORTCUT_SHEET_SHORTCUT,
}

const INTERACTIVE_CONTROL_SELECTOR = [
  'button', 'input', 'textarea', 'select', 'a[href]', 'summary',
  '[role="button"]', '[role="link"]', '[role="checkbox"]', '[role="radio"]',
  '[role="switch"]', '[role="tab"]', '[role="menuitem"]', '[role="combobox"]',
  '[role="slider"]', '[role="spinbutton"]', '[role="textbox"]',
  '[contenteditable]:not([contenteditable="false"])',
].join(', ')
const EDITABLE_TAGS: readonly string[] = ['INPUT', 'TEXTAREA', 'SELECT']

export function isReviewKeyboardTargetEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return EDITABLE_TAGS.includes(target.tagName) || target.isContentEditable
}

export function isReviewKeyboardTargetInteractive(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return isReviewKeyboardTargetEditable(target) || target.closest(INTERACTIVE_CONTROL_SELECTOR) !== null
}

export function reviewShortcutIdForEvent(event: KeyboardEvent): ReviewShortcutId | null {
  for (const [id, shortcut] of Object.entries(REVIEW_BINDING_SHORTCUTS)) {
    if (shortcut !== undefined && activeKeyboardBinding(shortcut.id) !== undefined
      && matchesKeyboardShortcut(event, shortcut)) return id as ReviewShortcutId
  }
  if (event.metaKey || event.ctrlKey || event.altKey) return null
  const shortcut = REVIEW_SHORTCUTS.find((candidate) => {
    const binding = REVIEW_BINDING_SHORTCUTS[candidate.id]
    return (binding === undefined || activeKeyboardBinding(binding.id) === undefined) && candidate.keys.includes(event.key)
  })
  return shortcut === undefined ? null : shortcut.id
}

export function handleReviewKeyboardEvent(event: KeyboardEvent, handlers: ReviewKeyboardHandlers): boolean {
  if (handlers.enabled !== undefined && !handlers.enabled()) return false
  if (event.defaultPrevented || isReviewKeyboardTargetInteractive(event.target)) return false
  const id = reviewShortcutIdForEvent(event)
  if (id === null) return false
  const composerOpen = handlers.composerOpen !== undefined && handlers.composerOpen(event.target)
  if (composerOpen && id !== REVIEW_COMPOSER_ESCAPE_ID) return false
  if (handlers.constellationActive?.()) {
    const density = REVIEW_CONSTELLATION_DENSITY_SHORTCUTS[id]
    if (density !== undefined && handlers.setDensity !== undefined) {
      handlers.setDensity(density)
      return true
    }
    if (id === 'maximizeDetailPane' && handlers.markRead !== undefined) {
      handlers.markRead()
      return true
    }
  }
  REVIEW_SHORTCUT_ACTIONS[id](handlers)
  return true
}

export function useReviewKeyboard(handlers: ReviewKeyboardHandlers): void {
  function onKeydown(event: KeyboardEvent): void {
    if (handleReviewKeyboardEvent(event, handlers)) event.preventDefault()
  }
  onMounted(() => window.addEventListener('keydown', onKeydown))
  onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
}
