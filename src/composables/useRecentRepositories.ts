import { defineStore } from 'pinia'

import { RECENT_REPOSITORIES_KEY, RECENT_REPOSITORIES_LIMIT } from '@/constants/shell'

export interface RecentRepository {
  path: string
  openedAt: number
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
  try {
    const raw = globalThis.localStorage.getItem(RECENT_REPOSITORIES_KEY)
    if (raw === null) return []
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed) || !parsed.every(isRecentRepository)) return []
    const entries: RecentRepository[] = parsed
    const seen = new Set<string>()
    return entries
      .sort((left, right) => right.openedAt - left.openedAt)
      .filter((entry) => {
        if (seen.has(entry.path)) return false
        seen.add(entry.path)
        return true
      })
      .slice(0, RECENT_REPOSITORIES_LIMIT)
      .map(({ path, openedAt }) => ({ path, openedAt }))
  } catch {
    return []
  }
}

export const useRecentRepositories = defineStore('recentRepositories', {
  state: () => ({
    repositories: readRecentRepositories(),
    storageUnavailable: false,
  }),
  actions: {
    recordRepository(path: string, openedAt = Date.now()): void {
      const entry = { path, openedAt }
      if (!isRecentRepository(entry)) return
      this.repositories = [entry, ...this.repositories.filter((repo) => repo.path !== path)]
        .slice(0, RECENT_REPOSITORIES_LIMIT)
      try {
        globalThis.localStorage.setItem(RECENT_REPOSITORIES_KEY, JSON.stringify(this.repositories))
        this.storageUnavailable = false
      } catch {
        this.storageUnavailable = true
      }
    },
  },
})
