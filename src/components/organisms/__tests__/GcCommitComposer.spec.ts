import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { REPOSITORY_COMMAND_COPY as copy } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'
import type { CommitIdentity, IpcError, Result } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIdentity: vi.fn(), createCommit: vi.fn(), amendCommit: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
const sha = 'a'.repeat(40)
const configured = { name: 'Configured Author', email: 'configured@example.test' }
const field = (name: string) => `[data-ui="commit.${name}"]`
function setup() {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: sha, detached: false,
    entries: [{ path: 'a.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified' }] } })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  return { pinia, repository, refresh }
}
function composer(active = true) {
  const context = setup()
  const wrapper = mount(GcCommitComposer, { props: { active }, global: { plugins: [context.pinia] } })
  return { ...context, wrapper }
}
function deferredIdentity() {
  let resolve!: (value: Result<CommitIdentity | null, IpcError>) => void
  const promise = new Promise<Result<CommitIdentity | null, IpcError>>(done => { resolve = done })
  return { promise, resolve }
}
beforeEach(() => {
  localStorage.clear()
  vi.resetAllMocks()
  commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: configured })
  commands.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
  commands.amendCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
})
afterEach(() => { vi.restoreAllMocks() })

describe('GcCommitComposer', () => {
  it('uses effective Git identity with collapsed options and joins summary and description', async () => {
    const { wrapper, refresh } = composer()
    await flushPromises()
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(1)
    expect(commands.getCommitIdentity).toHaveBeenCalledWith('/repo')
    expect(wrapper.get(field('identity')).text()).toBe(copy.identity(configured.name, configured.email))
    expect(wrapper.find(field('authorName')).exists()).toBe(false)
    expect(wrapper.get('details').attributes('open')).toBeUndefined()
    await wrapper.get(field('summary')).setValue('  Add configured identity  ')
    await wrapper.get(field('description')).setValue('Keep the effective repository author.\nAllow an explicit override.')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit).toHaveBeenCalledWith('/repo', {
      message: 'Add configured identity\n\nKeep the effective repository author.\nAllow an explicit override.',
      author: { ...configured, timestamp: expect.any(Number), offsetMinutes: expect.any(Number) },
    })
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('committed')).toHaveLength(1)
    expect((wrapper.get(field('summary')).element as HTMLInputElement).value).toBe('')
  })

  it('allows an explicit author override and amend without changing configured identity', async () => {
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('editIdentity')).trigger('click')
    expect(wrapper.get('details').attributes('open')).toBeDefined()
    await wrapper.get(field('authorName')).setValue('Other Author')
    await wrapper.get(field('authorEmail')).setValue('other@example.test')
    await wrapper.get(field('summary')).setValue('Amended summary')
    await wrapper.get(field('amend')).setValue(true)
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
    expect(commands.amendCommit).toHaveBeenCalledWith('/repo', {
      message: 'Amended summary', author: { name: 'Other Author', email: 'other@example.test',
        timestamp: expect.any(Number), offsetMinutes: expect.any(Number) },
    })
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
    expect(wrapper.get(field('identity')).text()).toContain(configured.email)
    expect(wrapper.find(field('authorName')).exists()).toBe(false)
  })

  it('explains missing Git configuration and requires a manual author', async () => {
    commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: null })
    const { wrapper } = composer()
    await flushPromises()
    expect(wrapper.text()).toContain(copy.identityMissing)
    expect(wrapper.get('details').attributes('open')).toBeDefined()
    expect((wrapper.get(field('authorName')).element as HTMLInputElement).value).toBe('')
    await wrapper.get(field('summary')).setValue('First commit')
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()
    await wrapper.get(field('authorName')).setValue('Manual Author')
    await wrapper.get(field('authorEmail')).setValue('manual@example.test')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit.mock.calls[0]?.[1].author).toMatchObject({ name: 'Manual Author', email: 'manual@example.test' })
  })

  it('rejects an empty summary even when description has content', async () => {
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('description')).setValue('Description without a summary')
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it('discards a late identity response and the draft when switching repositories', async () => {
    const old = deferredIdentity()
    const fresh = deferredIdentity()
    commands.getCommitIdentity.mockImplementationOnce(() => old.promise).mockImplementationOnce(() => fresh.promise)
    const { wrapper, repository } = composer()
    await wrapper.get(field('summary')).setValue('Draft from previous repository')
    repository.repoPath = '/other'
    await nextTick()
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
    expect(commands.getCommitIdentity).toHaveBeenLastCalledWith('/other')
    fresh.resolve({ status: 'ok', data: { name: 'Other Repository', email: 'other@example.test' } })
    await flushPromises()
    old.resolve({ status: 'ok', data: configured })
    await flushPromises()
    expect(wrapper.get(field('identity')).text()).toContain('other@example.test')
    expect(wrapper.text()).not.toContain(configured.email)
    expect((wrapper.get(field('summary')).element as HTMLInputElement).value).toBe('')
    await wrapper.get(field('summary')).setValue('Other repository commit')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit.mock.calls[0]?.[0]).toBe('/other')
    expect(commands.createCommit.mock.calls[0]?.[1].author.email).toBe('other@example.test')
  })

  it('invalidates a pending request on close and rereads config when activated again', async () => {
    const old = deferredIdentity()
    const fresh = deferredIdentity()
    commands.getCommitIdentity.mockImplementationOnce(() => old.promise).mockImplementationOnce(() => fresh.promise)
    const { wrapper } = composer(false)
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()
    await wrapper.setProps({ active: true })
    await wrapper.setProps({ active: false })
    await wrapper.setProps({ active: true })
    old.resolve({ status: 'ok', data: configured })
    await flushPromises()
    expect(wrapper.text()).toContain(copy.loadingIdentity)
    expect(wrapper.find(field('identity')).exists()).toBe(false)
    fresh.resolve({ status: 'ok', data: { name: 'Updated Author', email: 'updated@example.test' } })
    await flushPromises()
    expect(wrapper.get(field('identity')).text()).toContain('updated@example.test')
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
  })

  it.each(['typed', 'rejected', 'malformed'])('shows a %s lookup error without inventing an author', async kind => {
    if (kind === 'typed') commands.getCommitIdentity.mockResolvedValue({ status: 'error', error: { code: 'commit', message: 'Invalid configured identity' } })
    else if (kind === 'rejected') commands.getCommitIdentity.mockRejectedValue(new Error('Config read failed'))
    else commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: { name: '', email: configured.email } })
    const { wrapper } = composer()
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toContain(copy.identityFailed)
    expect(wrapper.get('details').attributes('open')).toBeDefined()
    expect((wrapper.get(field('authorEmail')).element as HTMLInputElement).value).toBe('')
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(commands.createCommit).not.toHaveBeenCalled()
  })
})

describe('commit toolbar routing', () => {
  it('focuses the inline composer without opening another form', async () => {
    const { pinia } = setup()
    const wrapper = mount(GcRepositoryCommands, { props: { inlineCommit: true }, global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="repo.command.commit"]').trigger('click')
    expect(wrapper.emitted('focusCommit')).toHaveLength(1)
    expect(wrapper.findComponent(GcCommitComposer).exists()).toBe(false)
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
  })
  it('uses the shared composer when opened as a standalone dialog', async () => {
    const { pinia } = setup()
    const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="repo.command.commit"]').trigger('click')
    await flushPromises()
    expect(wrapper.findComponent(GcCommitComposer).exists()).toBe(true)
    expect(wrapper.get(field('identity')).text()).toContain(configured.email)
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(1)
  })
})
