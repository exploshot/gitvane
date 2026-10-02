import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { useRepositoryStore } from '@/stores/repository'
import { useToastStore } from '@/stores/toasts'
import { DIFF_COPY } from '@/constants/diff'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitPosition: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
})

describe('repository modes', () => {
  it('orders indexed commits by history position instead of cache order', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo'
    repository.indexedCommits = [rootCommit, childCommit]
    commands.getCommitIndexStatus.mockResolvedValue({
      status: 'ok', data: { snapshot: 'history', indexedCount: 2, totalCount: 2, isComplete: true },
    })
    commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => ({
      status: 'ok', data: sha === childCommit.sha ? 0 : 1,
    }))

    await useRepositoryModes().compareCommits(rootCommit.sha, childCommit.sha)

    expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
    expect(repository.diffTarget).toEqual({ kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha })
  })

  it('reports missing history positions instead of silently abandoning comparison', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo'
    commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'history' } })
    commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: null })

    await useRepositoryModes().compareCommits(rootCommit.sha, childCommit.sha)

    expect(useToastStore().items).toEqual([expect.objectContaining({ kind: 'error', message: DIFF_COPY.compareUnavailable })])
    expect(repository.diffTarget).toEqual({ kind: 'workdirToIndex' })
  })

  it('does not apply a comparison after switching repositories during history lookup', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/first'
    let resolveStatus!: (value: { status: 'ok', data: { snapshot: string } }) => void
    commands.getCommitIndexStatus.mockImplementation(() => new Promise(resolve => { resolveStatus = resolve }))
    const comparison = useRepositoryModes().compareCommits(rootCommit.sha, childCommit.sha)

    repository.repoPath = '/second'
    resolveStatus({ status: 'ok', data: { snapshot: 'history' } })
    await comparison

    expect(commands.getCommitPosition).not.toHaveBeenCalled()
    expect(repository.diffTarget).toEqual({ kind: 'workdirToIndex' })
  })
})
