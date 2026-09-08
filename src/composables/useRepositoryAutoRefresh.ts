import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import type { WatchStopHandle } from 'vue'

import { useRepositoryWatch } from '@/composables/useRepositoryWatch'

import { isIpcErrorCode } from '@/composables/useWorktrees'
import { isRepositoryChangeToken, REPOSITORY_REFRESH, REFRESH_COPY } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryWatchStatusKind } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { IpcError } from '@/types/generated/bindings'

interface RepositoryChangeToken {
  repoPath: string
  loadGeneration: number
  token: string
}

type PollReason = 'restart' | 'reconcile' | 'native'
type RepositoryStore = ReturnType<typeof useRepositoryStore>

function refreshError(reason: unknown): IpcError {
  if (typeof reason === 'object' && reason !== null && 'code' in reason && 'message' in reason
    && typeof reason.code === 'string' && isIpcErrorCode(reason.code) && typeof reason.message === 'string') {
    return { code: reason.code, message: reason.message }
  }
  return { code: 'ipc', message: reason instanceof Error ? reason.message : REFRESH_COPY.failed }
}

interface TabController {
  wake: () => void
  poll: (trigger: PollReason) => Promise<void>
  destroy: () => void
}

// NGG-240: one controller per open tab, independent of which tab is active —
// switching the active tab starts and stops nothing, and a background tab's
// watch survives it becoming inactive.
function createTabController(store: RepositoryStore, tabId: TabId): TabController {
  let alive = true
  let generation = 0
  let running: number | null = null
  let pendingInvalidation = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let accepted: RepositoryChangeToken | null = null

  const repoPath = computed(() => store.resolveTab(tabId)?.state.repoPath ?? null)
  const loadGeneration = computed(() => store.resolveTab(tabId)?.handles.loadGeneration ?? 0)
  const loadState = computed(() => store.resolveTab(tabId)?.state.loadState ?? 'idle')
  const watchKind = computed<RepositoryWatchStatusKind>(() => store.resolveTab(tabId)?.state.watchStatus.kind ?? 'idle')

  const nativeWatch = useRepositoryWatch(tabId, repoPath, loadGeneration, () => {
    pendingInvalidation = true
    if (running !== generation) void poll('native')
  })

  function clearTimer(): void { if (timer !== undefined) { clearTimeout(timer); timer = undefined } }
  function visible(): boolean { return document.visibilityState !== 'hidden' }
  function schedule(): void {
    clearTimer()
    if (alive && visible() && repoPath.value !== null && loadState.value === 'ready') {
      const interval = watchKind.value === 'active' ? REPOSITORY_REFRESH.reconciliationMs : REPOSITORY_REFRESH.intervalMs
      timer = setTimeout(() => { void poll('reconcile') }, interval)
    }
  }
  async function poll(trigger: PollReason): Promise<void> {
    const current = generation
    const path = repoPath.value
    if (!alive || !visible() || path === null || loadState.value !== 'ready' || running === current) return
    const generationAtStart = loadGeneration.value
    const acceptedToken = accepted?.repoPath === path && accepted.loadGeneration === generationAtStart ? accepted.token : null
    running = current
    const nativeInvalidation = pendingInvalidation && watchKind.value === 'active'
    pendingInvalidation = false
    clearTimer()
    try {
      if (nativeInvalidation) {
        const refreshed = await store.refreshRepository(tabId)
        if (refreshed && alive && current === generation && path === repoPath.value) {
          accepted = null
          void nativeWatch.rebuild()
        }
        return
      }
      const result = await commands.getRepositoryChangeToken(path)
      if (!alive || !visible() || current !== generation || path !== repoPath.value) return
      if (result.status === 'error') throw result.error
      if (!isRepositoryChangeToken(result.data)) {
        throw { code: 'validation', message: REFRESH_COPY.invalid }
      }
      const tab = store.resolveTab(tabId)
      if (trigger === 'reconcile' || result.data !== acceptedToken || tab?.state.refreshState === 'error') {
        const refreshed = await store.refreshRepository(tabId)
        if (refreshed && alive && current === generation && path === repoPath.value) {
          accepted = { repoPath: path, loadGeneration: generationAtStart, token: result.data }
          if (acceptedToken !== null && result.data !== acceptedToken && watchKind.value === 'active') void nativeWatch.rebuild()
        }
      }
    } catch (reason: unknown) {
      if (alive && current === generation && path === repoPath.value) {
        const tab = store.resolveTab(tabId)
        if (tab !== null) {
          tab.state.refreshError = refreshError(reason)
          tab.state.refreshState = 'error'
        }
      }
    } finally {
      if (running === current) running = null
      if (current === generation) {
        if (pendingInvalidation && alive && visible()) void poll('native')
        else schedule()
      }
    }
  }
  function seedAcceptedToken(): void {
    const tab = store.resolveTab(tabId)
    const path = repoPath.value
    if (tab === null || path === null || tab.state.loadState !== 'ready' || !isRepositoryChangeToken(tab.state.loadChangeToken)) return
    const generationNow = loadGeneration.value
    if (accepted?.repoPath === path && accepted.loadGeneration === generationNow) return
    accepted = { repoPath: path, loadGeneration: generationNow, token: tab.state.loadChangeToken }
  }
  function restart(): void {
    generation += 1
    pendingInvalidation = false
    seedAcceptedToken()
    clearTimer()
    void poll('restart')
  }
  function wake(): void {
    if (visible()) void poll('reconcile')
    else clearTimer()
  }

  const stopWatchers: WatchStopHandle[] = [
    watch([repoPath, loadGeneration, loadState], restart),
    watch(watchKind, schedule),
  ]

  restart()

  function destroy(): void {
    alive = false
    store.cancelRepositoryRefresh(tabId)
    generation += 1
    clearTimer()
    for (const stopWatcher of stopWatchers) stopWatcher()
    nativeWatch.stop()
  }

  return { wake, poll, destroy }
}

export function useRepositoryAutoRefresh() {
  const store = useRepositoryStore()
  const controllers = new Map<TabId, TabController>()

  function liveTabIds(): TabId[] {
    const ids = new Set<TabId>(Object.keys(store.tabStates))
    if (store.activeTabId !== null) ids.add(store.activeTabId)
    return [...ids]
  }
  function syncControllers(): void {
    const live = new Set(liveTabIds())
    for (const [tabId, controller] of controllers) {
      if (!live.has(tabId)) {
        controller.destroy()
        controllers.delete(tabId)
      }
    }
    for (const tabId of live) {
      if (!controllers.has(tabId)) controllers.set(tabId, createTabController(store, tabId))
    }
  }
  function wakeAll(): void {
    for (const controller of controllers.values()) controller.wake()
  }
  function onFocus(): void { wakeAll() }
  function onVisibility(): void { wakeAll() }

  const stopTabWatcher = watch(() => [store.activeTabId, ...Object.keys(store.tabStates)].join(','), syncControllers, { immediate: true })

  onMounted(() => {
    window.addEventListener('focus', onFocus)
    document.addEventListener('visibilitychange', onVisibility)
  })
  onBeforeUnmount(() => {
    window.removeEventListener('focus', onFocus)
    document.removeEventListener('visibilitychange', onVisibility)
    stopTabWatcher()
    for (const controller of controllers.values()) controller.destroy()
    controllers.clear()
  })

  return {
    refresh: (): Promise<void> => {
      const controller = store.activeTabId !== null ? controllers.get(store.activeTabId) : undefined
      return controller !== undefined ? controller.poll('reconcile') : Promise.resolve()
    },
  }
}
