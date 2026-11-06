import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import type { WatchStopHandle } from 'vue'

import { graphPinFor } from '@/composables/graphPin'
import { graphSeedFilterFor } from '@/composables/graphSeedFilter'
import { isRemoteRepository, isRemoteRepositoryEvent, REMOTE_EVENT_NAME, REMOTE_REFRESH_COPY } from '@/composables/remoteRepositoryEvents'

import { useRepositoryWatch } from '@/composables/useRepositoryWatch'

import { isRepositoryChangeToken, REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import type { AutomaticRefreshTrigger, RepositoryLoadState, RepositoryWatchStatusKind } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'
import type { IpcError, RemoteRepositoryEvent } from '@/types/generated/bindings'

interface RepositoryChangeToken {
  repoPath: string
  loadGeneration: number
  token: string
  graphContext: string
}

type RepositoryStore = ReturnType<typeof useRepositoryStore>
type RemoteConnectionsStore = ReturnType<typeof useRemoteConnectionsStore>

function graphContext(path: string): string {
  return JSON.stringify([graphPinFor(path), graphSeedFilterFor(path)])
}

interface TabController {
  wake: () => void
  poll: (trigger: AutomaticRefreshTrigger) => Promise<void>
  destroy: () => void
  remoteEvent: (event: RemoteRepositoryEvent) => void
  notificationsUnavailable: () => void
}

// see NGG-240
function createTabController(
  store: RepositoryStore, tabId: TabId, listenerFailed: () => boolean, remoteConnections: RemoteConnectionsStore,
): TabController {
  let alive = true
  let generation = 0
  let running: number | null = null
  let pendingInvalidation = false
  let unblockedWhileRunning = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let accepted: RepositoryChangeToken | null = null
  let remoteOrder: { endpoint: string; epoch: bigint; sequence: bigint } | null = null
  let boundPath: string | null = null
  let closedEndpoint: string | null = null
  let closedSession: { sessionId: string; incarnation: string } | null = null
  let stackReloadCoveredPending = false
  let pendingFocus = false

  const repoPath = computed(() => store.resolveTab(tabId)?.state.repoPath ?? null)
  const loadGeneration = computed(() => store.resolveTab(tabId)?.handles.loadGeneration ?? 0)
  const loadState = computed(() => store.resolveTab(tabId)?.state.loadState ?? 'idle')
  const watchKind = computed<RepositoryWatchStatusKind>(() => store.resolveTab(tabId)?.state.watchStatus.kind ?? 'idle')

  const nativeWatch = useRepositoryWatch(tabId, computed(() => isRemoteRepository(repoPath.value) ? null : repoPath.value), loadGeneration, () => {
    pendingInvalidation = true
    if (running !== generation) void poll('native')
  })

  function clearTimer(): void { if (timer !== undefined) { clearTimeout(timer); timer = undefined } }
  function visible(): boolean { return document.visibilityState !== 'hidden' }
  function schedule(retryDelayMs?: number): void {
    clearTimer()
    if (alive && visible() && repoPath.value !== null && !isRemoteRepository(repoPath.value) && loadState.value === 'ready') {
      const performance = useSettingsStore().settings.performance
      const interval = retryDelayMs ?? (watchKind.value === 'active' ? performance.reconciliationIntervalMs : performance.refreshIntervalMs)
      timer = setTimeout(() => { void poll('reconcile') }, interval)
    }
  }
  async function poll(trigger: AutomaticRefreshTrigger): Promise<void> {
    const current = generation
    const path = repoPath.value
    if (!alive || !visible() || path === null || loadState.value !== 'ready' || running === current) return
    const remote = isRemoteRepository(path)
    if (remote && (closedEndpoint === path || (!pendingInvalidation && trigger !== 'manual'))) return
    let deferred = false
    let refreshSkipped = false
    let settledBeforeCheck: RepositoryLoadState = 'idle'
    let refreshGenerationBeforeRefresh: number | null = null
    const generationAtStart = loadGeneration.value
    const acceptedToken = accepted?.repoPath === path && accepted.loadGeneration === generationAtStart ? accepted.token : null
    const requestedGraphContext = graphContext(path)
    running = current
    unblockedWhileRunning = false
    const nativeInvalidation = pendingInvalidation && (remote || watchKind.value === 'active')
    const forceStackReload = !stackReloadCoveredPending
    stackReloadCoveredPending = false
    pendingInvalidation = false
    clearTimer()
    try {
      const outcome = await store.performAutomaticRefresh({
        tabId, path, trigger, remote, nativeInvalidation, forceStackReload,
        acceptedToken, acceptedGraphContext: accepted?.graphContext ?? null, requestedGraphContext,
        current: () => alive && current === generation && path === repoPath.value,
        visible, retry: () => { void poll('manual') }, listenerFailed,
      })
      refreshSkipped = outcome.refreshSkipped
      settledBeforeCheck = outcome.settledBeforeCheck
      refreshGenerationBeforeRefresh = outcome.refreshGenerationBeforeRefresh
      if (alive && current === generation && path === repoPath.value) {
        if (outcome.remoteFailure !== null) {
          pendingInvalidation = true
          deferred = true
          if (outcome.remoteFailureKind === 'notificationsUnavailable') notificationsUnavailable()
          if (outcome.remoteFailureKind === 'sessionUnavailable') {
            pendingInvalidation = false
            closedEndpoint = path
            settleUnavailable(outcome.remoteFailure.message)
          }
        }
        if (outcome.resetAccepted) {
          accepted = null
          if (!remote) void nativeWatch.rebuild()
          if (outcome.nativeStackChecked && pendingInvalidation) stackReloadCoveredPending = true
        }
        if (outcome.acceptedToken !== null) {
          accepted = { repoPath: path, loadGeneration: generationAtStart,
            token: outcome.acceptedToken, graphContext: requestedGraphContext }
          if (outcome.rebuildWatch) void nativeWatch.rebuild()
        }
        if (refreshSkipped && !settleUnavailableRefresh()) {
          pendingInvalidation = true
          deferred = !unblockedWhileRunning
        }
      }
    } finally {
      if (running === current) running = null
      if (current === generation) {
        const settled = store.resolveTab(tabId)
        const retryNow = pendingInvalidation && !deferred && alive && visible()
        if (settled !== null && path === settled.state.repoPath && settled.state.refreshState === 'loading') {
          if (!refreshSkipped) settled.state.refreshState = 'ready'
          else if (!retryNow && refreshGenerationBeforeRefresh === settled.handles.refreshGeneration) {
            settled.state.refreshState = settledBeforeCheck
          }
        }
        if (retryNow) {
          void poll('native')
        } else if (pendingFocus && alive && visible()) {
          pendingFocus = false
          void poll('focus')
        } else {
          schedule(refreshSkipped && pendingInvalidation ? REPOSITORY_REFRESH.watchRetryInitialMs : undefined)
          // see NGG-244
          if (remote && alive && path === repoPath.value) remoteConnections.settleSync(path)
        }
      }
    }
  }
  function settleUnavailable(message: string): void {
    const tab = store.resolveTab(tabId)
    if (tab !== null && isRemoteRepository(tab.state.repoPath)) {
      const unavailable: IpcError = { code: REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, message }
      if (tab.state.branchLoadError?.code !== unavailable.code) {
        tab.handles.loadGeneration += 1
        tab.handles.remoteEntriesGeneration += 1
      }
      tab.state.branchLoadError = unavailable
      tab.state.remoteEntriesError = unavailable
      tab.state.branchesLoaded = false
      tab.state.remoteEntriesLoaded = false
      tab.state.refreshError = unavailable
      tab.state.refreshState = 'error'
      if (tab.state.loadState === 'loading') {
        tab.state.error = unavailable
        tab.state.loadState = 'error'
      }
    }
  }
  function settleUnavailableRefresh(): boolean {
    const failure = store.resolveTab(tabId)?.state.refreshError
    if (failure === null || failure === undefined || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(failure.code)) return false
    closedEndpoint = repoPath.value
    settleUnavailable(failure.message)
    return true
  }
  function notificationsUnavailable(): void {
    const tab = store.resolveTab(tabId)
    if (tab === null || !isRemoteRepository(tab.state.repoPath)) return
    tab.state.refreshError = { code: 'ipc', message: REMOTE_REFRESH_COPY.unavailable }
    tab.state.refreshState = 'error'
  }
  function remoteEvent(value: RemoteRepositoryEvent): void {
    const path = repoPath.value
    if (!alive || path !== value.endpoint) return
    const connection = remoteConnections.recordFor(path)
    if (connection !== null && (connection.sessionId !== value.sessionId || connection.incarnation !== value.incarnation)) return
    if (value.event.type === 'reconnecting') {
      pendingInvalidation = false
      generation += 1
      store.cancelRepositoryRefresh(tabId)
      return
    }
    if (value.event.type === 'reconnected' || value.event.type === 'stagingJobRegistered') return
    if (value.event.type === 'disconnected') {
      closedEndpoint = path
      closedSession = { sessionId: value.sessionId, incarnation: value.incarnation }
      pendingInvalidation = false
      generation += 1
      store.cancelRepositoryRefresh(tabId)
      settleUnavailable(REMOTE_REFRESH_COPY.disconnected)
      return
    }
    if (closedEndpoint === path) return
    const epoch = BigInt(value.event.epoch)
    const sequence = BigInt(value.event.sequence)
    if (remoteOrder?.endpoint === path && (epoch < remoteOrder.epoch
      || (epoch === remoteOrder.epoch && sequence <= remoteOrder.sequence))) return
    remoteOrder = { endpoint: path, epoch, sequence }
    pendingInvalidation = true
    const current = generation
    queueMicrotask(() => { if (alive && current === generation && path === repoPath.value) void poll('native') })
  }
  function seedAcceptedToken(): void {
    const tab = store.resolveTab(tabId)
    const path = repoPath.value
    if (tab === null || path === null || tab.state.loadState !== 'ready' || !isRepositoryChangeToken(tab.state.loadChangeToken)) return
    const generationNow = loadGeneration.value
    if (accepted?.repoPath === path && accepted.loadGeneration === generationNow) return
    accepted = { repoPath: path, loadGeneration: generationNow, token: tab.state.loadChangeToken, graphContext: graphContext(path) }
  }
  function restart(): void {
    generation += 1
    stackReloadCoveredPending = false
    pendingFocus = false
    pendingInvalidation = pendingInvalidation && boundPath === repoPath.value && isRemoteRepository(repoPath.value)
    boundPath = repoPath.value
    if (listenerFailed()) notificationsUnavailable()
    seedAcceptedToken()
    clearTimer()
    const pendingLoad = store.pendingRepositoryLoad(tabId)
    if (pendingLoad === null) {
      void poll('restart')
      return
    }
    const current = generation
    void pendingLoad.then(result => {
      if (result.status === 'ready' && alive && generation === current) void poll('restart')
    })
  }
  function wake(): void {
    if (visible()) {
      if (running === generation) pendingFocus = true
      else void poll('focus')
    }
    else clearTimer()
  }

  const stopWatchers: WatchStopHandle[] = [
    watch([repoPath, loadGeneration, loadState], restart),
    watch(() => {
      const record = remoteConnections.recordFor(repoPath.value)
      return record === null ? null : [record.sessionId, record.incarnation] as const
    }, identity => {
      if (closedEndpoint !== repoPath.value) return
      if (identity !== null && closedSession !== null
        && identity[0] === closedSession.sessionId && identity[1] === closedSession.incarnation) return
      closedEndpoint = null
      closedSession = null
    }),
    watch(watchKind, () => schedule()),
    watch(() => {
      const tab = store.resolveTab(tabId)
      return tab === null || tab.state.branchCheckoutPending || tab.state.worktreeMutationPending
        || Object.values(tab.state.stagingPending).some(Boolean)
    }, blocked => {
      if (blocked) return
      if (running === generation) unblockedWhileRunning = true
      if (pendingInvalidation) void poll('native')
    }),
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

  return { wake, poll, destroy, remoteEvent, notificationsUnavailable }
}

export function useRepositoryAutoRefresh() {
  const store = useRepositoryStore()
  const remoteConnections = useRemoteConnectionsStore()
  const controllers = new Map<TabId, TabController>()
  let alive = true
  let remoteListenerFailed = false
  let unlistenRemote: (() => void) | undefined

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
      if (!controllers.has(tabId)) {
        controllers.set(tabId, createTabController(store, tabId, () => remoteListenerFailed, remoteConnections))
      }
    }
  }
  function wakeAll(): void {
    for (const controller of controllers.values()) controller.wake()
  }
  function onFocus(): void { wakeAll() }
  function onVisibility(): void { wakeAll() }

  const stopTabWatcher = watch(() => [store.activeTabId, ...Object.keys(store.tabStates)].join(','), syncControllers, { immediate: true })

  onMounted(() => {
    if (isTauri()) {
      void getCurrentWindow().listen<unknown>(REMOTE_EVENT_NAME, event => {
        if (!alive || !isRemoteRepositoryEvent(event.payload)) return
        const value = event.payload
        for (const controller of controllers.values()) controller.remoteEvent(value)
      }).then(unlisten => {
        if (!alive) unlisten()
        else unlistenRemote = unlisten
      }).catch(() => {
        if (!alive) return
        remoteListenerFailed = true
        for (const controller of controllers.values()) controller.notificationsUnavailable()
      })
    }
    window.addEventListener('focus', onFocus)
    document.addEventListener('visibilitychange', onVisibility)
  })
  onBeforeUnmount(() => {
    alive = false
    unlistenRemote?.()
    window.removeEventListener('focus', onFocus)
    document.removeEventListener('visibilitychange', onVisibility)
    stopTabWatcher()
    for (const controller of controllers.values()) controller.destroy()
    controllers.clear()
  })

  return {
    refresh: (): Promise<void> => {
      const controller = store.activeTabId !== null ? controllers.get(store.activeTabId) : undefined
      return controller !== undefined ? controller.poll('manual') : Promise.resolve()
    },
  }
}
