import { installLazyFileResponses } from '@/stores/__tests__/lazyDiffFixtures'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFilePath } from '@/composables/useDiffStats'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { transientRetryDelayMs } from '@/utils/ipcError'
import type { DiffFile } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(), getDiffFile: vi.fn(), cancelJob: vi.fn(),
  issueJobSequence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRepositoryStore } = await import('@/stores/repository')

const REPO_PATH = '/Volumes/repos/next-git-gui'
const REPO_NAME = 'next-git-gui'
const SECOND_PATH = 'second.ts'
const secondFile: DiffFile = { ...diffFile, oldPath: SECOND_PATH, newPath: SECOND_PATH, status: 'modified' }
const firstPath = diffFilePath(diffFile)
if (firstPath === null) throw new Error('The diff fixture must carry a path')

const localBranch = makeBranch('main', childCommit.sha)
const remoteBranch = makeBranch('origin/main', childCommit.sha, 'remoteBranch')
const otherRemoteBranch = makeBranch('upstream/main', rootCommit.sha, 'remoteBranch')
const tagRef = makeBranch('v0.1.0', rootCommit.sha, 'tag')

function openStore() {
  const store = useRepositoryStore()
  store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], loadState: 'ready' })
  return store
}

let jobSequence = 0

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  localStorage.clear()
})
afterEach(() => vi.useRealTimers())

describe('repository store commit selection', () => {
  it('keeps a saturated commit diff loading without a Message beyond the old retry budget', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const store = openStore()
    store.registerTab('commit-diff-test')
    const saturated = { code: 'scheduler_saturated', message: 'scheduler saturated' }
    const saturatedResponses = TRANSIENT_READ_RETRY.attempts * 4
    for (let index = 0; index < saturatedResponses; index += 1) {
      commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: saturated })
    }
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [] })
    const loading = store.selectCommit(childCommit.sha)
    await flushPromises()
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    for (let attempt = 1; attempt <= saturatedResponses; attempt += 1) {
      expect(store.commitDiffLoadState).toBe('loading')
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'diff')).toHaveLength(1)
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      expect(commands.listDiffFiles).toHaveBeenCalledTimes(attempt + 1)
      expect(useMessagesStore().items).toHaveLength(0)
    }
    await loading
    const jobs = commands.listDiffFiles.mock.calls.map(([, , job]) => job.sequence)
    expect(new Set(jobs).size).toBe(saturatedResponses + 1)
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.commitDiffError).toBeNull()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('retries a failed historical list once while excluding concurrent or successful retries', async () => {
    const store = openStore()
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'List unavailable' } })
    await store.selectCommit(childCommit.sha)
    expect(store.commitDiffLoadState).toBe('error')
    let release!: () => void
    const pending = new Promise<void>(resolve => { release = resolve })
    commands.listDiffFiles.mockImplementation(async () => {
      await pending
      return { status: 'ok', data: [diffFile] }
    })
    const retry = store.retryCommitDiff()
    await store.retryCommitDiff()
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(2)
    expect(store.commitDiffLoadState).toBe('loading')
    release()
    await retry
    expect(store.commitDiffFileSummaries).toHaveLength(1)
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.commitDiffError).toBeNull()
    await store.retryCommitDiff()
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(2)
  })

  it('falls back to the first file when a saved path is absent from the retried commit diff', async () => {
    const store = openStore()
    const diffFailure = { code: 'diff' as const, message: 'List unavailable' }
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: diffFailure })
      .mockResolvedValueOnce({ status: 'ok', data: [diffFile, secondFile] })

    await store.selectCommit(childCommit.sha)
    store.retainCommitPathForRetry('removed.ts')
    expect(store.selectedPath).toBeNull()
    expect(store.commitDiffError).toEqual(diffFailure)

    await store.retryCommitDiff()

    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.selectedPath).toBe(firstPath)
    expect(store.pendingCommitPath).toBeNull()
    expect(commands.getDiffFile).toHaveBeenCalledWith(REPO_PATH,
      { kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha }, firstPath, expect.objectContaining({ queryKey: expect.any(String) }))
  })

  it('keeps the saved commit path while its retry runs as one background diff task', async () => {
    const store = openStore()
    const tasks = useBackgroundTasksStore()
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: { code: 'diff', message: 'List unavailable' } })
    await store.selectCommit(childCommit.sha)
    store.retainCommitPathForRetry(SECOND_PATH)
    let complete!: (value: { status: 'ok'; data: DiffFile[] }) => void
    commands.listDiffFiles.mockReturnValueOnce(new Promise(resolve => { complete = resolve }))

    const retry = store.retryCommitDiff()
    await vi.waitFor(() => expect(tasks.tasks.filter(task => task.kind === 'diff')).toHaveLength(1))
    complete({ status: 'ok', data: [diffFile, secondFile] })
    await retry

    expect(store.selectedPath).toBe(SECOND_PATH)
    expect(store.commitDiffLoadState).toBe('ready')
    expect(tasks.tasks.filter(task => task.kind === 'diff')).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('discards a saved retry path when another commit is selected', async () => {
    const store = openStore()
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: { code: 'diff', message: 'List unavailable' } })
      .mockResolvedValueOnce({ status: 'ok', data: [diffFile, secondFile] })

    await store.selectCommit(childCommit.sha)
    store.retainCommitPathForRetry(SECOND_PATH)
    await store.selectCommit(rootCommit.sha)

    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.selectedPath).toBe(firstPath)
    expect(store.pendingCommitPath).toBeNull()
    expect(commands.getDiffFile).toHaveBeenCalledWith(REPO_PATH,
      { kind: 'emptyTreeToTree', newSha: rootCommit.sha }, firstPath, expect.objectContaining({ queryKey: expect.any(String) }))
  })

  it('retries only the failed historical file and ignores completion after changing context', async () => {
    const store = openStore()
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    commands.getDiffFile.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'File unavailable' } })
    await store.selectCommit(childCommit.sha)
    expect(store.commitDiffFileSummaries).toHaveLength(1)
    expect(store.commitDiffLoadState).toBe('error')
    let release!: () => void
    const pending = new Promise<void>(resolve => { release = resolve })
    commands.getDiffFile.mockImplementation(async () => {
      await pending
      return { status: 'ok', data: diffFile }
    })
    const retry = store.retryCommitDiff()
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    await vi.waitFor(() => expect(commands.getDiffFile).toHaveBeenCalledTimes(2))
    store.selectUncommitted()
    release()
    await retry
    expect(store.selectedSha).toBeNull()
    expect(store.commitDiffFiles).toHaveLength(0)
    expect(store.commitDiffLoadState).toBe('idle')
  })

  it('groups refs by target and splits them by kind', () => {
    const store = useRepositoryStore()
    store.$patch({ repoPath: REPO_PATH, branches: [localBranch, remoteBranch, otherRemoteBranch, tagRef] })

    expect(store.branches.length).toBeGreaterThan(0)
    expect(store.localBranches).toEqual([localBranch])
    expect(store.remoteBranches).toEqual([remoteBranch, otherRemoteBranch])
    expect(store.tags).toEqual([tagRef])
    expect(store.remoteNames).toEqual(['origin', 'upstream'])
    expect(store.refsBySha.get(childCommit.sha)).toEqual([localBranch, remoteBranch])
    expect(store.refsBySha.get(rootCommit.sha)).toEqual([otherRemoteBranch, tagRef])
    expect(store.repositoryName).toBe(REPO_NAME)
  })

  it('reports no repository name before a repository is open', () => {
    const store = useRepositoryStore()
    expect(store.repositoryName).toBeNull()
  })

  it('loads the diff between a commit and its first parent and selects the first file', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, secondFile] })
    const store = openStore()

    await store.selectCommit(childCommit.sha)

    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha,
    }, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.selectedCommit).toEqual(childCommit)
    expect(store.selectedParentSha).toBe(rootCommit.sha)
    expect(store.commitDiffFileSummaries).toHaveLength(2)
    expect(store.commitDiffFiles).toHaveLength(1)
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.selectedPath).toBe(firstPath)
    expect(store.selectedDiffFile).toEqual(diffFile)
  })

  it('refuses a sha that is not in the loaded graph without calling the core', async () => {
    const store = openStore()
    await store.selectCommit('f'.repeat(40))

    expect(commands.listDiffFiles).not.toHaveBeenCalled()
    expect(store.selectedSha).toBeNull()
    expect(store.commitDiffLoadState).toBe('error')
    expect(store.commitDiffError?.message).toBe(REPOSITORY_COPY.unknownCommit)
  })

  it('loads root metadata and only the selected body against the explicit empty tree', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, secondFile] })
    const store = openStore()
    await store.selectCommit(rootCommit.sha)
    const target = { kind: 'emptyTreeToTree', newSha: rootCommit.sha }

    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(REPO_PATH, target, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    expect(commands.getDiffFile).toHaveBeenCalledWith(REPO_PATH, target, firstPath, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(store.selectedParentSha).toBeNull()
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.commitDiffError).toBeNull()
    expect(store.commitDiffFileSummaries).toHaveLength(2)
    expect(store.commitDiffFiles).toHaveLength(1)
    await store.selectPath(SECOND_PATH)
    expect(commands.getDiffFile).toHaveBeenLastCalledWith(REPO_PATH, target, SECOND_PATH, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.commitDiffFiles).toEqual([secondFile])
  })

  it('keeps merge comparisons relative to the first parent', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    const store = openStore()
    store.commitGraph = [{ ...childCommit, parents: [rootCommit.sha, 'c'.repeat(40)] }, rootCommit]
    await store.selectCommit(childCommit.sha)
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha,
    }, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.commitDiffFileSummaries).toHaveLength(0)
    expect(store.commitDiffError).toBeNull()
  })

  it('surfaces a rejected diff and a malformed payload as typed errors', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'error', error: { code: 'diff', message: 'no such object' } })
    const store = openStore()
    await store.selectCommit(childCommit.sha)
    expect(store.commitDiffLoadState).toBe('error')
    expect(store.commitDiffError?.code).toBe('diff')
    expect(store.commitDiffFiles).toHaveLength(0)

    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [{ unexpected: true }] })
    await store.selectCommit(childCommit.sha)
    expect(store.commitDiffLoadState).toBe('error')
    expect(store.commitDiffError?.message).toBe(SHELL_COPY.invalidDto)
    expect(store.commitDiffFiles).toHaveLength(0)
  })

  it('ignores a diff whose selection was superseded while it was in flight', async () => {
    const store = openStore()
    const gate = { release: (): void => undefined }
    const opened = new Promise<void>((resolve) => { gate.release = resolve })
    commands.listDiffFiles.mockImplementation(async () => {
      await opened
      return { status: 'ok', data: [diffFile] }
    })

    const pending = store.selectCommit(childCommit.sha)
    store.selectUncommitted()
    gate.release()
    await pending

    expect(store.selectedSha).toBeNull()
    expect(store.commitDiffFiles).toHaveLength(0)
    expect(store.commitDiffLoadState).toBe('idle')
    expect(store.selectedPath).toBeNull()
  })

  it('selects only a file the loaded diff carries', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, secondFile] })
    const store = openStore()
    await store.selectCommit(childCommit.sha)

    await store.selectPath(SECOND_PATH)
    expect(store.selectedPath).toBe(SECOND_PATH)
    expect(store.selectedDiffFile).toEqual(secondFile)
    expect(store.commitDiffError).toBeNull()

    await store.selectPath('never/committed.ts')
    expect(store.selectedPath).toBe(SECOND_PATH)
    expect(store.commitDiffError?.message).toBe(REPOSITORY_COPY.unknownFile)
    expect(store.commitDiffLoadState).toBe('error')
    await store.retryCommitDiff()
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.selectedPath).toBe(SECOND_PATH)
    expect(store.commitDiffError).toBeNull()
  })

  it('clears the commit surface when the working tree is selected', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    const store = openStore()
    await store.selectCommit(childCommit.sha)
    expect(store.commitDiffFiles.length).toBeGreaterThan(0)

    store.selectUncommitted()

    expect(store.selectedSha).toBeNull()
    expect(store.selectedCommit).toBeUndefined()
    expect(store.selectedPath).toBeNull()
    expect(store.commitDiffFiles).toHaveLength(0)
    expect(store.commitDiffLoadState).toBe('idle')
    expect(store.commitDiffError).toBeNull()
  })
})
