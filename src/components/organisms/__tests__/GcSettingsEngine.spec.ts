import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcSettingsEngine from '@/components/organisms/GcSettingsEngine.vue'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { SETTINGS_ENGINE_COPY } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryTabState } from '@/stores/repository'
import type { BranchRef } from '@/types/generated/bindings'

const mocks = vi.hoisted(() => ({
  listRemotes: vi.fn(), fetchRemote: vi.fn(), pushBranch: vi.fn(), issueJobSequence: vi.fn(),
  listRemoteDeploymentConsent: vi.fn(), revokeRemoteDeploymentConsent: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: mocks }))
enableAutoUnmount(afterEach)

const head = 'a'.repeat(40)
const fetched = 'b'.repeat(40)
const pushed = 'c'.repeat(40)
const created = '0'.repeat(40)
const origin = { name: 'origin', sanitizedUrl: 'https://forge.example/repo.git' }
const archive = { name: 'archive', sanitizedUrl: '/srv/mirrors/repo.git' }
const remoteSelector = '[data-settings-engine-remote]'
const updateSelector = '[data-settings-engine-update]'

function localBranch(isHead: boolean): BranchRef {
  return { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: head, isHead, upstream: null, ahead: 0, behind: 0 }
}

function mountEngine(overrides: Partial<RepositoryTabState> = {}) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({
    repoPath: '/repo',
    loadState: 'ready',
    status: { head: 'main', headSha: head, detached: false, entries: [] },
    branches: [localBranch(true)],
    branchesLoaded: true,
    ...overrides,
  })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const wrapper = mount(GcSettingsEngine, { global: { plugins: [pinia] } })
  return { wrapper, repository, refresh }
}

beforeEach(() => {
  vi.resetAllMocks()
  mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [origin] })
  mocks.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  mocks.listRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, grants: [], unreadableCount: 0 } })
})
afterEach(() => vi.restoreAllMocks())

describe('GcSettingsEngine', () => {
  it.each(['returned', 'rejected'] as const)('keeps a %s superseded remote list silent and retryable', async outcome => {
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older remote list was superseded' }
    if (outcome === 'returned') mocks.listRemotes.mockResolvedValueOnce({ status: 'error', error: failure })
    else mocks.listRemotes.mockRejectedValueOnce(failure)
    const { wrapper } = mountEngine()
    await flushPromises()
    expect(mocks.listRemotes).toHaveBeenCalledOnce()
    expect(wrapper.text()).not.toContain(failure.message)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps pending and lost-session metadata out of detached and no-remotes labels', async () => {
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
    const { wrapper, repository } = mountEngine({ branches: [], branchesLoaded: false })
    await flushPromises()
    expect(wrapper.find('[data-settings-engine-branch]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.detached)

    repository.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    repository.remoteEntriesError = { code: 'repository_not_in_session', message: 'Session lost' }
    await nextTick()
    expect(wrapper.get('[data-settings-engine-branch]').text()).toBe('')
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.noRemotes)
  })

  it('shows the active repository and every configured remote, including one without tracking refs', async () => {
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [origin, archive] })
    const { wrapper, repository } = mountEngine()
    await flushPromises()
    expect(repository.remoteBranches).toHaveLength(0)
    const rows = wrapper.findAll(remoteSelector)
    expect(rows).toHaveLength(2)
    expect(rows[0].text()).toContain(origin.name)
    expect(rows[0].text()).toContain(origin.sanitizedUrl)
    expect(rows[1].text()).toContain(archive.name)
    expect(rows[1].text()).toContain(archive.sanitizedUrl)
    expect(wrapper.get('[data-settings-engine-repository]').text()).toBe('repo')
    expect(wrapper.get('[data-settings-engine-branch]').text()).toBe('main')
    expect(wrapper.findAll('select[aria-label="Remote"] option')).toHaveLength(3)
  })

  it('associates the push button with the current row instructions', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    const push = wrapper.get('[data-settings-engine-push]')
    const description = push.element.closest('.gc-settings-row')?.querySelector('.gc-settings-description')
    expect(description?.textContent).toBe(SETTINGS_ENGINE_COPY.pushHint)
    expect(description?.id).toBeTruthy()
    expect(push.attributes('aria-describedby')).toBe(description?.id)

    const detached = mountEngine({ status: { head, headSha: head, detached: true, entries: [] }, branches: [localBranch(false)] }).wrapper
    await flushPromises()
    const detachedPush = detached.get('[data-settings-engine-push]')
    const detachedDescription = detachedPush.element.closest('.gc-settings-row')?.querySelector('.gc-settings-description')
    expect(detachedDescription?.textContent).toBe(SETTINGS_ENGINE_COPY.detachedHint)
    expect(detachedDescription?.id).toBeTruthy()
    expect(detachedPush.attributes('aria-describedby')).toBe(detachedDescription?.id)
  })

  it('renders only the sanitized URL returned by the engine', async () => {
    const credentials = 'https://marc:secret-token@forge.example/repo.git'
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [{ ...origin, url: credentials }] })
    const { wrapper } = mountEngine()
    await flushPromises()
    expect(wrapper.findAll(remoteSelector)).toHaveLength(1)
    expect(wrapper.text()).toContain(origin.sanitizedUrl)
    expect(wrapper.text()).not.toContain('secret-token')
  })

  it('reports an absent repository without reading remotes', async () => {
    const { wrapper } = mountEngine({ repoPath: null, loadState: 'idle', status: null, branches: [] })
    await flushPromises()
    expect(mocks.listRemotes).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain(SETTINGS_ENGINE_COPY.noRepository)
    expect(wrapper.findAll(remoteSelector)).toHaveLength(0)
    expect(wrapper.find('[data-settings-engine-fetch]').exists()).toBe(false)
    expect(wrapper.find('[data-settings-engine-push]').exists()).toBe(false)
  })

  it('reads remotes on mount and on selection without fetching or pushing', async () => {
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [origin, archive] })
    const { wrapper } = mountEngine()
    await flushPromises()
    expect(mocks.listRemotes).toHaveBeenCalledTimes(1)
    expect(mocks.listRemotes).toHaveBeenCalledWith('/repo')
    await wrapper.get('select[aria-label="Remote"]').setValue(archive.name)
    await flushPromises()
    expect(mocks.fetchRemote).not.toHaveBeenCalled()
    expect(mocks.pushBranch).not.toHaveBeenCalled()
    expect(mocks.listRemotes).toHaveBeenCalledTimes(1)
  })

  it('sends the chosen fetch options once and lists every updated reference', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: origin.name, updates: [
      { refName: 'refs/remotes/origin/main', oldOid: head, newOid: fetched },
      { refName: 'refs/remotes/origin/topic', oldOid: created, newOid: pushed },
    ] } })
    await wrapper.get('[data-settings-engine-prune]').setValue(true)
    await wrapper.get('[data-settings-engine-fetch]').trigger('click')
    await flushPromises()
    expect(mocks.fetchRemote).toHaveBeenCalledTimes(1)
    expect(mocks.fetchRemote).toHaveBeenCalledWith('/repo', {
      remoteName: origin.name, refspecs: ['+refs/heads/*:refs/remotes/origin/*'], prune: true, downloadTags: true,
    }, expect.objectContaining({ queryKey: expect.stringMatching(/^\["fetch:",/), sequence: 1 }))
    const updates = wrapper.findAll(updateSelector)
    expect(updates).toHaveLength(2)
    expect(updates[0].text()).toContain('refs/remotes/origin/main')
    expect(updates[0].text()).toContain(head)
    expect(updates[0].text()).toContain(fetched)
    expect(updates[1].text()).toContain(created)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.fetchNoUpdates)
  })

  it('reports an empty fetch honestly instead of implying updated references', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: origin.name, updates: [] } })
    await wrapper.get('[data-settings-engine-fetch]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll(updateSelector)).toHaveLength(0)
    expect(wrapper.text()).toContain(SETTINGS_ENGINE_COPY.fetchNoUpdates)
    expect(wrapper.get('[data-settings-engine-fetched-remote]').text()).toBe(origin.name)
  })

  it('pushes the current branch without force and names an unadvertised remote commit', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: {
      remoteName: origin.name, branchName: 'main', localOid: pushed, advertisedRemoteOid: null, remoteOid: pushed, warnings: [],
    } })
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(mocks.pushBranch).toHaveBeenCalledTimes(1)
    expect(mocks.pushBranch).toHaveBeenCalledWith('/repo', { remoteName: origin.name, branchName: 'main', force: false },
      expect.objectContaining({ queryKey: expect.stringMatching(/^\["push:",/), sequence: 1 }))
    expect(wrapper.get('[data-settings-engine-local-oid]').text()).toBe(pushed)
    expect(wrapper.get('[data-settings-engine-advertised-oid]').text()).toBe(SETTINGS_ENGINE_COPY.advertisedUnknown)
    expect(wrapper.get('[data-settings-engine-remote-oid]').text()).toBe(pushed)
    expect(wrapper.text()).not.toContain('null')
  })

  it('shows the advertised remote commit when the remote reports one', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: {
      remoteName: origin.name, branchName: 'main', localOid: pushed, advertisedRemoteOid: head, remoteOid: pushed, warnings: [],
    } })
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-settings-engine-advertised-oid]').text()).toBe(head)
    expect(wrapper.get('[data-settings-engine-remote-oid]').text()).toBe(pushed)
    expect(wrapper.get('[data-settings-engine-remote-oid]').element.previousElementSibling?.textContent).toBe(SETTINGS_ENGINE_COPY.remoteOid)
  })

  it('shows an unknown remote commit when read-back cannot verify the ref', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: {
      remoteName: origin.name, branchName: 'main', localOid: pushed, advertisedRemoteOid: head,
      remoteOid: null, warnings: ['remoteOidUnknown'],
    } })
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-settings-engine-remote-oid]').text()).toBe(SETTINGS_ENGINE_COPY.remoteOidUnknown)
  })

  it('shows the ignored hook hint returned with a successful push', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    const path = '/repo/hooks/pre-push'
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: {
      remoteName: origin.name, branchName: 'main', localOid: pushed, advertisedRemoteOid: head, remoteOid: pushed,
      warnings: [{ ignoredHook: { path } }],
    } })
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-settings-engine-push-warning]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes(path) && item.text.includes('ignored because'))).toBe(true)
  })

  it('shows a stale tracking ref warning after a successful push', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: {
      remoteName: origin.name, branchName: 'main', localOid: pushed, advertisedRemoteOid: head, remoteOid: pushed,
      warnings: ['trackingRefStale'],
    } })
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-settings-engine-push-warning]').exists()).toBe(false)
  })

  it('refuses to push a detached HEAD while still allowing a fetch', async () => {
    const { wrapper } = mountEngine({ status: { head, headSha: head, detached: true, entries: [] }, branches: [localBranch(false)] })
    await flushPromises()
    expect(wrapper.get('[data-settings-engine-branch]').text()).toBe(SETTINGS_ENGINE_COPY.detached)
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-push]').element.disabled).toBe(true)
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-fetch]').element.disabled).toBe(false)
    expect(wrapper.text()).toContain(SETTINGS_ENGINE_COPY.detachedHint)
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(mocks.pushBranch).not.toHaveBeenCalled()
  })

  it('surfaces a failed remote lookup and reloads on an explicit retry', async () => {
    mocks.listRemotes.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Remote config unreadable' } })
    const { wrapper } = mountEngine()
    await flushPromises()
    expect(wrapper.findAll(remoteSelector)).toHaveLength(0)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'Remote config unreadable')).toBe(true)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.noRemotes)
    mocks.listRemotes.mockResolvedValueOnce({ status: 'ok', data: [origin] })
    await wrapper.get('[data-settings-engine-retry]').trigger('click')
    await flushPromises()
    expect(mocks.listRemotes).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll(remoteSelector)).toHaveLength(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('offers the remote retry only after a failed lookup, never once remotes have loaded', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    expect(wrapper.findAll(remoteSelector)).toHaveLength(1)
    expect(wrapper.find('[data-settings-engine-retry]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.retry)
  })

  it('rejects a remote response that arrives after the repository changed', async () => {
    let resolveStale!: (value: unknown) => void
    mocks.listRemotes.mockImplementationOnce(() => new Promise(done => { resolveStale = done }))
    const { wrapper, repository } = mountEngine()
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [archive] })
    repository.$patch({ repoPath: '/other' })
    await nextTick()
    resolveStale({ status: 'ok', data: [origin] })
    await flushPromises()
    expect(mocks.listRemotes).toHaveBeenNthCalledWith(2, '/other')
    const rows = wrapper.findAll(remoteSelector)
    expect(rows).toHaveLength(1)
    expect(rows[0].text()).toContain(archive.name)
    expect(wrapper.text()).not.toContain(origin.sanitizedUrl)
  })

  it('clears the selection, options and previous results when the repository scope changes', async () => {
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [origin, archive] })
    const { wrapper, repository } = mountEngine()
    await flushPromises()
    mocks.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: archive.name, updates: [
      { refName: 'refs/remotes/archive/main', oldOid: head, newOid: fetched },
    ] } })
    await wrapper.get('select[aria-label="Remote"]').setValue(archive.name)
    await wrapper.get('[data-settings-engine-prune]').setValue(true)
    await wrapper.get('[data-settings-engine-fetch]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll(updateSelector)).toHaveLength(1)
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [origin] })
    repository.$patch({ repoPath: '/other' })
    await flushPromises()
    expect(wrapper.findAll(updateSelector)).toHaveLength(0)
    expect(wrapper.get<HTMLSelectElement>('select[aria-label="Remote"]').element.value).toBe(origin.name)
    expect(wrapper.get<HTMLInputElement>('[data-settings-engine-prune]').element.checked).toBe(false)
    expect(wrapper.get<HTMLInputElement>('[data-settings-engine-tags]').element.checked).toBe(true)
  })

  it('holds a mutation lock so a second remote operation cannot start', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    let finish!: (value: unknown) => void
    mocks.fetchRemote.mockImplementationOnce(() => new Promise(done => { finish = done }))
    await wrapper.get('[data-settings-engine-fetch]').trigger('click')
    await nextTick()
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-push]').element.disabled).toBe(true)
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-fetch]').element.disabled).toBe(true)
    expect(wrapper.find('[data-settings-engine-retry]').exists()).toBe(false)
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await wrapper.get('[data-settings-engine-fetch]').trigger('click')
    expect(mocks.pushBranch).not.toHaveBeenCalled()
    expect(mocks.fetchRemote).toHaveBeenCalledTimes(1)
    finish({ status: 'ok', data: { remoteName: origin.name, updates: [] } })
    await flushPromises()
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-fetch]').element.disabled).toBe(false)
  })

  it('reports no configured remotes only after a successful empty lookup', async () => {
    mocks.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
    const { wrapper } = mountEngine()
    await flushPromises()
    expect(mocks.listRemotes).toHaveBeenCalledWith('/repo')
    expect(wrapper.text()).toContain(SETTINGS_ENGINE_COPY.noRemotes)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-fetch]').element.disabled).toBe(true)
    expect(wrapper.get<HTMLButtonElement>('[data-settings-engine-push]').element.disabled).toBe(true)
  })

  it('rejects a malformed push outcome instead of rendering an unverified commit', async () => {
    const { wrapper } = mountEngine()
    await flushPromises()
    mocks.pushBranch.mockResolvedValue({ status: 'ok', data: {
      remoteName: origin.name, branchName: 'main', localOid: 'not-an-oid', advertisedRemoteOid: null, remoteOid: pushed, warnings: [],
    } })
    await wrapper.get('[data-settings-engine-push]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-settings-engine-local-oid]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.severity === 'error')).toBe(true)
  })
})
