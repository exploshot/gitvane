import { useMessagesStore } from '@/stores/messages'
import { flushPromises, mount, enableAutoUnmount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { useRepositoryStore } from '@/stores/repository'
import { PULL_STATUS_COPY, REPOSITORY_COMMAND_COPY } from '@/constants/repositoryCommands'

import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
const mocks = vi.hoisted(() => ({ pullBranch: vi.fn(), cancelJob: vi.fn(), issueJobSequence: vi.fn(), getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: mocks }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.resetAllMocks(); mockRepositoryCommandOptions(mocks); mocks.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 }) })

it('prefills the remembered policy and presents a completed rebase pull', async () => {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const sha = 'a'.repeat(40)
  store.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: true, upstream: 'origin/main', ahead: 1, behind: 1 }] })
  vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: {
    branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main', previousOid: sha,
    targetOid: 'b'.repeat(40), headOid: 'c'.repeat(40), status: 'rebased', refusalReason: null,
    rebase: { sequencerHeadOid: 'c'.repeat(40), appliedStepCount: 1, pause: null },
  } })
  const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  await flushPromises()
  const selector = wrapper.get<HTMLSelectElement>('[data-ui="repo.pull.policy"]')
  expect(selector.element.value).toBe('fastForwardOnly')
  expect(wrapper.get<HTMLButtonElement>('[data-ui="repo.pull.submit"]').element.disabled).toBe(false)
  expect(selector.findAll('option').map(option => option.attributes('value'))).toEqual(['', 'fastForwardOnly', 'merge', 'rebase'])
  await selector.setValue('rebase')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(mocks.pullBranch).toHaveBeenCalledWith('/repo', { policy: 'rebase' }, expect.objectContaining({ sequence: 1 }))
  expect(wrapper.text()).toContain(REPOSITORY_COMMAND_COPY.rebaseHint)
  expect(wrapper.text()).not.toContain(PULL_STATUS_COPY.rebased)
  expect(useMessagesStore().items.some(item => item.text === PULL_STATUS_COPY.rebased)).toBe(true)
  expect(wrapper.text()).toContain('refs/remotes/origin/main')
  expect(wrapper.text()).toContain('b'.repeat(40))
})

it('shows a rebase conflict error after the GUI pull aborts', async () => {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const sha = 'a'.repeat(40)
  store.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: true, upstream: 'origin/main', ahead: 1, behind: 1 }] })
  const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  const message = 'Rebase stopped at conflicts; original branch restored.'
  mocks.pullBranch.mockResolvedValue({ status: 'error', error: { code: 'rebaseConflict', message } })
  const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })

  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  await flushPromises()
  await wrapper.get<HTMLSelectElement>('[data-ui="repo.pull.policy"]').setValue('rebase')
  await wrapper.get('form').trigger('submit')
  await flushPromises()

  expect(mocks.pullBranch).toHaveBeenCalledWith('/repo', { policy: 'rebase' }, expect.objectContaining({ sequence: 1 }))
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  const entries = useMessagesStore(pinia).items.filter(item => item.text === message)
  expect(entries).toHaveLength(1)
  expect(entries[0]?.count).toBe(1)
  expect(wrapper.text()).toContain(REPOSITORY_COMMAND_COPY.rebaseHint)
  expect(wrapper.text()).not.toContain(PULL_STATUS_COPY.paused)
  expect(refresh).not.toHaveBeenCalled()
})

it('opens a different command without the previous pull status', async () => {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const sha = 'a'.repeat(40)
  store.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: true, upstream: 'origin/main', ahead: 1, behind: 1 }] })
  vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: {
    branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main', previousOid: sha,
    targetOid: sha, headOid: sha, status: 'upToDate', refusalReason: null, rebase: null,
  } })
  const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  await flushPromises()
  await wrapper.get<HTMLSelectElement>('[data-ui="repo.pull.policy"]').setValue('fastForwardOnly')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(wrapper.text()).not.toContain(PULL_STATUS_COPY.upToDate)
  expect(useMessagesStore().items.some(item => item.text === PULL_STATUS_COPY.upToDate)).toBe(true)
  await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
  expect(wrapper.text()).not.toContain(PULL_STATUS_COPY.upToDate)
  expect(wrapper.find('.command-panel [role="status"]').exists()).toBe(false)
})

it('clears the previous pull notice when inline commit receives focus', async () => {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const sha = 'a'.repeat(40)
  store.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: sha, isHead: true, upstream: 'origin/main', ahead: 0, behind: 0 }] })
  vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  mocks.pullBranch.mockResolvedValue({ status: 'ok', data: {
    branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main', previousOid: sha,
    targetOid: sha, headOid: sha, status: 'upToDate', refusalReason: null, rebase: null,
  } })
  const wrapper = mount(GcRepositoryCommands, { props: { inlineCommit: true }, global: { plugins: [pinia] } })
  await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
  await flushPromises()
  await wrapper.get<HTMLSelectElement>('[data-ui="repo.pull.policy"]').setValue('fastForwardOnly')
  await wrapper.get('form').trigger('submit')
  await flushPromises()
  expect(wrapper.find('.command-panel [role="status"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === PULL_STATUS_COPY.upToDate)).toBe(true)
  await wrapper.get('[data-ui="repo.command.commit"]').trigger('click')
  expect(wrapper.emitted('focusCommit')).toHaveLength(1)
  expect(wrapper.text()).not.toContain(PULL_STATUS_COPY.upToDate)
})
