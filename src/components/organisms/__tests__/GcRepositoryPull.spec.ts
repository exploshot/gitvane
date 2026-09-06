import { flushPromises, mount, enableAutoUnmount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { useRepositoryStore } from '@/stores/repository'
import { REPOSITORY_COMMAND_COPY } from '@/constants/repositoryCommands'

const mocks = vi.hoisted(() => ({ pullBranch: vi.fn(), cancelJob: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: mocks }))
enableAutoUnmount(afterEach)
beforeEach(() => vi.resetAllMocks())

it('requires an explicit policy and presents a paused pull as recoverable work', async () => {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const sha = 'a'.repeat(40)
  store.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', targetSha: sha, isHead: true, upstream: 'origin/main', ahead: 1, behind: 1 }] })
  vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: {
    branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main', previousOid: sha,
    targetOid: 'b'.repeat(40), headOid: sha, status: 'paused', refusalReason: null,
    rebase: { sequencerHeadOid: 'b'.repeat(40), appliedStepCount: 0, pause: { sequencerPath: '/retained', editCommitOid: sha, nextStepIndex: 0 } },
  } })
  const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="repo.command.pull"]').trigger('click')
  const selector = wrapper.get<HTMLSelectElement>('[data-ui="repo.pull.policy"]')
  expect(selector.element.value).toBe('')
  expect(wrapper.get<HTMLButtonElement>('[data-ui="repo.pull.submit"]').element.disabled).toBe(true)
  expect(selector.findAll('option')).toHaveLength(3)
  await selector.setValue('rebase')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(mocks.pullBranch).toHaveBeenCalledWith('/repo', { policy: 'rebase' }, expect.objectContaining({ sequence: 1 }))
  expect(wrapper.text()).toContain(REPOSITORY_COMMAND_COPY.pullRecovery)
  expect(wrapper.text()).toContain('refs/remotes/origin/main')
  expect(wrapper.text()).toContain('b'.repeat(40))
  expect(wrapper.text()).not.toContain(REPOSITORY_COMMAND_COPY.completed)
})
