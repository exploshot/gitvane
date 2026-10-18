import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { REPOSITORY_COMMAND_MESSAGE_IDENTITY } from '@/constants/repositoryCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'

const commands = vi.hoisted(() => ({ createBranch: vi.fn(), deleteBranch: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const sha = 'a'.repeat(40)

beforeEach(() => { vi.resetAllMocks() })
afterEach(() => { vi.restoreAllMocks() })

function mountCommands() {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha,
    detached: false, entries: [] }, branches: [
    { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null,
      targetSha: sha, isHead: true, upstream: null, ahead: 0, behind: 0 },
    { name: 'topic', fullName: 'refs/heads/topic', kind: 'localBranch', remoteName: null,
      targetSha: sha, isHead: false, upstream: null, ahead: 0, behind: 0 },
  ] })
  vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
  return { pinia, wrapper }
}

it('publishes a create refusal once from the repository store', async () => {
  const failure = { code: 'git', message: 'branch already exists' }
  commands.createBranch.mockResolvedValue({ status: 'error', error: failure })
  const { pinia, wrapper } = mountCommands()
  await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
  const fields = wrapper.get('form').findAll('input')
  expect(fields).toHaveLength(2)
  await fields[0]!.setValue('topic')
  await fields[1]!.setValue(sha)
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(commands.createBranch).toHaveBeenCalledWith('/repo', { branchName: 'topic', startPoint: sha })
  expect(useMessagesStore(pinia).items).toHaveLength(1)
  expect(useMessagesStore(pinia).items[0]).toMatchObject({
    key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.branch('/repo', 'create'),
    severity: 'error', text: failure.message, count: 1,
    failure: { kind: 'branch', code: failure.code, repository: '/repo' },
  })
  expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  wrapper.unmount()
})

it('publishes a delete refusal once from the repository store', async () => {
  const failure = { code: 'git', message: 'branch is not fully merged' }
  commands.deleteBranch.mockResolvedValue({ status: 'error', error: failure })
  const { pinia, wrapper } = mountCommands()
  await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
  await wrapper.get('.delete-branch select').setValue('topic')
  await wrapper.get('.delete-branch input[type="checkbox"]').setValue(true)
  await wrapper.get('.delete-branch').trigger('submit')
  await flushPromises()
  expect(commands.deleteBranch).toHaveBeenCalledWith('/repo', { branchName: 'topic', expectedTipOid: null })
  expect(useMessagesStore(pinia).items).toHaveLength(1)
  expect(useMessagesStore(pinia).items[0]).toMatchObject({
    key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.branch('/repo', 'delete'),
    severity: 'error', text: failure.message, count: 1,
    failure: { kind: 'branch', code: failure.code, repository: '/repo' },
  })
  expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  wrapper.unmount()
})

it('preserves a thrown branch error code in one store message', async () => {
  const failure = { code: 'git', message: 'branch lock failed' }
  commands.createBranch.mockRejectedValue(failure)
  const { pinia, wrapper } = mountCommands()
  await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
  const fields = wrapper.get('form').findAll('input')
  expect(fields).toHaveLength(2)
  await fields[0]!.setValue('topic')
  await fields[1]!.setValue(sha)
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(useMessagesStore(pinia).items).toHaveLength(1)
  expect(useMessagesStore(pinia).items[0]).toMatchObject({
    key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.branch('/repo', 'create'),
    severity: 'error', text: failure.message, count: 1,
    failure: { kind: 'branch', code: failure.code, repository: '/repo' },
  })
  wrapper.unmount()
})
