import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { watch } from 'vue'
import type { Ref } from 'vue'

import { commands } from '@/types/generated/bindings'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryWatchStatus } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'

const EVENT_NAME = 'repository-invalidated'
const FALLBACK = `Native change notifications unavailable; checking for changes every ${REPOSITORY_REFRESH.intervalMs / 1000} seconds.`
interface Subscription { subscription: number; repoPath: string; generation: number; watchedDirectories: number }
interface Invalidation { subscription: number; repoPath: string; generation: number; sequence: number; error: string | null }

function unsigned(value: unknown): value is number { return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 0xffff_ffff }
function subscription(value: unknown): value is Subscription {
  return typeof value === 'object' && value !== null && 'subscription' in value && unsigned(value.subscription)
    && 'repoPath' in value && typeof value.repoPath === 'string' && 'generation' in value && unsigned(value.generation)
    && 'watchedDirectories' in value && unsigned(value.watchedDirectories)
}
function invalidation(value: unknown): value is Invalidation {
  return typeof value === 'object' && value !== null && 'subscription' in value && unsigned(value.subscription)
    && 'repoPath' in value && typeof value.repoPath === 'string' && 'generation' in value && unsigned(value.generation)
    && 'sequence' in value && unsigned(value.sequence) && 'error' in value && (value.error === null || typeof value.error === 'string')
}

// NGG-240: instantiated per tab from useRepositoryAutoRefresh's controller
// map, never inside a component setup() — setup runs synchronously on
// invocation instead of deferring to onMounted, and callers must invoke the
// returned stop() explicitly since there is no owning component to fire
// onBeforeUnmount.
export function useRepositoryWatch(tabId: TabId, repoPath: Ref<string | null>, revision: Ref<number>, onInvalidation: () => void) {
  const store = useRepositoryStore()
  let active = true
  let epoch = 0
  let current: Subscription | null = null
  let lastSequence = 0
  let stopListening: (() => void) | undefined

  function setStatus(status: RepositoryWatchStatus): void {
    store.setTabWatchStatus(tabId, status)
  }

  function unavailable(reason: unknown): void {
    const detail = typeof reason === 'object' && reason !== null && 'message' in reason && typeof reason.message === 'string'
      ? reason.message : reason instanceof Error ? reason.message : String(reason)
    setStatus({ kind: 'polling', message: `${FALLBACK} ${detail}` })
  }

  async function remove(value: Subscription | null): Promise<void> {
    if (value === null) return
    try {
      const result = await commands.unwatchRepository(value.subscription, tabId)
      if (result.status === 'error') unavailable(result.error)
    } catch (reason: unknown) { unavailable(reason) }
  }

  async function restart(): Promise<void> {
    const requestEpoch = ++epoch
    const previous = current
    current = null
    lastSequence = 0
    await remove(previous)
    if (!active || requestEpoch !== epoch || repoPath.value === null || stopListening === undefined) return
    const path = repoPath.value
    const generation = revision.value
    setStatus({ kind: 'starting', message: 'Starting native change notifications…' })
    try {
      const result = await commands.watchRepository(path, generation, tabId)
      if (result.status === 'error') {
        if (active && requestEpoch === epoch) unavailable(result.error)
        return
      }
      if (!subscription(result.data)) throw new Error('Invalid native watcher subscription.')
      if (!active || requestEpoch !== epoch || path !== repoPath.value || generation !== revision.value) {
        await remove(result.data)
        return
      }
      if (result.data.repoPath !== path || result.data.generation !== generation) {
        await remove(result.data)
        throw new Error('Native watcher subscription does not match the repository.')
      }
      current = result.data
      setStatus({ kind: 'active', message: 'Native change notifications active; periodic reconciliation enabled.' })
    } catch (reason: unknown) { if (active && requestEpoch === epoch) unavailable(reason) }
  }

  function start(): void {
    if (!isTauri()) {
      setStatus({ kind: 'polling', message: FALLBACK })
      return
    }
    void listen<unknown>(EVENT_NAME, event => {
      if (!invalidation(event.payload)) { unavailable(new Error('Invalid native watcher event.')); return }
      const value = event.payload
      if (!active || current === null || value.subscription !== current.subscription
        || value.repoPath !== repoPath.value || value.generation !== revision.value || value.sequence <= lastSequence) return
      lastSequence = value.sequence
      if (value.error !== null) unavailable(new Error(value.error))
      onInvalidation()
    }).then(unlisten => {
      if (!active) { unlisten(); return }
      stopListening = unlisten
      void restart()
    }).catch((reason: unknown) => { if (active) unavailable(reason) })
  }

  const stopWatchingInputs = watch([repoPath, revision], () => { void restart() })

  function stop(): void {
    active = false
    epoch += 1
    stopWatchingInputs()
    stopListening?.()
    stopListening = undefined
    const previous = current
    current = null
    void remove(previous)
    setStatus({ kind: 'idle', message: '' })
  }

  start()

  return { rebuild: restart, stop }
}
