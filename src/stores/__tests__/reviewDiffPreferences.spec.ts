import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { readReviewDiffPreferences, useReviewDiffPreferencesStore } from '@/stores/reviewDiffPreferences'
import { REVIEW_DIFF_DEFAULT_MODE, REVIEW_DIFF_PREFERENCES_KEY } from '@/constants/reviewDiff'

let storage: Map<string, string>

beforeEach(() => {
  setActivePinia(createPinia())
  storage = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: vi.fn((key: string) => storage.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => { storage.set(key, value) }),
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('useReviewDiffPreferencesStore', () => {
  it('defaults to unified mode when nothing is persisted', () => {
    expect(readReviewDiffPreferences()).toEqual({ mode: REVIEW_DIFF_DEFAULT_MODE })
    const store = useReviewDiffPreferencesStore()
    expect(store.mode).toBe(REVIEW_DIFF_DEFAULT_MODE)
  })

  it('persists a mode change and round-trips it through localStorage', () => {
    const store = useReviewDiffPreferencesStore()
    store.setMode('split')
    expect(store.mode).toBe('split')
    expect(localStorage.setItem).toHaveBeenCalledWith(REVIEW_DIFF_PREFERENCES_KEY, JSON.stringify({ mode: 'split' }))
    expect(readReviewDiffPreferences()).toEqual({ mode: 'split' })
  })

  it('falls back to the default for a malformed persisted payload', () => {
    storage.set(REVIEW_DIFF_PREFERENCES_KEY, '{not json')
    expect(readReviewDiffPreferences()).toEqual({ mode: REVIEW_DIFF_DEFAULT_MODE })
  })

  it('falls back to the default when the persisted mode is not a known value', () => {
    storage.set(REVIEW_DIFF_PREFERENCES_KEY, JSON.stringify({ mode: 'sideways' }))
    expect(readReviewDiffPreferences()).toEqual({ mode: REVIEW_DIFF_DEFAULT_MODE })
  })

  it('flags storage as unavailable when a write fails, keeping the in-memory value', () => {
    vi.stubGlobal('localStorage', {
      getItem: vi.fn(() => null),
      setItem: vi.fn(() => { throw new Error('Quota exceeded') }),
    })
    const store = useReviewDiffPreferencesStore()
    store.setMode('split')
    expect(store.mode).toBe('split')
    expect(store.storageUnavailable).toBe(true)
  })
})
