import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'

import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { isDiffFileSummaryArray, useDiffFileStats } from '@/composables/useDiffFileStats'
import { diffFilePath } from '@/composables/useDiffStats'
import { validateDiffFiles } from '@/composables/useDiffValidation'
import { isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { WORKTREE_MISSING_ERROR_CODES } from '@/constants/repositoryRefresh'
import type { WorkingComparison, WorkingListScope } from '@/constants/repositoryWorkbench'
import { workingListScope } from '@/composables/useDiffTarget'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorktreeInspectionViewRecord } from '@/stores/workspace'
import type { DiffFile, DiffFileSummary, IpcError } from '@/types/generated/bindings'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { isJobSuperseded, retryTransientRead } from '@/utils/ipcError'

export function useWorktreeInspection() {
  const readCommands = commandsForOwner({})
  const store = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const connections = useRemoteConnectionsStore()
  const backgroundTasks = useBackgroundTasksStore()
  const path = ref<string | null>(null)
  const owner = shallowRef<{ repository: string | null; epoch: number; generation: number } | null>(null)
  const ownsInspection = () => owner.value !== null && owner.value.repository === store.repoPath
    && owner.value.epoch === store.activeTabEpoch && owner.value.generation === store.loadGeneration
  function captureOwner(): void {
    owner.value = { repository: store.repoPath, epoch: store.activeTabEpoch, generation: store.loadGeneration }
  }

  function resolveOpPath(parent: string | null, target: string | null): string | null {
    if (parent === null || target === null) return null
    if (!isRemoteRepository(parent)) return target
    return connections.resolveSessionCatalog(parent, target)
  }

  const operationPath = computed(() => ownsInspection() ? resolveOpPath(store.repoPath, path.value) : null)
  const operationScope = computed(() => {
    const endpoint = operationPath.value
    const record = connections.recordFor(endpoint)
    return JSON.stringify([endpoint, record?.sessionId, record?.incarnation])
  })
  const comparison = ref<WorkingComparison>('workdirToIndex')
  const entries = shallowRef<DiffFileSummary[]>([])
  const loadedFor = shallowRef<WorkingListScope | null>(null)
  function clearEntries(): void {
    entries.value = []
    loadedFor.value = null
  }
  const files = shallowRef<DiffFile[]>([])
  const selectedPath = ref<string | null>(null)
  const listLoading = ref(false)
  const fileLoading = ref(false)
  const loading = computed(() => listLoading.value || fileLoading.value)
  const error = ref<IpcError | null>(null)
  backgroundTasks.observeNotices(() => [error.value, loading.value] as const, ([failure, pending]) => {
    if (failure === null || path.value === null || pending || WORKTREE_MISSING_ERROR_CODES.has(failure.code)) return []
    const inspectionPath = path.value
    return [{ kind: 'message', input: { key: `worktree-inspection:${store.repoPath}:${inspectionPath}`,
      identity: { kind: 'worktree-inspection', subject: JSON.stringify([store.repoPath, path.value]) },
      failure: { kind: 'worktree-inspection', code: failure.code, repository: store.repoPath },
      severity: 'error', source: WORKTREE_COPY.heading, text: failure.message,
      action: { label: WORKBENCH_COPY.retry, disabled: () => path.value !== inspectionPath || !ownsInspection(),
        run: async () => { await inspect(inspectionPath, { comparison: comparison.value, selectedPath: selectedPath.value }) } } } }]
  }, { flush: 'sync' })
  const counts = useDiffFileStats()
  let generation = 0
  let fileGeneration = 0
  let contentScope: string | null = null
  const scope = () => JSON.stringify([store.activeTabEpoch, store.repoPath, store.loadGeneration, path.value, operationScope.value, comparison.value])
  watch(() => [store.activeTabEpoch, store.repoPath, store.loadGeneration, path.value, operationScope.value, comparison.value], (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    counts.stop()
  }, { flush: 'sync' })
  watch(() => store.worktreeGeneration, (current, previous) => {
    if (current !== previous) counts.invalidate()
  }, { flush: 'sync' })
  watch(operationPath, (current) => {
    if (ownsInspection() && path.value !== null && current === null) {
      counts.stop()
      clearEntries()
      files.value = []
      selectedPath.value = null
      error.value = { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
    }
  }, { flush: 'sync' })
  const row = computed(() => store.worktreeRows.find(entry => entry.worktree.path === path.value))
  const selectedFile = computed(() => files.value.find(file => diffFilePath(file) === selectedPath.value))
  function close(): void {
    generation += 1
    counts.stop()
    path.value = null
    selectedPath.value = null
    clearEntries()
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
    const repository = store.repoPath
    const opPath = operationPath.value
    if (opPath === null) {
      error.value = { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
      counts.stop()
      files.value = []
      fileLoading.value = false
      return
    }
    const request = ++fileGeneration
    const collection = generation
    const repositoryGeneration = store.loadGeneration
    const worktreeGeneration = store.worktreeGeneration
    const tabEpoch = store.activeTabEpoch
    const capturedOpPath = opPath
    const capturedScope = operationScope.value
    const current = () => request === fileGeneration && requestIsCurrent(collection, repository, repositoryGeneration, tabEpoch)
      && path.value === requestedPath
      && operationPath.value === capturedOpPath && operationScope.value === capturedScope
    counts.pause()
    if (!preserve || files.value[0] === undefined || diffFilePath(files.value[0]) !== nextPath || contentScope !== scope()) files.value = []
    selectedPath.value = nextPath
    error.value = null
    fileLoading.value = true
    if (row.value === undefined || row.value.state === null || row.value.error !== null || row.value.state.worktree.prunable || row.value.state.worktree.unavailableReason != null) {
      error.value = row.value?.error ?? { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
      fileLoading.value = false
      files.value = []
      counts.stop()
      return
    }
    try {
      const result = await retryTransientRead(() => readCommands.getDiffFile(capturedOpPath, { kind: comparison.value }, nextPath, null))
      if (!current() || isSuperseded(result)) return
      if (worktreeGeneration !== store.worktreeGeneration) {
        error.value = { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) return
        error.value = { ...result.error, message: WORKBENCH_COPY.fileDiffError(nextPath, result.error.message) }
        return
      }
      const valid = await validateDiffFiles([result.data], () => current() && worktreeGeneration === store.worktreeGeneration)
      if (!current() || isSuperseded(result)) return
      if (worktreeGeneration !== store.worktreeGeneration) {
        error.value = { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (!valid || diffFilePath(result.data) !== nextPath) error.value = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }
      else { files.value = [result.data]; counts.hydrate(result.data) }
    } catch (reason: unknown) {
      if (current() && !isJobSuperseded(reason)) {
        const failure = worktreeError(reason)
        error.value = { ...failure, message: WORKBENCH_COPY.fileDiffError(nextPath, failure.message) }
      }
    } finally {
      if (request === fileGeneration && collection === generation) {
        if (error.value !== null) files.value = []
        fileLoading.value = false
        if (current()) counts.resume()
      }
    }
  }
  async function load(preserve = false): Promise<void> {
    const retain = preserve && contentScope === scope()
    if (retain) counts.invalidate(); else counts.stop()
    const requestedPath = path.value
    if (requestedPath === null) return
    const repository = store.repoPath
    const opPath = operationPath.value
    if (opPath === null) {
      error.value = { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
      counts.stop()
      clearEntries()
      files.value = []
      selectedPath.value = null
      listLoading.value = false
      return
    }
    const request = ++generation
    fileLoading.value = false
    const repositoryGeneration = store.loadGeneration
    const worktreeGeneration = store.worktreeGeneration
    const tabEpoch = store.activeTabEpoch
    const capturedOpPath = opPath
    const capturedScope = operationScope.value
    const current = () => requestIsCurrent(request, repository, repositoryGeneration, tabEpoch)
      && path.value === requestedPath
      && operationPath.value === capturedOpPath && operationScope.value === capturedScope
    if (!retain) { clearEntries(); files.value = []; if (!preserve) selectedPath.value = null }
    error.value = null
    listLoading.value = true
    const listedComparison = comparison.value
    const listedFor = workingListScope(capturedOpPath, { kind: listedComparison })
    let superseded = false
    if (row.value === undefined || row.value.state === null || row.value.error !== null || row.value.state.worktree.prunable || row.value.state.worktree.unavailableReason != null) {
      error.value = row.value?.error ?? { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
      loadedFor.value = listedFor
      listLoading.value = false
      return
    }
    try {
      const result = await retryTransientRead(() => readCommands.listDiffFiles(capturedOpPath, { kind: listedComparison }, null))
      if (!current()) return
      if (isSuperseded(result)) { superseded = true; return }
      if (worktreeGeneration !== store.worktreeGeneration || row.value === undefined || row.value.state === null || row.value.error !== null) {
        error.value = { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
        return
      }
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) superseded = true
        else error.value = result.error
        return
      }
      if (!isDiffFileSummaryArray(result.data)) { error.value = { code: 'ipc', message: WORKBENCH_COPY.invalidDiff }; return }
      const previousPath = preserve ? selectedPath.value : null
      fileGeneration += 1
      fileLoading.value = false
      entries.value = result.data
      const requestedComparison = comparison.value
      counts.start(capturedOpPath, { kind: requestedComparison }, result.data, () => current()
        && worktreeGeneration === store.worktreeGeneration
        && comparison.value === requestedComparison, retain)
      contentScope = scope()
      selectedPath.value = previousPath !== null && result.data.some(file => diffFilePath(file) === previousPath)
        ? previousPath : result.data.length > 0 ? diffFilePath(result.data[0]) : null
      if (selectedPath.value !== null) await selectFile(selectedPath.value, retain)
      else files.value = []
    } catch (reason: unknown) {
      if (current()) {
        if (isJobSuperseded(reason)) superseded = true
        else error.value = worktreeError(reason)
      }
    } finally {
      if (current() && !superseded) loadedFor.value = listedFor
      if (request === generation) listLoading.value = false
    }
  }
  async function inspect(nextPath: string, restored?: Pick<WorktreeInspectionViewRecord, 'comparison' | 'selectedPath'>): Promise<void> {
    counts.stop()
    captureOwner()
    const candidate = store.worktreeRows.find(item => item.worktree.path === nextPath)
    if (candidate === undefined || candidate.error !== null || candidate.worktree.prunable
      || candidate.worktree.unavailableReason != null) {
      close()
      return
    }
    path.value = nextPath
    clearEntries()
    files.value = []
    selectedPath.value = null
    const repository = store.repoPath
    const capturedOperation = operationPath.value
    const capturedScope = operationScope.value
    if (capturedOperation !== null && row.value !== undefined && row.value.state === null && row.value.error === null && repository !== null) {
      const request = ++generation
      fileLoading.value = false
      const tabEpoch = store.activeTabEpoch
      const worktreeGeneration = store.worktreeGeneration
      listLoading.value = true
      error.value = null
      try {
        const result = await retryTransientRead(() => commands.getWorktreeState(isRemoteRepository(repository) ? capturedOperation : repository, nextPath))
        if (request !== generation || repository !== store.repoPath || tabEpoch !== store.activeTabEpoch
          || worktreeGeneration !== store.worktreeGeneration || row.value?.worktree.path !== nextPath
          || operationPath.value !== capturedOperation || operationScope.value !== capturedScope) return
        if (result.status === 'error') {
          if (WORKTREE_MISSING_ERROR_CODES.has(result.error.code)) backgroundTasks.recordFailure({
            kind: 'component-progress', repoPath: repository, subject: nextPath,
            identityKey: JSON.stringify([repository, nextPath]),
          }, result.error.message, { available: () => path.value === nextPath && ownsInspection(),
            run: () => { void inspect(nextPath, { comparison: comparison.value, selectedPath: selectedPath.value }) } },
          true, result.error.code)
          error.value = result.error
          return
        }
        if (!isWorktreeState(result.data) || result.data.worktree.path !== nextPath) {
          error.value = { code: 'worktree_not_a_working_tree', message: WORKBENCH_COPY.worktreeMissing }
          return
        }
        row.value.state = result.data
      } catch (reason: unknown) {
        if (request === generation && operationPath.value === capturedOperation
          && operationScope.value === capturedScope) error.value = worktreeError(reason)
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
    captureOwner()
    path.value = view?.path ?? null
    comparison.value = view?.comparison ?? 'workdirToIndex'
    selectedPath.value = view?.selectedPath ?? null
    entries.value = view?.entries ?? []
    const restoredFor = operationPath.value
    loadedFor.value = view !== null && view.path !== null && !view.pending && restoredFor !== null
      ? workingListScope(restoredFor, { kind: comparison.value }) : null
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
        const restoredRepository = store.repoPath
        const restoredOpPath = operationPath.value
        const restoredScope = operationScope.value
        if (restoredOpPath === null) {
          counts.stop()
          error.value = { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
        } else {
          const restoredEpoch = store.activeTabEpoch
          const restoredGeneration = store.worktreeGeneration
          const restoredLoadGen = store.loadGeneration
          const restoredComparison = comparison.value
          counts.start(restoredOpPath, { kind: restoredComparison }, entries.value, () =>
            path.value === restoredPath
            && store.repoPath === restoredRepository
            && store.loadGeneration === restoredLoadGen
            && store.activeTabEpoch === restoredEpoch
            && store.worktreeGeneration === restoredGeneration
            && comparison.value === restoredComparison
            && operationPath.value === restoredOpPath && operationScope.value === restoredScope)
          if (selectedFile.value) counts.hydrate(selectedFile.value)
        }
      }
    },
  )
  watch(() => [store.worktreeLoadState, store.worktreeRows.some(entry => entry.worktree.path === path.value)] as const, ([loadState, exists]) => {
    if (path.value === null || exists || loadState !== 'ready') return
    store.selectUncommitted()
    close()
    void store.loadWorktrees()
  })
  watch(() => error.value?.code, code => {
    if (code === undefined || !WORKTREE_MISSING_ERROR_CODES.has(code) || path.value === null) return
    store.selectUncommitted()
    close()
    void store.loadWorktrees()
  }, { flush: 'post' })
  onScopeDispose(close)
  return { counts, path, operationPath, comparison, entries, loadedFor, files, selectedPath, selectedFile, row, loading, error, close, load, inspect, selectFile }
}
