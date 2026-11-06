import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { nextTick } from 'vue'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { PULL_REFUSAL_COPY } from '@/constants/repositoryCommands'
import { TOAST_SUCCESS_MS } from '@/constants/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'

import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
const mocks = vi.hoisted(() => ({ pullBranch: vi.fn(), issueJobSequence: vi.fn(), getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: mocks }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.resetAllMocks(); mockRepositoryCommandOptions(mocks); vi.useFakeTimers(); mocks.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 }) })
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

async function refusedPull() {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const previousOid = 'a'.repeat(40)
  const targetOid = 'b'.repeat(40)
  repository.$patch({
    repoPath: '/repo', loadState: 'ready',
    status: { head: 'main', headSha: previousOid, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: previousOid,
      isHead: true, upstream: 'origin/main', ahead: 1, behind: 1 }],
  })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockImplementation(async () => {
    repository.refreshRevision += 1
    return true
  })
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: {
    branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main',
    previousOid, targetOid, headOid: previousOid, status: 'refused', refusalReason: 'diverged', rebase: null,
  } })
  const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  await wrapper.get('[data-ui="repo.pull.policy"]').setValue('fastForwardOnly')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(mocks.pullBranch).toHaveBeenCalledWith('/repo', { policy: 'fastForwardOnly' }, expect.objectContaining({ sequence: 1 }))
  expect(refresh).toHaveBeenCalledOnce()
  expect(wrapper.find('.command-panel [role="status"]').exists()).toBe(false)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items).toMatchObject([{ text: PULL_REFUSAL_COPY.diverged, count: 1, severity: 'error' }])
  return { wrapper, repository }
}

it('retains the divergent refusal when a later repository refresh completes', async () => {
  const { wrapper, repository } = await refusedPull()
  await repository.refreshRepository()
  await nextTick()
  expect(wrapper.find('.command-panel [role="status"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === PULL_REFUSAL_COPY.diverged)).toBe(true)
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
})

it('retains the divergent refusal after success toasts expire', async () => {
  const { wrapper } = await refusedPull()
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS)
  expect(wrapper.find('.command-panel [role="status"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === PULL_REFUSAL_COPY.diverged)).toBe(true)
})

it('clears the retained refusal when opening another command', async () => {
  const { wrapper } = await refusedPull()
  await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === PULL_REFUSAL_COPY.diverged)).toBe(true)
})

it('clears the retained refusal when the repository changes', async () => {
  const { wrapper, repository } = await refusedPull()
  repository.repoPath = '/other'
  await nextTick()
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  expect(wrapper.find('[role="status"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === PULL_REFUSAL_COPY.diverged)).toBe(true)
})
