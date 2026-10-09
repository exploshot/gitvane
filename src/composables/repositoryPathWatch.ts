import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { isRemoteRepository, isRemoteRepositoryEvent, REMOTE_EVENT_NAME } from '@/composables/remoteRepositoryEvents'
import { commands } from '@/types/generated/bindings'

type WatchChange = 'changed' | 'unavailable'
type Listener = (change: WatchChange) => void
interface Entry {
  path: string
  owner: string
  listeners: Set<Listener>
  subscription: number | null
  sequence: number
  active: boolean
  unavailable: boolean
  stopInvalidations: (() => void) | null
  stopIndexProgress: (() => void) | null
  stopRemote: (() => void) | null
}

const entries = new Map<string, Entry>()
const MAX_WATCH_NUMBER = 0xffff_ffff
const WATCH_GENERATION = 0
const OWNER_PREFIX = 'ownership-'
const INVALIDATION_EVENT = 'repository-invalidated'
const INDEX_PROGRESS_EVENT = 'history-index-progress'
let nextOwner = 0

function unsigned(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= MAX_WATCH_NUMBER
}

function emit(entry: Entry, change: WatchChange): void {
  entry.unavailable = change === 'unavailable'
  for (const listener of entry.listeners) listener(change)
}

async function releaseSubscription(entry: Entry, subscription: number): Promise<void> {
  try { await commands.unwatchRepository(subscription, entry.owner) } catch { return }
}

async function start(entry: Entry): Promise<void> {
  try {
    if (isRemoteRepository(entry.path)) {
      const stopRemote = await listen<unknown>(REMOTE_EVENT_NAME, event => {
        if (!entry.active || !isRemoteRepositoryEvent(event.payload) || event.payload.endpoint !== entry.path) return
        emit(entry, event.payload.event.type === 'disconnected' || event.payload.event.type === 'reconnecting'
          ? 'unavailable' : 'changed')
      })
      if (!entry.active) { stopRemote(); return }
      entry.stopRemote = stopRemote
      return
    }
    const stopInvalidations = await listen<unknown>(INVALIDATION_EVENT, event => {
      const value = event.payload
      if (!entry.active || entry.subscription === null || typeof value !== 'object' || value === null
        || !('subscription' in value) || value.subscription !== entry.subscription
        || !('repoPath' in value) || value.repoPath !== entry.path
        || !('generation' in value) || value.generation !== WATCH_GENERATION
        || !('sequence' in value) || !unsigned(value.sequence) || value.sequence <= entry.sequence
        || !('error' in value) || (value.error !== null && typeof value.error !== 'string')) return
      entry.sequence = value.sequence
      emit(entry, value.error !== null || 'unavailableReason' in value
        && value.unavailableReason !== null && value.unavailableReason !== undefined ? 'unavailable' : 'changed')
    })
    if (!entry.active) { stopInvalidations(); return }
    entry.stopInvalidations = stopInvalidations
    const stopIndexProgress = await listen<unknown>(INDEX_PROGRESS_EVENT, event => {
      const value = event.payload
      if (entry.active && typeof value === 'object' && value !== null
        && 'repoPath' in value && value.repoPath === entry.path
        && 'isComplete' in value && value.isComplete === true) emit(entry, 'changed')
    })
    if (!entry.active) { stopIndexProgress(); return }
    entry.stopIndexProgress = stopIndexProgress
    const result = await commands.watchRepository(entry.path, WATCH_GENERATION, entry.owner)
    if (result.status === 'error') {
      if (entry.active) emit(entry, 'unavailable')
      return
    }
    const value: unknown = result.data
    if (typeof value !== 'object' || value === null || !('subscription' in value) || !unsigned(value.subscription)
      || !('repoPath' in value) || value.repoPath !== entry.path
      || !('generation' in value) || value.generation !== WATCH_GENERATION) {
      if (entry.active) emit(entry, 'unavailable')
      return
    }
    if (!entry.active) { await releaseSubscription(entry, value.subscription); return }
    entry.subscription = value.subscription
  } catch {
    if (entry.active) emit(entry, 'unavailable')
  }
}

export function watchRepositoryPath(path: string, listener: Listener): () => void {
  if (!isTauri()) return () => {}
  let entry = entries.get(path)
  if (entry === undefined) {
    nextOwner += 1
    entry = {
      path, owner: `${OWNER_PREFIX}${nextOwner}`, listeners: new Set(), subscription: null,
      sequence: 0, active: true, unavailable: false,
      stopInvalidations: null, stopIndexProgress: null, stopRemote: null,
    }
    entries.set(path, entry)
    void start(entry)
  }
  entry.listeners.add(listener)
  if (entry.unavailable) listener('unavailable')
  return () => {
    if (entry === undefined) return
    entry.listeners.delete(listener)
    if (entry.listeners.size > 0) return
    entry.active = false
    entries.delete(path)
    entry.stopInvalidations?.()
    entry.stopIndexProgress?.()
    entry.stopRemote?.()
    if (entry.subscription !== null) void releaseSubscription(entry, entry.subscription)
  }
}
