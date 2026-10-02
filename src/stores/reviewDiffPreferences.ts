import { defineStore } from 'pinia'

import { readStoredJson, writeStoredJson } from '@/utils/storedJson'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import { REVIEW_DIFF_DEFAULT_MODE, REVIEW_DIFF_PREFERENCES_KEY } from '@/constants/reviewDiff'

export interface ReviewDiffPreferences { mode: DiffMode }

function isDiffMode(value: unknown): value is DiffMode {
  return value === 'unified' || value === 'split'
}

function isReviewDiffPreferences(value: unknown): value is ReviewDiffPreferences {
  return typeof value === 'object' && value !== null && 'mode' in value && isDiffMode(value.mode)
}

function defaultPreferences(): ReviewDiffPreferences {
  return { mode: REVIEW_DIFF_DEFAULT_MODE }
}

export function readReviewDiffPreferences(): ReviewDiffPreferences {
  return readStoredJson(REVIEW_DIFF_PREFERENCES_KEY, isReviewDiffPreferences) ?? defaultPreferences()
}

// see NGG-231: client-local UI preference, mirrors useRecentRepositories —
// no backend DTO exists for review-diff view state.
export const useReviewDiffPreferencesStore = defineStore('reviewDiffPreferences', {
  state: (): ReviewDiffPreferences & { storageUnavailable: boolean } => ({ ...readReviewDiffPreferences(), storageUnavailable: false }),
  actions: {
    persist(): void {
      this.storageUnavailable = !writeStoredJson(REVIEW_DIFF_PREFERENCES_KEY, { mode: this.mode })
    },
    setMode(mode: DiffMode): void {
      this.mode = mode
      this.persist()
    },
  },
})
