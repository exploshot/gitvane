import { defineStore } from 'pinia'

import {
  conflictError, conflictRow, encodeConflictText, isMergeConflictArray, retainPaths,
} from '@/composables/useConflicts'
import type { ConflictLoadState, ConflictRow } from '@/composables/useConflicts'
import { CONFLICT_COPY, EMPTY_COUNT, FIRST_HUNK_INDEX, HUNK_STEP } from '@/constants/conflict'
import type { ConflictChoiceKind } from '@/constants/conflict'
import type { TabId } from '@/stores/workspace'
import { activateTabSlice, registerTabSlice } from '@/stores/tabScope'
import { commands } from '@/api/ipcCommands'
import { useMessagesStore } from '@/stores/messages'
import { retryTransientRead } from '@/utils/ipcError'
import type { BranchIntegrationRequest, ConflictResolution, IpcError, MergeConflict, RebasePause } from '@/types/generated/bindings'

interface ConflictAdmission {
  repoPath: string
  sourceWorktreePath: string | null
  request: BranchIntegrationRequest
  pause: RebasePause | null
}

type ConflictFailureOperation = 'load' | 'row' | 'choice' | 'text' | 'submit'

function conflictFailureIdentity(repoPath: string | null, operation: ConflictFailureOperation, subject: string | null = null) {
  return { kind: 'message' as const, subject: JSON.stringify([repoPath, operation, subject]) }
}

function publishConflictFailure(repoPath: string | null, error: IpcError, source: string,
  operation: ConflictFailureOperation, subject: string | null = null,
  action?: { label: string; run: () => Promise<void>; disabled: () => boolean }): void {
  const identity = conflictFailureIdentity(repoPath, operation, subject)
  useMessagesStore().add({ key: identity.subject, identity,
    failure: { kind: 'conflict', code: error.code, repository: repoPath }, severity: 'error',
    source, text: error.message, detail: error.code, action })
}

function dismissConflictFailure(repoPath: string | null, operation: ConflictFailureOperation,
  subject: string | null = null): void {
  useMessagesStore().dismissIdentity(conflictFailureIdentity(repoPath, operation, subject),
    { kind: 'conflict', repository: repoPath })
}

interface ConflictTabState {
  repoPath: string | null
  admission: ConflictAdmission | null
  loadState: ConflictLoadState
  conflicts: MergeConflict[]
  error: IpcError | null
  selectedPath: string | null
  hunkIndex: Record<string, number>
  choices: Record<string, ConflictChoiceKind>
  mergedText: Record<string, string>
  ancestorVisible: boolean
  submitting: boolean
}

function clearConflictError(state: ConflictTabState): void {
  state.error = null
}

interface ConflictTabHandles {
  generation: number
  draftMergedText: Record<string, Record<string, string>>
  draftChoices: Record<string, Record<string, ConflictChoiceKind>>
}

interface ConflictTabSlice {
  state: ConflictTabState
  handles: ConflictTabHandles
}

interface ConflictStoreState extends ConflictTabState, ConflictTabHandles {
  activeTabId: TabId | null
  tabStates: Record<TabId, ConflictTabState>
  tabHandles: Record<TabId, ConflictTabHandles>
}

function initialTabState(): ConflictTabState {
  return {
    repoPath: null,
    admission: null,
    loadState: 'idle',
    conflicts: [],
    error: null,
    selectedPath: null,
    hunkIndex: {},
    choices: {},
    mergedText: {},
    ancestorVisible: false,
    submitting: false,
  }
}

function initialTabHandles(): ConflictTabHandles {
  return { generation: 0, draftMergedText: {}, draftChoices: {} }
}

function snapshotTabState(source: ConflictTabState): ConflictTabState {
  return {
    repoPath: source.repoPath,
    admission: source.admission,
    loadState: source.loadState,
    conflicts: source.conflicts,
    error: source.error,
    selectedPath: source.selectedPath,
    hunkIndex: source.hunkIndex,
    choices: source.choices,
    mergedText: source.mergedText,
    ancestorVisible: source.ancestorVisible,
    submitting: source.submitting,
  }
}

function snapshotTabHandles(source: ConflictTabHandles): ConflictTabHandles {
  return {
    generation: source.generation,
    draftMergedText: source.draftMergedText,
    draftChoices: source.draftChoices,
  }
}

function applyTabState(target: ConflictTabState, source: ConflictTabState): void {
  Object.assign(target, snapshotTabState(source))
}

function applyTabHandles(target: ConflictTabHandles, source: ConflictTabHandles): void {
  Object.assign(target, snapshotTabHandles(source))
}

function rowsOf(state: ConflictTabState): ConflictRow[] {
  return state.conflicts.map(conflictRow)
}

function selectedRowOf(state: ConflictTabState): ConflictRow | null {
  const path = state.selectedPath
  if (path === null) return null
  return rowsOf(state).find((row) => row.conflict.path === path) ?? null
}

function selectedHunkIndexOf(state: ConflictTabState): number {
  const path = state.selectedPath
  if (path === null) return FIRST_HUNK_INDEX
  const index = state.hunkIndex[path]
  return index === undefined ? FIRST_HUNK_INDEX : index
}

function resolvedCountOf(state: ConflictTabState): number {
  return state.conflicts.filter((conflict) => state.choices[conflict.path] !== undefined).length
}

function unresolvedCountOf(state: ConflictTabState): number {
  return state.conflicts.length - resolvedCountOf(state)
}

function resolutionsOf(state: ConflictTabState): ConflictResolution[] {
  return state.conflicts.flatMap((conflict): ConflictResolution[] => {
    const kind = state.choices[conflict.path]
    if (kind === undefined) return []
    if (kind !== 'merged') return [{ path: conflict.path, choice: { kind } }]
    if (conflictRow(conflict).editor.kind === 'unavailable') return []
    const text = state.mergedText[conflict.path]
    if (text === undefined) return []
    return [{ path: conflict.path, choice: { kind, content: encodeConflictText(text) } }]
  })
}

export const useConflictStore = defineStore('conflict', {
  state: (): ConflictStoreState => ({
    ...initialTabState(),
    ...initialTabHandles(),
    activeTabId: null,
    tabStates: {},
    tabHandles: {},
  }),
  getters: {
    rows(state): ConflictRow[] {
      return rowsOf(state)
    },
    selectedRow(): ConflictRow | null {
      const path = this.selectedPath
      if (path === null) return null
      return this.rows.find((row) => row.conflict.path === path) ?? null
    },
    selectedHunkIndex(state): number {
      return selectedHunkIndexOf(state)
    },
    resolvedCount(state): number {
      return resolvedCountOf(state)
    },
    unresolvedCount(state): number {
      return unresolvedCountOf(state)
    },
    resolutions(state): ConflictResolution[] {
      return resolutionsOf(state)
    },
    canSubmit(): boolean {
      return this.loadState === 'ready' && !this.submitting
        && this.conflicts.length > EMPTY_COUNT
        && this.resolutions.length === this.conflicts.length
    },
  },
  actions: {
    resolveTab(tabId: TabId | null): ConflictTabSlice | null {
      if (tabId === null || tabId === this.activeTabId) return { state: this, handles: this }
      const state = this.tabStates[tabId]
      const handles = this.tabHandles[tabId]
      if (state === undefined || handles === undefined) return null
      return { state, handles }
    },
    isActiveScope(scope: TabId | null): boolean {
      return scope === null || scope === this.activeTabId
    },
    registerTab(tabId: TabId): boolean {
      return registerTabSlice(tabId, this.activeTabId, this.tabStates, this.tabHandles,
        initialTabState, initialTabHandles, id => { this.activeTabId = id })
    },
    activateTab(tabId: TabId): boolean {
      return activateTabSlice(tabId, this.activeTabId, this.tabStates, this.tabHandles,
        { state: this, handles: this }, snapshotTabState, snapshotTabHandles,
        applyTabState, applyTabHandles, id => { this.activeTabId = id })
    },
    discardTab(tabId: TabId): void {
      delete this.tabStates[tabId]
      delete this.tabHandles[tabId]
      if (this.activeTabId !== tabId) return
      this.activeTabId = null
      applyTabState(this, initialTabState())
      applyTabHandles(this, initialTabHandles())
    },
    reset(tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      ++tab.handles.generation
      tab.state.repoPath = null
      tab.state.admission = null
      tab.state.loadState = 'idle'
      tab.state.conflicts = []
      clearConflictError(tab.state)
      tab.state.selectedPath = null
      tab.state.hunkIndex = {}
      tab.state.choices = {}
      tab.state.mergedText = {}
      tab.state.submitting = false
    },
    adoptConflicts(tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const paths = new Set(tab.state.conflicts.map((conflict) => conflict.path))
      tab.state.choices = retainPaths(tab.state.choices, paths)
      tab.state.mergedText = retainPaths(tab.state.mergedText, paths)
      tab.state.hunkIndex = retainPaths(tab.state.hunkIndex, paths)
      rowsOf(tab.state).forEach((row) => {
        if (row.editor.kind === 'unavailable' || Object.hasOwn(tab.state.mergedText, row.conflict.path)) return
        tab.state.mergedText[row.conflict.path] = row.seed
      })
      const selected = tab.state.selectedPath
      const first = tab.state.conflicts[EMPTY_COUNT]
      tab.state.selectedPath = selected !== null && paths.has(selected)
        ? selected
        : first === undefined ? null : first.path
    },
    async loadConflicts(repoPath: string, tabId: TabId | null = null,
      admission: ConflictAdmission | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const generation = ++tab.handles.generation
      const previousRepoPath = tab.state.repoPath
      if (previousRepoPath !== null && previousRepoPath !== repoPath) {
        tab.handles.draftMergedText[previousRepoPath] = { ...tab.state.mergedText }
        tab.handles.draftChoices[previousRepoPath] = { ...tab.state.choices }
      }
      tab.state.repoPath = repoPath
      tab.state.admission = admission
      tab.state.loadState = 'loading'
      tab.state.error = null
      tab.state.submitting = false
      tab.state.conflicts = []
      if (previousRepoPath !== repoPath) {
        tab.state.mergedText = { ...(tab.handles.draftMergedText[repoPath] ?? {}) }
        tab.state.choices = { ...(tab.handles.draftChoices[repoPath] ?? {}) }
      }
      try {
        const result = admission === null
          ? await retryTransientRead(() => commands.getMergeConflicts(repoPath))
          : await retryTransientRead(() => commands.getBranchIntegrationConflicts(admission.repoPath, admission.sourceWorktreePath, repoPath, admission.request, admission.pause))
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.generation) return
        if (result.status === 'error') {
          live.state.loadState = 'error'
          live.state.error = result.error
          publishConflictFailure(repoPath, result.error, CONFLICT_COPY.loading, 'load', null, {
            label: CONFLICT_COPY.retryLoad,
            disabled: () => this.resolveTab(scope)?.state.repoPath !== repoPath,
            run: () => this.loadConflicts(repoPath, scope, admission),
          })
          return
        }
        if (!isMergeConflictArray(result.data)) {
          live.state.loadState = 'error'
          live.state.error = { code: 'validation', message: CONFLICT_COPY.invalid }
          publishConflictFailure(repoPath, live.state.error, CONFLICT_COPY.loading, 'load', null, {
            label: CONFLICT_COPY.retryLoad,
            disabled: () => this.resolveTab(scope)?.state.repoPath !== repoPath,
            run: () => this.loadConflicts(repoPath, scope, admission),
          })
          return
        }
        live.state.conflicts = result.data
        this.adoptConflicts(scope)
        live.state.loadState = 'ready'
        dismissConflictFailure(repoPath, 'load')
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.generation) return
        live.state.loadState = 'error'
        live.state.error = conflictError(reason)
        publishConflictFailure(repoPath, live.state.error, CONFLICT_COPY.loading, 'load', null, {
          label: CONFLICT_COPY.retryLoad,
          disabled: () => this.resolveTab(scope)?.state.repoPath !== repoPath,
          run: () => this.loadConflicts(repoPath, scope, admission),
        })
      }
    },
    rowFor(path: string, tabId: TabId | null = null): ConflictRow | null {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return null
      const row = (this.isActiveScope(scope) ? this.rows : rowsOf(tab.state))
        .find((candidate) => candidate.conflict.path === path) ?? null
      if (row === null) {
        publishConflictFailure(tab.state.repoPath,
          { code: 'validation', message: CONFLICT_COPY.unknownPath }, CONFLICT_COPY.submitFailed, 'row', path)
        return null
      }
      dismissConflictFailure(tab.state.repoPath, 'row', path)
      return row
    },
    selectPath(path: string, tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const row = this.rowFor(path, scope)
      if (row === null) return
      tab.state.selectedPath = row.conflict.path
    },
    moveHunk(offset: number, tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const row = this.isActiveScope(scope) ? this.selectedRow : selectedRowOf(tab.state)
      if (row === null || row.hunks.length === EMPTY_COUNT) return
      const destination = selectedHunkIndexOf(tab.state) + offset
      if (destination < FIRST_HUNK_INDEX || destination >= row.hunks.length) return
      tab.state.hunkIndex[row.conflict.path] = destination
    },
    previousHunk(tabId: TabId | null = null): void {
      this.moveHunk(-HUNK_STEP, tabId)
    },
    nextHunk(tabId: TabId | null = null): void {
      this.moveHunk(HUNK_STEP, tabId)
    },
    toggleAncestor(tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      tab.state.ancestorVisible = !tab.state.ancestorVisible
    },
    chooseSide(path: string, kind: ConflictChoiceKind, tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const row = this.rowFor(path, scope)
      if (row === null) return
      if (kind === 'merged' && row.editor.kind === 'unavailable') {
        publishConflictFailure(tab.state.repoPath, { code: 'validation',
          message: row.binary ? CONFLICT_COPY.binaryMerge : CONFLICT_COPY.resultUnavailable }, CONFLICT_COPY.submitFailed, 'choice', path)
        return
      }
      if (kind === 'merged' && !Object.hasOwn(tab.state.mergedText, path)) {
        tab.state.mergedText[path] = row.seed
      }
      tab.state.choices[path] = kind
      dismissConflictFailure(tab.state.repoPath, 'choice', path)
    },
    clearChoice(path: string, tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const row = this.rowFor(path, scope)
      if (row === null) return
      delete tab.state.choices[path]
    },
    updateMergedText(path: string, text: string, tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const row = this.rowFor(path, scope)
      if (row === null) return
      if (row.editor.kind === 'unavailable') {
        publishConflictFailure(tab.state.repoPath, { code: 'validation',
          message: row.binary ? CONFLICT_COPY.binaryMerge : CONFLICT_COPY.resultUnavailable }, CONFLICT_COPY.submitFailed, 'text', path)
        return
      }
      tab.state.mergedText[path] = text
      dismissConflictFailure(tab.state.repoPath, 'text', path)
    },
    async submit(tabId: TabId | null = null): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null || tab.state.submitting) return false
      const repoPath = tab.state.repoPath
      const admission = tab.state.admission
      const resolutions = resolutionsOf(tab.state)
      if (repoPath === null || tab.state.loadState !== 'ready'
        || tab.state.conflicts.length === EMPTY_COUNT || resolutions.length !== tab.state.conflicts.length) {
        const failure: IpcError = {
          code: 'validation',
          message: repoPath === null ? CONFLICT_COPY.noRepository : CONFLICT_COPY.incomplete,
        }
        publishConflictFailure(repoPath, failure, CONFLICT_COPY.submitFailed, 'submit')
        return false
      }
      const generation = tab.handles.generation
      tab.state.submitting = true
      try {
        const result = admission === null
          ? await commands.resolveMergeConflicts(repoPath, resolutions)
          : await commands.resolveBranchIntegrationConflicts(admission.repoPath, admission.sourceWorktreePath, repoPath, admission.request, admission.pause, resolutions)
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.generation || repoPath !== live.state.repoPath) return false
        if (result.status === 'error') {
          publishConflictFailure(repoPath, result.error, CONFLICT_COPY.submitFailed, 'submit')
          return false
        }
        live.state.submitting = false
        dismissConflictFailure(repoPath, 'submit')
        await this.loadConflicts(repoPath, scope, admission)
        return true
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.generation || repoPath !== live.state.repoPath) return false
        publishConflictFailure(repoPath, conflictError(reason), CONFLICT_COPY.submitFailed, 'submit')
        return false
      } finally {
        const live = this.resolveTab(scope)
        if (live !== null && generation === live.handles.generation && repoPath === live.state.repoPath) {
          live.state.submitting = false
        }
      }
    },
  },
})
