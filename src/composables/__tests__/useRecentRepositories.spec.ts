import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { readRecentRepositories, useRecentRepositories } from '@/composables/useRecentRepositories'
import { RECENT_REPOSITORIES_KEY, RECENT_REPOSITORIES_LIMIT, recentRepositoriesKey } from '@/constants/shell'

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

describe('useRecentRepositories', () => {
  it('keeps development recents separate from the release profile', () => {
    expect(recentRepositoriesKey(false, true)).toBe('gitvane.recentRepositories.e2e.v1')
    expect(recentRepositoriesKey(false, false)).toBe('gitvane.recentRepositories.v1')
    expect(recentRepositoriesKey(true, false)).toBe('gitvane.recentRepositories.dev.v1')
    expect(RECENT_REPOSITORIES_KEY).toBe(recentRepositoriesKey(import.meta.env.DEV, false))
  })

  it('returns an empty history for an absent entry', () => {
    expect(readRecentRepositories()).toEqual([])
    expect(localStorage.getItem).toHaveBeenCalledWith(RECENT_REPOSITORIES_KEY)
  })

  it('deduplicates a recorded path and moves it to the front', () => {
    const recent = useRecentRepositories()
    recent.recordRepository('/alpha', 1)
    recent.recordRepository('/beta', 2)
    const population = recent.repositories.length
    expect(population).toBeGreaterThan(0)
    recent.recordRepository('/alpha', 3)
    expect(recent.repositories).toHaveLength(population)
    expect(recent.repositories).toEqual([{ path: '/alpha', openedAt: 3 }, { path: '/beta', openedAt: 2 }])
    expect(readRecentRepositories()).toEqual(recent.repositories)
  })

  it('removes a recent repository and restores it without changing its timestamp', () => {
    const recent = useRecentRepositories()
    recent.recordRepository('/alpha', 1)
    recent.recordRepository('/beta', 2)
    expect(recent.repositories.length).toBeGreaterThan(0)

    const removed = recent.removeRepository('/alpha')
    expect(removed).toEqual({ path: '/alpha', openedAt: 1 })
    expect(recent.repositories).toEqual([{ path: '/beta', openedAt: 2 }])
    expect(readRecentRepositories()).toEqual(recent.repositories)

    if (removed === null) throw new Error('The seeded repository must be removable')
    recent.restoreRepository(removed)
    expect(recent.repositories).toEqual([{ path: '/beta', openedAt: 2 }, removed])
    expect(readRecentRepositories()).toEqual(recent.repositories)
  })

  it('caps persisted history at nine most recently opened paths', () => {
    const recent = useRecentRepositories()
    const paths = Array.from({ length: RECENT_REPOSITORIES_LIMIT + 3 }, (_, index) => `/repo-${index}`)
    paths.forEach((path, index) => recent.recordRepository(path, index))
    expect(localStorage.setItem).toHaveBeenCalledTimes(paths.length)
    expect(recent.repositories.length).toBeLessThan(paths.length)
    expect(recent.repositories).toHaveLength(9)
    expect(recent.repositories.map((entry) => entry.path)).toEqual([...paths].reverse().slice(0, RECENT_REPOSITORIES_LIMIT))
    expect(readRecentRepositories()).toHaveLength(9)
  })

  it('returns an empty history for malformed JSON without throwing', () => {
    storage.set(RECENT_REPOSITORIES_KEY, '{broken')
    expect(localStorage.getItem(RECENT_REPOSITORIES_KEY)).not.toBeNull()
    expect(readRecentRepositories()).toEqual([])
  })

  it('rejects the entire payload when an entry has an invalid shape', () => {
    storage.set(RECENT_REPOSITORIES_KEY, JSON.stringify([{ path: '/valid', openedAt: 1 }, { path: 42, openedAt: 'yesterday' }]))
    expect(storage.size).toBeGreaterThan(0)
    expect(readRecentRepositories()).toEqual([])
  })

  it('returns an empty history when localStorage access is denied', () => {
    vi.stubGlobal('localStorage', { getItem: vi.fn(() => { throw new Error('Storage denied') }) })
    expect(readRecentRepositories()).toEqual([])
    expect(localStorage.getItem).toHaveBeenCalledTimes(1)
  })

  it('keeps in-memory history and exposes a write failure', () => {
    vi.stubGlobal('localStorage', {
      getItem: vi.fn(() => null),
      setItem: vi.fn(() => { throw new Error('Quota exceeded') }),
    })
    const recent = useRecentRepositories()
    recent.recordRepository('/repo', 1)
    expect(recent.repositories).toHaveLength(1)
    expect(recent.storageUnavailable).toBe(true)
    expect(localStorage.setItem).toHaveBeenCalledTimes(1)
  })

  it('normalizes unsorted and duplicate persisted entries', () => {
    storage.set(RECENT_REPOSITORIES_KEY, JSON.stringify([
      { path: '/alpha', openedAt: 1 },
      { path: '/beta', openedAt: 3 },
      { path: '/alpha', openedAt: 2 },
    ]))
    const recent = readRecentRepositories()
    expect(recent).toHaveLength(2)
    expect(recent).toEqual([{ path: '/beta', openedAt: 3 }, { path: '/alpha', openedAt: 2 }])
  })

  it('provides escaped display text for persisted paths without changing their identity', () => {
    const path = '/qa/\u202eevil'
    storage.set(RECENT_REPOSITORIES_KEY, JSON.stringify([{ path, openedAt: 1 }]))
    const recent = useRecentRepositories()

    expect(recent.repositories).toEqual([{ path, openedAt: 1 }])
    expect(recent.displayRepositories).toEqual([{
      path,
      openedAt: 1,
      displayPath: '/qa/\\u202Eevil',
      displayName: '\\u202Eevil',
    }])
  })
})
