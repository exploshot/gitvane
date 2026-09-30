import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { isGraphSeedFilter, seedGraphFilter, withGraphSeedFilter } from '@/composables/graphSeedFilter'
import { isExplorerExpansionMap, isExplorerExpansionMapShape, normalizeExplorerExpansions } from '@/composables/explorerExpansion'
import { seedGraphPin, withGraphPin } from '@/composables/graphPin'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { VIEW_STATE_COPY as copy, VIEW_STATE_EXPANSION_NAVIGATION_KEYS, VIEW_STATE_MAX_UNSIGNED, VIEW_STATE_SAVE_DELAY_MS, VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
import { commands } from '@/types/generated/bindings'
import type { WorktreeViewState } from '@/types/generated/bindings'

export type NormalizedWorktreeViewState = WorktreeViewState & {
  graphScrollTop: number
  diffScrollTop: number
  diffScrollLeft: number
}
interface ViewAdapter {
  key: Readonly<Ref<string | null>>
  path: Readonly<Ref<string | null>>
  ready: Readonly<Ref<boolean>>
  capture: () => WorktreeViewState
  restore: (state: NormalizedWorktreeViewState, current: () => boolean) => Promise<string | null>
  restoreExplorerSections: (sections: Record<string, boolean>) => void
}
const object = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null
const stringOrNull = (value: unknown): boolean => value === null || typeof value === 'string'
const uint = (value: unknown): boolean => typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= VIEW_STATE_MAX_UNSIGNED
const comparison = (value: unknown): boolean => value === 'workdirToIndex' || value === 'indexToHead'
export function isWorktreeViewState(value: unknown): value is WorktreeViewState {
  if (!object(value) || !object(value.layout)) return false
  const layout = value.layout
  const reveal = value.graphReveal
  const inspection = value.inspection
  return typeof value.worktreePath === 'string' && (value.surface === 'history' || value.surface === 'changes')
    && typeof value.search === 'string' && typeof value.explorerQuery === 'string'
    && stringOrNull(value.selectedSha) && stringOrNull(value.workingPath) && stringOrNull(value.workingRowKey)
    && comparison(value.workingComparison)
    && (value.graphScrollTop === undefined || uint(value.graphScrollTop))
    && (value.diffScrollTop === undefined || uint(value.diffScrollTop))
    && (value.diffScrollLeft === undefined || uint(value.diffScrollLeft))
    && (value.graphSeedFilter === undefined || isGraphSeedFilter(value.graphSeedFilter))
    && (value.pinnedRef === undefined || stringOrNull(value.pinnedRef))
    && (value.explorerSections === undefined || isExplorerExpansionMap(value.explorerSections))
    && uint(layout.explorerWidth) && uint(layout.inspectorWidth) && uint(layout.diffHeight)
    && typeof layout.explorerCollapsed === 'boolean' && typeof layout.inspectorCollapsed === 'boolean' && typeof layout.diffClosed === 'boolean'
    && (reveal === null || object(reveal) && (reveal.kind === 'commit' && typeof reveal.sha === 'string' || reveal.kind === 'worktree' && typeof reveal.path === 'string'))
    && (inspection === null || object(inspection) && typeof inspection.path === 'string' && comparison(inspection.comparison) && stringOrNull(inspection.selectedPath))
}
export function normalizeWorktreeViewState(value: unknown): NormalizedWorktreeViewState | null {
  if (!object(value) || value.explorerSections !== undefined && !isExplorerExpansionMapShape(value.explorerSections)) return null
  const normalized = { ...value, explorerSections: normalizeExplorerExpansions(value.explorerSections) }
  if (!isWorktreeViewState(normalized)) return null
  return { ...normalized, graphScrollTop: normalized.graphScrollTop ?? 0, diffScrollTop: normalized.diffScrollTop ?? 0, diffScrollLeft: normalized.diffScrollLeft ?? 0 }
}
function clone(state: WorktreeViewState): WorktreeViewState { return JSON.parse(JSON.stringify(state)) as WorktreeViewState }
function mergeExplorerExpansionChanges(
  saved: Record<string, boolean>,
  initial: Record<string, boolean>,
  interim: Record<string, boolean>,
): Record<string, boolean> {
  const merged = Object.assign(Object.create(null) as Record<string, boolean>, saved)
  const keys = new Set([...Object.keys(initial), ...Object.keys(interim)])
  for (const key of keys) {
    const hadInitial = Object.hasOwn(initial, key)
    const hasInterim = Object.hasOwn(interim, key)
    if (hadInitial === hasInterim && initial[key] === interim[key]) continue
    if (hasInterim) merged[key] = interim[key]!
    else delete merged[key]
  }
  return normalizeExplorerExpansions(merged)
}

function failureDetail(reason: unknown): string {
  if (typeof reason === 'string' && reason.trim()) return reason.trim()
  if (object(reason)) {
    if (typeof reason.message === 'string' && reason.message.trim()) return reason.message.trim()
    if (typeof reason.code === 'string' && reason.code.trim()) return `${copy.errorCode}: ${reason.code.trim()}`
  }
  return copy.noErrorDetails
}

interface FailedViewWrite { state: WorktreeViewState; message: string }
const failedWrites = shallowRef(new Map<string, FailedViewWrite>())
let pendingWrites = Promise.resolve()
function rememberFailure(state: WorktreeViewState, message: string): void {
  failedWrites.value = new Map(failedWrites.value).set(state.worktreePath, { state, message })
}
function forgetFailure(path: string): void {
  const remaining = new Map(failedWrites.value)
  remaining.delete(path)
  failedWrites.value = remaining
}

export function useWorktreeViewPersistence(adapter: ViewAdapter) {
  const remoteMemory = new Map<string, WorktreeViewState>()
  const restoring = ref(false)
  const restoreError = ref<string | null>(null)
  const error = computed(() => failedWrites.value.get(adapter.path.value ?? '')?.message
    ?? failedWrites.value.values().next().value?.message ?? restoreError.value)
  const notice = ref<string | null>(null)
  let activeKey: string | null = null
  let activePath: string | null = null
  let loaded = false
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let latest: WorktreeViewState | null = null
  let pendingInteraction: { key: string | null; path: string | null; state: WorktreeViewState; restore: boolean; latest?: WorktreeViewState } | null = null
  let dirty = false
  let disposed = false
  const snapshot = computed(() => {
    const state = withGraphSeedFilter(withGraphPin(adapter.capture()))
    return { ...state, explorerSections: normalizeExplorerExpansions(state.explorerSections) }
  })
  function clearTimer(): void { if (timer !== null) clearTimeout(timer); timer = null }
  function enqueue(state: WorktreeViewState): Promise<void> {
    if (isRemoteRepository(state.worktreePath)) {
      remoteMemory.set(state.worktreePath, clone(state))
      if (activePath === state.worktreePath) restoreError.value = null
      return pendingWrites
    }
    pendingWrites = pendingWrites.then(async () => {
      try {
        const result = await commands.saveWorktreeViewState(state)
        if (result.status === 'error') throw result.error
        forgetFailure(state.worktreePath)
        if (activePath === state.worktreePath) restoreError.value = null
      } catch (reason: unknown) {
        rememberFailure(state, `${copy.saveFailed} ${state.worktreePath}: ${failureDetail(reason)}`)
      }
    })
    return pendingWrites
  }
  function flush(): Promise<void> {
    clearTimer()
    if (!dirty || latest === null) return pendingWrites
    const state = clone(latest)
    dirty = false
    return enqueue(state)
  }
  function capture(): void {
    if (disposed) return
    if (!loaded && pendingInteraction?.key === adapter.key.value && pendingInteraction.path === adapter.path.value) {
      pendingInteraction.latest = clone(snapshot.value)
      return
    }
    if (!loaded || restoring.value || activeKey === null || activeKey !== adapter.key.value || activePath !== adapter.path.value) return
    latest = clone(snapshot.value)
    dirty = true
    clearTimer()
    timer = setTimeout(() => { void flush() }, VIEW_STATE_SAVE_DELAY_MS)
  }
  async function activate(): Promise<void> {
    const key = adapter.ready.value ? adapter.key.value : null
    const path = adapter.path.value
    if (key === activeKey && path === activePath) return
    const previousWrites = flush()
    const request = ++generation
    let retainedInteraction = pendingInteraction?.key === key && pendingInteraction.path === path
      ? pendingInteraction : null
    pendingInteraction = retainedInteraction
    activeKey = key; activePath = path; latest = null; loaded = false; dirty = false; notice.value = null
    restoreError.value = null
    restoring.value = key !== null && path !== null
    if (key === null || path === null) return
    const current = () => !disposed && request === generation && adapter.key.value === key && adapter.path.value === path
    try {
      await previousWrites
      if (!current()) return
      let state: WorktreeViewState | null
      if (isRemoteRepository(path)) {
        const remembered = remoteMemory.get(path)
        state = remembered !== undefined ? clone(remembered) : null
      } else {
        const retained = failedWrites.value.get(path)
        if (retained !== undefined) state = clone(retained.state)
        else {
          const result = await commands.getWorktreeViewState(path)
          if (!current()) return
          if (result.status === 'error') { restoreError.value = `${copy.restoreFailed} ${result.error.message}`; return }
          if (result.data.recovery !== null) restoreError.value = result.data.recovery.message
          state = result.data.state
        }
      }
      retainedInteraction = pendingInteraction?.key === key && pendingInteraction.path === path
        ? pendingInteraction : null
      let loadedExplorerSections: Record<string, boolean> | null = null
      if (state !== null) {
        const normalized = normalizeWorktreeViewState(state)
        if (normalized === null || normalized.worktreePath !== path) { restoreError.value = copy.invalid; return }
        loadedExplorerSections = normalized.explorerSections
        seedGraphPin(path, normalized.pinnedRef ?? null)
        seedGraphFilter(path, normalized.graphSeedFilter ?? null)
        const mergedSections = retainedInteraction === null
          ? normalized.explorerSections
          : mergeExplorerExpansionChanges(
            normalized.explorerSections,
            retainedInteraction.state.explorerSections,
            (retainedInteraction.latest ?? retainedInteraction.state).explorerSections,
          )
        if (retainedInteraction?.restore === false) adapter.restoreExplorerSections(mergedSections)
        else {
          const restoredNotice = await adapter.restore({ ...normalized, explorerSections: mergedSections }, current)
          retainedInteraction = pendingInteraction?.key === key && pendingInteraction.path === path
            ? pendingInteraction : null
          if (current()) notice.value = restoredNotice
        }
      } else {
        seedGraphPin(path, null)
        seedGraphFilter(path, null)
      }
      if (!current()) return
      loaded = true
      latest = clone(snapshot.value)
      if (retainedInteraction?.latest !== undefined) {
        const saved = loadedExplorerSections ?? retainedInteraction.state.explorerSections
        const merged = mergeExplorerExpansionChanges(
          saved,
          retainedInteraction.state.explorerSections,
          retainedInteraction.latest.explorerSections,
        )
        if (JSON.stringify(latest.explorerSections) !== JSON.stringify(saved)
          || JSON.stringify(merged) !== JSON.stringify(saved)) {
          pendingInteraction = null
          dirty = true
          clearTimer()
          timer = setTimeout(() => { void flush() }, VIEW_STATE_SAVE_DELAY_MS)
        }
      }
      if (retainedInteraction !== null) pendingInteraction = null
    } catch (reason: unknown) {
      if (current()) restoreError.value = `${copy.restoreFailed} ${failureDetail(reason)}`
    } finally { if (current()) restoring.value = false }
  }
  function interact(event?: Event): void {
    if (event?.target instanceof Element && event.target.closest(VIEW_STATE_SELECTORS.retry) !== null) return
    if (loaded) return
    const expansionToggle = event?.target instanceof Element && (
      event.target.closest(VIEW_STATE_SELECTORS.expansionToggle) !== null
      || event instanceof KeyboardEvent && (VIEW_STATE_EXPANSION_NAVIGATION_KEYS as readonly string[]).includes(event.key)
        && event.target.closest(VIEW_STATE_SELECTORS.explorerTree) !== null
    )
    if (expansionToggle) {
      if (pendingInteraction === null || pendingInteraction.key !== adapter.key.value || pendingInteraction.path !== adapter.path.value) {
        pendingInteraction = { key: adapter.key.value, path: adapter.path.value, state: clone(snapshot.value), restore: true }
      }
      return
    }
    if (!adapter.ready.value) {
      pendingInteraction = { key: adapter.key.value, path: adapter.path.value, state: clone(snapshot.value), restore: false }
      return
    }
    if (pendingInteraction === null || pendingInteraction.key !== adapter.key.value || pendingInteraction.path !== adapter.path.value) {
      pendingInteraction = { key: adapter.key.value, path: adapter.path.value, state: clone(snapshot.value), restore: false }
    } else pendingInteraction.restore = false
  }
  function clearNotice(): void { notice.value = null }
  watch(snapshot, capture, { deep: true, flush: 'sync' })
  watch([adapter.key, adapter.path, adapter.ready], () => { void activate() }, { immediate: true, flush: 'post' })
  async function retry(): Promise<void> {
    if (failedWrites.value.size > 0) {
      for (const { state: saved } of [...failedWrites.value.values()]) {
        if (loaded && saved.worktreePath === activePath && latest !== null) { dirty = false; await enqueue(clone(latest)) }
        else await enqueue(saved)
      }
    } else if (loaded) { capture(); await flush() }
    else { activeKey = null; await activate() }
  }
  onScopeDispose(() => { void flush(); disposed = true; generation += 1; clearTimer() })
  return { restoring, error, notice, capture, flush, interact, retry, clearNotice }
}
