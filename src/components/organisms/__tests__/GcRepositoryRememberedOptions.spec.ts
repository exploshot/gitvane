import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { useRepositoryStore } from '@/stores/repository'
import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
import type { RepositoryCommandOptions } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listRemotes: vi.fn(), fetchRemote: vi.fn(), pullBranch: vi.fn(), pushBranch: vi.fn(), issueJobSequence: vi.fn(),
  getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const oid = 'a'.repeat(40)
const REPOSITORY_PATH = '/repo'
const OTHER_REPOSITORY_PATH = '/other'
const upstreamRemote = 'upstream'
const remembered: RepositoryCommandOptions = {
  fetchRemote: upstreamRemote, fetchPrune: true, fetchTags: false, pullPolicy: 'rebase', pushRemote: upstreamRemote,
}
const remoteEntries = [{ name: 'origin', sanitizedUrl: '/origin.git' }, { name: upstreamRemote, sanitizedUrl: '/upstream.git' }]

function setup(repoPath = REPOSITORY_PATH) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath, loadState: 'ready', status: { head: 'main', headSha: oid, detached: false, entries: [] },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: oid,
      isHead: true, upstream: 'origin/main', ahead: 0, behind: 0 }] })
  vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  return { pinia, wrapper: mount(GcRepositoryCommands, { attachTo: document.body, global: { plugins: [pinia] } }) }
}

beforeEach(() => {
  vi.resetAllMocks()
  mockRepositoryCommandOptions(commands, remembered)
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  commands.listRemotes.mockResolvedValue({ status: 'ok', data: remoteEntries })
  commands.fetchRemote.mockImplementation(async (_repoPath: string, request: { remoteName: string }) => ({
    status: 'ok', data: { remoteName: request.remoteName, updates: [] } }))
  commands.pullBranch.mockResolvedValue({ status: 'ok', data: {
    branchName: 'main', remoteName: 'origin', upstreamRef: 'refs/remotes/origin/main', previousOid: oid,
    targetOid: oid, headOid: oid, status: 'upToDate', refusalReason: null, rebase: null,
  } })
  commands.pushBranch.mockImplementation(async (_repoPath: string, request: { remoteName: string }) => ({
    status: 'ok', data: { remoteName: request.remoteName, branchName: 'main', localOid: oid,
      advertisedRemoteOid: null, remoteOid: oid, warnings: [] } }))
})

describe('main click', () => {
  it('fetches with the remembered remote, prune and tags and opens no dialog', async () => {
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.fetch"]').trigger('click')
    await flushPromises()
    expect(commands.getRepositoryCommandOptions).toHaveBeenCalledWith(REPOSITORY_PATH)
    expect(commands.fetchRemote).toHaveBeenCalledOnce()
    expect(commands.fetchRemote).toHaveBeenCalledWith(REPOSITORY_PATH,
      expect.objectContaining({ remoteName: upstreamRemote, prune: true, downloadTags: false }), expect.anything())
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('pulls with the remembered policy and opens no dialog', async () => {
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.pull"]').trigger('click')
    await flushPromises()
    expect(commands.pullBranch).toHaveBeenCalledWith(REPOSITORY_PATH, { policy: remembered.pullPolicy }, expect.anything())
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('pushes to the remembered remote and opens no dialog', async () => {
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.push"]').trigger('click')
    await flushPromises()
    expect(commands.pushBranch).toHaveBeenCalledWith(REPOSITORY_PATH,
      { remoteName: upstreamRemote, branchName: 'main', force: false }, expect.anything())
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('uses the default policy and the origin remote when nothing is remembered', async () => {
    mockRepositoryCommandOptions(commands)
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.pull"]').trigger('click')
    await flushPromises()
    expect(commands.pullBranch).toHaveBeenCalledWith(REPOSITORY_PATH, { policy: 'fastForwardOnly' }, expect.anything())
    await wrapper.get('[data-ui="repo.command.push"]').trigger('click')
    await flushPromises()
    expect(commands.pushBranch).toHaveBeenCalledWith(REPOSITORY_PATH,
      { remoteName: 'origin', branchName: 'main', force: false }, expect.anything())
  })

  it('fetches every remote when several exist and none is origin or remembered', async () => {
    const remoteNames = ['a', 'b']
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: remoteNames.map(name => ({ name, sanitizedUrl: `/${name}.git` })) })
    mockRepositoryCommandOptions(commands)
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.fetch"]').trigger('click')
    await flushPromises()
    expect(commands.fetchRemote.mock.calls.map(call => call[1].remoteName)).toEqual(remoteNames)
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('pushes to every remote when several exist and none is origin or remembered', async () => {
    const remoteNames = ['a', 'b']
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: remoteNames.map(name => ({ name, sanitizedUrl: `/${name}.git` })) })
    mockRepositoryCommandOptions(commands)
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.push"]').trigger('click')
    await flushPromises()
    expect(commands.pushBranch.mock.calls.map(call => call[1].remoteName)).toEqual(remoteNames)
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('stops at the first failing remote', async () => {
    const remoteNames = ['a', 'b']
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: remoteNames.map(name => ({ name, sanitizedUrl: `/${name}.git` })) })
    commands.fetchRemote.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'unreachable' } })
    mockRepositoryCommandOptions(commands)
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.fetch"]').trigger('click')
    await flushPromises()
    expect(commands.fetchRemote).toHaveBeenCalledOnce()
  })

  it('opens the options when the repository has no remote', async () => {
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
    mockRepositoryCommandOptions(commands)
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.command.fetch"]').trigger('click')
    await flushPromises()
    expect(commands.fetchRemote).not.toHaveBeenCalled()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
  })
})

describe('chevron', () => {
  it('opens fetch options prefilled from the remembered values and saves edits for the repository', async () => {
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.options.fetch"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    expect(commands.fetchRemote).not.toHaveBeenCalled()
    const selects = wrapper.findAll<HTMLSelectElement>('.command-panel select')
    expect(selects[0]!.element.value).toBe(upstreamRemote)
    await selects[0]!.setValue('origin')
    await wrapper.get('.command-panel form').trigger('submit')
    await flushPromises()
    expect(commands.setRepositoryCommandOptions).toHaveBeenCalledWith(REPOSITORY_PATH,
      { ...remembered, fetchRemote: 'origin' })
    expect(commands.fetchRemote).toHaveBeenCalledOnce()
  })

  it('opens pull options and saves the chosen policy for the repository', async () => {
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    expect(commands.pullBranch).not.toHaveBeenCalled()
    const policy = wrapper.get<HTMLSelectElement>('[data-ui="repo.pull.policy"]')
    expect(policy.element.value).toBe(remembered.pullPolicy)
    await policy.setValue('merge')
    await wrapper.get('.command-panel form').trigger('submit')
    await flushPromises()
    expect(commands.setRepositoryCommandOptions).toHaveBeenCalledWith(REPOSITORY_PATH, { ...remembered, pullPolicy: 'merge' })
    expect(commands.pullBranch).toHaveBeenCalledWith(REPOSITORY_PATH, { policy: 'merge' }, expect.anything())
  })

  it('opens push options and saves the chosen remote for the repository', async () => {
    const { wrapper } = setup()
    await wrapper.get('[data-ui="repo.options.push"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    expect(commands.pushBranch).not.toHaveBeenCalled()
    const remote = wrapper.get<HTMLSelectElement>('.command-panel select')
    expect(remote.element.value).toBe(upstreamRemote)
    await remote.setValue('origin')
    await wrapper.get('.command-panel form').trigger('submit')
    await flushPromises()
    expect(commands.setRepositoryCommandOptions).toHaveBeenCalledWith(REPOSITORY_PATH, { ...remembered, pushRemote: 'origin' })
    expect(commands.pushBranch).toHaveBeenCalledWith(REPOSITORY_PATH,
      { remoteName: 'origin', branchName: 'main', force: false }, expect.anything())
  })

  it('reads and writes options under the active repository path', async () => {
    const { wrapper } = setup(OTHER_REPOSITORY_PATH)
    await wrapper.get('[data-ui="repo.options.pull"]').trigger('click')
    await flushPromises()
    await wrapper.get('.command-panel form').trigger('submit')
    await flushPromises()
    expect(commands.getRepositoryCommandOptions).toHaveBeenCalledWith(OTHER_REPOSITORY_PATH)
    expect(commands.setRepositoryCommandOptions).toHaveBeenCalledWith(OTHER_REPOSITORY_PATH, expect.anything())
    expect(commands.setRepositoryCommandOptions).not.toHaveBeenCalledWith(REPOSITORY_PATH, expect.anything())
  })
})
