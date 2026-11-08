import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { emitRepositoryPalette } from '@/composables/repositoryPaletteEvents'
import { REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMPLETION_COPY } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useShellStore } from '@/stores/shell'
import { PUSH_WARNING_COPY } from '@/constants/pushWarnings'
import type { IpcError, Result } from '@/types/generated/bindings'

import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
const commands = vi.hoisted(() => ({ createBranch: vi.fn(), listRemotes: vi.fn(), pushBranch: vi.fn(), fetchRemote: vi.fn(),
  listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  listWorktrees: vi.fn(), issueJobSequence: vi.fn(), getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

function setup(pinia = createPinia()) {
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'ready', status: {
    head: 'main', headSha: 'a'.repeat(40), detached: false, entries: [],
  } })
  return mount(GcRepositoryCommands, { attachTo: document.body, global: { plugins: [pinia] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  mockRepositoryCommandOptions(commands)
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: 'a'.repeat(40) })
})
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

describe('repository command panels', () => {
  it('publishes one malformed fetch failure and preserves its failed Background job', async () => {
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'origin', sanitizedUrl: '/remote.git' }] })
    commands.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [
      { refName: 'main', oldOid: 'bad', newOid: 'bad' },
    ] } })
    const wrapper = setup()
    const ownedFetch = vi.spyOn(useRepositoryStore(), 'fetchRepositoryRemote')
    await wrapper.get('[data-ui="repo.options.fetch"]').trigger('click')
    await flushPromises()
    await wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(ownedFetch).toHaveBeenCalledOnce()
    expect(commands.fetchRemote).toHaveBeenCalledOnce()
    expect(useBackgroundTasksStore().failures).toMatchObject([{ kind: 'fetch', message: copy.invalid }])
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{ text: copy.invalid, count: 1, severity: 'error' }])
    expect(useMessagesStore().items).toHaveLength(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('publishes one command refresh failure while preserving the failed refresh job', async () => {
    const failure: IpcError = { code: 'git', message: 'index locked' }
    commands.createBranch.mockResolvedValue({ status: 'ok', data: null })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: failure })
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = setup()
    const ownedCompletion = vi.spyOn(useRepositoryStore(), 'completeCommand')
    await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('form:not(.delete-branch) input')
    expect(inputs).toHaveLength(2)
    await inputs[0]!.setValue('topic')
    await inputs[1]!.setValue('a'.repeat(40))
    await wrapper.get('form:not(.delete-branch)').trigger('submit')
    await flushPromises()

    expect(commands.createBranch).toHaveBeenCalledOnce()
    expect(ownedCompletion).toHaveBeenCalledOnce()
    expect(commands.getRepositoryStatus).toHaveBeenCalledOnce()
    expect(useBackgroundTasksStore().failures).toMatchObject([{ kind: 'refresh', message: failure.message }])
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{ text: copy.refreshFailed, count: 1, severity: 'error' }])
    expect(useMessagesStore().items).toHaveLength(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('runs push and publishes its hook warning once through the owning repository action', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const oid = 'a'.repeat(40)
    repository.$patch({ repoPath: '/repo', loadState: 'ready', status: { head: 'main', headSha: oid, detached: false, entries: [] },
      branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: oid,
        isHead: true, upstream: null, ahead: 0, behind: 0 }] })
    const ownedPush = vi.spyOn(repository, 'pushRepositoryBranch')
    vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'origin', sanitizedUrl: '/remote.git' }] })
    commands.pushBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', branchName: 'main', localOid: oid,
      advertisedRemoteOid: null, remoteOid: oid, warnings: ['trackingRefStale'] } })
    const wrapper = mount(GcRepositoryCommands, { attachTo: document.body, global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="repo.options.push"]').trigger('click')
    await flushPromises()
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(ownedPush).toHaveBeenCalledTimes(1)
    expect(commands.pushBranch).toHaveBeenCalledTimes(1)
    const warnings = useMessagesStore(pinia).items.filter(item => item.text === PUSH_WARNING_COPY.trackingRefStale)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain(PUSH_WARNING_COPY.trackingRefStale)
  })

  it('publishes one completed branch command while mounted', async () => {
    commands.createBranch.mockResolvedValue({ status: 'ok', data: null })
    const wrapper = setup()
    vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('input')
    expect(inputs.length).toBeGreaterThanOrEqual(2)
    await inputs[0]!.setValue('topic')
    await inputs[1]!.setValue('a'.repeat(40))
    await wrapper.get('form').trigger('submit')
    await flushPromises()

    const published = useMessagesStore().items.filter(item => item.text === REPOSITORY_COMPLETION_COPY.createdBranch('topic'))
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('renders a fixed command panel with the consumer scope', async () => {
    const wrapper = setup()
    await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
    await flushPromises()
    const panel = wrapper.get<HTMLElement>('section.command-panel').element
    const root = wrapper.get('.repository-commands').element
    const scopeIds = root.getAttributeNames().filter(name => name.startsWith('data-v-'))
    expect(scopeIds.length).toBeGreaterThan(0)
    expect(scopeIds.every(id => panel.hasAttribute(id))).toBe(true)
    expect(panel.style.position).toBe('fixed')
    expect(panel.classList.contains('gc-surface--island')).toBe(true)
  })

  it('shows the branch delete constraint inline without raising a message', async () => {
    const wrapper = setup()
    const messages = useMessagesStore()
    await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('.delete-branch').text()).toContain(copy.deleteWarning)
    expect(messages.items.some(item => item.text === copy.deleteWarning)).toBe(false)
  })

  it('opens the requested palette action in the existing repository panel', async () => {
    const wrapper = setup()
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    emitRepositoryPalette(shell, 'branch')
    await flushPromises()
    expect(wrapper.get('.command-panel').attributes('aria-label')).toBe(copy.branch)
    expect(wrapper.getComponent(GcSectionHeader).props('variant')).toBe('panel')
  })

  it.each(['fetch', 'pull', 'push'] as const)('opens the existing %s panel for a palette request', async kind => {
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = setup()
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    emitRepositoryPalette(shell, kind)
    await flushPromises()
    expect(wrapper.get('.command-panel').attributes('aria-label')).toBe(copy[kind])
  })

  it('closes a palette panel after the repository generation changes', async () => {
    const wrapper = setup()
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    emitRepositoryPalette(shell, 'branch')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    useRepositoryStore().loadGeneration += 1
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('drops a palette action when no repository controls are mounted', async () => {
    const pinia = createPinia()
    const wrapper = setup(pinia)
    const shell = useShellStore()
    wrapper.unmount()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    emitRepositoryPalette(shell, 'branch')
    const remounted = setup(pinia)
    await flushPromises()
    expect(remounted.find('.command-panel').exists()).toBe(false)
  })

  it('closes a palette panel when repository access is lost', async () => {
    const wrapper = setup()
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    emitRepositoryPalette(shell, 'branch')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    const repository = useRepositoryStore()
    repository.$patch({ refreshState: 'error', refreshError: { code: 'repository_not_in_session', message: 'Session lost' } })
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('does not restore a palette panel after leaving and returning to the repository', async () => {
    const wrapper = setup()
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    emitRepositoryPalette(shell, 'branch')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)
    shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface })
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('replaces pending branch and empty-remotes labels when the session is lost', async () => {
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = setup()
    await wrapper.get('[data-ui="repo.options.push"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('.command-panel').text()).not.toMatch(/Loading branches/i)
    expect(wrapper.get('.command-panel').text()).not.toContain(copy.detached)

    const repository = useRepositoryStore()
    repository.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    repository.remoteEntriesError = { code: 'repository_not_in_session', message: 'Session lost' }
    await flushPromises()
    expect(wrapper.get('.command-panel').text()).not.toContain(copy.repositoryUnavailable)
    expect(wrapper.get('.command-panel').text()).not.toContain(copy.noRemotes)
    expect(wrapper.get('.command-panel').text()).not.toContain(copy.detached)
  })

  it('focuses the form and returns to its trigger on Escape or Close', async () => {
    const wrapper = setup()
    const trigger = wrapper.get<HTMLButtonElement>('[data-ui="repo.command.branch"]')
    await trigger.trigger('click')
    await flushPromises()
    expect(document.activeElement).toBe(wrapper.get('input').element)
    expect(trigger.attributes('aria-controls')).toBe(wrapper.get('.command-panel').attributes('id'))
    await wrapper.get('input').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('.command-panel').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)

    await trigger.trigger('click')
    await flushPromises()
    await wrapper.get('.command-panel header button').trigger('click')
    expect(wrapper.find('.command-panel').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)
  })

  it('refuses the exposed branch action while locked and closes an open panel when locking starts', async () => {
    const wrapper = setup()
    await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.command-panel').exists()).toBe(true)

    await wrapper.setProps({ locked: true })
    expect(wrapper.find('.command-panel').exists()).toBe(false)

    await (wrapper.vm as unknown as { openBranch: (start: string) => Promise<void> }).openBranch('branch')
    expect(wrapper.find('.command-panel').exists()).toBe(false)
  })

  it('dismisses outside pointer and focus interactions without redirecting focus', async () => {
    const wrapper = setup()
    const outside = document.createElement('button')
    document.body.append(outside)
    try {
      await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
      await flushPromises()
      outside.dispatchEvent(new Event('pointerdown', { bubbles: true }))
      outside.focus()
      await flushPromises()
      expect(wrapper.find('.command-panel').exists()).toBe(false)
      expect(document.activeElement).toBe(outside)

      await wrapper.get('[data-ui="repo.command.branch"]').trigger('click')
      await flushPromises()
      outside.focus()
      await flushPromises()
      expect(wrapper.find('.command-panel').exists()).toBe(false)
      expect(document.activeElement).toBe(outside)
    } finally { outside.remove() }
  })

  it('keeps a pending command reachable without allowing another command to replace it', async () => {
    let complete!: (result: Result<null, IpcError>) => void
    commands.createBranch.mockReturnValue(new Promise<Result<null, IpcError>>(resolve => { complete = resolve }))
    const wrapper = setup()
    const branch = wrapper.get('[data-ui="repo.command.branch"]')
    await branch.trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('input')
    expect(inputs.length).toBeGreaterThanOrEqual(2)
    await inputs[0]!.setValue('topic')
    await inputs[1]!.setValue('a'.repeat(40))
    await wrapper.get('form').trigger('submit')
    expect(commands.createBranch).toHaveBeenCalledTimes(1)
    await wrapper.get('.command-panel header button').trigger('click')
    expect(wrapper.text()).not.toContain(copy.workingAction(copy.branch))
    expect(useBackgroundTasksStore().tasks).toContainEqual(expect.objectContaining({
      kind: 'component-progress', repoPath: '/repo', subject: copy.working,
    }))
    expect(wrapper.get('[data-ui="repo.command.fetch"]').attributes('disabled')).toBeDefined()
    expect(branch.attributes('disabled')).toBeUndefined()

    await branch.trigger('click')
    await flushPromises()
    expect(wrapper.get('.command-panel').attributes('aria-label')).toBe(copy.branch)
    expect(wrapper.get('input').element).toHaveProperty('value', 'topic')
    expect(commands.createBranch).toHaveBeenCalledTimes(1)
    complete({ status: 'error', error: { code: 'git', message: 'Operation refused' } })
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'Operation refused')).toBe(true)
  })

  it('keeps the panel inside a narrow viewport and follows its anchor on outer scrolling', async () => {
    vi.stubGlobal('innerWidth', 300)
    vi.stubGlobal('innerHeight', 400)
    const wrapper = setup()
    const trigger = wrapper.get<HTMLButtonElement>('[data-ui="repo.command.branch"]')
    const bounds = vi.spyOn(trigger.element, 'getBoundingClientRect')
    bounds.mockReturnValue(new DOMRect(270, 30, 30, 30))
    await trigger.trigger('click')
    await flushPromises()
    const panel = wrapper.get<HTMLElement>('.command-panel')
    const before = Number.parseFloat(panel.element.style.top)
    expect(Number.parseFloat(panel.element.style.left)).toBeGreaterThanOrEqual(0)
    expect(Number.parseFloat(panel.element.style.left) + Number.parseFloat(panel.element.style.width)).toBeLessThanOrEqual(window.innerWidth)
    expect(before + Number.parseFloat(panel.element.style.maxHeight)).toBeLessThanOrEqual(window.innerHeight)
    bounds.mockReturnValue(new DOMRect(270, 80, 30, 30))
    document.dispatchEvent(new Event('scroll'))
    await flushPromises()
    expect(Number.parseFloat(panel.element.style.top)).toBeGreaterThan(before)
    expect(Number.parseFloat(panel.element.style.top) + Number.parseFloat(panel.element.style.maxHeight)).toBeLessThanOrEqual(window.innerHeight)
  })
})
