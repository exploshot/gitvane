import { onBeforeUnmount, onMounted } from 'vue'

import {
  REVIEW_MODE_CONSTELLATION_SHORTCUT,
  REVIEW_MODE_FILES_SHORTCUT,
  REVIEW_NEXT_FILE_SHORTCUT,
  REVIEW_NEXT_STEP_SHORTCUT,
  REVIEW_PREVIOUS_FILE_SHORTCUT,
  REVIEW_PREVIOUS_STEP_SHORTCUT,
  matchesKeyboardShortcut,
} from '@/constants/keyboardShortcuts'
import type { KeyboardShortcut } from '@/constants/keyboardShortcuts'
import type { ReviewMode } from '@/constants/reviewAnalysis'

export interface ReviewKeyboardHandlers {
  setMode: (mode: ReviewMode) => void
  nextStep: () => void
  previousStep: () => void
  nextFile: () => void
  previousFile: () => void
  enabled?: () => boolean
}

const EDITABLE_TAGS: readonly string[] = ['INPUT', 'TEXTAREA', 'SELECT']

export function isReviewKeyboardTargetEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return EDITABLE_TAGS.includes(target.tagName) || target.isContentEditable
}

function matches(event: KeyboardEvent, shortcut: KeyboardShortcut): boolean {
  if (!matchesKeyboardShortcut(event, shortcut)) return false
  if (shortcut.modifiers.length > 0) return true
  return !event.metaKey && !event.ctrlKey && !event.altKey
}

export function handleReviewKeyboardEvent(event: KeyboardEvent, handlers: ReviewKeyboardHandlers): boolean {
  if (handlers.enabled !== undefined && !handlers.enabled()) return false
  if (event.defaultPrevented || isReviewKeyboardTargetEditable(event.target)) return false
  if (matches(event, REVIEW_MODE_FILES_SHORTCUT)) { handlers.setMode('files'); return true }
  if (matches(event, REVIEW_MODE_CONSTELLATION_SHORTCUT)) { handlers.setMode('constellation'); return true }
  if (matches(event, REVIEW_NEXT_FILE_SHORTCUT)) { handlers.nextFile(); return true }
  if (matches(event, REVIEW_PREVIOUS_FILE_SHORTCUT)) { handlers.previousFile(); return true }
  if (matches(event, REVIEW_NEXT_STEP_SHORTCUT)) { handlers.nextStep(); return true }
  if (matches(event, REVIEW_PREVIOUS_STEP_SHORTCUT)) { handlers.previousStep(); return true }
  return false
}

export function useReviewKeyboard(handlers: ReviewKeyboardHandlers): void {
  function onKeydown(event: KeyboardEvent): void {
    if (handleReviewKeyboardEvent(event, handlers)) event.preventDefault()
  }
  onMounted(() => window.addEventListener('keydown', onKeydown))
  onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
}
