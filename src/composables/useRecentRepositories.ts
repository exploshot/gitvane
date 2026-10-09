import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

import { readStoredJson } from '@/utils/storedJson'
import { invalidateProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { canonicalRepositoryPath, repositoryDisplay } from '@/composables/useRepositoryPath'
import { currentRecentRepositoriesKey, currentRecentRepositoriesProfile, RECENT_REPOSITORIES_LIMIT, RECENT_REPOSITORY_PENDING_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES } from '@/constants/shell'
import { commands } from '@/types/generated/bindings'

export interface RecentRepository {
  path: string
  openedAt: number
  availability?: 'available' | 'missing' | 'invalidRepository' | 'permissionDenied'
}

export interface DisplayRecentRepository extends RecentRepository {
  displayPath: string
  displayName: string
}

type Mutation = { kind: 'record'; entry: RecentRepository } | { kind: 'remove'; path: string }
const MISSING_MUTATION_INDEX = -1

function isRecentRepository(value: unknown): value is RecentRepository {
  return (
    typeof value === 'object' &&
    value !== null &&
    'path' in value &&
    typeof value.path === 'string' &&
    value.path.trim().length > 0 &&
    new TextEncoder().encode(value.path).length <= RECENT_REPOSITORY_PATH_MAX_BYTES &&
    'openedAt' in value &&
    typeof value.openedAt === 'number' &&
    Number.isSafeInteger(value.openedAt) &&
    value.openedAt >= 0 &&
    Number.isFinite(new Date(value.openedAt).getTime()) &&
    (!('availability' in value) || value.availability === 'available' || value.availability === 'missing'
      || value.availability === 'invalidRepository' || value.availability === 'permissionDenied')
  )
}

function normalize(entries: RecentRepository[]): RecentRepository[] {
  const seen = new Set<string>()
  return [...entries]
    .sort((left, right) => right.openedAt - left.openedAt)
    .filter((entry) => {
      const canonical = canonicalRepositoryPath(entry.path)
      if (seen.has(canonical)) return false
      seen.add(canonical)
      return true
    })
    .slice(0, RECENT_REPOSITORIES_LIMIT)
    .map(({ path, openedAt, availability }) => availability === undefined
      ? { path, openedAt } : { path, openedAt, availability })
}

export function readRecentRepositories(): RecentRepository[] {
  const key = currentRecentRepositoriesKey()
  if (key === null) return []
  const entries = readStoredJson(key,
    (value): value is RecentRepository[] => Array.isArray(value) && value.every(isRecentRepository))
  return entries === null ? [] : normalize(entries)
}

function applyMutation(entries: RecentRepository[], mutation: Mutation): RecentRepository[] {
  if (mutation.kind === 'remove') return entries.filter((entry) => entry.path !== mutation.path)
  return [mutation.entry, ...entries.filter((entry) => canonicalRepositoryPath(entry.path) !== mutation.entry.path)]
    .slice(0, RECENT_REPOSITORIES_LIMIT)
}

export const useRecentRepositories = defineStore('recentRepositories', () => {
  const repositories = ref<RecentRepository[]>([])
  const storageUnavailable = ref(false)
  const displayRepositories = computed<DisplayRecentRepository[]>(() => repositories.value.map((entry) => {
    const display = repositoryDisplay(entry.path)
    return { ...entry, displayPath: display.displayPath, displayName: display.displayName ?? display.displayPath }
  }))
  let loaded = false
  let persisted: RecentRepository[] = []
  let loading: Promise<void> | null = null
  let flushing: Promise<void> | null = null
  const pending: Mutation[] = []

  function queueMutation(mutation: Mutation): void {
    const path = mutation.kind === 'remove' ? mutation.path : mutation.entry.path
    const existing = pending.findIndex((candidate) =>
      (candidate.kind === 'remove' ? candidate.path : candidate.entry.path) === path)
    if (existing !== -1) pending.splice(existing, 1)
    pending.push(mutation)
    if (pending.length <= RECENT_REPOSITORY_PENDING_LIMIT) return
    pending.length = 0
    const currentPaths = new Set(repositories.value.map((entry) => entry.path))
    for (const entry of persisted) {
      if (!currentPaths.has(entry.path)) pending.push({ kind: 'remove', path: entry.path })
    }
    for (const entry of repositories.value) pending.push({ kind: 'record', entry })
  }

  function load(): Promise<void> {
    if (loaded) return Promise.resolve()
    if (loading !== null) return loading
    const profile = currentRecentRepositoriesProfile()
    if (profile === null) {
      storageUnavailable.value = true
      return Promise.resolve()
    }
    loading = (async () => {
      try {
        const result = await commands.loadRecentRepositories(profile, readRecentRepositories())
        if (result.status === 'error' || !Array.isArray(result.data) || !result.data.every(isRecentRepository)) {
          storageUnavailable.value = true
          return
        }
        persisted = normalize(result.data)
        repositories.value = pending.reduce(applyMutation, persisted)
        loaded = true
        storageUnavailable.value = false
      } catch {
        storageUnavailable.value = true
      } finally {
        loading = null
      }
    })()
    return loading
  }

  function flush(): Promise<void> {
    if (flushing !== null) return flushing
    flushing = (async () => {
      await load()
      if (!loaded) return
      while (pending.length > 0) {
        const profile = currentRecentRepositoriesProfile()
        if (profile === null) {
          storageUnavailable.value = true
          return
        }
        const flushingMutations = [...pending]
        const entries = [...repositories.value]
        try {
          const result = await commands.replaceRecentRepositories(profile, entries)
          if (result.status === 'error') {
            storageUnavailable.value = true
            return
          }
        } catch {
          storageUnavailable.value = true
          return
        }
        persisted = entries
        const flushed = new Set(flushingMutations)
        const remaining = pending.filter((mutation) => !flushed.has(mutation))
        pending.splice(0, pending.length, ...remaining)
        repositories.value = pending.reduce(applyMutation, persisted)
        storageUnavailable.value = false
      }
    })().finally(() => { flushing = null })
    return flushing
  }

  function recordRepository(path: string, openedAt = Date.now()): void {
    const entry = { path: canonicalRepositoryPath(path), openedAt }
    if (!isRecentRepository(entry)) return
    const mutation: Mutation = { kind: 'record', entry }
    repositories.value = applyMutation(repositories.value, mutation)
    queueMutation(mutation)
    void flush()
  }

  function removeRepository(path: string): RecentRepository | null {
    const removed = repositories.value.find((entry) => entry.path === path) ?? null
    if (removed === null) return null
    invalidateProviderMapping(path)
    const mutation: Mutation = { kind: 'remove', path }
    repositories.value = applyMutation(repositories.value, mutation)
    queueMutation(mutation)
    return removed
  }

  function restoreRepository(entry: RecentRepository, restoredAt = Date.now()): boolean {
    const restored = { path: canonicalRepositoryPath(entry.path),
      openedAt: Math.max(restoredAt, ...repositories.value.map((candidate) => candidate.openedAt)) }
    if (!isRecentRepository(restored)) return false
    const mutation: Mutation = { kind: 'record', entry: restored }
    repositories.value = applyMutation(repositories.value, mutation)
    queueMutation(mutation)
    return true
  }

  function rollbackFailedMutation(path: string, kind: Mutation['kind']): void {
    const index = pending.reduce((last, mutation, position) => mutation.kind === kind
      && (mutation.kind === 'remove' ? mutation.path : mutation.entry.path) === path ? position : last, MISSING_MUTATION_INDEX)
    if (index === MISSING_MUTATION_INDEX) return
    pending.splice(index, 1)
    repositories.value = pending.reduce(applyMutation, persisted)
  }

  return { repositories, storageUnavailable, displayRepositories, pendingMutationCount: computed(() => pending.length), load, flush, recordRepository, removeRepository, restoreRepository, rollbackFailedMutation }
})
