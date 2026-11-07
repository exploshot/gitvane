import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { isRemoteRepository, isRemoteRepositoryEvent, remoteInvalidationAllowed, REMOTE_EVENT_NAME } from '@/composables/remoteRepositoryEvents'
import type { RemoteAvailabilityStatus } from '@/composables/remoteRepositoryEvents'
import { REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import type { OwnershipWatchReason } from '@/constants/reviewAnalysis'
import { commands } from '@/types/generated/bindings'

type WatchChange = { kind: 'changed' } | { kind: 'unavailable' } | { kind: 'sessionUnavailable' }
  | { kind: 'listening' } | { kind: 'degraded'; reason: OwnershipWatchReason }
type Listener = (change: WatchChange) => void
interface Entry {
  path: string
  owner: string
  listeners: Set<Listener>
  subscription: number | null
  sequence: number
  generation: number
  active: boolean
  lastChange: WatchChange | null
  stopInvalidations: (() => void) | null
  stopIndexProgress: (() => void) | null
  stopRemote: (() => void) | null
  remoteStatus: RemoteAvailabilityStatus
  retryTimer: ReturnType<typeof setTimeout> | null
  retryDelay: number
  retryingUnavailable: boolean
}

const entries = new Map<string, Entry>()
const MAX_WATCH_NUMBER = 0xffff_ffff
const WATCH_GENERATION = 0
const WATCH_SEQUENCE_START = 0
const OWNER_PREFIX = 'ownership-'
const INVALIDATION_EVENT = 'repository-invalidated'
const INDEX_PROGRESS_EVENT = 'history-index-progress'
const WATCH_BUDGET_ERRORS = [
  'repository exceeds the native watcher directory budget; token polling remains available',
  'repository exceeds the native watcher scan budget; token polling remains available',
]
let nextOwner = 0

export function isWatchBudgetError(message: string): boolean {
  return WATCH_BUDGET_ERRORS.some(reason => message.endsWith(reason))
}

function unsigned(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_WATCH_NUMBER
}

function emit(entry: Entry, change: WatchChange): void {
  entry.lastChange = change
  for (const listener of entry.listeners) listener(change)
}

function reportUnavailable(entry: Entry): void {
  if (entry.retryingUnavailable) return
  entry.retryingUnavailable = true
  emit(entry, { kind: 'unavailable' })
}

async function releaseSubscription(entry: Entry, subscription: number): Promise<void> {
  try { await commands.unwatchRepository(subscription, entry.owner) } catch { return }
}

function stopListening(entry: Entry): void {
  entry.generation += 1
  entry.stopInvalidations?.()
  entry.stopIndexProgress?.()
  entry.stopRemote?.()
  entry.stopInvalidations = null
  entry.stopIndexProgress = null
  entry.stopRemote = null
  if (entry.subscription !== null) {
    void releaseSubscription(entry, entry.subscription)
    entry.subscription = null
  }
}

function retry(entry: Entry): void {
  if (!entry.active || entry.retryTimer !== null) return
  entry.retryTimer = setTimeout(() => {
    entry.retryTimer = null
    stopListening(entry)
    void start(entry)
  }, entry.retryDelay)
  entry.retryDelay = Math.min(entry.retryDelay * REPOSITORY_REFRESH.watchRetryMultiplier,
    REPOSITORY_REFRESH.watchRetryMaxMs)
}

async function start(entry: Entry): Promise<void> {
  const generation = ++entry.generation
  try {
    if (isRemoteRepository(entry.path)) {
      const stopRemote = await listen<unknown>(REMOTE_EVENT_NAME, event => {
        if (!entry.active || entry.generation !== generation
          || !isRemoteRepositoryEvent(event.payload) || event.payload.endpoint !== entry.path) return
        if (event.payload.event.type === 'disconnected' || event.payload.event.type === 'reconnecting') {
          entry.remoteStatus = event.payload.event.type
          emit(entry, { kind: 'sessionUnavailable' })
        } else if (event.payload.event.type === 'reconnected') {
          entry.remoteStatus = 'connected'
          emit(entry, { kind: 'changed' })
        } else if (event.payload.event.type === 'invalidated' && remoteInvalidationAllowed(entry.remoteStatus)) {
          entry.remoteStatus = 'invalidated'
          emit(entry, { kind: 'changed' })
        }
      })
      if (!entry.active || entry.generation !== generation) { stopRemote(); return }
      entry.stopRemote = stopRemote
      entry.retryDelay = REPOSITORY_REFRESH.watchRetryInitialMs
      if (entry.retryingUnavailable) emit(entry, { kind: 'listening' })
      entry.retryingUnavailable = false
      return
    }
    const stopInvalidations = await listen<unknown>(INVALIDATION_EVENT, event => {
      const value = event.payload
      if (!entry.active || entry.generation !== generation || entry.subscription === null
        || typeof value !== 'object' || value === null
        || !('subscription' in value) || value.subscription !== entry.subscription
        || !('repoPath' in value) || value.repoPath !== entry.path
        || !('generation' in value) || value.generation !== WATCH_GENERATION
        || !('sequence' in value) || !unsigned(value.sequence) || value.sequence <= entry.sequence
        || !('error' in value) || (value.error !== null && typeof value.error !== 'string')) return
      entry.sequence = value.sequence
      if ('unavailableReason' in value && value.unavailableReason !== null && value.unavailableReason !== undefined) {
        reportUnavailable(entry)
        stopListening(entry)
        retry(entry)
      } else if (value.error !== null) {
        emit(entry, { kind: 'degraded', reason: 'unavailable' })
      } else emit(entry, { kind: 'changed' })
    })
    if (!entry.active || entry.generation !== generation) { stopInvalidations(); return }
    entry.stopInvalidations = stopInvalidations
    const stopIndexProgress = await listen<unknown>(INDEX_PROGRESS_EVENT, event => {
      const value = event.payload
      if (entry.active && entry.generation === generation
        && typeof value === 'object' && value !== null
        && 'repoPath' in value && value.repoPath === entry.path
        && 'isComplete' in value && value.isComplete === true
        && 'activityComplete' in value && value.activityComplete === true) {
        const previous = entry.lastChange
        emit(entry, previous?.kind === 'degraded' ? previous : { kind: 'changed' })
      }
    })
    if (!entry.active || entry.generation !== generation) { stopIndexProgress(); return }
    entry.stopIndexProgress = stopIndexProgress
    const result = await commands.watchRepository(entry.path, WATCH_GENERATION, entry.owner)
    if (!entry.active || entry.generation !== generation) {
      if (result.status === 'ok' && typeof result.data === 'object' && result.data !== null
        && 'subscription' in result.data && unsigned(result.data.subscription)) {
        await releaseSubscription(entry, result.data.subscription)
      }
      return
    }
    if (result.status === 'error') {
      const failure = result.error
      if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(failure.code)) reportUnavailable(entry)
      else emit(entry, { kind: 'degraded', reason: failure.code === 'validation' && isWatchBudgetError(failure.message)
        ? 'budget' : 'unavailable' })
      retry(entry)
      return
    }
    const value: unknown = result.data
    if (typeof value !== 'object' || value === null || !('subscription' in value) || !unsigned(value.subscription)
      || !('repoPath' in value) || value.repoPath !== entry.path
      || !('generation' in value) || value.generation !== WATCH_GENERATION) {
      emit(entry, { kind: 'degraded', reason: 'unavailable' })
      retry(entry)
      return
    }
    entry.subscription = value.subscription
    entry.sequence = WATCH_SEQUENCE_START
    entry.retryDelay = REPOSITORY_REFRESH.watchRetryInitialMs
    if (entry.retryingUnavailable) emit(entry, { kind: 'listening' })
    entry.retryingUnavailable = false
  } catch {
    if (entry.active && entry.generation === generation) {
      if (isRemoteRepository(entry.path)) reportUnavailable(entry)
      else emit(entry, { kind: 'degraded', reason: 'unavailable' })
      retry(entry)
    }
  }
}

export function watchRepositoryPath(path: string, listener: Listener): () => void {
  if (!isTauri()) return () => {}
  let entry = entries.get(path)
  if (entry === undefined) {
    nextOwner += 1
    entry = {
      path, owner: `${OWNER_PREFIX}${nextOwner}`, listeners: new Set(), subscription: null,
      sequence: WATCH_SEQUENCE_START, generation: WATCH_GENERATION, active: true, lastChange: null,
      stopInvalidations: null, stopIndexProgress: null, stopRemote: null, remoteStatus: 'connected',
      retryTimer: null, retryDelay: REPOSITORY_REFRESH.watchRetryInitialMs, retryingUnavailable: false,
    }
    entries.set(path, entry)
    void start(entry)
  }
  entry.listeners.add(listener)
  if (entry.lastChange !== null) listener(entry.lastChange)
  return () => {
    if (entry === undefined) return
    entry.listeners.delete(listener)
    if (entry.listeners.size > 0) return
    entry.active = false
    entries.delete(path)
    if (entry.retryTimer !== null) clearTimeout(entry.retryTimer)
    stopListening(entry)
  }
}
