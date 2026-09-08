import { computed, onBeforeUnmount, onMounted, watch } from 'vue'

import { useRepositoryWatch } from '@/composables/useRepositoryWatch'

import { isIpcErrorCode } from '@/composables/useWorktrees'
import { isRepositoryChangeToken, REPOSITORY_REFRESH, REFRESH_COPY } from '@/constants/repositoryRefresh'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { useRepositoryStore } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { IpcError } from '@/types/generated/bindings'

interface RepositoryChangeToken {
  repoPath: string
  loadGeneration: number
  token: string
}

type PollReason = 'restart' | 'reconcile' | 'native'

const repositoryChangeTokens = new WeakMap<object, Map<TabId, RepositoryChangeToken>>()

function changeTokens(store: object): Map<TabId, RepositoryChangeToken> {
  const existing = repositoryChangeTokens.get(store)
  if (existing !== undefined) return existing
  const created = new Map<TabId, RepositoryChangeToken>()
  repositoryChangeTokens.set(store, created)
  return created
}

function refreshError(reason: unknown): IpcError {
  if (typeof reason === 'object' && reason !== null && 'code' in reason && 'message' in reason
    && typeof reason.code === 'string' && isIpcErrorCode(reason.code) && typeof reason.message === 'string') {
    return { code: reason.code, message: reason.message }
  }
  return { code: 'ipc', message: reason instanceof Error ? reason.message : REFRESH_COPY.failed }
}

export function useRepositoryAutoRefresh() {
  const store = useRepositoryStore()
  let mounted = false
  let generation = 0
  let running: number | null = null
  let pendingInvalidation = false
  let timer: ReturnType<typeof setTimeout> | undefined
  const tokens = changeTokens(store)
  const nativeWatch = useRepositoryWatch(computed(() => store.repoPath), computed(() => store.loadGeneration), () => {
    pendingInvalidation = true
    if (running !== generation) void poll('native')
  })
  function tabKey(): TabId { return store.activeTabId ?? UNATTACHED_TAB_KEY }
  function forgetClosedTabs(): void {
    const live = new Set<TabId>([...Object.keys(store.tabStates), tabKey()])
    for (const key of [...tokens.keys()]) if (!live.has(key)) tokens.delete(key)
  }
  function clearTimer(): void { if (timer !== undefined) { clearTimeout(timer); timer = undefined } }
  function visible(): boolean { return document.visibilityState !== 'hidden' }
  function schedule(): void {
    clearTimer()
    if (mounted && visible() && store.repoPath !== null && store.loadState === 'ready') {
      const interval = nativeWatch.status.value.kind === 'active'
        ? REPOSITORY_REFRESH.reconciliationMs : REPOSITORY_REFRESH.intervalMs
      timer = setTimeout(() => { void poll('reconcile') }, interval)
    }
  }
  async function poll(trigger: PollReason): Promise<void> {
    const current = generation
    const path = store.repoPath
    if (!mounted || !visible() || path === null || store.loadState !== 'ready' || running === current) return
    const key = tabKey()
    const loadGeneration = store.loadGeneration
    const known = tokens.get(key)
    const accepted = known?.repoPath === path && known.loadGeneration === loadGeneration ? known.token : null
    running = current
    const nativeInvalidation = pendingInvalidation && nativeWatch.status.value.kind === 'active'
    pendingInvalidation = false
    clearTimer()
    try {
      if (nativeInvalidation) {
        const refreshed = await store.refreshRepository()
        if (refreshed && mounted && current === generation && path === store.repoPath) {
          tokens.delete(key)
          void nativeWatch.rebuild()
        }
        return
      }
      const result = await commands.getRepositoryChangeToken(path)
      if (!mounted || !visible() || current !== generation || path !== store.repoPath) return
      if (result.status === 'error') throw result.error
      if (!isRepositoryChangeToken(result.data)) {
        throw { code: 'validation', message: REFRESH_COPY.invalid }
      }
      if (trigger === 'reconcile' || result.data !== accepted || store.refreshState === 'error') {
        const refreshed = await store.refreshRepository()
        if (refreshed && mounted && current === generation && path === store.repoPath) {
          tokens.set(key, { repoPath: path, loadGeneration, token: result.data })
          if (accepted !== null && result.data !== accepted && nativeWatch.status.value.kind === 'active') void nativeWatch.rebuild()
        }
      }
    } catch (reason: unknown) {
      if (mounted && current === generation && path === store.repoPath) {
        store.refreshError = refreshError(reason)
        store.refreshState = 'error'
      }
    } finally {
      if (running === current) running = null
      if (current === generation) {
        if (pendingInvalidation && mounted && visible()) void poll('native')
        else schedule()
      }
    }
  }
  function seedAcceptedToken(): void {
    const path = store.repoPath
    if (path === null || store.loadState !== 'ready' || !isRepositoryChangeToken(store.loadChangeToken)) return
    const key = tabKey()
    const loadGeneration = store.loadGeneration
    const known = tokens.get(key)
    if (known?.repoPath === path && known.loadGeneration === loadGeneration) return
    tokens.set(key, { repoPath: path, loadGeneration, token: store.loadChangeToken })
  }
  function restart(): void {
    generation += 1
    pendingInvalidation = false
    forgetClosedTabs()
    seedAcceptedToken()
    clearTimer()
    void poll('restart')
  }
  function wake(): void {
    if (visible()) void poll('reconcile')
    else clearTimer()
  }
  watch(() => [store.activeTabId, store.repoPath, store.loadGeneration, store.loadState], restart)
  watch(() => nativeWatch.status.value.kind, schedule)
  onMounted(() => {
    mounted = true
    window.addEventListener('focus', wake)
    document.addEventListener('visibilitychange', wake)
    restart()
  })
  onBeforeUnmount(() => {
    mounted = false
    store.cancelRepositoryRefresh()
    generation += 1
    clearTimer()
    window.removeEventListener('focus', wake)
    document.removeEventListener('visibilitychange', wake)
  })
  return { refresh: (): Promise<void> => poll('reconcile'), watcherStatus: nativeWatch.status }
}
