import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'
import { defineStore } from 'pinia'

import { isGraphSeedFilter, seedGraphFilter, withGraphSeedFilter } from '@/composables/graphSeedFilter'
import { isExplorerExpansionMap, isExplorerExpansionMapShape, normalizeExplorerExpansions } from '@/composables/explorerExpansion'
import { seedGraphPin, withGraphPin } from '@/composables/graphPin'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { VIEW_STATE_COPY as copy, VIEW_STATE_FAILURE_IDENTITY, VIEW_STATE_NOTICE_IDENTITY, VIEW_STATE_MAX_UNSIGNED, VIEW_STATE_REMOTE_CACHE_MAX_ENTRIES, VIEW_STATE_RESTORE_READY_TIMEOUT_MS, VIEW_STATE_SAVE_DELAY_MS, VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
import { commands } from '@/api/ipcCommands'
import type { WorktreeViewPatch, WorktreeViewState } from '@/types/generated/bindings'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore, TOAST_COPY } from '@/stores/toasts'
import { isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'

export type NormalizedWorktreeViewState = WorktreeViewState & {
  explorerSections: Record<string, boolean>
  graphScrollAnchor: { sha: string; offset: number } | null
  diffScrollTop: number
  diffScrollLeft: number
}
export interface WorktreeViewAdapter {
  key: Readonly<Ref<string | null>>
  path: Readonly<Ref<string | null>>
  ready: Readonly<Ref<boolean>>
  failed: Readonly<Ref<boolean>>
  capture: () => WorktreeViewState
  restore: (state: NormalizedWorktreeViewState, current: () => boolean) => Promise<string | null>
}
const object = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null
const stringOrNull = (value: unknown): boolean => value === null || typeof value === 'string'
const uint = (value: unknown): value is number => typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= VIEW_STATE_MAX_UNSIGNED
const comparison = (value: unknown): boolean => value === 'workdirToIndex' || value === 'indexToHead'
const scrollAnchor = (value: unknown): boolean => value === null || object(value)
  && typeof value.sha === 'string' && value.sha.length > 0 && uint(value.offset) && value.offset < COMMIT_ROW_HEIGHT_PX
export function isWorktreeViewState(value: unknown): value is WorktreeViewState {
  if (!object(value) || !object(value.layout)) return false
  const layout = value.layout
  const reveal = value.graphReveal
  const inspection = value.inspection
  return typeof value.worktreePath === 'string' && (value.surface === 'history' || value.surface === 'changes')
    && typeof value.search === 'string' && typeof value.explorerQuery === 'string'
    && stringOrNull(value.selectedSha) && stringOrNull(value.workingPath) && stringOrNull(value.workingRowKey)
    && comparison(value.workingComparison)
    && (value.graphScrollAnchor === undefined || scrollAnchor(value.graphScrollAnchor))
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
  return { ...normalized, graphScrollAnchor: normalized.graphScrollAnchor ?? null, diffScrollTop: normalized.diffScrollTop ?? 0, diffScrollLeft: normalized.diffScrollLeft ?? 0 }
}
type ViewChanges = WorktreeViewPatch['changes']
type NestedChanges = Record<string, boolean | number | null>
interface QueuedPatch { patch: WorktreeViewPatch; message: string | null }

function clone<T>(value: T): T { return value === undefined ? value : JSON.parse(JSON.stringify(value)) as T }
function failureDetail(reason: unknown): string {
  if (typeof reason === 'string' && reason.trim()) return reason.trim()
  if (object(reason)) {
    if (typeof reason.message === 'string' && reason.message.trim()) return reason.message.trim()
    if (typeof reason.code === 'string' && reason.code.trim()) return `${copy.errorCode}: ${reason.code.trim()}`
  }
  return copy.noErrorDetails
}
function mergeChanges(earlier: ViewChanges, later: ViewChanges): ViewChanges {
  const merged = clone(earlier)
  for (const [key, value] of Object.entries(later)) {
    if (key === 'layout' || key === 'explorerSections') {
      merged[key] = { ...(merged[key] as NestedChanges | undefined), ...(value as NestedChanges) }
    } else merged[key] = clone(value)
  }
  return merged
}
function diffView(previous: WorktreeViewState, current: WorktreeViewState): ViewChanges {
  const changes: ViewChanges = {}
  for (const key of Object.keys(current) as (keyof WorktreeViewState)[]) {
    if (key === 'worktreePath' || key === 'layout' || key === 'explorerSections') continue
    if (JSON.stringify(previous[key]) !== JSON.stringify(current[key])) {
      changes[key] = current[key] === undefined ? null : clone(current[key]) as ViewChanges[string]
    }
  }
  const layout: NestedChanges = {}
  for (const key of Object.keys(current.layout) as (keyof WorktreeViewState['layout'])[]) {
    if (previous.layout[key] !== current.layout[key]) layout[key] = current.layout[key]
  }
  if (Object.keys(layout).length > 0) changes.layout = layout
  const sections: NestedChanges = {}
  const previousSections = previous.explorerSections ?? {}
  const currentSections = current.explorerSections ?? {}
  for (const key of new Set([...Object.keys(previousSections), ...Object.keys(currentSections)])) {
    if (previousSections[key] !== currentSections[key]) sections[key] = currentSections[key] ?? null
  }
  if (Object.keys(sections).length > 0) changes.explorerSections = sections
  return changes
}
function applyChanges(state: WorktreeViewState, changes: ViewChanges): WorktreeViewState {
  const restored = clone(state) as unknown as Record<string, unknown>
  for (const [key, value] of Object.entries(changes)) {
    if (key === 'layout') restored.layout = { ...(restored.layout as object), ...(value as object) }
    else if (key === 'explorerSections') {
      const sections = { ...(restored.explorerSections as Record<string, boolean>) }
      for (const [section, expanded] of Object.entries(value as NestedChanges)) {
        if (expanded === null) delete sections[section]
        else sections[section] = expanded as boolean
      }
      restored.explorerSections = normalizeExplorerExpansions(sections)
    } else restored[key] = clone(value)
  }
  return restored as unknown as WorktreeViewState
}
export const useWorktreeViewPersistenceStore = defineStore('worktreeViewPersistence', () => {
const messages = useMessagesStore()
const toasts = useToastStore()
const queued = shallowRef(new Map<string, QueuedPatch>())
const activeFlushers = new Set<() => Promise<void>>()
let pendingWrites = Promise.resolve()
let noticeSequence = 0
function publishFailure(kind: 'save' | 'restore', path: string, message: string, retry: () => Promise<void>): void {
  messages.add({ key: VIEW_STATE_FAILURE_IDENTITY.key(kind, path), severity: 'error', source: copy.retry, text: message,
    action: { label: copy.retry, identity: VIEW_STATE_FAILURE_IDENTITY.key(kind, path), run: retry },
    identity: { kind: VIEW_STATE_FAILURE_IDENTITY.kind, subject: JSON.stringify([kind, path]) } }, { toast: false })
}
function clearFailure(kind: 'save' | 'restore', path: string): void { messages.dismissKey(VIEW_STATE_FAILURE_IDENTITY.key(kind, path)) }
function queuePatch(path: string, changes: ViewChanges): void {
  if (Object.keys(changes).length === 0) return
  const next = new Map(queued.value)
  const prior = next.get(path)
  next.set(path, { patch: { worktreePath: path, changes: mergeChanges(prior?.patch.changes ?? {}, changes) }, message: prior?.message ?? null })
  queued.value = next
}
function rememberRemoteView(cache: Map<string, WorktreeViewState>, path: string, state: WorktreeViewState): void {
  cache.delete(path)
  cache.set(path, clone(state))
  if (cache.size > VIEW_STATE_REMOTE_CACHE_MAX_ENTRIES) {
    for (const oldestPath of cache.keys()) {
      cache.delete(oldestPath)
      break
    }
  }
}
async function drain(paths: string[]): Promise<void> {
  pendingWrites = pendingWrites.then(async () => {
    for (const path of paths) {
      const entry = queued.value.get(path)
      if (entry === undefined) continue
      const pending = new Map(queued.value)
      pending.delete(path)
      queued.value = pending
      try {
        const result = await commands.patchWorktreeViewState(entry.patch)
        if (result.status === 'error') throw result.error
      } catch (reason: unknown) {
        const next = new Map(queued.value)
        const newer = next.get(path)
        const patch = { worktreePath: path, changes: mergeChanges(entry.patch.changes, newer?.patch.changes ?? {}) }
        next.set(path, { patch, message: `${copy.saveFailed} ${path}: ${failureDetail(reason)}` })
        queued.value = next
        const message = next.get(path)?.message
        if (message !== null && message !== undefined) publishFailure('save', path, message, async () => {
          await drain([path])
          if (!queued.value.has(path)) toasts.show({ key: VIEW_STATE_FAILURE_IDENTITY.key('save', path), kind: 'success', message: TOAST_COPY.recovered })
        })
      }
      if (!queued.value.has(path)) clearFailure('save', path)
    }
  })
  await pendingWrites
}
async function flushOnClose(): Promise<void> {
  await Promise.all([...activeFlushers].map(flush => flush()))
  await drain([...queued.value.keys()])
}

function createSession(adapter: WorktreeViewAdapter) {
  const remoteMemory = new Map<string, WorktreeViewState>()
  const restoring = ref(false)
  const restoreTask = shallowRef<{ id: number; path: string } | null>(null)
  const restoreOutcome = ref<'cancelled' | 'completed' | null>(null)
  const restoreError = ref<string | null>(null)
  let activeKey: string | null = null
  let activePath: string | null = null
  const restoreFailure = computed(() => adapter.path.value === activePath ? restoreError.value : null)
  const error = computed(() => queued.value.get(adapter.path.value ?? '')?.message ?? restoreFailure.value)
  const notice = ref<string | null>(null)
  const noticeKey = VIEW_STATE_NOTICE_IDENTITY.key(++noticeSequence)
  let activeReady = false
  let loaded = false
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let previous: WorktreeViewState | null = null
  let editsSinceRead: ViewChanges = {}
  let interactionArmed = false
  let restoringRequest: number | null = null
  let disposed = false
  let releaseReadyWait: (() => void) | null = null
  let readinessRevision = 0
  watch(adapter.ready, ready => { if (!ready) readinessRevision += 1 }, { flush: 'sync' })
  const snapshot = computed(() => {
    const state = withGraphSeedFilter(withGraphPin(adapter.capture()))
    return { ...state, explorerSections: normalizeExplorerExpansions(state.explorerSections) }
  })
  function clearTimer(): void { if (timer !== null) clearTimeout(timer); timer = null }
  function schedule(): void {
    clearTimer()
    timer = setTimeout(() => { void flush() }, VIEW_STATE_SAVE_DELAY_MS)
  }
  function flush(): Promise<void> {
    clearTimer()
    if (activePath === null || isRemoteRepository(activePath) || !queued.value.has(activePath)) return pendingWrites
    return drain([activePath])
  }
  function waitForReady(current: () => boolean, deadline: number | null): Promise<boolean> {
    if (!current() || adapter.failed.value) return Promise.resolve(false)
    if (deadline !== null && Date.now() >= deadline) return Promise.resolve(false)
    if (adapter.ready.value) return Promise.resolve(true)
    return new Promise(resolve => {
      let timeout: ReturnType<typeof setTimeout> | null = null
      const complete = (ready: boolean) => {
        stop()
        if (timeout !== null) clearTimeout(timeout)
        releaseReadyWait = null
        resolve(ready)
      }
      const stop = watch([adapter.key, adapter.path, adapter.ready, adapter.failed], () => {
        if (current() && !adapter.ready.value && !adapter.failed.value) return
        complete(current() && adapter.ready.value && !adapter.failed.value)
      }, { flush: 'sync' })
      releaseReadyWait = () => complete(false)
      if (deadline !== null) timeout = setTimeout(() => complete(false), deadline - Date.now())
    })
  }
  function capture(): void {
    if (disposed || activePath === null || activeKey === null || adapter.path.value !== activePath || adapter.key.value !== activeKey) return
    const current = snapshot.value
    if (current.worktreePath !== activePath) return
    if (previous === null) { previous = clone(current); return }
    if ((!loaded && !interactionArmed) || (restoringRequest === generation && !interactionArmed)) return
    const changes = diffView(previous, current)
    previous = clone(current)
    if (Object.keys(changes).length === 0) return
    if (!loaded) editsSinceRead = mergeChanges(editsSinceRead, changes)
    if (isRemoteRepository(activePath)) rememberRemoteView(remoteMemory, activePath, current)
    else queuePatch(activePath, changes)
    schedule()
  }
  async function activate(): Promise<void> {
    const key = adapter.key.value
    const path = adapter.path.value
    const ready = adapter.ready.value
    if (key === activeKey && path === activePath && (!ready || activeReady)) return
    if (restoring.value) {
      restoreOutcome.value = 'cancelled'
      restoring.value = false
    }
    const previousPath = activePath
    releaseReadyWait?.()
    clearTimer()
    if (previousPath !== null && !isRemoteRepository(previousPath) && queued.value.has(previousPath)) void drain([previousPath])
    const request = ++generation
    activeKey = key; activePath = path; activeReady = ready; loaded = false; interactionArmed = false
    restoreTask.value = ready && key !== null && path !== null ? { id: request, path } : null
    previous = key === null || path === null ? null : clone(snapshot.value)
    editsSinceRead = {}; notice.value = null; restoreError.value = null
    restoreOutcome.value = null
    restoring.value = ready && key !== null && path !== null
    if (!ready || key === null || path === null) return
    const current = () => !disposed && request === generation && adapter.key.value === key && adapter.path.value === path
    let readyDeadline: number | null = null
    const awaitReady = async () => {
      readyDeadline ??= Date.now() + VIEW_STATE_RESTORE_READY_TIMEOUT_MS
      const readyNow = await waitForReady(current, readyDeadline)
      if (!readyNow && current()) {
        if (adapter.failed.value) failRestore(path, copy.restoreFailed)
        else {
          restoreOutcome.value = 'completed'
          restoring.value = false
          const resumed = await waitForReady(current, null)
          if (!resumed && current() && adapter.failed.value) failRestore(path, copy.restoreFailed)
          return resumed
        }
      }
      return readyNow
    }
    try {
      await pendingWrites
      if (!current()) return
      let state: WorktreeViewState | null
      let recovered = false
      if (isRemoteRepository(path)) {
        const remembered = remoteMemory.get(path)
        if (remembered === undefined) state = null
        else {
          remoteMemory.delete(path)
          remoteMemory.set(path, remembered)
          state = clone(remembered)
        }
      } else {
        const result = await retryTransientRead(() => commands.getWorktreeViewState(path))
        if (!current()) return
        if (result.status === 'error') {
          if (!isNonFailureOperation(result.error) && !isTransientBusy(result.error)) {
            failRestore(path, `${copy.restoreFailed} ${result.error.message}`)
          }
          return
        }
        recovered = result.data.recovery !== null
        state = result.data.state
      }
      if (!adapter.ready.value && !(await awaitReady())) return
      if (state !== null) {
        const normalized = normalizeWorktreeViewState(state)
        if (normalized === null || normalized.worktreePath !== path) { failRestore(path, copy.invalid); return }
        const queuedChanges = queued.value.get(path)?.patch.changes ?? {}
        const restored = applyChanges(normalized, mergeChanges(queuedChanges, editsSinceRead)) as NormalizedWorktreeViewState
        const appliedEdits = editsSinceRead
        restoringRequest = request
        interactionArmed = false
        try {
          seedGraphPin(path, restored.pinnedRef ?? null)
          seedGraphFilter(path, restored.graphSeedFilter ?? null)
          while (current()) {
            if (!adapter.ready.value && !(await awaitReady())) return
            const attemptRevision = readinessRevision
            const readyCurrent = () => current() && adapter.ready.value && readinessRevision === attemptRevision
            const restoredNotice = await adapter.restore(restored, readyCurrent)
            if (!current()) return
            if (!readyCurrent()) continue
            if (editsSinceRead !== appliedEdits) {
              await adapter.restore(applyChanges(snapshot.value, editsSinceRead) as NormalizedWorktreeViewState, readyCurrent)
              if (!current()) return
              if (!readyCurrent()) continue
            }
            notice.value = restoredNotice
            break
          }
        } finally { if (restoringRequest === request) restoringRequest = null }
      } else {
        seedGraphPin(path, null)
        seedGraphFilter(path, null)
      }
      if (!current()) return
      if (recovered) failRestore(path, copy.recovered)
      loaded = true
      previous = clone(snapshot.value)
      editsSinceRead = {}
      if (restoreError.value === null) clearFailure('restore', path)
    } catch (reason: unknown) {
      if (current() && !isNonFailureOperation(reason) && !isTransientBusy(reason)) {
        failRestore(path, `${copy.restoreFailed} ${failureDetail(reason)}`)
      }
    } finally {
      if (current()) {
        restoreOutcome.value = 'completed'
        restoring.value = false
      }
    }
  }
  function failRestore(path: string, message: string): void {
    restoreError.value = message
    publishFailure('restore', path, message, async () => {
      if (adapter.path.value !== path || disposed) return
      activeKey = null
      await activate()
      if (restoreError.value === null) toasts.show({ key: VIEW_STATE_FAILURE_IDENTITY.key('restore', path), kind: 'success', message: TOAST_COPY.recovered })
    })
  }
  function interact(event?: Event): void {
    if (event?.target instanceof Element && event.target.closest(VIEW_STATE_SELECTORS.retry) !== null) return
    if (!loaded && !interactionArmed) previous = clone(snapshot.value)
    interactionArmed = true
  }
  function clearNotice(): void { notice.value = null }
  activeFlushers.add(flush)
  watch(snapshot, capture, { deep: true, flush: 'sync' })
  watch([adapter.key, adapter.path, adapter.ready], () => { void activate() }, { immediate: true, flush: 'post' })
  watch(notice, message => {
    if (message !== null) toasts.show({ key: noticeKey, kind: 'warning', message })
    else { toasts.remove(noticeKey); messages.dismissKey(noticeKey) }
  })
  async function retry(): Promise<void> {
    await drain([...queued.value.keys()])
    if (restoreError.value !== null) { activeKey = null; await activate() }
  }
  onScopeDispose(() => { void flush(); activeFlushers.delete(flush); disposed = true; generation += 1; releaseReadyWait?.(); clearTimer();
    toasts.remove(noticeKey); messages.dismissKey(noticeKey) })
  return { restoring, restoreTask, restoreOutcome, error, restoreFailure, notice, capture, flush, interact, retry, clearNotice }
}
return { createSession, flushOnClose }
})
