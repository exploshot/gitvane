import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { commands } from '@/types/generated/bindings'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'

export const repositoryWatchStatus = shallowRef<{ kind: 'idle' | 'starting' | 'active' | 'polling'; message: string }>({ kind: 'idle', message: '' })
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
function unavailable(reason: unknown): void {
  const detail = typeof reason === 'object' && reason !== null && 'message' in reason && typeof reason.message === 'string'
    ? reason.message : reason instanceof Error ? reason.message : String(reason)
  repositoryWatchStatus.value = { kind: 'polling', message: `${FALLBACK} ${detail}` }
}

export function useRepositoryWatch(repoPath: Ref<string | null>, revision: Ref<number>, onInvalidation: () => void) {
  let mounted = false
  let epoch = 0
  let current: Subscription | null = null
  let lastSequence = 0
  let stopListening: (() => void) | undefined

  async function remove(value: Subscription | null): Promise<void> {
    if (value === null) return
    try {
      const result = await commands.unwatchRepository(value.subscription)
      if (result.status === 'error') unavailable(result.error)
    } catch (reason: unknown) { unavailable(reason) }
  }

  async function restart(): Promise<void> {
    const requestEpoch = ++epoch
    const previous = current
    current = null
    lastSequence = 0
    await remove(previous)
    if (!mounted || requestEpoch !== epoch || repoPath.value === null || stopListening === undefined) return
    const path = repoPath.value
    const generation = revision.value
    repositoryWatchStatus.value = { kind: 'starting', message: 'Starting native change notifications…' }
    try {
      const result = await commands.watchRepository(path, generation)
      if (result.status === 'error') {
        if (mounted && requestEpoch === epoch) unavailable(result.error)
        return
      }
      if (!subscription(result.data)) throw new Error('Invalid native watcher subscription.')
      if (!mounted || requestEpoch !== epoch || path !== repoPath.value || generation !== revision.value) {
        await remove(result.data)
        return
      }
      if (result.data.repoPath !== path || result.data.generation !== generation) {
        await remove(result.data)
        throw new Error('Native watcher subscription does not match the repository.')
      }
      current = result.data
      repositoryWatchStatus.value = { kind: 'active', message: 'Native change notifications active; periodic reconciliation enabled.' }
    } catch (reason: unknown) { if (mounted && requestEpoch === epoch) unavailable(reason) }
  }

  onMounted(() => {
    mounted = true
    if (!isTauri()) {
      repositoryWatchStatus.value = { kind: 'polling', message: FALLBACK }
      return
    }
    void listen<unknown>(EVENT_NAME, event => {
      if (!invalidation(event.payload)) { unavailable(new Error('Invalid native watcher event.')); return }
      const value = event.payload
      if (!mounted || current === null || value.subscription !== current.subscription
        || value.repoPath !== repoPath.value || value.generation !== revision.value || value.sequence <= lastSequence) return
      lastSequence = value.sequence
      if (value.error !== null) unavailable(new Error(value.error))
      onInvalidation()
    }).then(unlisten => {
      if (!mounted) { unlisten(); return }
      stopListening = unlisten
      void restart()
    }).catch((reason: unknown) => { if (mounted) unavailable(reason) })
  })
  watch([repoPath, revision], () => { void restart() })
  onBeforeUnmount(() => {
    mounted = false
    epoch += 1
    stopListening?.()
    stopListening = undefined
    const previous = current
    current = null
    void remove(previous)
    repositoryWatchStatus.value = { kind: 'idle', message: '' }
  })
  return { rebuild: restart, status: repositoryWatchStatus }
}
