import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'

import { isDiffFileSummaryArray, useDiffFileStats } from '@/composables/useDiffFileStats'
import { diffFilePath } from '@/composables/useDiffStats'
import { validateDiffFiles } from '@/composables/useDiffValidation'
import { isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorktreeInspectionViewRecord } from '@/stores/workspace'
import type { DiffFile, DiffFileSummary, IpcError } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'

export function useWorktreeInspection() {
  const store = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const path = ref<string | null>(null)
  const comparison = ref<WorkingComparison>('workdirToIndex')
  const entries = shallowRef<DiffFileSummary[]>([])
  const files = shallowRef<DiffFile[]>([])
  const selectedPath = ref<string | null>(null)
  const listLoading = ref(false)
  const fileLoading = ref(false)
  const loading = computed(() => listLoading.value || fileLoading.value)
  const error = ref<IpcError | null>(null)
  const counts = useDiffFileStats()
  let generation = 0
  let fileGeneration = 0
  let contentScope: string | null = null
  const scope = () => JSON.stringify([store.activeTabEpoch, store.repoPath, store.loadGeneration, path.value, comparison.value])
  watch(() => [store.activeTabEpoch, store.repoPath, store.loadGeneration, path.value, comparison.value], (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    counts.stop()
  }, { flush: 'sync' })
  watch(() => store.worktreeGeneration, (current, previous) => {
    if (current !== previous) counts.invalidate()
  }, { flush: 'sync' })
  const row = computed(() => store.worktreeRows.find(entry => entry.worktree.path === path.value))
  const selectedFile = computed(() => files.value.find(file => diffFilePath(file) === selectedPath.value))
  function close(): void {
    generation += 1
    counts.stop()
    path.value = null
    selectedPath.value = null
    entries.value = []
    files.value = []
    error.value = null
    listLoading.value = false
    fileLoading.value = false
  }
  function requestIsCurrent(request: number, repository: string | null, repositoryGeneration: number, tabEpoch: number): boolean {
    return request === generation && repository === store.repoPath
      && repositoryGeneration === store.loadGeneration && tabEpoch === store.activeTabEpoch
  }
  async function selectFile(nextPath: string, preserve = false): Promise<void> {
    const requestedPath = path.value
    if (requestedPath === null || !entries.value.some(entry => diffFilePath(entry) === nextPath)) return
    const request = ++fileGeneration
    const collection = generation
    const repository = store.repoPath
    const repositoryGeneration = store.loadGeneration
    const worktreeGeneration = store.worktreeGeneration
    const tabEpoch = store.activeTabEpoch
    const current = () => request === fileGeneration && requestIsCurrent(collection, repository, repositoryGeneration, tabEpoch)
    counts.pause()
    if (!preserve || files.value[0] === undefined || diffFilePath(files.value[0]) !== nextPath || contentScope !== scope()) files.value = []
    selectedPath.value = nextPath
    error.value = null
    fileLoading.value = true
    if (row.value === undefined || row.value.state === null || row.value.error !== null || row.value.state.worktree.prunable) {
      error.value = row.value?.error ?? { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
      fileLoading.value = false
      files.value = []
      counts.stop()
      return
    }
    try {
      const result = await commands.getDiffFile(requestedPath, { kind: comparison.value }, nextPath)
      if (!current()) return
      if (worktreeGeneration !== store.worktreeGeneration) {
        error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (result.status === 'error') {
        error.value = { ...result.error, message: WORKBENCH_COPY.fileDiffError(nextPath, result.error.message) }
        return
      }
      const valid = await validateDiffFiles([result.data], () => current() && worktreeGeneration === store.worktreeGeneration)
      if (!current()) return
      if (worktreeGeneration !== store.worktreeGeneration) {
        error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (!valid || diffFilePath(result.data) !== nextPath) error.value = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }
      else { files.value = [result.data]; counts.hydrate(result.data) }
    } catch (reason: unknown) {
      if (current()) {
        const failure = worktreeError(reason)
        error.value = { ...failure, message: WORKBENCH_COPY.fileDiffError(nextPath, failure.message) }
      }
    } finally {
      if (request === fileGeneration && collection === generation) {
        if (error.value !== null) files.value = []
        fileLoading.value = false
        counts.resume()
      }
    }
  }
  async function load(preserve = false): Promise<void> {
    const retain = preserve && contentScope === scope()
    if (retain) counts.invalidate(); else counts.stop()
    const requestedPath = path.value
    if (requestedPath === null) return
    const request = ++generation
    fileLoading.value = false
    const repository = store.repoPath
    const repositoryGeneration = store.loadGeneration
    const worktreeGeneration = store.worktreeGeneration
    const tabEpoch = store.activeTabEpoch
    if (!retain) { entries.value = []; files.value = []; if (!preserve) selectedPath.value = null }
    error.value = null
    listLoading.value = true
    if (row.value === undefined || row.value.state === null || row.value.error !== null || row.value.state.worktree.prunable) {
      error.value = row.value?.error ?? { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
      listLoading.value = false
      return
    }
    try {
      const result = await commands.listDiffFiles(requestedPath, { kind: comparison.value })
      if (!requestIsCurrent(request, repository, repositoryGeneration, tabEpoch)) return
      if (worktreeGeneration !== store.worktreeGeneration || row.value === undefined || row.value.state === null || row.value.error !== null) {
        error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (result.status === 'error') { error.value = result.error; return }
      if (!isDiffFileSummaryArray(result.data)) { error.value = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }; return }
      const previousPath = preserve ? selectedPath.value : null
      fileGeneration += 1
      fileLoading.value = false
      entries.value = result.data
      const requestedComparison = comparison.value
      counts.start(requestedPath, { kind: requestedComparison }, result.data, () => repository === store.repoPath
        && repositoryGeneration === store.loadGeneration && tabEpoch === store.activeTabEpoch
        && worktreeGeneration === store.worktreeGeneration && path.value === requestedPath
        && comparison.value === requestedComparison, retain)
      contentScope = scope()
      selectedPath.value = previousPath !== null && result.data.some(file => diffFilePath(file) === previousPath)
        ? previousPath : result.data.length > 0 ? diffFilePath(result.data[0]) : null
      if (selectedPath.value !== null) await selectFile(selectedPath.value, retain)
      else files.value = []
    } catch (reason: unknown) {
      if (requestIsCurrent(request, repository, repositoryGeneration, tabEpoch)) error.value = worktreeError(reason)
    } finally {
      if (request === generation) listLoading.value = false
    }
  }
  async function inspect(nextPath: string, restored?: Pick<WorktreeInspectionViewRecord, 'comparison' | 'selectedPath'>): Promise<void> {
    counts.stop()
    path.value = nextPath
    entries.value = []
    files.value = []
    selectedPath.value = null
    if (row.value !== undefined && row.value.state === null && row.value.error === null && store.repoPath !== null) {
      const request = ++generation
      fileLoading.value = false
      const repository = store.repoPath
      const tabEpoch = store.activeTabEpoch
      const worktreeGeneration = store.worktreeGeneration
      listLoading.value = true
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
        if (request === generation) listLoading.value = false
      }
    }
    const statusEntries = row.value?.state?.status.entries ?? []
    comparison.value = restored?.comparison ?? (statusEntries.some(entry => entry.worktreeStatus !== 'unmodified') ? 'workdirToIndex' : 'indexToHead')
    selectedPath.value = restored?.selectedPath ?? null
    await load(restored !== undefined)
  }
  function snapshotInspectionView(): WorktreeInspectionViewRecord {
    return { path: path.value, comparison: comparison.value, selectedPath: selectedPath.value, entries: entries.value, files: files.value, error: error.value, pending: loading.value }
  }
  function applyInspectionView(view: WorktreeInspectionViewRecord | null): void {
    path.value = view?.path ?? null
    comparison.value = view?.comparison ?? 'workdirToIndex'
    selectedPath.value = view?.selectedPath ?? null
    entries.value = view?.entries ?? []
    files.value = view?.files ?? []
    error.value = view?.error ?? null
    contentScope = scope()
  }
  // NGG-151: a repo reload within the same tab still closes the inspection;
  // a genuine tab switch parks and restores it instead of discarding it.
  watch(
    () => [store.activeTabId, store.repoPath, store.loadGeneration] as const,
    (current, previous) => {
      if (previous && current.every((value, index) => value === previous[index])) return
      const [currentTabId] = current
      const previousTabId = previous?.[0] ?? null
      if (previousTabId === currentTabId) { close(); return }
      generation += 1
      counts.stop()
      if (previousTabId !== null) workspace.setInspectionView(previousTabId, snapshotInspectionView())
      applyInspectionView(currentTabId === null ? null : workspace.inspectionViewFor(currentTabId))
      listLoading.value = false
      fileLoading.value = false
      const pending = currentTabId === null ? null : workspace.inspectionViewFor(currentTabId)
      if (pending?.pending && pending.path !== null) void inspect(pending.path, pending)
      else if (path.value !== null) {
        const restoredPath = path.value
        const restoredEpoch = store.activeTabEpoch
        const restoredGeneration = store.worktreeGeneration
        const restoredComparison = comparison.value
        counts.start(restoredPath, { kind: restoredComparison }, entries.value, () => path.value === restoredPath
          && store.activeTabEpoch === restoredEpoch && store.worktreeGeneration === restoredGeneration
          && comparison.value === restoredComparison)
        if (selectedFile.value) counts.hydrate(selectedFile.value)
      }
    },
  )
  watch(() => store.worktreeRows.some(entry => entry.worktree.path === path.value), exists => {
    if (path.value === null || exists) return
    generation += 1
    counts.stop()
    entries.value = []
    files.value = []
    selectedPath.value = null
    listLoading.value = false
    fileLoading.value = false
    error.value = { code: 'worktree', message: WORKBENCH_COPY.worktreeMissing }
  })
  onScopeDispose(close)
  return { counts, path, comparison, entries, files, selectedPath, selectedFile, row, loading, error, close, load, inspect, selectFile }
}
