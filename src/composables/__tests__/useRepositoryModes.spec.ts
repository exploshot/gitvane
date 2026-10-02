import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { useRepositoryStore } from '@/stores/repository'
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
})
