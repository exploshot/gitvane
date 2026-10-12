import type { DiffMode } from '@/constants/repositoryWorkbench'

export const DEFAULT_DIFF_LAYOUT: DiffMode = 'unified'
export const LEGACY_REVIEW_DIFF_PREFERENCES_KEY = 'gitvane.reviewDiffPreferences.v1'
export const DIFF_LAYOUT_OPTIONS: readonly { value: DiffMode; label: string }[] = [
  { value: 'unified', label: 'Unified' },
  { value: 'split', label: 'Split' },
]
export const DIFF_LAYOUT_COPY = {
  label: 'Diff layout',
  hint: 'Choose how changed lines appear in every diff.',
} as const
