import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { readRecentRepositories, useRecentRepositories } from '@/composables/useRecentRepositories'
import { currentRecentRepositoriesKey, RECENT_REPOSITORIES_LIMIT, recentRepositoriesKey } from '@/constants/shell'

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
  vi.unstubAllEnvs()
})

describe('useRecentRepositories', () => {
  it('keeps development recents separate from the release profile', () => {
    expect(recentRepositoriesKey(false, true, true)).toBe('gitvane.recentRepositories.e2e.v1')
    expect(recentRepositoriesKey(false, false, true)).toBe('gitvane.recentRepositories.v1')
    expect(recentRepositoriesKey(true, false, true)).toBe('gitvane.recentRepositories.dev.v1')
    expect(recentRepositoriesKey(false, undefined, true)).toBeNull()
    expect(recentRepositoriesKey(true, undefined, true)).toBeNull()
    expect(currentRecentRepositoriesKey()).toBe(recentRepositoriesKey(import.meta.env.DEV, false, false))
  })

  it('resolves the storage key after the initialization marker is set', () => {
    window.__GITVANE_E2E_PROFILE__ = true
    try {
      const recent = useRecentRepositories()
      recent.recordRepository('/qa/fixture', 1)
      expect(storage.get('gitvane.recentRepositories.e2e.v1')).toBe(JSON.stringify([{ path: '/qa/fixture', openedAt: 1 }]))
      expect(storage.has('gitvane.recentRepositories.v1')).toBe(false)
      expect(storage.has('gitvane.recentRepositories.dev.v1')).toBe(false)
    } finally {
      delete window.__GITVANE_E2E_PROFILE__
    }
  })

  it('keeps development fixture paths out of release recents', () => {
    vi.stubEnv('DEV', true)
    window.__GITVANE_E2E_PROFILE__ = false
    try {
      const recent = useRecentRepositories()
      recent.recordRepository('/private/var/folders/fixture/mixed', 1)
      expect(storage.get('gitvane.recentRepositories.dev.v1')).toBe(JSON.stringify([
        { path: '/private/var/folders/fixture/mixed', openedAt: 1 },
      ]))
      expect(storage.has('gitvane.recentRepositories.v1')).toBe(false)
    } finally {
      delete window.__GITVANE_E2E_PROFILE__
    }
  })

  it('returns an empty history for an absent entry', () => {
    expect(readRecentRepositories()).toEqual([])
    expect(localStorage.getItem).toHaveBeenCalledWith(currentRecentRepositoriesKey())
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

  it('removes a recent repository and restores it as the most recent entry', () => {
    const recent = useRecentRepositories()
    recent.recordRepository('/alpha', 1)
    recent.recordRepository('/beta', 2)
    expect(recent.repositories.length).toBeGreaterThan(0)

    const removed = recent.removeRepository('/alpha')
    expect(removed).toEqual({ path: '/alpha', openedAt: 1 })
    expect(recent.repositories).toEqual([{ path: '/beta', openedAt: 2 }])
    expect(readRecentRepositories()).toEqual(recent.repositories)

    if (removed === null) throw new Error('The seeded repository must be removable')
    expect(recent.restoreRepository(removed, 3)).toBe(true)
    expect(recent.repositories).toEqual([{ path: '/alpha', openedAt: 3 }, { path: '/beta', openedAt: 2 }])
    expect(readRecentRepositories()).toEqual(recent.repositories)
  })

  it('restores the oldest removed entry after a new repository fills the bounded list', () => {
    const recent = useRecentRepositories()
    const paths = Array.from({ length: RECENT_REPOSITORIES_LIMIT }, (_, index) => `/repo-${index}`)
    paths.forEach((path, index) => recent.recordRepository(path, index))
    expect(recent.repositories).toHaveLength(RECENT_REPOSITORIES_LIMIT)
    const oldest = recent.removeRepository(paths[0]!)
    if (oldest === null) throw new Error('The oldest repository must be removable')
    recent.recordRepository('/new', RECENT_REPOSITORIES_LIMIT)
    expect(recent.repositories).toHaveLength(RECENT_REPOSITORIES_LIMIT)

    expect(recent.restoreRepository(oldest, RECENT_REPOSITORIES_LIMIT + 1)).toBe(true)
    expect(recent.repositories).toHaveLength(RECENT_REPOSITORIES_LIMIT)
    expect(recent.repositories[0]).toEqual({ path: paths[0], openedAt: RECENT_REPOSITORIES_LIMIT + 1 })
    expect(readRecentRepositories()).toEqual(recent.repositories)
  })

  it('does not report a restored repository when storage discards the write', () => {
    const recent = useRecentRepositories()
    recent.recordRepository('/alpha', 1)
    const removed = recent.removeRepository('/alpha')
    if (removed === null) throw new Error('The repository must be removable')
    vi.mocked(localStorage.setItem).mockImplementation(() => undefined)

    expect(recent.restoreRepository(removed, 2)).toBe(false)
    expect(recent.repositories).toHaveLength(0)
    expect(readRecentRepositories()).toHaveLength(0)
    expect(recent.storageUnavailable).toBe(true)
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
    storage.set(currentRecentRepositoriesKey()!, '{broken')
    expect(localStorage.getItem(currentRecentRepositoriesKey()!)).not.toBeNull()
    expect(readRecentRepositories()).toEqual([])
  })

  it('rejects the entire payload when an entry has an invalid shape', () => {
    storage.set(currentRecentRepositoriesKey()!, JSON.stringify([{ path: '/valid', openedAt: 1 }, { path: 42, openedAt: 'yesterday' }]))
    expect(storage.size).toBeGreaterThan(0)
    expect(readRecentRepositories()).toEqual([])
  })

  it('returns an empty history when localStorage access is denied', () => {
    vi.stubGlobal('localStorage', { getItem: vi.fn(() => { throw new Error('Storage denied') }) })
    expect(readRecentRepositories()).toEqual([])
    expect(localStorage.getItem).toHaveBeenCalledTimes(1)
  })

  it('keeps memory unchanged and exposes a write failure', () => {
    vi.stubGlobal('localStorage', {
      getItem: vi.fn(() => null),
      setItem: vi.fn(() => { throw new Error('Quota exceeded') }),
    })
    const recent = useRecentRepositories()
    recent.recordRepository('/repo', 1)
    expect(recent.repositories).toHaveLength(0)
    expect(recent.storageUnavailable).toBe(true)
    expect(localStorage.setItem).toHaveBeenCalledTimes(1)
  })

  it('normalizes unsorted and duplicate persisted entries', () => {
    storage.set(currentRecentRepositoriesKey()!, JSON.stringify([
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
    storage.set(currentRecentRepositoriesKey()!, JSON.stringify([{ path, openedAt: 1 }]))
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
