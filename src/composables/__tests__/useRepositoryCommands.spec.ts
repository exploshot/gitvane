import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { TOAST_SUCCESS_MS } from '@/constants/toasts'
import { READ_LANE } from '@/constants/repositoryRefresh'
import { PULL_REFUSAL_COPY, PULL_STATUS_COPY, REPOSITORY_COMMAND_COMPLETION, REPOSITORY_COMMAND_COPY, REPOSITORY_COMMAND_LOCK, REPOSITORY_COMMAND_MESSAGE_IDENTITY, REPOSITORY_COMPLETION_COPY, REMEMBERED_RUN, REPOSITORY_REMOTES_FAILURE_KIND } from '@/constants/repositoryCommands'
import { shortOid } from '@/constants/oid'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { DEFAULT_REPOSITORY_COMMAND_OPTIONS } from '@/tests/support/repositoryCommandOptions'
import type { IpcError, Result } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({ createCommit: vi.fn(), amendCommit: vi.fn(), createBranch: vi.fn(), deleteBranch: vi.fn(), listRemotes: vi.fn(), getRepositoryCommandOptions: vi.fn(), fetchRemote: vi.fn(), pushBranch: vi.fn(), pullBranch: vi.fn(), cancelJob: vi.fn(), issueJobSequence: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: mocks }))
const scopes: ReturnType<typeof effectScope>[] = []
const sha = 'a'.repeat(40)
function setup() {
  const repository = useRepositoryStore()
  repository.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false,
    entries: [{ path: 'a', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified' }] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: true, upstream: null, ahead: 0, behind: 0 }] })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const scope = effectScope(); scopes.push(scope)
  const actions = scope.run(useRepositoryCommands)!
  return { repository, refresh, actions }
}
beforeEach(() => { setActivePinia(createPinia()); vi.resetAllMocks(); let sequence = 0; mocks.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence })) })
afterEach(() => { for (const scope of scopes.splice(0)) scope.stop(); vi.restoreAllMocks() })

describe('repository commands', () => {
  it('expires successful feedback without reviving it on unrelated refreshes', async () => {
    vi.useFakeTimers()
    try {
      const { actions, repository } = setup()
      mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
      expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
      await nextTick()
      expect(actions.notice.value).toBe(REPOSITORY_COMPLETION_COPY.committed(shortOid(sha), 'main'))
      await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS)
      expect(actions.notice.value).toBeNull()
      repository.refreshRevision += 1
      await nextTick()
      expect(actions.notice.value).toBeNull()
    } finally { vi.useRealTimers() }
  })
  it('clears previous success feedback when an unrelated refresh completes', async () => {
    const { actions, repository } = setup()
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(actions.notice.value).toBe(REPOSITORY_COMPLETION_COPY.committed(shortOid(sha), 'main'))
    repository.refreshRevision += 1
    await nextTick()
    expect(actions.notice.value).toBeNull()
  })

  it('records explicit author identity, serializes competing commands and refreshes after commit', async () => {
    const { actions, repository, refresh } = setup()
    let resolve!: (result: Result<{ commitOid: string }, IpcError>) => void
    mocks.createCommit.mockImplementation(() => new Promise(done => { resolve = done }))
    const pending = actions.commit('message', 'Reviewer', 'reviewer@example.test')
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
    expect(await actions.createBranch('other', sha)).toBe(false)
    expect(mocks.createBranch).not.toHaveBeenCalled()
    expect(mocks.createCommit).toHaveBeenCalledWith('/repo', { message: 'message', author: {
      name: 'Reviewer', email: 'reviewer@example.test', timestamp: expect.any(Number), offsetMinutes: expect.any(Number),
    }, authorDate: null, committerDate: null, noVerify: false })
    resolve({ status: 'ok', data: { commitOid: sha } })
    expect(await pending).toBe(true)
    expect(refresh).toHaveBeenCalledWith(null, false, expect.objectContaining({ holdsCommandLock: true, lane: READ_LANE.interactive }))
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
  })
  it('keeps the command lock until the refresh publishes its complete snapshot', async () => {
    const { actions, repository, refresh } = setup()
    let finishRefresh!: () => void
    refresh.mockImplementation((_tab, _skipGraph, options) => new Promise<boolean>(done => {
      finishRefresh = () => { options?.onStatusApplied?.(); done(true) }
    }))
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    const pending = actions.commit('message', 'Reviewer', 'reviewer@example.test')
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1))
    expect(refresh.mock.calls[0]?.[2]?.holdsCommandLock).toBe(true)
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
    expect(await actions.createBranch('other', sha)).toBe(false)
    finishRefresh()
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
    expect(await pending).toBe(true)
  })
  it('releases the command lock when the refresh fails before applying status', async () => {
    const { actions, repository, refresh } = setup()
    let failRefresh!: (value: boolean) => void
    refresh.mockImplementation(() => new Promise<boolean>(done => { failRefresh = done }))
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    const pending = actions.commit('message', 'Reviewer', 'reviewer@example.test')
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1))
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
    failRefresh(false)
    await pending
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
  })
  it('refuses missing identity and unstaged commits without invoking IPC', async () => {
    const { actions, repository } = setup()
    expect(await actions.commit('message', '', '')).toBe(false)
    repository.status!.entries = []
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(false)
    expect(mocks.createCommit).not.toHaveBeenCalled()
  })
  it('surfaces typed refusals and releases the command lock', async () => {
    const { actions, repository, refresh } = setup()
    mocks.createCommit.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Index changed' } })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(false)
    expect(actions.error.value).toBe('Index changed')
    expect(refresh).not.toHaveBeenCalled()
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
  })
  it('surfaces create and delete branch IPC refusals without refreshing', async () => {
    const { actions, repository, refresh } = setup()
    const createError = { code: 'git', message: 'branch already exists' }
    mocks.createBranch.mockResolvedValueOnce({ status: 'error', error: createError })
    expect(await actions.createBranch('topic', sha)).toBe(false)
    expect(mocks.createBranch).toHaveBeenCalledWith('/repo', { branchName: 'topic', startPoint: sha })
    expect(actions.error.value).toBe(createError.message)
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
    repository.branches.push({ name: 'topic', fullName: 'refs/heads/topic', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: false, upstream: null, ahead: 0, behind: 0 })
    const deleteError = { code: 'git', message: 'branch is not fully merged' }
    mocks.deleteBranch.mockResolvedValueOnce({ status: 'error', error: deleteError })
    expect(await actions.deleteBranch('topic')).toBe(false)
    expect(mocks.deleteBranch).toHaveBeenCalledWith('/repo', { branchName: 'topic', expectedTipOid: null })
    expect(actions.error.value).toBe(deleteError.message)
    expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
    expect(refresh).not.toHaveBeenCalled()
  })
  it('publishes successful commit hook output once and keeps it after a later refusal', async () => {
    const { actions } = setup()
    mocks.createCommit.mockResolvedValueOnce({ status: 'ok', data: {
      commitOid: sha, stdout: 'stdout warning\n', stderr: 'stderr warning\n',
    } })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    const warnings = useMessagesStore().items.filter(item => item.text === 'stdout warning' || item.text === 'stderr warning')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]).toMatchObject({ text: 'stderr warning', count: 2 })
    mocks.createCommit.mockResolvedValueOnce({ status: 'error', error: { code: 'commit', message: 'refused' } })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === 'stdout warning' || item.text === 'stderr warning')).toHaveLength(1)
  })
  it('does not show hook output from a commit completed after leaving its tab', async () => {
    const { actions, repository } = setup()
    let finish!: (value: unknown) => void
    mocks.createCommit.mockImplementation(() => new Promise(resolve => { finish = resolve }))
    const pending = actions.commit('message', 'Reviewer', 'reviewer@example.test')
    repository.activeTabId = 'other-tab'
    await nextTick()
    finish({ status: 'ok', data: { commitOid: sha, stdout: 'old tab hook output' } })
    expect(await pending).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === 'old tab hook output')).toHaveLength(0)
  })
  it('does not refresh or show old completion on another repository', async () => {
    const { actions, repository, refresh } = setup()
    let resolve!: (result: Result<{ commitOid: string }, IpcError>) => void
    mocks.createCommit.mockImplementation(() => new Promise(done => { resolve = done }))
    const pending = actions.commit('message', 'Reviewer', 'reviewer@example.test')
    repository.$patch({ repoPath: '/other', loadGeneration: repository.loadGeneration + 1, stagingPending: {} })
    await nextTick()
    resolve({ status: 'ok', data: { commitOid: sha } })
    expect(await pending).toBe(false)
    expect(refresh).not.toHaveBeenCalled()
    expect(actions.notice.value).toBeNull()
    expect(actions.error.value).toBeNull()
  })
  it('distinguishes successful mutation from failed refresh to avoid resubmitting the draft', async () => {
    const { actions, repository, refresh } = setup()
    const completion = vi.spyOn(repository, 'completeCommand')
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    refresh.mockResolvedValue(false)
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(actions.error.value).toBe(REPOSITORY_COMMAND_COPY.refreshFailed)
    expect(await completion.mock.results[0]?.value).toBe(REPOSITORY_COMMAND_COMPLETION.refreshFailed)
    const failures = useMessagesStore().items.filter(item => item.text === REPOSITORY_COMMAND_COPY.refreshFailed)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })
  it('dismisses the matching refresh failure after a later successful command', async () => {
    const { actions, refresh } = setup()
    const key = REPOSITORY_COMMAND_MESSAGE_IDENTITY.refreshFailed('/repo')
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    refresh.mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(useMessagesStore().items.filter(item => item.key === key)).toHaveLength(1)
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(useMessagesStore().items.filter(item => item.key === key)).toHaveLength(0)
  })
  it('accepts a refresh superseded by a completed repository refresh', async () => {
    const { actions, repository, refresh } = setup()
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    refresh.mockImplementation(async () => { repository.refreshRevision += 1; return false })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(actions.error.value).toBeNull()
    expect(actions.notice.value).toBe(REPOSITORY_COMPLETION_COPY.committed(shortOid(sha), 'main'))
  })
  it('clears a refresh failure once a later repository refresh lands', async () => {
    const { actions, repository, refresh } = setup()
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    refresh.mockResolvedValue(false)
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(actions.error.value).toBe(REPOSITORY_COMMAND_COPY.refreshFailed)
    repository.refreshRevision += 1
    await nextTick()
    expect(actions.error.value).toBeNull()
  })
  it('pushes only to an explicitly chosen remote without force and refuses HEAD deletion', async () => {
    const { actions } = setup()
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'upstream', sanitizedUrl: 'https://forge.example/repo' }] })
    await actions.loadRemotes()
    expect(await actions.push('missing')).toBe(false)
    expect(mocks.pushBranch).not.toHaveBeenCalled()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [] } })
    expect(await actions.push('upstream')).toBe(true)
    expect(mocks.pushBranch).toHaveBeenCalledWith('/repo', { remoteName: 'upstream', branchName: 'main', force: false },
      expect.objectContaining({ queryKey: expect.stringMatching(/^\["push:",/), sequence: 1 }))
    expect(await actions.deleteBranch('main')).toBe(false)
    expect(mocks.deleteBranch).not.toHaveBeenCalled()
  })
  it('ignores stale remote discovery after a tab changes', async () => {
    const { actions, repository } = setup()
    let resolve!: (value: unknown) => void
    mocks.listRemotes.mockImplementation(() => new Promise(done => { resolve = done }))
    const pending = actions.loadRemotes()
    repository.repoPath = '/other'
    await nextTick()
    resolve({ status: 'ok', data: [{ name: 'old-remote', sanitizedUrl: 'https://forge.example/old' }] })
    await pending
    expect(actions.remotes.value).toHaveLength(0)
    expect(actions.remotesLoading.value).toBe(false)
  })
  it('settles remote loading and ignores its result after the repository read generation changes', async () => {
    const { actions, repository } = setup()
    let resolve!: (value: unknown) => void
    mocks.listRemotes.mockImplementation(() => new Promise(done => { resolve = done }))
    const pending = actions.loadRemotes()
    repository.loadGeneration += 1
    await nextTick()
    expect(actions.remotesLoading.value).toBe(false)
    resolve({ status: 'ok', data: [{ name: 'old-remote', sanitizedUrl: 'https://forge.example/old' }] })
    await pending
    expect(actions.remotes.value).toHaveLength(0)
    expect(actions.remotesLoaded.value).toBe(false)
  })
})

it('does not release a newer command lock when an old refresh settles after returning to a tab', async () => {
  const { actions, repository, refresh } = setup()
  repository.registerTab('original-tab')
  repository.registerTab('temporary-tab')
  let finishRefresh!: (value: boolean) => void
  let finishBranch!: (value: unknown) => void
  refresh.mockImplementationOnce(() => new Promise(resolve => { finishRefresh = resolve }))
  mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
  const first = actions.commit('message', 'Reviewer', 'reviewer@example.test')
  await flushPromises()
  expect(refresh).toHaveBeenCalledTimes(1)
  expect(repository.activateTab('temporary-tab')).toBe(true)
  await nextTick()
  expect(repository.tabStates['original-tab']?.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
  expect(repository.activateTab('original-tab')).toBe(true)
  await nextTick()
  mocks.createBranch.mockImplementationOnce(() => new Promise(resolve => { finishBranch = resolve }))
  const second = actions.createBranch('new-branch', sha)
  expect(mocks.createBranch).toHaveBeenCalledWith('/repo', { branchName: 'new-branch', startPoint: sha })
  expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
  finishRefresh(true)
  expect(await first).toBe(false)
  expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
  finishBranch({ status: 'ok', data: null })
  expect(await second).toBe(true)
  expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
})


const pullResult = (changes: Record<string, unknown> = {}) => ({
  branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main',
  previousOid: sha, targetOid: 'b'.repeat(40), headOid: sha,
  status: 'refused', refusalReason: 'diverged', rebase: null, ...changes,
})

it('passes explicit pull policy, surfaces typed divergence and keeps exact reference context', async () => {
  const { actions, refresh } = setup()
  const data = pullResult()
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data })
  expect(await actions.pull('fastForwardOnly')).toBe(false)
  expect(mocks.pullBranch).toHaveBeenCalledWith('/repo', { policy: 'fastForwardOnly' }, { queryKey: expect.stringMatching(/^pull:/), sequence: 1 })
  expect(actions.pullOutcome.value).toEqual(data)
  expect(actions.notice.value).toContain('diverged')
  expect(refresh).toHaveBeenCalledTimes(1)
})

it('clears the previous pull outcome when reopening pull', async () => {
  const { actions } = setup()
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: pullResult() })
  await actions.pull('fastForwardOnly')
  expect(actions.pullOutcome.value?.previousOid).toBe(sha)
  actions.clearFeedback()
  expect(actions.pullOutcome.value).toBeNull()
})

it('reuses the pull query key with an increasing sequence', async () => {
  const { actions } = setup()
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: pullResult() })
  await actions.pull('fastForwardOnly')
  await actions.pull('fastForwardOnly')
  const first = mocks.pullBranch.mock.calls[0]?.[2]
  const second = mocks.pullBranch.mock.calls[1]?.[2]
  expect(first).toEqual({ queryKey: expect.stringMatching(/^pull:/), sequence: 1 })
  expect(second).toEqual({ queryKey: first?.queryKey, sequence: 2 })
})

it('cancels a running pull by its exact job and clears its mutation lock after cancellation', async () => {
  const { actions, repository } = setup()
  let finish!: (value: unknown) => void
  mocks.pullBranch.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  mocks.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  const pending = actions.pull('rebase')
  await flushPromises()
  const job = actions.pullJob.value
  expect(job).not.toBeNull()
  await actions.cancelPull()
  expect(mocks.cancelJob).toHaveBeenCalledWith({ job, reason: 'requestedByUser' })
  finish({ status: 'ok', data: pullResult({ status: 'cancelled', refusalReason: null }) })
  expect(await pending).toBe(false)
  expect(actions.notice.value).toContain('cancelled')
  expect(actions.pullJob.value).toBeNull()
  expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
})

it('rejects malformed pull outcomes and suppresses old pull context after repository switch', async () => {
  const { actions, repository } = setup()
  mocks.pullBranch.mockResolvedValueOnce({ status: 'ok', data: pullResult({ status: 'paused' }) })
  expect(await actions.pull('rebase')).toBe(false)
  expect(actions.error.value).toBe(REPOSITORY_COMMAND_COPY.invalid)
  expect(actions.pullOutcome.value).toBeNull()
  let finish!: (value: unknown) => void
  mocks.pullBranch.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const pending = actions.pull('rebase')
  repository.repoPath = '/other'
  await nextTick()
  finish({ status: 'ok', data: pullResult() })
  expect(await pending).toBe(false)
  expect(actions.pullOutcome.value).toBeNull()
  expect(actions.notice.value).toBeNull()
})


it('fetches explicit branch tracking refspecs instead of submitting an invalid empty request', async () => {
  const { actions } = setup()
  mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'upstream', sanitizedUrl: '/remote.git' }] })
  await actions.loadRemotes()
  mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', updates: [] } })
  expect(await actions.fetch('upstream', false, true)).toBe(true)
  expect(mocks.fetchRemote).toHaveBeenCalledWith('/repo', { remoteName: 'upstream', refspecs: ['+refs/heads/*:refs/remotes/upstream/*'], prune: false, downloadTags: true },
    expect.objectContaining({ queryKey: expect.stringMatching(/^\["fetch:",/), sequence: 1 }))
})

it('requests one repository PR sync after a successful fetch or push to its provider remote', async () => {
  const { actions } = setup()
  const dashboard = usePullRequestDashboardStore()
  dashboard.repository = { connectionId: 'github|account-1', remoteId: '42', fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true }
  dashboard.repoPath = '/repo'
  dashboard.loadState = 'ready'
  dashboard.freshness = { kind: 'fresh', fetchedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND) }
  const triggerRefresh = vi.spyOn(dashboard, 'triggerRefresh').mockResolvedValue(undefined)
  mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [
    { name: 'origin', sanitizedUrl: 'git@github.com:group/project.git' },
    { name: 'other', sanitizedUrl: 'git@github.com:group/other.git' },
  ] })
  await actions.loadRemotes()
  mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [] } })
  expect(await actions.fetch('origin', false, true)).toBe(true)
  expect(triggerRefresh).toHaveBeenCalledTimes(1)
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [] } })
  expect(await actions.push('origin')).toBe(true)
  expect(triggerRefresh).toHaveBeenCalledTimes(2)
  mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'other', updates: [] } })
  expect(await actions.fetch('other', false, true)).toBe(true)
  expect(triggerRefresh).toHaveBeenCalledTimes(2)
})

async function withRemote(actions: ReturnType<typeof useRepositoryCommands>): Promise<void> {
  mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'upstream', sanitizedUrl: '/remote.git' }] })
  await actions.loadRemotes()
}

it('exposes the exact fetch and push outcomes the engine returned', async () => {
  const { actions } = setup()
  await withRemote(actions)
  const updates = [{ refName: 'refs/remotes/upstream/main', oldOid: sha, newOid: 'b'.repeat(40) }]
  mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', updates } })
  expect(await actions.fetch('upstream', true, false)).toBe(true)
  expect(actions.fetchOutcome.value).toEqual({ remoteName: 'upstream', updates })
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [] } })
  expect(await actions.push('upstream')).toBe(true)
  expect(actions.pushOutcome.value).toEqual({ remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [] })
})

it('surfaces a push IPC refusal and preserves the remote result state', async () => {
  const { actions, repository, refresh } = setup()
  await withRemote(actions)
  const refusal = { code: 'git', message: 'non-fast-forward' }
  mocks.pushBranch.mockResolvedValueOnce({ status: 'error', error: refusal })
  expect(await actions.push('upstream')).toBe(false)
  expect(mocks.pushBranch).toHaveBeenCalledWith('/repo', { remoteName: 'upstream', branchName: 'main', force: false },
    expect.objectContaining({ queryKey: expect.stringMatching(/^\["push:",/), sequence: 1 }))
  expect(actions.error.value).toBe(refusal.message)
  expect(actions.pushOutcome.value).toBeNull()
  expect(actions.pushWarnings.value).toEqual([])
  expect(repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
  expect(refresh).not.toHaveBeenCalled()
})

it('rejects malformed remote outcomes rather than presenting unverified references', async () => {
  const { actions } = setup()
  await withRemote(actions)
  mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', updates: [{ refName: 'refs/remotes/upstream/main', oldOid: sha, newOid: 'short' }] } })
  expect(await actions.fetch('upstream', false, false)).toBe(false)
  expect(actions.fetchOutcome.value).toBeNull()
  expect(actions.error.value).toBe(REPOSITORY_COMMAND_COPY.invalid)
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: 'short', remoteOid: sha, warnings: [] } })
  expect(await actions.push('upstream')).toBe(false)
  expect(actions.pushOutcome.value).toBeNull()
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: 'short', warnings: [] } })
  expect(await actions.push('upstream')).toBe(false)
  expect(actions.pushOutcome.value).toBeNull()
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, warnings: [] } })
  expect(await actions.push('upstream')).toBe(false)
  expect(actions.pushOutcome.value).toBeNull()
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: null, warnings: [] } })
  expect(await actions.push('upstream')).toBe(false)
  expect(actions.pushOutcome.value).toBeNull()
  mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [{ ignoredHook: { path: 1 } }] } })
  expect(await actions.push('upstream')).toBe(false)
  expect(actions.pushOutcome.value).toBeNull()
  expect(actions.error.value).toBe(REPOSITORY_COMMAND_COPY.invalid)
})

it('drops a fetch outcome that belongs to the previous repository scope', async () => {
  const { actions, repository } = setup()
  await withRemote(actions)
  let finish!: (value: unknown) => void
  mocks.fetchRemote.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const pending = actions.fetch('upstream', false, false)
  repository.repoPath = '/other'
  await nextTick()
  finish({ status: 'ok', data: { remoteName: 'upstream', updates: [{ refName: 'refs/remotes/upstream/main', oldOid: sha, newOid: 'b'.repeat(40) }] } })
  expect(await pending).toBe(false)
  expect(actions.fetchOutcome.value).toBeNull()
})

it('keeps live remote results when a store update leaves the repository scope unchanged', async () => {
  const { actions, repository } = setup()
  await withRemote(actions)
  mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'upstream', updates: [] } })
  expect(await actions.fetch('upstream', false, false)).toBe(true)
  expect(actions.remotes.value).toHaveLength(1)
  repository.$patch(state => { state.repoPath = '/elsewhere'; state.repoPath = '/repo' })
  await nextTick()
  expect(actions.remotes.value).toHaveLength(1)
  expect(actions.fetchOutcome.value).toEqual({ remoteName: 'upstream', updates: [] })
})

describe('background tasks for remote commands', () => {
  it('records a refused pull as a failure with its refusal reason', async () => {
    const { actions } = setup()
    const tasks = useBackgroundTasksStore()
    mocks.pullBranch.mockResolvedValue({ status: 'ok', data: pullResult() })
    expect(await actions.pull('fastForwardOnly')).toBe(false)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => [failure.kind, failure.message])).toEqual([['pull', PULL_REFUSAL_COPY.diverged]])
  })

  it('treats a cancelled pull as neither a success nor a failure', async () => {
    const { actions } = setup()
    const tasks = useBackgroundTasksStore()
    mocks.pullBranch.mockResolvedValueOnce({ status: 'ok', data: pullResult() })
    await actions.pull('fastForwardOnly')
    expect(tasks.failures).toHaveLength(1)
    mocks.pullBranch.mockResolvedValueOnce({ status: 'ok', data: pullResult({ status: 'cancelled', refusalReason: null }) })
    expect(await actions.pull('fastForwardOnly')).toBe(false)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => failure.message)).toEqual([PULL_REFUSAL_COPY.diverged])
    mocks.pullBranch.mockResolvedValueOnce({ status: 'ok', data: pullResult({ status: 'fastForwarded', refusalReason: null }) })
    await actions.pull('fastForwardOnly')
    expect(tasks.failures).toHaveLength(0)
  })

  it('keeps a failed fetch retryable only from its own repository and never dismisses it unretried', async () => {
    const { actions, repository } = setup()
    const tasks = useBackgroundTasksStore()
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'origin', sanitizedUrl: 'https://forge.example/repo' }] })
    await actions.loadRemotes()
    mocks.fetchRemote.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Could not resolve host' } })
    expect(await actions.fetch('origin', false, false)).toBe(false)
    expect(tasks.failures.map(failure => [failure.kind, failure.repoPath, failure.message])).toEqual([['fetch', '/repo', 'Could not resolve host']])
    const failure = tasks.failures[0]!
    expect(failure.retry?.available()).toBe(true)
    repository.repoPath = '/other'
    expect(failure.retry?.available()).toBe(false)
    tasks.retry(failure.id)
    expect(mocks.fetchRemote).toHaveBeenCalledTimes(1)
    expect(tasks.failures.map(entry => entry.id)).toEqual([failure.id])
  })
})

describe('remembered runs when remotes cannot be listed', () => {
  const failure = { code: 'transport', message: 'Remote listing failed' }
  beforeEach(() => {
    mocks.getRepositoryCommandOptions.mockResolvedValue({ status: 'ok', data: DEFAULT_REPOSITORY_COMMAND_OPTIONS })
    mocks.listRemotes.mockResolvedValue({ status: 'error', error: failure })
  })

  it.each(['fetch', 'push'] as const)('reports a typed %s failure to the message centre and runs nothing', async kind => {
    const { actions } = setup()
    const messages = useMessagesStore()
    expect(await actions.runRemembered(kind)).toBe(REMEMBERED_RUN.failed)
    expect(mocks.fetchRemote).not.toHaveBeenCalled()
    expect(mocks.pushBranch).not.toHaveBeenCalled()
    expect(messages.items.map(item => [item.key, item.severity, item.text, item.failure])).toEqual([[
      REPOSITORY_COMMAND_MESSAGE_IDENTITY.remotesUnavailable('/repo'), 'error', failure.message,
      { kind: REPOSITORY_REMOTES_FAILURE_KIND, code: failure.code, repository: '/repo' },
    ]])
    expect(actions.error.value).toBeNull()
  })

  it('dismisses the report once remotes load again', async () => {
    const { actions } = setup()
    const messages = useMessagesStore()
    await actions.runRemembered('fetch')
    expect(messages.items).toHaveLength(1)
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'origin', sanitizedUrl: '/remote.git' }] })
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [] } })
    expect(await actions.runRemembered('fetch')).toBe(REMEMBERED_RUN.ran)
    expect(messages.items.some(item => item.key === REPOSITORY_COMMAND_MESSAGE_IDENTITY.remotesUnavailable('/repo'))).toBe(false)
  })
})

describe('operation-specific completion text', () => {
  const remoteList = { status: 'ok', data: [{ name: 'origin', sanitizedUrl: '/remote.git' }] }
  const completionTexts = () => useMessagesStore().items.map(item => item.text)

  it('names the remote and reports no changes for a fetch without updates or delta', async () => {
    const { actions } = setup()
    mocks.listRemotes.mockResolvedValue(remoteList)
    await actions.loadRemotes()
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [] } })
    expect(await actions.fetch('origin', false, true)).toBe(true)
    expect(actions.notice.value).toBe('Fetched origin: no changes')
    expect(completionTexts()).toContain('Fetched origin: no changes')
  })

  it('names the current branch and its behind delta after a fetch', async () => {
    const { actions, repository } = setup()
    repository.branches[0]!.behind = 30
    mocks.listRemotes.mockResolvedValue(remoteList)
    await actions.loadRemotes()
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [{ refName: 'refs/remotes/origin/main', oldOid: sha, newOid: 'b'.repeat(40) }] } })
    expect(await actions.fetch('origin', false, true)).toBe(true)
    expect(actions.notice.value).toBe('Fetched origin: main 30 behind')
    expect(completionTexts()).toContain('Fetched origin: main 30 behind')
  })

  it('counts updated references for a fetch that changed refs without a branch delta', async () => {
    const { actions } = setup()
    mocks.listRemotes.mockResolvedValue(remoteList)
    await actions.loadRemotes()
    const update = { refName: 'refs/remotes/origin/topic', oldOid: sha, newOid: 'b'.repeat(40) }
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [update] } })
    expect(await actions.fetch('origin', false, true)).toBe(true)
    expect(actions.notice.value).toBe('Fetched origin: 1 updated reference')
  })

  it('names the branch, remote and ahead delta after a push', async () => {
    const { actions, repository } = setup()
    repository.branches[0]!.ahead = 2
    mocks.listRemotes.mockResolvedValue(remoteList)
    await actions.loadRemotes()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [] } })
    expect(await actions.push('origin')).toBe(true)
    expect(actions.notice.value).toBe('Pushed main to origin: 2 ahead')
  })

  it('names the branch and remote after a push without a delta', async () => {
    const { actions } = setup()
    mocks.listRemotes.mockResolvedValue(remoteList)
    await actions.loadRemotes()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', branchName: 'main', localOid: sha, advertisedRemoteOid: null, remoteOid: sha, warnings: [] } })
    expect(await actions.push('origin')).toBe(true)
    expect(actions.notice.value).toBe('Pushed main to origin')
  })

  it('names the short commit and current branch after a commit', async () => {
    const { actions } = setup()
    mocks.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test')).toBe(true)
    expect(actions.notice.value).toBe(`Committed ${sha.slice(0, 8)} on main`)
    expect(completionTexts()).toContain(`Committed ${sha.slice(0, 8)} on main`)
  })

  it('names the short commit and current branch after an amend', async () => {
    const { actions } = setup()
    mocks.amendCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
    expect(await actions.commit('message', 'Reviewer', 'reviewer@example.test', true)).toBe(true)
    expect(actions.notice.value).toBe(`Amended to ${sha.slice(0, 8)} on main`)
  })

  it('names the created branch', async () => {
    const { actions } = setup()
    mocks.createBranch.mockResolvedValue({ status: 'ok', data: null })
    expect(await actions.createBranch('feature/x', sha)).toBe(true)
    expect(actions.notice.value).toBe('Created branch feature/x')
    expect(completionTexts()).toContain('Created branch feature/x')
  })

  it('names the deleted branch', async () => {
    const { actions, repository } = setup()
    repository.branches.push({ name: 'feature/x', fullName: 'refs/heads/feature/x', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: false, upstream: null, ahead: 0, behind: 0 })
    mocks.deleteBranch.mockResolvedValue({ status: 'ok', data: null })
    expect(await actions.deleteBranch('feature/x')).toBe(true)
    expect(actions.notice.value).toBe('Deleted branch feature/x')
    expect(completionTexts()).toContain('Deleted branch feature/x')
  })

  it('does not use the generic completion text for a pull', async () => {
    const { actions } = setup()
    mocks.pullBranch.mockResolvedValue({ status: 'ok', data: pullResult({ status: 'fastForwarded', refusalReason: null }) })
    expect(await actions.pull('fastForwardOnly')).toBe(true)
    expect(actions.notice.value).toBe(PULL_STATUS_COPY.fastForwarded)
    expect(completionTexts()).toContain(PULL_STATUS_COPY.fastForwarded)
  })
})
