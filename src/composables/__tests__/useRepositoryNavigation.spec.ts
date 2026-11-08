import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useToastStore } from '@/stores/toasts'
import type { RepositoryTabViewRecord } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { IpcError, WorktreeState } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const SLOW_REPO = '/repos/slow'
const SECOND_REPO = '/repos/second'
const PARENT_REPO_PATH = '/repos/parent'
const LINKED_WORKTREE_PATH = '/Volumes/data/Development/next-git-gui-dashboard-workspace/.claude/worktrees/stash-backend'
const ALTERNATE_FILE_PATH = 'alternate.ts'
const INDEX_SNAPSHOT = 'renewed-index'

function validWorktreeState(): WorktreeState {
  return {
    worktree: { path: LINKED_WORKTREE_PATH, branchName: 'wip/stash-backend', headOid: 'a'.repeat(40), locked: false, lockReason: null, prunable: false },
    cleanupRecovery: [], isCurrent: false,
    status: { head: 'wip/stash-backend', headSha: 'a'.repeat(40), detached: false, entries: [] },
  }
}

beforeEach(() => { setActivePinia(createPinia()) })
afterEach(() => { vi.restoreAllMocks() })

describe('useRepositoryNavigation', () => {
  it('hydrates an idle restored tab once and preserves its saved surface', () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const restored = workspace.openRepositoryTab(SLOW_REPO)
    shell.repositorySurface = 'graph'
    workspace.openRepositoryTab(SECOND_REPO)
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'loading' })
      return { status: 'ready' }
    })
    const navigation = useRepositoryNavigation()

    expect(navigation.activateTab(restored)).toBe(true)
    expect(navigation.activateTab(restored)).toBe(true)

    expect(load).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith(SLOW_REPO, restored)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('graph')
  })

  it.each([
    { loadState: 'ready' as const, branchCheckoutPending: false },
    { loadState: 'loading' as const, branchCheckoutPending: false },
    { loadState: 'idle' as const, branchCheckoutPending: true },
    { loadState: 'error' as const, branchCheckoutPending: false },
  ])('does not reload an activated tab in $loadState with checkout pending $branchCheckoutPending', (state) => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const restored = workspace.openRepositoryTab(SLOW_REPO)
    repository.$patch({ repoPath: SLOW_REPO, ...state })
    workspace.openRepositoryTab(SECOND_REPO)
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

    expect(useRepositoryNavigation().activateTab(restored)).toBe(true)
    expect(load).not.toHaveBeenCalled()
  })

  it('does not load a repository when activating a local review tab', () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const review = workspace.openLocalReviewTab({ repoPath: SLOW_REPO, localPullRequestId: 'review-1' }, 'Review')
    workspace.openRepositoryTab(SECOND_REPO)
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

    expect(useRepositoryNavigation().activateTab(review)).toBe(true)
    expect(useShellStore().activeView).toBe('review')
    expect(load).not.toHaveBeenCalled()
  })

  it('hydrates the idle successor when closing the active repository tab', () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const restored = workspace.openRepositoryTab(SLOW_REPO)
    shell.repositorySurface = 'graph'
    const closing = workspace.openRepositoryTab(SECOND_REPO)
    shell.activeView = 'repository'
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

    expect(useRepositoryNavigation().closeTab(closing)).toBe(restored)
    expect(load).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith(SLOW_REPO, restored)
    expect(shell.repositorySurface).toBe('graph')
  })

  it('does not start hydration when closing an inactive tab', () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const closing = workspace.openRepositoryTab(SLOW_REPO)
    const active = workspace.openRepositoryTab(SECOND_REPO)
    useShellStore().activeView = 'repository'
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

    expect(useRepositoryNavigation().closeTab(closing)).toBe(active)
    expect(load).not.toHaveBeenCalled()
  })

  it.each(['switch', 'close'] as const)('does not navigate back after a restored tab load completes following %s', async (action) => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const restored = workspace.openRepositoryTab(SLOW_REPO)
    const other = workspace.openRepositoryTab(SECOND_REPO)
    repository.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })
    let complete: () => void = () => { throw new Error('Load not started') }
    const pending = new Promise<{ status: 'ready' }>((resolve) => { complete = () => resolve({ status: 'ready' }) })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation((path) => {
      repository.$patch({ repoPath: path, loadState: 'loading' })
      return pending
    })
    const navigation = useRepositoryNavigation()
    navigation.activateTab(restored)

    if (action === 'switch') navigation.activateTab(other)
    else navigation.closeTab(restored)
    shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface })
    complete()
    await pending

    expect(load).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith(SLOW_REPO, restored)
    expect(workspace.activeTabId).toBe(other)
    expect(repository.repoPath).toBe(SECOND_REPO)
    expect(shell.activeView).toBe('pullRequests')
    if (action === 'close') expect(workspace.tabFor(restored)).toBeNull()
  })

  it('resumes the current repository without resetting its commit, file or tool selection', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: 'commit', selectedPath: 'src/file.ts' })
    const shell = useShellStore()
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository')

    await useRepositoryNavigation().openPath('/repo')

    expect(load).not.toHaveBeenCalled()
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.managingWorktrees).toBe(true)
    expect(repository.selectedSha).toBe('commit')
    expect(repository.selectedPath).toBe('src/file.ts')
  })

  it('restores valid commit, file, history selection and worktree view after a grant renewal', async () => {
    const workspace = useWorkspaceStore()
    const tabId = workspace.openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: diffFile.newPath, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 48, diffScrollLeft: 12,
    }
    repository.$patch({
      repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit, rootCommit],
      selectedSha: childCommit.sha, selectedPath: diffFile.newPath, historySelection,
    })
    const shell = useShellStore()
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({
        repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, historySelection: null, commitGraph: [childCommit, rootCommit],
      })
      return { status: 'ready' }
    })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, commitDiffFileSummaries: [diffFile] })
    })
    const selectPath = vi.spyOn(repository, 'selectPath').mockImplementation(async path => {
      repository.selectedPath = path
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })

    expect(load).toHaveBeenCalledWith(SLOW_REPO, tabId, true)
    expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId)
    expect(selectPath).toHaveBeenCalledWith(diffFile.newPath, tabId)
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe(diffFile.newPath)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.managingWorktrees).toBe(true)
  })

  it('restores a saved file after a renewed commit diff fails and a retry validates it', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const alternateFile = { ...diffFile, oldPath: ALTERNATE_FILE_PATH, newPath: ALTERNATE_FILE_PATH }
    const diffFailure: IpcError = { code: 'diff', message: 'Diff temporarily unavailable' }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit],
      selectedSha: childCommit.sha, selectedPath: ALTERNATE_FILE_PATH })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, commitGraph: [childCommit] })
      return { status: 'ready' }
    })
    const listDiffFiles = vi.spyOn(commands, 'listDiffFiles')
      .mockResolvedValueOnce({ status: 'error', error: diffFailure })
      .mockResolvedValueOnce({ status: 'ok', data: [diffFile, alternateFile] })
    const getDiffFile = vi.spyOn(commands, 'getDiffFile').mockImplementation(async (_repo, _target, path) => ({
      status: 'ok', data: path === ALTERNATE_FILE_PATH ? alternateFile : diffFile,
    }))

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBeNull()
    expect(repository.commitDiffFileSummaries).toHaveLength(0)
    expect(repository.commitDiffLoadState).toBe('error')
    expect(repository.commitDiffError).toEqual(diffFailure)

    await repository.retryCommitDiff(tabId)

    expect(listDiffFiles).toHaveBeenCalledTimes(2)
    expect(repository.commitDiffLoadState).toBe('ready')
    expect(repository.selectedPath).toBe(ALTERNATE_FILE_PATH)
    await vi.waitFor(() => expect(getDiffFile).toHaveBeenCalledTimes(1))
    expect(repository.commitDiffFiles).toEqual([alternateFile])
    expect(getDiffFile).toHaveBeenCalledWith(SLOW_REPO,
      { kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha }, ALTERNATE_FILE_PATH,
      expect.objectContaining({ queryKey: expect.stringContaining('repository-diff:'), sequence: expect.any(Number) }))
  })

  it.each([
    { renewedFiles: ['first.ts', ALTERNATE_FILE_PATH], expectedPath: ALTERNATE_FILE_PATH },
    { renewedFiles: ['first.ts'], expectedPath: 'first.ts' },
  ])('validates a saved working file against the renewed diff $renewedFiles', async ({ renewedFiles, expectedPath }) => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', workingDiffPath: ALTERNATE_FILE_PATH })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        workingDiffPath: null, diffFileSummaries: [], diffFiles: [] })
      return { status: 'ready' }
    })
    const files = renewedFiles.map(path => ({ oldPath: path, newPath: path, status: 'modified' as const }))
    const listDiffFiles = vi.spyOn(commands, 'listDiffFiles').mockResolvedValue({ status: 'ok', data: files })
    vi.spyOn(commands, 'getDiffFile').mockImplementation(async (_repo, _target, path) => ({
      status: 'ok', data: { ...diffFile, oldPath: path, newPath: path, status: 'modified' },
    }))

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })

    await vi.waitFor(() => expect(listDiffFiles).toHaveBeenCalledWith(SLOW_REPO,
      repository.resolveTab(tabId)?.state.diffTarget,
      expect.objectContaining({ queryKey: expect.stringContaining('repository-diff:'), sequence: expect.any(Number) })))
    await vi.waitFor(() => expect(repository.diffLoadState).toBe('ready'))
    expect(repository.diffFileSummaries.map(file => file.newPath)).toEqual(renewedFiles)
    expect(repository.workingDiffPath).toBe(expectedPath)
    await vi.waitFor(() => expect(repository.diffFiles[0]?.newPath).toBe(expectedPath))
    expect(repository.diffError).toBeNull()
  })

  it('preserves a newer file choice while the restored commit diff is loading', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const alternateFile = { ...diffFile, oldPath: ALTERNATE_FILE_PATH, newPath: ALTERNATE_FILE_PATH }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit],
      selectedSha: childCommit.sha, selectedPath: diffFile.newPath })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, commitGraph: [childCommit] })
      return { status: 'ready' }
    })
    const pendingDiff: { resolve: (() => void) | null } = { resolve: null }
    vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, selectedPath: diffFile.newPath,
        commitDiffFileSummaries: [diffFile, alternateFile] })
      await new Promise<void>(resolve => { pendingDiff.resolve = resolve })
    })
    vi.spyOn(repository, 'hydrateDiffFile').mockResolvedValue(undefined)
    const selectPath = vi.spyOn(repository, 'selectPath')

    const opening = useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })
    await vi.waitFor(() => expect(repository.selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId))
    await repository.selectPath(ALTERNATE_FILE_PATH, tabId)
    const finishDiff = pendingDiff.resolve
    if (finishDiff === null) throw new Error('The commit diff must be pending')
    finishDiff()
    expect(await opening).toEqual({ status: 'opened' })

    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe(ALTERNATE_FILE_PATH)
    expect(selectPath).toHaveBeenCalledTimes(1)
  })

  it('restores validated selections and the worktree view when renewing a failed grant', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: diffFile.newPath, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 48, diffScrollLeft: 12,
    }
    repository.$patch({
      repoPath: SLOW_REPO, loadState: 'error', selectedSha: childCommit.sha,
      selectedPath: diffFile.newPath, historySelection,
    })
    const shell = useShellStore()
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({
        repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, historySelection: null, commitGraph: [childCommit, rootCommit],
      })
      return { status: 'ready' }
    })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, commitDiffFileSummaries: [diffFile] })
    })
    const selectPath = vi.spyOn(repository, 'selectPath').mockImplementation(async path => {
      repository.selectedPath = path
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId)
    expect(selectPath).toHaveBeenCalledWith(diffFile.newPath, tabId)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.managingWorktrees).toBe(true)
  })

  it('retains commit, file and history selections through a failed grant reload and restores them on retry', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: diffFile.newPath, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 48, diffScrollLeft: 12,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit, rootCommit],
      selectedSha: childCommit.sha, selectedPath: diffFile.newPath, historySelection })
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Grant expired' }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      const first = load.mock.calls.length === 1
      repository.$patch({ repoPath: path, loadState: first ? 'error' : 'ready', error: first ? refusal : null,
        loadGeneration: repository.loadGeneration + 1, selectedSha: null, selectedPath: null,
        historySelection: null, commitGraph: first ? [] : [childCommit, rootCommit] })
      return first ? { status: 'unavailable', error: refusal } : { status: 'ready' }
    })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, commitDiffFileSummaries: [diffFile] })
    })
    const selectPath = vi.spyOn(repository, 'selectPath').mockImplementation(async path => {
      repository.selectedPath = path
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'unavailable', error: refusal })
    expect(repository.selectedSha).toBeNull()
    expect(repository.selectedPath).toBeNull()
    expect(repository.historySelection).toBeNull()
    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })

    expect(load).toHaveBeenCalledTimes(2)
    expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId)
    expect(selectPath).toHaveBeenCalledWith(diffFile.newPath, tabId)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
  })

  it('validates and restores selected and saved commits outside the renewed graph window through the index', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: diffFile.newPath, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 48, diffScrollLeft: 12,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', selectedSha: childCommit.sha,
      selectedPath: diffFile.newPath, historySelection, commitGraph: [childCommit, rootCommit] })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, historySelection: null, commitGraph: [], indexedCommits: [] })
      return { status: 'ready' }
    })
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({
      status: 'ok', data: { snapshot: 'renewed-index', refs: [], indexedCount: 2, totalCount: 2, isComplete: true },
    })
    const position = vi.spyOn(commands, 'getCommitPosition').mockImplementation(async (_path, _snapshot, sha) => ({
      status: 'ok', data: sha === rootCommit.sha ? 0 : sha === childCommit.sha ? 1 : null,
    }))
    const range = vi.spyOn(commands, 'getCommitRange').mockImplementation(async (_path, { snapshot, start }) => ({
      status: 'ok', data: { snapshot, start, nodes: [start === 0 ? rootCommit : childCommit], layout: [],
        indexedCount: 2, isComplete: true, layoutPending: false },
    }))
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, commitDiffFileSummaries: [diffFile] })
    })
    const selectPath = vi.spyOn(repository, 'selectPath').mockImplementation(async path => {
      repository.selectedPath = path
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(repository.historySelection?.sha).toBe(rootCommit.sha))
    expect(status).toHaveBeenCalledOnce()
    expect(position).toHaveBeenCalledWith(SLOW_REPO, 'renewed-index', rootCommit.sha)
    expect(position).toHaveBeenCalledWith(SLOW_REPO, 'renewed-index', childCommit.sha)
    expect(range).toHaveBeenCalledTimes(2)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration, node: rootCommit })
    expect(repository.indexedCommits.some(node => node.sha === childCommit.sha)).toBe(true)
    expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId)
    expect(selectPath).toHaveBeenCalledWith(diffFile.newPath, tabId)
  })

  it('settles grant reopening while an off-window selected commit waits for indexing', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', selectedSha: childCommit.sha,
      commitGraph: [childCommit] })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, commitGraph: [] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, start: 0, nodes: [childCommit], layout: [], indexedCount: 1,
      isComplete: true, layoutPending: false,
    } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })
    const settled = vi.fn()
    const opening = useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })
    void opening.then(settled)
    await vi.waitFor(() => expect(status).toHaveBeenCalledOnce())
    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The index status request must be pending')
    try {
      await vi.waitFor(() => expect(settled).toHaveBeenCalledWith({ status: 'opened' }))
      expect(selectCommit).not.toHaveBeenCalled()
    } finally {
      finishStatus({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true } })
    }
    expect(await opening).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId))
    expect(repository.selectedSha).toBe(childCommit.sha)
  })

  it('reloads a new grant during selection restoration and carries the saved selection forward', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: diffFile.newPath, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 48, diffScrollLeft: 12,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', selectedSha: childCommit.sha,
      selectedPath: diffFile.newPath, historySelection, commitGraph: [childCommit, rootCommit] })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, historySelection: null,
        commitGraph: load.mock.calls.length === 1 ? [] : [childCommit, rootCommit] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))
    vi.spyOn(commands, 'getCommitPosition').mockImplementation(async (_path, _snapshot, sha) => ({
      status: 'ok', data: sha === childCommit.sha ? 0 : 1,
    }))
    vi.spyOn(commands, 'getCommitRange').mockImplementation(async (_path, { snapshot, start }) => ({
      status: 'ok', data: { snapshot, start, nodes: [start === 0 ? childCommit : rootCommit], layout: [],
        indexedCount: 2, isComplete: true, layoutPending: false },
    }))
    vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, commitDiffFileSummaries: [diffFile] })
    })
    vi.spyOn(repository, 'selectPath').mockImplementation(async path => {
      repository.selectedPath = path
    })
    const navigation = useRepositoryNavigation()

    const opening = navigation.openPath(SLOW_REPO, null, { reloadGranted: true })
    await vi.waitFor(() => expect(status).toHaveBeenCalledOnce())
    expect(await navigation.openPath(SLOW_REPO)).toEqual({ status: 'opened' })
    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })
    expect(load).toHaveBeenCalledTimes(2)
    expect(repository.commitGraph).toEqual([childCommit, rootCommit])
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe(diffFile.newPath)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The index status request must be pending')
    finishStatus({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 2, totalCount: 2, isComplete: true } })
    expect(await opening).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(repository.historySelection?.sha).toBe(rootCommit.sha))

    expect(load).toHaveBeenCalledWith(SLOW_REPO, tabId, true)
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe(diffFile.newPath)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
  })

  it('uses the user commit choice on a second renewal while an old lookup is pending', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', selectedSha: childCommit.sha,
      commitGraph: [childCommit, rootCommit] })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, commitGraph: [rootCommit], indexedCommits: [] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    const range = vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, start: 0, nodes: [childCommit], layout: [], indexedCount: 1,
      isComplete: true, layoutPending: false,
    } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })
    const navigation = useRepositoryNavigation()

    const first = navigation.openPath(SLOW_REPO, null, { reloadGranted: true })
    await vi.waitFor(() => expect(commands.getCommitIndexStatus).toHaveBeenCalledOnce())
    await repository.selectCommit(rootCommit.sha, tabId)
    expect(await navigation.openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The old index lookup must be pending')
    finishStatus({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true } })
    expect(await first).toEqual({ status: 'opened' })

    expect(load).toHaveBeenCalledTimes(2)
    expect(selectCommit).toHaveBeenCalledTimes(2)
    expect(selectCommit).toHaveBeenLastCalledWith(rootCommit.sha, tabId)
    expect(repository.selectedSha).toBe(rootCommit.sha)
    expect(range).not.toHaveBeenCalled()
  })

  it('drops a malformed off-window commit during grant renewal', async () => {
    useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', selectedSha: childCommit.sha,
      commitGraph: [childCommit] })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, commitGraph: [], indexedCommits: [] })
      return { status: 'ready' }
    })
    vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true,
    } })
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, start: 0,
      nodes: [{ sha: childCommit.sha, parents: childCommit.parents } as typeof childCommit],
      layout: [], indexedCount: 1, isComplete: true, layoutPending: false,
    } })
    const selectCommit = vi.spyOn(repository, 'selectCommit')

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(repository.commitIndexError?.code).toBe('validation'))
    expect(repository.selectedSha).toBeNull()
    expect(repository.indexedCommits).toHaveLength(0)
    expect(selectCommit).not.toHaveBeenCalled()
  })

  it('reloads a new grant while an off-window history restoration remains pending', async () => {
    useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: null, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', selectedSha: childCommit.sha,
      historySelection, commitGraph: [childCommit, rootCommit] })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, historySelection: null,
        commitGraph: load.mock.calls.length === 1 ? [childCommit] : [childCommit, rootCommit] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, start: 0, nodes: [rootCommit], layout: [],
      indexedCount: 2, isComplete: true, layoutPending: false,
    } })
    vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(status).toHaveBeenCalledOnce())
    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })
    expect(load).toHaveBeenCalledTimes(2)
    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The index status request must be pending')
    finishStatus({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 2, totalCount: 2, isComplete: true } })

    await vi.waitFor(() => expect(repository.historySelection?.sha).toBe(rootCommit.sha))
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
  })

  it('allows a new grant reload if the repository becomes unavailable during history restoration', async () => {
    useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: null, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', historySelection, commitGraph: [rootCommit] })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        historySelection: null, commitGraph: load.mock.calls.length === 1 ? [] : [rootCommit] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(status).toHaveBeenCalledOnce())
    repository.loadState = 'error'
    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })
    expect(load).toHaveBeenCalledTimes(2)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })

    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The index status request must be pending')
    finishStatus({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true } })
    await vi.waitFor(() => expect(repository.historySelection?.sha).toBe(rootCommit.sha))
  })

  it('restores saved history to its own tab when another tab becomes active during index lookup', async () => {
    const workspace = useWorkspaceStore()
    const first = workspace.openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: null, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [rootCommit], historySelection })
    const second = workspace.openRepositoryTab(SECOND_REPO)
    const other = repository.resolveTab(second)
    if (other === null) throw new Error('The second repository must own a tab')
    other.state.repoPath = SECOND_REPO
    other.state.loadState = 'ready'
    other.state.selectedSha = childCommit.sha
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        historySelection: null, commitGraph: [] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: 'renewed-index', start: 0, nodes: [rootCommit], layout: [],
      indexedCount: 1, isComplete: true, layoutPending: false,
    } })
    const navigation = useRepositoryNavigation()

    const opening = navigation.openPath(SLOW_REPO, null, { reloadGranted: true })
    await vi.waitFor(() => expect(status).toHaveBeenCalledOnce())
    expect(navigation.activateTab(second)).toBe(true)
    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The index status request must be pending')
    finishStatus({ status: 'ok', data: { snapshot: 'renewed-index', refs: [], indexedCount: 1, totalCount: 1, isComplete: true } })
    expect(await opening).toEqual({ status: 'opened' })

    await vi.waitFor(() => expect(repository.resolveTab(first)?.state.historySelection?.sha).toBe(rootCommit.sha))

    expect(repository.resolveTab(first)?.state.historySelection).toEqual({
      ...historySelection, loadGeneration: repository.resolveTab(first)?.handles.loadGeneration,
    })
    expect(repository.resolveTab(second)?.state.historySelection).toBeNull()
    expect(repository.resolveTab(second)?.state.selectedSha).toBe(childCommit.sha)
  })

  it.each([
    { choice: 'a newly selected commit', clear: false, expectedSha: rootCommit.sha },
    { choice: 'a return to uncommitted', clear: true, expectedSha: null },
  ])('preserves $choice while the saved commit index lookup is pending', async ({ clear, expectedSha }) => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: childCommit.sha,
      path: null, node: childCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit],
      selectedSha: childCommit.sha, historySelection })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, historySelection: null, commitGraph: [rootCommit] })
      return { status: 'ready' }
    })
    const pendingStatus: { resolve: ((value: Awaited<ReturnType<typeof commands.getCommitIndexStatus>>) => void) | null } = { resolve: null }
    const status = vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(() => new Promise(resolve => {
      pendingStatus.resolve = resolve
    }))
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: 'renewed-index', start: 0, nodes: [childCommit], layout: [],
      indexedCount: 1, isComplete: true, layoutPending: false,
    } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })

    const opening = useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })
    await vi.waitFor(() => expect(status).toHaveBeenCalledOnce())
    await repository.selectCommit(rootCommit.sha, tabId)
    if (clear) repository.selectUncommitted(tabId)
    const finishStatus = pendingStatus.resolve
    if (finishStatus === null) throw new Error('The index status request must be pending')
    finishStatus({ status: 'ok', data: { snapshot: 'renewed-index', refs: [], indexedCount: 1, totalCount: 1, isComplete: true } })
    expect(await opening).toEqual({ status: 'opened' })

    expect(selectCommit).toHaveBeenCalledTimes(1)
    expect(repository.selectedSha).toBe(expectedSha)
    expect(repository.historySelection).toBeNull()
  })

  it('keeps an explicit return to working changes while a renewed repository load is pending', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit], selectedSha: childCommit.sha })
    let finishLoad!: () => void
    let pendingLoad = true
    vi.spyOn(repository, 'loadRepository').mockImplementation(path => {
      repository.$patch({ repoPath: path, loadState: 'loading', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, commitGraph: [] })
      if (!pendingLoad) {
        repository.$patch({ loadState: 'ready' })
        return Promise.resolve({ status: 'ready' as const })
      }
      pendingLoad = false
      return new Promise<{ status: 'ready' }>(resolve => {
        finishLoad = () => {
          repository.$patch({ loadState: 'ready' })
          resolve({ status: 'ready' })
        }
      })
    })
    const indexStatus = vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true,
    } })
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    vi.spyOn(commands, 'getCommitRange').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, start: 0, nodes: [childCommit], layout: [],
      indexedCount: 1, isComplete: true, layoutPending: false,
    } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })

    const navigation = useRepositoryNavigation()
    const opening = navigation.openPath(SLOW_REPO, null, { reloadGranted: true })
    expect(repository.selectedSha).toBeNull()
    repository.selectUncommitted(tabId)
    finishLoad()
    expect(await opening).toEqual({ status: 'opened' })
    await flushPromises()
    expect(await navigation.openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await flushPromises()

    expect(indexStatus).not.toHaveBeenCalled()
    expect(selectCommit).not.toHaveBeenCalled()
    expect(repository.selectedSha).toBeNull()
  })

  it('restores the current commit and settles opening while saved history remains unindexed', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: null, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit, rootCommit],
      selectedSha: childCommit.sha, historySelection })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, historySelection: null, commitGraph: [childCommit] })
      return { status: 'ready' }
    })
    vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 2, isComplete: false,
    } })
    const position = vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: null })
    vi.spyOn(commands, 'getCommitIndexProgress').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 2, isComplete: false,
    } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })

    const opening = useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })
    await vi.waitFor(() => expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId))

    expect(await opening).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(position).toHaveBeenCalledWith(SLOW_REPO, INDEX_SNAPSHOT, rootCommit.sha))
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.historySelection).toBeNull()
    repository.selectUncommitted(tabId)
  })

  it('retries saved commits outside the graph window as the renewed index grows', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const historySelection = {
      repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: rootCommit.sha,
      path: null, node: rootCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
    }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit, rootCommit],
      selectedSha: childCommit.sha, historySelection })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, historySelection: null, commitGraph: [], indexedCommits: [] })
      return { status: 'ready' }
    })
    vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({ status: 'ok', data: {
      snapshot: 'renewed-index', refs: [], indexedCount: 1, totalCount: 2, isComplete: false,
    } })
    let complete = false
    const progress = vi.spyOn(commands, 'getCommitIndexProgress').mockImplementation(async () => {
      complete = true
      return { status: 'ok', data: { snapshot: 'renewed-index', refs: [], indexedCount: 2, totalCount: 2, isComplete: true } }
    })
    const position = vi.spyOn(commands, 'getCommitPosition').mockImplementation(async (_path, _snapshot, sha) => {
      if (!complete) return { status: 'ok', data: null }
      return { status: 'ok', data: sha === rootCommit.sha ? 0 : 1 }
    })
    vi.spyOn(commands, 'getCommitRange').mockImplementation(async (_path, { snapshot, start }) => ({
      status: 'ok', data: { snapshot, start, nodes: [start === 0 ? rootCommit : childCommit], layout: [],
        indexedCount: 2, isComplete: true, layoutPending: false },
    }))
    vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })

    await vi.waitFor(() => expect(repository.historySelection?.sha).toBe(rootCommit.sha))

    expect(progress).toHaveBeenCalledWith(SLOW_REPO, 'renewed-index')
    expect(position).toHaveBeenCalledWith(SLOW_REPO, 'renewed-index', rootCommit.sha)
    expect(position).toHaveBeenCalledWith(SLOW_REPO, 'renewed-index', childCommit.sha)
    expect(repository.historySelection).toEqual({ ...historySelection, loadGeneration: repository.loadGeneration })
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.indexedCommits.some(node => node.sha === childCommit.sha)).toBe(true)
    expect(repository.selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId)
  })

  it.each(['ready', 'error'] as const)('drops selections absent from the renewed repository after a %s tab state', async loadState => {
    useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({
      repoPath: SLOW_REPO, loadState, commitGraph: [childCommit],
      selectedSha: childCommit.sha, selectedPath: diffFile.newPath,
      historySelection: {
        repoPath: SLOW_REPO, loadGeneration: repository.loadGeneration, sha: childCommit.sha,
        path: diffFile.newPath, node: childCommit, graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      },
    })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({
        repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, historySelection: null, commitGraph: [rootCommit],
      })
      return { status: 'ready' }
    })
    const selectCommit = vi.spyOn(repository, 'selectCommit')
    vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({
      status: 'ok', data: { snapshot: 'renewed-index', refs: [], indexedCount: 1, totalCount: 1, isComplete: true },
    })
    const position = vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: null })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })

    await vi.waitFor(() => expect(position).toHaveBeenCalledWith(SLOW_REPO, 'renewed-index', childCommit.sha))
    expect(selectCommit).not.toHaveBeenCalled()
    expect(repository.selectedSha).toBeNull()
    expect(repository.selectedPath).toBeNull()
    expect(repository.historySelection).toBeNull()
    expect(repository.commitIndexError).toBeNull()
  })

  it.each(['status', 'position', 'range', 'rejection'] as const)(
    'surfaces a %s index lookup failure after reload instead of treating the saved commit as absent',
    async failure => {
      useWorkspaceStore().openRepositoryTab(SLOW_REPO)
      const repository = useRepositoryStore()
      const indexError: IpcError = { code: 'git', message: 'Index lookup failed' }
      repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit],
        selectedSha: childCommit.sha })
      vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
        repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
          selectedSha: null, commitGraph: [] })
        return { status: 'ready' }
      })
      vi.spyOn(commands, 'getCommitIndexStatus').mockImplementation(async () => failure === 'status'
        ? { status: 'error', error: indexError }
        : { status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true } })
      vi.spyOn(commands, 'getCommitPosition').mockImplementation(async () => {
        if (failure === 'rejection') throw new Error(indexError.message)
        return failure === 'position' ? { status: 'error', error: indexError } : { status: 'ok', data: 0 }
      })
      vi.spyOn(commands, 'getCommitRange').mockImplementation(async () => failure === 'range'
        ? { status: 'error', error: indexError }
        : { status: 'ok', data: { snapshot: INDEX_SNAPSHOT, start: 0, nodes: [childCommit], layout: [],
          indexedCount: 1, isComplete: true, layoutPending: false } })

      expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })

      await vi.waitFor(() => expect(repository.commitIndexError).toEqual(failure === 'rejection'
        ? { code: 'ipc', message: indexError.message } : indexError))
      expect(repository.selectedSha).toBeNull()
    },
  )

  it('retries a saved commit after a transient index lookup failure on grant renewal', async () => {
    const tabId = useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const indexError: IpcError = { code: 'git', message: 'Index lookup failed' }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit], selectedSha: childCommit.sha })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, commitGraph: [], commitIndexError: null })
      return { status: 'ready' }
    })
    vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({
      status: 'ok', data: { snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true },
    })
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    const range = vi.spyOn(commands, 'getCommitRange')
      .mockResolvedValueOnce({ status: 'error', error: indexError })
      .mockResolvedValueOnce({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, start: 0,
        nodes: [childCommit], layout: [], indexedCount: 1, isComplete: true, layoutPending: false } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(repository.commitIndexError).toEqual(indexError))
    expect(repository.selectedSha).toBeNull()

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId))
    expect(load).toHaveBeenCalledTimes(2)
    expect(range).toHaveBeenCalledTimes(2)
    expect(range).toHaveBeenCalledWith(SLOW_REPO, { snapshot: INDEX_SNAPSHOT, start: 0, count: 1, pinnedSha: null })
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.commitIndexError).toBeNull()
  })

  it('retains a failed index lookup selection through ready tab activation before grant renewal', async () => {
    const workspace = useWorkspaceStore()
    const tabId = workspace.openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    const indexError: IpcError = { code: 'git', message: 'Index lookup failed' }
    repository.$patch({ repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit], selectedSha: childCommit.sha })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({ repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, commitGraph: [], commitIndexError: null })
      return { status: 'ready' }
    })
    vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({ status: 'ok', data: {
      snapshot: INDEX_SNAPSHOT, refs: [], indexedCount: 1, totalCount: 1, isComplete: true,
    } })
    vi.spyOn(commands, 'getCommitPosition').mockResolvedValue({ status: 'ok', data: 0 })
    const range = vi.spyOn(commands, 'getCommitRange')
      .mockResolvedValueOnce({ status: 'error', error: indexError })
      .mockResolvedValueOnce({ status: 'ok', data: { snapshot: INDEX_SNAPSHOT, start: 0,
        nodes: [childCommit], layout: [], indexedCount: 1, isComplete: true, layoutPending: false } })
    const selectCommit = vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.selectedSha = sha
    })
    const navigation = useRepositoryNavigation()

    expect(await navigation.openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(repository.commitIndexError).toEqual(indexError))
    workspace.openRepositoryTab(SECOND_REPO)
    expect(navigation.activateTab(tabId)).toBe(true)
    expect(await navigation.openPath(SLOW_REPO)).toEqual({ status: 'opened' })
    expect(load).toHaveBeenCalledTimes(1)
    expect(repository.selectedSha).toBeNull()

    expect(await navigation.openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })
    await vi.waitFor(() => expect(selectCommit).toHaveBeenCalledWith(childCommit.sha, tabId))
    expect(load).toHaveBeenCalledTimes(2)
    expect(range).toHaveBeenCalledTimes(2)
    expect(repository.selectedSha).toBe(childCommit.sha)
  })

  it('keeps the commit but drops a selected file missing after grant renewal', async () => {
    useWorkspaceStore().openRepositoryTab(SLOW_REPO)
    const repository = useRepositoryStore()
    repository.$patch({
      repoPath: SLOW_REPO, loadState: 'ready', commitGraph: [childCommit],
      selectedSha: childCommit.sha, selectedPath: 'removed.ts',
    })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async path => {
      repository.$patch({
        repoPath: path, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        selectedSha: null, selectedPath: null, commitGraph: [childCommit],
      })
      return { status: 'ready' }
    })
    vi.spyOn(repository, 'selectCommit').mockImplementation(async sha => {
      repository.$patch({ selectedSha: sha, selectedPath: diffFile.newPath, commitDiffFileSummaries: [diffFile] })
    })
    const selectPath = vi.spyOn(repository, 'selectPath')

    expect(await useRepositoryNavigation().openPath(SLOW_REPO, null, { reloadGranted: true })).toEqual({ status: 'opened' })

    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe(diffFile.newPath)
    expect(selectPath).not.toHaveBeenCalled()
  })

  it('loads a different exact path and resets repository-specific tools', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/old', loadState: 'ready' })
    const shell = useShellStore()
    shell.repositorySurface = 'conflicts'
    shell.managingWorktrees = true
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

    await useRepositoryNavigation().openPath('/new repo ')

    expect(load).toHaveBeenCalledTimes(1)
    const opened = useWorkspaceStore().repositoryTabFor('/new repo ')
    expect(opened).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/new repo ', opened?.id)
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
  })

  it('refuses a competing load of the tab that is already loading', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(() => {
      repository.$patch({ repoPath: SLOW_REPO, loadState: 'loading' })
      return new Promise<{ status: 'unavailable'; error: null }>((resolve) => {
        complete = () => resolve({ status: 'unavailable', error: null })
      })
    })
    const navigation = useRepositoryNavigation()

    const pending = navigation.openPath(SLOW_REPO)
    await navigation.openPath(SLOW_REPO)

    expect(workspace.tabCount).toBe(1)
    expect(load).toHaveBeenCalledTimes(1)
    complete()
    await pending
  })

  it('opens and loads a different repository while another tab is still loading', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation((path) => {
      if (path !== SLOW_REPO) {
        repository.$patch({ repoPath: path, loadState: 'ready' })
        return Promise.resolve({ status: 'ready' as const })
      }
      repository.$patch({ repoPath: path, loadState: 'loading' })
      return new Promise<{ status: 'unavailable'; error: null }>((resolve) => {
        complete = () => resolve({ status: 'unavailable', error: null })
      })
    })
    const navigation = useRepositoryNavigation()

    const pending = navigation.openPath(SLOW_REPO)
    const slowTab = workspace.activeTabId
    await navigation.openPath(SECOND_REPO)
    const opened = workspace.repositoryTabFor(SECOND_REPO)

    if (slowTab === null || opened === null) throw new Error('Both repositories must own a tab')
    expect(workspace.tabCount).toBe(2)
    expect(opened.id).not.toBe(slowTab)
    expect(load).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenLastCalledWith(SECOND_REPO, opened.id)
    expect(workspace.activeTabId).toBe(opened.id)
    expect(repository.repoPath).toBe(SECOND_REPO)
    expect(shell.activeView).toBe('repository')
    expect(navigation.activateTab(slowTab)).toBe(true)
    expect(repository.repoPath).toBe(SLOW_REPO)
    complete()
    await pending
  })

  it('retries a failed current path and retains the error surface on failure', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/missing', loadState: 'error', error: { code: 'repo', message: 'Repository unavailable' } })
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({
      status: 'unavailable', error: { code: 'repo', message: 'Repository unavailable' },
    })
    const result = await useRepositoryNavigation().openPath('/missing')
    expect(result).toEqual({ status: 'unavailable', error: { code: 'repo', message: 'Repository unavailable' } })
    expect(load).toHaveBeenCalledTimes(1)
    const retried = useWorkspaceStore().repositoryTabFor('/missing')
    expect(retried).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/missing', retried?.id)
    expect(repository.loadState).toBe('error')
    expect(repository.error?.message).toBe('Repository unavailable')
    expect(useShellStore().activeView).toBe('repository')
  })

  it('does not redirect back when a user leaves during an outstanding load', async () => {
    const repository = useRepositoryStore()
    let complete: () => void = () => { throw new Error('Load not started') }
    vi.spyOn(repository, 'loadRepository').mockImplementation(() => new Promise<{ status: 'unavailable'; error: null }>((resolve) => {
      complete = () => resolve({ status: 'unavailable', error: null })
    }))
    const pending = useRepositoryNavigation().openPath('/repo')
    const shell = useShellStore()
    shell.activeView = 'pullRequests'
    complete()
    await pending
    expect(shell.activeView).toBe('pullRequests')
  })

  it('opens one tab per path and re-activates an open tab instead of reloading it', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
      return { status: 'ready' }
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/first')
    await navigation.openPath('/second')
    await navigation.openPath('/first')

    expect(workspace.tabCount).toBe(2)
    expect(workspace.tabs.length).toBeGreaterThan(1)
    expect(new Set(workspace.tabs.map((tab) => tab.repoPath)).size).toBe(workspace.tabCount)
    expect(load).toHaveBeenCalledTimes(2)
    expect(repository.repoPath).toBe('/first')
    expect(repository.activeTabId).toBe(workspace.activeTabId)
  })

  it('discards the closed tab and follows the workspace successor', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
      return { status: 'ready' }
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/first')
    const closing = workspace.activeTabId
    await navigation.openPath('/second')
    if (closing === null) throw new Error('The first tab must be registered')

    expect(workspace.tabCount).toBe(2)
    expect(navigation.closeTab(closing)).toBe(workspace.activeTabId)
    expect(workspace.tabCount).toBe(1)
    expect(repository.tabStates[closing]).toBeUndefined()
    expect(repository.repoPath).toBe('/second')
  })

  it('retains repository open errors when their tab closes', async () => {
    const navigation = useRepositoryNavigation()
    const workspace = useWorkspaceStore()
    const toasts = useToastStore()
    const tab = workspace.openRepositoryTab('/ungranted')
    toasts.show({ key: 'worktree-open:/ungranted', kind: 'error', message: 'Repository is not open in this session.' })
    navigation.closeTab(tab)
    expect(toasts.items.map(toast => toast.key)).toEqual(['worktree-open:/ungranted'])
  })

  it('retains both repository history index errors after one tab closes', () => {
    const navigation = useRepositoryNavigation()
    const workspace = useWorkspaceStore()
    const toasts = useToastStore()
    const closing = workspace.openRepositoryTab('/ungranted')
    workspace.openRepositoryTab('/granted')
    toasts.show({ key: 'history-index:/ungranted', kind: 'error', message: 'Repository is not open in this session.' })
    toasts.show({ key: 'history-index:/granted', kind: 'error', message: 'Index request failed.' })

    navigation.closeTab(closing)

    expect(toasts.items.map(toast => toast.key)).toEqual(['history-index:/ungranted', 'history-index:/granted'])
  })

  it('brings the repository view forward when activating a tab from another view', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
      return { status: 'ready' }
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/first')
    const firstTab = workspace.activeTabId
    await navigation.openPath('/second')
    if (firstTab === null) throw new Error('The first tab must be registered')
    shell.activeView = 'pullRequests'

    expect(navigation.activateTab(firstTab)).toBe(true)

    expect(repository.repoPath).toBe('/first')
    expect(shell.activeView).toBe('repository')
  })

  it('returns the shell to the home view when closing the last remaining tab', async () => {
    const repository = useRepositoryStore()
    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
      return { status: 'ready' }
    })
    const navigation = useRepositoryNavigation()

    await navigation.openPath('/only')
    const only = workspace.activeTabId
    if (only === null) throw new Error('The only tab must be registered')
    shell.repositorySurface = 'rebase'
    shell.managingWorktrees = true

    const successor = navigation.closeTab(only)

    expect(successor).toBeNull()
    expect(workspace.tabCount).toBe(0)
    expect(shell.repositorySurface).toBe('graph')
    expect(shell.managingWorktrees).toBe(false)
    expect(shell.activeView).toBe('pullRequests')
  })
})

const PARENT_REPO = '/repos/parent'
const CHILD_REPO = '/repos/parent/vendor/child'
const parentView: RepositoryTabViewRecord = {
  surface: 'history', search: 'author:alice', graphReveal: { kind: 'commit', sha: 'chosen' },
  workingPath: 'selected.ts', workingRowKey: 'unstaged:selected.ts', diffClosed: false,
  explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerQuery: 'vendor',
  graphScrollAnchor: null, diffScrollTop: 120, diffScrollLeft: 40,
  explorerCollapsed: false, inspectorCollapsed: false, focused: true,
}

function readyNavigation() {
  const repository = useRepositoryStore()
  const workspace = useWorkspaceStore()
  vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
    repository.$patch({ repoPath: path, loadState: 'ready' })
    return { status: 'ready' }
  })
  return { repository, workspace, navigation: useRepositoryNavigation() }
}

describe('child repository tabs', () => {
  it('links a newly opened child to the tab that requested it', async () => {
    const { workspace, navigation } = readyNavigation()
    await navigation.openPath(PARENT_REPO)
    const parent = workspace.activeTabId
    if (parent === null) throw new Error('The parent repository must own a tab')

    await navigation.openPath(CHILD_REPO, parent)
    const child = workspace.activeTabId
    if (child === null) throw new Error('The child repository must own a tab')

    expect(workspace.tabCount).toBe(2)
    expect(child).not.toBe(parent)
    expect(workspace.parentTabFor(child)?.id).toBe(parent)
    expect(workspace.parentTabFor(parent)).toBeNull()
  })

  it('returns to the parent with its search, scroll and selection intact', async () => {
    const { repository, workspace, navigation } = readyNavigation()
    await navigation.openPath(PARENT_REPO)
    const parent = workspace.activeTabId
    if (parent === null) throw new Error('The parent repository must own a tab')
    repository.$patch({ selectedSha: 'commit', selectedPath: 'src/file.ts' })
    workspace.setRepositoryView(parent, { ...parentView })

    await navigation.openPath(CHILD_REPO, parent)
    const child = workspace.activeTabId
    if (child === null) throw new Error('The child repository must own a tab')
    expect(repository.repoPath).toBe(CHILD_REPO)

    expect(navigation.activateTab(parent)).toBe(true)
    expect(repository.repoPath).toBe(PARENT_REPO)
    expect(repository.selectedSha).toBe('commit')
    expect(repository.selectedPath).toBe('src/file.ts')
    expect(workspace.repositoryViewFor(parent)).toEqual(parentView)
    expect(workspace.parentTabFor(child)?.id).toBe(parent)
  })

  it('never backlinks an unrelated tab that became active while the child was opening', async () => {
    const { workspace, navigation } = readyNavigation()
    await navigation.openPath(PARENT_REPO)
    const parent = workspace.activeTabId
    await navigation.openPath(SECOND_REPO)
    const unrelated = workspace.activeTabId
    if (parent === null || unrelated === null) throw new Error('Both repositories must own a tab')

    await navigation.openPath(CHILD_REPO, parent)
    const child = workspace.activeTabId
    if (child === null) throw new Error('The child repository must own a tab')

    expect(workspace.parentTabFor(child)).toBeNull()
    expect(workspace.parentTabFor(unrelated)).toBeNull()
  })

  it('hands an already open child tab back to the parent that navigated to it', async () => {
    const { repository, workspace, navigation } = readyNavigation()
    await navigation.openPath(CHILD_REPO)
    const existing = workspace.activeTabId
    await navigation.openPath(PARENT_REPO)
    const parent = workspace.activeTabId
    if (existing === null || parent === null) throw new Error('Both repositories must own a tab')
    repository.$patch({ selectedSha: 'commit', selectedPath: 'src/file.ts' })
    workspace.setRepositoryView(parent, { ...parentView })

    await navigation.openPath(CHILD_REPO, parent)

    expect(workspace.tabCount).toBe(2)
    expect(workspace.activeTabId).toBe(existing)
    expect(workspace.parentTabFor(existing)?.id).toBe(parent)
    expect(navigation.activateTab(parent)).toBe(true)
    expect(repository.repoPath).toBe(PARENT_REPO)
    expect(repository.selectedSha).toBe('commit')
    expect(repository.selectedPath).toBe('src/file.ts')
    expect(workspace.repositoryViewFor(parent)).toEqual(parentView)
  })

  it('replaces an earlier origin only for the parent that is navigating now', async () => {
    const { workspace, navigation } = readyNavigation()
    await navigation.openPath(PARENT_REPO)
    const parent = workspace.activeTabId
    if (parent === null) throw new Error('The parent repository must own a tab')
    await navigation.openPath(CHILD_REPO, parent)
    const child = workspace.activeTabId
    await navigation.openPath(SECOND_REPO)
    const second = workspace.activeTabId
    if (child === null || second === null) throw new Error('Every repository must own a tab')
    expect(workspace.parentTabFor(child)?.id).toBe(parent)

    await navigation.openPath(CHILD_REPO, second)

    expect(workspace.tabCount).toBe(3)
    expect(workspace.parentTabFor(child)?.id).toBe(second)
  })

  it('refuses a backlink onto the navigating tab itself or one that would form a cycle', async () => {
    const { workspace, navigation } = readyNavigation()
    await navigation.openPath(CHILD_REPO)
    const child = workspace.activeTabId
    if (child === null) throw new Error('The child repository must own a tab')

    await navigation.openPath(CHILD_REPO, child)
    expect(workspace.parentTabFor(child)).toBeNull()

    await navigation.openPath(PARENT_REPO, child)
    const parent = workspace.activeTabId
    if (parent === null) throw new Error('The parent repository must own a tab')
    expect(workspace.parentTabFor(parent)?.id).toBe(child)

    await navigation.openPath(CHILD_REPO, parent)

    expect(workspace.tabCount).toBe(2)
    expect(workspace.parentTabFor(child)).toBeNull()
    expect(workspace.parentTabFor(parent)?.id).toBe(child)
  })

  it('drops the backlink when the parent tab is closed and leaves the child on its own repository', async () => {
    const { repository, workspace, navigation } = readyNavigation()
    await navigation.openPath(PARENT_REPO)
    const parent = workspace.activeTabId
    if (parent === null) throw new Error('The parent repository must own a tab')
    await navigation.openPath(CHILD_REPO, parent)
    const child = workspace.activeTabId
    if (child === null) throw new Error('The child repository must own a tab')

    expect(navigation.closeTab(parent)).toBe(child)
    expect(workspace.parentTabFor(child)).toBeNull()
    expect(workspace.activeTabId).toBe(child)
    expect(repository.repoPath).toBe(CHILD_REPO)
  })

  describe('openWorktree', () => {
    it('grants the linked worktree via getWorktreeState before opening its full path as a tab', async () => {
      const repository = useRepositoryStore()
      const workspace = useWorkspaceStore()
      const worktreeState = vi.spyOn(commands, 'getWorktreeState').mockResolvedValue({ status: 'ok', data: validWorktreeState() })
      const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

      const failure = await useRepositoryNavigation().openWorktree(PARENT_REPO_PATH, LINKED_WORKTREE_PATH)

      expect(failure).toBeNull()
      expect(worktreeState).toHaveBeenCalledWith(PARENT_REPO_PATH, LINKED_WORKTREE_PATH)
      const opened = workspace.repositoryTabFor(LINKED_WORKTREE_PATH)
      expect(opened).not.toBeNull()
      expect(load).toHaveBeenCalledWith(LINKED_WORKTREE_PATH, opened?.id)
    })

    it('never opens a tab when the backend refuses the grant', async () => {
      const workspace = useWorkspaceStore()
      const repository = useRepositoryStore()
      vi.spyOn(commands, 'getWorktreeState').mockResolvedValue({
        status: 'error',
        error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' },
      })
      const load = vi.spyOn(repository, 'loadRepository')

      const failure = await useRepositoryNavigation().openWorktree(PARENT_REPO_PATH, LINKED_WORKTREE_PATH)

      expect(failure?.message).toContain('not open in this session')
      expect(load).not.toHaveBeenCalled()
      expect(workspace.repositoryTabFor(LINKED_WORKTREE_PATH)).toBeNull()
    })

    it('never opens a tab when the IPC call throws', async () => {
      const workspace = useWorkspaceStore()
      const repository = useRepositoryStore()
      vi.spyOn(commands, 'getWorktreeState').mockRejectedValue(new Error('transport closed'))
      const load = vi.spyOn(repository, 'loadRepository')

      const failure = await useRepositoryNavigation().openWorktree(PARENT_REPO_PATH, LINKED_WORKTREE_PATH)

      expect(failure?.code).toBe('ipc')
      expect(load).not.toHaveBeenCalled()
      expect(workspace.repositoryTabFor(LINKED_WORKTREE_PATH)).toBeNull()
    })

    it('resolves remote parent worktree to catalog endpoint directly without getWorktreeState', async () => {
      const repository = useRepositoryStore()
      const workspace = useWorkspaceStore()
      const connections = useRemoteConnectionsStore()
      const REMOTE_PARENT = 'remote://16-session_a_1234567-incarnation_12345/grant_parent'
      const REMOTE_WT_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_wt'
      const REMOTE_WT_PATH = '/home/ada/worktree'
      const localTab = workspace.openRepositoryTab(REMOTE_WT_PATH)
      repository.$patch({ repoPath: REMOTE_WT_PATH, loadState: 'ready' })
      workspace.openRepositoryTab(REMOTE_PARENT)
      repository.$patch({ repoPath: REMOTE_PARENT, loadState: 'ready' })

      connections.$patch({
        connections: {
          [REMOTE_PARENT]: {
            endpoint: REMOTE_PARENT, host: 'box', user: 'ada', port: 22, path: '/home/ada/repo',
            label: 'repo', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
            daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
          },
          [REMOTE_WT_ENDPOINT]: {
            endpoint: REMOTE_WT_ENDPOINT, host: 'box', user: 'ada', port: 22, path: REMOTE_WT_PATH,
            label: 'wt', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
            daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
          },
        },
      })
      const worktreeState = vi.spyOn(commands, 'getWorktreeState')
      const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

      const failure = await useRepositoryNavigation().openWorktree(REMOTE_PARENT, REMOTE_WT_PATH)

      expect(failure).toBeNull()
      expect(worktreeState).not.toHaveBeenCalled()
      const opened = workspace.repositoryTabFor(REMOTE_WT_ENDPOINT)
      expect(opened).not.toBeNull()
      expect(load).toHaveBeenCalledOnce()
      expect(load).toHaveBeenCalledWith(REMOTE_WT_ENDPOINT, opened?.id)
      expect(workspace.activeTabId).toBe(opened?.id)
      expect(repository.resolveTab(localTab)?.state.repoPath).toBe(REMOTE_WT_PATH)
      expect(repository.resolveTab(localTab)?.state.loadState).toBe('ready')
    })

    it('refuses remote worktree when target is absent from catalog and does not affect open local tab', async () => {
      const repository = useRepositoryStore()
      const workspace = useWorkspaceStore()
      const connections = useRemoteConnectionsStore()
      const REMOTE_PARENT = 'remote://16-session_a_1234567-incarnation_12345/grant_parent'
      const SAME_SPELLED_PATH = '/repos/same-spelled'

      const localTabId = workspace.openRepositoryTab(SAME_SPELLED_PATH)
      repository.$patch({ repoPath: SAME_SPELLED_PATH, loadState: 'ready' })

      connections.$patch({
        connections: {
          [REMOTE_PARENT]: {
            endpoint: REMOTE_PARENT, host: 'box', user: 'ada', port: 22, path: '/home/ada/repo',
            label: 'repo', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
            daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
          },
        },
      })
      const worktreeState = vi.spyOn(commands, 'getWorktreeState')
      const load = vi.spyOn(repository, 'loadRepository')

      const failure = await useRepositoryNavigation().openWorktree(REMOTE_PARENT, SAME_SPELLED_PATH)

      expect(failure).toEqual({ code: 'worktree', message: WORKTREE_COPY.remoteMissing })
      expect(worktreeState).not.toHaveBeenCalled()
      expect(load).not.toHaveBeenCalled()
      expect(workspace.repositoryTabFor(SAME_SPELLED_PATH)?.id).toBe(localTabId)
      expect(workspace.tabCount).toBe(1)
    })
  })

  describe('openSubmodule', () => {
    it('opens local submodule workdir path directly', async () => {
      const repository = useRepositoryStore()
      const workspace = useWorkspaceStore()
      const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

      const failure = await useRepositoryNavigation().openSubmodule('/local/parent', '/local/parent/vendor/sub')

      expect(failure).toBeNull()
      const opened = workspace.repositoryTabFor('/local/parent/vendor/sub')
      expect(opened).not.toBeNull()
      expect(load).toHaveBeenCalledWith('/local/parent/vendor/sub', opened?.id)
    })

    it('resolves remote submodule workdir to catalog endpoint', async () => {
      const repository = useRepositoryStore()
      const workspace = useWorkspaceStore()
      const connections = useRemoteConnectionsStore()
      const REMOTE_PARENT = 'remote://16-session_a_1234567-incarnation_12345/grant_parent'
      const SUBMODULE_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_sub'
      const SUBMODULE_PATH = '/home/ada/repo/vendor/sub'

      connections.$patch({
        connections: {
          [REMOTE_PARENT]: {
            endpoint: REMOTE_PARENT, host: 'box', user: 'ada', port: 22, path: '/home/ada/repo',
            label: 'repo', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
            daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
          },
          [SUBMODULE_ENDPOINT]: {
            endpoint: SUBMODULE_ENDPOINT, host: 'box', user: 'ada', port: 22, path: SUBMODULE_PATH,
            label: 'sub', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
            daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
          },
        },
      })
      const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

      const failure = await useRepositoryNavigation().openSubmodule(REMOTE_PARENT, SUBMODULE_PATH)

      expect(failure).toBeNull()
      const opened = workspace.repositoryTabFor(SUBMODULE_ENDPOINT)
      expect(opened).not.toBeNull()
      expect(load).toHaveBeenCalledWith(SUBMODULE_ENDPOINT, opened?.id)
    })

    it('refuses ungranted remote submodule without affecting local tabs', async () => {
      const repository = useRepositoryStore()
      const workspace = useWorkspaceStore()
      const connections = useRemoteConnectionsStore()
      const REMOTE_PARENT = 'remote://16-session_a_1234567-incarnation_12345/grant_parent'
      const UNGRANTED_SUB = '/home/ada/repo/vendor/ungranted'

      connections.$patch({
        connections: {
          [REMOTE_PARENT]: {
            endpoint: REMOTE_PARENT, host: 'box', user: 'ada', port: 22, path: '/home/ada/repo',
            label: 'repo', sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
            daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
          },
        },
      })
      const load = vi.spyOn(repository, 'loadRepository')

      const failure = await useRepositoryNavigation().openSubmodule(REMOTE_PARENT, UNGRANTED_SUB)

      expect(failure).toEqual({ code: 'worktree', message: WORKTREE_COPY.remoteMissing })
      expect(load).not.toHaveBeenCalled()
      expect(workspace.repositoryTabFor(UNGRANTED_SUB)).toBeNull()
    })
  })
})
