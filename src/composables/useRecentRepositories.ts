import { defineStore } from 'pinia'

import { readStoredJson, writeStoredJson } from '@/utils/storedJson'
import { canonicalRepositoryPath, repositoryDisplay } from '@/composables/useRepositoryPath'
import { currentRecentRepositoriesKey, RECENT_REPOSITORIES_LIMIT } from '@/constants/shell'

export interface RecentRepository {
  path: string
  openedAt: number
}

export interface DisplayRecentRepository extends RecentRepository {
  displayPath: string
  displayName: string
}

function isRecentRepository(value: unknown): value is RecentRepository {
  return (
    typeof value === 'object' &&
    value !== null &&
    'path' in value &&
    typeof value.path === 'string' &&
    value.path.trim().length > 0 &&
    'openedAt' in value &&
    typeof value.openedAt === 'number' &&
    Number.isSafeInteger(value.openedAt) &&
    value.openedAt >= 0 &&
    Number.isFinite(new Date(value.openedAt).getTime())
  )
}

export function readRecentRepositories(): RecentRepository[] {
  const key = currentRecentRepositoriesKey()
  if (key === null) return []
  const entries = readStoredJson(key,
    (value): value is RecentRepository[] => Array.isArray(value) && value.every(isRecentRepository))
  if (entries === null) return []
  const seen = new Set<string>()
  return entries
    .sort((left, right) => right.openedAt - left.openedAt)
    .filter((entry) => {
      const canonical = canonicalRepositoryPath(entry.path)
      if (seen.has(canonical)) return false
      seen.add(canonical)
      return true
    })
    .slice(0, RECENT_REPOSITORIES_LIMIT)
    .map(({ path, openedAt }) => ({ path, openedAt }))
}

export const useRecentRepositories = defineStore('recentRepositories', {
  state: () => ({
    repositories: readRecentRepositories(),
    storageUnavailable: false,
  }),
  getters: {
    displayRepositories(state): DisplayRecentRepository[] {
      return state.repositories.map((entry) => {
        const display = repositoryDisplay(entry.path)
        return { ...entry, displayPath: display.displayPath, displayName: display.displayName ?? display.displayPath }
      })
    },
  },
  actions: {
    recordRepository(path: string, openedAt = Date.now()): void {
      const entry = { path: canonicalRepositoryPath(path), openedAt }
      if (!isRecentRepository(entry)) return
      const next = [entry, ...this.repositories.filter((repo) => canonicalRepositoryPath(repo.path) !== entry.path)]
        .slice(0, RECENT_REPOSITORIES_LIMIT)
      const key = currentRecentRepositoriesKey()
      if (key === null || !writeStoredJson(key, next)) {
        this.storageUnavailable = true
        return
      }
      this.repositories = next
      this.storageUnavailable = false
    },
    removeRepository(path: string): RecentRepository | null {
      const removed = this.repositories.find((entry) => entry.path === path) ?? null
      if (removed === null) return null
      const next = this.repositories.filter((entry) => entry.path !== path)
      const key = currentRecentRepositoriesKey()
      if (key === null || !writeStoredJson(key, next)) {
        this.storageUnavailable = true
        return null
      }
      this.repositories = next
      this.storageUnavailable = false
      return removed
    },
    restoreRepository(entry: RecentRepository, restoredAt = Date.now()): boolean {
      const restored = { path: canonicalRepositoryPath(entry.path),
        openedAt: Math.max(restoredAt, ...this.repositories.map((candidate) => candidate.openedAt)) }
      if (!isRecentRepository(restored)) return false
      const next = [restored, ...this.repositories.filter((candidate) => canonicalRepositoryPath(candidate.path) !== restored.path)]
        .slice(0, RECENT_REPOSITORIES_LIMIT)
      const key = currentRecentRepositoriesKey()
      if (key === null || !writeStoredJson(key, next)
        || !readRecentRepositories().some((candidate) => candidate.path === restored.path)) {
        this.storageUnavailable = true
        return false
      }
      this.repositories = next
      this.storageUnavailable = false
      return true
    },
  },
})
