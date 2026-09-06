import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'

import { diffFilePath } from '@/composables/useDiffStats'
import { validateDiffFiles } from '@/composables/useDiffValidation'
import { fetchDiff } from '@/composables/useRepository'
import { isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorktreeInspectionViewRecord } from '@/stores/workspace'
import type { DiffFile, IpcError } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'

export function useWorktreeInspection() {
  const store = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const path = ref<string | null>(null)
  const comparison = ref<WorkingComparison>('workdirToIndex')
  const files = shallowRef<DiffFile[]>([])
  const selectedPath = ref<string | null>(null)
  const loading = ref(false)
  const error = ref<IpcError | null>(null)
  let generation = 0
  const row = computed(() => store.worktreeRows.find(entry => entry.worktree.path === path.value))
  const selectedFile = computed(() => files.value.find(file => diffFilePath(file) === selectedPath.value))
  function close(): void {
    generation += 1
    path.value = null
    selectedPath.value = null
    files.value = []
    error.value = null
    loading.value = false
  }
  async function load(preserve = false): Promise<void> {
    const requestedPath = path.value
    if (requestedPath === null) return
    const request = ++generation
    const repository = store.repoPath
    const repositoryGeneration = store.loadGeneration
    const worktreeGeneration = store.worktreeGeneration
    const tabEpoch = store.activeTabEpoch
    if (!preserve) { files.value = []; selectedPath.value = null }
    error.value = null
    loading.value = true
    if (row.value === undefined || row.value.state === null || row.value.error !== null) {
      error.value = row.value?.error ?? { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
      loading.value = false
      return
    }
    try {
      const result = await fetchDiff(requestedPath, { kind: comparison.value })
      if (request !== generation || repository !== store.repoPath || repositoryGeneration !== store.loadGeneration
        || tabEpoch !== store.activeTabEpoch) return
      if (worktreeGeneration !== store.worktreeGeneration || row.value === undefined || row.value.state === null || row.value.error !== null) {
        error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (result.status === 'error') { error.value = result.error; return }
      const current = () => request === generation && repository === store.repoPath
        && repositoryGeneration === store.loadGeneration && worktreeGeneration === store.worktreeGeneration
        && tabEpoch === store.activeTabEpoch
      const valid = await validateDiffFiles(result.data, current)
      if (request !== generation || repository !== store.repoPath || repositoryGeneration !== store.loadGeneration
        || tabEpoch !== store.activeTabEpoch) return
      if (worktreeGeneration !== store.worktreeGeneration) {
        error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (!valid) error.value = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }
      else {
        const previousPath = preserve ? selectedPath.value : null
        files.value = result.data
        selectedPath.value = previousPath !== null && result.data.some(file => diffFilePath(file) === previousPath)
          ? previousPath : result.data.length > 0 ? diffFilePath(result.data[0]) : null
      }
    } catch (reason: unknown) {
      if (request === generation && repository === store.repoPath && tabEpoch === store.activeTabEpoch) {
        error.value = worktreeError(reason)
      }
    } finally {
      if (request === generation) loading.value = false
    }
  }
  async function inspect(nextPath: string): Promise<void> {
    path.value = nextPath
    files.value = []
    selectedPath.value = null
    if (row.value !== undefined && row.value.state === null && row.value.error === null && store.repoPath !== null) {
      const request = ++generation
      const repository = store.repoPath
      const tabEpoch = store.activeTabEpoch
      const worktreeGeneration = store.worktreeGeneration
      loading.value = true
      error.value = null
      try {
        const result = await commands.getWorktreeState(repository, nextPath)
        if (request !== generation || repository !== store.repoPath || tabEpoch !== store.activeTabEpoch
          || worktreeGeneration !== store.worktreeGeneration || row.value?.worktree.path !== nextPath) return
        if (result.status === 'error') { error.value = result.error; return }
        if (!isWorktreeState(result.data) || result.data.worktree.path !== nextPath) {
          error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
          return
        }
        row.value.state = result.data
      } catch (reason: unknown) {
        if (request === generation) error.value = worktreeError(reason)
        return
      } finally {
        if (request === generation) loading.value = false
      }
    }
    const entries = row.value?.state?.status.entries ?? []
    comparison.value = entries.some(entry => entry.worktreeStatus !== 'unmodified') ? 'workdirToIndex' : 'indexToHead'
    await load()
  }
  function snapshotInspectionView(): WorktreeInspectionViewRecord {
    return { path: path.value, comparison: comparison.value, selectedPath: selectedPath.value, files: files.value, error: error.value, pending: loading.value }
  }
  function applyInspectionView(view: WorktreeInspectionViewRecord | null): void {
    path.value = view?.path ?? null
    comparison.value = view?.comparison ?? 'workdirToIndex'
    selectedPath.value = view?.selectedPath ?? null
    files.value = view?.files ?? []
    error.value = view?.error ?? null
  }
  // NGG-151: a repo reload within the same tab still closes the inspection;
  // a genuine tab switch parks and restores it instead of discarding it.
  watch(
    () => [store.activeTabId, store.repoPath, store.loadGeneration] as const,
    (current, previous) => {
      const [currentTabId] = current
      const previousTabId = previous?.[0] ?? null
      if (previousTabId === currentTabId) { close(); return }
      generation += 1
      if (previousTabId !== null) workspace.setInspectionView(previousTabId, snapshotInspectionView())
      applyInspectionView(currentTabId === null ? null : workspace.inspectionViewFor(currentTabId))
      loading.value = false
      const pending = currentTabId === null ? null : workspace.inspectionViewFor(currentTabId)
      if (pending?.pending && pending.path !== null) void inspect(pending.path)
    },
  )
  watch(() => store.worktreeRows.some(entry => entry.worktree.path === path.value), exists => {
    if (path.value === null || exists) return
    generation += 1
    files.value = []
    selectedPath.value = null
    loading.value = false
    error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
  })
  onScopeDispose(close)
  return { path, comparison, files, selectedPath, selectedFile, row, loading, error, close, load, inspect }
}
