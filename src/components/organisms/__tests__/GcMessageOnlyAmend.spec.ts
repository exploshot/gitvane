import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import { REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMMAND_LOCK } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { CommitOutcome, IpcError, Result } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIdentity: vi.fn(), createCommit: vi.fn(), amendCommit: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const REPO = '/message-only-amend'
const HEAD = 'a'.repeat(40)
const NEXT_HEAD = 'b'.repeat(40)
const IDENTITY = { name: 'Repository Author', email: 'author@example.test' }
const MESSAGE = 'Correct the commit message'
const field = (name: string) => `[data-ui="commit.${name}"]`

function setup() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const repository = useRepositoryStore(pinia)
  const workspace = useWorkspaceStore(pinia)
  const tab = workspace.openRepositoryTab(REPO)
  repository.$patch({
    repoPath: REPO,
    loadState: 'ready',
    status: { head: 'main', headSha: HEAD, detached: false, entries: [] },
  })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const wrapper = mount(GcCommitComposer, { global: { plugins: [pinia] } })
  return { repository, workspace, tab, wrapper, refresh }
}

type Context = ReturnType<typeof setup>

async function prepareAmend(context: Context): Promise<void> {
  await flushPromises()
  await context.wrapper.get(field('summary')).setValue(MESSAGE)
  await context.wrapper.get(field('amend')).setValue(true)
}

beforeEach(() => {
  localStorage.clear()
  vi.resetAllMocks()
  commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: IDENTITY })
  commands.amendCommit.mockResolvedValue({ status: 'ok', data: { commitOid: NEXT_HEAD, stdout: '', stderr: '' } })
})

afterEach(() => { vi.restoreAllMocks() })

describe('message-only amend', () => {
  it('submits a clean-tree amend, clears its draft and refreshes repository state', async () => {
    const context = setup()
    await prepareAmend(context)

    expect(context.repository.status?.entries).toEqual([])
    expect(context.wrapper.get(field('submit')).attributes('disabled')).toBeUndefined()
    expect(context.wrapper.text()).not.toContain(copy.noStaged)
    await context.wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
    expect(commands.amendCommit).toHaveBeenCalledWith(REPO, {
      message: MESSAGE,
      author: { ...IDENTITY, timestamp: expect.any(Number), offsetMinutes: expect.any(Number) },
      authorDate: null, committerDate: null, noVerify: false,
    })
    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(context.refresh).toHaveBeenCalledTimes(1)
    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    expect(context.wrapper.emitted('committed')).toHaveLength(1)
  })

  it('blocks an ordinary empty commit even when the form is submitted directly', async () => {
    const { wrapper } = setup()
    await flushPromises()
    await wrapper.get(field('summary')).setValue(MESSAGE)

    expect(wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(wrapper.text()).toContain(copy.noStaged)
    await wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === copy.invalidInput)).toBe(true)
  })

  it('requires explicit retargeting after HEAD changes while a clean-tree amend is drafted', async () => {
    const context = setup()
    await prepareAmend(context)
    context.repository.$patch({ status: { headSha: NEXT_HEAD } })
    await flushPromises()

    expect(context.wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(context.wrapper.find(field('amendStale')).exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === copy.amendHeadChanged)).toBe(true)
    await context.wrapper.get('form').trigger('submit')
    expect(commands.amendCommit).not.toHaveBeenCalled()

    await context.wrapper.get(field('amendRetarget')).trigger('click')
    expect(context.wrapper.get(field('submit')).attributes('disabled')).toBeUndefined()
    await context.wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
  })

  it('blocks amend when its current HEAD becomes unknown', async () => {
    const context = setup()
    await prepareAmend(context)
    context.repository.$patch({ status: { headSha: null } })
    await flushPromises()

    expect(context.wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(context.wrapper.find(field('amendUnknown')).exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === copy.amendHeadUnknown)).toBe(true)
    await context.wrapper.get('form').trigger('submit')
    expect(commands.amendCommit).not.toHaveBeenCalled()
  })

  it('requires an author identity for a clean-tree amend', async () => {
    commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: null })
    const context = setup()
    await prepareAmend(context)

    expect(context.wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    await context.wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe(MESSAGE)
  })

  it('dispatches only one amend while its request is pending', async () => {
    let complete!: (result: Result<CommitOutcome, IpcError>) => void
    commands.amendCommit.mockReturnValue(new Promise<Result<CommitOutcome, IpcError>>(resolve => { complete = resolve }))
    const context = setup()
    await prepareAmend(context)
    await context.wrapper.get('form').trigger('submit')

    expect(context.wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(context.repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBe(true)
    await context.wrapper.get('form').trigger('submit')
    expect(commands.amendCommit).toHaveBeenCalledTimes(1)

    complete({ status: 'ok', data: { commitOid: NEXT_HEAD, stdout: '', stderr: '' } })
    await flushPromises()
    expect(context.repository.stagingPending[REPOSITORY_COMMAND_LOCK]).toBeUndefined()
  })

  it('preserves the message-only draft after a backend refusal', async () => {
    commands.amendCommit.mockResolvedValue({ status: 'error', error: { code: 'commit', message: 'HEAD changed externally' } })
    const context = setup()
    await prepareAmend(context)
    await context.wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
    expect(context.wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'HEAD changed externally')).toBe(true)
    expect(context.workspace.commitDrafts[context.tab]).toMatchObject({ summary: MESSAGE, amend: true, amendHeadSha: HEAD })
    expect(context.wrapper.emitted('committed')).toBeUndefined()
    expect(context.refresh).not.toHaveBeenCalled()
  })
})
