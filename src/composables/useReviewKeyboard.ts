import { onBeforeUnmount, onMounted } from 'vue'

import { REVIEW_SHORTCUTS } from '@/constants/reviewShortcuts'
import type { ReviewShortcutId } from '@/constants/reviewShortcuts'
import type { ReviewMode } from '@/constants/reviewAnalysis'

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
  enabled?: () => boolean
  composerOpen?: () => boolean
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

export const REVIEW_COMPOSER_ESCAPE_ID: ReviewShortcutId = 'closePaneOrComposer'

const EDITABLE_TAGS: readonly string[] = ['INPUT', 'TEXTAREA', 'SELECT']

export function isReviewKeyboardTargetEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return EDITABLE_TAGS.includes(target.tagName) || target.isContentEditable
}

export function reviewShortcutIdForEvent(event: KeyboardEvent): ReviewShortcutId | null {
  if (event.metaKey || event.ctrlKey || event.altKey) return null
  const shortcut = REVIEW_SHORTCUTS.find((candidate) => candidate.keys.includes(event.key))
  return shortcut === undefined ? null : shortcut.id
}

export function handleReviewKeyboardEvent(event: KeyboardEvent, handlers: ReviewKeyboardHandlers): boolean {
  if (handlers.enabled !== undefined && !handlers.enabled()) return false
  if (event.defaultPrevented || isReviewKeyboardTargetEditable(event.target)) return false
  const id = reviewShortcutIdForEvent(event)
  if (id === null) return false
  const composerOpen = handlers.composerOpen !== undefined && handlers.composerOpen()
  if (composerOpen && id !== REVIEW_COMPOSER_ESCAPE_ID) return false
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
