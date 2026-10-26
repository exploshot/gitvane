import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const commands = vi.hoisted(() => ({ listBranchIntegrationMovedCommits: vi.fn(), listBranchIntegrationSessions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

import { BRANCH_INTEGRATION_COPY, BRANCH_INTEGRATION_RECOVERY_RETRY_MS } from '@/constants/branchIntegration'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useBranchIntegrationStore, branchIntegrationMovedCommitTaskKey } from '@/stores/branchIntegration'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import type { BranchIntegrationRequest, IpcError } from '@/types/generated/bindings'

const request: BranchIntegrationRequest = {
  sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
  expectedSourceOid: 'b'.repeat(40), expectedTargetOid: 'a'.repeat(40), operation: 'merge',
}

describe('branch integration moved commit task keys', () => {
  it('keys each page by repository, integration request, and offset', () => {
    const key = branchIntegrationMovedCommitTaskKey('/repo', request, 256)

    expect(key).toBe(JSON.stringify(['/repo', request, 256]))
    expect(branchIntegrationMovedCommitTaskKey('/repo-two', request, 256)).not.toBe(key)
    expect(branchIntegrationMovedCommitTaskKey('/repo', request, 512)).not.toBe(key)
    expect(branchIntegrationMovedCommitTaskKey('/repo', { ...request, operation: 'rebase' }, 256)).not.toBe(key)
  })
})

describe('branch integration recovery', () => {
  afterEach(() => { vi.useRealTimers() })
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
    useRepositoryStore().$patch({ repoPath: '/repo' })
  })

  it('retries a busy recovery scan and keeps the message centre empty', async () => {
    commands.listBranchIntegrationSessions
      .mockResolvedValueOnce({ status: 'error', error: { code: 'busy', message: 'Repository is busy' } })
      .mockResolvedValueOnce({ status: 'ok', data: [] })

    await useBranchIntegrationStore().recover('/repo')

    expect(commands.listBranchIntegrationSessions).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('schedules another scan after all immediate busy attempts are exhausted', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const busy = { status: 'error', error: { code: 'busy', message: 'Repository is busy' } }
    const sessions = [{ unavailableReason: 'missing' }]
    commands.listBranchIntegrationSessions
      .mockResolvedValueOnce(busy).mockResolvedValueOnce(busy).mockResolvedValueOnce(busy)
      .mockResolvedValueOnce({ status: 'ok', data: sessions })

    const store = useBranchIntegrationStore()
    const recovery = store.recover('/repo')
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
      * (1 + TRANSIENT_READ_RETRY.multiplier))
    await recovery
    expect(commands.listBranchIntegrationSessions).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    expect(store.sessions).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(BRANCH_INTEGRATION_RECOVERY_RETRY_MS)
    expect(commands.listBranchIntegrationSessions).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(store.sessions).toEqual(sessions)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['job_cancelled', 'credential_store_pending', 'repository_identity_changed', 'repository_metadata_changed'])(
    'retries %s without publishing a recovery failure', async code => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      commands.listBranchIntegrationSessions
        .mockResolvedValueOnce({ status: 'error', error: { code, message: 'The repository changed on disk; reopen it.' } })
        .mockResolvedValueOnce({ status: 'ok', data: [] })

      await useBranchIntegrationStore().recover('/repo')

      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(BRANCH_INTEGRATION_RECOVERY_RETRY_MS)
      expect(commands.listBranchIntegrationSessions).toHaveBeenCalledTimes(2)
      expect(useMessagesStore().items).toHaveLength(0)
    })

  it.each(['job_cancelled', 'repository_identity_changed', 'repository_metadata_changed'] as const)(
    'retries a thrown %s after the repository remains active', async code => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
      commands.listBranchIntegrationSessions
        .mockRejectedValueOnce({ code, message: 'Scan was interrupted' })
        .mockResolvedValueOnce({ status: 'ok', data: [] })

      await useBranchIntegrationStore().recover('/repo')
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(BRANCH_INTEGRATION_RECOVERY_RETRY_MS)

      expect(commands.listBranchIntegrationSessions).toHaveBeenCalledTimes(2)
      expect(useMessagesStore().items).toHaveLength(0)
    })

  it('publishes one real failure and dismisses it after recovery', async () => {
    commands.listBranchIntegrationSessions
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: BRANCH_INTEGRATION_COPY.recoveryFailed } })
      .mockResolvedValueOnce({ status: 'ok', data: [] })
    const store = useBranchIntegrationStore()

    await store.recover('/repo')
    expect(useMessagesStore().items).toMatchObject([{
      source: BRANCH_INTEGRATION_COPY.resultTitle, text: BRANCH_INTEGRATION_COPY.recoveryFailed,
    }])
    expect(useMessagesStore().items[0]?.detail).toBeUndefined()
    await store.recover('/repo')
    expect(useMessagesStore().items).toHaveLength(0)
  })
})

describe('branch integration moved commit pages', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.resetAllMocks()
    useRepositoryStore().$patch({ repoPath: '/repo' })
    useBranchIntegrationStore().$patch({
      repositoryPath: '/repo', movedRequest: request,
      movedCommitIds: ['a'.repeat(40)], movedCommitCount: 3,
    })
  })

  it('tracks a running page and settles it after appending results', async () => {
    let finish!: (result: { status: 'ok'; data: string[] }) => void
    commands.listBranchIntegrationMovedCommits.mockReturnValue(new Promise(done => { finish = done }))
    const store = useBranchIntegrationStore()
    const loading = store.loadMoreCommits()

    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    expect(useBackgroundTasksStore().tasks[0]?.phase).toBe('running')
    finish({ status: 'ok', data: ['b'.repeat(40), 'c'.repeat(40)] })
    await loading

    expect(store.movedCommitIds).toEqual(['a'.repeat(40), 'b'.repeat(40), 'c'.repeat(40)])
    expect(useBackgroundTasksStore().tasks[0]?.outcome).toBe('finished')
    expect(store.loadingCommits).toBe(false)
  })

  it('publishes a failed page to Messages and keeps retry available', async () => {
    const failure: IpcError = { code: 'git', message: 'Page failed.' }
    commands.listBranchIntegrationMovedCommits.mockResolvedValue({ status: 'error', error: failure })
    const store = useBranchIntegrationStore()

    await store.loadMoreCommits()

    const published = useMessagesStore().items.filter(item => item.text === `${BRANCH_INTEGRATION_COPY.commitListFailed} ${failure.message}`)
    expect(store.error).toBe(`${BRANCH_INTEGRATION_COPY.commitListFailed} ${failure.message}`)
    expect(published).toHaveLength(1)
    expect(published[0]?.severity).toBe('error')
    expect(published[0]?.count).toBe(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useBackgroundTasksStore().failures[0]?.retry?.available()).toBe(true)
  })

  it('keeps the newer busy gate when an older identical request settles', async () => {
    const pending: Array<(result: { status: 'ok'; data: string[] }) => void> = []
    commands.listBranchIntegrationMovedCommits.mockImplementation(() => new Promise(done => { pending.push(done) }))
    const store = useBranchIntegrationStore()
    const first = store.loadMoreCommits()
    store.movedRequest = { ...request }
    store.loadingCommits = false
    const second = store.loadMoreCommits()

    pending[0]?.({ status: 'ok', data: ['d'.repeat(40)] })
    await first

    expect(store.loadingCommits).toBe(true)
    expect(commands.listBranchIntegrationMovedCommits).toHaveBeenCalledTimes(2)
    const duplicate = store.loadMoreCommits()
    await duplicate
    expect(commands.listBranchIntegrationMovedCommits).toHaveBeenCalledTimes(2)

    pending[1]?.({ status: 'ok', data: ['b'.repeat(40), 'c'.repeat(40)] })
    await second
    expect(store.movedCommitIds).toEqual(['a'.repeat(40), 'b'.repeat(40), 'c'.repeat(40)])
    expect(store.loadingCommits).toBe(false)
  })
})
