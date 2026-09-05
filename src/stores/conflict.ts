import { defineStore } from 'pinia'

import {
  conflictError, conflictRow, encodeConflictText, isMergeConflictArray, retainPaths,
} from '@/composables/useConflicts'
import type { ConflictLoadState, ConflictRow } from '@/composables/useConflicts'
import { CONFLICT_COPY, EMPTY_COUNT, FIRST_HUNK_INDEX, HUNK_STEP } from '@/constants/conflict'
import type { ConflictChoiceKind } from '@/constants/conflict'
import { commands } from '@/types/generated/bindings'
import type { ConflictResolution, IpcError, MergeConflict } from '@/types/generated/bindings'

interface ConflictStoreState {
  generation: number
  repoPath: string | null
  loadState: ConflictLoadState
  conflicts: MergeConflict[]
  error: IpcError | null
  selectedPath: string | null
  hunkIndex: Record<string, number>
  choices: Record<string, ConflictChoiceKind>
  mergedText: Record<string, string>
  ancestorVisible: boolean
  submitting: boolean
  submitError: IpcError | null
}

export const useConflictStore = defineStore('conflict', {
  state: (): ConflictStoreState => ({
    generation: 0,
    repoPath: null,
    loadState: 'idle',
    conflicts: [],
    error: null,
    selectedPath: null,
    hunkIndex: {},
    choices: {},
    mergedText: {},
    ancestorVisible: false,
    submitting: false,
    submitError: null,
  }),
  getters: {
    rows(state): ConflictRow[] {
      return state.conflicts.map(conflictRow)
    },
    selectedRow(): ConflictRow | null {
      const path = this.selectedPath
      if (path === null) return null
      return this.rows.find((row) => row.conflict.path === path) ?? null
    },
    selectedHunkIndex(state): number {
      const path = state.selectedPath
      if (path === null) return FIRST_HUNK_INDEX
      const index = state.hunkIndex[path]
      return index === undefined ? FIRST_HUNK_INDEX : index
    },
    resolvedCount(state): number {
      return state.conflicts.filter((conflict) => Object.hasOwn(state.choices, conflict.path)).length
    },
    unresolvedCount(): number {
      return this.conflicts.length - this.resolvedCount
    },
    resolutions(state): ConflictResolution[] {
      return state.conflicts.flatMap((conflict): ConflictResolution[] => {
        const kind = state.choices[conflict.path]
        if (kind === undefined) return []
        if (kind !== 'merged') return [{ path: conflict.path, choice: { kind } }]
        const text = state.mergedText[conflict.path]
        if (text === undefined) return []
        return [{ path: conflict.path, choice: { kind, content: encodeConflictText(text) } }]
      })
    },
    canSubmit(state): boolean {
      return state.loadState === 'ready' && !state.submitting
        && state.conflicts.length > EMPTY_COUNT
        && this.resolutions.length === state.conflicts.length
    },
  },
  actions: {
    reset(): void {
      ++this.generation
      this.repoPath = null
      this.loadState = 'idle'
      this.conflicts = []
      this.error = null
      this.selectedPath = null
      this.hunkIndex = {}
      this.choices = {}
      this.mergedText = {}
      this.submitting = false
      this.submitError = null
    },
    adoptConflicts(): void {
      const paths = new Set(this.conflicts.map((conflict) => conflict.path))
      this.choices = retainPaths(this.choices, paths)
      this.mergedText = retainPaths(this.mergedText, paths)
      this.hunkIndex = retainPaths(this.hunkIndex, paths)
      this.rows.forEach((row) => {
        if (row.binary || Object.hasOwn(this.mergedText, row.conflict.path)) return
        this.mergedText[row.conflict.path] = row.seed
      })
      const selected = this.selectedPath
      const first = this.conflicts[EMPTY_COUNT]
      this.selectedPath = selected !== null && paths.has(selected)
        ? selected
        : first === undefined ? null : first.path
    },
    async loadConflicts(repoPath: string): Promise<void> {
      const generation = ++this.generation
      this.repoPath = repoPath
      this.loadState = 'loading'
      this.error = null
      this.submitError = null
      this.conflicts = []
      try {
        const result = await commands.getMergeConflicts(repoPath)
        if (generation !== this.generation) return
        if (result.status === 'error') {
          this.loadState = 'error'
          this.error = result.error
          return
        }
        if (!isMergeConflictArray(result.data)) {
          this.loadState = 'error'
          this.error = { code: 'validation', message: CONFLICT_COPY.invalid }
          return
        }
        this.conflicts = result.data
        this.adoptConflicts()
        this.loadState = 'ready'
      } catch (reason: unknown) {
        if (generation !== this.generation) return
        this.loadState = 'error'
        this.error = conflictError(reason)
      }
    },
    rowFor(path: string): ConflictRow | null {
      const row = this.rows.find((candidate) => candidate.conflict.path === path)
      if (row === undefined) {
        this.submitError = { code: 'validation', message: CONFLICT_COPY.unknownPath }
        return null
      }
      return row
    },
    selectPath(path: string): void {
      const row = this.rowFor(path)
      if (row === null) return
      this.submitError = null
      this.selectedPath = row.conflict.path
    },
    moveHunk(offset: number): void {
      const row = this.selectedRow
      if (row === null || row.hunks.length === EMPTY_COUNT) return
      const destination = this.selectedHunkIndex + offset
      if (destination < FIRST_HUNK_INDEX || destination >= row.hunks.length) return
      this.hunkIndex[row.conflict.path] = destination
    },
    previousHunk(): void {
      this.moveHunk(-HUNK_STEP)
    },
    nextHunk(): void {
      this.moveHunk(HUNK_STEP)
    },
    toggleAncestor(): void {
      this.ancestorVisible = !this.ancestorVisible
    },
    chooseSide(path: string, kind: ConflictChoiceKind): void {
      const row = this.rowFor(path)
      if (row === null) return
      if (kind === 'merged' && row.binary) {
        this.submitError = { code: 'validation', message: CONFLICT_COPY.binaryMerge }
        return
      }
      if (kind === 'merged' && !Object.hasOwn(this.mergedText, path)) {
        this.mergedText[path] = row.seed
      }
      this.submitError = null
      this.choices[path] = kind
    },
    clearChoice(path: string): void {
      const row = this.rowFor(path)
      if (row === null) return
      delete this.choices[path]
    },
    updateMergedText(path: string, text: string): void {
      const row = this.rowFor(path)
      if (row === null) return
      if (row.binary) {
        this.submitError = { code: 'validation', message: CONFLICT_COPY.binaryMerge }
        return
      }
      this.mergedText[path] = text
    },
    async submit(): Promise<boolean> {
      if (this.submitting) return false
      const repoPath = this.repoPath
      const resolutions = this.resolutions
      if (repoPath === null || this.loadState !== 'ready'
        || this.conflicts.length === EMPTY_COUNT || resolutions.length !== this.conflicts.length) {
        this.submitError = {
          code: 'validation',
          message: repoPath === null ? CONFLICT_COPY.noRepository : CONFLICT_COPY.incomplete,
        }
        return false
      }
      const generation = this.generation
      this.submitting = true
      this.submitError = null
      try {
        const result = await commands.resolveMergeConflicts(repoPath, resolutions)
        if (generation !== this.generation || repoPath !== this.repoPath) return false
        if (result.status === 'error') {
          this.submitError = result.error
          return false
        }
        this.submitting = false
        await this.loadConflicts(repoPath)
        return true
      } catch (reason: unknown) {
        if (generation !== this.generation || repoPath !== this.repoPath) return false
        this.submitError = conflictError(reason)
        return false
      } finally {
        if (generation === this.generation && repoPath === this.repoPath) this.submitting = false
      }
    },
  },
})
