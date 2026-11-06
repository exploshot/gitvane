import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

import { readStoredJson } from '@/utils/storedJson'
import { invalidateProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { canonicalRepositoryPath, repositoryDisplay } from '@/composables/useRepositoryPath'
import { currentRecentRepositoriesKey, currentRecentRepositoriesProfile, RECENT_REPOSITORIES_LIMIT, RECENT_REPOSITORY_PENDING_LIMIT, RECENT_REPOSITORY_PATH_MAX_BYTES } from '@/constants/shell'
import type { RecentRepositoryProfile } from '@/constants/shell'
import { commands } from '@/api/ipcCommands'
import { useMessagesStore } from '@/stores/messages'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { isRecord } from '@/composables/validation'
import { errorMessage, ipcErrorCode, retryTransientRead } from '@/utils/ipcError'
import { isOpaqueRemoteRepositoryUri, parseRemoteRecentRepositoryUri, remoteRecentRepositoryKey,
  remoteRecentRepositoryUri, SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { REPOSITORY_UNAVAILABLE_REASON_COPY } from '@/constants/repositoryRefresh'
import type { RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry } from '@/types/generated/bindings'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'

export type RecentRepository = RecentRepositoryEntry

export interface DisplayRecentRepository extends RecentRepository {
  displayPath: string
  displayName: string
}

type Mutation = { kind: 'record'; entry: RecentRepository } | { kind: 'remove'; path: string }
  | { kind: 'snapshot'; entries: RecentRepository[] }
const MISSING_MUTATION_INDEX = -1

const RECENT_REPOSITORY_AVAILABILITY: Record<RecentRepositoryAvailability, true> = {
  available: true, missing: true, invalidRepository: true, permissionDenied: true, identityChanged: true,
  remoteSessionExpired: true, remoteHostUnreachable: true,
}

function isRecentRemoteRepository(value: unknown): value is RecentRemoteRepository {
  return isRecord(value) && typeof value.host === 'string' && typeof value.remotePath === 'string'
    && typeof value.label === 'string'
    && (value.port === undefined || typeof value.port === 'number' && Number.isInteger(value.port)
      && value.port > SSH_CONFIG_PORT)
}

function remoteDisplayPath(host: string, port: number | undefined, path: string): string {
  return port === undefined || port === SSH_CONFIG_PORT ? `${host}:${path}` : `${host}:${port}:${path}`
}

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
    (!('availability' in value) || typeof value.availability === 'string'
      && Object.hasOwn(RECENT_REPOSITORY_AVAILABILITY, value.availability))
    && (!('remote' in value) || value.remote === undefined || isRecentRemoteRepository(value.remote))
  )
}

function recentRepositoryKey(path: string): string | null {
  if (!isRemoteRepository(path)) return canonicalRepositoryPath(path)
  return remoteRecentRepositoryKey(path) ?? (isOpaqueRemoteRepositoryUri(path) ? path : null)
}

function normalize(entries: RecentRepository[], onInvalid?: (path: string) => void): RecentRepository[] {
  const seen = new Set<string>()
  return [...entries]
    .sort((left, right) => right.openedAt - left.openedAt)
    .filter((entry) => {
      const canonical = recentRepositoryKey(entry.path)
      if (canonical === null) { onInvalid?.(entry.path); return false }
      if (seen.has(canonical)) return false
      seen.add(canonical)
      return true
    })
    .slice(0, RECENT_REPOSITORIES_LIMIT)
    .map(({ path, openedAt, availability, remote }) => ({ path, openedAt,
      ...(availability === undefined ? {} : { availability }), ...(remote === undefined ? {} : { remote }) }))
}

export function readRecentRepositories(onInvalid?: (path: string) => void): RecentRepository[] {
  const key = currentRecentRepositoriesKey()
  if (key === null) return []
  const entries = readStoredJson(key,
    (value): value is RecentRepository[] => Array.isArray(value) && value.every(isRecentRepository))
  return entries === null ? [] : normalize(entries, onInvalid)
}

function applyMutation(entries: RecentRepository[], mutation: Mutation): RecentRepository[] {
  if (mutation.kind === 'snapshot') return mutation.entries
  if (mutation.kind === 'remove') return entries.filter((entry) => entry.path !== mutation.path)
  const key = recentRepositoryKey(mutation.entry.path)
  return [mutation.entry, ...entries.filter((entry) => recentRepositoryKey(entry.path) !== key)]
    .slice(0, RECENT_REPOSITORIES_LIMIT)
}

export const useRecentRepositories = defineStore('recentRepositories', () => {
  const messages = useMessagesStore()
  const repositories = ref<RecentRepository[]>([])
  const storageUnavailable = ref(false)
  const initialLoadPending = ref(true)
  const displayRepositories = computed<DisplayRecentRepository[]>(() => repositories.value.map((entry) => {
    const connections = useRemoteConnectionsStore()
    const live = isRemoteRepository(entry.path) ? connections.recordFor(connections.endpointForRecent(entry.path)) : null
    if (live?.health.status === 'connected') {
      return { ...entry, displayPath: remoteDisplayPath(live.host, live.port, live.path), displayName: live.label }
    }
    if (entry.availability === 'remoteSessionExpired') {
      return { ...entry, displayPath: REPOSITORY_UNAVAILABLE_REASON_COPY.remoteSessionExpired,
        displayName: WORKSPACE_COPY.remoteSessionExpiredName }
    }
    if (entry.remote !== undefined) {
      return { ...entry, displayPath: remoteDisplayPath(entry.remote.host, entry.remote.port, entry.remote.remotePath),
        displayName: entry.remote.label }
    }
    const remote = parseRemoteRecentRepositoryUri(entry.path)
    if (remote !== null) {
      return { ...entry, displayPath: remoteDisplayPath(remote.host, remote.port, remote.path),
        displayName: remote.label }
    }
    const display = repositoryDisplay(entry.path)
    return { ...entry, displayPath: display.displayPath, displayName: display.displayName ?? display.displayPath }
  }))
  let loaded = false
  let persisted: RecentRepository[] = []
  let loading: Promise<void> | null = null
  let flushing: Promise<void> | null = null
  const pending: Mutation[] = []

  function failureKey(profile: RecentRepositoryProfile, kind: string): string {
    return JSON.stringify(['recent-repository', profile, kind])
  }

  function reportFailure(profile: RecentRepositoryProfile, kind: string, reason: unknown): void {
    const code = ipcErrorCode(reason) ?? 'ipc'
    const message = errorMessage(reason, WORKSPACE_COPY.accessUnavailable)
    messages.add({ key: failureKey(profile, kind), severity: 'error',
      source: WORKSPACE_COPY.identityChangedSource,
      text: message,
      failure: { kind, code } })
  }

  function reportInvalidEntry(path: string): void {
    messages.add({ key: `recent-repository-invalid:${path}`,
      identity: { kind: 'message', subject: `recent-repository-invalid:${path}` },
      severity: 'error', source: WORKSPACE_COPY.recent, text: WORKSPACE_COPY.recentEntryInvalid,
      failure: { kind: 'recent-repository', code: 'validation', repository: path } }, { toast: false })
  }

  function queueMutation(mutation: Mutation): void {
    if (mutation.kind === 'snapshot') {
      pending.splice(0, pending.length, mutation)
      return
    }
    const path = mutation.kind === 'remove' ? mutation.path : mutation.entry.path
    const existing = pending.findIndex((candidate) =>
      candidate.kind !== 'snapshot' && (candidate.kind === 'remove' ? candidate.path : candidate.entry.path) === path)
    if (existing !== -1) pending.splice(existing, 1)
    pending.push(mutation)
    if (pending.length <= RECENT_REPOSITORY_PENDING_LIMIT) return
    pending.splice(0, pending.length, { kind: 'snapshot', entries: [...repositories.value] })
  }

  function load(): Promise<void> {
    if (loaded) return Promise.resolve()
    if (loading !== null) return loading
    const profile = currentRecentRepositoriesProfile()
    if (profile === null) {
      storageUnavailable.value = true
      initialLoadPending.value = false
      return Promise.resolve()
    }
    loading = (async () => {
      try {
        const result = await commands.loadRecentRepositories(profile, readRecentRepositories(reportInvalidEntry))
        if (result.status === 'error' || !Array.isArray(result.data) || !result.data.every(isRecentRepository)) {
          storageUnavailable.value = true
          reportFailure(profile, 'load', result.status === 'error' ? result.error
            : { code: 'validation', message: WORKSPACE_COPY.invalidGrantResponse })
          return
        }
        persisted = normalize(result.data, reportInvalidEntry)
        const needsRepair = persisted.length !== result.data.length
        repositories.value = pending.reduce(applyMutation, persisted)
        messages.dismissKey(failureKey(profile, 'load'))
        try {
          const grants = await retryTransientRead(() => commands.listRepositoryGrants(),
            { wait: () => !loaded })
          if (grants.status === 'error' || !isRecord(grants.data) || !Array.isArray(grants.data.grants)) {
            storageUnavailable.value = true
            reportFailure(profile, 'grant-list', grants.status === 'error' ? grants.error
              : { code: 'validation', message: WORKSPACE_COPY.invalidGrantResponse })
            return
          }
          for (const grant of grants.data.grants) {
            if (!isRecord(grant) || typeof grant.identityChanged !== 'boolean'
              || typeof grant.canonicalPath !== 'string') {
              storageUnavailable.value = true
              reportFailure(profile, 'grant-list', { code: 'validation', message: WORKSPACE_COPY.invalidGrantResponse })
              return
            }
          }
          messages.dismissKey(failureKey(profile, 'grant-list'))
        } catch (reason: unknown) {
          storageUnavailable.value = true
          reportFailure(profile, 'grant-list', reason)
          return
        }
        loaded = true
        storageUnavailable.value = false
        if (needsRepair) {
          queueMutation({ kind: 'snapshot', entries: [...repositories.value] })
          void flush()
        }
      } catch (reason: unknown) {
        storageUnavailable.value = true
        reportFailure(profile, 'load', reason)
      } finally {
        loading = null
        initialLoadPending.value = false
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
            reportFailure(profile, 'persist', result.error)
            return
          }
        } catch (reason: unknown) {
          storageUnavailable.value = true
          reportFailure(profile, 'persist', reason)
          return
        }
        persisted = entries
        messages.dismissKey(failureKey(profile, 'persist'))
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
    const record = isRemoteRepository(path) ? useRemoteConnectionsStore().recordFor(path) : null
    if (record !== null && isOpaqueRemoteRepositoryUri(path)
      && repositories.value.some((entry) => entry.path === path)
      && replaceLegacyRemoteRepository(path, path)) return
    const entry = { path: record === null ? canonicalRepositoryPath(path)
      : remoteRecentRepositoryUri({ host: record.host, user: record.user ?? '', port: record.port,
        path: record.path, label: record.label }), openedAt }
    if (!isRecentRepository(entry) || recentRepositoryKey(entry.path) === null) {
      reportInvalidEntry(entry.path)
      return
    }
    const mutation: Mutation = { kind: 'record', entry }
    repositories.value = applyMutation(repositories.value, mutation)
    queueMutation(mutation)
    void flush()
  }

  function replaceLegacyRemoteRepository(legacyPath: string, endpoint: string): boolean {
    const record = useRemoteConnectionsStore().recordFor(endpoint)
    const legacy = repositories.value.find((entry) => entry.path === legacyPath)
    if (record === null || legacy === undefined) return false
    const path = remoteRecentRepositoryUri({ host: record.host, user: record.user ?? '', port: record.port,
      path: record.path, label: record.label })
    const entry = { path, openedAt: legacy.openedAt }
    const key = recentRepositoryKey(path)
    if (!isRecentRepository(entry) || key === null) { reportInvalidEntry(entry.path); return false }
    const entries = repositories.value.filter((candidate) => candidate.path === legacyPath
      || recentRepositoryKey(candidate.path) !== key)
    const index = entries.findIndex((candidate) => candidate.path === legacyPath)
    if (index === MISSING_MUTATION_INDEX) return false
    entries.splice(index, 1, entry)
    repositories.value = entries
    queueMutation({ kind: 'snapshot', entries })
    void flush()
    return true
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
    if (!isRecentRepository(restored) || recentRepositoryKey(restored.path) === null) {
      reportInvalidEntry(restored.path)
      return false
    }
    const mutation: Mutation = { kind: 'record', entry: restored }
    repositories.value = applyMutation(repositories.value, mutation)
    queueMutation(mutation)
    return true
  }

  function rollbackFailedMutation(path: string, kind: 'record' | 'remove'): void {
    const index = pending.reduce((last, mutation, position) => (
      mutation.kind === 'remove' && kind === 'remove' && mutation.path === path
      || mutation.kind === 'record' && kind === 'record' && mutation.entry.path === path
    ) ? position : last, MISSING_MUTATION_INDEX)
    if (index === MISSING_MUTATION_INDEX) return
    pending.splice(index, 1)
    repositories.value = pending.reduce(applyMutation, persisted)
  }

  return { repositories, storageUnavailable, initialLoadPending, displayRepositories, load, flush, recordRepository, replaceLegacyRemoteRepository,
    reportInvalidEntry,
    removeRepository, restoreRepository, rollbackFailedMutation }
})
