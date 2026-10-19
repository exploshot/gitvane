import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { effectScope, ref } from 'vue'

import { useBranchActionsStore } from '@/stores/branchActions'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import type { BranchRef } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ resetBranch: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const repoPath = '/repo'
const first: BranchRef = { name: 'first', fullName: 'refs/heads/first', kind: 'localBranch', remoteName: null,
  targetSha: 'a'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 }
const second: BranchRef = { name: 'second', fullName: 'refs/heads/second', kind: 'localBranch', remoteName: null,
  targetSha: 'b'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 }
const main: BranchRef = { ...first, name: 'main', fullName: 'refs/heads/main', isHead: true }

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  const repository = useRepositoryStore()
  repository.$patch({ repoPath, branches: [main, first, second] })
  vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
})

it('dismisses a branch action failure only after the same branch operation succeeds', async () => {
  const scope = effectScope()
  const sessions = scope.run(() => {
    const store = useBranchActionsStore()
    return [store.createSession(ref(first)), store.createSession(ref(second))] as const
  })
  if (sessions === undefined) throw new Error('Branch action sessions were not created')
  commands.resetBranch.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'First failed' } })
    .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Second failed' } })
    .mockResolvedValueOnce({ status: 'ok', data: {} })

  await sessions[0].resetTo('soft')
  await sessions[1].resetTo('soft')
  const failures = useMessagesStore().items.filter(item => item.severity === 'error')
  expect(failures).toHaveLength(2)
  expect(failures).toMatchObject([
    { text: 'First failed' }, { text: 'Second failed' },
  ])
  await sessions[0].resetTo('soft')

  expect(commands.resetBranch).toHaveBeenCalledTimes(3)
  expect(useMessagesStore().items.filter(item => item.severity === 'error').map(item => item.text)).toEqual(['Second failed'])
  scope.stop()
})
