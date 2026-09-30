import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'

import { isGraphSeedFilter, seedGraphFilter, withGraphSeedFilter } from '@/composables/graphSeedFilter'
import { isExplorerExpansionMap, isExplorerExpansionMapShape, normalizeExplorerExpansions } from '@/composables/explorerExpansion'
import { seedGraphPin, withGraphPin } from '@/composables/graphPin'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { VIEW_STATE_COPY as copy, VIEW_STATE_MAX_UNSIGNED, VIEW_STATE_SAVE_DELAY_MS, VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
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
  interim: Record<string, boolean>,
  touched: ReadonlySet<string>,
): Record<string, boolean> {
  const merged = Object.assign(Object.create(null) as Record<string, boolean>, saved)
  for (const key of touched) {
    const hasInterim = Object.hasOwn(interim, key)
    if (hasInterim) merged[key] = interim[key]!
    else delete merged[key]
  }
  return normalizeExplorerExpansions(merged)
}
interface PendingViewRead {
  key: string | null
  path: string | null
  initial: WorktreeViewState
  latest?: WorktreeViewState
  fields: Set<keyof WorktreeViewState>
  layoutFields: Set<keyof WorktreeViewState['layout']>
  sectionKeys: Set<string>
  revision: number
}

function recordPendingViewChange(pending: PendingViewRead, state: WorktreeViewState): void {
  const previous = pending.latest ?? pending.initial
  for (const key of Object.keys(state) as (keyof WorktreeViewState)[]) {
    if (key === 'worktreePath' || key === 'explorerSections' || key === 'layout') continue
    if (JSON.stringify(previous[key]) !== JSON.stringify(state[key])) pending.fields.add(key)
  }
  for (const key of Object.keys(state.layout) as (keyof WorktreeViewState['layout'])[]) {
    if (previous.layout[key] !== state.layout[key]) pending.layoutFields.add(key)
  }
  for (const key of new Set([...Object.keys(previous.explorerSections), ...Object.keys(state.explorerSections)])) {
    if (Object.hasOwn(previous.explorerSections, key) !== Object.hasOwn(state.explorerSections, key)
      || previous.explorerSections[key] !== state.explorerSections[key]) pending.sectionKeys.add(key)
  }
  pending.latest = clone(state)
  pending.revision += 1
}

function mergePendingViewRead(saved: NormalizedWorktreeViewState, pending: PendingViewRead | null): {
  state: NormalizedWorktreeViewState
  edited: boolean
} {
  if (pending?.latest === undefined) return { state: saved, edited: false }
  const state = clone(saved) as NormalizedWorktreeViewState
  const interim = pending.latest
  for (const key of pending.fields) {
    Object.assign(state, { [key]: interim[key] })
  }
  for (const key of pending.layoutFields) {
    Object.assign(state.layout, { [key]: interim.layout[key] })
  }
  state.explorerSections = mergeExplorerExpansionChanges(saved.explorerSections, interim.explorerSections, pending.sectionKeys)
  return { state, edited: pending.fields.size > 0 || pending.layoutFields.size > 0 || pending.sectionKeys.size > 0 }
}

function hasPendingViewChanges(pending: PendingViewRead | null): pending is PendingViewRead & { latest: WorktreeViewState } {
  return pending?.latest !== undefined
    && (pending.fields.size > 0 || pending.layoutFields.size > 0 || pending.sectionKeys.size > 0)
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
const failedPendingReads = shallowRef(new Map<string, { pending: PendingViewRead; message: string }>())
const activeFlushers = new Set<() => Promise<void>>()
let pendingWrites = Promise.resolve()
export async function flushWorktreeViewsBeforeClose(): Promise<boolean> {
  await Promise.all([...activeFlushers].map(flush => flush()))
  await pendingWrites
  return failedWrites.value.size === 0 && failedPendingReads.value.size === 0
}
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
    ?? failedPendingReads.value.get(adapter.path.value ?? '')?.message
    ?? failedWrites.value.values().next().value?.message
    ?? failedPendingReads.value.values().next().value?.message ?? restoreError.value)
  const notice = ref<string | null>(null)
  let activeKey: string | null = null
  let activePath: string | null = null
  let loaded = false
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let latest: WorktreeViewState | null = null
  let pendingRead: PendingViewRead | null = null
  let drainingPending: PendingViewRead | null = null
  let drainedPending: PendingViewRead | null = null
  let drainedRevision = 0
  let restoringRequest: number | null = null
  let captureRestoringEdits = false
  let dirty = false
  let disposed = false
  const snapshot = computed(() => {
    const state = withGraphSeedFilter(withGraphPin(adapter.capture()))
    return { ...state, explorerSections: normalizeExplorerExpansions(state.explorerSections) }
  })
  function clearTimer(): void { if (timer !== null) clearTimeout(timer); timer = null }
  async function persist(state: WorktreeViewState): Promise<boolean> {
    if (isRemoteRepository(state.worktreePath)) {
      remoteMemory.set(state.worktreePath, clone(state))
      if (activePath === state.worktreePath) restoreError.value = null
      return true
    }
    try {
      const result = await commands.saveWorktreeViewState(state)
      if (result.status === 'error') throw result.error
      forgetFailure(state.worktreePath)
      if (failedPendingReads.value.has(state.worktreePath)) {
        const remaining = new Map(failedPendingReads.value)
        remaining.delete(state.worktreePath)
        failedPendingReads.value = remaining
      }
      if (activePath === state.worktreePath) restoreError.value = null
      return true
    } catch (reason: unknown) {
      rememberFailure(state, `${copy.saveFailed} ${state.worktreePath}: ${failureDetail(reason)}`)
      return false
    }
  }
  function enqueue(state: WorktreeViewState): Promise<void> {
    pendingWrites = pendingWrites.then(async () => { await persist(state) })
    return pendingWrites
  }
  function flush(): Promise<void> {
    clearTimer()
    if (!loaded && hasPendingViewChanges(pendingRead) && pendingRead.path !== null) {
      if (drainingPending === pendingRead) return pendingWrites
      if (drainedPending === pendingRead && drainedRevision === pendingRead.revision) return pendingWrites
      const path = pendingRead.path
      const source = pendingRead
      const pending = { ...source, latest: clone(source.latest), fields: new Set(source.fields),
        layoutFields: new Set(source.layoutFields), sectionKeys: new Set(source.sectionKeys) }
      const revision = source.revision
      drainingPending = source
      pendingWrites = pendingWrites.then(async () => {
        try {
          let saved: WorktreeViewState | null
          if (isRemoteRepository(path)) {
            saved = remoteMemory.get(path) ?? null
          } else {
            const result = await commands.getWorktreeViewState(path)
            if (result.status === 'error') throw result.error
            saved = result.data.state
          }
          const normalized = saved === null ? null : normalizeWorktreeViewState(saved)
          if (saved !== null && (normalized === null || normalized.worktreePath !== path)) throw copy.invalid
          const state = normalized === null ? pending.latest : mergePendingViewRead(normalized, pending).state
          if (await persist(state)) {
            drainedPending = source
            drainedRevision = revision
          }
        } catch (reason: unknown) {
          const message = `${copy.restoreFailed} ${failureDetail(reason)}`
          failedPendingReads.value = new Map(failedPendingReads.value).set(path, { pending, message })
          if (activePath === path) restoreError.value = message
        } finally {
          if (drainingPending === source) drainingPending = null
        }
      })
      return pendingWrites
    }
    if (!dirty || latest === null) return pendingWrites
    const state = clone(latest)
    dirty = false
    return enqueue(state)
  }
  function capture(): void {
    if (disposed) return
    if (!loaded && pendingRead?.key === adapter.key.value && pendingRead.path === adapter.path.value) {
      if (restoringRequest !== generation || captureRestoringEdits) recordPendingViewChange(pendingRead, snapshot.value)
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
    const retainedPending = path === null ? undefined : failedPendingReads.value.get(path)?.pending
    pendingRead = pendingRead?.key === key && pendingRead.path === path ? pendingRead
      : retainedPending === undefined ? null : { ...retainedPending, key }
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
      const retainedRead = pendingRead?.key === key && pendingRead.path === path ? pendingRead : null
      let interimEdited = false
      if (state !== null) {
        const normalized = normalizeWorktreeViewState(state)
        if (normalized === null || normalized.worktreePath !== path) { restoreError.value = copy.invalid; return }
        const merged = mergePendingViewRead(normalized, retainedRead)
        interimEdited = merged.edited
        restoringRequest = request
        captureRestoringEdits = false
        try {
          seedGraphPin(path, merged.state.pinnedRef ?? null)
          seedGraphFilter(path, merged.state.graphSeedFilter ?? null)
          const restoredNotice = await adapter.restore(merged.state, current)
          if (current()) notice.value = restoredNotice
        } finally { if (restoringRequest === request) restoringRequest = null }
      } else {
        seedGraphPin(path, null)
        seedGraphFilter(path, null)
      }
      if (!current()) return
      loaded = true
      latest = clone(snapshot.value)
      const finalRead = pendingRead?.key === key && pendingRead.path === path ? pendingRead : null
      if (interimEdited || finalRead?.latest !== undefined) {
        dirty = true
        clearTimer()
        timer = setTimeout(() => { void flush() }, VIEW_STATE_SAVE_DELAY_MS)
      }
      pendingRead = null
    } catch (reason: unknown) {
      if (current()) restoreError.value = `${copy.restoreFailed} ${failureDetail(reason)}`
    } finally { if (current()) restoring.value = false }
  }
  function interact(event?: Event): void {
    if (event?.target instanceof Element && event.target.closest(VIEW_STATE_SELECTORS.retry) !== null) return
    if (loaded) return
    if (restoringRequest === generation) captureRestoringEdits = true
    if (pendingRead === null || pendingRead.key !== adapter.key.value || pendingRead.path !== adapter.path.value) {
      pendingRead = { key: adapter.key.value, path: adapter.path.value, initial: clone(snapshot.value),
        fields: new Set(), layoutFields: new Set(), sectionKeys: new Set(), revision: 0 }
    }
  }
  function clearNotice(): void { notice.value = null }
  activeFlushers.add(flush)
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
  onScopeDispose(() => { void flush(); activeFlushers.delete(flush); disposed = true; generation += 1; clearTimer() })
  return { restoring, error, notice, capture, flush, interact, retry, clearNotice }
}
